//! Whether Dure moved the conversation a desktop launch resumes to another
//! account, or its Agent to another provider by itself. The local backend
//! records every move, so it answers; the launch carries the answer to the
//! provider as a backend launch does.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use dure_provider_adapter::CLAUDE_DEFAULT_MODE;
use hmux_client::PermissionMode;
use serde_json::{json, Value};

use crate::launch_answers::{ask_within, FirstAnswers, LOCAL_PROFILE};

/// How long a launch waits for this answer: a backend that starts with the
/// app is up by then.
const WITHIN: Duration = Duration::from_secs(15);
const OPERATION: &str = "agent_runtime.conversation_account.inspect";
const CAPABILITY_MISSING: &str = "backend_transport_capability_missing";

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
        let named = arguments.iter().any(|argument| {
            argument == "--dangerously-skip-permissions"
                || argument.split('=').next() == Some(CLAUDE_DEFAULT_MODE[0])
        });
        if self.names_default_mode
            && provider_id == "claude"
            && mode == PermissionMode::Default
            && !named
        {
            arguments.splice(0..0, CLAUDE_DEFAULT_MODE.map(str::to_owned));
        }
    }
}

/// A launch, as far as its Agent's history matters to it.
pub(crate) struct Start<'a> {
    /// The identity a replay of this launch repeats.
    pub(crate) launch_id: &'a str,
    pub(crate) provider_id: &'a str,
    pub(crate) conversation_id: Option<&'a str>,
    /// The session and workspace of the terminal it replaces. The backend
    /// knows their Agent also where the conversation isn't known yet.
    pub(crate) replaces: Option<(&'a str, &'a str)>,
}

pub(crate) async fn moved<R: tauri::Runtime>(app: &tauri::AppHandle<R>, start: Start<'_>) -> Moved {
    moved_on(app, Some(LOCAL_PROFILE), start).await
}

/// The same of an Agent the backend of `profile_id` keeps, such as one over
/// SSH. An Agent no backend keeps was moved by none.
pub(crate) async fn moved_on<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    profile_id: Option<&str>,
    start: Start<'_>,
) -> Moved {
    let (Some(profile_id), Some(body)) = (profile_id, question(&start)) else {
        return Moved::default();
    };
    ANSWERS
        .first(
            start.launch_id,
            ask(app.clone(), profile_id.to_owned(), body),
        )
        .await
}

async fn ask<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    profile_id: String,
    body: Value,
) -> Moved {
    let asked = Instant::now();
    let answer = ask_within(
        app.clone(),
        profile_id.clone(),
        OPERATION,
        body.clone(),
        WITHIN,
    )
    .await;
    let answer = answer.map(|answer| answer.map_err(|refusal| refusal.code));
    // A backend from before terminals went on with Claude by themselves knows
    // of the conversation alone.
    let older = matches!(&answer, Some(Err(code)) if code == CAPABILITY_MISSING);
    match without_session(body).filter(|_| older) {
        Some(body) => {
            let left = WITHIN.saturating_sub(asked.elapsed());
            let answer = ask_within(app, profile_id, OPERATION, body, left).await;
            learnt(answer.map(|answer| answer.map_err(|refusal| refusal.code)))
        }
        None => learnt(answer),
    }
}

/// The question as an older backend takes it, where there is one.
fn without_session(mut body: Value) -> Option<Value> {
    body.as_object_mut()?.remove("session")?;
    body.get("conversationId").is_some().then_some(body)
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
                CAPABILITY_MISSING | "backend_operation_unsupported"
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
/// differently. Other launches have nothing to ask, nor has a new Agent's.
fn question(start: &Start<'_>) -> Option<Value> {
    let provider = dure_app::ProviderIdV1::new(start.provider_id).ok()?;
    if dure_provider_adapter::native_provider_moved_account_settings(&provider).is_empty() {
        return None;
    }
    let mut body = json!({ "schemaVersion": 1, "providerId": provider });
    let known = body.as_object_mut()?;
    if let Some(conversation) = start.conversation_id.filter(|id| !id.trim().is_empty()) {
        known.insert("conversationId".into(), json!(conversation));
    }
    if let Some((session, workspace)) = start.replaces {
        known.insert(
            "session".into(),
            json!({ "sessionId": session, "workspaceId": workspace }),
        );
    }
    (known.len() > 2).then_some(body)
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
    fn only_a_start_of_a_known_agent_on_a_provider_that_asks_is_looked_up() {
        let asks = |provider_id, conversation_id, replaces| {
            question(&Start {
                launch_id: "launch-1",
                provider_id,
                conversation_id,
                replaces,
            })
        };
        let of_conversation = json!({
            "schemaVersion": 1,
            "providerId": "claude",
            "conversationId": "conversation-1",
        });
        let conversation = Some("conversation-1");
        assert_eq!(
            asks("claude", conversation, None),
            Some(of_conversation.clone())
        );
        assert_eq!(asks("claude", None, None), None);
        assert_eq!(asks("claude", Some(" "), None), None);
        assert_eq!(asks("codex", conversation, Some(("s", "w"))), None);
        // The terminal a start replaces names its Agent without one; an older
        // backend is asked of the conversation alone.
        let both = asks("claude", conversation, Some(("s", "w"))).unwrap();
        assert_eq!(
            both["session"],
            json!({ "sessionId": "s", "workspaceId": "w" })
        );
        assert_eq!(without_session(both), Some(of_conversation));
        let session_alone = asks("claude", None, Some(("s", "w"))).unwrap();
        assert_eq!(without_session(session_alone), None);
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
            named(
                "claude",
                PermissionMode::Default,
                &["--dangerously-skip-permissions"]
            ),
            "--dangerously-skip-permissions"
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
