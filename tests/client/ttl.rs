//! `Refresh::Ttl` compares wall-clock times, so these wait for real.

use crate::support::{
  fake::{Answer, Fake, refusal},
  store::{SharedStore, Written},
  token,
};
use aes_gcm::{
  Aes256Gcm, KeyInit, Nonce,
  aead::{Aead, Payload},
};
use dopbase::{ErrorKind, Refresh, Source, Store, TransportErrorKind};
use serde_json::{Value, json};
use std::{
  sync::{Arc, Mutex},
  time::Duration,
};
use tokio::time::sleep;

const TTL: Duration = Duration::from_millis(300);
const PAST_TTL: Duration = Duration::from_millis(350);
const DOWN: Answer = Answer::Fail(TransportErrorKind::Refused);

#[tokio::test]
async fn load_checks_again_only_after_the_ttl() {
  let fake = Fake::new([("A", "1")]);
  let client = fake
    .builder()
    .refresh(Refresh::Ttl)
    .ttl(TTL)
    .build()
    .unwrap();
  client.load().await.unwrap();
  fake.set([("A", "2")]);
  client.load().await.unwrap();
  assert_eq!(client.get("A").as_deref(), Some("1"));
  sleep(PAST_TTL).await;
  client.load().await.unwrap();
  assert_eq!(client.get("A").as_deref(), Some("2"));
  // A 304 has to restart the ttl as well.
  sleep(PAST_TTL).await;
  client.load().await.unwrap();
  client.load().await.unwrap();
  assert_eq!(fake.hits(), 3);
}

#[tokio::test]
async fn an_outage_is_reported_once_per_ttl_and_never_fails_a_load() {
  let fake = Fake::new([("A", "1")]);
  let client = fake
    .builder()
    .refresh(Refresh::Ttl)
    .ttl(TTL)
    .build()
    .unwrap();
  let errors = Arc::new(Mutex::new(Vec::new()));
  let seen = Arc::clone(&errors);
  client.on_error(move |error| seen.lock().unwrap().push(error.code().to_owned()));
  client.load().await.unwrap();
  fake.answer(DOWN);
  sleep(PAST_TTL).await;
  client.load().await.unwrap();
  client.load().await.unwrap();
  assert_eq!(*errors.lock().unwrap(), ["CONNECTION_REFUSED"]);
  assert_eq!(client.get("A").as_deref(), Some("1"));
  sleep(PAST_TTL).await;
  client.load().await.unwrap();
  assert_eq!(fake.hits(), 3);
}

#[tokio::test]
async fn a_cold_start_within_the_ttl_needs_no_request() {
  let fake = Fake::new([("A", "1")]);
  let store = SharedStore::default();
  let client = |ttl| {
    fake
      .builder()
      .refresh(Refresh::Ttl)
      .ttl(ttl)
      .fallback(store.clone())
      .build()
      .unwrap()
  };
  client(Duration::from_secs(60)).load().await.unwrap();
  let cold = client(Duration::from_secs(60));
  cold.load().await.unwrap();
  assert_eq!(fake.hits(), 1);
  assert_eq!(cold.get("A").as_deref(), Some("1"));
  assert_eq!(cold.snapshot().unwrap().source, Source::Store);

  client(Duration::ZERO).load().await.unwrap();
  assert_eq!(fake.hits(), 2, "an expired copy has to be checked");
}

#[tokio::test]
async fn a_first_refresh_asks_the_server_even_within_the_ttl() {
  let fake = Fake::new([("A", "1")]);
  let store = SharedStore::default();
  let builder = fake.builder().refresh(Refresh::Ttl).fallback(store);
  builder.clone().build().unwrap().load().await.unwrap();
  fake.set([("A", "2")]);
  let cold = builder.build().unwrap();
  let snapshot = cold.refresh().await.unwrap();
  assert_eq!(
    (snapshot.revision.as_str(), snapshot.source),
    ("r2", Source::Live)
  );
  assert_eq!(cold.get("A").as_deref(), Some("2"));
}

#[tokio::test]
async fn a_first_refresh_in_an_outage_returns_the_copy_as_stale() {
  let fake = Fake::new([("A", "1")]);
  let store = SharedStore::default();
  let builder = fake.builder().refresh(Refresh::Ttl).fallback(store);
  builder.clone().build().unwrap().load().await.unwrap();
  fake.answer(DOWN);
  for ttl in [Duration::from_secs(60), Duration::ZERO] {
    let cold = builder.clone().ttl(ttl).build().unwrap();
    let snapshot = cold.refresh().await.unwrap();
    assert_eq!((snapshot.source, snapshot.stale), (Source::Store, true));
  }
  fake.answer(refusal(401, "TOKEN_INVALID"));
  let refused = builder.build().unwrap().refresh().await;
  assert_eq!(refused.unwrap_err().kind(), ErrorKind::Auth);
}

/// A copy of `A=1` from before the clock went back: its time is in 2100.
async fn copy_from_the_future(fake: &Fake) -> SharedStore {
  let store = SharedStore::default();
  let client = fake.builder().fallback(store.clone()).build().unwrap();
  client.load().await.unwrap();
  let Written { key, blob } = store.written();

  let mut secret = [0; 32];
  hkdf::Hkdf::<sha2::Sha256>::new(Some(b"dopbase-sdk-cache-v1"), token().as_bytes())
    .expand(b"https://dopbase.test", &mut secret)
    .unwrap();
  let cipher = Aes256Gcm::new(&secret.into());
  let nonce = Nonce::from(*blob.first_chunk::<12>().unwrap());
  let aad = b"dopbase-sdk-record-v1";
  let msg = &blob[12..];
  let plain = cipher.decrypt(&nonce, Payload { msg, aad }).unwrap();
  let mut record: Value = serde_json::from_slice(&plain).unwrap();
  record["fetchedAt"] = json!(4_102_444_800_000_u64);
  let msg = record.to_string();
  let msg = msg.as_bytes();
  let sealed = cipher.encrypt(&nonce, Payload { msg, aad }).unwrap();
  store
    .set(&key, [nonce.as_slice(), &sealed].concat())
    .await
    .unwrap();
  store
}

#[tokio::test]
async fn a_copy_from_the_future_is_checked_on_a_cold_start() {
  let fake = Fake::new([("A", "1")]);
  let store = copy_from_the_future(&fake).await;
  fake.set([("A", "2")]);
  let builder = fake.builder().refresh(Refresh::Ttl).fallback(store);
  let client = builder.build().unwrap();
  client.load().await.unwrap();
  assert_eq!(client.get("A").as_deref(), Some("2"));
}

#[tokio::test]
async fn values_from_the_future_are_checked_after_the_ttl() {
  let fake = Fake::new([("A", "1")]);
  let store = copy_from_the_future(&fake).await;
  let builder = fake.builder().refresh(Refresh::Ttl).ttl(TTL);
  let client = builder.fallback(store).build().unwrap();
  fake.next(DOWN);
  client.load().await.unwrap();
  assert_eq!(client.get("A").as_deref(), Some("1"), "the copy bridges it");
  fake.set([("A", "2")]);
  sleep(PAST_TTL).await;
  client.load().await.unwrap();
  assert_eq!(client.get("A").as_deref(), Some("2"));
}
