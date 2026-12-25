//! The built-in transport, over real sockets.

use crate::support::{
  builder,
  fake::envelope,
  socket::{Server, http},
};
use dopbase::{Error, ErrorKind};
use std::{net::TcpListener, sync::Arc};
use tokio_rustls::{
  TlsAcceptor,
  rustls::{
    ServerConfig,
    crypto::aws_lc_rs,
    pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer},
  },
};

async fn failure(server: &str) -> Error {
  let client = builder().server(server).build().unwrap();
  client.load().await.unwrap_err()
}

/// A TLS server with a certificate nobody trusts.
async fn untrusted_tls() -> u16 {
  let cert = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
  let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
  let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![cert.cert.der().clone()], key)
    .unwrap();
  let acceptor = TlsAcceptor::from(Arc::new(config));
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let port = listener.local_addr().unwrap().port();
  tokio::spawn(async move {
    loop {
      let (stream, _) = listener.accept().await.unwrap();
      let _ = acceptor.accept(stream).await;
    }
  });
  port
}

#[tokio::test]
async fn an_untrusted_certificate_is_a_tls_error() {
  let port = untrusted_tls().await;
  let error = failure(&format!("https://localhost:{port}")).await;
  assert_eq!(error.code(), "TLS_ERROR", "{error}");
}

#[tokio::test]
async fn plain_http_behind_https_is_a_tls_error() {
  let server = Server::start(|_| http("400 Bad Request", "", ""));
  let error = failure(&format!("https://localhost:{}", server.address.port())).await;
  assert_eq!(error.code(), "TLS_ERROR", "{error}");
}

#[tokio::test]
async fn a_port_nothing_listens_on_is_refused() {
  let port = {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
  };
  let error = failure(&format!("http://127.0.0.1:{port}")).await;
  assert_eq!(error.kind(), ErrorKind::Network);
  assert_eq!(error.code(), "CONNECTION_REFUSED", "{error}");
}

#[tokio::test]
async fn a_connection_closed_without_an_answer_is_a_reset() {
  let server = Server::start(|_| String::new());
  let error = failure(&server.url()).await;
  assert_eq!(error.code(), "CONNECTION_RESET", "{error}");
}

#[tokio::test]
async fn a_body_that_ends_early_is_a_reset() {
  let server =
    Server::start(|_| "HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\n{\"success\"".to_owned());
  let error = failure(&server.url()).await;
  assert_eq!(error.code(), "CONNECTION_RESET", "{error}");
}

#[tokio::test]
async fn an_unknown_host_is_a_dns_error() {
  // RFC 6761 keeps .invalid out of the real DNS.
  let error = failure("https://dopbase.invalid").await;
  assert_eq!(error.code(), "DNS_ERROR", "{error}");
}

#[tokio::test]
async fn secrets_arrive_over_http_and_are_checked_with_the_etag() {
  let body = envelope(&[("GREETING".to_owned(), "héllo".to_owned())], "r1").to_string();
  let server = Server::start(move |request| {
    if request.contains("if-none-match: \"r1\"") {
      http("304 Not Modified", "etag: \"r1\"\r\n", "")
    } else {
      http("200 OK", "etag: \"r1\"\r\n", &body)
    }
  });
  let client = builder().server(server.url()).build().unwrap();
  client.load().await.unwrap();
  let snapshot = client.refresh().await.unwrap();
  assert_eq!(client.get("GREETING").as_deref(), Some("héllo"));
  assert!(!snapshot.stale);
  let requests = server.requests();
  assert_eq!(requests.len(), 2);
  assert!(
    requests[1].contains("if-none-match: \"r1\""),
    "{requests:?}"
  );
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
  let target = Server::start(|_| http("200 OK", "", "{}"));
  let location = format!("location: {}\r\n", target.url());
  let server = Server::start(move |_| http("302 Found", &location, ""));
  let error = failure(&server.url()).await;
  assert_eq!(error.code(), "REDIRECT_REFUSED");
  // Following it would have handed the token to another host.
  assert!(target.requests().is_empty());
}

#[tokio::test]
async fn reading_stops_at_the_body_limit() {
  let server = Server::start(|_| http("200 OK", "", &" ".repeat((4 << 20) + 1)));
  let error = failure(&server.url()).await;
  assert!(error.to_string().contains("larger than 4 MiB"), "{error}");
}
