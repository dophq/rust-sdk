# Dopbase SDK for Rust

[![Crates.io](https://img.shields.io/crates/v/dopbase-sdk.svg)](https://crates.io/crates/dopbase-sdk)
[![Docs.rs](https://docs.rs/dopbase-sdk/badge.svg)](https://docs.rs/dopbase-sdk)
[![CI](https://github.com/dophq/rust-sdk/actions/workflows/ci.yml/badge.svg)](https://github.com/dophq/rust-sdk/actions/workflows/ci.yml)
[![License](https://img.shields.io/crates/l/dopbase-sdk)](https://github.com/dophq/rust-sdk/blob/main/LICENSE)

Load secrets and environment variables at runtime in Rust servers, containers,
CLIs and serverless functions, without a `.env` file.

The official Rust SDK for [Dopbase](https://dopbase.com), the
[open-source](https://github.com/dophq/dopbase), self-hosted secrets manager
that ships as a single binary. It loads the secrets of a Dopbase
[environment](https://docs.dopbase.com/guide/projects-environments-secrets) into
your program with a
[runner token](https://docs.dopbase.com/reference/glossary#runner-token). If you
use [dotenvy](#migrate-from-dotenvy-or-dotenv) today, one line changes.

The SDK keeps the values in memory and checks for changes with a conditional
request. It also keeps an encrypted copy, so a cold start or a Dopbase outage
doesn't take the program down. It behaves like the
[Node](https://github.com/dophq/node-sdk),
[Python](https://github.com/dophq/py-sdk) and
[Go](https://github.com/dophq/go-sdk) SDKs: same environment variables, same
endpoint, same checks, same error codes. See
[how Dopbase works](https://dopbase.com/how-it-works) for the server side.

## Install

```bash
cargo add dopbase-sdk
cargo add tokio --features macros,rt-multi-thread
```

The crate is `dopbase-sdk`, and you import it as `dopbase`. The async client
runs on Tokio. If your program isn't async, use the
[blocking client](#blocking-client) and skip the second line. Rust 1.88 or
later.

## Quick start

You need a Dopbase server, either your own
([quick start](https://docs.dopbase.com/guide/quick-start)) or
[Dopbase Cloud](https://docs.dopbase.com/cloud/). Create a runner token for the
environment in the
[Admin UI](https://docs.dopbase.com/ui/projects-environments) or with
[`dopbase token create`](https://docs.dopbase.com/cli/commands), then set two
environment variables:

```bash
DOPBASE_SERVER=acme.dopbase.dev
DOPBASE_TOKEN=dbs_...
```

```rust,no_run
use dopbase::Client;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
  let secrets = Client::from_env()?;
  secrets.load().await?;

  let database_url = secrets.require("DATABASE_URL")?;
  println!("connecting with {} characters of URL", database_url.len());
  Ok(())
}
```

The token decides which environment you get, so the SDK needs nothing else.
Create one client at startup and share it. Cloning is cheap and every clone sees
the same values, so a client fits in your Axum or Actix Web state. `load` does
the network work, and calling it again is cheap.

### Read secrets into a typed struct

`parse` reads the values into your own type with [serde](https://serde.rs).
`validate_as` runs the same check before the client accepts any values:

```rust,no_run
use dopbase::Client;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
struct Config {
  database_url: String,
  port: u16,
  debug: Option<bool>,
}

async fn config() -> Result<Config, dopbase::Error> {
  let secrets = Client::builder()
    .defaults([("PORT", "8080")])
    .validate_as::<Config>()
    .build()?;
  secrets.load().await?;
  secrets.parse()
}
```

Numbers, booleans, options and unit-only enums work. If a value doesn't fit, the
first `load` fails with `ErrorKind::Validation` and names the key, such as
`PORT: must be a whole number (u16)`. The message never includes the value.

For rules a type can't express, pass a closure to `validate` and return a
`dopbase::Issue` for each key. Keep secret values out of your own messages,
since they end up in the error.

### React to secret changes without a restart

```rust,no_run
use dopbase::Client;

fn watch(secrets: &Client) {
  secrets.on_change_of(["DATABASE_URL"], |values, changes| {
    if let Some(url) = values.get("DATABASE_URL") {
      println!("{:?} changed, reconnecting ({} characters)", changes.changed, url.len());
    }
  });
}
```

`on_change` listens for every key. The `ChangeSet` holds key names only
(`added`, `changed`, `removed`), never values. Listeners run on the task that
refreshed, one change at a time, so keep them short and don't block. A panic in
one is logged instead of ending the program. Call `stop()` on the returned
`Subscription` to stop listening; dropping it changes nothing.

### Load secrets into environment variables

For code that reads `std::env::var`, load once at the top of `main`:

```rust,no_run
fn main() -> Result<(), Box<dyn std::error::Error>> {
  // SAFETY: this is the first line of main, so no other thread is running.
  unsafe { dopbase::load_env()? };

  let database_url = std::env::var("DATABASE_URL")?;

  tokio::runtime::Runtime::new()?.block_on(run(database_url))
}

async fn run(database_url: String) -> Result<(), Box<dyn std::error::Error>> {
  println!("{} characters of URL", database_url.len());
  Ok(())
}
```

`load_env` is `unsafe` for the reason
[`std::env::set_var`](https://doc.rust-lang.org/std/env/fn.set_var.html) is since
Rust 2024: on Unix, changing the environment while another thread reads it is
undefined behavior. `#[tokio::main]` starts its threads before your code runs, so
use a plain `main` as above. `Client` never touches the environment, so prefer
`get` and `parse` where you can.

Variables that are already set stay as they are unless you ask to overwrite
them. The SDK never sets `PATH`, `HOME`, `PS1`, `PS2`, or names starting with
`DOPBASE_`, `XDG_` or `LC_`. Names that make a program load extra code
(`LD_PRELOAD`, `NODE_OPTIONS`, `GIT_SSH_COMMAND` and about 30 others) are
skipped with a warning unless you allow them. These are the same
[reserved names](https://docs.dopbase.com/guide/run-an-application#reserved-names)
and
[code-loading names](https://docs.dopbase.com/guide/run-an-application#names-that-load-code)
that `dopbase run` skips. Afterwards `DOPBASE_TOKEN` is removed from the
environment, so child processes can't read it. Another client in the same
process still finds it.

`load_env_with(builder, &options)` takes your own builder and an
`InjectOptions`:

| `InjectOptions`   | Effect                                   |
| ----------------- | ---------------------------------------- |
| `overwrite`       | Replace variables that are already set   |
| `only`, `exclude` | Inject only these keys, or never these   |
| `prefix`          | Inject only keys that start with this    |
| `allow`           | Code-loading names to inject anyway      |
| `keep_token`      | Leave `DOPBASE_TOKEN` in the environment |

To hand secrets to one child process, you don't need to change your own
environment at all:

```rust,no_run
use dopbase::Client;
use std::process::Command;

fn migrate(secrets: &Client) -> std::io::Result<std::process::ExitStatus> {
  Command::new("sqlx").args(["migrate", "run"]).envs(&secrets.all()).status()
}
```

`Command::envs` passes on every name, including the reserved and code-loading
ones that `load_env` skips. If people you wouldn't let run code here can write
secrets, pass only the keys the child needs.

### Blocking client

`dopbase::blocking::Client` has the same methods without `async`. It runs its
requests and polling on a thread of its own:

```rust,no_run
fn main() -> Result<(), dopbase::Error> {
  let secrets = dopbase::blocking::Client::from_env()?;
  secrets.load()?;

  let api_key = secrets.require("API_KEY")?;
  println!("{} characters of key", api_key.len());
  Ok(())
}
```

Called from async code, it returns an error with the code `BLOCKING_IN_ASYNC`
instead of stalling the runtime.

## Migrate from dotenvy or dotenv

[dotenvy](https://crates.io/crates/dotenvy), the usual replacement for the
[unmaintained](https://rustsec.org/advisories/RUSTSEC-2021-0141.html) `dotenv`
crate, reads a `.env` file from disk. This SDK reads the same values from your
Dopbase server, so they stay out of the repo and the image.

| dotenvy                             | dopbase                                             |
| ----------------------------------- | --------------------------------------------------- |
| `dotenvy::dotenv()?`                | `unsafe { dopbase::load_env()? }`                   |
| `dotenvy::dotenv_override()?`       | `load_env_with` and `InjectOptions::overwrite(true)` |
| A `.env` file next to the program   | `DOPBASE_SERVER` and `DOPBASE_TOKEN`                |
| `envy::from_env::<Config>()`        | `secrets.parse::<Config>()`                         |

[Import your `.env` file into Dopbase](https://docs.dopbase.com/guide/import-env)
first, then delete it. If it was ever committed, change the secrets in it too:
[removing the file is not enough](https://dopbase.com/blog/committed-a-secret-removing-the-file-is-not-enough).

### Are .env files safe?

A `.env` file is plain text. Anyone who can read the folder, a backup or a
container image layer can read it, and it's easy to commit by accident. It works
well for local settings that aren't secret.
[Dotenv explained](https://dopbase.com/blog/dotenv-explained) covers where it
fits and where it doesn't.

### Do I still need dotenvy?

Not for secrets that live in Dopbase. You can keep it for local settings that
aren't secret. Call `dotenvy::dotenv()` first: variables that are already set win
over the ones from Dopbase.

## Configuration

| Env var             | Builder method | Meaning                                                                                                                                             |
| ------------------- | -------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| `DOPBASE_SERVER`    | `server`       | The server, such as `acme.dopbase.dev`                                                                                                              |
| `DOPBASE_TOKEN`     | `token`        | A runner token: `dbs_` followed by 43 characters                                                                                                    |
| `DOPBASE_ENV`       | `env`          | Optional. The environment you expect (`env_…` or `project/env`). If the token belongs to another one, the server refuses before reading any value. See [environment targeting](https://docs.dopbase.com/cli/environment-targeting) |
| `DOPBASE_CACHE_DIR` |                | Where the encrypted copy is kept                                                                                                                    |
| `DEBUG=dopbase`     |                | Debug messages on stderr                                                                                                                            |

`DOPBASE_SERVER` takes a bare host (`acme.dopbase.dev` means
`https://acme.dopbase.dev`) or a URL with a base path such as
`https://example.com/dopbase`. Plain `http://` is allowed only for `localhost`,
`127.0.0.1` and `[::1]`. The Dopbase CLI reads the
[same variable](https://docs.dopbase.com/cli/environment-variables). The SDK
ignores `DOPBASE_HOST`, which a Dopbase server uses for the address it listens
on, and `DOPBASE_URL`, the CLI's name for it before Dopbase 0.2.4.

Options set in code win over environment variables.

| Builder method           | Default         | Notes                                                             |
| ------------------------ | --------------- | ----------------------------------------------------------------- |
| `refresh`                | `Refresh::Auto` | `Once`, `Poll` or `Ttl`. See below                                |
| `interval`               | 5 minutes       | How often `Refresh::Poll` checks. At least 15 seconds             |
| `ttl`                    | 60 seconds      | How long `Refresh::Ttl` trusts values before checking again       |
| `timeout`                | 5 seconds       | Per request, and per call to the `Store`                          |
| `retries`                | 2               | After a network error, 5xx, 408 or 429. At most 5                 |
| `validate`, `validate_as` |                | Check the values. See above                                       |
| `defaults`               |                 | Values for keys the server doesn't return                         |
| `fallback`               | A `FileStore`   | Your own `Store`. `no_fallback` turns the stored copy off         |
| `fallback_max_age`       | 7 days          | How old the stored copy may be when the server is down            |
| `transport`              | reqwest         | Your own `Transport`, for a custom HTTP client                    |

The SDK logs through [`tracing`](https://crates.io/crates/tracing) with the
target `dopbase`. Without a subscriber, warnings go to stderr.

| Cargo feature       | Effect                                                                    |
| ------------------- | ------------------------------------------------------------------------- |
| `rustls` (default)  | TLS with rustls, checked against the system's trusted certificates        |
| `native-tls`        | TLS from the operating system. Add `default-features = false` to use only this |

With neither feature there is no TLS, so only a server on localhost works, or
your own `Transport`.

The built-in transport follows `HTTP_PROXY`, `HTTPS_PROXY` and `NO_PROXY`, except
for a server on localhost, which it always reaches directly.

## Refresh and secret rotation

Every check sends the last ETag as `If-None-Match`. While nothing has changed,
Dopbase answers `304 Not Modified` without decrypting anything or writing an
audit event, so frequent checks are cheap. Each real change costs one full
response.

| `Refresh` | What happens                                                    | Picked by `Auto` on    |
| --------- | --------------------------------------------------------------- | ---------------------- |
| `Once`    | One fetch at the first `load`                                   |                        |
| `Poll`    | A check every `interval` in a background task, with jitter      | Servers and containers |
| `Ttl`     | Values are trusted for `ttl`, then the next `load` checks first | Serverless functions   |

`Auto` picks `Ttl` when it sees `AWS_LAMBDA_FUNCTION_NAME`, `K_SERVICE` (Cloud
Run), `FUNCTION_TARGET` (Cloud Functions), `FUNCTIONS_WORKER_RUNTIME` (Azure
Functions), `VERCEL` or `NETLIFY`, since those platforms freeze or throttle the
process between requests.

In `Ttl`, call `load` at the start of each request. It returns at once while the
values are younger than `ttl`. After that it waits for the check, which is
usually a 304. A failed check keeps the old values, goes to `on_error`, and
`load` doesn't check again for one `ttl`. While the server is down, polling backs
off up to 30 minutes.

`refresh` checks right away, whatever the mode. It returns an error if the check
fails, and also while the server's current values fail validation. Before the
first `load` it can fall back to the stored copy in an outage, as `load` does.

## Error handling and offline fallback

| Situation                                                            | What the SDK does                                                                                                                                                         |
| -------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Network error, timeout, 5xx, 408 or 429                              | Retries with backoff. If it still fails, keeps serving the values it has. On a cold start it uses the encrypted copy if it's younger than `fallback_max_age`, and the snapshot's `stale` is true |
| Token missing, revoked or expired (401), or not a runner token (403) | Never falls back. The first `load` returns `ErrorKind::Auth`. A running client keeps its values, reports the error and stops checking                                    |
| `env` names another environment                                      | `ErrorKind::Scope`                                                                                                                                                        |
| Server too old to have `/api/v1/runtime/secrets`                     | `ErrorKind::UnsupportedServer`                                                                                                                                            |
| New values fail validation                                           | The first `load` fails. Later, the old values stay, the error is reported once, `stale` is true, and `refresh` fails until the server has values that pass               |
| You call `close` during a request                                    | Code `ABORTED`. Never falls back                                                                                                                                          |
| No network and no stored copy                                        | `load` fails, so the program stops at startup instead of running without secrets                                                                                         |

Background failures go to `on_error` listeners, or to the log as warnings if
there are none. They never end the program. For server-side causes, such as a
revoked token or an unreachable server, see
[troubleshooting](https://docs.dopbase.com/reference/troubleshooting).

Every `dopbase::Error` has a `kind()` to match on and a stable `code()`, plus
`status()` and the server's `request_id()` when it came from a response:

```rust,no_run
use dopbase::{Client, ErrorKind};

async fn start(secrets: &Client) -> Result<(), dopbase::Error> {
  if let Err(error) = secrets.load().await {
    eprintln!("{} ({:?})", error.code(), error.request_id());
    if error.kind() == ErrorKind::Auth {
      eprintln!("Create a new runner token.");
    }
    return Err(error);
  }
  Ok(())
}
```

A network error's code says why the request failed:

| `code()`             | Meaning                                                                    |
| -------------------- | -------------------------------------------------------------------------- |
| `TLS_ERROR`          | The server's certificate isn't trusted, has expired, or is for another host |
| `CONNECTION_REFUSED` | Nothing is listening at `DOPBASE_SERVER`                                   |
| `DNS_ERROR`          | The host name doesn't resolve                                              |
| `CONNECTION_RESET`   | The connection closed before the server answered                           |
| `TIMEOUT`            | No answer within `timeout`                                                 |
| `ABORTED`            | The client was closed                                                      |
| `NETWORK_ERROR`      | Anything else. The message includes the reason                             |

All of them except `ABORTED` are retried and can fall back to the stored copy.

For a local server with a self-signed certificate, use
`http://localhost:<port>` (plain HTTP is allowed for localhost), or add the
certificate to the system's trusted certificates.

`snapshot()` tells you what you're running on: `project`, `environment`,
`revision`, `fetched_at`, `source` (`Source::Live` or `Source::Store`) and
`stale`.

## Where the copy is kept

| Platform                                                                 | Default refresh | Copy kept between starts                                 |
| ------------------------------------------------------------------------ | --------------- | -------------------------------------------------------- |
| Servers, containers, VMs                                                 | Poll            | An encrypted file in the user's cache folder, `dopbase/` |
| AWS Lambda, Cloud Run, Cloud Functions, Azure Functions, Vercel, Netlify | TTL             | An encrypted file in a per-user folder in the temp dir   |

Set `DOPBASE_CACHE_DIR` to pick the folder, pass `MemoryStore::new()` to
`fallback` to keep the copy in memory, or implement `Store` to keep it somewhere
else. A `Store` only ever sees encrypted bytes. The copy uses the same format as
the other Dopbase SDKs, so one can read what another wrote when both use the same
folder.

## Security

- Error messages and logs never show a secret value or the token. The `Debug`
  output of a `Client`, its builder or its `Values` shows key names at most, and
  the token as `dbs_***`.
- The stored copy is encrypted with AES-256-GCM. The key is derived from the
  token and the server with HKDF, so another token can't read it. On Unix the
  file is readable by its owner only (mode 0600). The SDK refuses a folder that
  another user owns or that everyone can write to.
- Redirects are refused, and HTTPS is required except on localhost.
- Responses are checked the way
  [`dopbase run`](https://docs.dopbase.com/guide/run-an-application) checks them:
  at most 1000 entries and 4 MiB, no empty or duplicate keys, no `=` or NUL in
  keys, no `null` where a string belongs.

The server side is described in the
[Dopbase security model](https://docs.dopbase.com/reference/security).

## Testing your app

`dopbase::testing::TestServer` serves values from memory through the real
response handling, validation and change events, with no network:

```rust
use dopbase::testing::TestServer;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), dopbase::Error> {
  let server = TestServer::new([("FLAG", "off")]);
  let secrets = server.client()?;
  secrets.load().await?;

  server.set([("FLAG", "on")]);
  secrets.refresh().await?; // on_change listeners run before this returns
  assert_eq!(secrets.get("FLAG").as_deref(), Some("on"));
  Ok(())
}
```

`server.client()` returns an ordinary `Client`, so your code needs no test
version of it. `server.builder()` lets you add `defaults` or `validate`.

## API reference

The full reference is on [docs.rs](https://docs.rs/dopbase-sdk).

- `get(key)` returns an `Option<String>`, and `has(key)` tells you whether a key
  is set.
- `require(key)` returns an error of kind `NotLoaded` or `KeyMissing`.
- `all()` returns every value as `Values`, which you can iterate.
- `parse::<T>()` reads the values into your own type.
- `close()` stops background checks and cancels a request in progress, for every
  clone. Values stay readable. Dropping the last clone stops the checks too,
  unless a listener holds one.

## How it differs from the Node SDK

- `validate_as` takes the place of a Standard Schema, and `parse` returns the
  typed result.
- Durations are `std::time::Duration` values, not strings such as `'5m'`.
- There's no `waitUntil` or `maxStale`. In `Ttl`, `load` always waits for the
  check once `ttl` has passed, which is what the Node SDK does on a platform
  without `waitUntil`.
- `refresh` before the first `load` always asks the server. In the Node SDK it
  can return a stored copy younger than `ttl`.
- `load_env` takes the place of `--import @dopbase/sdk/register`.
- There's no option to keep the environment in sync with later changes. Rust
  can't do that safely while other threads run. Use `on_change` instead.

## Versioning

Releases follow [semantic versioning](https://semver.org). Before 1.0, a minor
release such as 0.2.0 may change the API, and a patch release such as 0.1.1
won't. Read the
[changelog](https://github.com/dophq/rust-sdk/blob/main/CHANGELOG.md) before you
upgrade.

## Requirements

A Dopbase server with the
[runtime gate](https://docs.dopbase.com/reference/api#runtime-secrets-for-runner-tokens)
(`GET /api/v1/runtime/secrets`) and a runner token. See
[product status](https://docs.dopbase.com/guide/product-status) for what the
current server release includes. To set one up, follow the
[quick start](https://docs.dopbase.com/guide/quick-start) or the
[self-hosted](https://docs.dopbase.com/self-hosting/) guide. Rust 1.88 or later.

## Learn more

- [Dopbase](https://dopbase.com), the self-hosted secrets manager this SDK reads
  from, and [how it works](https://dopbase.com/how-it-works)
- [Dopbase server on GitHub](https://github.com/dophq/dopbase)
- [Dopbase documentation](https://docs.dopbase.com/), the
  [quick start](https://docs.dopbase.com/guide/quick-start) and the
  [REST API reference](https://docs.dopbase.com/reference/api)
- [Giving AI agents access to secrets](https://dopbase.com/ai-agents)
- The [Dopbase blog](https://dopbase.com/blog), for example
  [the best open-source self-hosted secrets managers](https://dopbase.com/blog/best-open-source-self-hosted-secrets-manager),
  [sharing env variables with a team](https://dopbase.com/blog/share-env-variables-with-team)
  and
  [why development shouldn't have production secrets](https://dopbase.com/blog/development-should-not-have-production-secrets)
- [Contributing](https://github.com/dophq/rust-sdk/blob/main/CONTRIBUTING.md) and
  the [security policy](https://github.com/dophq/rust-sdk/blob/main/SECURITY.md)
- [Issues and feature requests](https://github.com/dophq/rust-sdk/issues)

## License

Apache-2.0
