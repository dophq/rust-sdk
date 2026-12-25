//! Fills the process environment, the way a dotenv loader does.
//!
//! ```bash
//! DOPBASE_SERVER=acme.dopbase.dev DOPBASE_TOKEN=dbs_... cargo run --example load_env -- DATABASE_URL
//! ```

#[expect(unsafe_code, reason = "loading the environment is what this shows")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
  // SAFETY: this is the first line of main, so no other thread is running.
  unsafe { dopbase::load_env()? };

  for name in std::env::args().skip(1) {
    let state = if std::env::var_os(&name).is_some() {
      "set"
    } else {
      "not set"
    };
    println!("{name}: {state}");
  }
  Ok(())
}
