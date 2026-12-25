use crate::{
  environ::read_env,
  error::{Error, code},
};
use std::time::Duration;
use url::{Host, Url};

const RUNTIME_PATH: &str = "/api/v1/runtime/secrets";
const MIN_INTERVAL: Duration = Duration::from_secs(15);
const DEFAULT_INTERVAL: Duration = Duration::from_secs(5 * 60);
const DEFAULT_TTL: Duration = Duration::from_secs(60);
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_RETRIES: u32 = 2;
const MAX_RETRIES: u32 = 5;
const DEFAULT_FALLBACK_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How the token appears anywhere a person could read it.
pub(crate) const REDACTED_TOKEN: &str = "dbs_***";

/// How values stay fresh after the first `load`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Refresh {
  /// [`Refresh::Ttl`] on serverless platforms (AWS Lambda, Cloud Run, Cloud
  /// Functions, Azure Functions, Vercel, Netlify) and [`Refresh::Poll`]
  /// everywhere else.
  #[default]
  Auto,
  /// One fetch, at the first `load`.
  Once,
  /// A check every `interval`, in a background task.
  Poll,
  /// Values are trusted for `ttl`. The next `load` after that checks with the
  /// server before it returns.
  Ttl,
}

/// What the caller set. `None` means the environment variable or the default.
#[derive(Clone, Default)]
pub(crate) struct Settings {
  pub server: Option<String>,
  pub token: Option<String>,
  pub env: Option<String>,
  pub refresh: Refresh,
  pub interval: Option<Duration>,
  pub ttl: Option<Duration>,
  pub timeout: Option<Duration>,
  pub retries: Option<u32>,
  pub fallback_max_age: Option<Duration>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
  Once,
  Poll,
  Ttl,
}

pub(crate) struct Config {
  /// The server's origin plus any base path, with no trailing slash. It feeds
  /// the stored copy's name and key, so it has to match the Node SDK's byte
  /// for byte.
  pub base_url: Url,
  pub base: String,
  pub endpoint: String,
  pub token: String,
  pub reference: Option<String>,
  pub refresh: Mode,
  pub interval: Duration,
  pub ttl: Duration,
  pub timeout: Duration,
  pub retries: u32,
  pub fallback_max_age: Duration,
  pub long_running: bool,
}

impl Config {
  pub fn resolve(settings: Settings) -> Result<Self, Error> {
    let (base_url, base) = normalize_server(setting(settings.server, "DOPBASE_SERVER").as_deref())?;
    let token = check_token(setting(settings.token, "DOPBASE_TOKEN").as_deref())?;
    let reference = setting(settings.env, "DOPBASE_ENV");
    let mut endpoint = format!("{base}{RUNTIME_PATH}");
    if let Some(reference) = &reference {
      endpoint.push_str("?reference=");
      endpoint.push_str(&encode_uri_component(reference));
    }

    let long_running = !on_serverless();
    let refresh = match settings.refresh {
      Refresh::Auto if long_running => Mode::Poll,
      Refresh::Auto | Refresh::Ttl => Mode::Ttl,
      Refresh::Once => Mode::Once,
      Refresh::Poll => Mode::Poll,
    };
    let interval = settings.interval.unwrap_or(DEFAULT_INTERVAL);
    if interval < MIN_INTERVAL {
      return Err(invalid("interval must be at least 15s."));
    }
    let timeout = settings.timeout.unwrap_or(DEFAULT_TIMEOUT);
    if timeout.is_zero() {
      return Err(invalid("timeout must be more than 0."));
    }
    let retries = settings.retries.unwrap_or(DEFAULT_RETRIES);
    if retries > MAX_RETRIES {
      return Err(invalid("retries must be from 0 to 5."));
    }

    Ok(Self {
      base_url,
      base,
      endpoint,
      token,
      reference,
      refresh,
      interval,
      ttl: settings.ttl.unwrap_or(DEFAULT_TTL),
      timeout,
      retries,
      fallback_max_age: settings
        .fallback_max_age
        .unwrap_or(DEFAULT_FALLBACK_MAX_AGE),
      long_running,
    })
  }
}

fn invalid(message: &str) -> Error {
  Error::config(code::CONFIG_INVALID, message)
}

/// The caller's value, else the environment variable. Empty counts as unset.
fn setting(
  value: Option<String>,
  name: &str,
) -> Option<String> {
  value
    .filter(|value| !value.is_empty())
    .or_else(|| read_env(name))
}

/// Turns `acme.dopbase.dev` into `https://acme.dopbase.dev`. Keeps a base path
/// and drops a trailing slash.
fn normalize_server(raw: Option<&str>) -> Result<(Url, String), Error> {
  let host = raw.unwrap_or_default().trim();
  if host.is_empty() {
    return Err(Error::config(
      code::HOST_MISSING,
      format!(
        "No Dopbase server. Set DOPBASE_SERVER (for example acme.dopbase.dev) or call server().{}",
        old_name_hint()
      ),
    ));
  }
  let refuse = |message: &str| Err(Error::config(code::HOST_INVALID, message));
  let parsed = if has_scheme(host) {
    Url::parse(host)
  } else {
    Url::parse(&format!("https://{host}"))
  };
  let Ok(url) = parsed else {
    return refuse("DOPBASE_SERVER isn't a valid host or URL.");
  };
  match url.scheme() {
    "https" | "http" => {}
    "dop" => {
      return refuse(
        "dop:// connection strings aren't supported. Set DOPBASE_SERVER and DOPBASE_TOKEN instead.",
      );
    }
    _ => return refuse("DOPBASE_SERVER must use https://."),
  }
  if !url.username().is_empty() || url.password().is_some() {
    return refuse("DOPBASE_SERVER can't contain credentials. Put the token in DOPBASE_TOKEN.");
  }
  if url.query().is_some_and(|query| !query.is_empty())
    || url.fragment().is_some_and(|fragment| !fragment.is_empty())
  {
    return refuse("DOPBASE_SERVER can't have a query string or #fragment.");
  }
  if url.scheme() == "http" && !is_local(&url) {
    return Err(Error::config(
      code::HOST_INSECURE,
      "Plain http:// is only allowed for localhost. Use https:// for this host.",
    ));
  }
  let base = format!(
    "{}{}",
    url.origin().ascii_serialization(),
    url.path().trim_end_matches('/')
  );
  Ok((url, base))
}

/// Whether `raw` starts with `scheme://`.
fn has_scheme(raw: &str) -> bool {
  raw.split_once("://").is_some_and(|(scheme, _)| {
    scheme.starts_with(|c: char| c.is_ascii_alphabetic())
      && scheme
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
  })
}

pub(crate) fn is_local(url: &Url) -> bool {
  match url.host() {
    Some(Host::Domain(name)) => name == "localhost",
    Some(Host::Ipv4(ip)) => ip == std::net::Ipv4Addr::LOCALHOST,
    Some(Host::Ipv6(ip)) => ip == std::net::Ipv6Addr::LOCALHOST,
    None => false,
  }
}

/// Two names look right but aren't read: Dopbase 0.2.4 renamed the CLI's
/// `DOPBASE_URL` to `DOPBASE_SERVER`, and to a Dopbase server `DOPBASE_HOST`
/// is the address it listens on.
fn old_name_hint() -> String {
  let set: Vec<&str> = ["DOPBASE_HOST", "DOPBASE_URL"]
    .into_iter()
    .filter(|name| read_env(name).is_some())
    .collect();
  match set.as_slice() {
    [] => String::new(),
    names => format!(
      "\n{} {} set, but the SDK reads the server only from DOPBASE_SERVER.",
      names.join(" and "),
      if names.len() == 1 { "is" } else { "are" }
    ),
  }
}

fn check_token(raw: Option<&str>) -> Result<String, Error> {
  let token = raw.unwrap_or_default().trim();
  if token.is_empty() {
    return Err(Error::config(
      code::TOKEN_MISSING,
      "No runner token. Set DOPBASE_TOKEN or call token().",
    ));
  }
  let valid = token.strip_prefix("dbs_").is_some_and(|secret| {
    secret.len() == 43
      && secret
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
  });
  if !valid {
    return Err(Error::config(
      code::TOKEN_INVALID,
      "DOPBASE_TOKEN isn't a runner token. It should be dbs_ followed by 43 characters.",
    ));
  }
  Ok(token.to_owned())
}

/// Platforms that freeze or stop the process between requests, where a
/// background task can't keep polling.
const SERVERLESS_ENV: [&str; 6] = [
  "VERCEL",
  "AWS_LAMBDA_FUNCTION_NAME",
  "NETLIFY",
  "K_SERVICE",
  "FUNCTION_TARGET",
  "FUNCTIONS_WORKER_RUNTIME",
];

fn on_serverless() -> bool {
  SERVERLESS_ENV.iter().any(|name| read_env(name).is_some())
}

/// Escapes a query value the way JavaScript's `encodeURIComponent` does, so a
/// reference with a space reaches the server as it does from the Node SDK.
fn encode_uri_component(value: &str) -> String {
  let mut encoded = String::with_capacity(value.len());
  for byte in value.bytes() {
    if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
      encoded.push(char::from(byte));
    } else {
      encoded.push_str(&format!("%{byte:02X}"));
    }
  }
  encoded
}
