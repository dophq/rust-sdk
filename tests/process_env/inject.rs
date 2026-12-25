use crate::{
  Env, get,
  support::{fake::Fake, token},
};
use dopbase::{Client, ClientBuilder, ErrorKind, InjectOptions};

/// A loaded client. The runtime has ended by the time it's returned.
fn loaded(builder: ClientBuilder) -> Client {
  let client = builder.build().unwrap();
  refresh(&client);
  client
}

fn refresh(client: &Client) {
  tokio::runtime::Builder::new_current_thread()
    .enable_all()
    .build()
    .unwrap()
    .block_on(client.refresh())
    .unwrap();
}

fn inject(
  client: &Client,
  options: &InjectOptions,
) {
  // SAFETY: the test holds its turn with the environment.
  unsafe { client.inject(options) }.unwrap();
}

#[test]
fn values_are_set_and_variables_already_there_win() {
  let mut env = Env::with(&[("SDK_TAKEN", "mine")]);
  env.restore(&["SDK_NEW"]);
  let fake = Fake::new([("SDK_NEW", "1"), ("SDK_TAKEN", "theirs")]);
  let client = loaded(fake.builder());
  inject(&client, &InjectOptions::new());
  assert_eq!(get("SDK_NEW").as_deref(), Some("1"));
  assert_eq!(get("SDK_TAKEN").as_deref(), Some("mine"));

  inject(&client, &InjectOptions::new().overwrite(true));
  assert_eq!(get("SDK_TAKEN").as_deref(), Some("theirs"));
}

#[test]
fn injecting_again_updates_what_was_injected_before() {
  let mut env = Env::with(&[]);
  env.restore(&["SDK_A", "SDK_B"]);
  let fake = Fake::new([("SDK_A", "1"), ("SDK_B", "1")]);
  let client = loaded(fake.builder());
  inject(&client, &InjectOptions::new());
  fake.set([("SDK_A", "2")]);
  refresh(&client);
  inject(&client, &InjectOptions::new());
  assert_eq!(get("SDK_A").as_deref(), Some("2"));
  assert_eq!(get("SDK_B"), None);
}

#[test]
fn reserved_names_are_never_set() {
  let names = ["PATH", "HOME", "PS1", "PS2", "DOPBASE_X", "XDG_X", "LC_X"];
  let mut env = Env::with(&[]);
  env.restore(&names);
  let before = names.map(get);
  let fake = Fake::new(names.map(|name| (name, "injected")));
  let client = loaded(fake.builder());
  inject(&client, &InjectOptions::new().overwrite(true).allow(names));
  assert_eq!(names.map(get), before);
}

#[test]
fn names_that_load_code_need_permission() {
  let mut env = Env::with(&[]);
  let blocked = ["BASH_ENV", "GIT_SSH_COMMAND", "GIT_CONFIG_COUNT"];
  env.restore(&blocked);
  env.restore(&["PERL5OPT"]);
  for name in blocked {
    env.set(name, None);
  }
  let [one, two, three] = blocked.map(|name| (name, "1"));
  let fake = Fake::new([one, two, three, ("PERL5OPT", "-w")]);
  let client = loaded(fake.builder());
  inject(&client, &InjectOptions::new().allow(["PERL5OPT"]));
  assert_eq!(blocked.map(get), [None, None, None]);
  assert_eq!(get("PERL5OPT").as_deref(), Some("-w"));
}

#[test]
fn names_differ_by_case_except_on_windows() {
  let names = ["bash_env", "git_config_count", "dopbase_x"];
  let mut env = Env::with(&[]);
  env.restore(&names);
  let client = loaded(Fake::new(names.map(|name| (name, "1"))).builder());
  inject(&client, &InjectOptions::new());
  let set = names.map(|name| get(name).is_some());
  assert_eq!(set, [!cfg!(windows); 3]);
}

#[test]
fn the_options_pick_the_keys() {
  let keys = ["SDK_A", "SDK_B", "OTHER_C"];
  let picked = |options: InjectOptions| {
    let mut env = Env::with(&[]);
    env.restore(&keys);
    let client = loaded(Fake::new(keys.map(|key| (key, "1"))).builder());
    inject(&client, &options);
    keys.map(|key| get(key).is_some())
  };
  let all = InjectOptions::new;
  assert_eq!(picked(all().only(["SDK_A"])), [true, false, false]);
  assert_eq!(picked(all().exclude(["SDK_A"])), [false, true, true]);
  assert_eq!(picked(all().prefix("SDK_")), [true, true, false]);
}

#[test]
fn the_token_is_taken_out_and_a_later_client_still_finds_it() {
  let _env = Env::with(&[
    ("DOPBASE_SERVER", "acme.dopbase.dev"),
    ("DOPBASE_TOKEN", &token()),
  ]);
  let client = loaded(Fake::new([]).builder());
  inject(&client, &InjectOptions::new().keep_token(true));
  assert_eq!(get("DOPBASE_TOKEN"), Some(token()));
  inject(&client, &InjectOptions::new());
  assert_eq!(get("DOPBASE_TOKEN"), None);
  assert!(Client::from_env().is_ok());
}

#[test]
fn a_default_that_cannot_be_a_variable_is_an_error_and_sets_nothing() {
  let mut env = Env::with(&[]);
  env.restore(&["SDK_A"]);
  for (key, value) in [("", "1"), ("Z=1", "1"), ("Z\0", "1"), ("Z", "1\0")] {
    let fake = Fake::new([("SDK_A", "1")]);
    let client = loaded(fake.builder().defaults([(key, value)]));
    // SAFETY: the test holds its turn with the environment.
    let error = unsafe { client.inject(&InjectOptions::new()) }.unwrap_err();
    assert_eq!(error.code(), "INJECT_FAILED", "{key:?}={value:?}");
    assert_eq!(get("SDK_A"), None);
  }
}

#[test]
fn injecting_before_load_says_so() {
  let _env = Env::with(&[]);
  let client = Fake::new([]).builder().build().unwrap();
  // SAFETY: the test holds its turn with the environment.
  let error = unsafe { client.inject(&InjectOptions::new()) }.unwrap_err();
  assert_eq!(error.kind(), ErrorKind::NotLoaded);
}
