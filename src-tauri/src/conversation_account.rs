//! Whether Dure moved the conversation a desktop launch resumes to another
//! account, or its Agent to another provider by itself. The local backend
//! records every move, so it answers; the launch carries the answer to the
//! provider as a backend launch does.

use std::sync::LazyLock;

use serde_json::{json, Value};

use crate::launch_answers::{ask_local, FirstAnswers};

const OPERATION: &str = "agent_runtime.conversation_account.inspect";

static ANSWERS: LazyLock<FirstAnswers<Moved>> = LazyLock::new(FirstAnswers::default);

/// What Dure did before to the conversation a launch resumes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Moved {
    /// It moved to another account.
    pub(crate) account: bool,
    /// Its Agent came to this provider by itself, so a launch in the Default
    /// permission mode names it (#2857).
    pub(crate) names_default_mode: bool,
}

/// `launch_id` is the identity a replay of this launch repeats.
pub(crate) async fn moved<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    launch_id: &str,
    provider_id: &str,
    conversation_id: Option<&str>,
) -> Moved {
    let Some(body) = question(provider_id, conversation_id) else {
        return Moved::default();
    };
    ANSWERS.first(launch_id, ask(app.clone(), body)).await
}

/// Without the answer the provider may ask the person who continues the
/// conversation, but it still starts.
async fn ask<R: tauri::Runtime>(app: tauri::AppHandle<R>, body: Value) -> Moved {
    match ask_local(app, OPERATION, body).await {
        Some(answer) => says_moved(&answer),
        None => {
            eprintln!("launching without knowing whether the conversation moved");
            Moved::default()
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

fn says_moved(answer: &Value) -> Moved {
    Moved {
        account: answer["moved"] == json!(true),
        names_default_mode: answer["namesDefaultMode"] == json!(true),
    }
}

/// The answer a later launch `launch_id` gets without a backend.
#[cfg(all(test, unix))]
pub(crate) fn remember(launch_id: &str, moved: Moved) {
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
        // An older backend says nothing of the permission mode.
        for (answer, account, names_default_mode) in [
            (json!({ "schemaVersion": 1, "moved": true }), true, false),
            (json!({ "moved": false, "namesDefaultMode": true }), false, true),
            (json!({}), false, false),
        ] {
            assert_eq!(says_moved(&answer), Moved { account, names_default_mode });
        }
    }
}
