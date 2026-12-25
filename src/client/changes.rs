use super::values::Values;

/// The keys a refresh added, changed or removed. It holds key names only,
/// never values. Each list is sorted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChangeSet {
  /// Keys that weren't there before.
  pub added: Vec<String>,
  /// Keys whose value is different.
  pub changed: Vec<String>,
  /// Keys that are gone.
  pub removed: Vec<String>,
}

impl ChangeSet {
  pub(super) fn between(
    before: &Values,
    after: &Values,
  ) -> Self {
    let mut changes = Self::default();
    for (key, value) in after {
      match before.get(key) {
        None => changes.added.push(key.to_owned()),
        Some(old) if old != value => changes.changed.push(key.to_owned()),
        Some(_) => {}
      }
    }
    changes.removed = before
      .keys()
      .filter(|key| !after.contains_key(key))
      .map(str::to_owned)
      .collect();
    changes
  }

  /// Every key in the set: added, then changed, then removed.
  pub fn keys(&self) -> impl Iterator<Item = &str> {
    [&self.added, &self.changed, &self.removed]
      .into_iter()
      .flatten()
      .map(String::as_str)
  }

  /// Whether nothing changed.
  pub fn is_empty(&self) -> bool {
    self.keys().next().is_none()
  }
}
