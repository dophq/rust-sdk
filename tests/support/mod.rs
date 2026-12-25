//! What the tests share. Each test binary uses part of it.
#![allow(dead_code)]

pub mod fake;
pub mod socket;
pub mod store;

use dopbase::{Client, ClientBuilder, Refresh};

/// A valid runner token that belongs to nobody.
pub fn token() -> String {
  format!("dbs_{}", "a".repeat(43))
}

/// Sets everything a client needs, so nothing is read from the environment the
/// tests run in. Fetches once, never retries and keeps no copy.
pub fn builder() -> ClientBuilder {
  Client::builder()
    .server("https://dopbase.test")
    .token(token())
    .refresh(Refresh::Once)
    .retries(0)
    .no_fallback()
}
