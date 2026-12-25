use dopbase::{blocking, testing::TestServer};

#[tokio::test]
async fn a_test_can_change_the_values_and_see_the_listener_run() {
  let server = TestServer::new([("FLAG", "off")]);
  let client = server.client().unwrap();
  client.load().await.unwrap();
  let (sender, receiver) = std::sync::mpsc::channel();
  client.on_change(move |values, changes| {
    let flag = values.get("FLAG").unwrap().to_owned();
    sender.send((flag, changes.changed.clone())).unwrap();
  });
  client.refresh().await.unwrap();
  assert!(receiver.try_recv().is_err(), "nothing changed yet");
  server.set([("FLAG", "on")]);
  assert_eq!(client.refresh().await.unwrap().revision, "test-2");
  assert_eq!(
    receiver.try_recv().unwrap(),
    ("on".to_owned(), vec!["FLAG".to_owned()])
  );
}

#[test]
fn it_serves_the_blocking_client() {
  let server = TestServer::new([("FLAG", "off")]);
  let client = blocking::Client::new(server.builder()).unwrap();
  client.load().unwrap();
  assert_eq!(client.get("FLAG").as_deref(), Some("off"));
  assert_eq!(client.snapshot().unwrap().project, "test-project");
}
