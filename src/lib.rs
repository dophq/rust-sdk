//! The official Rust SDK for [Dopbase], the open-source, self-hosted secrets
//! manager. It loads the secrets and environment variables of a Dopbase
//! [environment] into a Rust program at runtime, with a [runner token], so no
//! `.env` file travels with the code.
//!
//! Set `DOPBASE_SERVER` and `DOPBASE_TOKEN`, then:
//!
//! ```no_run
//! # async fn run() -> Result<(), dopbase::Error> {
//! let secrets = dopbase::Client::from_env()?;
//! secrets.load().await?;
//!
//! let url = secrets.require("DATABASE_URL")?;
//! # Ok(())
//! # }
//! ```
//!
//! The client keeps the values in memory and checks for changes with a
//! conditional request: polling on servers, a TTL on serverless platforms. It
//! keeps an encrypted copy of the last good values, so a cold start or a
//! Dopbase outage doesn't take the program down.
//!
//! - [`Client`] is async and runs on Tokio. [`blocking::Client`] needs no runtime.
//! - [`Client::parse`] reads the values into your own struct with serde.
//! - [`load_env`] fills the process environment the way a dotenv loader does.
//! - [`testing`] serves values from memory for your tests.
//!
//! To set up a server and create a token, follow the [quick start]. The
//! [runtime API] describes the endpoint the client calls, and [how Dopbase
//! works] the server behind it. If you're replacing a `.env` file, see [dotenv
//! explained] and the other posts on the [Dopbase blog].
//!
//! # Features
//!
//! - `rustls` (default): TLS with rustls, checked against the system's trusted
//!   certificates.
//! - `native-tls`: TLS from the operating system. Turn the default features off
//!   to use it alone.
//!
//! With neither, there is no TLS: only a server on localhost works, or your own
//! [`Transport`].
//!
//! [Dopbase]: https://dopbase.com
//! [environment]: https://docs.dopbase.com/guide/projects-environments-secrets
//! [runner token]: https://docs.dopbase.com/reference/glossary#runner-token
//! [how Dopbase works]: https://dopbase.com/how-it-works
//! [dotenv explained]: https://dopbase.com/blog/dotenv-explained
//! [Dopbase blog]: https://dopbase.com/blog
//! [quick start]: https://docs.dopbase.com/guide/quick-start
//! [runtime API]: https://docs.dopbase.com/reference/api#runtime-secrets-for-runner-tokens

#![warn(
  missing_docs,
  clippy::clone_on_ref_ptr,
  clippy::implicit_clone,
  clippy::needless_pass_by_value,
  clippy::unwrap_used,
  clippy::allow_attributes,
  clippy::allow_attributes_without_reason
)]
#![deny(clippy::await_holding_lock)]

pub mod blocking;
mod cache;
mod client;
mod config;
mod environ;
mod error;
mod http;
mod log;
mod store;
pub mod testing;

pub use client::{ChangeSet, Client, ClientBuilder, Iter, Snapshot, Source, Subscription, Values};
pub use config::Refresh;
pub use environ::{InjectOptions, load_env, load_env_with};
pub use error::{Error, ErrorKind, Issue};
pub use http::transport::{
  BoxFuture, HttpRequest, HttpResponse, Transport, TransportError, TransportErrorKind,
};
pub use store::{FileStore, MemoryStore, Store, StoreError};

/// The SDK's version, sent in the `User-Agent` header.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Compiles the README's code blocks as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
