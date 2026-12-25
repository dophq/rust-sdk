use std::{error::Error as StdError, fmt, sync::Arc, time::Duration};

/// What went wrong, for deciding what to do about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
  /// A missing or invalid server, token or option.
  Config,
  /// The token is missing, revoked, expired, or isn't a runner token. The SDK
  /// never falls back to the stored copy for it.
  Auth,
  /// The token belongs to another environment than the one you named.
  Scope,
  /// The server couldn't be reached, didn't answer in time, or the client was
  /// closed during the request (code `ABORTED`).
  Network,
  /// The server answered with a 5xx, 408 or 429.
  Server,
  /// The response, or the values, didn't pass a check. See [`Error::issues`].
  Validation,
  /// The server has no `/api/v1/runtime/secrets`.
  UnsupportedServer,
  /// The server answered with something the SDK doesn't accept, such as a redirect.
  UnexpectedResponse,
  /// Values were asked for before the first `load`.
  NotLoaded,
  /// The client was closed.
  Closed,
  /// `require` was asked for a key that isn't set.
  KeyMissing,
}

/// One validation failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
  key: Option<String>,
  message: String,
}

impl Issue {
  /// A failure of one key. Keep the secret's value out of `message`: it ends
  /// up in the error.
  pub fn new(
    key: impl Into<String>,
    message: impl Into<String>,
  ) -> Self {
    Self {
      key: Some(key.into()),
      message: message.into(),
    }
  }

  /// A failure that isn't about a single key.
  pub fn general(message: impl Into<String>) -> Self {
    Self {
      key: None,
      message: message.into(),
    }
  }

  /// The key that failed, if the issue is about one.
  pub fn key(&self) -> Option<&str> {
    self.key.as_deref()
  }

  /// What is wrong.
  pub fn message(&self) -> &str {
    &self.message
  }
}

impl fmt::Display for Issue {
  fn fmt(
    &self,
    f: &mut fmt::Formatter<'_>,
  ) -> fmt::Result {
    match &self.key {
      Some(key) => write!(f, "{key}: {}", self.message),
      None => f.write_str(&self.message),
    }
  }
}

/// The error of every failure the SDK returns. Its message never contains a
/// secret value or the token. Cloning is cheap.
#[derive(Clone)]
pub struct Error(Arc<Details>);

#[derive(Clone)]
struct Details {
  kind: ErrorKind,
  code: String,
  message: String,
  status: Option<u16>,
  request_id: Option<String>,
  issues: Vec<Issue>,
  retry_after: Option<Duration>,
  source: Option<Arc<dyn StdError + Send + Sync>>,
}

impl Error {
  pub(crate) fn new(
    kind: ErrorKind,
    code: impl Into<String>,
    message: impl Into<String>,
  ) -> Self {
    Self(Arc::new(Details {
      kind,
      code: code.into(),
      message: message.into(),
      status: None,
      request_id: None,
      issues: Vec::new(),
      retry_after: None,
      source: None,
    }))
  }

  pub(crate) fn config(
    code: &str,
    message: impl Into<String>,
  ) -> Self {
    Self::new(ErrorKind::Config, code, message)
  }

  /// Applies `change` to the details. Only used while an error is being built,
  /// when nothing else holds the `Arc`, so nothing is copied.
  fn with(
    mut self,
    change: impl FnOnce(&mut Details),
  ) -> Self {
    change(Arc::make_mut(&mut self.0));
    self
  }

  pub(crate) fn with_response(
    self,
    status: Option<u16>,
    request_id: Option<String>,
  ) -> Self {
    self.with(|details| {
      details.status = status;
      details.request_id = request_id;
    })
  }

  pub(crate) fn with_issues(
    self,
    issues: Vec<Issue>,
  ) -> Self {
    self.with(|details| details.issues = issues)
  }

  pub(crate) fn with_retry_after(
    self,
    retry_after: Option<Duration>,
  ) -> Self {
    self.with(|details| details.retry_after = retry_after)
  }

  pub(crate) fn with_source(
    self,
    source: Arc<dyn StdError + Send + Sync>,
  ) -> Self {
    self.with(|details| details.source = Some(source))
  }

  /// The kind of failure.
  pub fn kind(&self) -> ErrorKind {
    self.0.kind
  }

  /// A stable code: the server's own error code, or one of the SDK's such as
  /// `TOKEN_MISSING`, `TIMEOUT` or `SCHEMA_INVALID`.
  pub fn code(&self) -> &str {
    &self.0.code
  }

  /// The HTTP status, when the error came from a response.
  pub fn status(&self) -> Option<u16> {
    self.0.status
  }

  /// The server's `X-Request-Id`, to quote when you report a problem.
  pub fn request_id(&self) -> Option<&str> {
    self.0.request_id.as_deref()
  }

  /// What failed validation, by key where there is one.
  pub fn issues(&self) -> &[Issue] {
    &self.0.issues
  }

  pub(crate) fn retry_after(&self) -> Option<Duration> {
    self.0.retry_after
  }

  /// Worth retrying, and worth using the stored copy for. A closed client is
  /// neither: the program asked for it.
  pub(crate) fn is_availability(&self) -> bool {
    self.code() != code::ABORTED && matches!(self.kind(), ErrorKind::Network | ErrorKind::Server)
  }

  /// The token must stop pulling secrets.
  pub(crate) fn is_access(&self) -> bool {
    matches!(self.kind(), ErrorKind::Auth | ErrorKind::Scope)
  }
}

impl fmt::Display for Error {
  fn fmt(
    &self,
    f: &mut fmt::Formatter<'_>,
  ) -> fmt::Result {
    f.write_str(&self.0.message)
  }
}

impl fmt::Debug for Error {
  fn fmt(
    &self,
    f: &mut fmt::Formatter<'_>,
  ) -> fmt::Result {
    f.debug_struct("Error")
      .field("kind", &self.0.kind)
      .field("code", &self.0.code)
      .field("status", &self.0.status)
      .field("request_id", &self.0.request_id)
      .field("message", &self.0.message)
      .finish()
  }
}

impl StdError for Error {
  fn source(&self) -> Option<&(dyn StdError + 'static)> {
    self
      .0
      .source
      .as_deref()
      .map(|source| source as &(dyn StdError + 'static))
  }
}

pub(crate) mod code {
  pub const ABORTED: &str = "ABORTED";
  pub const TIMEOUT: &str = "TIMEOUT";
  pub const RESPONSE_INVALID: &str = "RESPONSE_INVALID";
  pub const SCHEMA_INVALID: &str = "SCHEMA_INVALID";
  pub const REDIRECT_REFUSED: &str = "REDIRECT_REFUSED";
  pub const NOT_LOADED: &str = "NOT_LOADED";
  pub const CLOSED: &str = "CLOSED";
  pub const KEY_MISSING: &str = "KEY_MISSING";
  pub const CONFIG_INVALID: &str = "CONFIG_INVALID";
  pub const HOST_MISSING: &str = "HOST_MISSING";
  pub const HOST_INVALID: &str = "HOST_INVALID";
  pub const HOST_INSECURE: &str = "HOST_INSECURE";
  pub const TOKEN_MISSING: &str = "TOKEN_MISSING";
  pub const TOKEN_INVALID: &str = "TOKEN_INVALID";
  pub const TOKEN_SCOPE_INVALID: &str = "TOKEN_SCOPE_INVALID";
  pub const RUNNER_TOKEN_REQUIRED: &str = "RUNNER_TOKEN_REQUIRED";
  pub const INJECT_FAILED: &str = "INJECT_FAILED";
  pub const RUNTIME_MISSING: &str = "RUNTIME_MISSING";
  pub const BLOCKING_IN_ASYNC: &str = "BLOCKING_IN_ASYNC";
}
