use crate::{
  Env, get,
  support::{
    fake::{Fake, envelope},
    socket::{Server, http},
    token,
  },
};
use dopbase::{InjectOptions, Refresh};

#[test]
fn it_fills_the_environment_from_a_server() {
  let body = envelope(&[("SDK_GREETING".to_owned(), "hello".to_owned())], "r1").to_string();
  let server = Server::start(move |_| http("200 OK", "", &body));
  let dir = tempfile::tempdir().unwrap();
  let mut env = Env::with(&[
    ("DOPBASE_SERVER", &server.url()),
    ("DOPBASE_TOKEN", &token()),
    ("DOPBASE_CACHE_DIR", dir.path().to_str().unwrap()),
  ]);
  env.restore(&["SDK_GREETING"]);
  // SAFETY: the test holds its turn with the environment.
  unsafe { dopbase::load_env() }.unwrap();
  assert_eq!(get("SDK_GREETING").as_deref(), Some("hello"));
}

#[test]
fn a_failed_load_changes_nothing() {
  let env = [("DOPBASE_SERVER", "not a host"), ("DOPBASE_TOKEN", "kept")];
  let _env = Env::with(&env);
  // SAFETY: the test holds its turn with the environment.
  let error = unsafe { dopbase::load_env() }.unwrap_err();
  assert_eq!(error.code(), "HOST_INVALID");
  assert_eq!(get("DOPBASE_TOKEN").as_deref(), Some("kept"));
}

#[test]
fn it_uses_the_builder_and_options_it_is_given() {
  let mut env = Env::with(&[]);
  env.restore(&["SDK_A", "SDK_B"]);
  let fake = Fake::new([("SDK_A", "1"), ("SDK_B", "1")]);
  let builder = fake.builder().refresh(Refresh::Poll);
  let options = InjectOptions::new().exclude(["SDK_B"]);
  // SAFETY: the test holds its turn with the environment.
  unsafe { dopbase::load_env_with(builder, &options) }.unwrap();
  assert_eq!((get("SDK_A").as_deref(), get("SDK_B")), (Some("1"), None));
}

#[test]
fn in_async_code_it_returns_an_error() {
  let _env = Env::with(&[]);
  let runtime = tokio::runtime::Runtime::new().unwrap();
  let fake = Fake::new([]);
  let result = runtime.block_on(async {
    // SAFETY: the test holds its turn with the environment.
    unsafe { dopbase::load_env_with(fake.builder(), &InjectOptions::new()) }
  });
  assert_eq!(result.unwrap_err().code(), "BLOCKING_IN_ASYNC");
  assert_eq!(fake.hits(), 0);
}
