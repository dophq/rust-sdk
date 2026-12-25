use crate::support::{builder, fake::Fake, token};
use dopbase::{Client, Error, ErrorKind};
use std::time::Duration;

/// The URL a client asks when it is given `server`.
async fn url_for(server: &str) -> String {
  let fake = Fake::new([]);
  let client = fake.builder().server(server).build().unwrap();
  client.load().await.unwrap();
  fake.requests()[0].url().to_owned()
}

#[tokio::test]
async fn the_server_is_normalized() {
  for (server, base) in [
    ("acme.dopbase.dev", "https://acme.dopbase.dev"),
    (
      "https://Acme.Dopbase.dev:443/base/",
      "https://acme.dopbase.dev/base",
    ),
    ("example.com:8443", "https://example.com:8443"),
    (" https://example.com/ ", "https://example.com"),
    ("http://localhost:8840", "http://localhost:8840"),
    ("http://127.0.0.1:8840", "http://127.0.0.1:8840"),
    ("http://[::1]:8840", "http://[::1]:8840"),
  ] {
    let expected = format!("{base}/api/v1/runtime/secrets");
    assert_eq!(url_for(server).await, expected, "{server}");
  }
}

#[test]
fn servers_the_sdk_cannot_use_are_refused() {
  for (server, code) in [
    ("https://", "HOST_INVALID"),
    ("ftp://example.com", "HOST_INVALID"),
    ("dop://token@example.com", "HOST_INVALID"),
    ("https://user:pass@example.com", "HOST_INVALID"),
    ("https://example.com?a=1", "HOST_INVALID"),
    ("https://example.com#a", "HOST_INVALID"),
    ("http://example.com", "HOST_INSECURE"),
    ("http://127.0.0.2", "HOST_INSECURE"),
  ] {
    let error = builder().server(server).build().unwrap_err();
    assert_eq!(
      (error.kind(), error.code()),
      (ErrorKind::Config, code),
      "{server}"
    );
  }
}

#[test]
fn credentials_in_the_server_are_not_repeated_in_the_error() {
  let error = builder()
    .server("https://user:hunter2@example.com")
    .build()
    .unwrap_err();
  assert!(!error.to_string().contains("hunter2"), "{error}");
}

#[test]
fn a_token_that_is_not_a_runner_token_is_refused() {
  for bad in [
    "dbp_personal".to_owned(),
    format!("dbs_{}", "a".repeat(42)),
    format!("dbs_{}", "a".repeat(44)),
    format!("dbs_{}!", "a".repeat(42)),
  ] {
    let error = builder().token(&bad).build().unwrap_err();
    assert_eq!(error.code(), "TOKEN_INVALID", "{bad}");
    assert!(!error.to_string().contains(&bad), "{error}");
  }
}

#[tokio::test]
async fn the_expected_environment_is_sent_escaped() {
  let fake = Fake::new([]);
  let client = fake.builder().env("my shop/prod&x").build().unwrap();
  client.load().await.unwrap();
  assert_eq!(
    fake.requests()[0].url(),
    "https://dopbase.test/api/v1/runtime/secrets?reference=my%20shop%2Fprod%26x"
  );
}

#[test]
fn options_out_of_range_are_refused() {
  fn refused(result: Result<Client, Error>) -> String {
    let error = result.unwrap_err();
    assert_eq!(error.code(), "CONFIG_INVALID");
    error.to_string()
  }
  let almost = Duration::from_millis(14_999);
  assert_eq!(
    refused(builder().interval(almost).build()),
    "interval must be at least 15s."
  );
  assert_eq!(
    refused(builder().timeout(Duration::ZERO).build()),
    "timeout must be more than 0."
  );
  assert_eq!(
    refused(builder().retries(6).build()),
    "retries must be from 0 to 5."
  );
}

#[test]
fn a_token_may_have_spaces_around_it() {
  let client = builder().token(format!(" {}\n", token())).build();
  assert!(client.is_ok(), "{client:?}");
}
