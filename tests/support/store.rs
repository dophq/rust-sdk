//! A store that several clients and the test itself can hold.

use dopbase::{BoxFuture, MemoryStore, Store, StoreError};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct SharedStore {
  entries: Arc<MemoryStore>,
  last: Arc<Mutex<Option<Written>>>,
}

/// What a client stored.
#[derive(Clone)]
pub struct Written {
  pub key: String,
  pub blob: Vec<u8>,
}

impl SharedStore {
  pub fn written(&self) -> Written {
    self.last.lock().unwrap().clone().unwrap()
  }
}

impl Store for SharedStore {
  fn get<'a>(
    &'a self,
    key: &'a str,
  ) -> BoxFuture<'a, Result<Option<Vec<u8>>, StoreError>> {
    self.entries.get(key)
  }

  fn set<'a>(
    &'a self,
    key: &'a str,
    value: Vec<u8>,
  ) -> BoxFuture<'a, Result<(), StoreError>> {
    *self.last.lock().unwrap() = Some(Written {
      key: key.to_owned(),
      blob: value.clone(),
    });
    self.entries.set(key, value)
  }
}
