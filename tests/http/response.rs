use crate::support::fake::{Answer, Fake, envelope};
use dopbase::{Client, Error, ErrorKind, HttpResponse};
use serde_json::{Value, json};

async fn load(body: String) -> Result<Client, Error> {
  let fake = Fake::new([]);
  fake.answer(Answer::Http(HttpResponse::new(200, body)));
  let client = fake.builder().build()?;
  client.load().await.map(|()| client)
}

/// A good response with `change` made to its `data`.
fn with_data(change: impl FnOnce(&mut Value)) -> String {
  let mut body = envelope(&[("A".to_owned(), "1".to_owned())], "r1");
  change(&mut body["data"]);
  body.to_string()
}

#[tokio::test]
async fn a_response_that_breaks_the_contract_is_refused_with_the_reason() {
  let entry = |key: &str, value: &str| json!({ "key": key, "value": value });
  for (body, reason) in [
    (r#"{"success":false}"#.to_owned(), "success is not true."),
    (r#"{"success":true}"#.to_owned(), "data is missing."),
    (
      with_data(|data| data["revision"] = json!("")),
      "revision is empty.",
    ),
    (
      with_data(|data| data["environmentId"] = json!(7)),
      "environmentId is empty.",
    ),
    (
      with_data(|data| data["entries"] = json!({})),
      "entries is not a list.",
    ),
    (
      with_data(|data| data["entries"] = json!([{ "key": "A" }])),
      "an entry is malformed.",
    ),
    (
      with_data(|data| data["entries"] = json!([entry("", "1")])),
      "an entry has an empty key.",
    ),
    (
      with_data(|data| data["entries"] = json!([entry("A=B", "1")])),
      "key \"A=B\" contains '=' or NUL.",
    ),
    (
      with_data(|data| data["entries"] = json!([entry("A", "x\0y")])),
      "the value of A contains NUL.",
    ),
    (
      with_data(|data| data["entries"] = json!([entry("A", "1"), entry("A", "2")])),
      "key A appears twice.",
    ),
    (
      with_data(|data| data["entries"] = Value::from(vec![entry("A", "1"); 1001])),
      "more than 1000 entries.",
    ),
  ] {
    let error = load(body).await.unwrap_err();
    assert_eq!(
      error.to_string(),
      format!("The runtime response was invalid: {reason}")
    );
    assert_eq!(
      (error.kind(), error.code()),
      (ErrorKind::Validation, "RESPONSE_INVALID")
    );
  }
}

#[tokio::test]
async fn the_issue_names_the_key_it_is_about() {
  let body =
    with_data(|data| data["entries"] = json!([{ "key": "PRIVATE_KEY", "value": "hunter2\0" }]));
  let error = load(body).await.unwrap_err();
  assert_eq!(error.issues()[0].key(), Some("PRIVATE_KEY"));
  assert!(!format!("{error} {error:?}").contains("hunter2"));
}

#[tokio::test]
async fn a_web_page_points_at_the_server_setting() {
  let error = load("<!doctype html>".to_owned()).await.unwrap_err();
  assert!(
    error
      .to_string()
      .contains("DOPBASE_SERVER (https://dopbase.test)"),
    "{error}"
  );
}

#[tokio::test]
async fn fields_the_sdk_does_not_know_are_ignored() {
  let body = with_data(|data| {
    data["files"] = json!({ "CERT": { "path": "/x" } });
    data["added_later"] = json!([1, 2]);
  });
  assert_eq!(load(body).await.unwrap().get("A").as_deref(), Some("1"));
}

#[tokio::test]
async fn a_body_over_the_limit_is_refused() {
  let big = "x".repeat(4 << 20);
  let body = with_data(|data| data["entries"][0]["value"] = json!(big));
  let error = load(body).await.unwrap_err();
  assert!(error.to_string().contains("larger than 4 MiB"), "{error}");
}
