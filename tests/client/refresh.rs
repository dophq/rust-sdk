use crate::support::fake::{Answer, Fake, refusal};
use dopbase::{ErrorKind, Issue, Refresh, TransportErrorKind};
use std::{
  sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
  },
  time::Duration,
};

#[tokio::test]
async fn refresh_brings_in_new_values() {
  let fake = Fake::new([("A", "1")]);
  let client = fake.builder().build().unwrap();
  client.load().await.unwrap();
  fake.set([("A", "2")]);
  let snapshot = client.refresh().await.unwrap();
  assert_eq!(snapshot.revision, "r2");
  assert_eq!(client.get("A").as_deref(), Some("2"));
}

#[tokio::test(start_paused = true)]
async fn a_first_refresh_does_all_a_load_does() {
  let fake = Fake::new([("A", "1")]);
  let client = fake.builder().refresh(Refresh::Poll).build().unwrap();
  client.refresh().await.unwrap();
  assert_eq!(client.get("A").as_deref(), Some("1"));
  fake.set([("A", "2")]);
  tokio::time::sleep(Duration::from_secs(6 * 60)).await;
  assert_eq!(client.get("A").as_deref(), Some("2"), "polling has begun");
}

#[tokio::test]
async fn a_failed_refresh_keeps_the_values_and_marks_them_stale() {
  let fake = Fake::new([("A", "1")]);
  let client = fake.builder().build().unwrap();
  client.load().await.unwrap();
  fake.next(Answer::Fail(TransportErrorKind::Dns));
  assert_eq!(client.refresh().await.unwrap_err().code(), "DNS_ERROR");
  assert_eq!(client.get("A").as_deref(), Some("1"));
  assert!(client.snapshot().unwrap().stale);

  assert!(!client.refresh().await.unwrap().stale, "the server is back");
}

#[tokio::test]
async fn a_revoked_token_ends_refreshing() {
  let fake = Fake::new([("A", "1")]);
  let client = fake.builder().build().unwrap();
  client.load().await.unwrap();
  fake.answer(refusal(401, "TOKEN_INVALID"));
  client.refresh().await.unwrap_err();
  let hits = fake.hits();
  assert_eq!(client.refresh().await.unwrap_err().kind(), ErrorKind::Auth);
  assert_eq!(fake.hits(), hits, "a revoked token must not be sent again");
  assert_eq!(client.get("A").as_deref(), Some("1"));
  assert!(client.snapshot().unwrap().stale);
}

#[tokio::test]
async fn new_values_that_fail_validation_are_refused_until_they_are_fixed() {
  let fake = Fake::new([("PORT", "80")]);
  let client = fake
    .builder()
    .validate(|values| match values.get("PORT") {
      Some("broken") => Err(vec![Issue::new("PORT", "isn't a port")]),
      _ => Ok(()),
    })
    .build()
    .unwrap();
  client.load().await.unwrap();

  fake.set([("PORT", "broken")]);
  let first = client.refresh().await.unwrap_err();
  assert_eq!(first.kind(), ErrorKind::Validation);
  // The second check gets a 304, which must not pass for good news.
  let second = client.refresh().await.unwrap_err();
  assert_eq!(second.kind(), ErrorKind::Validation);
  let last = fake.requests().pop().unwrap();
  assert_eq!(last.header("if-none-match"), Some("\"r2\""));
  assert_eq!(client.get("PORT").as_deref(), Some("80"));
  assert!(client.snapshot().unwrap().stale);

  fake.set([("PORT", "81")]);
  assert!(!client.refresh().await.unwrap().stale);
  assert_eq!(client.get("PORT").as_deref(), Some("81"));
}

#[tokio::test]
async fn a_validator_that_panics_fails_the_refresh_and_not_the_next_one() {
  let fake = Fake::new([("A", "1")]);
  let broken = Arc::new(AtomicBool::new(false));
  let panics = Arc::clone(&broken);
  let client = fake
    .builder()
    .validate(move |_| {
      assert!(!panics.load(Ordering::Relaxed), "a bug in the validator");
      Ok(())
    })
    .build()
    .unwrap();
  client.load().await.unwrap();
  fake.set([("A", "2")]);
  broken.store(true, Ordering::Relaxed);
  assert_eq!(client.refresh().await.unwrap_err().code(), "ABORTED");
  broken.store(false, Ordering::Relaxed);
  client.refresh().await.unwrap();
  assert_eq!(client.get("A").as_deref(), Some("2"));
}
