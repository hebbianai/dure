//! A busy terminal Agent's move into Chat waits in the row that keeps a
//! change of its account, model or effort, and is made when the Agent rests
//! (#3902). Prompts it scheduled for later hold the move, and only the move.
//! These run it against a real Host and the managed Chat runtime.

use super::native_account_recovery_tests::latest_session;
use super::native_at_rest_tests::{
    MODEL, SLEEPS, Terminal, ask, change, held, look, model, projection, rests, selection, stop,
    works,
};
use super::*;
use crate::agent_runtime_transition_apply::Tried;
use dure_app::AgentRuntimeAtRestStore;

/// A conversation the app-server protocol fixture has saved (its
/// `SAVED_THREAD`), so a Chat that resumes it starts. The fixture has
/// nothing saved of any other, `CONVERSATION` included.
const SAVED: &str = "019f0000-0000-7000-8000-000000003902";
/// One it has nothing saved of, which no other test records.
const UNSAVED: &str = "019f0000-0000-7000-8000-000000003903";

/// A terminal Agent in the middle of a turn of `conversation`, whose
/// provider can run it as a Chat. An Agent that works has a conversation,
/// and its Chat resumes that one.
async fn working_terminal_that_can_chat(key: &str, conversation: &str) -> Terminal {
    let conversation = Some(conversation);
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

/// Records a turn of `conversation` that ran on `MODEL` at low effort, picked
/// inside the terminal. Its time keeps it from tests that relaunch the
/// conversation themselves.
fn record_turn(conversation: &str) -> std::path::PathBuf {
    let day = disposable_home().join(".codex/sessions/2026/10/31");
    fs::create_dir_all(&day).unwrap();
    let rollout = day.join(format!("rollout-2026-10-31T00-00-00-{conversation}.jsonl"));
    let meta = json!({"timestamp": "2026-10-31T00:00:00.000Z", "type": "session_meta",
        "payload": {"id": conversation}});
    let turn = json!({"timestamp": "2026-10-31T00:00:00.000Z", "type": "turn_context",
        "payload": {"model": MODEL, "effort": "low", "collaboration_mode": {"mode": "default"}}});
    fs::write(&rollout, format!("{meta}\n{turn}\n")).unwrap();
    rollout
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
    } = working_terminal_that_can_chat("at-rest-chat", SAVED).await;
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

/// The model and effort picked inside the terminal, which Dure was never told,
/// go into Chat with the conversation, also in a move that waited (#1925).
#[tokio::test]
#[ignore = "requires isolated real Hmux, control-plane driver and app-server protocol fixture; run pnpm test:hmux-on-demand"]
async fn a_move_into_chat_keeps_the_model_picked_inside_the_terminal() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal_that_can_chat("at-rest-chat-recorded", SAVED).await;
    let mut body = change(&agent_id, None);
    body.target_interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
    let waits = ask(&state, "chat-recorded", &body, json!({}))
        .await
        .unwrap();
    assert_eq!(
        waits["atRest"]["choice"],
        json!({"interactionProfile": "structured_protocol"})
    );
    let rollout = record_turn(SAVED);

    rests(&hmux, &source);
    let tried = look(&state, &agent_id).await;
    fs::remove_file(&rollout).unwrap();
    assert_eq!(tried, Tried::Applied);
    let moved = selection(&state, &agent_id).await;
    assert_eq!(
        (
            moved.interaction_profile,
            moved.model,
            moved.effort.as_ref().map(|effort| effort.as_str())
        ),
        (
            AgentInteractionProfileV1::StructuredProtocol,
            model(MODEL).model,
            Some("low")
        )
    );
    stop(&state, &agent_id, "chat-recorded-close").await;
}

/// A stop that finds the Agent at work after all leaves the move waiting. Its
/// row holds the move alone: the model its journal read from the conversation
/// was nobody's choice (#1925).
#[tokio::test]
#[ignore = "requires isolated real Hmux, control-plane driver and app-server protocol fixture; run pnpm test:hmux-on-demand"]
async fn a_move_whose_stop_finds_work_waits_without_a_model_nobody_chose() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal_that_can_chat("at-rest-chat-raced", SAVED).await;
    let original = hmux.session(&source);
    // Admitted while the Agent seemed at rest.
    let (operation_id, idempotency_key) =
        dure_app::agent_runtime_transition_identity("chat-raced").unwrap();
    let selected = selection(&state, &agent_id).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let mut body = change(&agent_id, None);
    body.target_interaction_profile = AgentInteractionProfileV1::StructuredProtocol;
    state
        .store
        .admit_agent_runtime_transition_ending_at_rest(
            &AgentRuntimeTransitionIntentV1 {
                schema_version: 1,
                operation_id,
                idempotency_key,
                target_execution_profile: selected.execution_profile.clone(),
                source: selected,
                source_authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
                source_stop_policy: body.source_stop_policy,
                provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::from_option(
                    Some(SAVED.into()),
                )
                .unwrap(),
                target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
                target_launch_selection: Some(model(MODEL)),
                workspace_move: None,
                requested_at_ms: 20,
                pending_scheduled_prompts: None,
                continues_turn_stopped_by: None,
                target_provider_id: None,
            },
            &dure_app::AgentRuntimeAtRestEndV1 {
                change_id: None,
                kind: dure_app::AgentRuntimeAtRestEndKindV1::Asked,
            },
        )
        .await
        .unwrap();

    let waits = ask(&state, "chat-raced", &body, json!({})).await.unwrap();
    assert_eq!(
        waits["atRest"]["choice"],
        json!({"interactionProfile": "structured_protocol"}),
        "{waits}"
    );
    assert!(hmux.session(&source).same_generation(&original));
    stop(&state, &agent_id, "chat-raced-close").await;
}

/// A Chat that does not start leaves no Agent stopped: it runs in a terminal
/// again, on what it ran on, a model picked inside it included, and the change
/// says why it ended.
#[tokio::test]
#[ignore = "requires isolated real Hmux, control-plane driver and app-server protocol fixture; run pnpm test:hmux-on-demand"]
async fn a_chat_that_does_not_start_sends_the_agent_back_to_its_terminal() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal_that_can_chat("at-rest-chat-back", UNSAVED).await;
    let original = hmux.session(&source);
    ask(&state, "chat-back", &into_chat(&agent_id), json!({}))
        .await
        .unwrap();

    let launched = hmux.root.join("back-arguments");
    write_fixture_executable(
        hmux.root.join("codex-fixture"),
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nexec sleep 300\n",
            launched.display()
        ),
    );
    let rollout = record_turn(UNSAVED);
    rests(&hmux, &source);
    let tried = look(&state, &agent_id).await;
    fs::remove_file(&rollout).unwrap();
    assert_eq!(tried, Tried::Ended);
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
    let written = async || fs::read_to_string(&launched).is_ok_and(|text| text.contains("resume"));
    eventually(written).await.unwrap();
    let arguments = fs::read_to_string(&launched).unwrap();
    let arguments: Vec<&str> = arguments.lines().collect();
    assert!(
        arguments.windows(2).any(|pair| pair == ["--model", MODEL]),
        "{arguments:?}"
    );
    // The ended move is not tried again.
    assert_eq!(look(&state, &agent_id).await, Tried::Nothing);
    let launches = hmux.requests().len();
    crate::agent_runtime_at_rest::round(&state, true).await;
    assert_eq!(hmux.requests().len(), launches);
    stop(&state, &agent_id, "chat-back-close").await;
}

/// A terminal that restarts is told which scheduled prompts ended with it. A
/// Chat can't be told, so they hold the move, and only the move: the model
/// picked with it is taken at once in a new terminal session, as it would be
/// without the move, and the row stays for the move until they are gone.
#[tokio::test]
#[ignore = "requires isolated real Hmux, control-plane driver and app-server protocol fixture; run pnpm test:hmux-on-demand"]
async fn prompts_scheduled_for_later_hold_the_move_into_chat_and_only_the_move() {
    let Terminal {
        hmux,
        state,
        agent_id,
        source,
    } = working_terminal_that_can_chat("at-rest-chat-scheduled", SAVED).await;
    let original = hmux.session(&source);
    let waits = ask(&state, "chat-scheduled", &into_chat(&agent_id), json!({}))
        .await
        .unwrap();
    let change_id = waits["atRest"]["changeId"].as_str().unwrap();

    // The turn ended and only prompts the provider will submit later are
    // pending: the model goes ahead in the terminal, and the move waits.
    state_reporter::report_only_scheduled_work(&hmux, &source);
    assert_eq!(look(&state, &agent_id).await, Tried::AppliedInPart);
    RealHmux::assert_exited(&original).await;
    assert_eq!(hmux.requests().len(), 2);
    let took = selection(&state, &agent_id).await;
    assert_eq!(
        (took.interaction_profile, took.model, took.revision),
        (AgentInteractionProfileV1::NativeCli, model(MODEL).model, 2)
    );
    // Its journal says the prompts ended with the session, which is what
    // the new session is told.
    let (_, key) = dure_app::agent_runtime_transition_identity(&format!("{change_id}:0")).unwrap();
    let journal = state
        .store
        .agent_runtime_transition_by_idempotency_key(&key)
        .await
        .unwrap()
        .expect("the try's own journal");
    assert_eq!(journal.state, AgentRuntimeTransitionStateV1::Committed);
    assert_eq!(
        journal.intent.target_interaction_profile,
        AgentInteractionProfileV1::NativeCli
    );
    assert!(journal.intent.pending_scheduled_prompts.is_some());
    // The same change still waits, with no cause, and every client reads it.
    let kept = held(&state, &agent_id).await.unwrap();
    assert_eq!(
        (kept.change_id.as_str(), kept.cause.as_deref()),
        (change_id, None)
    );
    // What it applied no longer waits: the row holds the move alone.
    assert_eq!(
        kept.choice,
        dure_app::AgentRuntimeAtRestChoiceV1 {
            interaction_profile: Some(AgentInteractionProfileV1::StructuredProtocol),
            ..Default::default()
        }
    );
    let current = projection(&state, &agent_id).await;
    assert_eq!(current["state"], "stable", "{current}");
    assert_eq!(current["atRest"]["changeId"], change_id, "{current}");
    assert!(current["atRest"].get("cause").is_none(), "{current}");

    // While the prompts stay scheduled a try has nothing else to change. It
    // waits and starts nothing: the move is not taken for done.
    let switched = latest_session(&hmux);
    state_reporter::report_only_scheduled_work(&hmux, &switched);
    let running = hmux.session(&switched);
    for _ in 0..2 {
        assert_eq!(look(&state, &agent_id).await, Tried::Waits);
        assert!(hmux.session(&switched).same_generation(&running));
        assert_eq!(
            held(&state, &agent_id)
                .await
                .map(|kept| (kept.change_id, kept.cause)),
            Some((change_id.to_owned(), None))
        );
    }
    assert_eq!(hmux.requests().len(), 2);
    assert_eq!(selection(&state, &agent_id).await.revision, 2);

    // The last of them runs as a turn of its own, which ends with nothing
    // scheduled. Its Host takes that from reports in order: once it has
    // those, a report without an order can't say that the provider rests.
    // The move is then made: the terminal session ends for a Chat that
    // resumes its conversation, on the model the Agent took.
    state_reporter::report_prompt_taken_up(&hmux, &switched, 3, "scheduled-prompt");
    state_reporter::report_turn_ended(&hmux, &switched, 4, "scheduled-prompt");
    assert_eq!(look(&state, &agent_id).await, Tried::Applied);
    RealHmux::assert_exited(&running).await;
    let current = projection(&state, &agent_id).await;
    assert_eq!(current["state"], "stable", "{current}");
    assert!(current.get("atRest").is_none(), "{current}");
    let moved = selection(&state, &agent_id).await;
    assert_eq!(
        (moved.interaction_profile, moved.model, moved.revision),
        (
            AgentInteractionProfileV1::StructuredProtocol,
            model(MODEL).model,
            3
        )
    );
    // Once: nothing waits any more, and no terminal starts.
    assert_eq!(look(&state, &agent_id).await, Tried::Nothing);
    assert_eq!(hmux.requests().len(), 2);
    stop(&state, &agent_id, "chat-scheduled-close").await;
}
