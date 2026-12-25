//! Tests that read or change the process environment. They live in their own
//! binary and take turns, so nothing else sees a half-changed environment.
#![allow(unsafe_code)]

#[path = "../support/mod.rs"]
mod support;

mod config;
mod inject;
mod load_env;

use std::sync::{Mutex, MutexGuard, PoisonError};

static TURN: Mutex<()> = Mutex::new(());

/// Names the SDK reads. A test starts with all of them unset.
const READ: [&str; 14] = [
  "DOPBASE_SERVER",
  "DOPBASE_TOKEN",
  "DOPBASE_ENV",
  "DOPBASE_CACHE_DIR",
  "DOPBASE_HOST",
  "DOPBASE_URL",
  "DEBUG",
  "VERCEL",
  "AWS_LAMBDA_FUNCTION_NAME",
  "NETLIFY",
  "K_SERVICE",
  "FUNCTION_TARGET",
  "FUNCTIONS_WORKER_RUNTIME",
  "XDG_CACHE_HOME",
];

/// A turn with the environment. It ends when this is dropped, and what the
/// test set is put back.
pub(crate) struct Env {
  before: Vec<(String, Option<String>)>,
  _turn: MutexGuard<'static, ()>,
}

impl Env {
  pub(crate) fn with(vars: &[(&str, &str)]) -> Self {
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut env = Self {
      before: Vec::new(),
      _turn: turn,
    };
    for name in READ {
      env.set(name, None);
    }
    for (name, value) in vars {
      env.set(name, Some(value));
    }
    env
  }

  pub(crate) fn set(
    &mut self,
    name: &str,
    value: Option<&str>,
  ) {
    self.before.push((name.to_owned(), get(name)));
    put(name, value);
  }

  /// Puts `names` back when the test ends, whatever the SDK does to them.
  pub(crate) fn restore(
    &mut self,
    names: &[&str],
  ) {
    for name in names {
      self.before.push(((*name).to_owned(), get(name)));
    }
  }
}

impl Drop for Env {
  fn drop(&mut self) {
    for (name, value) in self.before.drain(..).rev() {
      put(&name, value.as_deref());
    }
  }
}

pub(crate) fn get(name: &str) -> Option<String> {
  std::env::var(name).ok()
}

fn put(
  name: &str,
  value: Option<&str>,
) {
  // SAFETY: every test in this binary holds its turn, and the SDK's threads of
  // earlier tests have ended or don't use the environment.
  unsafe {
    match value {
      Some(value) => std::env::set_var(name, value),
      None => std::env::remove_var(name),
    }
  }
}
