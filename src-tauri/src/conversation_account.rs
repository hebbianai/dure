//! Whether Dure moved the conversation a desktop launch resumes to another
//! account. The local backend records every move, so it answers; the launch
//! carries the answer to the provider as a backend launch does.

use std::sync::LazyLock;

use serde_json::{json, Value};

use crate::launch_answers::{ask_local, FirstAnswers};

const OPERATION: &str = "agent_runtime.conversation_account.inspect";

static ANSWERS: LazyLock<FirstAnswers<bool>> = LazyLock::new(FirstAnswers::default);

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

/// Without the answer the provider may ask the person who continues the
/// conversation, but it still starts.
async fn ask<R: tauri::Runtime>(app: tauri::AppHandle<R>, body: Value) -> bool {
    match ask_local(app, OPERATION, body).await {
        Some(answer) => says_moved(&answer),
        None => {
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
    ANSWERS.remember(launch_id, moved);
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
}
