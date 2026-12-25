//! A Dopbase server in memory, plugged in as the client's transport.

use dopbase::{
  BoxFuture, ClientBuilder, HttpRequest, HttpResponse, Transport, TransportError,
  TransportErrorKind,
};
use serde_json::{Value, json};
use std::{
  collections::VecDeque,
  sync::{Arc, Mutex},
  time::Duration,
};

/// How the server answers a request.
#[derive(Clone)]
pub enum Answer {
  /// The secrets as they are now, or 304 when the ETag matches.
  Secrets,
  /// This response, whatever was asked.
  Http(HttpResponse),
  /// No response.
  Fail(TransportErrorKind),
  /// Never answers.
  Hang,
}

struct State {
  values: Vec<(String, String)>,
  revision: u32,
  answer: Answer,
  /// Answers for the next requests, before `answer` applies again.
  queue: VecDeque<Answer>,
  delay: Duration,
  requests: Vec<HttpRequest>,
}

#[derive(Clone)]
pub struct Fake(Arc<Mutex<State>>);

impl Fake {
  pub fn new<const N: usize>(values: [(&str, &str); N]) -> Self {
    Self(Arc::new(Mutex::new(State {
      values: owned(values),
      revision: 1,
      answer: Answer::Secrets,
      queue: VecDeque::new(),
      delay: Duration::ZERO,
      requests: Vec::new(),
    })))
  }

  /// A builder from [`super::builder`] that talks to this server.
  pub fn builder(&self) -> ClientBuilder {
    super::builder().transport(self.clone())
  }

  pub fn set<const N: usize>(
    &self,
    values: [(&str, &str); N],
  ) {
    let mut state = self.0.lock().unwrap();
    state.values = owned(values);
    state.revision += 1;
  }

  /// Every request from now on gets `answer`.
  pub fn answer(
    &self,
    answer: Answer,
  ) {
    self.0.lock().unwrap().answer = answer;
  }

  /// The next request gets `answer`. Call it again to queue more.
  pub fn next(
    &self,
    answer: Answer,
  ) {
    self.0.lock().unwrap().queue.push_back(answer);
  }

  pub fn delay(
    &self,
    delay: Duration,
  ) {
    self.0.lock().unwrap().delay = delay;
  }

  pub fn requests(&self) -> Vec<HttpRequest> {
    self.0.lock().unwrap().requests.clone()
  }

  pub fn hits(&self) -> usize {
    self.0.lock().unwrap().requests.len()
  }
}

impl Transport for Fake {
  fn send(
    &self,
    request: HttpRequest,
  ) -> BoxFuture<'_, Result<HttpResponse, TransportError>> {
    let (answer, delay, secrets) = {
      let mut state = self.0.lock().unwrap();
      let answer = state
        .queue
        .pop_front()
        .unwrap_or_else(|| state.answer.clone());
      let etag = format!("\"r{}\"", state.revision);
      let secrets = if request.header("if-none-match") == Some(&etag) {
        HttpResponse::new(304, []).with_header("ETag", etag)
      } else {
        let body = envelope(&state.values, &format!("r{}", state.revision));
        HttpResponse::new(200, body.to_string()).with_header("ETag", etag)
      };
      state.requests.push(request);
      (answer, state.delay, secrets)
    };
    Box::pin(async move {
      tokio::time::sleep(delay).await;
      match answer {
        Answer::Secrets => Ok(secrets),
        Answer::Http(response) => Ok(response),
        Answer::Fail(kind) => Err(TransportError::new(kind, "the fake failed")),
        Answer::Hang => std::future::pending().await,
      }
    })
  }
}

fn owned<const N: usize>(values: [(&str, &str); N]) -> Vec<(String, String)> {
  values
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .collect()
}

/// A response body as the server writes it.
pub fn envelope(
  values: &[(String, String)],
  revision: &str,
) -> Value {
  let entries: Vec<Value> = values
    .iter()
    .map(|(key, value)| json!({ "key": key, "value": value }))
    .collect();
  json!({
    "success": true,
    "message": "RUNTIME_SECRETS_FETCHED",
    "data": {
      "projectId": "prj_1",
      "project": "shop",
      "environment": "production",
      "environmentId": "env_1",
      "revision": revision,
      "entries": entries,
    }
  })
}

/// A Dopbase error response.
pub fn refusal(
  status: u16,
  code: &str,
) -> Answer {
  let body = json!({ "success": false, "error": { code: "said the server" } });
  Answer::Http(HttpResponse::new(status, body.to_string()))
}
