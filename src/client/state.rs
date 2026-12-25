use super::{Values, builder::Validator, listeners::Listeners, refresh::Flight};
use crate::{
  cache::{crypto::CacheKeys, record::StoredState},
  config::Config,
  error::Error,
  http::{api::RuntimeApi, transport::Transport},
  log::Log,
  store::Store,
};
use std::{
  collections::{BTreeMap, BTreeSet},
  sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard},
  time::SystemTime,
};
use tokio::{
  sync::{Mutex, watch},
  task::JoinHandle,
};

/// Where the values came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
  /// The server sent or confirmed these values.
  Live,
  /// The values came from the encrypted copy, and the server hasn't confirmed
  /// them yet.
  Store,
}

/// The values a client holds, and where they came from.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Snapshot {
  /// The project's name.
  pub project: String,
  /// The project's ID.
  pub project_id: String,
  /// The environment's name.
  pub environment: String,
  /// The environment's ID.
  pub environment_id: String,
  /// Changes whenever a secret does.
  pub revision: String,
  /// When the server last confirmed these values.
  pub fetched_at: SystemTime,
  /// Where the values came from.
  pub source: Source,
  /// The last refresh failed, or refreshing stopped because the token was
  /// refused.
  pub stale: bool,
}

pub(super) struct Held {
  pub stored: StoredState,
  pub source: Source,
}

#[derive(Default)]
pub(super) struct State {
  pub held: Option<Held>,
  pub values: Values,
  /// Sent as `If-None-Match`. It moves ahead of `held` when new values fail
  /// validation, so the same refused revision isn't downloaded again.
  pub etag: Option<String>,
  pub loading: Option<Flight>,
  pub checking: Option<Flight>,
  pub poll: Option<JoinHandle<()>>,
  pub failures: u32,
  /// When the last check failed. With `Refresh::Ttl`, `load` doesn't wait for
  /// another check until one `ttl` later.
  pub failed_at: Option<SystemTime>,
  /// `fetched_at` of the copy last written to the store.
  pub persisted_at: Option<SystemTime>,
  pub stale: bool,
  /// Set while the server's current revision is one validation refused.
  pub rejected: Option<Error>,
  /// The access error that ended refreshing.
  pub stopped: Option<Error>,
  pub closed: bool,
  /// The variables `inject` set, which it may replace or remove later.
  pub injected: BTreeSet<String>,
  pub listeners: Listeners,
}

pub(crate) struct Inner {
  pub(super) config: Config,
  pub(super) api: RuntimeApi,
  pub(super) store: Option<Arc<dyn Store>>,
  pub(super) keys: CacheKeys,
  pub(super) validators: Vec<Validator>,
  pub(super) defaults: BTreeMap<String, String>,
  pub(super) log: Log,
  /// Turns true once, on `close`, to end requests and polling.
  pub(super) closed: watch::Sender<bool>,
  /// Held while the listeners hear about one change. A Tokio mutex, because
  /// the next change waits for it in async code.
  pub(super) notifying: Mutex<()>,
  // Shared by every clone of the client and its background task. Reads happen
  // on every `get`, writes only on a refresh, so RwLock. Never held across an
  // await or a call into the user's code.
  state: RwLock<State>,
}

impl Inner {
  pub fn new(
    config: Config,
    transport: Arc<dyn Transport>,
    store: Option<Arc<dyn Store>>,
    validators: Vec<Validator>,
    defaults: BTreeMap<String, String>,
  ) -> Self {
    Self {
      api: RuntimeApi::new(&config, transport),
      keys: CacheKeys::derive(&config.base, &config.token),
      config,
      store,
      validators,
      defaults,
      log: Log::from_env(),
      closed: watch::Sender::new(false),
      notifying: Mutex::default(),
      state: RwLock::default(),
    }
  }

  // Nothing panics while holding the lock and every field is replaced whole,
  // so a poisoned lock still guards usable values.

  pub(super) fn read(&self) -> RwLockReadGuard<'_, State> {
    self.state.read().unwrap_or_else(PoisonError::into_inner)
  }

  pub(super) fn write(&self) -> RwLockWriteGuard<'_, State> {
    self.state.write().unwrap_or_else(PoisonError::into_inner)
  }
}
