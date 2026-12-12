//! Whether Dure moved the conversation a desktop launch resumes to another
//! account. The local backend records every move, so it answers; the launch
//! carries the answer to the provider as a backend launch does.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{json, Value};
use tauri::Manager as _;

use crate::dure_backend_transport::DureBackendTransportState;

const OPERATION: &str = "agent_runtime.conversation_account.inspect";
const LOCAL_PROFILE: &str = "local";
/// A launch never waits longer for the answer. Without it the provider may
/// ask the person who continues the conversation, but it still starts.
const WITHIN: Duration = Duration::from_secs(2);

/// Hmux binds a launch identity to one exact request, and the answer is part
/// of that request. A replay of the same launch therefore keeps the answer it
/// first got, even when the backend could not give one then.
#[derive(Default)]
struct Answers(Mutex<HashMap<String, bool>>);

static ANSWERS: LazyLock<Answers> = LazyLock::new(Answers::default);

impl Answers {
    async fn first(&self, launch_id: &str, ask: impl Future<Output = bool>) -> bool {
        let known = |answers: &Self| {
            let answers = answers.0.lock().unwrap_or_else(PoisonError::into_inner);
            answers.get(launch_id).copied()
        };
        if let Some(answer) = known(self) {
            return answer;
        }
        let answer = ask.await;
        *self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(launch_id.to_owned())
            .or_insert(answer)
    }
}

/// `launch_id` is the identity a replay of this launch repeats.
pub(crate) async fn moved<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    launch_id: &str,
    provider_id: &str,
    conversation_id: Option<&str>,
) -> bool {
    let Some(body) = question(provider_id, conversation_id) else {
        return false;
    };
    ANSWERS.first(launch_id, ask(app.clone(), body)).await
}

async fn ask<R: tauri::Runtime>(app: tauri::AppHandle<R>, body: Value) -> bool {
    // A dropped request would leave its answer unread on the connection the
    // app's other requests share, so it finishes by itself past the limit.
    let answer = tauri::async_runtime::spawn(async move {
        app.state::<DureBackendTransportState>()
            .request_result(LOCAL_PROFILE, OPERATION, body)
            .await
    });
    match tokio::time::timeout(WITHIN, answer).await {
        Ok(Ok(Ok(answer))) => says_moved(&answer),
        _ => {
            eprintln!("launching without knowing whether the conversation moved accounts");
            false
        }
    }
}

/// The question for a launch whose provider treats a moved conversation
/// differently. Other launches have nothing to ask.
fn question(provider_id: &str, conversation_id: Option<&str>) -> Option<Value> {
    let provider = dure_app::ProviderIdV1::new(provider_id).ok()?;
    let conversation = conversation_id.filter(|id| !id.trim().is_empty())?;
    (!dure_provider_adapter::native_provider_moved_account_settings(&provider).is_empty()).then(
        || json!({ "schemaVersion": 1, "providerId": provider, "conversationId": conversation }),
    )
}

fn says_moved(answer: &Value) -> bool {
    answer["moved"] == json!(true)
}

/// The answer a later launch `launch_id` gets without a backend.
#[cfg(all(test, unix))]
pub(crate) fn remember(launch_id: &str, moved: bool) {
    let mut answers = ANSWERS.0.lock().unwrap();
    answers.insert(launch_id.to_owned(), moved);
}

#[cfg(all(test, unix))]
mod launch_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_resumed_conversation_of_a_provider_that_asks_is_looked_up() {
        assert_eq!(
            question("claude", Some("conversation-1")),
            Some(json!({
                "schemaVersion": 1,
                "providerId": "claude",
                "conversationId": "conversation-1",
            }))
        );
        assert_eq!(question("claude", None), None);
        assert_eq!(question("claude", Some(" ")), None);
        assert_eq!(question("codex", Some("conversation-1")), None);
        assert!(says_moved(&json!({ "schemaVersion": 1, "moved": true })));
        assert!(!says_moved(&json!({ "schemaVersion": 1, "moved": false })));
        assert!(!says_moved(&json!({})));
    }

    #[test]
    fn a_replayed_launch_keeps_its_first_answer() {
        tauri::async_runtime::block_on(async {
            let answers = Answers::default();
            assert!(!answers.first("create-1", async { false }).await);
            assert!(
                !answers.first("create-1", async { true }).await,
                "a backend that answers later does not change the request"
            );
            assert!(answers.first("create-2", async { true }).await);
        });
    }
}
