//! The encrypted copy, through what a store is given and gives back.

use crate::support::{
  fake::{Answer, Fake},
  store::{SharedStore, Written},
  token,
};
use base64::{Engine, prelude::BASE64_STANDARD};
use dopbase::{BoxFuture, ErrorKind, MemoryStore, Source, Store, StoreError, TransportErrorKind};
use serde_json::Value;
use std::time::{Duration, UNIX_EPOCH};

const FOREVER: Duration = Duration::from_secs(1 << 32);

fn down() -> Fake {
  let fake = Fake::new([]);
  fake.answer(Answer::Fail(TransportErrorKind::Refused));
  fake
}

/// A store that a client of a healthy server has written to.
async fn filled() -> SharedStore {
  let store = SharedStore::default();
  let fake = Fake::new([("API_KEY", "sk_live_1")]);
  let client = fake.builder().fallback(store.clone()).build().unwrap();
  client.load().await.unwrap();
  store
}

#[tokio::test]
async fn a_copy_the_node_sdk_wrote_can_be_read() {
  let fixture: Value =
    serde_json::from_str(include_str!("fixtures/node-stored-copy.json")).unwrap();
  let text = |name: &str| fixture[name].as_str().unwrap();
  let blob = BASE64_STANDARD.decode(text("blob")).unwrap();
  let store = MemoryStore::new();
  store.set(text("id"), blob).await.unwrap();

  let client = down()
    .builder()
    .server(text("server"))
    .token(text("token"))
    .fallback(store)
    .fallback_max_age(FOREVER)
    .build()
    .unwrap();
  client.load().await.unwrap();
  let snapshot = client.snapshot().unwrap();
  assert_eq!(snapshot.source, Source::Store);
  assert_eq!(snapshot.revision, "rev-fixture-1");
  let written = snapshot.fetched_at.duration_since(UNIX_EPOCH).unwrap();
  assert_eq!(written.as_secs(), 1_797_657_640);
  let all = client.all();
  assert_eq!(
    all.iter().collect::<Vec<_>>(),
    [
      ("DATABASE_URL", "postgres://fixture"),
      ("GREETING", "héllo wörld")
    ]
  );
}

#[tokio::test]
async fn the_copy_shows_neither_secrets_nor_the_token() {
  let Written { key, blob } = filled().await.written();
  let text = String::from_utf8_lossy(&blob);
  assert!(!text.contains("API_KEY") && !text.contains("sk_live_1"));
  assert!(!key.contains(&token()));
}

#[tokio::test]
async fn every_copy_has_a_new_iv() {
  // The first 12 bytes. The rest differs anyway, since it holds the time.
  let (one, two) = (filled().await.written().blob, filled().await.written().blob);
  assert_ne!(one[..12], two[..12]);
}

#[tokio::test]
async fn a_changed_copy_is_not_used() {
  let store = filled().await;
  let Written { key, mut blob } = store.written();
  *blob.last_mut().unwrap() ^= 1;
  store.set(&key, blob).await.unwrap();
  let client = down().builder().fallback(store).build().unwrap();
  let error = client.load().await.unwrap_err();
  assert_eq!(error.code(), "CONNECTION_REFUSED");
}

#[tokio::test]
async fn a_copy_cannot_be_read_with_another_token() {
  let store = filled().await;
  let blob = store.written().blob;
  let other = down();
  let stolen = AnyKey(blob);
  let client = other
    .builder()
    .token(format!("dbs_{}", "b".repeat(43)))
    .fallback(stolen)
    .build()
    .unwrap();
  let error = client.load().await.unwrap_err();
  assert_eq!(error.kind(), ErrorKind::Network);
}

/// Gives the same bytes for every key.
struct AnyKey(Vec<u8>);

impl Store for AnyKey {
  fn get<'a>(
    &'a self,
    _key: &'a str,
  ) -> BoxFuture<'a, Result<Option<Vec<u8>>, StoreError>> {
    Box::pin(async { Ok(Some(self.0.clone())) })
  }

  fn set<'a>(
    &'a self,
    _key: &'a str,
    _value: Vec<u8>,
  ) -> BoxFuture<'a, Result<(), StoreError>> {
    Box::pin(async { Ok(()) })
  }
}
