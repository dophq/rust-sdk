mod builder;
mod changes;
mod listeners;
mod parse;
mod refresh;
mod state;
mod values;

pub use builder::ClientBuilder;
pub use changes::ChangeSet;
pub use listeners::Subscription;
pub use state::{Snapshot, Source};
pub use values::{Iter, Values};

use crate::{
  config::{Mode, REDACTED_TOKEN},
  environ::{InjectOptions, Plan},
  error::{Error, ErrorKind, code},
};
use refresh::{Flight, Task, refused_values};
use serde::de::DeserializeOwned;
use state::Inner;
use std::{collections::BTreeSet, fmt, sync::Arc};

/// Loads the secrets of one Dopbase environment with a runner token and keeps
/// them fresh.
///
/// Create one at startup and share it: a clone is a cheap handle to the same
/// client. [`load`](Self::load) does the network work, and everything else
/// reads from memory. It needs a Tokio runtime. For programs without one, there
/// is [`blocking::Client`](crate::blocking::Client).
///
/// Refreshing ends when you call [`close`](Self::close) or drop the last clone.
/// A listener that holds a clone counts as one, so call `close` then.
#[derive(Clone)]
pub struct Client {
  inner: Arc<Inner>,
}

impl Client {
  fn from_inner(inner: Inner) -> Self {
    Self {
      inner: Arc::new(inner),
    }
  }

  /// A client configured from `DOPBASE_SERVER`, `DOPBASE_TOKEN` and
  /// `DOPBASE_ENV`. It makes no request.
  ///
  /// # Errors
  ///
  /// [`ErrorKind::Config`] when the server or token is missing or isn't valid.
  pub fn from_env() -> Result<Self, Error> {
    Self::builder().build()
  }

  /// Sets options in code. They win over environment variables.
  pub fn builder() -> ClientBuilder {
    ClientBuilder::default()
  }

  /// Fetches the secrets the first time, then keeps them fresh as
  /// [`Refresh`](crate::Refresh) says.
  ///
  /// Later calls return at once, unless [`Refresh::Ttl`](crate::Refresh::Ttl)
  /// finds the values older than `ttl`: then it checks with the server first. A
  /// failed check keeps the values and goes to [`on_error`](Self::on_error)
  /// instead of being returned.
  ///
  /// Callers that load at the same time share one request. Dropping the future
  /// is safe, and the request carries on for the others.
  ///
  /// # Errors
  ///
  /// The first load fails when the server can't be reached and there is no
  /// stored copy to use, when the token is refused, or when the values don't
  /// pass validation.
  pub async fn load(&self) -> Result<(), Error> {
    let (flight, first) = {
      let mut state = self.inner.write();
      if state.closed {
        return Err(closed());
      }
      match state.held.as_ref().map(|held| held.stored.fetched_at) {
        None => (self.inner.fly(&mut state, Task::Load)?, true),
        Some(fetched_at) => match self.inner.config.refresh {
          Mode::Ttl if self.inner.is_due(&state, fetched_at) => {
            (self.inner.fly(&mut state, Task::Check)?, false)
          }
          Mode::Ttl | Mode::Once => return Ok(()),
          Mode::Poll => {
            drop(state);
            self.inner.start_polling();
            return Ok(());
          }
        },
      }
    };
    match flight.wait().await {
      // The values are still good to serve, so the failure is reported instead.
      Err(error) if !first && !self.inner.read().closed => {
        self.inner.emit_error(&error);
        Ok(())
      }
      result => result,
    }
  }

  /// Checks with the server now, whatever the refresh mode.
  ///
  /// Before the first [`load`](Self::load) it does what `load` does, so in an
  /// outage it can return the stored copy, with `stale` set.
  ///
  /// # Errors
  ///
  /// Fails when the check fails, when the token was refused earlier, and while
  /// the server's current values don't pass validation.
  pub async fn refresh(&self) -> Result<Snapshot, Error> {
    let (flight, first) = {
      let mut state = self.inner.write();
      if state.closed {
        return Err(closed());
      }
      if let Some(stopped) = &state.stopped {
        return Err(stopped.clone());
      }
      let first = state.held.is_none();
      let task = if first { Task::Load } else { Task::Check };
      (self.inner.fly(&mut state, task)?, first)
    };
    flight.wait().await?;
    if first
      && let Some(check) = self.check_unasked_copy()?
      && let Err(error) = check.wait().await
    {
      if !error.is_availability() {
        return Err(error);
      }
      // As when `load` falls back to the copy in an outage.
      self.inner.emit_error(&error);
    }
    // A 304 to a refused revision: the server answered, but these aren't its values.
    if let Some(rejected) = &self.inner.read().rejected {
      return Err(rejected.clone());
    }
    self.snapshot().ok_or_else(not_loaded)
  }

  /// Starts a check when the first load took a stored copy younger than `ttl`,
  /// which it does without asking the server.
  fn check_unasked_copy(&self) -> Result<Option<Flight>, Error> {
    let mut state = self.inner.write();
    let unasked = !state.stale
      && state
        .held
        .as_ref()
        .is_some_and(|held| held.source == Source::Store);
    unasked
      .then(|| self.inner.fly(&mut state, Task::Check))
      .transpose()
  }

  /// The value of `key`, or `None` when it isn't set or nothing is loaded.
  pub fn get(
    &self,
    key: &str,
  ) -> Option<String> {
    self.inner.read().values.get(key).map(str::to_owned)
  }

  /// Whether `key` is set.
  pub fn has(
    &self,
    key: &str,
  ) -> bool {
    self.inner.read().values.contains_key(key)
  }

  /// The value of `key`, or an error that names the key.
  ///
  /// # Errors
  ///
  /// [`ErrorKind::NotLoaded`] before the first `load`, and
  /// [`ErrorKind::KeyMissing`] when the key isn't set.
  pub fn require(
    &self,
    key: &str,
  ) -> Result<String, Error> {
    let state = self.inner.read();
    let held = state.held.as_ref().ok_or_else(not_loaded)?;
    state.values.get(key).map(str::to_owned).ok_or_else(|| {
      Error::new(
        ErrorKind::KeyMissing,
        code::KEY_MISSING,
        format!("{key} isn't set in {:?}.", held.stored.snapshot.environment),
      )
    })
  }

  /// Every value. Empty before the first `load`. It copies nothing.
  pub fn all(&self) -> Values {
    self.inner.read().values.clone()
  }

  /// Reads the values into your own type with serde. Numbers, booleans and
  /// unit enums are parsed from their text. Keys have to match the field names,
  /// so most structs need `#[serde(rename_all = "SCREAMING_SNAKE_CASE")]`.
  ///
  /// Use [`ClientBuilder::validate_as`] to refuse values that don't fit before
  /// the client uses them.
  ///
  /// # Errors
  ///
  /// [`ErrorKind::NotLoaded`] before the first `load`, and
  /// [`ErrorKind::Validation`] when the values don't fit. The error names the
  /// key and never includes its value.
  pub fn parse<T: DeserializeOwned>(&self) -> Result<T, Error> {
    let (values, environment) = {
      let state = self.inner.read();
      let held = state.held.as_ref().ok_or_else(not_loaded)?;
      (
        state.values.clone(),
        held.stored.snapshot.environment.clone(),
      )
    };
    values
      .parse()
      .map_err(|issue| refused_values(&environment, vec![issue]))
  }

  /// Where the values came from and how fresh they are. `None` before the
  /// first `load`.
  pub fn snapshot(&self) -> Option<Snapshot> {
    let state = self.inner.read();
    let held = state.held.as_ref()?;
    let snapshot = &held.stored.snapshot;
    Some(Snapshot {
      project: snapshot.project.clone(),
      project_id: snapshot.project_id.clone(),
      environment: snapshot.environment.clone(),
      environment_id: snapshot.environment_id.clone(),
      revision: snapshot.revision.clone(),
      fetched_at: held.stored.fetched_at,
      source: held.source,
      stale: state.stale || state.stopped.is_some(),
    })
  }

  /// Calls `listener` with every value and the keys that changed, each time
  /// values change.
  ///
  /// It runs on the task that refreshed, before [`refresh`](Self::refresh)
  /// returns, so keep it short and don't block: a listener that waits for a
  /// refresh can wait forever. A panic in it is logged.
  pub fn on_change(
    &self,
    listener: impl Fn(&Values, &ChangeSet) + Send + Sync + 'static,
  ) -> Subscription {
    self.listen(None, listener)
  }

  /// [`on_change`](Self::on_change), only when one of `keys` changes.
  pub fn on_change_of<K: Into<String>>(
    &self,
    keys: impl IntoIterator<Item = K>,
    listener: impl Fn(&Values, &ChangeSet) + Send + Sync + 'static,
  ) -> Subscription {
    self.listen(Some(keys.into_iter().map(Into::into).collect()), listener)
  }

  fn listen(
    &self,
    keys: Option<BTreeSet<String>>,
    listener: impl Fn(&Values, &ChangeSet) + Send + Sync + 'static,
  ) -> Subscription {
    let id = self
      .inner
      .write()
      .listeners
      .add_change(keys, Arc::new(listener));
    Subscription::new(id, &self.inner)
  }

  /// Calls `listener` with failures of background checks, which never end the
  /// program. Without a listener they're logged as warnings.
  pub fn on_error(
    &self,
    listener: impl Fn(&Error) + Send + Sync + 'static,
  ) -> Subscription {
    let id = self.inner.write().listeners.add_error(Arc::new(listener));
    Subscription::new(id, &self.inner)
  }

  /// Writes the values into the process environment, for code that reads
  /// `std::env::var`. Most programs want [`load_env`](crate::load_env) instead,
  /// which calls this at a safe moment.
  ///
  /// Variables that are already set stay as they are unless you
  /// [overwrite](InjectOptions::overwrite) them. `PATH`, `HOME`, `PS1`, `PS2`
  /// and names starting with `DOPBASE_`, `XDG_` or `LC_` are never set. Names
  /// that make a program load extra code are skipped with a warning unless you
  /// [allow](InjectOptions::allow) them. Afterwards `DOPBASE_TOKEN` is removed,
  /// so child processes can't read it, unless you
  /// [keep](InjectOptions::keep_token) it.
  ///
  /// Calling it again updates the variables it set before.
  ///
  /// # Errors
  ///
  /// [`ErrorKind::NotLoaded`] before the first `load`, and
  /// [`ErrorKind::Config`] when a default can't be an environment variable.
  ///
  /// # Safety
  ///
  /// The same as [`std::env::set_var`]: on Unix, no other thread may read or
  /// write the environment meanwhile. A running async runtime has threads, and
  /// a DNS lookup on one of them reads the environment.
  #[expect(unsafe_code, reason = "it changes the environment")]
  pub unsafe fn inject(
    &self,
    options: &InjectOptions,
  ) -> Result<(), Error> {
    let (values, mut owned) = {
      let mut state = self.inner.write();
      if state.held.is_none() {
        return Err(not_loaded());
      }
      (state.values.clone(), std::mem::take(&mut state.injected))
    };
    let planned = Plan::new(&values, options, &owned).map(|plan| {
      if !plan.blocked.is_empty() {
        self.inner.log.warn(&format!(
          "Not injecting {}: these names load extra code. List them in InjectOptions::allow to inject them anyway.",
          plan.blocked.join(", ")
        ));
      }
      // SAFETY: the caller promises that no other thread uses the environment.
      unsafe { plan.apply(&mut owned) }
    });
    self.inner.write().injected = owned;
    let count = planned?;
    self
      .inner
      .log
      .debug(&format!("injected {count} variables into the environment"));
    Ok(())
  }

  /// Stops refreshing, cancels a request in progress and drops the listeners,
  /// for every clone. Values stay readable.
  pub fn close(&self) {
    let listeners = {
      let mut state = self.inner.write();
      state.closed = true;
      std::mem::take(&mut state.listeners)
    };
    self.inner.closed.send_replace(true);
    // Only now that the lock is free: this runs the `Drop` of whatever the
    // listeners captured.
    drop(listeners);
  }
}

impl fmt::Debug for Client {
  /// Shows no value, and the token as `dbs_***`.
  fn fmt(
    &self,
    f: &mut fmt::Formatter<'_>,
  ) -> fmt::Result {
    let state = self.inner.read();
    let environment = state
      .held
      .as_ref()
      .map(|held| &held.stored.snapshot.environment);
    f.debug_struct("Client")
      .field("server", &self.inner.config.base)
      .field("token", &REDACTED_TOKEN)
      .field("environment", &environment)
      .field("keys", &state.values.len())
      .finish()
  }
}

fn closed() -> Error {
  Error::new(
    ErrorKind::Closed,
    code::CLOSED,
    "This dopbase::Client was closed.",
  )
}

fn not_loaded() -> Error {
  Error::new(
    ErrorKind::NotLoaded,
    code::NOT_LOADED,
    "Secrets are not loaded yet. Call load() first.",
  )
}
