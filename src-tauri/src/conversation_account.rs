//! Whether Dure moved the conversation a desktop launch resumes to another
//! account, or its Agent to another provider by itself. The local backend
//! records every move, so it answers; the launch carries the answer to the
//! provider as a backend launch does.

use std::sync::LazyLock;
use std::time::Duration;

use dure_provider_adapter::CLAUDE_DEFAULT_MODE;
use hmux_client::PermissionMode;
use serde_json::{json, Value};

use crate::launch_answers::{ask_within, FirstAnswers, LOCAL_PROFILE};

/// How long a launch waits for this answer: a backend that starts with the
/// app is up by then.
const WITHIN: Duration = Duration::from_secs(15);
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

impl Moved {
    /// Has a start of `provider_id` in the Default mode name it, unless its
    /// `arguments` name a mode already.
    pub(crate) fn name_mode(
        self,
        provider_id: &str,
        mode: PermissionMode,
        arguments: &mut Vec<String>,
    ) {
        let named = arguments
            .iter()
            .any(|argument| argument.split('=').next() == Some(CLAUDE_DEFAULT_MODE[0]));
        if self.names_default_mode
            && provider_id == "claude"
            && mode == PermissionMode::Default
            && !named
        {
            arguments.splice(0..0, CLAUDE_DEFAULT_MODE.map(str::to_owned));
        }
    }
}

/// `launch_id` is the identity a replay of this launch repeats.
pub(crate) async fn moved<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    launch_id: &str,
    provider_id: &str,
    conversation_id: Option<&str>,
) -> Moved {
    moved_on(
        app,
        Some(LOCAL_PROFILE),
        launch_id,
        provider_id,
        conversation_id,
    )
    .await
}

/// The same of an Agent the backend of `profile_id` keeps, such as one over
/// SSH. An Agent no backend keeps was moved by none.
pub(crate) async fn moved_on<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    profile_id: Option<&str>,
    launch_id: &str,
    provider_id: &str,
    conversation_id: Option<&str>,
) -> Moved {
    let (Some(profile_id), Some(body)) = (profile_id, question(provider_id, conversation_id))
    else {
        return Moved::default();
    };
    ANSWERS
        .first(launch_id, ask(app.clone(), profile_id.to_owned(), body))
        .await
}

async fn ask<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    profile_id: String,
    body: Value,
) -> Moved {
    let answer = ask_within(app, profile_id, OPERATION, body, WITHIN).await;
    learnt(answer.map(|answer| answer.map_err(|refusal| refusal.code)))
}

/// Without an answer the launch still starts. The provider may then ask the
/// person who continues the conversation, and starts in its Default mode: the
/// person can pick another, while a wider one might be nobody's choice (#2857).
/// A backend from before this question moved no Agent by itself.
fn learnt(answer: Option<Result<Value, String>>) -> Moved {
    match answer {
        Some(Ok(answer)) => says_moved(&answer),
        Some(Err(code))
            if matches!(
                code.as_str(),
                "backend_transport_capability_missing" | "backend_operation_unsupported"
            ) =>
        {
            Moved::default()
        }
        _ => {
            eprintln!("launching without knowing whether the conversation moved");
            Moved {
                names_default_mode: true,
                ..Moved::default()
            }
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
            (
                json!({ "moved": false, "namesDefaultMode": true }),
                false,
                true,
            ),
            (json!({}), false, false),
        ] {
            assert_eq!(
                says_moved(&answer),
                Moved {
                    account,
                    names_default_mode
                }
            );
        }
    }

    #[test]
    fn a_launch_nobody_answered_for_starts_in_no_wider_mode() {
        let refused = |code: &str| learnt(Some(Err(code.into()))).names_default_mode;
        assert!(learnt(None).names_default_mode);
        assert!(refused("backend_transport_timeout"));
        assert!(refused("agent_runtime_conversation_account_unavailable"));
        assert!(!refused("backend_transport_capability_missing"));
        assert!(!refused("backend_operation_unsupported"));
        assert_eq!(
            learnt(Some(Ok(json!({ "moved": false })))),
            Moved::default()
        );
    }

    #[test]
    fn only_claudes_own_default_start_is_named() {
        let named = |provider, mode, arguments: &[&str]| {
            let mut arguments = arguments.iter().map(|one| (*one).to_owned()).collect();
            let moved = Moved {
                names_default_mode: true,
                ..Moved::default()
            };
            moved.name_mode(provider, mode, &mut arguments);
            arguments.join(" ")
        };
        let resume = ["--resume", "conversation-1"];
        assert_eq!(
            named("claude", PermissionMode::Default, &resume),
            "--permission-mode default --resume conversation-1"
        );
        assert_eq!(
            named(
                "claude",
                PermissionMode::Default,
                &["--permission-mode", "plan"]
            ),
            "--permission-mode plan"
        );
        assert_eq!(
            named("claude", PermissionMode::BypassApprovals, &resume),
            "--resume conversation-1"
        );
        assert_eq!(
            named("codex", PermissionMode::Default, &resume),
            "--resume conversation-1"
        );
    }
}
