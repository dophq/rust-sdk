//! The same client for programs without an async runtime.
//!
//! ```no_run
//! # fn main() -> Result<(), dopbase::Error> {
//! let secrets = dopbase::blocking::Client::from_env()?;
//! secrets.load()?;
//! let url = secrets.require("DATABASE_URL")?;
//! # Ok(())
//! # }
//! ```

use crate::{
  ChangeSet, ClientBuilder, Error, InjectOptions, Snapshot, Subscription, Values,
  error::{ErrorKind, code},
};
use serde::de::DeserializeOwned;
use std::{fmt, future::Future, io, sync::Arc};
use tokio::runtime::{Builder, Handle, Runtime};

/// [`Client`](crate::Client) with a blocking [`load`](Self::load) and
/// [`refresh`](Self::refresh).
///
/// It runs its requests and background checks on one thread of its own. Call
/// it from ordinary threads only: from async code, `load` and `refresh` return
/// an error with the code `BLOCKING_IN_ASYNC` instead of stalling the runtime.
/// Listeners run on that thread, so `load` and `refresh` return the same error
/// there.
#[derive(Clone)]
pub struct Client {
  client: crate::Client,
  worker: Arc<Worker>,
}

/// The thread the client's requests and polling run on.
struct Worker(Option<Runtime>);

impl Drop for Worker {
  /// A plain drop would wait for the thread, which panics in async code.
  fn drop(&mut self) {
    if let Some(runtime) = self.0.take() {
      runtime.shutdown_background();
    }
  }
}

impl Client {
  /// See [`Client::from_env`](crate::Client::from_env).
  ///
  /// # Errors
  ///
  /// [`ErrorKind::Config`] when the server or token is missing or isn't valid.
  pub fn from_env() -> Result<Self, Error> {
    Self::new(crate::Client::builder())
  }

  /// A blocking client with the options of `builder`.
  ///
  /// # Errors
  ///
  /// [`ErrorKind::Config`] when an option isn't valid.
  pub fn new(builder: ClientBuilder) -> Result<Self, Error> {
    let client = builder.build()?;
    let runtime = Builder::new_multi_thread()
      .worker_threads(1)
      .thread_name("dopbase")
      .enable_all()
      .build()
      .map_err(runtime_failed)?;
    Ok(Self {
      client,
      worker: Arc::new(Worker(Some(runtime))),
    })
  }

  fn wait<T>(
    &self,
    work: impl Future<Output = Result<T, Error>>,
  ) -> Result<T, Error> {
    refuse_async()?;
    match &self.worker.0 {
      Some(runtime) => runtime.block_on(work),
      None => Err(refused_in_async()),
    }
  }

  /// See [`Client::load`](crate::Client::load).
  ///
  /// # Errors
  ///
  /// As the async client, and when it's called from async code.
  pub fn load(&self) -> Result<(), Error> {
    self.wait(self.client.load())
  }

  /// See [`Client::refresh`](crate::Client::refresh).
  ///
  /// # Errors
  ///
  /// As the async client, and when it's called from async code.
  pub fn refresh(&self) -> Result<Snapshot, Error> {
    self.wait(self.client.refresh())
  }

  /// See [`Client::get`](crate::Client::get).
  pub fn get(
    &self,
    key: &str,
  ) -> Option<String> {
    self.client.get(key)
  }

  /// See [`Client::has`](crate::Client::has).
  pub fn has(
    &self,
    key: &str,
  ) -> bool {
    self.client.has(key)
  }

  /// See [`Client::require`](crate::Client::require).
  ///
  /// # Errors
  ///
  /// [`ErrorKind::NotLoaded`] or [`ErrorKind::KeyMissing`].
  pub fn require(
    &self,
    key: &str,
  ) -> Result<String, Error> {
    self.client.require(key)
  }

  /// See [`Client::all`](crate::Client::all).
  pub fn all(&self) -> Values {
    self.client.all()
  }

  /// See [`Client::parse`](crate::Client::parse).
  ///
  /// # Errors
  ///
  /// [`ErrorKind::NotLoaded`] or [`ErrorKind::Validation`].
  pub fn parse<T: DeserializeOwned>(&self) -> Result<T, Error> {
    self.client.parse()
  }

  /// See [`Client::snapshot`](crate::Client::snapshot).
  pub fn snapshot(&self) -> Option<Snapshot> {
    self.client.snapshot()
  }

  /// See [`Client::on_change`](crate::Client::on_change).
  pub fn on_change(
    &self,
    listener: impl Fn(&Values, &ChangeSet) + Send + Sync + 'static,
  ) -> Subscription {
    self.client.on_change(listener)
  }

  /// See [`Client::on_change_of`](crate::Client::on_change_of).
  pub fn on_change_of<K: Into<String>>(
    &self,
    keys: impl IntoIterator<Item = K>,
    listener: impl Fn(&Values, &ChangeSet) + Send + Sync + 'static,
  ) -> Subscription {
    self.client.on_change_of(keys, listener)
  }

  /// See [`Client::on_error`](crate::Client::on_error).
  pub fn on_error(
    &self,
    listener: impl Fn(&Error) + Send + Sync + 'static,
  ) -> Subscription {
    self.client.on_error(listener)
  }

  /// See [`Client::inject`](crate::Client::inject).
  ///
  /// # Errors
  ///
  /// As the async client.
  ///
  /// # Safety
  ///
  /// As the async client. This client has a thread of its own, which may be
  /// reading the environment for a DNS lookup, so prefer
  /// [`load_env`](crate::load_env).
  #[expect(unsafe_code, reason = "it changes the environment")]
  pub unsafe fn inject(
    &self,
    options: &InjectOptions,
  ) -> Result<(), Error> {
    // SAFETY: the caller makes the same promise.
    unsafe { self.client.inject(options) }
  }

  /// See [`Client::close`](crate::Client::close).
  pub fn close(&self) {
    self.client.close();
  }
}

impl fmt::Debug for Client {
  fn fmt(
    &self,
    f: &mut fmt::Formatter<'_>,
  ) -> fmt::Result {
    f.debug_tuple("blocking::Client")
      .field(&self.client)
      .finish()
  }
}

/// Blocking a runtime's own thread makes Tokio panic.
pub(crate) fn refuse_async() -> Result<(), Error> {
  if Handle::try_current().is_ok() {
    return Err(refused_in_async());
  }
  Ok(())
}

fn refused_in_async() -> Error {
  Error::config(
    code::BLOCKING_IN_ASYNC,
    "This call blocks, so it can't run inside an async runtime. Use dopbase::Client there.",
  )
}

pub(crate) fn runtime_failed(error: io::Error) -> Error {
  Error::new(
    ErrorKind::Config,
    code::RUNTIME_MISSING,
    format!("Couldn't start the thread that loads the secrets: {error}"),
  )
  .with_source(Arc::new(error))
}
