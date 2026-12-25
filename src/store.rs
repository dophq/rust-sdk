use crate::{environ::read_env, http::transport::BoxFuture};
use std::{
  collections::HashMap,
  error::Error as StdError,
  fs, io,
  path::{Path, PathBuf},
  sync::{Arc, Mutex, PoisonError},
  thread,
};
use tokio::sync::{Mutex as AsyncMutex, oneshot};

/// Why a [`Store`] couldn't read or write. The SDK logs it and carries on
/// without the copy.
pub type StoreError = Box<dyn StdError + Send + Sync>;

/// Keeps the encrypted copy of the last good values.
///
/// It's read on a cold start and when the server can't be reached. Values
/// arrive encrypted, so a store never sees plaintext. A call that takes longer
/// than the client's `timeout` is dropped.
pub trait Store: Send + Sync {
  /// The bytes stored under `key`, or `None` when there are none.
  fn get<'a>(
    &'a self,
    key: &'a str,
  ) -> BoxFuture<'a, Result<Option<Vec<u8>>, StoreError>>;

  /// Stores `value` under `key`, replacing what was there.
  fn set<'a>(
    &'a self,
    key: &'a str,
    value: Vec<u8>,
  ) -> BoxFuture<'a, Result<(), StoreError>>;
}

/// Keeps the copy in this process only, for tests or to share it between clients.
#[derive(Default)]
pub struct MemoryStore {
  // Shared by every client that holds this store. The lock is never held
  // across an await.
  entries: Mutex<HashMap<String, Vec<u8>>>,
}

impl MemoryStore {
  /// An empty store.
  pub fn new() -> Self {
    Self::default()
  }
}

impl Store for MemoryStore {
  fn get<'a>(
    &'a self,
    key: &'a str,
  ) -> BoxFuture<'a, Result<Option<Vec<u8>>, StoreError>> {
    let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
    let value = entries.get(key).cloned();
    Box::pin(async move { Ok(value) })
  }

  fn set<'a>(
    &'a self,
    key: &'a str,
    value: Vec<u8>,
  ) -> BoxFuture<'a, Result<(), StoreError>> {
    let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
    entries.insert(key.to_owned(), value);
    Box::pin(async { Ok(()) })
  }
}

/// Keeps one encrypted file per server and token, readable by the current user
/// only.
#[derive(Clone, Debug)]
pub struct FileStore {
  dir: PathBuf,
  /// Held by the thread that reads or writes, so a folder that hangs costs one
  /// thread and not one per call. A Tokio mutex, because the next call waits for
  /// it in async code.
  turn: Arc<AsyncMutex<()>>,
}

impl FileStore {
  /// A store in `dir`. The folder is created on the first write, readable by
  /// its owner only.
  pub fn new(dir: impl Into<PathBuf>) -> Self {
    Self {
      dir: dir.into(),
      turn: Arc::default(),
    }
  }

  /// Runs `work` on a thread of its own. A runtime waits for its blocking
  /// threads when it's dropped, so on one of those a folder that hangs, such as
  /// a lost network mount, would keep the program from ending.
  async fn on_a_thread<T: Send + 'static>(
    &self,
    work: impl FnOnce(&Self) -> io::Result<T> + Send + 'static,
  ) -> Result<T, StoreError> {
    let turn = Arc::clone(&self.turn).lock_owned().await;
    let store = self.clone();
    let (sender, receiver) = oneshot::channel();
    thread::Builder::new()
      .name("dopbase-store".to_owned())
      .spawn(move || {
        // Fails when the caller stopped waiting.
        let _ = sender.send(work(&store));
        drop(turn);
      })?;
    Ok(receiver.await??)
  }

  fn path(
    &self,
    key: &str,
  ) -> io::Result<PathBuf> {
    let hex = !key.is_empty() && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !hex {
      return Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "store keys must be hex",
      ));
    }
    Ok(self.dir.join(format!("{key}.bin")))
  }

  fn read(
    &self,
    key: &str,
  ) -> io::Result<Option<Vec<u8>>> {
    let path = self.path(key)?;
    match check_dir(&self.dir).and_then(|()| fs::read(path)) {
      Ok(value) => Ok(Some(value)),
      Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
      Err(error) => Err(error),
    }
  }

  /// Writes a temporary file and renames it, so a reader never sees half a copy.
  fn write(
    &self,
    key: &str,
    value: &[u8],
  ) -> io::Result<()> {
    let path = self.path(key)?;
    create_dir(&self.dir)?;
    check_dir(&self.dir)?;
    let suffix = getrandom::u64().map_err(io::Error::from)?;
    let temp = self.dir.join(format!("{key}.{suffix:016x}.tmp"));
    let written = write_private(&temp, value).and_then(|()| fs::rename(&temp, &path));
    if written.is_err() {
      // Best effort: the write's own error is the one worth reporting.
      let _ = fs::remove_file(&temp);
    }
    written
  }
}

impl Store for FileStore {
  fn get<'a>(
    &'a self,
    key: &'a str,
  ) -> BoxFuture<'a, Result<Option<Vec<u8>>, StoreError>> {
    let key = key.to_owned();
    Box::pin(self.on_a_thread(move |store| store.read(&key)))
  }

  fn set<'a>(
    &'a self,
    key: &'a str,
    value: Vec<u8>,
  ) -> BoxFuture<'a, Result<(), StoreError>> {
    let key = key.to_owned();
    Box::pin(self.on_a_thread(move |store| store.write(&key, &value)))
  }
}

#[cfg(unix)]
fn create_dir(dir: &Path) -> io::Result<()> {
  use std::os::unix::fs::DirBuilderExt;
  fs::DirBuilder::new()
    .recursive(true)
    .mode(0o700)
    .create(dir)
}

#[cfg(not(unix))]
fn create_dir(dir: &Path) -> io::Result<()> {
  fs::create_dir_all(dir)
}

#[cfg(unix)]
fn write_private(
  path: &Path,
  value: &[u8],
) -> io::Result<()> {
  use std::{io::Write, os::unix::fs::OpenOptionsExt};
  fs::OpenOptions::new()
    .write(true)
    .create_new(true)
    .mode(0o600)
    .open(path)?
    .write_all(value)
}

#[cfg(not(unix))]
fn write_private(
  path: &Path,
  value: &[u8],
) -> io::Result<()> {
  use std::io::Write;
  fs::OpenOptions::new()
    .write(true)
    .create_new(true)
    .open(path)?
    .write_all(value)
}

/// `create_dir`'s mode doesn't apply to a folder that already exists, so check
/// who owns it and that others can't write to it.
#[cfg(unix)]
fn check_dir(dir: &Path) -> io::Result<()> {
  use std::os::unix::fs::MetadataExt;
  let metadata = fs::symlink_metadata(dir)?;
  let ours = metadata.uid() == rustix::process::getuid().as_raw();
  if !metadata.is_dir() || !ours || metadata.mode() & 0o002 != 0 {
    return Err(io::Error::new(
      io::ErrorKind::PermissionDenied,
      format!(
        "{} must be a folder this user owns and others can't write to",
        dir.display()
      ),
    ));
  }
  Ok(())
}

/// Without Unix owners, only check that the path is a folder.
#[cfg(not(unix))]
fn check_dir(dir: &Path) -> io::Result<()> {
  if fs::symlink_metadata(dir)?.is_dir() {
    return Ok(());
  }
  Err(io::Error::new(
    io::ErrorKind::PermissionDenied,
    format!("{} must be a folder", dir.display()),
  ))
}

/// `DOPBASE_CACHE_DIR` if set. Otherwise the user's cache folder on a server,
/// and a per-user folder in the temp dir on serverless, where the home
/// directory is often read-only or missing.
pub(crate) fn default_cache_dir(long_running: bool) -> PathBuf {
  if let Some(dir) = read_env("DOPBASE_CACHE_DIR") {
    return dir.into();
  }
  if long_running && let Some(dir) = user_cache_dir() {
    return dir.join("dopbase");
  }
  // The temp dir is shared, so another user could create a fixed name first.
  std::env::temp_dir().join(format!("dopbase-{}", current_user()))
}

/// The folder Go's `os.UserCacheDir` picks, so both SDKs share a copy.
fn user_cache_dir() -> Option<PathBuf> {
  let absolute = |name: &str| {
    read_env(name)
      .map(PathBuf::from)
      .filter(|dir| dir.is_absolute())
  };
  if cfg!(windows) {
    absolute("LocalAppData")
  } else if cfg!(target_vendor = "apple") {
    absolute("HOME").map(|home| home.join("Library/Caches"))
  } else {
    absolute("XDG_CACHE_HOME").or_else(|| absolute("HOME").map(|home| home.join(".cache")))
  }
}

#[cfg(unix)]
fn current_user() -> String {
  rustix::process::getuid().as_raw().to_string()
}

#[cfg(not(unix))]
fn current_user() -> String {
  let name = read_env("USERNAME").unwrap_or_else(|| "user".to_owned());
  name
    .chars()
    .map(|c| {
      if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
        c
      } else {
        '_'
      }
    })
    .collect()
}
