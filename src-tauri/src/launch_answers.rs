//! What the local backend answered for a desktop launch.
//!
//! Hmux binds a launch identity to one exact request, and each answer is part
//! of that request. A replay of the same launch therefore keeps the answer it
//! first got, even when the backend could not give one then.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tauri::Manager as _;

use crate::dure_backend_transport::{DureBackendTransportError, DureBackendTransportState};

pub(crate) const LOCAL_PROFILE: &str = "local";
/// A launch never waits longer for an answer; it starts without one.
const WITHIN: Duration = Duration::from_secs(2);

/// The local backend's answer to `operation`, or none within [`WITHIN`].
pub(crate) async fn ask_local<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    operation: &'static str,
    body: Value,
) -> Option<Value> {
    ask_local_within(app, operation, body, WITHIN).await
}

/// The local backend's answer to `operation`, or none within `within`: for
/// a question asked of it outside a launch too, such as a usage refresh.
pub(crate) async fn ask_local_within<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    operation: &'static str,
    body: Value,
    within: Duration,
) -> Option<Value> {
    ask_within(app, LOCAL_PROFILE.to_owned(), operation, body, within)
        .await?
        .ok()
}

/// What the backend of `profile_id` answered or refused within `within`.
pub(crate) async fn ask_within<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    profile_id: String,
    operation: &'static str,
    body: Value,
    within: Duration,
) -> Option<Result<Value, DureBackendTransportError>> {
    // A dropped request would leave its answer unread on the connection the
    // app's other requests share, so it finishes by itself past the limit.
    let answer = tauri::async_runtime::spawn(async move {
        app.state::<DureBackendTransportState>()
            .request_result(&profile_id, operation, body, None)
            .await
    });
    tokio::time::timeout(within, answer).await.ok()?.ok()
}

/// The identity a managed create's answers are kept under. A Refresh or
/// Resume replaces the session a create started and sends that create's own
/// idempotency key, so it is a launch of its own and asks again; a replay of
/// either repeats its identity. A key holds no control character, so the
/// separator keeps the two apart.
pub(crate) fn managed_create_launch_id(idempotency_key: &str, replace_current: bool) -> String {
    if replace_current {
        format!("{idempotency_key}\u{1f}replace")
    } else {
        idempotency_key.to_owned()
    }
}

pub(crate) struct FirstAnswers<T>(Mutex<HashMap<String, T>>);

impl<T> Default for FirstAnswers<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<T: Clone> FirstAnswers<T> {
    /// `launch_id` is the identity a replay of this launch repeats.
    pub(crate) async fn first(&self, launch_id: &str, ask: impl Future<Output = T>) -> T {
        if let Some(answer) = self.known(launch_id) {
            return answer;
        }
        let answer = ask.await;
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(launch_id.to_owned())
            .or_insert(answer)
            .clone()
    }

    fn known(&self, launch_id: &str) -> Option<T> {
        let answers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        answers.get(launch_id).cloned()
    }

    /// The answer a later launch `launch_id` gets without a backend.
    #[cfg(all(test, unix))]
    pub(crate) fn remember(&self, launch_id: &str, answer: T) {
        let mut answers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        answers.insert(launch_id.to_owned(), answer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replayed_launch_keeps_its_first_answer() {
        tauri::async_runtime::block_on(async {
            let answers = FirstAnswers::default();
            assert!(!answers.first("create-1", async { false }).await);
            assert!(
                !answers.first("create-1", async { true }).await,
                "a backend that answers later does not change the request"
            );
            assert!(answers.first("create-2", async { true }).await);
        });
    }

    #[test]
    fn a_refresh_asks_again_under_the_key_of_the_create_it_replaces() {
        let create = managed_create_launch_id("create-1", false);
        let refresh = managed_create_launch_id("create-1", true);
        assert_eq!(create, "create-1");
        assert_ne!(refresh, create);
        assert_eq!(refresh, managed_create_launch_id("create-1", true));
        tauri::async_runtime::block_on(async {
            let answers = FirstAnswers::default();
            assert!(!answers.first(&create, async { false }).await);
            assert!(
                answers.first(&refresh, async { true }).await,
                "Settings changed since the create reach its Refresh"
            );
        });
    }
}
