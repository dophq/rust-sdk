use super::{
  Source, Values,
  changes::ChangeSet,
  listeners::Notice,
  state::{Held, Inner, State},
};
use crate::{
  cache::record::StoredState,
  config::Mode,
  error::{Error, ErrorKind, Issue, code},
  http::api::{Fetched, random_fraction, unexpected_304},
  store::StoreError,
};
use std::{
  future::poll_fn,
  panic::{AssertUnwindSafe, catch_unwind},
  pin::pin,
  sync::{Arc, Weak},
  task::Poll,
  time::{Duration, SystemTime},
};
use tokio::{
  runtime::Handle,
  sync::watch,
  time::{sleep, timeout},
};

const MAX_POLL_BACKOFF: Duration = Duration::from_secs(30 * 60);
/// A 304 only moves `fetched_at`, which polling reads only for
/// `fallback_max_age`, so writing the copy hourly is enough.
const POLL_PERSIST_UNCHANGED: Duration = Duration::from_secs(60 * 60);

type Outcome = Option<Result<(), Error>>;

#[derive(Clone, Copy)]
pub(super) enum Task {
  /// The first load: the stored copy, then the server.
  Load,
  /// A check with the server for changes.
  Check,
}

/// One request shared by every caller that asks while it runs. It runs in its
/// own task, so a caller that gives up doesn't fail the others.
#[derive(Clone)]
pub(super) struct Flight(watch::Receiver<Outcome>);

impl Flight {
  /// False once it has an outcome, or when its task is gone without one: a
  /// validator panicked, or the runtime it ran on has shut down.
  fn in_progress(&self) -> bool {
    self.0.borrow().is_none() && self.0.has_changed().is_ok()
  }

  pub async fn wait(mut self) -> Result<(), Error> {
    if let Ok(outcome) = self.0.wait_for(Option::is_some).await
      && let Some(result) = &*outcome
    {
      return result.clone();
    }
    Err(Error::new(
      ErrorKind::Network,
      code::ABORTED,
      "The task loading the secrets ended early: a validator or the transport panicked, or its Tokio runtime shut down.",
    ))
  }
}

impl State {
  fn slot(
    &mut self,
    task: Task,
  ) -> &mut Option<Flight> {
    match task {
      Task::Load => &mut self.loading,
      Task::Check => &mut self.checking,
    }
  }
}

fn age(
  now: SystemTime,
  since: SystemTime,
) -> Duration {
  // Zero when the clock went back.
  now.duration_since(since).unwrap_or_default()
}

/// Whether `since` is less than `limit` ago. A time in the future isn't: after
/// the clock went back, values would count as new until it caught up.
fn is_within(
  now: SystemTime,
  since: SystemTime,
  limit: Duration,
) -> bool {
  now.duration_since(since).is_ok_and(|age| age < limit)
}

fn runtime() -> Result<Handle, Error> {
  Handle::try_current().map_err(|_| {
    Error::config(
      code::RUNTIME_MISSING,
      "dopbase::Client needs a Tokio runtime. Without one, use dopbase::blocking::Client.",
    )
  })
}

impl Inner {
  /// Joins the request in progress, or starts one.
  pub(super) fn fly(
    self: &Arc<Self>,
    state: &mut State,
    task: Task,
  ) -> Result<Flight, Error> {
    let slot = state.slot(task);
    if let Some(flight) = slot.as_ref().filter(|flight| flight.in_progress()) {
      return Ok(flight.clone());
    }
    let handle = runtime()?;
    let (sender, receiver) = watch::channel(None);
    let inner = Arc::clone(self);
    handle.spawn(async move {
      let outcome = match task {
        Task::Load => inner.first_load().await.map(|()| None),
        Task::Check => inner.check().await,
      };
      // Taken while no other check can start, so listeners hear about changes
      // in the order they were accepted.
      let _turn = match &outcome {
        Ok(Some(_)) => Some(inner.notifying.lock().await),
        _ => None,
      };
      // Free the slot before the listeners run, so one that refreshes starts a
      // new request instead of waiting for its own.
      *inner.write().slot(task) = None;
      let result = outcome.map(|notice| {
        if let Some(notice) = notice {
          inner.notify(&notice);
        }
      });
      // Nobody is left to tell when every caller has given up.
      let _ = sender.send(Some(result));
    });
    let flight = Flight(receiver);
    *slot = Some(flight.clone());
    Ok(flight)
  }

  /// Whether `Refresh::Ttl` has to ask the server before serving the values.
  pub(super) fn is_due(
    &self,
    state: &State,
    fetched_at: SystemTime,
  ) -> bool {
    let now = SystemTime::now();
    let ttl = self.config.ttl;
    state.stopped.is_none()
      && !is_within(now, fetched_at, ttl)
      // During an outage, don't make every caller wait out the timeout and the
      // retries again.
      && state.failed_at.is_none_or(|failed_at| !is_within(now, failed_at, ttl))
  }

  async fn first_load(self: &Arc<Self>) -> Result<(), Error> {
    let mut stored = self.read_store().await;
    if self.config.refresh == Mode::Ttl
      && let Some(copy) = stored
        .as_ref()
        .filter(|copy| is_within(SystemTime::now(), copy.fetched_at, self.config.ttl))
    {
      match self.accept_first(copy.clone(), Source::Store) {
        Ok(()) => {
          self.log.debug("using the stored copy");
          return Ok(());
        }
        // Most likely written before the validation changed. Ask the server,
        // without the copy's ETag.
        Err(refused) => {
          self
            .log
            .debug(&format!("ignoring the stored copy: {refused}"));
          stored = None;
        }
      }
    }

    let etag = stored.as_ref().and_then(|copy| copy.etag.clone());
    let failure = match self.fetch(etag.as_deref()).await {
      Ok(fetched) => {
        let now = SystemTime::now();
        let confirmed = match (fetched, stored) {
          (Fetched::Changed { etag, snapshot }, _) => StoredState {
            snapshot,
            etag,
            fetched_at: now,
          },
          (Fetched::Unchanged { etag }, Some(copy)) => {
            self.log.debug("the stored copy is current (304)");
            StoredState {
              snapshot: copy.snapshot,
              etag: Some(etag),
              fetched_at: now,
            }
          }
          (Fetched::Unchanged { .. }, None) => return Err(unexpected_304()),
        };
        self.accept_first(confirmed, Source::Live)?;
        self.persist().await;
        self.start_polling();
        return Ok(());
      }
      Err(failure) => failure,
    };

    let usable = stored.filter(|copy| {
      failure.is_availability()
        && age(SystemTime::now(), copy.fetched_at) <= self.config.fallback_max_age
    });
    let Some(copy) = usable else {
      return Err(failure);
    };
    let written = copy.fetched_at;
    if let Err(refused) = self.accept_first(copy, Source::Store) {
      // The outage is the error worth reporting, not the old copy.
      self
        .log
        .debug(&format!("ignoring the stored copy: {refused}"));
      return Err(failure);
    }
    self.log.warn(&format!(
      "{failure}\nUsing the stored copy from {}.",
      httpdate::fmt_http_date(written)
    ));
    {
      let mut state = self.write();
      state.stale = true;
      // So `Refresh::Ttl` serves this copy for one ttl instead of waiting out
      // the outage again.
      state.failed_at = Some(SystemTime::now());
    }
    self.start_polling();
    Ok(())
  }

  async fn check(self: &Arc<Self>) -> Result<Option<Notice>, Error> {
    let etag = self.read().etag.clone();
    let fetched = self.fetch(etag.as_deref()).await;
    let now = SystemTime::now();
    let fetched = match fetched {
      Ok(fetched) => fetched,
      Err(error) => {
        self.record_failure(&error, now);
        return Err(error);
      }
    };

    let notice = match fetched {
      Fetched::Unchanged { .. } => {
        let mut state = self.write();
        // The server answered, so polling needs no backoff.
        state.failures = 0;
        if state.rejected.is_some() {
          // Still the revision validation refused. The values held are older
          // than the server's.
          state.failed_at = Some(now);
          state.stale = true;
          return Ok(None);
        }
        if let Some(held) = &mut state.held {
          held.stored.fetched_at = now;
          held.source = Source::Live;
        }
        state.failed_at = None;
        state.stale = false;
        let persist = self.config.refresh != Mode::Poll
          || state
            .persisted_at
            .is_none_or(|at| age(now, at) >= POLL_PERSIST_UNCHANGED);
        drop(state);
        self.log.debug("no changes (304)");
        if !persist {
          return Ok(None);
        }
        None
      }
      Fetched::Changed { etag, snapshot } => {
        let next = StoredState {
          snapshot,
          etag,
          fetched_at: now,
        };
        self.accept_next(next, now)?
      }
    };
    self.persist().await;
    Ok(notice)
  }

  async fn fetch(
    &self,
    etag: Option<&str>,
  ) -> Result<Fetched, Error> {
    tokio::select! {
      biased;
      () = until_closed(self.closed.subscribe()) => Err(self.api.aborted()),
      fetched = self.api.fetch(etag) => fetched,
    }
  }

  fn record_failure(
    &self,
    error: &Error,
    now: SystemTime,
  ) {
    let mut state = self.write();
    if state.closed {
      return;
    }
    state.failed_at = Some(now);
    state.stale = true;
    if error.is_access() {
      // A revoked token must not keep pulling. Keep the values, stop asking.
      state.stopped = Some(error.clone());
    } else {
      state.failures = state.failures.saturating_add(1);
    }
  }

  fn checked_values(
    &self,
    next: &StoredState,
  ) -> Result<Values, Error> {
    let mut merged = self.defaults.clone();
    for entry in &next.snapshot.entries {
      merged.insert(entry.key.clone(), entry.value.clone());
    }
    let values: Values = merged.into_iter().collect();
    let mut issues = Vec::new();
    let mut refused = false;
    for validator in &self.validators {
      if let Err(found) = validator(&values) {
        refused = true;
        issues.extend(found);
      }
    }
    if refused {
      return Err(refused_values(&next.snapshot.environment, issues));
    }
    Ok(values)
  }

  fn accept_first(
    &self,
    first: StoredState,
    source: Source,
  ) -> Result<(), Error> {
    let values = self.checked_values(&first)?;
    self.write().hold(first, source, values);
    Ok(())
  }

  /// Makes `next` current, or keeps the old values when validation refuses it.
  fn accept_next(
    &self,
    next: StoredState,
    now: SystemTime,
  ) -> Result<Option<Notice>, Error> {
    let checked = self.checked_values(&next);
    let mut state = self.write();
    state.failures = 0;
    let values = match checked {
      Ok(values) => values,
      Err(refused) => {
        // Don't download the same refused revision again on every check.
        state.etag = next.etag;
        state.rejected = Some(refused.clone());
        state.failed_at = Some(now);
        state.stale = true;
        return Err(refused);
      }
    };
    let changes = ChangeSet::between(&state.values, &values);
    state.hold(next, Source::Live, values.clone());
    state.failed_at = None;
    state.stale = false;
    drop(state);
    if changes.is_empty() {
      return Ok(None);
    }
    self.log.debug(&format!(
      "new revision: {} added, {} changed, {} removed",
      changes.added.len(),
      changes.changed.len(),
      changes.removed.len()
    ));
    Ok(Some(Notice { values, changes }))
  }

  /// Starts the background task, unless one is running already. It can be gone
  /// when the runtime it ran on has shut down.
  pub(super) fn start_polling(self: &Arc<Self>) {
    let mut state = self.write();
    let polling = state.poll.as_ref().is_some_and(|poll| !poll.is_finished());
    if polling || self.config.refresh != Mode::Poll || state.closed || state.stopped.is_some() {
      return;
    }
    if let Ok(handle) = Handle::try_current() {
      let closed = self.closed.subscribe();
      state.poll = Some(handle.spawn(poll(Arc::downgrade(self), closed)));
    }
  }

  /// How long to wait before the next check.
  fn poll_delay(&self) -> Duration {
    let failures = self.read().failures;
    let interval = self.config.interval;
    let base = interval
      .saturating_mul(2_u32.saturating_pow(failures))
      .min(interval.max(MAX_POLL_BACKOFF));
    let jittered = base.as_secs_f64() * (0.9 + random_fraction() * 0.2);
    Duration::try_from_secs_f64(jittered).unwrap_or(base)
  }

  /// Waits for the store as long as for the server, so a store that hangs
  /// can't hold up a healthy server's values. Neither can one that panics.
  async fn ask_store<T>(
    &self,
    answer: impl Future<Output = Result<T, StoreError>>,
  ) -> Result<T, StoreError> {
    tokio::select! {
      biased;
      () = until_closed(self.closed.subscribe()) => Err("the client was closed".into()),
      answer = timeout(self.config.timeout, caught(answer)) => {
        answer.map_err(|_| "the store didn't answer in time")?
      }
    }
  }

  async fn read_store(&self) -> Option<StoredState> {
    let store = self.store.as_ref()?;
    let blob = match self
      .ask_store(async { store.get(&self.keys.id).await })
      .await
    {
      Ok(blob) => blob?,
      Err(error) => {
        self
          .log
          .debug(&format!("couldn't read the stored copy: {error}"));
        return None;
      }
    };
    let Some(copy) = StoredState::open(&self.keys, &blob) else {
      self
        .log
        .debug("ignoring a stored copy that did not decrypt");
      return None;
    };
    // The copy is keyed by server and token only. Never serve it past an
    // expected environment it doesn't match.
    let held = &copy.snapshot;
    if let Some(reference) = &self.config.reference
      && *reference != held.environment_id
      && *reference != format!("{}/{}", held.project, held.environment)
    {
      self.log.debug(&format!(
        "ignoring a stored copy of {}: env is {reference}",
        held.environment
      ));
      return None;
    }
    Some(copy)
  }

  async fn persist(&self) {
    let Some(store) = &self.store else {
      return;
    };
    let sealed = self.read().held.as_ref().and_then(|held| {
      let blob = held.stored.seal(&self.keys)?;
      Some((blob, held.stored.fetched_at))
    });
    let Some((blob, fetched_at)) = sealed else {
      self.log.debug("couldn't encrypt the stored copy");
      return;
    };
    match self
      .ask_store(async { store.set(&self.keys.id, blob).await })
      .await
    {
      Ok(()) => {
        let mut state = self.write();
        state.persisted_at = state.persisted_at.max(Some(fetched_at));
      }
      Err(error) => self
        .log
        .debug(&format!("couldn't save the stored copy: {error}")),
    }
  }
}

impl State {
  fn hold(
    &mut self,
    stored: StoredState,
    source: Source,
    values: Values,
  ) {
    self.etag.clone_from(&stored.etag);
    self.held = Some(Held { stored, source });
    self.values = values;
    self.rejected = None;
  }
}

/// Checks for changes until the client is closed or dropped. It holds the
/// client weakly, so polling alone doesn't keep it alive.
async fn poll(
  client: Weak<Inner>,
  closed: watch::Receiver<bool>,
) {
  loop {
    let Some(delay) = client.upgrade().map(|inner| inner.poll_delay()) else {
      return;
    };
    tokio::select! {
      () = sleep(delay) => {}
      () = until_closed(closed.clone()) => return,
    }
    let Some(inner) = client.upgrade() else {
      return;
    };
    let flight = {
      let mut state = inner.write();
      if state.stopped.is_some() {
        return;
      }
      inner.fly(&mut state, Task::Check)
    };
    let checked = match flight {
      Ok(flight) => flight.wait().await,
      Err(error) => Err(error),
    };
    if let Err(error) = checked
      && !inner.read().closed
    {
      inner.emit_error(&error);
    }
  }
}

/// Turns a panic in a user's store into an error.
async fn caught<T>(answer: impl Future<Output = Result<T, StoreError>>) -> Result<T, StoreError> {
  let mut answer = pin!(answer);
  poll_fn(|context| {
    catch_unwind(AssertUnwindSafe(|| answer.as_mut().poll(context)))
      .unwrap_or_else(|_| Poll::Ready(Err("the store panicked".into())))
  })
  .await
}

/// Returns when the client is closed, or when it's gone.
async fn until_closed(mut closed: watch::Receiver<bool>) {
  // An error means the client was dropped, which ends the wait as well.
  let _ = closed.wait_for(|closed| *closed).await;
}

/// One issue per line, so a long list stays readable.
pub(super) fn refused_values(
  environment: &str,
  issues: Vec<Issue>,
) -> Error {
  let mut message = format!("The secrets in {environment:?} didn't pass validation:");
  for issue in &issues {
    message.push_str(&format!("\n  - {issue}"));
  }
  message.push_str("\nFix them in Dopbase, or change the validation.");
  Error::new(ErrorKind::Validation, code::SCHEMA_INVALID, message).with_issues(issues)
}
