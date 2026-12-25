use crate::{
  Env,
  support::{
    builder,
    fake::{Fake, envelope},
    socket::{Server, http},
    token,
  },
};
use dopbase::{Client, ErrorKind, Refresh};
use std::time::Duration;

fn runtime() -> tokio::runtime::Runtime {
  tokio::runtime::Builder::new_current_thread()
    .enable_all()
    .build()
    .unwrap()
}

/// Loads with nothing set in code but the transport, then checks what was asked.
fn load_from_env(fake: &Fake) -> Client {
  let client = Client::builder()
    .transport(fake.clone())
    .refresh(Refresh::Once)
    .build()
    .unwrap();
  runtime().block_on(client.load()).unwrap();
  client
}

#[test]
fn the_server_token_and_environment_come_from_the_environment() {
  let dir = tempfile::tempdir().unwrap();
  let _env = Env::with(&[
    ("DOPBASE_SERVER", "acme.dopbase.dev"),
    ("DOPBASE_TOKEN", &token()),
    ("DOPBASE_ENV", "shop/prod"),
    ("DOPBASE_CACHE_DIR", dir.path().to_str().unwrap()),
  ]);
  let fake = Fake::new([]);
  // The server answers for shop/production, so the copy isn't used later.
  load_from_env(&fake);
  let request = &fake.requests()[0];
  assert_eq!(
    request.url(),
    "https://acme.dopbase.dev/api/v1/runtime/secrets?reference=shop%2Fprod"
  );
  assert_eq!(
    request.header("authorization"),
    Some(format!("Bearer {}", token()).as_str())
  );
  let copies = std::fs::read_dir(dir.path()).unwrap().count();
  assert_eq!(copies, 1, "the copy goes to DOPBASE_CACHE_DIR");
}

#[test]
fn options_in_code_win_over_the_environment() {
  let _env = Env::with(&[
    ("DOPBASE_SERVER", "wrong.example.com"),
    ("DOPBASE_TOKEN", "wrong"),
    ("DOPBASE_ENV", "wrong"),
  ]);
  let fake = Fake::new([]);
  let client = fake.builder().env("env_1").build().unwrap();
  runtime().block_on(client.load()).unwrap();
  assert_eq!(
    fake.requests()[0].url(),
    "https://dopbase.test/api/v1/runtime/secrets?reference=env_1"
  );
}

#[test]
fn a_missing_setting_is_named() {
  let mut env = Env::with(&[("DOPBASE_TOKEN", &token())]);
  let error = Client::from_env().unwrap_err();
  assert_eq!(
    (error.kind(), error.code()),
    (ErrorKind::Config, "HOST_MISSING")
  );
  env.set("DOPBASE_SERVER", Some("acme.dopbase.dev"));
  env.set("DOPBASE_TOKEN", Some(""));
  assert_eq!(Client::from_env().unwrap_err().code(), "TOKEN_MISSING");
}

#[test]
fn names_that_look_right_are_pointed_out() {
  let mut env = Env::with(&[("DOPBASE_HOST", "acme.dopbase.dev")]);
  let hint = |error: dopbase::Error| error.to_string().lines().nth(1).unwrap().to_owned();
  assert_eq!(
    hint(Client::from_env().unwrap_err()),
    "DOPBASE_HOST is set, but the SDK reads the server only from DOPBASE_SERVER."
  );
  env.set("DOPBASE_URL", Some("acme.dopbase.dev"));
  assert_eq!(
    hint(Client::from_env().unwrap_err()),
    "DOPBASE_HOST and DOPBASE_URL are set, but the SDK reads the server only from DOPBASE_SERVER."
  );
}

/// The requests that two loads make with `Refresh::Auto` and no ttl.
fn requests_of_two_loads() -> usize {
  let fake = Fake::new([]);
  let client = fake
    .builder()
    .refresh(Refresh::Auto)
    .ttl(Duration::ZERO)
    .build()
    .unwrap();
  runtime().block_on(async {
    client.load().await.unwrap();
    client.load().await.unwrap();
  });
  fake.hits()
}

#[test]
fn auto_polls_on_a_server_and_checks_on_load_on_serverless() {
  let mut env = Env::with(&[]);
  assert_eq!(requests_of_two_loads(), 1);
  for name in [
    "VERCEL",
    "AWS_LAMBDA_FUNCTION_NAME",
    "NETLIFY",
    "K_SERVICE",
    "FUNCTION_TARGET",
    "FUNCTIONS_WORKER_RUNTIME",
  ] {
    env.set(name, Some("1"));
    assert_eq!(requests_of_two_loads(), 2, "{name}");
    env.set(name, None);
  }
}

#[cfg(unix)]
#[test]
fn the_copy_goes_to_the_users_cache_folder() {
  let home = tempfile::tempdir().unwrap();
  let mut env = Env::with(&[
    ("DOPBASE_SERVER", "acme.dopbase.dev"),
    ("DOPBASE_TOKEN", &token()),
  ]);
  env.set("HOME", Some(home.path().to_str().unwrap()));
  load_from_env(&Fake::new([]));
  let folder = if cfg!(target_vendor = "apple") {
    "Library/Caches/dopbase"
  } else {
    ".cache/dopbase"
  };
  let copies = std::fs::read_dir(home.path().join(folder)).unwrap();
  assert_eq!(copies.count(), 1);
}

#[test]
fn a_proxy_never_sees_the_requests_to_a_local_server() {
  let mut env = Env::with(&[]);
  let proxy = Server::start(|_| http("502 Bad Gateway", "", ""));
  for name in ["HTTP_PROXY", "http_proxy"] {
    env.set(name, Some(&proxy.url()));
  }
  for name in ["NO_PROXY", "no_proxy"] {
    env.set(name, None);
  }
  let body = envelope(&[], "r1").to_string();
  let server = Server::start(move |_| http("200 OK", "", &body));
  let client = builder().server(server.url()).build().unwrap();
  let loaded = runtime().block_on(client.load());
  assert!(proxy.requests().is_empty(), "the proxy got the token");
  loaded.unwrap();
}
