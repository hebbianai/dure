//! A push service for tests that answers each route as it was told, and
//! keeps what it was sent.

use super::{Answer, PushHttp, SignedRequest, Unreachable};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::collections::HashMap;
use std::sync::Mutex;
use url::Url;

/// Answers each path with the answer it was last given for it, `200` until
/// then, and keeps every request it was sent.
#[derive(Default)]
pub(crate) struct Scripted {
    answers: Mutex<HashMap<String, Result<Answer, Unreachable>>>,
    sent: Mutex<Vec<(String, serde_json::Value)>>,
}

impl Scripted {
    /// From now on, answer `path` with `answer`.
    pub(crate) fn answer(&self, path: &str, answer: Result<Answer, Unreachable>) {
        self.answers.lock().unwrap().insert(path.to_owned(), answer);
    }

    /// The requests sent since the last look: each path, with its message.
    pub(crate) fn take(&self) -> Vec<(String, serde_json::Value)> {
        std::mem::take(&mut self.sent.lock().unwrap())
    }

    /// The paths asked since the last look.
    pub(crate) fn paths(&self) -> Vec<String> {
        self.take().into_iter().map(|(path, _)| path).collect()
    }
}

impl PushHttp for Scripted {
    fn post(&self, url: &Url, request: &SignedRequest) -> Result<Answer, Unreachable> {
        let message = STANDARD.decode(&request.message).unwrap();
        self.sent.lock().unwrap().push((
            url.path().to_owned(),
            serde_json::from_slice(&message).unwrap(),
        ));
        self.answers
            .lock()
            .unwrap()
            .get(url.path())
            .cloned()
            .unwrap_or(Ok(Answer::from(200)))
    }
}
