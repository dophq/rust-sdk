use crate::support::fake::Fake;
use dopbase::{ErrorKind, Issue};
use serde::Deserialize;

#[tokio::test]
async fn the_first_load_reports_every_issue_with_its_key() {
  let fake = Fake::new([("PORT", "x")]);
  let client = fake
    .builder()
    .validate(|_| {
      Err(vec![
        Issue::new("PORT", "must be a number"),
        Issue::general("the region and the host disagree"),
      ])
    })
    .validate(|_| Err(vec![Issue::new("URL", "is missing")]))
    .build()
    .unwrap();
  let error = client.load().await.unwrap_err();
  assert_eq!(
    (error.kind(), error.code(), error.issues().len()),
    (ErrorKind::Validation, "SCHEMA_INVALID", 3)
  );
  assert_eq!(
    error.to_string(),
    "The secrets in \"production\" didn't pass validation:\n  - PORT: must be a number\n  - the region and the host disagree\n  - URL: is missing\nFix them in Dopbase, or change the validation."
  );
  assert_eq!(client.get("PORT"), None);
}

#[tokio::test]
async fn a_validator_that_refuses_without_an_issue_still_refuses() {
  let fake = Fake::new([]);
  let client = fake
    .builder()
    .validate(|_| Err(Vec::new()))
    .build()
    .unwrap();
  assert_eq!(client.load().await.unwrap_err().code(), "SCHEMA_INVALID");
}

#[tokio::test]
async fn validate_as_refuses_values_that_do_not_fit_the_type() {
  #[derive(Deserialize)]
  #[serde(rename_all = "SCREAMING_SNAKE_CASE")]
  struct Config {
    #[expect(dead_code, reason = "only its type matters here")]
    port: u16,
  }
  let fake = Fake::new([("PORT", "http")]);
  let client = fake.builder().validate_as::<Config>().build().unwrap();
  assert_eq!(
    client.load().await.unwrap_err().issues(),
    [Issue::new("PORT", "must be a whole number (u16)")]
  );
}

#[tokio::test]
async fn validation_sees_the_defaults() {
  let fake = Fake::new([]);
  let client = fake
    .builder()
    .defaults([("REGION", "eu")])
    .validate(|values| match values.get("REGION") {
      Some("eu") => Ok(()),
      _ => Err(vec![Issue::new("REGION", "is missing")]),
    })
    .build()
    .unwrap();
  client.load().await.unwrap();
}
