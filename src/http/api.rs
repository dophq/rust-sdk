use super::{
  response::{ErrorCodes, RuntimeSnapshot, invalid, parse_envelope},
  transport::{HttpRequest, HttpResponse, Transport, TransportError, TransportErrorKind},
};
use crate::{
  config::{Config, is_local},
  error::{Error, ErrorKind, code},
};
use std::{
  sync::Arc,
  time::{Duration, SystemTime},
};
use tokio::time::{sleep, timeout};
use url::Url;

/// The CLI's cap on runtime responses.
pub(crate) const MAX_BODY_BYTES: usize = 4 << 20;
const MAX_ERROR_BODY_BYTES: usize = 64 << 10;
const MAX_RETRY_AFTER: Duration = Duration::from_secs(5);
const BASE_BACKOFF: Duration = Duration::from_millis(250);
const MAX_BACKOFF: Duration = Duration::from_secs(2);
const USER_AGENT: &str = concat!("dopbase-rust/", env!("CARGO_PKG_VERSION"));

pub(crate) enum Fetched {
  Unchanged {
    etag: String,
  },
  Changed {
    etag: Option<String>,
    snapshot: RuntimeSnapshot,
  },
}

/// Calls one endpoint: `GET /api/v1/runtime/secrets`, conditional on the last
/// ETag.
pub(crate) struct RuntimeApi {
  endpoint: String,
  base_url: Url,
  base: String,
  token: String,
  timeout: Duration,
  retries: u32,
  transport: Arc<dyn Transport>,
}

impl RuntimeApi {
  pub fn new(
    config: &Config,
    transport: Arc<dyn Transport>,
  ) -> Self {
    Self {
      endpoint: config.endpoint.clone(),
      base_url: config.base_url.clone(),
      base: config.base.clone(),
      token: config.token.clone(),
      timeout: config.timeout,
      retries: config.retries,
      transport,
    }
  }

  pub async fn fetch(
    &self,
    etag: Option<&str>,
  ) -> Result<Fetched, Error> {
    let mut attempt = 0;
    loop {
      let error = match self.attempt(etag).await {
        Ok(fetched) => return Ok(fetched),
        Err(error) => error,
      };
      if attempt >= self.retries || !error.is_availability() {
        return Err(error);
      }
      let delay = match error.retry_after() {
        Some(wait) if wait > MAX_RETRY_AFTER => return Err(error),
        Some(wait) => wait,
        None => backoff(attempt),
      };
      sleep(delay).await;
      attempt += 1;
    }
  }

  async fn attempt(
    &self,
    etag: Option<&str>,
  ) -> Result<Fetched, Error> {
    let mut headers = vec![
      ("authorization", format!("Bearer {}", self.token)),
      ("accept", "application/json".to_owned()),
      ("user-agent", USER_AGENT.to_owned()),
    ];
    if let Some(etag) = etag {
      headers.push(("if-none-match", etag.to_owned()));
    }
    let request = HttpRequest {
      url: self.endpoint.clone(),
      headers,
    };
    let response = timeout(self.timeout, self.transport.send(request))
      .await
      .map_err(|_| self.timed_out())?
      .map_err(|error| self.unreachable(error))?;
    self.interpret(&response, etag)
  }

  fn interpret(
    &self,
    response: &HttpResponse,
    sent_etag: Option<&str>,
  ) -> Result<Fetched, Error> {
    let status = response.status();
    let request_id = response.header("x-request-id").map(str::to_owned);
    let etag = response
      .header("etag")
      .filter(|etag| !etag.is_empty())
      .map(str::to_owned);
    match status {
      304 => match etag.or_else(|| sent_etag.map(str::to_owned)) {
        Some(etag) if sent_etag.is_some() => Ok(Fetched::Unchanged { etag }),
        _ => Err(unexpected_304().with_response(Some(status), request_id)),
      },
      300..400 => Err(
        Error::new(
          ErrorKind::UnexpectedResponse,
          code::REDIRECT_REFUSED,
          format!(
            "Dopbase at {} answered with a redirect, which the SDK refuses. Check DOPBASE_SERVER.",
            self.base
          ),
        )
        .with_response(Some(status), request_id),
      ),
      200..300 => {
        let snapshot = if response.body.len() > MAX_BODY_BYTES {
          Err(invalid("the body is larger than 4 MiB."))
        } else {
          parse_envelope(&response.body, &self.base)
        }
        .map_err(|error| error.with_response(None, request_id))?;
        Ok(Fetched::Changed { etag, snapshot })
      }
      _ => Err(
        self
          .refused(response)
          .with_response(Some(status), request_id),
      ),
    }
  }

  fn refused(
    &self,
    response: &HttpResponse,
  ) -> Error {
    let status = response.status();
    let codes = if response.body.len() > MAX_ERROR_BODY_BYTES {
      ErrorCodes::default()
    } else {
      ErrorCodes::parse(&response.body)
    };
    let said = if codes.0.is_empty() {
      String::new()
    } else {
      let pairs: Vec<String> = codes
        .0
        .iter()
        .map(|(code, message)| format!("{code}: {message}"))
        .collect();
      format!(" ({})", pairs.join("; "))
    };
    let code = codes
      .0
      .into_iter()
      .next()
      .map_or_else(|| format!("HTTP_{status}"), |(code, _)| code);

    let (kind, message) = match status {
      401 => (
        ErrorKind::Auth,
        format!("Dopbase refused the runner token: it's missing, revoked or expired{said}."),
      ),
      403 if code == code::TOKEN_SCOPE_INVALID => (
        ErrorKind::Scope,
        format!("The runner token doesn't belong to the environment in DOPBASE_ENV{said}."),
      ),
      403 if code == code::RUNNER_TOKEN_REQUIRED => (
        ErrorKind::Auth,
        format!("Dopbase refused the token: it needs a runner token{said}."),
      ),
      403 => (
        ErrorKind::Auth,
        format!("Dopbase refused the runner token access to its environment{said}."),
      ),
      404 => (
        ErrorKind::UnsupportedServer,
        format!(
          "Dopbase at {} has no /api/v1/runtime/secrets. Upgrade the server to a release with the runtime gate, or check DOPBASE_SERVER.",
          self.base
        ),
      ),
      408 | 429 | 500.. => (
        ErrorKind::Server,
        format!("Dopbase at {} returned {status}{said}.", self.base),
      ),
      _ => (
        ErrorKind::UnexpectedResponse,
        format!("Dopbase at {} returned {status}{said}.", self.base),
      ),
    };
    let retry_after = response.header("retry-after").and_then(parse_retry_after);
    Error::new(kind, code, message).with_retry_after(retry_after)
  }

  fn timed_out(&self) -> Error {
    Error::new(
      ErrorKind::Network,
      code::TIMEOUT,
      format!(
        "Dopbase at {} didn't answer within {:?}.\nCheck that DOPBASE_SERVER is right, or raise the timeout.",
        self.base, self.timeout
      ),
    )
  }

  pub fn aborted(&self) -> Error {
    Error::new(
      ErrorKind::Network,
      code::ABORTED,
      format!("The request to Dopbase at {} was cancelled.", self.base),
    )
  }

  /// The first line says what happened. The second, when there is one, says
  /// what to do about it.
  fn unreachable(
    &self,
    error: TransportError,
  ) -> Error {
    let base = &self.base;
    let (code, message) = match error.kind {
      TransportErrorKind::Tls => {
        let advice = if is_local(&self.base_url) {
          format!(
            "For local development, use http://{}.",
            self.base_url.authority()
          )
        } else {
          "Check the server's certificate, or add its CA to the system's trusted certificates."
            .to_owned()
        };
        (
          "TLS_ERROR",
          format!("Couldn't set up TLS with {base}: {error}\n{advice}"),
        )
      }
      TransportErrorKind::Refused => (
        "CONNECTION_REFUSED",
        format!(
          "Nothing is answering at {base}.\nCheck that the Dopbase server is running and that DOPBASE_SERVER is right."
        ),
      ),
      TransportErrorKind::Dns => (
        "DNS_ERROR",
        format!(
          "Couldn't find the host {}.\nCheck DOPBASE_SERVER.",
          self.base_url.host_str().unwrap_or_default()
        ),
      ),
      TransportErrorKind::Reset => (
        "CONNECTION_RESET",
        format!("Dopbase at {base} closed the connection before answering."),
      ),
      TransportErrorKind::Other => (
        "NETWORK_ERROR",
        format!("Couldn't reach Dopbase at {base}: {error}"),
      ),
    };
    Error::new(ErrorKind::Network, code, message).with_source(error.source)
  }
}

pub(crate) fn unexpected_304() -> Error {
  Error::new(
    ErrorKind::UnexpectedResponse,
    code::RESPONSE_INVALID,
    "Dopbase answered 304 to a request without an ETag.",
  )
}

/// `Retry-After` is a number of seconds or an HTTP date. A date in the past
/// means now.
fn parse_retry_after(value: &str) -> Option<Duration> {
  if let Ok(seconds) = value.trim().parse::<f64>() {
    // A number too large for a Duration still has to mean "give up".
    return (!seconds.is_nan())
      .then(|| Duration::try_from_secs_f64(seconds.max(0.0)).unwrap_or(Duration::MAX));
  }
  let at = httpdate::parse_http_date(value).ok()?;
  Some(at.duration_since(SystemTime::now()).unwrap_or_default())
}

/// Full jitter on 250 ms, 500 ms, 1 s, … capped at 2 s.
fn backoff(attempt: u32) -> Duration {
  let ceiling = BASE_BACKOFF
    .saturating_mul(1 << attempt.min(8))
    .min(MAX_BACKOFF);
  ceiling.mul_f64(random_fraction())
}

/// A number from 0 to 1, for jitter only. Without a random source the middle
/// is as good as any.
pub(crate) fn random_fraction() -> f64 {
  getrandom::u32().map_or(0.5, |n| f64::from(n) / f64::from(u32::MAX))
}
