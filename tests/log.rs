use crate::support::fake::{Answer, Fake};
use dopbase::{Refresh, TransportErrorKind};
use std::{
  env,
  io::Read,
  process::{Command, Stdio},
  time::Duration,
};

const CHILD: &str = "DOPBASE_TEST_CLOSED_STDERR";

/// Runs itself again as a child process, since stderr belongs to a process.
#[test]
fn polling_goes_on_when_nobody_reads_stderr() {
  if env::var_os(CHILD).is_some() {
    // Ends when the parent has closed its side of stderr.
    std::io::stdin().read_to_end(&mut Vec::new()).unwrap();
    return poll_through_a_failure();
  }
  let mut child = Command::new(env::current_exe().unwrap())
    .args([
      "--exact",
      "--nocapture",
      "log::polling_goes_on_when_nobody_reads_stderr",
    ])
    .env(CHILD, "1")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
  drop(child.stderr.take());
  drop(child.stdin.take());
  let output = child.wait_with_output().unwrap();
  let printed = String::from_utf8_lossy(&output.stdout);
  assert!(printed.contains("A is 2 after the failure"), "{printed}");
}

#[tokio::main(flavor = "current_thread")]
async fn poll_through_a_failure() {
  tokio::time::pause();
  let fake = Fake::new([("A", "1")]);
  let client = fake.builder().refresh(Refresh::Poll).build().unwrap();
  client.load().await.unwrap();
  fake.next(Answer::Fail(TransportErrorKind::Refused));
  fake.set([("A", "2")]);
  tokio::time::sleep(Duration::from_secs(60 * 60)).await;
  println!("A is {} after the failure", client.get("A").unwrap());
}
