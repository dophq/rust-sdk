//! Printing anything the SDK hands out must not leak a secret.

use crate::support::{
  fake::{Answer, Fake, envelope},
  token,
};
use dopbase::HttpResponse;

#[tokio::test]
async fn debug_output_shows_neither_values_nor_the_token() {
  let fake = Fake::new([("API_KEY", "hunter2")]);
  let builder = fake.builder().defaults([("OTHER", "hunter2")]);
  let mut printed = format!("{builder:?}");
  let client = builder.build().unwrap();
  client.load().await.unwrap();
  let body = envelope(&[("API_KEY".to_owned(), "hunter2".to_owned())], "r1");
  let response = HttpResponse::new(200, body.to_string());
  printed.push_str(&format!(
    "{client:?} {:?} {:?} {:?} {response:?}",
    client.all(),
    client.snapshot(),
    fake.requests(),
  ));
  assert!(!printed.contains("hunter2"), "{printed}");
  assert!(!printed.contains(&token()), "{printed}");
  assert!(printed.contains("dbs_***") && printed.contains("API_KEY"));
}

#[tokio::test]
async fn an_error_shows_neither_the_body_nor_the_token() {
  let fake = Fake::new([]);
  fake.answer(Answer::Http(HttpResponse::new(200, "hunter2")));
  let error = fake.builder().build().unwrap().load().await.unwrap_err();
  let printed = format!("{error} {error:?}");
  assert!(!printed.contains("hunter2"), "{printed}");
  assert!(!printed.contains(&token()), "{printed}");
}
