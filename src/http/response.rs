use crate::error::{Error, ErrorKind, Issue, code};
use serde::{
  Deserialize, Deserializer, Serialize,
  de::{IgnoredAny, MapAccess, Visitor},
};
use std::{collections::BTreeSet, fmt};

/// The server's own limit; `dopbase run` checks the same.
const MAX_ENTRIES: usize = 1000;

/// The data of a `RUNTIME_SECRETS_FETCHED` response, after its checks.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RuntimeSnapshot {
  pub project_id: String,
  pub project: String,
  pub environment: String,
  pub environment_id: String,
  pub revision: String,
  pub entries: Vec<SecretEntry>,
}

#[derive(Clone, Serialize)]
pub(crate) struct SecretEntry {
  pub key: String,
  pub value: String,
}

/// A field that may hold the wrong type, so the check can name it instead of
/// the whole body failing to parse.
#[derive(Deserialize)]
#[serde(untagged)]
enum Lenient<T> {
  Expected(T),
  Unexpected(IgnoredAny),
}

impl<T> Default for Lenient<T> {
  fn default() -> Self {
    Self::Unexpected(IgnoredAny)
  }
}

impl<T> Lenient<T> {
  fn expected(self) -> Option<T> {
    match self {
      Self::Expected(value) => Some(value),
      Self::Unexpected(IgnoredAny) => None,
    }
  }
}

#[derive(Deserialize)]
struct RawEnvelope {
  #[serde(default)]
  success: Lenient<bool>,
  #[serde(default)]
  data: Lenient<RawSnapshot>,
}

/// A snapshot before its checks. The server sends more than the SDK reads,
/// such as `files`, and may add fields later, so unknown ones are ignored.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RawSnapshot {
  #[serde(default)]
  project_id: Lenient<String>,
  #[serde(default)]
  project: Lenient<String>,
  #[serde(default)]
  environment: Lenient<String>,
  #[serde(default)]
  environment_id: Lenient<String>,
  #[serde(default)]
  revision: Lenient<String>,
  #[serde(default)]
  entries: Lenient<Vec<Lenient<RawEntry>>>,
}

#[derive(Deserialize)]
struct RawEntry {
  key: String,
  value: String,
}

/// Reads `{"success": true, "data": {…}}`.
pub(crate) fn parse_envelope(
  body: &[u8],
  base: &str,
) -> Result<RuntimeSnapshot, Error> {
  // Usually a web page: a base path in DOPBASE_SERVER that the console answers.
  let envelope: RawEnvelope = serde_json::from_slice(body).map_err(|_| {
    invalid(&format!(
      "the body is not JSON. Check that DOPBASE_SERVER ({base}) points at the Dopbase server."
    ))
  })?;
  if envelope.success.expected() != Some(true) {
    return Err(invalid("success is not true."));
  }
  envelope
    .data
    .expected()
    .ok_or_else(|| invalid("data is missing."))?
    .check()
}

impl RawSnapshot {
  /// The checks `dopbase run` makes before it trusts a response.
  pub fn check(self) -> Result<RuntimeSnapshot, Error> {
    let text = |field: Lenient<String>, name: &str| {
      field
        .expected()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(&format!("{name} is empty.")))
    };
    let project_id = text(self.project_id, "projectId")?;
    let project = text(self.project, "project")?;
    let environment = text(self.environment, "environment")?;
    let environment_id = text(self.environment_id, "environmentId")?;
    let revision = text(self.revision, "revision")?;

    let raw = self
      .entries
      .expected()
      .ok_or_else(|| invalid("entries is not a list."))?;
    if raw.len() > MAX_ENTRIES {
      return Err(invalid(&format!("more than {MAX_ENTRIES} entries.")));
    }
    let mut seen = BTreeSet::new();
    let mut entries = Vec::with_capacity(raw.len());
    for entry in raw {
      let RawEntry { key, value } = entry
        .expected()
        .ok_or_else(|| invalid("an entry is malformed."))?;
      if key.is_empty() {
        return Err(invalid("an entry has an empty key."));
      }
      if key.contains(['=', '\0']) {
        return Err(invalid_key(
          &format!("key {key:?} contains '=' or NUL."),
          &key,
          "contains '=' or NUL",
        ));
      }
      if value.contains('\0') {
        return Err(invalid_key(
          &format!("the value of {key} contains NUL."),
          &key,
          "value contains NUL",
        ));
      }
      if !seen.insert(key.clone()) {
        return Err(invalid_key(
          &format!("key {key} appears twice."),
          &key,
          "duplicate key",
        ));
      }
      entries.push(SecretEntry { key, value });
    }
    Ok(RuntimeSnapshot {
      project_id,
      project,
      environment,
      environment_id,
      revision,
      entries,
    })
  }
}

pub(crate) fn invalid(message: &str) -> Error {
  refused(message, Issue::general(message))
}

fn invalid_key(
  message: &str,
  key: &str,
  issue: &str,
) -> Error {
  refused(message, Issue::new(key, issue))
}

fn refused(
  message: &str,
  issue: Issue,
) -> Error {
  Error::new(
    ErrorKind::Validation,
    code::RESPONSE_INVALID,
    format!("The runtime response was invalid: {message}"),
  )
  .with_issues(vec![issue])
}

/// The pairs of a Dopbase error body, `{"error": {"CODE": "message", …}}`, in
/// the order the server wrote them: the first one is the error's code, and a
/// map would lose that order.
#[derive(Default)]
pub(crate) struct ErrorCodes(pub Vec<(String, String)>);

impl ErrorCodes {
  /// Empty when the body isn't a Dopbase error.
  pub fn parse(body: &[u8]) -> Self {
    #[derive(Deserialize)]
    struct Body {
      #[serde(default)]
      error: ErrorCodes,
    }
    serde_json::from_slice::<Body>(body)
      .map(|body| body.error)
      .unwrap_or_default()
  }
}

impl<'de> Deserialize<'de> for ErrorCodes {
  fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    struct Pairs;

    impl<'de> Visitor<'de> for Pairs {
      type Value = ErrorCodes;

      fn expecting(
        &self,
        f: &mut fmt::Formatter<'_>,
      ) -> fmt::Result {
        f.write_str("an object of error codes")
      }

      fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
      ) -> Result<ErrorCodes, A::Error> {
        let mut pairs = Vec::new();
        while let Some((code, message)) = map.next_entry::<String, Lenient<String>>()? {
          if let Some(message) = message.expected() {
            pairs.push((code, message));
          }
        }
        Ok(ErrorCodes(pairs))
      }
    }

    deserializer.deserialize_map(Pairs)
  }
}
