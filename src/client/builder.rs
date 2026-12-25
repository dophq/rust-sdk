use super::{Client, Values, state::Inner};
use crate::{
  config::{Config, REDACTED_TOKEN, Refresh, Settings, is_local},
  error::{Error, Issue},
  http::{reqwest::ReqwestTransport, transport::Transport},
  store::{FileStore, Store, default_cache_dir},
};
use serde::de::DeserializeOwned;
use std::{collections::BTreeMap, fmt, sync::Arc, time::Duration};

pub(super) type Validator = Arc<dyn Fn(&Values) -> Result<(), Vec<Issue>> + Send + Sync>;

#[derive(Clone, Default)]
enum Fallback {
  /// A [`FileStore`] in the default folder.
  #[default]
  Default,
  Custom(Arc<dyn Store>),
  Off,
}

/// Configures a [`Client`]. Everything you leave out comes from the
/// environment or has a default. Get one from [`Client::builder`].
#[derive(Clone, Default)]
pub struct ClientBuilder {
  settings: Settings,
  defaults: BTreeMap<String, String>,
  validators: Vec<Validator>,
  fallback: Fallback,
  transport: Option<Arc<dyn Transport>>,
}

impl ClientBuilder {
  /// The Dopbase server, such as `acme.dopbase.dev` or
  /// `https://example.com/dopbase`. Defaults to `DOPBASE_SERVER`.
  #[must_use]
  pub fn server(
    mut self,
    server: impl Into<String>,
  ) -> Self {
    self.settings.server = Some(server.into());
    self
  }

  /// A [runner token](https://docs.dopbase.com/reference/glossary#runner-token),
  /// created in the Admin UI or with `dopbase token create`. Defaults to
  /// `DOPBASE_TOKEN`.
  #[must_use]
  pub fn token(
    mut self,
    token: impl Into<String>,
  ) -> Self {
    self.settings.token = Some(token.into());
    self
  }

  /// The environment you expect the token to belong to (`env_…` or
  /// `project/env`). The server refuses before it reads any value if the token
  /// belongs to another one. Defaults to `DOPBASE_ENV`.
  #[must_use]
  pub fn env(
    mut self,
    env: impl Into<String>,
  ) -> Self {
    self.settings.env = Some(env.into());
    self
  }

  /// How values stay fresh. Defaults to [`Refresh::Auto`].
  #[must_use]
  pub fn refresh(
    mut self,
    refresh: Refresh,
  ) -> Self {
    self.settings.refresh = refresh;
    self
  }

  /// How often [`Refresh::Poll`] checks. Default 5 minutes, at least 15 seconds.
  #[must_use]
  pub fn interval(
    mut self,
    interval: Duration,
  ) -> Self {
    self.settings.interval = Some(interval);
    self
  }

  /// How long [`Refresh::Ttl`] trusts values. Default 60 seconds.
  #[must_use]
  pub fn ttl(
    mut self,
    ttl: Duration,
  ) -> Self {
    self.settings.ttl = Some(ttl);
    self
  }

  /// How long each request may take, and each call to the [`Store`]. Default 5
  /// seconds.
  #[must_use]
  pub fn timeout(
    mut self,
    timeout: Duration,
  ) -> Self {
    self.settings.timeout = Some(timeout);
    self
  }

  /// Retries after a network error, 5xx, 408 or 429. Default 2, at most 5.
  #[must_use]
  pub fn retries(
    mut self,
    retries: u32,
  ) -> Self {
    self.settings.retries = Some(retries);
    self
  }

  /// Values for keys the server doesn't return.
  #[must_use]
  pub fn defaults<K: Into<String>, V: Into<String>>(
    mut self,
    defaults: impl IntoIterator<Item = (K, V)>,
  ) -> Self {
    self.defaults.extend(
      defaults
        .into_iter()
        .map(|(key, value)| (key.into(), value.into())),
    );
    self
  }

  /// Checks the values before the client uses them. Call it more than once to
  /// add checks. Keep secret values out of the messages: they end up in the
  /// error.
  #[must_use]
  pub fn validate(
    mut self,
    check: impl Fn(&Values) -> Result<(), Vec<Issue>> + Send + Sync + 'static,
  ) -> Self {
    self.validators.push(Arc::new(check));
    self
  }

  /// Checks that the values fit `T` before the client uses them, so a later
  /// [`Client::parse::<T>`](Client::parse) always succeeds.
  #[must_use]
  pub fn validate_as<T: DeserializeOwned>(self) -> Self {
    self.validate(|values| values.parse::<T>().map(|_| ()).map_err(|issue| vec![issue]))
  }

  /// Where to keep the encrypted copy of the last good values, for cold starts
  /// and outages. Defaults to a [`FileStore`] in the user's cache folder.
  #[must_use]
  pub fn fallback(
    mut self,
    store: impl Store + 'static,
  ) -> Self {
    self.fallback = Fallback::Custom(Arc::new(store));
    self
  }

  /// Keeps no copy: a cold start then needs the server.
  #[must_use]
  pub fn no_fallback(mut self) -> Self {
    self.fallback = Fallback::Off;
    self
  }

  /// How old the copy may be and still be used when the server is down.
  /// Default 7 days.
  #[must_use]
  pub fn fallback_max_age(
    mut self,
    max_age: Duration,
  ) -> Self {
    self.settings.fallback_max_age = Some(max_age);
    self
  }

  /// Sends requests with your own [`Transport`] instead of the built-in one.
  #[must_use]
  pub fn transport(
    mut self,
    transport: impl Transport + 'static,
  ) -> Self {
    self.transport = Some(Arc::new(transport));
    self
  }

  /// Checks the options and returns a client. It makes no request.
  ///
  /// # Errors
  ///
  /// [`ErrorKind::Config`](crate::ErrorKind::Config) when the server or token is
  /// missing, or an option isn't valid.
  pub fn build(self) -> Result<Client, Error> {
    let config = Config::resolve(self.settings)?;
    let store = match self.fallback {
      Fallback::Default => {
        let dir = default_cache_dir(config.long_running);
        Some(Arc::new(FileStore::new(dir)) as Arc<dyn Store>)
      }
      Fallback::Custom(store) => Some(store),
      Fallback::Off => None,
    };
    let transport = match self.transport {
      Some(transport) => transport,
      None => Arc::new(ReqwestTransport::new(is_local(&config.base_url))?),
    };
    Ok(Client::from_inner(Inner::new(
      config,
      transport,
      store,
      self.validators,
      self.defaults,
    )))
  }
}

impl fmt::Debug for ClientBuilder {
  /// Shows the token as `dbs_***`.
  fn fmt(
    &self,
    f: &mut fmt::Formatter<'_>,
  ) -> fmt::Result {
    f.debug_struct("ClientBuilder")
      .field("server", &self.settings.server)
      .field(
        "token",
        &self.settings.token.as_ref().map(|_| REDACTED_TOKEN),
      )
      .field("env", &self.settings.env)
      .field("refresh", &self.settings.refresh)
      .finish_non_exhaustive()
  }
}
