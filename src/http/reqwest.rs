use super::{
  api::MAX_BODY_BYTES,
  transport::{
    BoxFuture, HttpRequest, HttpResponse, Transport, TransportError, TransportErrorKind, kind_of_io,
  },
};
use crate::error::{Error, code};
use std::{error::Error as StdError, io, sync::Arc};

pub(crate) struct ReqwestTransport {
  client: reqwest::Client,
}

impl ReqwestTransport {
  /// `local` is a server on this machine. Its requests may be plain HTTP, so a
  /// proxy from `HTTP_PROXY` would read the token.
  pub fn new(local: bool) -> Result<Self, Error> {
    let mut builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
    if local {
      builder = builder.no_proxy();
    }
    let client = builder
      .build()
      .map_err(|error| {
        Error::config(
          code::CONFIG_INVALID,
          "Couldn't set up TLS. Check that the system has trusted certificates installed (the ca-certificates package on Linux).",
        )
        .with_source(Arc::new(error))
      })?;
    Ok(Self { client })
  }

  async fn exchange(
    &self,
    request: HttpRequest,
  ) -> Result<HttpResponse, reqwest::Error> {
    let mut builder = self.client.get(request.url());
    for (name, value) in request.headers() {
      builder = builder.header(name, value);
    }
    let mut request = builder.build()?;
    if let Some(token) = request.headers_mut().get_mut("authorization") {
      // Keeps it out of the debug logs of the HTTP libraries.
      token.set_sensitive(true);
    }
    let mut reply = self.client.execute(request).await?;

    // One byte over the limit is enough for the caller to refuse the body.
    let mut body = Vec::new();
    while body.len() <= MAX_BODY_BYTES {
      let Some(chunk) = reply.chunk().await? else {
        break;
      };
      let room = MAX_BODY_BYTES + 1 - body.len();
      body.extend_from_slice(&chunk[..chunk.len().min(room)]);
    }
    let mut response = HttpResponse::new(reply.status().as_u16(), body);
    for (name, value) in reply.headers() {
      if let Ok(value) = value.to_str() {
        response = response.with_header(name.as_str(), value);
      }
    }
    Ok(response)
  }
}

impl Transport for ReqwestTransport {
  fn send(
    &self,
    request: HttpRequest,
  ) -> BoxFuture<'_, Result<HttpResponse, TransportError>> {
    Box::pin(async move {
      self
        .exchange(request)
        .await
        .map_err(|error| TransportError::new(classify(&error), error.without_url()))
    })
  }
}

fn classify(error: &reqwest::Error) -> TransportErrorKind {
  if error.is_dns() {
    return TransportErrorKind::Dns;
  }
  let mut cause = error.source();
  while let Some(source) = cause {
    if let Some(kind) = kind_of(source) {
      return kind;
    }
    cause = inner(source);
  }
  TransportErrorKind::Other
}

fn kind_of(error: &(dyn StdError + 'static)) -> Option<TransportErrorKind> {
  #[cfg(feature = "native-tls")]
  if error.is::<native_tls::Error>() {
    return Some(TransportErrorKind::Tls);
  }
  if let Some(error) = error.downcast_ref::<hyper::Error>() {
    return error
      .is_incomplete_message()
      .then_some(TransportErrorKind::Reset);
  }
  match error.downcast_ref::<io::Error>()?.kind() {
    // How rustls reports a refused certificate, or an answer that isn't TLS.
    io::ErrorKind::InvalidData => Some(TransportErrorKind::Tls),
    kind => kind_of_io(kind),
  }
}

/// The next cause. `io::Error::source` skips the error it wraps, and that one
/// says whether TLS failed.
fn inner<'a>(error: &'a (dyn StdError + 'static)) -> Option<&'a (dyn StdError + 'static)> {
  match error
    .downcast_ref::<io::Error>()
    .and_then(io::Error::get_ref)
  {
    Some(wrapped) => Some(wrapped),
    None => error.source(),
  }
}
