use crate::support::{
  fake::{Answer, Fake, refusal},
  store::SharedStore,
};
use dopbase::{BoxFuture, ErrorKind, Refresh, Source, Store, StoreError, TransportErrorKind};
use std::time::{Duration, SystemTime};

/// A store holding `A=1`, as an earlier run of the program left it.
async fn earlier_run(fake: &Fake) -> SharedStore {
  let store = SharedStore::default();
  let client = fake.builder().fallback(store.clone()).build().unwrap();
  client.load().await.unwrap();
  store
}

const DOWN: Answer = Answer::Fail(TransportErrorKind::Refused);

#[tokio::test]
async fn load_fetches_once() {
  let fake = Fake::new([("A", "1")]);
  let client = fake.builder().build().unwrap();
  assert_eq!(fake.hits(), 0, "building a client makes no request");
  client.load().await.unwrap();
  client.load().await.unwrap();
  assert_eq!(fake.hits(), 1);
}

#[tokio::test]
async fn the_snapshot_describes_what_was_loaded() {
  let fake = Fake::new([]);
  let client = fake.builder().build().unwrap();
  assert_eq!(client.snapshot(), None);
  let before = SystemTime::now();
  client.load().await.unwrap();
  let snapshot = client.snapshot().unwrap();
  assert_eq!(
    (
      snapshot.project.as_str(),
      snapshot.project_id.as_str(),
      snapshot.environment.as_str(),
      snapshot.environment_id.as_str(),
      snapshot.revision.as_str()
    ),
    ("shop", "prj_1", "production", "env_1", "r1")
  );
  assert_eq!((snapshot.source, snapshot.stale), (Source::Live, false));
  assert!(snapshot.fetched_at >= before && snapshot.fetched_at <= SystemTime::now());
}

#[tokio::test]
async fn callers_at_the_same_time_share_one_request() {
  let fake = Fake::new([("A", "1")]);
  fake.delay(Duration::from_millis(20));
  let client = fake.builder().build().unwrap();
  let (one, two) = tokio::join!(client.load(), client.load());
  one.and(two).unwrap();
  assert_eq!(fake.hits(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_gives_up_does_not_fail_the_others() {
  let fake = Fake::new([("A", "1")]);
  fake.delay(Duration::from_secs(2));
  let client = fake.builder().build().unwrap();
  let impatient = tokio::time::timeout(Duration::from_secs(1), client.load());
  let (gave_up, loaded) = tokio::join!(impatient, client.load());
  assert!(gave_up.is_err());
  loaded.unwrap();
  assert_eq!(fake.hits(), 1);
}

#[tokio::test]
async fn load_can_be_tried_again_after_it_failed() {
  let fake = Fake::new([("A", "1")]);
  fake.next(DOWN);
  let client = fake.builder().build().unwrap();
  client.load().await.unwrap_err();
  client.load().await.unwrap();
  assert_eq!(client.get("A").as_deref(), Some("1"));
}

#[test]
fn load_without_a_tokio_runtime_says_what_to_use() {
  let client = Fake::new([]).builder().build().unwrap();
  let mut load = std::pin::pin!(client.load());
  let mut context = std::task::Context::from_waker(std::task::Waker::noop());
  let std::task::Poll::Ready(Err(error)) = load.as_mut().poll(&mut context) else {
    panic!("load has to fail at once");
  };
  assert_eq!(error.code(), "RUNTIME_MISSING");
}

#[tokio::test]
async fn an_outage_is_bridged_with_the_stored_copy() {
  let fake = Fake::new([("A", "1")]);
  let store = earlier_run(&fake).await;
  fake.answer(DOWN);
  let client = fake.builder().fallback(store).build().unwrap();
  client.load().await.unwrap();
  assert_eq!(client.get("A").as_deref(), Some("1"));
  let snapshot = client.snapshot().unwrap();
  assert_eq!((snapshot.source, snapshot.stale), (Source::Store, true));
}

#[tokio::test]
async fn a_refused_token_never_gets_the_stored_copy() {
  let fake = Fake::new([("A", "1")]);
  let store = earlier_run(&fake).await;
  fake.answer(refusal(401, "TOKEN_INVALID"));
  let client = fake.builder().fallback(store).build().unwrap();
  assert_eq!(client.load().await.unwrap_err().kind(), ErrorKind::Auth);
  assert_eq!(client.get("A"), None);
}

#[tokio::test]
async fn a_copy_older_than_the_limit_is_not_used() {
  let fake = Fake::new([("A", "1")]);
  let store = earlier_run(&fake).await;
  fake.answer(DOWN);
  tokio::time::sleep(Duration::from_millis(20)).await;
  let client = fake
    .builder()
    .fallback(store)
    .fallback_max_age(Duration::from_millis(5))
    .build()
    .unwrap();
  assert_eq!(
    client.load().await.unwrap_err().code(),
    "CONNECTION_REFUSED"
  );
}

#[tokio::test]
async fn a_copy_of_another_environment_is_not_used() {
  let fake = Fake::new([("A", "1")]);
  let store = earlier_run(&fake).await;
  fake.answer(DOWN);
  let client = |env: &str| {
    fake
      .builder()
      .fallback(store.clone())
      .env(env)
      .build()
      .unwrap()
  };
  client("shop/staging").load().await.unwrap_err();
  client("env_2").load().await.unwrap_err();
  client("shop/production").load().await.unwrap();
  client("env_1").load().await.unwrap();
}

#[tokio::test]
async fn a_cold_start_checks_the_copy_instead_of_downloading_again() {
  let fake = Fake::new([("A", "1")]);
  let store = earlier_run(&fake).await;
  let client = fake.builder().fallback(store).build().unwrap();
  client.load().await.unwrap();
  assert_eq!(fake.requests()[1].header("if-none-match"), Some("\"r1\""));
  assert_eq!(client.get("A").as_deref(), Some("1"));
  assert_eq!(client.snapshot().unwrap().source, Source::Live);
}

#[tokio::test]
async fn a_store_that_fails_does_not_stop_the_program() {
  struct Broken;
  impl Store for Broken {
    fn get<'a>(
      &'a self,
      _key: &'a str,
    ) -> BoxFuture<'a, Result<Option<Vec<u8>>, StoreError>> {
      Box::pin(async { Err("disk on fire".into()) })
    }

    fn set<'a>(
      &'a self,
      _key: &'a str,
      _value: Vec<u8>,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
      Box::pin(async { Err("disk on fire".into()) })
    }
  }
  let fake = Fake::new([("A", "1")]);
  let client = fake.builder().fallback(Broken).build().unwrap();
  client.load().await.unwrap();
  assert_eq!(client.get("A").as_deref(), Some("1"));
}

#[tokio::test]
async fn a_store_that_panics_stops_neither_loads_nor_listeners() {
  struct Panics;
  impl Store for Panics {
    fn get<'a>(
      &'a self,
      _key: &'a str,
    ) -> BoxFuture<'a, Result<Option<Vec<u8>>, StoreError>> {
      panic!("a bug before the future")
    }

    fn set<'a>(
      &'a self,
      _key: &'a str,
      _value: Vec<u8>,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
      Box::pin(async { panic!("a bug inside the future") })
    }
  }
  let fake = Fake::new([("A", "1")]);
  let client = fake.builder().fallback(Panics).build().unwrap();
  client.load().await.unwrap();
  let (sender, receiver) = std::sync::mpsc::channel();
  client.on_change(move |values, _| sender.send(values.get("A").map(str::to_owned)).unwrap());
  fake.set([("A", "2")]);
  client.refresh().await.unwrap();
  assert_eq!(receiver.try_recv().unwrap().as_deref(), Some("2"));
}

/// Never answers a read, or never a write.
struct Hanging {
  read: bool,
}

impl Store for Hanging {
  fn get<'a>(
    &'a self,
    _key: &'a str,
  ) -> BoxFuture<'a, Result<Option<Vec<u8>>, StoreError>> {
    if self.read {
      return Box::pin(std::future::pending());
    }
    Box::pin(async { Ok(None) })
  }

  fn set<'a>(
    &'a self,
    _key: &'a str,
    _value: Vec<u8>,
  ) -> BoxFuture<'a, Result<(), StoreError>> {
    if self.read {
      return Box::pin(async { Ok(()) });
    }
    Box::pin(std::future::pending())
  }
}

#[tokio::test(start_paused = true)]
async fn a_store_that_never_answers_delays_a_load_by_the_timeout() {
  for read in [true, false] {
    let builder = Fake::new([("A", "1")]).builder();
    let client = builder
      .timeout(Duration::from_secs(3))
      .fallback(Hanging { read })
      .build()
      .unwrap();
    let start = tokio::time::Instant::now();
    let loaded = tokio::time::timeout(Duration::from_secs(60), client.load()).await;
    loaded.expect("load has to finish").unwrap();
    assert_eq!(start.elapsed().as_secs(), 3, "read: {read}");
    assert_eq!(client.get("A").as_deref(), Some("1"));
  }
}

#[tokio::test(start_paused = true)]
async fn closing_ends_the_wait_for_a_store() {
  let builder = Fake::new([]).builder();
  let client = builder.fallback(Hanging { read: true }).build().unwrap();
  let start = tokio::time::Instant::now();
  let (loaded, ()) = tokio::join!(client.load(), async {
    tokio::task::yield_now().await;
    client.close();
  });
  assert_eq!(loaded.unwrap_err().code(), "ABORTED");
  assert_eq!(start.elapsed(), Duration::ZERO);
}

#[tokio::test]
async fn closing_cancels_a_load_in_progress() {
  let fake = Fake::new([]);
  fake.answer(Answer::Hang);
  let client = fake.builder().refresh(Refresh::Poll).build().unwrap();
  let closer = client.clone();
  let (loaded, ()) = tokio::join!(client.load(), async {
    tokio::task::yield_now().await;
    closer.close();
  });
  assert_eq!(loaded.unwrap_err().code(), "ABORTED");
}

#[tokio::test]
async fn a_closed_client_keeps_its_values_and_loads_no_more() {
  let fake = Fake::new([("A", "1")]);
  let client = fake.builder().build().unwrap();
  client.load().await.unwrap();
  client.clone().close();
  assert_eq!(client.get("A").as_deref(), Some("1"));
  assert_eq!(client.load().await.unwrap_err().kind(), ErrorKind::Closed);
  assert_eq!(
    client.refresh().await.unwrap_err().kind(),
    ErrorKind::Closed
  );
}
