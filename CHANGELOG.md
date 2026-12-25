# Changelog

All notable changes to the Dopbase Rust SDK are documented in this file.

## 0.1.0 - 2026-12-26

First release, as the crate [`dopbase-sdk`](https://crates.io/crates/dopbase-sdk).
It loads an environment's secrets from a [Dopbase](https://dopbase.com) server
at runtime and picks up changes without a restart, like the Node, Python and Go
SDKs.

### Added

- `Client` loads secrets with `DOPBASE_SERVER` and `DOPBASE_TOKEN`. Set
  `DOPBASE_ENV` to check that the token belongs to the environment you expect.
- `blocking::Client` does the same without an async runtime.
- `Refresh::Once`, `Poll` and `Ttl`. `Auto` polls on servers and uses a TTL on
  serverless. See [Refresh](README.md#refresh-and-secret-rotation).
- `get`, `has`, `require` and `all` read values, and `parse` fills your own type
  with serde. `defaults`, `validate` and `validate_as` set and check them.
- `on_change`, `on_change_of`, `on_error`, `snapshot` and `refresh`.
- An encrypted copy of the last good values for cold starts and outages, in the
  other SDKs' format. See
  [Offline fallback](README.md#error-handling-and-offline-fallback).
- `load_env` fills the process environment as a dotenvy replacement, then
  removes `DOPBASE_TOKEN`.
- `Error` with a `kind` to match on and a stable `code`.
- `testing::TestServer` serves values from memory for app tests.
- Cargo features `rustls` (default) and `native-tls`.
