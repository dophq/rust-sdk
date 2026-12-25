//! Serves values from memory, for testing code that uses a
//! [`Client`].
//!
//! The values go through the real response handling, validation and change
//! events, with no network and no files.
//!
//! ```
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), dopbase::Error> {
//! use dopbase::testing::TestServer;
//!
//! let server = TestServer::new([("FLAG", "off")]);
//! let secrets = server.client()?;
//! secrets.load().await?;
//!
//! server.set([("FLAG", "on")]);
//! secrets.refresh().await?; // on_change listeners run before this returns
//! assert_eq!(secrets.get("FLAG").as_deref(), Some("on"));
//! # Ok(())
//! # }
//! ```

use crate::{
  BoxFuture, Client, ClientBuilder, Error, HttpRequest, HttpResponse, Refresh, Transport,
  TransportError,
  http::response::{RuntimeSnapshot, SecretEntry},
};
use serde::Serialize;
use std::{
  collections::BTreeMap,
  sync::{Arc, Mutex, MutexGuard, PoisonError},
};

const ENVIRONMENT_ID: &str = "env_000000";

/// A stand-in Dopbase server in memory. A clone serves the same values.
#[derive(Clone)]
pub struct TestServer {
  // Shared by the test, which sets values, and the clients that read them. The
  // lock is never held across an await.
  served: Arc<Mutex<Served>>,
}

struct Served {
  values: BTreeMap<String, String>,
  revision: u64,
}

impl TestServer {
  /// A server with these values, in the environment `test` of `test-project`.
  pub fn new<K: Into<String>, V: Into<String>>(values: impl IntoIterator<Item = (K, V)>) -> Self {
    Self {
      served: Arc::new(Mutex::new(Served {
        values: owned(values),
        revision: 1,
      })),
    }
  }

  /// Replaces every value. Clients see it at their next check, so call
  /// `refresh` on them.
  pub fn set<K: Into<String>, V: Into<String>>(
    &self,
    values: impl IntoIterator<Item = (K, V)>,
  ) {
    let mut served = self.served();
    served.values = owned(values);
    served.revision += 1;
  }

  /// A client of this server. It isn't loaded yet, so call `load` as with a
  /// real one.
  ///
  /// # Errors
  ///
  /// Never in practice: the options are fixed and valid.
  pub fn client(&self) -> Result<Client, Error> {
    self.builder().build()
  }

  /// A builder for a client of this server, to add `defaults` or `validate`,
  /// or for [`blocking::Client::new`](crate::blocking::Client::new).
  pub fn builder(&self) -> ClientBuilder {
    Client::builder()
      .server("http://localhost")
      .token(format!("dbs_{}", "t".repeat(43)))
      .env(ENVIRONMENT_ID)
      .refresh(Refresh::Once)
      .no_fallback()
      .transport(self.clone())
  }

  fn served(&self) -> MutexGuard<'_, Served> {
    self.served.lock().unwrap_or_else(PoisonError::into_inner)
  }

  fn respond(&self) -> Result<HttpResponse, TransportError> {
    #[derive(Serialize)]
    struct Envelope {
      success: bool,
      message: &'static str,
      data: RuntimeSnapshot,
    }

    let served = self.served();
    let revision = format!("test-{}", served.revision);
    let envelope = Envelope {
      success: true,
      message: "RUNTIME_SECRETS_FETCHED",
      data: RuntimeSnapshot {
        project_id: "prj_test".to_owned(),
        project: "test-project".to_owned(),
        environment: "test".to_owned(),
        environment_id: ENVIRONMENT_ID.to_owned(),
        revision,
        entries: served
          .values
          .iter()
          .map(|(key, value)| SecretEntry {
            key: key.clone(),
            value: value.clone(),
          })
          .collect(),
      },
    };
    let body = serde_json::to_vec(&envelope)
      .map_err(|error| TransportError::new(crate::TransportErrorKind::Other, error))?;
    Ok(HttpResponse::new(200, body))
  }
}

impl Transport for TestServer {
  fn send(
    &self,
    _request: HttpRequest,
  ) -> BoxFuture<'_, Result<HttpResponse, TransportError>> {
    let response = self.respond();
    Box::pin(async move { response })
  }
}

fn owned<K: Into<String>, V: Into<String>>(
  values: impl IntoIterator<Item = (K, V)>
) -> BTreeMap<String, String> {
  values
    .into_iter()
    .map(|(key, value)| (key.into(), value.into()))
    .collect()
}
