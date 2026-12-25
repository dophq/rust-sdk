//! Reads [`Values`] into a user's type through serde. serde's own messages can
//! quote the value they refuse, so this format writes its own.

use super::values::{Iter, Values};
use crate::error::Issue;
use serde::{
  de::{
    self, DeserializeOwned, DeserializeSeed, Deserializer, EnumAccess, Expected, MapAccess,
    Unexpected, VariantAccess, Visitor, value::StrDeserializer,
  },
  forward_to_deserialize_any,
};
use std::{fmt, str::FromStr};

pub(super) fn from_values<T: DeserializeOwned>(values: &Values) -> Result<T, Issue> {
  T::deserialize(Map(values.iter())).map_err(|error| match error.key {
    Some(key) => Issue::new(key, error.message),
    None => Issue::general(error.message),
  })
}

#[derive(Debug)]
struct ParseError {
  key: Option<String>,
  message: String,
}

impl ParseError {
  fn new(message: impl Into<String>) -> Self {
    Self {
      key: None,
      message: message.into(),
    }
  }

  fn about(
    mut self,
    key: &str,
  ) -> Self {
    self.key.get_or_insert_with(|| key.to_owned());
    self
  }
}

impl fmt::Display for ParseError {
  fn fmt(
    &self,
    f: &mut fmt::Formatter<'_>,
  ) -> fmt::Result {
    f.write_str(&self.message)
  }
}

impl std::error::Error for ParseError {}

impl de::Error for ParseError {
  /// `message` comes from the type's own code and may quote the value, so it
  /// is left out.
  fn custom<M: fmt::Display>(_message: M) -> Self {
    Self::new("isn't valid for its type")
  }

  fn invalid_type(
    _unexpected: Unexpected<'_>,
    expected: &dyn Expected,
  ) -> Self {
    Self::new(format!("must be {expected}"))
  }

  fn invalid_value(
    unexpected: Unexpected<'_>,
    expected: &dyn Expected,
  ) -> Self {
    Self::invalid_type(unexpected, expected)
  }

  fn unknown_variant(
    _variant: &str,
    expected: &'static [&'static str],
  ) -> Self {
    Self::new(format!("must be one of: {}", expected.join(", ")))
  }

  fn missing_field(field: &'static str) -> Self {
    Self::new("is missing").about(field)
  }
}

struct Map<'a>(Iter<'a>);

impl<'de> Deserializer<'de> for Map<'_> {
  type Error = ParseError;

  fn deserialize_any<V: Visitor<'de>>(
    self,
    visitor: V,
  ) -> Result<V::Value, ParseError> {
    visitor.visit_map(Entries {
      entries: self.0,
      current: None,
    })
  }

  forward_to_deserialize_any! {
    bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes
    byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct map
    struct enum identifier ignored_any
  }
}

struct Entries<'a> {
  entries: Iter<'a>,
  current: Option<(&'a str, &'a str)>,
}

impl<'de> MapAccess<'de> for Entries<'_> {
  type Error = ParseError;

  fn next_key_seed<K: DeserializeSeed<'de>>(
    &mut self,
    seed: K,
  ) -> Result<Option<K::Value>, ParseError> {
    self.current = self.entries.next();
    self
      .current
      .map(|(key, _)| {
        seed
          .deserialize(StrDeserializer::new(key))
          .map_err(|error: ParseError| error.about(key))
      })
      .transpose()
  }

  fn next_value_seed<S: DeserializeSeed<'de>>(
    &mut self,
    seed: S,
  ) -> Result<S::Value, ParseError> {
    let (key, value) = self
      .current
      .take()
      .ok_or_else(|| ParseError::new("a value was read before its key"))?;
    seed
      .deserialize(Value(value))
      .map_err(|error| error.about(key))
  }
}

/// One value. Everything in an environment is text, so numbers and booleans
/// are read from it.
struct Value<'a>(&'a str);

impl Value<'_> {
  fn read<T: FromStr>(
    &self,
    expected: &str,
  ) -> Result<T, ParseError> {
    self
      .0
      .parse()
      .map_err(|_| ParseError::new(format!("must be {expected}")))
  }
}

macro_rules! read_from_text {
  ($($method:ident $visit:ident $expected:literal)*) => {
    $(fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, ParseError> {
      visitor.$visit(self.read($expected)?)
    })*
  };
}

impl<'de> Deserializer<'de> for Value<'_> {
  type Error = ParseError;

  read_from_text! {
    deserialize_bool visit_bool "true or false"
    deserialize_i8 visit_i8 "a whole number (i8)"
    deserialize_i16 visit_i16 "a whole number (i16)"
    deserialize_i32 visit_i32 "a whole number (i32)"
    deserialize_i64 visit_i64 "a whole number (i64)"
    deserialize_i128 visit_i128 "a whole number (i128)"
    deserialize_u8 visit_u8 "a whole number (u8)"
    deserialize_u16 visit_u16 "a whole number (u16)"
    deserialize_u32 visit_u32 "a whole number (u32)"
    deserialize_u64 visit_u64 "a whole number (u64)"
    deserialize_u128 visit_u128 "a whole number (u128)"
    deserialize_f32 visit_f32 "a number"
    deserialize_f64 visit_f64 "a number"
  }

  fn deserialize_any<V: Visitor<'de>>(
    self,
    visitor: V,
  ) -> Result<V::Value, ParseError> {
    visitor.visit_str(self.0)
  }

  fn deserialize_option<V: Visitor<'de>>(
    self,
    visitor: V,
  ) -> Result<V::Value, ParseError> {
    visitor.visit_some(self)
  }

  fn deserialize_newtype_struct<V: Visitor<'de>>(
    self,
    _name: &'static str,
    visitor: V,
  ) -> Result<V::Value, ParseError> {
    visitor.visit_newtype_struct(self)
  }

  fn deserialize_enum<V: Visitor<'de>>(
    self,
    _name: &'static str,
    _variants: &'static [&'static str],
    visitor: V,
  ) -> Result<V::Value, ParseError> {
    visitor.visit_enum(Variant(self.0))
  }

  forward_to_deserialize_any! {
    char str string bytes byte_buf unit unit_struct seq tuple tuple_struct map
    struct identifier ignored_any
  }
}

/// A value naming an enum's variant. Text can't carry a variant's fields.
struct Variant<'a>(&'a str);

impl<'de> EnumAccess<'de> for Variant<'_> {
  type Error = ParseError;
  type Variant = Self;

  fn variant_seed<S: DeserializeSeed<'de>>(
    self,
    seed: S,
  ) -> Result<(S::Value, Self), ParseError> {
    let variant = seed.deserialize(StrDeserializer::<ParseError>::new(self.0))?;
    Ok((variant, self))
  }
}

impl<'de> VariantAccess<'de> for Variant<'_> {
  type Error = ParseError;

  fn unit_variant(self) -> Result<(), ParseError> {
    Ok(())
  }

  fn newtype_variant_seed<S: DeserializeSeed<'de>>(
    self,
    _seed: S,
  ) -> Result<S::Value, ParseError> {
    Err(no_fields())
  }

  fn tuple_variant<V: Visitor<'de>>(
    self,
    _len: usize,
    _visitor: V,
  ) -> Result<V::Value, ParseError> {
    Err(no_fields())
  }

  fn struct_variant<V: Visitor<'de>>(
    self,
    _fields: &'static [&'static str],
    _visitor: V,
  ) -> Result<V::Value, ParseError> {
    Err(no_fields())
  }
}

fn no_fields() -> ParseError {
  ParseError::new("names a variant with fields, which one value can't hold")
}
