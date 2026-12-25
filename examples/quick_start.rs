//! Loads the secrets and prints their names, then waits for a change.
//!
//! ```bash
//! DOPBASE_SERVER=acme.dopbase.dev DOPBASE_TOKEN=dbs_... cargo run --example quick_start
//! ```

use dopbase::{Client, Refresh};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
  let secrets = Client::builder()
    .refresh(Refresh::Poll)
    .interval(Duration::from_secs(15))
    .build()?;
  secrets.load().await?;

  if let Some(snapshot) = secrets.snapshot() {
    println!("{}/{}", snapshot.project, snapshot.environment);
  }
  for key in secrets.all().keys() {
    println!("  {key}");
  }

  secrets.on_change(|_, changes| {
    println!("changed: {:?}", changes.keys().collect::<Vec<_>>());
  });
  println!("Change a secret in Dopbase to see it here. Ctrl+C stops.");
  tokio::signal::ctrl_c().await?;
  Ok(())
}
