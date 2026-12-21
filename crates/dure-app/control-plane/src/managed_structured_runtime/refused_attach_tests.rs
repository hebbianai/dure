//! An attach to a running provider that refuses it leaves the provider
//! running for a while: stopping it cut its turn, as a backend update did to
//! a Chat whose history it could not read (#3099), and ended the commands it
//! started. Dure can't read those, so a provider with no turn running is kept
//! too (#3100). One that refuses for longer is replaced as before.

use super::left_login_tests::{Fixture, fixture};
use super::*;
use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentClientMessageIdV1, AgentStartTurnIntentV1, AgentTurnIdV1,
};

/// A Codex Chat whose provider runs since an earlier backend, with a turn
/// running in its conversation when `busy`, and that refuses to resume its
/// thread.
async fn refusing_chat(busy: bool) -> Fixture {
    let fixture = fixture(None, if busy { "inProgress" } else { "completed" }).await;
    if busy {
        fixture
            .manager
            .store
            .record_agent_turn_intent(
                &AgentStartTurnIntentV1 {
                    schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                    interaction_session_id: fixture.binding.interaction_session_id.clone(),
                    runtime: fixture.binding.runtime.clone(),
                    turn_id: AgentTurnIdV1::new("turn-running").unwrap(),
                    client_message_id: AgentClientMessageIdV1::new("message-running").unwrap(),
                    input: "a long task".into(),
                    requested_at_ms: 10,
                },
                None,
            )
            .await
            .unwrap();
    }
    fixture.refused.send_replace(Some("thread/resume"));
    fixture
}

async fn attach(fixture: &Fixture) -> Result<AgentInteractionBindingV1, Error> {
    fixture
        .manager
        .attach_existing_runtime(&fixture.selection, &fixture.binding)
        .await
}

async fn replaced(fixture: &Fixture) -> bool {
    let current = fixture
        .manager
        .conversation_service
        .binding(&fixture.binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    !current.same_runtime_authority(&fixture.binding)
}

#[tokio::test]
async fn a_refused_attach_leaves_a_provider_that_runs_a_turn_running() {
    let fixture = refusing_chat(true).await;

    let refused = attach(&fixture).await.unwrap_err();

    assert_eq!(refused.code, "managed_provider_attach_pending");
    assert_eq!(refused.kind, ErrorKind::RuntimeUnavailable);
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
    assert!(!replaced(&fixture).await);

    // Recovery attaches again once Codex serves the thread.
    fixture.refused.send_replace(None);
    let attached = attach(&fixture).await.unwrap();
    assert!(attached.same_runtime_authority(&fixture.binding));
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
}

/// Codex lists a thread's commands only to a client that asks for its
/// experimental API, which changes what it sends in every turn, so Dure
/// doesn't: a provider with no turn running may still run commands (#3100).
#[tokio::test]
async fn a_refused_attach_leaves_a_quiet_provider_running_too() {
    let fixture = refusing_chat(false).await;

    let refused = attach(&fixture).await.unwrap_err();

    assert_eq!(refused.code, "managed_provider_attach_pending");
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
    assert!(!replaced(&fixture).await);
}

#[tokio::test]
async fn a_provider_that_refuses_for_long_is_replaced_even_in_a_turn() {
    let fixture = refusing_chat(true).await;
    attach(&fixture).await.unwrap_err();
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());

    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(15 * 60)).await;
    tokio::time::resume();
    let _ = attach(&fixture).await;

    assert!(fixture.stopped(), "{}", fixture.hmux_calls());
    assert!(replaced(&fixture).await);
}

/// A Chat whose new runtimes keep failing to start, as one whose history no
/// new runtime could read, got another every few minutes for good while its
/// header said Working (#3099). The third in a row ends its session instead,
/// and none starts for a while.
#[tokio::test]
async fn a_conversation_whose_new_runtimes_keep_failing_ends_its_session_and_waits() {
    let fixture = refusing_chat(false).await;
    let session = &fixture.binding.interaction_session_id;

    // Three new runtimes in a row fail to start.
    assert!(!fixture.manager.start_failed(&fixture.binding).await);
    assert!(!fixture.manager.start_failed(&fixture.binding).await);
    assert!(fixture.manager.start_failed(&fixture.binding).await);

    let page = match fixture
        .manager
        .conversation_service
        .read(&dure_app::AgentTimelineReadRequestV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: session.clone(),
            direction: dure_app::AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 10,
        })
        .await
        .unwrap()
    {
        dure_app::AgentTimelineReadV1::Page { page } => page,
        other => panic!("{other:?}"),
    };
    let outcome = crate::agent_conversation_outcome::ConversationOutcome::from_page(&page);
    let ended = page
        .rows
        .iter()
        .find(|row| Some(&row.item.item_id) == outcome.provider_exit.as_ref())
        .expect("the session reads as ended");
    assert!(
        matches!(
            &ended.item.body,
            dure_app::AgentTimelineItemBodyV1::Lifecycle { detail: Some(detail), .. }
                if detail == r#"{"reason":"runtime_start_failed"}"#
        ),
        "{ended:?}",
    );
    let observed = outcome.observation(&fixture.binding, None);
    assert_eq!(observed["activity"], "waiting", "{observed}");

    // Recovery starts nothing for a while.
    let calls = fixture.hmux_calls();
    let held = attach(&fixture).await.unwrap_err();
    assert_eq!(held.code, "managed_provider_starts_failed");
    assert_eq!(fixture.hmux_calls(), calls);
}
