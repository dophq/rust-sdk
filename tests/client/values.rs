use crate::support::fake::Fake;
use dopbase::ErrorKind;

#[tokio::test]
async fn reading_before_load_finds_nothing() {
  let client = Fake::new([("A", "1")]).builder().build().unwrap();
  assert_eq!(client.get("A"), None);
  assert!(!client.has("A"));
  assert!(client.all().is_empty());
  let error = client.require("A").unwrap_err();
  assert_eq!(error.kind(), ErrorKind::NotLoaded);
}

#[tokio::test]
async fn require_names_a_key_that_is_not_set() {
  let fake = Fake::new([("EMPTY", "")]);
  let client = fake.builder().build().unwrap();
  client.load().await.unwrap();
  assert_eq!(client.require("EMPTY").unwrap(), "", "empty is a value");
  let error = client.require("STRIPE_KEY").unwrap_err();
  assert_eq!(error.kind(), ErrorKind::KeyMissing);
  assert_eq!(error.to_string(), "STRIPE_KEY isn't set in \"production\".");
}

#[tokio::test]
async fn defaults_fill_the_gaps_only() {
  let fake = Fake::new([("A", "server"), ("EMPTY", "")]);
  let client = fake
    .builder()
    .defaults([("A", "default"), ("EMPTY", "default"), ("B", "default")])
    .build()
    .unwrap();
  client.load().await.unwrap();
  let all = client.all();
  let pairs: Vec<_> = all.iter().collect();
  assert_eq!(pairs, [("A", "server"), ("B", "default"), ("EMPTY", "")]);
}
