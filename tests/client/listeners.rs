use crate::support::fake::{Answer, Fake};
use dopbase::{Client, Refresh, TransportErrorKind};
use std::{
  future::Future,
  sync::{Arc, Mutex, mpsc},
  task::{Context, Waker},
  thread,
  time::Duration,
};

type Log = Arc<Mutex<Vec<String>>>;

/// A loaded client, and a log for its listeners to write to.
async fn loaded(fake: &Fake) -> (Client, Log) {
  let client = fake.builder().build().unwrap();
  client.load().await.unwrap();
  (client, Log::default())
}

#[tokio::test]
async fn on_change_gets_the_new_values_and_the_keys_that_changed() {
  let fake = Fake::new([("SAME", "0"), ("EDITED", "1"), ("GONE", "2")]);
  let (client, log) = loaded(&fake).await;
  let seen = Arc::clone(&log);
  client.on_change(move |values, changes| {
    let edited = values.get("EDITED").unwrap();
    seen.lock().unwrap().push(format!(
      "{edited} {:?} {:?} {:?}",
      changes.added, changes.changed, changes.removed
    ));
  });
  fake.set([("SAME", "0"), ("EDITED", "9"), ("NEW", "3")]);
  client.refresh().await.unwrap();
  assert_eq!(*log.lock().unwrap(), [r#"9 ["NEW"] ["EDITED"] ["GONE"]"#]);
}

#[tokio::test]
async fn on_change_is_quiet_when_a_new_revision_has_the_same_values() {
  let fake = Fake::new([("A", "1")]);
  let (client, log) = loaded(&fake).await;
  let seen = Arc::clone(&log);
  client.on_change(move |_, _| seen.lock().unwrap().push("called".to_owned()));
  fake.set([("A", "1")]);
  assert_eq!(client.refresh().await.unwrap().revision, "r2");
  assert!(log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn on_change_of_hears_about_its_keys_only() {
  let fake = Fake::new([("A", "1"), ("B", "1")]);
  let (client, log) = loaded(&fake).await;
  let seen = Arc::clone(&log);
  client.on_change_of(["B", "C"], move |values, _| {
    let value = values.get("B").unwrap_or("gone");
    seen.lock().unwrap().push(value.to_owned());
  });
  fake.set([("A", "2"), ("B", "1")]);
  client.refresh().await.unwrap();
  fake.set([("A", "2"), ("B", "2")]);
  client.refresh().await.unwrap();
  fake.set([("A", "2")]);
  client.refresh().await.unwrap();
  assert_eq!(*log.lock().unwrap(), ["2", "gone"]);
}

#[tokio::test]
async fn a_stopped_listener_is_not_called_and_a_dropped_handle_changes_nothing() {
  let fake = Fake::new([("A", "1")]);
  let (client, log) = loaded(&fake).await;
  let add = |name: &'static str| {
    let seen = Arc::clone(&log);
    client.on_change(move |_, _| seen.lock().unwrap().push(name.to_owned()))
  };
  let stopped = add("stopped");
  drop(add("dropped"));
  stopped.stop();
  fake.set([("A", "2")]);
  client.refresh().await.unwrap();
  assert_eq!(*log.lock().unwrap(), ["dropped"]);
}

#[tokio::test]
async fn a_listener_that_panics_does_not_stop_the_next_one() {
  let fake = Fake::new([("A", "1")]);
  let (client, log) = loaded(&fake).await;
  client.on_change(|_, _| panic!("a bug in the listener"));
  let seen = Arc::clone(&log);
  client.on_change(move |_, _| seen.lock().unwrap().push("called".to_owned()));
  fake.set([("A", "2")]);
  client.refresh().await.unwrap();
  assert_eq!(*log.lock().unwrap(), ["called"]);
}

#[test]
fn a_listener_may_use_the_client() {
  let (sender, receiver) = mpsc::channel();
  // On a thread of its own, so a deadlock fails the test instead of hanging it.
  thread::spawn(move || {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
      let fake = Fake::new([("A", "1")]);
      let (client, _) = loaded(&fake).await;
      let inside = client.clone();
      client.on_change(move |_, _| {
        inside.on_error(|_| {});
        sender.send(inside.get("A")).unwrap();
      });
      fake.set([("A", "2")]);
      client.refresh().await.unwrap();
    });
  });
  let seen = receiver.recv_timeout(Duration::from_secs(5));
  assert_eq!(seen.expect("a deadlock").as_deref(), Some("2"));
}

#[tokio::test]
async fn a_refresh_that_a_listener_starts_is_a_new_one() {
  let fake = Fake::new([("A", "1")]);
  let (client, _) = loaded(&fake).await;
  let (sender, receiver) = mpsc::channel();
  let (inside, server) = (client.clone(), fake.clone());
  client.on_change_of(["A"], move |_, _| {
    server.set([("B", "newer")]);
    let client = inside.clone();
    let mut refresh = Box::pin(async move { client.refresh().await });
    // One poll sends the request, or joins the one that is calling this.
    let mut context = Context::from_waker(Waker::noop());
    assert!(refresh.as_mut().poll(&mut context).is_pending());
    let _ = sender.send(refresh);
  });
  fake.set([("A", "2")]);
  client.refresh().await.unwrap();
  receiver.try_recv().unwrap().await.unwrap();
  assert_eq!(client.get("B").as_deref(), Some("newer"));
}

#[tokio::test(start_paused = true)]
async fn closing_drops_the_listeners() {
  let fake = Fake::new([("A", "1")]);
  let client = fake.builder().refresh(Refresh::Poll).build().unwrap();
  client.load().await.unwrap();
  let held = Arc::new(());
  let inside = Arc::clone(&held);
  client.on_error(move |_| drop(Arc::clone(&inside)));
  fake.answer(Answer::Fail(TransportErrorKind::Reset));
  client.close();
  assert_eq!(Arc::strong_count(&held), 1);
}

#[test]
fn removing_a_listener_may_run_code_that_uses_the_client() {
  struct ReadsOnDrop(Client);
  impl Drop for ReadsOnDrop {
    fn drop(&mut self) {
      self.0.get("A");
    }
  }
  for close in [true, false] {
    let (sender, receiver) = mpsc::channel();
    // On a thread of its own, so a deadlock fails the test instead of hanging it.
    thread::spawn(move || {
      let client = Fake::new([]).builder().build().unwrap();
      let captured = ReadsOnDrop(client.clone());
      let subscription = client.on_change(move |_, _| {
        let _ = &captured;
      });
      if close {
        client.close();
      } else {
        subscription.stop();
      }
      sender.send(()).unwrap();
    });
    let done = receiver.recv_timeout(Duration::from_secs(5));
    assert!(done.is_ok(), "a deadlock, close: {close}");
  }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listeners_hear_about_changes_in_order() {
  let fake = Fake::new([("A", "1")]);
  let (client, log) = loaded(&fake).await;
  let (started, first_change) = mpsc::channel();
  client.on_change(move |values, _| {
    if values.get("A") == Some("2") {
      started.send(()).unwrap();
      // Long enough for the second change to overtake this one if it could.
      thread::sleep(Duration::from_millis(200));
    }
  });
  let seen = Arc::clone(&log);
  client.on_change(move |values, _| {
    seen
      .lock()
      .unwrap()
      .push(values.get("A").unwrap().to_owned());
  });
  fake.set([("A", "2")]);
  let refreshing = client.clone();
  let first = tokio::spawn(async move { refreshing.refresh().await });
  tokio::task::block_in_place(|| first_change.recv_timeout(Duration::from_secs(5))).unwrap();
  fake.set([("A", "3")]);
  client.refresh().await.unwrap();
  first.await.unwrap().unwrap();
  assert_eq!(*log.lock().unwrap(), ["2", "3"]);
}
