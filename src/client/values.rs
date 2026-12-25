use super::parse;
use crate::error::Issue;
use serde::de::DeserializeOwned;
use std::{
  collections::{BTreeMap, btree_map},
  fmt,
  sync::Arc,
};

/// The secrets and variables of an environment at one moment, sorted by key.
///
/// Cloning is cheap, and a later refresh doesn't change a `Values` you hold.
/// `Debug` prints the keys only.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Values(Arc<BTreeMap<String, String>>);

impl Values {
  /// The value of `key`.
  pub fn get(
    &self,
    key: &str,
  ) -> Option<&str> {
    self.0.get(key).map(String::as_str)
  }

  /// Whether `key` is set.
  pub fn contains_key(
    &self,
    key: &str,
  ) -> bool {
    self.0.contains_key(key)
  }

  /// How many keys there are.
  pub fn len(&self) -> usize {
    self.0.len()
  }

  /// Whether there are no keys.
  pub fn is_empty(&self) -> bool {
    self.0.is_empty()
  }

  /// Every key and value, sorted by key.
  pub fn iter(&self) -> Iter<'_> {
    Iter(self.0.iter())
  }

  /// Every key, sorted.
  pub fn keys(&self) -> impl Iterator<Item = &str> {
    self.iter().map(|(key, _)| key)
  }

  pub(super) fn parse<T: DeserializeOwned>(&self) -> Result<T, Issue> {
    parse::from_values(self)
  }
}

impl FromIterator<(String, String)> for Values {
  fn from_iter<I: IntoIterator<Item = (String, String)>>(pairs: I) -> Self {
    Self(Arc::new(pairs.into_iter().collect()))
  }
}

/// For `Command::envs` and `for (key, value) in &values`.
impl<'a> IntoIterator for &'a Values {
  type Item = (&'a str, &'a str);
  type IntoIter = Iter<'a>;

  fn into_iter(self) -> Self::IntoIter {
    self.iter()
  }
}

/// The iterator of [`Values::iter`].
#[derive(Clone)]
pub struct Iter<'a>(btree_map::Iter<'a, String, String>);

impl<'a> Iterator for Iter<'a> {
  type Item = (&'a str, &'a str);

  fn next(&mut self) -> Option<Self::Item> {
    self
      .0
      .next()
      .map(|(key, value)| (key.as_str(), value.as_str()))
  }

  fn size_hint(&self) -> (usize, Option<usize>) {
    self.0.size_hint()
  }
}

impl ExactSizeIterator for Iter<'_> {}

impl fmt::Debug for Values {
  fn fmt(
    &self,
    f: &mut fmt::Formatter<'_>,
  ) -> fmt::Result {
    f.write_str("Values ")?;
    f.debug_set().entries(self.keys()).finish()
  }
}
