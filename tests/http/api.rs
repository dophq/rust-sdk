use crate::support::{
  fake::{Answer, Fake, refusal},
  token,
};
use dopbase::{Error, ErrorKind, HttpResponse, TransportErrorKind};
use std::time::Duration;
use tokio::time::Instant;

async fn failure(answer: Answer) -> Error {
  let fake = Fake::new([]);
  fake.answer(answer);
  let client = fake.builder().build().unwrap();
  client.load().await.unwrap_err()
}

#[tokio::test]
async fn the_request_carries_the_token_and_names_the_sdk() {
  let fake = Fake::new([]);
  fake.builder().build().unwrap().load().await.unwrap();
  let request = &fake.requests()[0];
  let mut headers: Vec<_> = request.headers().collect();
  headers.sort_unstable();
  let bearer = format!("Bearer {}", token());
  let agent = format!("dopbase-rust/{}", dopbase::VERSION);
  assert_eq!(
    headers,
    [
      ("accept", "application/json"),
      ("authorization", bearer.as_str()),
      ("user-agent", agent.as_str()),
    ]
  );
}

#[tokio::test]
async fn each_refusal_has_its_kind() {
  for (status, code, kind) in [
    (401, "TOKEN_INVALID", ErrorKind::Auth),
    (403, "TOKEN_SCOPE_INVALID", ErrorKind::Scope),
    (403, "RUNNER_TOKEN_REQUIRED", ErrorKind::Auth),
    (403, "FORBIDDEN", ErrorKind::Auth),
    (404, "NOT_FOUND", ErrorKind::UnsupportedServer),
    (408, "SLOW", ErrorKind::Server),
    (429, "RATE_LIMITED", ErrorKind::Server),
    (500, "BROKEN", ErrorKind::Server),
    (503, "DOWN", ErrorKind::Server),
    (400, "BAD", ErrorKind::UnexpectedResponse),
  ] {
    let error = failure(refusal(status, code)).await;
    assert_eq!(
      (error.kind(), error.code(), error.status()),
      (kind, code, Some(status))
    );
  }
}

#[tokio::test]
async fn the_first_code_in_the_body_is_the_errors_code() {
  let body = r#"{"error":{"ZULU":"first","ALPHA":"second"}}"#;
  let error = failure(Answer::Http(HttpResponse::new(400, body))).await;
  assert_eq!(error.code(), "ZULU");
  assert_eq!(
    error.to_string(),
    "Dopbase at https://dopbase.test returned 400 (ZULU: first; ALPHA: second)."
  );
}

#[tokio::test]
async fn a_refusal_that_is_not_from_dopbase_gets_a_code_from_its_status() {
  let error = failure(Answer::Http(HttpResponse::new(502, "<html>"))).await;
  assert_eq!(error.code(), "HTTP_502");
}

#[tokio::test]
async fn an_error_keeps_the_servers_request_id() {
  let response = HttpResponse::new(500, "").with_header("X-Request-Id", "req_7");
  let error = failure(Answer::Http(response)).await;
  assert_eq!(error.request_id(), Some("req_7"));
}

#[tokio::test]
async fn a_redirect_is_refused() {
  let response = HttpResponse::new(302, "").with_header("Location", "https://evil.test");
  let error = failure(Answer::Http(response)).await;
  assert_eq!(
    (error.kind(), error.code()),
    (ErrorKind::UnexpectedResponse, "REDIRECT_REFUSED")
  );
}

#[tokio::test]
async fn a_304_nobody_asked_for_is_refused() {
  let response = HttpResponse::new(304, "").with_header("ETag", "\"r1\"");
  let error = failure(Answer::Http(response)).await;
  assert_eq!(
    (error.kind(), error.code(), error.status()),
    (ErrorKind::UnexpectedResponse, "RESPONSE_INVALID", Some(304))
  );
}

#[tokio::test]
async fn each_transport_failure_has_its_code() {
  for (kind, code) in [
    (TransportErrorKind::Tls, "TLS_ERROR"),
    (TransportErrorKind::Refused, "CONNECTION_REFUSED"),
    (TransportErrorKind::Dns, "DNS_ERROR"),
    (TransportErrorKind::Reset, "CONNECTION_RESET"),
    (TransportErrorKind::Other, "NETWORK_ERROR"),
  ] {
    let error = failure(Answer::Fail(kind)).await;
    assert_eq!((error.kind(), error.code()), (ErrorKind::Network, code));
  }
}

#[tokio::test(start_paused = true)]
async fn a_server_that_never_answers_times_out() {
  let fake = Fake::new([]);
  fake.answer(Answer::Hang);
  let client = fake
    .builder()
    .timeout(Duration::from_secs(3))
    .build()
    .unwrap();
  let start = Instant::now();
  let error = client.load().await.unwrap_err();
  assert_eq!(
    (error.kind(), error.code()),
    (ErrorKind::Network, "TIMEOUT")
  );
  assert_eq!(start.elapsed().as_secs(), 3);
}

#[tokio::test(start_paused = true)]
async fn an_outage_shorter_than_the_retries_goes_unnoticed() {
  let fake = Fake::new([("A", "1")]);
  fake.next(refusal(503, "DOWN"));
  fake.next(Answer::Fail(TransportErrorKind::Reset));
  let client = fake.builder().retries(2).build().unwrap();
  client.load().await.unwrap();
  assert_eq!(client.get("A").as_deref(), Some("1"));
}

#[tokio::test(start_paused = true)]
async fn retries_end_after_the_number_asked_for() {
  let fake = Fake::new([]);
  fake.answer(refusal(503, "DOWN"));
  let client = fake.builder().retries(3).build().unwrap();
  let start = Instant::now();
  client.load().await.unwrap_err();
  assert_eq!(fake.hits(), 4);
  // Full jitter on 250 ms, 500 ms and 1 s.
  assert!(start.elapsed() <= Duration::from_millis(1751));
}

#[tokio::test(start_paused = true)]
async fn a_refused_token_is_not_retried() {
  let fake = Fake::new([]);
  fake.answer(refusal(401, "TOKEN_INVALID"));
  let client = fake.builder().retries(5).build().unwrap();
  client.load().await.unwrap_err();
  assert_eq!(fake.hits(), 1);
}

/// Loads against one 429 with this `Retry-After`. Returns the requests made
/// and the seconds it took.
async fn rate_limited(retry_after: &str) -> (usize, u64) {
  let fake = Fake::new([]);
  let limited = HttpResponse::new(429, "").with_header("Retry-After", retry_after);
  fake.next(Answer::Http(limited));
  let client = fake.builder().retries(1).build().unwrap();
  let start = Instant::now();
  let _ = client.load().await;
  (fake.hits(), start.elapsed().as_secs())
}

#[tokio::test(start_paused = true)]
async fn retry_after_sets_the_wait() {
  assert_eq!(rate_limited("4").await, (2, 4));
}

#[tokio::test(start_paused = true)]
async fn a_retry_after_date_in_the_past_means_now() {
  assert_eq!(rate_limited("Wed, 21 Oct 2015 07:28:00 GMT").await, (2, 0));
}

#[tokio::test(start_paused = true)]
async fn a_long_retry_after_is_not_waited_for() {
  assert_eq!(rate_limited("6").await, (1, 0));
  assert_eq!(rate_limited("1e300").await, (1, 0));
}
