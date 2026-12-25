use crate::{
  client::{Client, ClientBuilder, Values},
  error::{Error, ErrorKind, code},
};
use std::{
  collections::{BTreeSet, HashMap},
  env,
  sync::{LazyLock, Mutex, PoisonError},
};

/// Variables that `inject` removed from the environment. A later client in the
/// same process still finds `DOPBASE_TOKEN` here, while child processes and
/// libraries that read the environment don't. The lock is held only for a
/// lookup or an insert.
static TAKEN: LazyLock<Mutex<HashMap<&'static str, String>>> = LazyLock::new(Mutex::default);

const TOKEN: &str = "DOPBASE_TOKEN";

/// `name` from the environment, then from what `inject` took. Empty counts as unset.
pub(crate) fn read_env(name: &str) -> Option<String> {
  env::var(name)
    .ok()
    .filter(|value| !value.is_empty())
    .or_else(|| {
      let taken = TAKEN.lock().unwrap_or_else(PoisonError::into_inner);
      taken.get(name).cloned()
    })
}

/// The names `dopbase run` refuses to inject from stored secrets.
const RESERVED: [&str; 4] = ["PATH", "HOME", "PS1", "PS2"];
const RESERVED_PREFIXES: [&str; 3] = ["DOPBASE_", "XDG_", "LC_"];
/// Names that make a program load extra code or run extra commands. The list
/// `dopbase run` has, so a stored secret can't do here what it can't do there.
const CODE_LOADING: [&str; 32] = [
  // Dynamic loaders.
  "LD_PRELOAD",
  "LD_LIBRARY_PATH",
  "LD_AUDIT",
  "DYLD_INSERT_LIBRARIES",
  "DYLD_LIBRARY_PATH",
  "DYLD_FRAMEWORK_PATH",
  // Language runtimes.
  "NODE_OPTIONS",
  "NODE_PATH",
  "PERL5OPT",
  "PERL5LIB",
  "PYTHONWARNINGS",
  "PYTHONPATH",
  "RUBYOPT",
  "RUBYLIB",
  "JAVA_TOOL_OPTIONS",
  "JDK_JAVA_OPTIONS",
  "_JAVA_OPTIONS",
  "PHPRC",
  // Shells.
  "BASH_ENV",
  "PROMPT_COMMAND",
  "ZDOTDIR",
  // Git, SSH and the programs they open.
  "GIT_SSH",
  "GIT_SSH_COMMAND",
  "GIT_PROXY_COMMAND",
  "GIT_EXTERNAL_DIFF",
  "GIT_ASKPASS",
  "SSH_ASKPASS",
  "GIT_PAGER",
  "GIT_EDITOR",
  "PAGER",
  "EDITOR",
  "VISUAL",
];
/// `GIT_CONFIG_COUNT` with `GIT_CONFIG_KEY_n` and `GIT_CONFIG_VALUE_n` sets any
/// Git option, the ones that run commands included.
const CODE_LOADING_PREFIXES: [&str; 1] = ["GIT_CONFIG_"];

/// Whether `key` is one of `names` or starts with one of `prefixes`. Windows
/// ignores the case of a variable's name, so `node_options` is `NODE_OPTIONS`
/// there.
fn is_listed(
  key: &str,
  names: &[&str],
  prefixes: &[&str],
) -> bool {
  let same = |name: &str, key: &str| {
    if cfg!(windows) {
      name.eq_ignore_ascii_case(key)
    } else {
      name == key
    }
  };
  names.iter().any(|name| same(name, key))
    || prefixes.iter().any(|prefix| {
      key
        .get(..prefix.len())
        .is_some_and(|start| same(prefix, start))
    })
}

/// Which values [`Client::inject`] and [`load_env_with`] write into the
/// environment.
#[derive(Clone, Debug, Default)]
pub struct InjectOptions {
  overwrite: bool,
  only: Option<BTreeSet<String>>,
  exclude: BTreeSet<String>,
  prefix: String,
  allow: BTreeSet<String>,
  keep_token: bool,
}

impl InjectOptions {
  /// Every value whose variable isn't set yet, except reserved and
  /// code-loading names.
  pub fn new() -> Self {
    Self::default()
  }

  /// Replaces variables that are already set.
  #[must_use]
  pub fn overwrite(
    mut self,
    overwrite: bool,
  ) -> Self {
    self.overwrite = overwrite;
    self
  }

  /// Injects just these keys.
  #[must_use]
  pub fn only<K: Into<String>>(
    mut self,
    keys: impl IntoIterator<Item = K>,
  ) -> Self {
    self.only = Some(keys.into_iter().map(Into::into).collect());
    self
  }

  /// Never injects these keys.
  #[must_use]
  pub fn exclude<K: Into<String>>(
    mut self,
    keys: impl IntoIterator<Item = K>,
  ) -> Self {
    self.exclude = keys.into_iter().map(Into::into).collect();
    self
  }

  /// Injects only keys that start with `prefix`.
  #[must_use]
  pub fn prefix(
    mut self,
    prefix: impl Into<String>,
  ) -> Self {
    self.prefix = prefix.into();
    self
  }

  /// Code-loading names, such as `LD_PRELOAD`, to inject anyway.
  #[must_use]
  pub fn allow<K: Into<String>>(
    mut self,
    names: impl IntoIterator<Item = K>,
  ) -> Self {
    self.allow = names.into_iter().map(Into::into).collect();
    self
  }

  /// Leaves `DOPBASE_TOKEN` in the environment. It's removed otherwise, so
  /// child processes can't read it.
  #[must_use]
  pub fn keep_token(
    mut self,
    keep: bool,
  ) -> Self {
    self.keep_token = keep;
    self
  }

  fn wants(
    &self,
    key: &str,
  ) -> bool {
    self.only.as_ref().is_none_or(|only| only.contains(key))
      && !self.exclude.contains(key)
      && key.starts_with(&self.prefix)
      && !is_listed(key, &RESERVED, &RESERVED_PREFIXES)
  }
}

/// What an injection will do to the environment.
pub(crate) struct Plan<'a> {
  set: Vec<(&'a str, &'a str)>,
  remove: Vec<String>,
  /// Code-loading names skipped because the options didn't allow them.
  pub blocked: Vec<&'a str>,
  take_token: bool,
}

impl<'a> Plan<'a> {
  /// Keys an earlier injection set (`owned`) may be replaced, or removed when
  /// they are gone. Anything else that is set stays, unless the options say to
  /// overwrite it.
  pub fn new(
    values: &'a Values,
    options: &InjectOptions,
    owned: &BTreeSet<String>,
  ) -> Result<Self, Error> {
    let mut plan = Self {
      set: Vec::new(),
      remove: owned
        .iter()
        .filter(|key| !values.contains_key(key))
        .cloned()
        .collect(),
      blocked: Vec::new(),
      take_token: !options.keep_token,
    };
    for (key, value) in values.iter().filter(|(key, _)| options.wants(key)) {
      if is_listed(key, &CODE_LOADING, &CODE_LOADING_PREFIXES) && !options.allow.contains(key) {
        plan.blocked.push(key);
      } else if options.overwrite || owned.contains(key) || env::var_os(key).is_none() {
        // std::env::set_var panics on these. The server refuses them, but
        // defaults come from the program.
        if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
          return Err(Error::new(
            ErrorKind::Config,
            code::INJECT_FAILED,
            format!(
              "Couldn't write {key:?} into the environment: a name can't be empty or contain '=' or NUL, and a value can't contain NUL."
            ),
          ));
        }
        plan.set.push((key, value));
      }
    }
    Ok(plan)
  }

  /// Returns how many variables were set.
  ///
  /// # Safety
  ///
  /// The same as [`std::env::set_var`]: on Unix, no other thread may read or
  /// write the environment meanwhile.
  #[expect(
    unsafe_code,
    reason = "changing the environment is unsafe since Rust 2024"
  )]
  pub unsafe fn apply(
    self,
    owned: &mut BTreeSet<String>,
  ) -> usize {
    let count = self.set.len();
    for (key, value) in self.set {
      // SAFETY: the caller promises that no other thread uses the environment.
      unsafe { env::set_var(key, value) };
      owned.insert(key.to_owned());
    }
    for key in self.remove {
      // SAFETY: as above.
      unsafe { env::remove_var(&key) };
      owned.remove(&key);
    }
    if self.take_token
      && let Ok(token) = env::var(TOKEN)
    {
      TAKEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(TOKEN, token);
      // SAFETY: as above.
      unsafe { env::remove_var(TOKEN) };
    }
    count
  }
}

/// Loads the secrets once and writes them into the process environment, the
/// way a dotenv loader does. Call it first thing in a plain `fn main`, before
/// you start an async runtime:
///
/// ```no_run
/// fn main() -> Result<(), Box<dyn std::error::Error>> {
///   // SAFETY: this is the first line of main, so no other thread is running.
///   unsafe { dopbase::load_env()? };
///
///   let url = std::env::var("DATABASE_URL")?;
///   // Start your async runtime here.
/// #  let _ = url;
///   Ok(())
/// }
/// ```
///
/// Variables that are already set win over the ones from Dopbase. See
/// [`InjectOptions`] to change that, with [`load_env_with`].
///
/// # Errors
///
/// Fails when the secrets can't be loaded, or when it's called from async code.
///
/// # Safety
///
/// The same as [`std::env::set_var`]: on Unix, no other thread may read or
/// write the environment meanwhile. `#[tokio::main]` starts its threads before
/// your code runs, so this doesn't belong inside it. The threads this function
/// starts have ended before it writes anything, except the one that reads and
/// writes the stored copy, which never uses the environment.
#[expect(unsafe_code, reason = "it changes the environment")]
pub unsafe fn load_env() -> Result<(), Error> {
  // SAFETY: the caller makes the same promise.
  unsafe { load_env_with(Client::builder(), &InjectOptions::new()) }
}

/// [`load_env`] with your own client and injection options. The client loads
/// once, whatever its refresh mode.
///
/// # Errors
///
/// See [`load_env`].
///
/// # Safety
///
/// See [`load_env`].
#[expect(unsafe_code, reason = "it changes the environment")]
pub unsafe fn load_env_with(
  builder: ClientBuilder,
  options: &InjectOptions,
) -> Result<(), Error> {
  crate::blocking::refuse_async()?;
  let client = builder.refresh(crate::Refresh::Once).build()?;
  let runtime = tokio::runtime::Builder::new_current_thread()
    .enable_all()
    .build()
    .map_err(crate::blocking::runtime_failed)?;
  let loaded = runtime.block_on(client.load());
  // Waits for its threads: a DNS lookup on one of them may use the environment.
  drop(runtime);
  loaded?;
  // SAFETY: the caller promises that no other thread uses the environment. The
  // runtime's own threads have ended, and `FileStore`'s only touches files.
  unsafe { client.inject(options) }
}
