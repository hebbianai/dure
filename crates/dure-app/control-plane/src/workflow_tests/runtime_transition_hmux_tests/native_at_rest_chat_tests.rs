//! A busy terminal Agent's move into Chat waits in the row that keeps a
//! change of its account, model or effort, and is made when the Agent rests
//! (#3902). These run it against a real Host and the managed Chat runtime.

use super::native_at_rest_tests::{
    MODEL, SLEEPS, Terminal, ask, change, held, look, model, projection, rests, selection, stop,
    works,
};
use super::*;
use crate::agent_runtime_transition_apply::Tried;

/// A terminal Agent in the middle of a turn whose provider can run it as a
/// Chat. With no `conversation` it has not started one yet, so its Chat
/// starts one: the protocol fixture resumes none.
async fn working_terminal_that_can_chat(key: &str, conversation: Option<&str>) -> Terminal {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    write_fixture_executable(root.path().join("codex-fixture"), SLEEPS);
    make_fixture_mutation_authority(&mut state);
    let hmux = RealHmux::install(root, &mut state);
    install_chat_runtime(&mut state, &hmux);
    // A Chat that does not start goes back to its terminal, which starts the
    // provider's own program again.
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "codex",
        hmux.root.join("codex-fixture").to_str().unwrap(),
        true,
    ));
    let agent_id = AgentIdV1::new(format!("{key}-agent")).unwrap();
    let source = launch_conversation(&state, &hmux, &format!("{key}-source"), conversation).await;
    bind_source_conversation(&state, &agent_id, &source, conversation).await;
    works(&hmux, &source);
    Terminal {
        hmux,
        state,
        agent_id,
        source,
    }
}

/// The move into Chat, on `MODEL`.
fn into_chat(
    agent_id: &AgentIdV1,
) -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
    let mut body = change(agent_id, Some(model(MODEL)));
    body.target_interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
    body
}

/// The move into Chat waits in the same row as the model its person picked
/// with it, and one start at rest makes both.
#[tokio::test]
#[ignore = "requires isolated real Hmux, control-plane driver and app-server protocol fixture; run pnpm test:hmux-on-demand"]
async fn a_busy_terminal_agent_moves_into_chat_once_at_rest() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal_that_can_chat("at-rest-chat", None).await;
    let original = hmux.session(&source);
    let body = into_chat(&agent_id);

    let waits = ask(&state, "chat", &body, json!({})).await.unwrap();
    assert_eq!(waits["reasonCode"], "agent_working", "{waits}");
    assert!(waits.get("receipt").is_none(), "{waits}");
    assert_eq!(
        waits["atRest"]["choice"],
        json!({"model": {"id": MODEL}, "interactionProfile": "structured_protocol"})
    );
    // Nothing was stopped: the turn still runs in its terminal.
    assert!(hmux.session(&source).same_generation(&original));
    assert_eq!(look(&state, &agent_id).await, Tried::Waits);
    assert_eq!(
        selection(&state, &agent_id).await.interaction_profile,
        AgentInteractionProfileV1::NativeCli
    );

    rests(&hmux, &source);
    assert_eq!(look(&state, &agent_id).await, Tried::Applied);
    let current = projection(&state, &agent_id).await;
    assert_eq!(current["state"], "stable", "{current}");
    assert!(current.get("atRest").is_none(), "{current}");
    let moved = selection(&state, &agent_id).await;
    assert_eq!(
        (moved.interaction_profile, moved.revision),
        (AgentInteractionProfileV1::StructuredProtocol, 2)
    );
    assert_eq!(
        (moved.model, moved.permission_mode),
        (model(MODEL).model, ProviderPermissionModeV1::Default)
    );
    assert!(
        state
            .store
            .agent_interaction_for_agent(&agent_id)
            .await
            .unwrap()
            .is_some()
    );
    RealHmux::assert_exited(&original).await;
    // Once: nothing waits any more, and no terminal starts.
    assert_eq!(look(&state, &agent_id).await, Tried::Nothing);
    assert_eq!(hmux.requests().len(), 1);
    stop(&state, &agent_id, "chat-close").await;
}

/// A Chat that does not start leaves no Agent stopped: it runs in a terminal
/// again, on what it ran on, and the change says why it ended.
#[tokio::test]
#[ignore = "requires isolated real Hmux, control-plane driver and app-server protocol fixture; run pnpm test:hmux-on-demand"]
async fn a_chat_that_does_not_start_sends_the_agent_back_to_its_terminal() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal_that_can_chat("at-rest-chat-back", Some(CONVERSATION)).await;
    let original = hmux.session(&source);
    ask(&state, "chat-back", &into_chat(&agent_id), json!({}))
        .await
        .unwrap();

    rests(&hmux, &source);
    assert_eq!(look(&state, &agent_id).await, Tried::Ended);
    RealHmux::assert_exited(&original).await;
    let current = projection(&state, &agent_id).await;
    assert_eq!(current["state"], "stable", "{current}");
    assert!(current["atRest"]["cause"].is_string(), "{current}");
    assert_eq!(
        current["atRest"]["choice"]["interactionProfile"], "structured_protocol",
        "{current}"
    );
    let back = selection(&state, &agent_id).await;
    assert_eq!(
        (back.interaction_profile, back.model),
        (AgentInteractionProfileV1::NativeCli, None)
    );
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(authority.binding.session_id, source.session_id);
    // The ended move is not tried again.
    assert_eq!(look(&state, &agent_id).await, Tried::Nothing);
    let launches = hmux.requests().len();
    crate::agent_runtime_at_rest::round(&state, true).await;
    assert_eq!(hmux.requests().len(), launches);
    stop(&state, &agent_id, "chat-back-close").await;
}

/// A terminal that restarts is told which scheduled prompts ended with it. A
/// Chat can't be told, so the move waits for them, with what else its row
/// holds, as it does while the app keeps it.
#[tokio::test]
#[ignore = "requires isolated real Hmux, control-plane driver and app-server protocol fixture; run pnpm test:hmux-on-demand"]
async fn prompts_scheduled_for_later_hold_the_move_into_chat() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal_that_can_chat("at-rest-chat-scheduled", None).await;
    let original = hmux.session(&source);
    let waits = ask(&state, "chat-scheduled", &into_chat(&agent_id), json!({}))
        .await
        .unwrap();

    state_reporter::report_only_scheduled_work(&hmux, &source);
    assert_eq!(look(&state, &agent_id).await, Tried::Waits);
    assert!(hmux.session(&source).same_generation(&original));
    let kept = held(&state, &agent_id).await.unwrap();
    assert_eq!(kept.cause, None);
    assert_eq!(kept.change_id, waits["atRest"]["changeId"]);
    assert_eq!(
        selection(&state, &agent_id).await.interaction_profile,
        AgentInteractionProfileV1::NativeCli
    );
    assert_eq!(hmux.requests().len(), 1);
    stop(&state, &agent_id, "chat-scheduled-close").await;
}
