//! Polling, on Tokio's paused clock.

use crate::support::fake::{Answer, Fake, refusal};
use dopbase::{Client, Refresh, TransportErrorKind};
use std::{
  sync::{Arc, Mutex},
  time::Duration,
};
use tokio::time::sleep;

const INTERVAL: Duration = Duration::from_secs(100);
/// Past an interval and its 10% of jitter, before a second one can end.
const ONE_POLL: Duration = Duration::from_secs(115);

async fn polling(fake: &Fake) -> Client {
  let client = fake
    .builder()
    .refresh(Refresh::Poll)
    .interval(INTERVAL)
    .build()
    .unwrap();
  client.load().await.unwrap();
  client
}

#[tokio::test(start_paused = true)]
async fn new_values_arrive_on_their_own() {
  let fake = Fake::new([("A", "1")]);
  let client = polling(&fake).await;
  fake.set([("A", "2")]);
  sleep(Duration::from_secs(85)).await;
  assert_eq!(client.get("A").as_deref(), Some("1"), "too early");
  sleep(Duration::from_secs(30)).await;
  assert_eq!(client.get("A").as_deref(), Some("2"));
}

#[tokio::test(start_paused = true)]
async fn a_failing_server_is_asked_less_often_until_it_recovers() {
  let fake = Fake::new([]);
  let _client = polling(&fake).await;
  fake.answer(Answer::Fail(TransportErrorKind::Refused));
  // Checks come after about 100, 200, 400 and 800 seconds: one, then three more.
  sleep(ONE_POLL).await;
  assert_eq!(fake.hits(), 2);
  sleep(Duration::from_secs(1600)).await;
  assert_eq!(fake.hits(), 5);

  fake.answer(Answer::Secrets);
  // The longest wait is half an hour. After that the usual interval is back.
  sleep(Duration::from_secs(1800 + 200)).await;
  let recovered = fake.hits();
  sleep(Duration::from_secs(1000)).await;
  assert!(fake.hits() >= recovered + 9, "{} checks", fake.hits());
}

#[tokio::test(start_paused = true)]
async fn failures_reach_on_error() {
  let fake = Fake::new([]);
  let client = polling(&fake).await;
  let errors = Arc::new(Mutex::new(Vec::new()));
  let seen = Arc::clone(&errors);
  client.on_error(move |error| seen.lock().unwrap().push(error.code().to_owned()));
  fake.answer(refusal(503, "DOWN"));
  sleep(ONE_POLL).await;
  assert_eq!(*errors.lock().unwrap(), ["DOWN"]);
}

#[tokio::test(start_paused = true)]
async fn a_revoked_token_ends_polling() {
  let fake = Fake::new([]);
  let client = polling(&fake).await;
  fake.answer(refusal(401, "TOKEN_INVALID"));
  sleep(ONE_POLL).await;
  let hits = fake.hits();
  sleep(Duration::from_secs(100_000)).await;
  client.load().await.unwrap();
  sleep(Duration::from_secs(100_000)).await;
  assert_eq!((hits, fake.hits()), (2, 2));
}

#[tokio::test(start_paused = true)]
async fn closing_ends_polling() {
  let fake = Fake::new([]);
  let client = polling(&fake).await;
  client.close();
  sleep(ONE_POLL * 5).await;
  assert_eq!(fake.hits(), 1);
}

#[tokio::test(start_paused = true)]
async fn dropping_the_last_clone_ends_polling() {
  let fake = Fake::new([]);
  let client = polling(&fake).await;
  let clone = client.clone();
  drop(client);
  sleep(ONE_POLL).await;
  assert_eq!(fake.hits(), 2, "a clone is still in use");
  drop(clone);
  sleep(ONE_POLL * 5).await;
  assert_eq!(fake.hits(), 2);
}

#[test]
fn polling_starts_again_on_a_new_runtime() {
  let fake = Fake::new([("A", "1")]);
  let runtime = || {
    tokio::runtime::Builder::new_current_thread()
      .enable_all()
      .start_paused(true)
      .build()
      .unwrap()
  };
  // The first runtime takes its background task along when it ends.
  let client = runtime().block_on(polling(&fake));
  fake.set([("A", "2")]);
  runtime().block_on(async {
    client.load().await.unwrap();
    sleep(ONE_POLL).await;
  });
  assert_eq!(client.get("A").as_deref(), Some("2"));
}
