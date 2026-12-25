use std::{error::Error as StdError, fmt, future::Future, io, pin::Pin, sync::Arc};

/// The boxed future that [`Transport`] and [`Store`](crate::Store) methods
/// return. Write `Box::pin(async move { … })`.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Sends the SDK's requests. The built-in one uses reqwest. Implement this to
/// send them another way, such as through a proxy or with your own TLS setup.
///
/// The SDK handles the timeout, retries and every status code itself, so an
/// implementation should return redirects as they are instead of following them.
pub trait Transport: Send + Sync {
  /// Sends one `GET` request and returns the whole response.
  fn send(
    &self,
    request: HttpRequest,
  ) -> BoxFuture<'_, Result<HttpResponse, TransportError>>;
}

/// A `GET` request to the Dopbase server.
#[derive(Clone)]
pub struct HttpRequest {
  pub(crate) url: String,
  pub(crate) headers: Vec<(&'static str, String)>,
}

impl HttpRequest {
  /// The full URL.
  pub fn url(&self) -> &str {
    &self.url
  }

  /// Every header, with its name in lower case. `authorization` holds the token.
  pub fn headers(&self) -> impl Iterator<Item = (&str, &str)> {
    self
      .headers
      .iter()
      .map(|(name, value)| (*name, value.as_str()))
  }

  /// The value of the header `name`, whatever its case.
  pub fn header(
    &self,
    name: &str,
  ) -> Option<&str> {
    find(self.headers(), name)
  }
}

impl fmt::Debug for HttpRequest {
  fn fmt(
    &self,
    f: &mut fmt::Formatter<'_>,
  ) -> fmt::Result {
    let names: Vec<&str> = self.headers().map(|(name, _)| name).collect();
    f.debug_struct("HttpRequest")
      .field("url", &self.url)
      .field("headers", &names)
      .finish()
  }
}

/// What the server answered.
#[derive(Clone)]
pub struct HttpResponse {
  status: u16,
  headers: Vec<(String, String)>,
  pub(crate) body: Vec<u8>,
}

impl HttpResponse {
  /// A response with no headers.
  pub fn new(
    status: u16,
    body: impl Into<Vec<u8>>,
  ) -> Self {
    Self {
      status,
      headers: Vec::new(),
      body: body.into(),
    }
  }

  /// Adds a header. The SDK reads `ETag`, `Retry-After` and `X-Request-Id`.
  #[must_use]
  pub fn with_header(
    mut self,
    name: impl Into<String>,
    value: impl Into<String>,
  ) -> Self {
    self.headers.push((name.into(), value.into()));
    self
  }

  /// The HTTP status.
  pub fn status(&self) -> u16 {
    self.status
  }

  /// The value of the header `name`, whatever its case.
  pub fn header(
    &self,
    name: &str,
  ) -> Option<&str> {
    let headers = self
      .headers
      .iter()
      .map(|(name, value)| (name.as_str(), value.as_str()));
    find(headers, name)
  }
}

impl fmt::Debug for HttpResponse {
  /// Leaves the body out: it holds the secrets.
  fn fmt(
    &self,
    f: &mut fmt::Formatter<'_>,
  ) -> fmt::Result {
    f.debug_struct("HttpResponse")
      .field("status", &self.status)
      .field("body_bytes", &self.body.len())
      .finish_non_exhaustive()
  }
}

fn find<'a>(
  mut headers: impl Iterator<Item = (&'a str, &'a str)>,
  name: &str,
) -> Option<&'a str> {
  headers
    .find(|(header, _)| header.eq_ignore_ascii_case(name))
    .map(|(_, value)| value)
}

/// Why no response arrived. It decides the [`Error`](crate::Error)'s code and message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TransportErrorKind {
  /// The server's certificate wasn't accepted (`TLS_ERROR`).
  Tls,
  /// Nothing is listening (`CONNECTION_REFUSED`).
  Refused,
  /// The host name doesn't resolve (`DNS_ERROR`).
  Dns,
  /// The connection closed before the response was complete (`CONNECTION_RESET`).
  Reset,
  /// Anything else (`NETWORK_ERROR`).
  Other,
}

/// A request that got no response.
#[derive(Clone, Debug)]
pub struct TransportError {
  pub(crate) kind: TransportErrorKind,
  pub(crate) source: Arc<dyn StdError + Send + Sync>,
}

impl TransportError {
  /// Wraps the failure the HTTP client reported.
  pub fn new(
    kind: TransportErrorKind,
    source: impl Into<Box<dyn StdError + Send + Sync>>,
  ) -> Self {
    Self {
      kind,
      source: Arc::from(source.into()),
    }
  }

  /// The kind of failure.
  pub fn kind(&self) -> TransportErrorKind {
    self.kind
  }
}

impl fmt::Display for TransportError {
  fn fmt(
    &self,
    f: &mut fmt::Formatter<'_>,
  ) -> fmt::Result {
    f.write_str(&root_cause(self.source.as_ref()).to_string())
  }
}

impl StdError for TransportError {
  fn source(&self) -> Option<&(dyn StdError + 'static)> {
    Some(self.source.as_ref())
  }
}

impl From<io::Error> for TransportError {
  fn from(error: io::Error) -> Self {
    let kind = kind_of_io(error.kind()).unwrap_or(TransportErrorKind::Other);
    Self::new(kind, error)
  }
}

pub(crate) fn kind_of_io(kind: io::ErrorKind) -> Option<TransportErrorKind> {
  match kind {
    io::ErrorKind::ConnectionRefused => Some(TransportErrorKind::Refused),
    io::ErrorKind::ConnectionReset
    | io::ErrorKind::ConnectionAborted
    | io::ErrorKind::BrokenPipe
    | io::ErrorKind::UnexpectedEof => Some(TransportErrorKind::Reset),
    _ => None,
  }
}

/// HTTP clients wrap the reason in layers such as "error sending request", and
/// only the innermost one says what happened.
fn root_cause<'a>(error: &'a (dyn StdError + 'static)) -> &'a (dyn StdError + 'static) {
  let mut cause = error;
  while let Some(source) = cause.source() {
    cause = source;
  }
  cause
}
