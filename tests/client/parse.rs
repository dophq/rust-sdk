use crate::support::fake::Fake;
use dopbase::{Client, Error, ErrorKind, Issue};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};

async fn client<const N: usize>(values: [(&str, &str); N]) -> Client {
  let client = Fake::new(values).builder().build().unwrap();
  client.load().await.unwrap();
  client
}

/// The one issue of parsing `VALUE=value` as a struct with a field of type `T`.
async fn issue<T: DeserializeOwned>(value: &str) -> Issue {
  let error = client([("VALUE", value)])
    .await
    .parse::<One<T>>()
    .map(|_| ())
    .unwrap_err();
  assert!(!format!("{error:?} {error}").contains(value), "{error}");
  assert_eq!(error.kind(), ErrorKind::Validation);
  error.issues()[0].clone()
}

#[derive(Deserialize)]
struct One<T> {
  #[serde(rename = "VALUE")]
  #[expect(dead_code, reason = "only whether it parses matters")]
  value: T,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Level {
  Info,
  Debug,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Region(String);

#[tokio::test]
async fn values_are_read_into_the_types_of_the_fields() {
  #[derive(Debug, Deserialize, PartialEq)]
  #[serde(rename_all = "SCREAMING_SNAKE_CASE")]
  struct Config {
    database_url: String,
    port: u16,
    offset: i64,
    ratio: f64,
    secure: bool,
    level: Level,
    region: Region,
    sentry_dsn: Option<String>,
    replicas: Option<u8>,
    #[serde(default)]
    name: String,
  }
  let config: Config = client([
    ("DATABASE_URL", "postgres://db"),
    ("LEVEL", "debug"),
    ("OFFSET", "-7"),
    ("PORT", "8080"),
    ("RATIO", "0.5"),
    ("REGION", "eu"),
    ("REPLICAS", "3"),
    ("SECURE", "true"),
    ("UNRELATED", "ignored"),
  ])
  .await
  .parse()
  .unwrap();
  assert_eq!(
    config,
    Config {
      database_url: "postgres://db".to_owned(),
      port: 8080,
      offset: -7,
      ratio: 0.5,
      secure: true,
      level: Level::Debug,
      region: Region("eu".to_owned()),
      sentry_dsn: None,
      replicas: Some(3),
      name: String::new(),
    }
  );
}

#[tokio::test]
async fn a_missing_key_is_named() {
  let error = client([]).await.parse::<One<String>>().map(|_| ());
  assert_eq!(
    error.unwrap_err().issues(),
    [Issue::new("VALUE", "is missing")]
  );
}

#[tokio::test]
async fn a_value_that_does_not_fit_is_described_without_quoting_it() {
  for (found, expected) in [
    (
      issue::<u16>("hunter2").await,
      "must be a whole number (u16)",
    ),
    (issue::<u8>("70000").await, "must be a whole number (u8)"),
    (issue::<bool>("hunter2").await, "must be true or false"),
    (issue::<f32>("hunter2").await, "must be a number"),
    (
      issue::<Level>("hunter2").await,
      "must be one of: info, debug",
    ),
    (issue::<char>("hunter2").await, "must be a character"),
  ] {
    assert_eq!(found, Issue::new("VALUE", expected));
  }
}

#[tokio::test]
async fn a_message_from_the_types_own_code_is_left_out() {
  struct Picky;
  impl<'de> Deserialize<'de> for Picky {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
      let text = String::deserialize(deserializer)?;
      Err(serde::de::Error::custom(format!("{text} is no good")))
    }
  }
  assert_eq!(
    issue::<Picky>("hunter2").await,
    Issue::new("VALUE", "isn't valid for its type")
  );
}

#[tokio::test]
async fn an_enum_variant_with_fields_is_refused() {
  #[derive(Deserialize)]
  enum Shape {
    #[expect(dead_code, reason = "never built")]
    Circle(u8),
  }
  assert_eq!(
    issue::<Shape>("Circle").await.message(),
    "names a variant with fields, which one value can't hold"
  );
}

#[test]
fn parsing_before_load_says_so() {
  let client = Fake::new([]).builder().build().unwrap();
  let result: Result<Level, Error> = client.parse();
  assert_eq!(result.unwrap_err().kind(), ErrorKind::NotLoaded);
}
