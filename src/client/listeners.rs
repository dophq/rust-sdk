use super::{ChangeSet, Values, state::Inner};
use crate::error::Error;
use std::{
  collections::BTreeSet,
  fmt,
  panic::{AssertUnwindSafe, catch_unwind},
  sync::{Arc, Weak},
};

type OnChange = Arc<dyn Fn(&Values, &ChangeSet) + Send + Sync>;
type OnError = Arc<dyn Fn(&Error) + Send + Sync>;

#[derive(Clone)]
struct ChangeListener {
  id: u64,
  /// `None` hears about every key.
  keys: Option<BTreeSet<String>>,
  call: OnChange,
}

#[derive(Clone)]
struct ErrorListener {
  id: u64,
  call: OnError,
}

#[derive(Default)]
pub(super) struct Listeners {
  next_id: u64,
  change: Vec<ChangeListener>,
  error: Vec<ErrorListener>,
}

impl Listeners {
  pub fn add_change(
    &mut self,
    keys: Option<BTreeSet<String>>,
    call: OnChange,
  ) -> u64 {
    self.next_id += 1;
    let id = self.next_id;
    self.change.push(ChangeListener { id, keys, call });
    id
  }

  pub fn add_error(
    &mut self,
    call: OnError,
  ) -> u64 {
    self.next_id += 1;
    let id = self.next_id;
    self.error.push(ErrorListener { id, call });
    id
  }

  /// Returns what it removed, for the caller to drop after it releases the
  /// lock: dropping a listener runs the `Drop` of whatever it captured.
  #[must_use]
  fn remove(
    &mut self,
    id: u64,
  ) -> Self {
    Self {
      next_id: 0,
      change: self
        .change
        .extract_if(.., |listener| listener.id == id)
        .collect(),
      error: self
        .error
        .extract_if(.., |listener| listener.id == id)
        .collect(),
    }
  }
}

/// A listener you added. Dropping it changes nothing: the listener stays until
/// you call [`stop`](Self::stop), or until the client is closed or dropped.
pub struct Subscription {
  id: u64,
  client: Weak<Inner>,
}

impl Subscription {
  pub(super) fn new(
    id: u64,
    client: &Arc<Inner>,
  ) -> Self {
    Self {
      id,
      client: Arc::downgrade(client),
    }
  }

  /// Removes the listener.
  pub fn stop(self) {
    if let Some(client) = self.client.upgrade() {
      let removed = client.write().listeners.remove(self.id);
      drop(removed);
    }
  }
}

impl fmt::Debug for Subscription {
  fn fmt(
    &self,
    f: &mut fmt::Formatter<'_>,
  ) -> fmt::Result {
    f.debug_struct("Subscription").finish_non_exhaustive()
  }
}

/// New values, for the listeners that want them.
pub(super) struct Notice {
  pub values: Values,
  pub changes: ChangeSet,
}

impl Inner {
  // Both copy the listeners out first: one may call back into the client,
  // which takes the lock again.

  pub(super) fn notify(
    &self,
    notice: &Notice,
  ) {
    let listeners = self.read().listeners.change.clone();
    for listener in listeners {
      let wanted = listener
        .keys
        .as_ref()
        .is_none_or(|keys| notice.changes.keys().any(|key| keys.contains(key)));
      if wanted {
        self.call("An on_change listener", || {
          (listener.call)(&notice.values, &notice.changes);
        });
      }
    }
  }

  pub(super) fn emit_error(
    &self,
    error: &Error,
  ) {
    let listeners = self.read().listeners.error.clone();
    if listeners.is_empty() {
      self.log.warn(&error.to_string());
    }
    for listener in listeners {
      self.call("An on_error listener", || (listener.call)(error));
    }
  }

  /// A panic would otherwise end the background task, and refreshing with it.
  fn call(
    &self,
    who: &str,
    listener: impl FnOnce(),
  ) {
    if catch_unwind(AssertUnwindSafe(listener)).is_err() {
      self.log.warn(&format!("{who} panicked."));
    }
  }
}
