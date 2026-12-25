use dopbase::{FileStore, MemoryStore, Store};
use tempfile::tempdir;

#[tokio::test]
async fn a_memory_store_returns_the_last_value() {
  let store = MemoryStore::new();
  assert_eq!(store.get("ab").await.unwrap(), None);
  store.set("ab", b"one".to_vec()).await.unwrap();
  store.set("ab", b"two".to_vec()).await.unwrap();
  assert_eq!(store.get("ab").await.unwrap(), Some(b"two".to_vec()));
}

#[tokio::test]
async fn a_file_store_returns_the_last_value() {
  let dir = tempdir().unwrap();
  let folder = dir.path().join("a/b");
  let store = FileStore::new(&folder);
  assert_eq!(store.get("ab").await.unwrap(), None);
  store.set("ab", b"one".to_vec()).await.unwrap();
  store.set("ab", b"two".to_vec()).await.unwrap();
  assert_eq!(store.get("ab").await.unwrap(), Some(b"two".to_vec()));

  let names: Vec<_> = std::fs::read_dir(folder)
    .unwrap()
    .map(|entry| entry.unwrap().file_name())
    .collect();
  assert_eq!(names, ["ab.bin"], "no temporary file may stay behind");
}

#[tokio::test]
async fn a_key_cannot_leave_the_folder() {
  let dir = tempdir().unwrap();
  let store = FileStore::new(dir.path());
  for key in ["", "../ab", "AB", "a/b"] {
    let error = store.set(key, vec![1]).await.unwrap_err();
    assert_eq!(error.to_string(), "store keys must be hex", "{key:?}");
  }
}

#[cfg(unix)]
#[tokio::test]
async fn only_the_owner_can_read_the_copy() {
  use std::os::unix::fs::PermissionsExt;
  let dir = tempdir().unwrap();
  let folder = dir.path().join("cache");
  let store = FileStore::new(&folder);
  store.set("ab", vec![1]).await.unwrap();
  let mode = |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
  assert_eq!(mode(&folder), 0o700);
  assert_eq!(mode(&folder.join("ab.bin")), 0o600);
}

#[cfg(unix)]
#[tokio::test]
async fn a_folder_anyone_can_write_to_is_refused() {
  use std::os::unix::fs::PermissionsExt;
  let dir = tempdir().unwrap();
  let store = FileStore::new(dir.path());
  store.set("ab", vec![1]).await.unwrap();
  std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
  for error in [
    store.get("ab").await.unwrap_err(),
    store.set("ab", vec![2]).await.unwrap_err(),
  ] {
    assert!(
      error.to_string().contains("others can't write to"),
      "{error}"
    );
  }
}

#[cfg(unix)]
#[tokio::test]
async fn calls_wait_their_turn_behind_one_that_hangs() {
  use std::time::Duration;
  let dir = tempdir().unwrap();
  let store = FileStore::new(dir.path());
  store.set("cd", b"one".to_vec()).await.unwrap();
  // Reading a pipe waits until somebody writes to it.
  let pipe = dir.path().join("ab.bin");
  let made = std::process::Command::new("mkfifo").arg(&pipe).status();
  assert!(made.unwrap().success());
  let soon = Duration::from_millis(100);
  assert!(tokio::time::timeout(soon, store.get("ab")).await.is_err());
  let waiting = tokio::time::timeout(soon, store.get("cd")).await;
  assert!(waiting.is_err(), "it needed a second thread");
  std::fs::write(&pipe, b"done").unwrap();
  let answer = tokio::time::timeout(Duration::from_secs(5), store.get("cd")).await;
  assert_eq!(answer.unwrap().unwrap(), Some(b"one".to_vec()));
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_to_a_folder_is_refused() {
  let dir = tempdir().unwrap();
  let link = dir.path().join("link");
  std::fs::create_dir(dir.path().join("real")).unwrap();
  std::os::unix::fs::symlink(dir.path().join("real"), &link).unwrap();
  assert!(FileStore::new(link).set("ab", vec![1]).await.is_err());
}
