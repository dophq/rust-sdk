# Contributing

Thanks for helping with the Dopbase Rust SDK. Bug reports, fixes and doc
improvements are all welcome. For anything security related, follow
[SECURITY.md](SECURITY.md) instead of opening an issue.

## Set up

You need Rust 1.88 or later.

```bash
git clone https://github.com/dophq/rust-sdk.git
cd rust-sdk
cargo test
```

## Before you open a pull request

Run what CI runs:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo test --no-default-features --features native-tls
cargo +1.88.0 check
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps
```

CI also tests on Windows and macOS.

Tests go in `tests/`, in a file that mirrors the one in `src/`. Tests that change
the process environment go in `tests/process_env/`, a separate binary, so they
can't disturb the others. Most tests use a fake `Transport` from `tests/support/`
and Tokio's paused clock, so they don't sleep or need a server. A new test should
fail when the code it covers is broken: break the code, watch the test fail, then
put the code back.

The code blocks in `README.md` are compiled as doctests, so `cargo test` also
catches a README that no longer matches the API.

## Where things are

| Path                      | What's in it                                                |
| ------------------------- | ----------------------------------------------------------- |
| `src/client/mod.rs`       | `Client`: `load`, `refresh`, the getters, `inject`, `close` |
| `src/client/builder.rs`   | `ClientBuilder`                                             |
| `src/client/refresh.rs`   | first load, polling, TTL checks, the stored copy            |
| `src/client/listeners.rs` | `on_change`, `on_error`, `Subscription`                     |
| `src/client/parse.rs`     | reading values into your own type with serde                |
| `src/blocking.rs`         | the client for programs without async                       |
| `src/config.rs`           | reading env vars, checking the server URL and token         |
| `src/http/`               | requests, retries, error codes, checks on the response      |
| `src/cache/`              | the encrypted copy: key derivation, AES-GCM, record format  |
| `src/store.rs`            | `Store`, `MemoryStore`, `FileStore`                         |
| `src/environ.rs`          | `load_env` and the names it refuses to set                  |
| `src/testing.rs`          | the in-memory server for users' tests                       |

## Keep in step with the other SDKs

This SDK behaves like the [Node SDK](https://github.com/dophq/node-sdk): same
environment variables, endpoint, checks, error codes and messages. A change to
behavior here should match a change there, or the README's "How it differs from
the Node SDK" section should say why it doesn't.

The encrypted copy is byte compatible across the SDKs, so they can share a cache
folder. The Node SDK wrote `tests/fixtures/node-stored-copy.json`, and the test
that reads it must keep passing. Don't change the key derivation, the record
format or the file names in one SDK only.

## Changelog

Add a line for every change users would notice under `## Unreleased` in
[CHANGELOG.md](CHANGELOG.md), grouped as Added, Changed or Fixed.

## Releasing

Maintainers only:

1. Set `version` in `Cargo.toml` to the new version, such as `0.2.0`, and run
   `cargo check` to update `Cargo.lock`.
2. Rename `## Unreleased` in `CHANGELOG.md` to `## 0.2.0 - YYYY-MM-DD`.
3. Merge to `main` and wait for CI to pass on every platform.
4. Tag that commit and push the tag:

   ```bash
   git tag 0.2.0
   git push origin 0.2.0
   ```

The release workflow checks that the tag, `Cargo.toml` and the changelog agree,
runs CI, publishes to crates.io and opens a GitHub release with the changelog
section. A published version can't be replaced. Fix a bad release with a new
version and `cargo yank` the old one.

crates.io accepts a new crate only from a person, so the first version is
published by hand with `cargo publish`. After that, add this repository, the
workflow `release.yml` and the environment `crates-io` as a
[trusted publisher](https://crates.io/docs/trusted-publishing) in the crate's
settings.
