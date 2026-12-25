use super::crypto::CacheKeys;
use crate::http::response::{RawSnapshot, RuntimeSnapshot};
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const RECORD_VERSION: u32 = 1;

/// What the client holds, and what a store keeps (encrypted).
#[derive(Clone)]
pub(crate) struct StoredState {
  pub snapshot: RuntimeSnapshot,
  pub etag: Option<String>,
  /// When the server last confirmed these values.
  pub fetched_at: SystemTime,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Record<'a> {
  v: u32,
  snapshot: &'a RuntimeSnapshot,
  etag: Option<&'a str>,
  /// Milliseconds since the epoch.
  fetched_at: u128,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRecord {
  v: u32,
  snapshot: RawSnapshot,
  etag: Option<String>,
  /// JavaScript has one number type, so a copy may hold a fraction.
  fetched_at: f64,
}

impl StoredState {
  pub fn seal(
    &self,
    keys: &CacheKeys,
  ) -> Option<Vec<u8>> {
    let record = Record {
      v: RECORD_VERSION,
      snapshot: &self.snapshot,
      etag: self.etag.as_deref(),
      fetched_at: self
        .fetched_at
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis(),
    };
    keys.seal(&serde_json::to_vec(&record).ok()?)
  }

  /// `None` for anything that doesn't decrypt or doesn't look like a record.
  pub fn open(
    keys: &CacheKeys,
    blob: &[u8],
  ) -> Option<Self> {
    let record: RawRecord = serde_json::from_slice(&keys.open(blob)?).ok()?;
    if record.v != RECORD_VERSION {
      return None;
    }
    let since_epoch = Duration::try_from_secs_f64(record.fetched_at / 1000.0).ok()?;
    Some(Self {
      snapshot: record.snapshot.check().ok()?,
      etag: record.etag,
      fetched_at: UNIX_EPOCH.checked_add(since_epoch)?,
    })
  }
}
