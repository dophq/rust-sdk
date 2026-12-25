use crate::support::fake::{Answer, Fake};
use dopbase::{TransportErrorKind, blocking::Client};
use std::{sync::mpsc, time::Duration};

fn client(fake: &Fake) -> Client {
  Client::new(fake.builder()).unwrap()
}

#[test]
fn it_loads_and_refreshes_without_a_runtime() {
  let fake = Fake::new([("A", "1")]);
  let secrets = client(&fake);
  secrets.load().unwrap();
  assert_eq!(secrets.require("A").unwrap(), "1");
  fake.set([("A", "2")]);
  assert_eq!(secrets.refresh().unwrap().revision, "r2");
  assert_eq!(secrets.get("A").as_deref(), Some("2"));
}

#[test]
fn a_failed_load_returns_its_error() {
  let fake = Fake::new([]);
  fake.answer(Answer::Fail(TransportErrorKind::Refused));
  assert_eq!(
    client(&fake).load().unwrap_err().code(),
    "CONNECTION_REFUSED"
  );
}

#[tokio::test]
async fn in_async_code_it_returns_an_error_and_can_be_dropped() {
  let secrets = client(&Fake::new([]));
  assert_eq!(secrets.load().unwrap_err().code(), "BLOCKING_IN_ASYNC");
  assert_eq!(secrets.refresh().unwrap_err().code(), "BLOCKING_IN_ASYNC");
  drop(secrets);
}

#[test]
fn a_listener_that_blocks_gets_an_error_instead_of_a_deadlock() {
  let fake = Fake::new([("A", "1")]);
  let secrets = client(&fake);
  secrets.load().unwrap();
  let (sender, receiver) = mpsc::channel();
  let inside = secrets.clone();
  secrets.on_change(move |_, _| sender.send(inside.refresh().map(|_| ())).unwrap());
  fake.set([("A", "2")]);
  secrets.refresh().unwrap();
  let result = receiver.recv_timeout(Duration::from_secs(5));
  let error = result.expect("the listener has to finish").unwrap_err();
  assert_eq!(error.code(), "BLOCKING_IN_ASYNC");
}
