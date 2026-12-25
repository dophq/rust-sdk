use crate::environ::read_env;
use std::io::{self, Write};

/// Writes the SDK's messages as `tracing` events with the target `dopbase`.
#[derive(Clone, Copy)]
pub(crate) struct Log {
  /// `DEBUG=dopbase`, as in the other SDKs: print everything to stderr too.
  to_stderr: bool,
}

impl Log {
  pub fn from_env() -> Self {
    let to_stderr = read_env("DEBUG").is_some_and(|value| {
      value
        .split(',')
        .any(|name| matches!(name.trim(), "dopbase" | "dopbase:*" | "*"))
    });
    Self { to_stderr }
  }

  pub fn debug(
    self,
    message: &str,
  ) {
    tracing::debug!(target: "dopbase", "{message}");
    if self.to_stderr {
      print(message);
    }
  }

  /// Without a `tracing` subscriber a warning would go nowhere, and running on
  /// an old copy of the secrets is something a person has to be able to see.
  pub fn warn(
    self,
    message: &str,
  ) {
    tracing::warn!(target: "dopbase", "{message}");
    if self.to_stderr || !tracing::dispatcher::has_been_set() {
      print(message);
    }
  }
}

/// `eprintln!` panics when nobody reads stderr any more, which would end the
/// background task.
fn print(message: &str) {
  let _ = writeln!(io::stderr(), "[dopbase] {message}");
}
