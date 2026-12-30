//! Which logins a move to another provider goes between.

use std::fs;
use std::sync::atomic::Ordering;

use dure_app::{
    AgentExecutionProfileV1, AgentQueuedTurnStore as _, AgentRuntimeTransitionStore as _,
    AgentTimelineStore as _, ProviderIdV1,
};
use serde_json::json;

use crate::agent_conversation::test_support::start_queued_turn;
use crate::agent_conversation::{
    AgentProviderCommandErrorV1, AgentProviderCommandFuture, AgentProviderCommands,
};
use crate::agent_runtime_transition_apply::{self, AgentRuntimeTransitionApplyBodyV1};
use crate::provider_credential_profile::RegisterProviderCredentialProfileBodyV1;
use crate::workflow_tests::provider_move_tests::{
    Fixture, agent, company, fixture, go_on_with_codex, personal, selected_provider, sql,
    stopped_at_a_limit_with_codex_allowed, the_person_asked,
};
use crate::{BackendFailureDispositionV1, ServiceState};

/// The backend can't tell the person's own command from an agent's: the
/// caller an agent names is a claim, and every process runs as the same
/// user. So every move to another provider keeps the organization rule an
/// automatic move keeps: a company login's work never goes to a personal
/// login or to another company's, nor where the organization is unknown.
/// Two personal logins share. A refused move stops nothing.
#[tokio::test]
async fn a_move_to_another_providers_login_keeps_the_organization_rule() {
    for (claude, codex) in [
        (company("org-acme"), personal("user-codex")),
        (company("org-acme"), company("org-other")),
        (company("org-acme"), None),
        (personal("user-claude"), company("org-acme")),
    ] {
        let case = format!("{claude:?} to {codex:?}");
        let fixture = fixture(claude, codex).await;
        let error = agent_runtime_transition_apply::apply(
            &fixture.state,
            "move-refused",
            go_on_with_codex(&fixture.codex_login),
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.code, "agent_runtime_transition_request_invalid",
            "{case}"
        );
        assert!(
            error
                .message
                .starts_with("Work moves to another provider only between personal logins"),
            "{case}: {}",
            error.message
        );
        assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0, "{case}");
        assert!(fixture.codex.opens.lock().unwrap().is_empty(), "{case}");
        assert_eq!(selected_provider(&fixture.state).await, "claude", "{case}");
    }
}

/// A Codex Chat goes on in Claude's, in the same conversation of the same
/// Agent: a new Claude conversation takes over and is handed the work.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_codex_chat_goes_on_with_claude_and_is_handed_its_work() {
    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    let state = &fixture.state;
    let selection = async || {
        let selection = state.store.agent_runtime_selection(&agent()).await;
        selection.unwrap().unwrap()
    };
    let conversation = async || {
        let binding = state.store.agent_interaction_for_agent(&agent()).await;
        binding.unwrap().unwrap()
    };
    let claude_login = selection().await.execution_profile;
    let first = conversation().await;
    let to_codex = go_on_with_codex(&fixture.codex_login);
    agent_runtime_transition_apply::apply(state, "move-to-codex", to_codex)
        .await
        .unwrap();
    let to_claude = AgentRuntimeTransitionApplyBodyV1 {
        expected_source_revision: Some(selection().await.revision),
        target_provider_id: Some(ProviderIdV1::new("claude").unwrap()),
        ..go_on_with_codex(&claude_login)
    };
    let back = agent_runtime_transition_apply::apply(state, "move-to-claude", to_claude.clone())
        .await
        .unwrap();
    assert_eq!(selected_provider(state).await, "claude");
    assert_eq!(fixture.codex.stops.load(Ordering::SeqCst), 1);
    let opens = fixture.claude.opens.lock().unwrap().clone();
    assert_eq!(opens.len(), 1);
    assert_eq!(opens[0].provider_conversation_ref, None);
    assert_eq!(opens[0].execution_profile, claude_login);

    let now = conversation().await;
    assert_eq!(now.interaction_session_id, first.interaction_session_id);
    assert_eq!(now.timeline_epoch, first.timeline_epoch);
    assert_eq!(now.provider_id.as_str(), "claude");
    let queued = state
        .store
        .read_queued_agent_turns(&now.interaction_session_id, 0)
        .await
        .unwrap();
    let told = queued.inputs.last().expect("the handover waits");
    assert_eq!(
        told.notice,
        Some(dure_app::AgentNoticeV1::provider_move(
            ProviderIdV1::new("codex").unwrap(),
            ProviderIdV1::new("claude").unwrap(),
            None,
        ))
    );
    assert!(
        told.preview.contains("the person moved it to Claude Code."),
        "{}",
        told.preview
    );

    // The same request again moves nothing.
    let again = agent_runtime_transition_apply::apply(state, "move-to-claude", to_claude)
        .await
        .unwrap();
    assert_eq!(again, back);
    assert_eq!(fixture.claude.opens.lock().unwrap().len(), 1);
}

/// The person's message was waiting before Claude failed its first start: the
/// next one is told once what was done, before that message, which stays.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_failed_first_start_on_claude_hands_over_once_before_the_waiting_message() {
    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    let state = &fixture.state;
    let selection = async || {
        let selection = state.store.agent_runtime_selection(&agent()).await;
        selection.unwrap().unwrap()
    };
    let claude_login = selection().await.execution_profile;
    let to_codex = go_on_with_codex(&fixture.codex_login);
    agent_runtime_transition_apply::apply(state, "move-to-codex", to_codex)
        .await
        .unwrap();
    let on_codex = state.store.agent_interaction_for_agent(&agent()).await;
    let on_codex = on_codex.unwrap().unwrap();
    let person: dure_app::AgentStartTurnIntentV1 = serde_json::from_value(json!({
        "schemaVersion": 1,
        "interactionSessionId": on_codex.interaction_session_id,
        "runtime": on_codex.runtime,
        "turnId": "turn-person",
        "clientMessageId": "person-1",
        "input": "Then add the totals.",
        "requestedAtMs": crate::now_ms().unwrap(),
    }))
    .unwrap();
    state.store.enqueue_agent_turn(&person, None).await.unwrap();

    let to_claude = AgentRuntimeTransitionApplyBodyV1 {
        expected_source_revision: Some(selection().await.revision),
        target_provider_id: Some(ProviderIdV1::new("claude").unwrap()),
        ..go_on_with_codex(&claude_login)
    };
    let first_failed = &fixture.claude.fail_once_published;
    first_failed.store(true, Ordering::SeqCst);
    agent_runtime_transition_apply::apply(state, "move-to-claude", to_claude.clone())
        .await
        .unwrap_err();
    assert_eq!(selected_provider(state).await, "codex");
    for _ in 0..2 {
        agent_runtime_transition_apply::apply(state, "move-to-claude", to_claude.clone())
            .await
            .unwrap();
    }
    assert_eq!(selected_provider(state).await, "claude");
    assert_eq!(fixture.codex.stops.load(Ordering::SeqCst), 1);

    let session = &on_codex.interaction_session_id;
    let queued = state.store.read_queued_agent_turns(session, 0).await;
    let inputs = queued.unwrap().inputs;
    let handover = dure_app::AgentNoticeV1::provider_move(
        ProviderIdV1::new("codex").unwrap(),
        ProviderIdV1::new("claude").unwrap(),
        None,
    );
    let [told, waiting] = inputs.as_slice() else {
        panic!("{inputs:?}");
    };
    assert_eq!(told.notice, Some(handover));
    // Codex never read the handover of the move to it: this one carries it,
    // up to its end, which says what may still run.
    let told = state
        .agent_conversations
        .kept(session, &told.client_message_id)
        .await;
    let told = told.unwrap().unwrap().intent().input.clone();
    let to_claude = told.find("the person moved it to Claude Code").unwrap();
    let to_codex = told.find("the person moved it to Codex").unwrap();
    assert!(to_claude < to_codex, "{told}");
    assert!(
        told.ends_with(agent_runtime_transition_apply::left_work::NOT_KNOWN),
        "{told}"
    );
    assert_eq!(waiting.client_message_id.as_str(), "person-1");
    assert_eq!(waiting.preview, "Then add the totals.");
}

/// The handover waits in the Chat before the move commits, so a backend that
/// ends right after the commit has not lost it. Until then the new provider
/// takes nothing, neither what waits nor what is sent now.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn the_handover_waits_before_the_move_commits_and_nothing_goes_before_it() {
    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    let state = &fixture.state;
    the_person_asked(state, "Export as CSV.").await;
    for cut in [
        "CREATE TRIGGER cut BEFORE UPDATE ON agent_runtime_transitions \
         WHEN NEW.state = 'committed' BEGIN SELECT RAISE(ABORT, 'cut'); END",
        "CREATE TRIGGER full BEFORE INSERT ON agent_queued_turns \
         BEGIN SELECT RAISE(ABORT, 'full'); END",
    ] {
        sql(state, cut).await;
    }
    let to_codex = go_on_with_codex(&fixture.codex_login);
    let cut_move = async || {
        agent_runtime_transition_apply::apply(state, "move-to-codex", to_codex.clone())
            .await
            .unwrap_err();
        assert_eq!(selected_provider(state).await, "claude");
    };
    cut_move().await;
    let binding = state.store.agent_interaction_for_agent(&agent()).await;
    let binding = binding.unwrap().unwrap();
    assert_eq!(binding.provider_id.as_str(), "codex");
    let session = &binding.interaction_session_id;
    let handover = dure_app::AgentNoticeV1::provider_move(
        ProviderIdV1::new("claude").unwrap(),
        ProviderIdV1::new("codex").unwrap(),
        None,
    );
    let notices = async || {
        let queued = state.store.read_queued_agent_turns(session, 0).await;
        let inputs = queued.unwrap().inputs.into_iter();
        inputs.map(|input| input.notice).collect::<Vec<_>>()
    };
    let now = crate::now_ms().unwrap();
    let person: dure_app::AgentStartTurnIntentV1 = serde_json::from_value(json!({
        "schemaVersion": 1,
        "interactionSessionId": session,
        "runtime": binding.runtime,
        "turnId": "turn-person",
        "clientMessageId": "person-1",
        "input": "Then add the totals.",
        "requestedAtMs": now,
    }))
    .unwrap();
    // Nothing waits yet: a message sent now would start a turn.
    assert!(notices().await.is_empty());
    let sent = state.store.record_agent_turn_intent(&person, None).await;
    assert!(sent.is_err(), "{sent:?}");

    sql(state, "DROP TRIGGER full").await;
    state.store.enqueue_agent_turn(&person, None).await.unwrap();
    cut_move().await;
    assert_eq!(notices().await, [Some(handover.clone()), None]);
    let claim = async || {
        let claimed = state
            .store
            .prepare_queued_agent_turn(session, &binding.runtime, now);
        claimed.await.unwrap()
    };
    assert!(claim().await.is_none());

    sql(state, "DROP TRIGGER cut").await;
    for _ in 0..2 {
        agent_runtime_transition_apply::apply(state, "move-to-codex", to_codex.clone())
            .await
            .unwrap();
    }
    assert_eq!(selected_provider(state).await, "codex");
    assert_eq!(notices().await, [Some(handover), None]);
    let first = claim().await.expect("the queue runs after the commit");
    assert_ne!(first.intent.client_message_id, person.client_message_id);
}

/// A commit refused for good leaves the new provider running with its handover
/// unread. Nothing reaches it, also while the person goes back and that fails,
/// and another try at the move adds no second handover.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_refused_commit_keeps_one_handover_and_holds_the_queue() {
    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    let state = &fixture.state;
    the_person_asked(state, "Export as CSV.").await;
    let selection = async || {
        let selection = state.store.agent_runtime_selection(&agent()).await;
        selection.unwrap().unwrap()
    };
    // The commit finds another target than the one the move started.
    sql(
        state,
        "CREATE TRIGGER moved AFTER UPDATE ON agent_runtime_transitions \
         WHEN NEW.state = 'target_started' BEGIN \
         UPDATE agent_interaction_sessions SET binding_revision = binding_revision + 1; END",
    )
    .await;
    let to_codex = AgentRuntimeTransitionApplyBodyV1 {
        expected_source_revision: Some(selection().await.revision),
        ..go_on_with_codex(&fixture.codex_login)
    };
    let _ = agent_runtime_transition_apply::apply(state, "move-to-codex", to_codex.clone()).await;
    sql(state, "DROP TRIGGER moved").await;
    let parked = state.store.active_agent_runtime_transition(&agent()).await;
    let parked = parked.unwrap().unwrap();
    assert_eq!(
        parked.state,
        dure_app::AgentRuntimeTransitionStateV1::RepairRequired
    );
    let binding = state.store.agent_interaction_for_agent(&agent()).await;
    let binding = binding.unwrap().unwrap();
    assert_eq!(binding.provider_id.as_str(), "codex");
    let session = &binding.interaction_session_id;
    let waiting = async || {
        let queued = state.store.read_queued_agent_turns(session, 0).await;
        queued.unwrap().inputs.len()
    };
    let held = async || {
        let now = crate::now_ms().unwrap();
        let claimed = state
            .store
            .prepare_queued_agent_turn(session, &binding.runtime, now);
        claimed.await.unwrap().is_none()
    };
    assert_eq!(waiting().await, 1);
    assert!(held().await);

    agent_runtime_transition_apply::apply(state, "move-again", to_codex)
        .await
        .unwrap();
    assert_eq!(selected_provider(state).await, "codex");
    assert_eq!(waiting().await, 1);
    assert!(!held().await);
}

/// Leaves a move to Codex unsettled, as `case` says, with two messages
/// waiting behind it: the person's, then an agent's.
async fn unsettled_on_codex(fixture: &Fixture, case: &str) -> dure_app::AgentInteractionBindingV1 {
    let state = &fixture.state;
    the_person_asked(state, "Export as CSV.").await;
    if case == "commit refused" {
        sql(
            state,
            "CREATE TRIGGER moved AFTER UPDATE ON agent_runtime_transitions \
             WHEN NEW.state = 'target_started' BEGIN UPDATE agent_interaction_sessions \
             SET binding_revision = binding_revision + 1; END",
        )
        .await;
    } else {
        let codex = &fixture.codex;
        codex.fail_once_published.store(true, Ordering::SeqCst);
        let proof = case == "start failed";
        codex.fails_with_proof.store(proof, Ordering::SeqCst);
    }
    let to_codex = go_on_with_codex(&fixture.codex_login);
    let first = agent_runtime_transition_apply::apply(state, "move", to_codex).await;
    assert!(first.is_err(), "{case}");
    if case == "commit refused" {
        sql(state, "DROP TRIGGER moved").await;
    }
    let parked = state.store.agent_interaction_for_agent(&agent()).await;
    let parked = parked.unwrap().unwrap();
    assert_eq!(parked.provider_id.as_str(), "codex", "{case}");
    assert_eq!(selected_provider(state).await, "claude", "{case}");
    for (id, origin) in [
        ("person-1", Some(dure_app::AgentInputOriginV1::Person)),
        ("agent-1", None),
    ] {
        let sent: dure_app::AgentStartTurnIntentV1 = serde_json::from_value(json!({
            "schemaVersion": 1,
            "interactionSessionId": parked.interaction_session_id,
            "runtime": parked.runtime,
            "turnId": format!("turn-{id}"),
            "clientMessageId": id,
            "input": format!("What {id} wrote."),
            "requestedAtMs": crate::now_ms().unwrap(),
        }))
        .unwrap();
        state.store.enqueue_agent_turn(&sent, origin).await.unwrap();
    }
    parked
}

/// What waits for the agent, in its order: whether it is the handover, or its
/// ID.
async fn waiting(
    state: &ServiceState,
    session: &dure_app::AgentInteractionSessionIdV1,
) -> Vec<String> {
    let queued = state.store.read_queued_agent_turns(session, 0).await;
    let inputs = queued.unwrap().inputs.into_iter();
    inputs
        .map(|input| match input.notice {
            Some(_) => "handover".to_owned(),
            None => input.client_message_id.to_string(),
        })
        .collect()
}

/// Going back to the provider an unsettled move began on takes along what
/// waits, in its order and in the timeline the Chat shows. The handover, which
/// says that the work moved away, goes. The conversation is the one it had.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn going_back_from_an_unsettled_move_takes_along_what_waits() {
    for case in ["commit refused", "start failed"] {
        let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        let state = &fixture.state;
        let before = state.store.agent_interaction_for_agent(&agent()).await;
        let before = before.unwrap().unwrap();
        let parked = unsettled_on_codex(&fixture, case).await;
        let session = &parked.interaction_session_id;

        let back = AgentRuntimeTransitionApplyBodyV1 {
            target_provider_id: None,
            target_execution_profile: None,
            ..go_on_with_codex(&fixture.codex_login)
        };
        agent_runtime_transition_apply::apply(state, "move-back", back)
            .await
            .unwrap();
        assert_eq!(selected_provider(state).await, "claude", "{case}");
        let after = state.store.agent_interaction_for_agent(&agent()).await;
        let after = after.unwrap().unwrap();
        assert_eq!(after.provider_id.as_str(), "claude", "{case}");
        assert_eq!(after.timeline_epoch, before.timeline_epoch, "{case}");
        assert_eq!(
            after.provider_conversation_ref, before.provider_conversation_ref,
            "{case}"
        );
        assert_eq!(
            waiting(state, session).await,
            ["person-1", "agent-1"],
            "{case}"
        );
        let first = state
            .store
            .prepare_queued_agent_turn(session, &after.runtime, crate::now_ms().unwrap())
            .await
            .unwrap()
            .expect("the queue runs again");
        assert_eq!(first.intent.input, "What person-1 wrote.");
        // It went once, and the program left on the other provider was stopped.
        assert_eq!(fixture.codex.unrecorded_stops.load(Ordering::SeqCst), 1);
    }
}

/// The way back survives what cuts it or the move before it off: a start
/// that ends without a word goes on when it is tried again, and a login that
/// is gone before the move is tried again doesn't hold the agent.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn going_back_goes_on_after_a_start_that_was_cut_off() {
    for case in ["start failed", "start unknown"] {
        let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        let state = &fixture.state;
        let parked = unsettled_on_codex(&fixture, case).await;
        let to_codex = go_on_with_codex(&fixture.codex_login);
        let back = AgentRuntimeTransitionApplyBodyV1 {
            target_provider_id: None,
            target_execution_profile: None,
            ..to_codex.clone()
        };
        if case == "start failed" {
            let claude = &fixture.claude;
            claude.fail_once_published.store(true, Ordering::SeqCst);
            let cut = agent_runtime_transition_apply::apply(state, "move-back", back).await;
            assert!(cut.is_err());
            let under_way = state.store.active_agent_runtime_transition(&agent()).await;
            // As the backend goes on with it, also after a restart.
            let done = agent_runtime_transition_apply::drive_locked(
                state,
                under_way.unwrap().unwrap(),
                None,
            );
            assert!(matches!(
                done.await.unwrap(),
                agent_runtime_transition_apply::TransitionDriveOutcome::Committed(_)
            ));
        } else {
            let AgentExecutionProfileV1::CredentialReference { reference_id, .. } =
                &fixture.codex_login
            else {
                panic!("a login of its own");
            };
            state
                .credential_profiles
                .forget(
                    crate::provider_credential_profile::ForgetProviderCredentialProfileBodyV1 {
                        schema_version: 1,
                        provider_id: "codex".into(),
                        reference_id: reference_id.clone(),
                    },
                )
                .await
                .unwrap();
            let gone = agent_runtime_transition_apply::apply(state, "move", to_codex).await;
            assert!(gone.is_err());
            agent_runtime_transition_apply::apply(state, "move-back", back)
                .await
                .unwrap();
        }
        assert_eq!(selected_provider(state).await, "claude", "{case}");
        assert_eq!(
            waiting(state, &parked.interaction_session_id).await,
            ["person-1", "agent-1"],
            "{case}"
        );
        // Stopped once, while it was still the agent's Chat.
        assert_eq!(
            fixture.codex.unrecorded_stops.load(Ordering::SeqCst),
            1,
            "{case}"
        );
    }
}

/// An agent goes back to a provider that hasn't read the handover of the move
/// before: that handover still waits for it, and the one of the move that
/// failed goes.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn going_back_keeps_the_handover_its_provider_has_not_read() {
    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    let state = &fixture.state;
    the_person_asked(state, "Export as CSV.").await;
    let selection = state.store.agent_runtime_selection(&agent()).await;
    let claude_login = selection.unwrap().unwrap().execution_profile;
    let to_codex = go_on_with_codex(&fixture.codex_login);
    agent_runtime_transition_apply::apply(state, "move", to_codex.clone())
        .await
        .unwrap();
    let binding = state.store.agent_interaction_for_agent(&agent()).await;
    let session = binding.unwrap().unwrap().interaction_session_id;
    let handovers = async || {
        let queued = state.store.read_queued_agent_turns(&session, 0).await;
        let inputs = queued.unwrap().inputs.into_iter();
        inputs
            .map(|input| input.client_message_id)
            .collect::<Vec<_>>()
    };
    let unread = handovers().await;
    assert_eq!(unread.len(), 1);

    let claude = &fixture.claude;
    claude.fail_once_published.store(true, Ordering::SeqCst);
    claude.fails_with_proof.store(true, Ordering::SeqCst);
    let to_claude = AgentRuntimeTransitionApplyBodyV1 {
        expected_source_revision: Some(2),
        target_provider_id: Some(ProviderIdV1::new("claude").unwrap()),
        ..go_on_with_codex(&claude_login)
    };
    let failed = agent_runtime_transition_apply::apply(state, "on-to-claude", to_claude).await;
    assert!(failed.is_err());
    let back = AgentRuntimeTransitionApplyBodyV1 {
        expected_source_revision: Some(2),
        target_provider_id: None,
        target_execution_profile: None,
        ..to_codex
    };
    agent_runtime_transition_apply::apply(state, "back-to-codex", back)
        .await
        .unwrap();
    assert_eq!(selected_provider(state).await, "codex");
    assert_eq!(handovers().await, unread);
}

/// A start that failed without proof that nothing of it runs keeps the move
/// under way: going back is refused and leaves what waits where it was, and
/// the move, tried again, brings the handover ahead of it.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_refused_way_back_leaves_what_waits() {
    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    let state = &fixture.state;
    let parked = unsettled_on_codex(&fixture, "start unknown").await;
    let session = &parked.interaction_session_id;
    let before = waiting(state, session).await;
    let to_codex = go_on_with_codex(&fixture.codex_login);
    let back = AgentRuntimeTransitionApplyBodyV1 {
        target_provider_id: None,
        target_execution_profile: None,
        ..to_codex.clone()
    };
    let refused = agent_runtime_transition_apply::apply(state, "move-back", back).await;
    assert_eq!(
        refused.unwrap_err().code,
        "agent_runtime_transition_conflict"
    );
    let still = state.store.agent_interaction_for_agent(&agent()).await;
    assert_eq!(still.unwrap().unwrap(), parked);
    assert_eq!(waiting(state, session).await, before);

    // The same request again.
    agent_runtime_transition_apply::apply(state, "move", to_codex)
        .await
        .unwrap();
    assert_eq!(selected_provider(state).await, "codex");
    assert_eq!(
        waiting(state, session).await,
        ["handover", "person-1", "agent-1"]
    );
}

/// What a provider is given, which refuses while `refuses` is set.
#[derive(Default)]
struct Given {
    inputs: std::sync::Mutex<Vec<String>>,
    refuses: std::sync::atomic::AtomicBool,
}

impl AgentProviderCommands for Given {
    fn start_turn<'a>(
        &'a self,
        _: &'a dure_app::AgentInteractionBindingV1,
        intent: &'a dure_app::AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            if self.refuses.load(Ordering::SeqCst) {
                return Err(AgentProviderCommandErrorV1::new("refused", "not now"));
            }
            self.inputs.lock().unwrap().push(intent.input.clone());
            Ok(json!({}))
        })
    }

    fn answer_pending<'a>(
        &'a self,
        _: &'a dure_app::AgentInteractionBindingV1,
        _: &'a dure_app::AgentPendingAnswerIntentV1,
        _: &'a dure_app::AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        unreachable!()
    }

    fn interrupt_turn<'a>(
        &'a self,
        _: &'a dure_app::AgentInteractionBindingV1,
        _: &'a dure_app::AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        unreachable!()
    }
}

/// An agent at rest that moves starts nothing: the Chat shows the move, and
/// the new provider is given the handover once, ahead of the next message it
/// takes. The record keeps that message as it was sent.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn an_agent_moved_at_rest_starts_nothing_until_its_next_message() {
    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    let state = &fixture.state;
    the_person_asked(state, "Export as CSV.").await;
    let to_codex = go_on_with_codex(&fixture.codex_login);
    agent_runtime_transition_apply::apply(state, "move-to-codex", to_codex)
        .await
        .unwrap();
    let binding = state.store.agent_interaction_for_agent(&agent()).await;
    let binding = binding.unwrap().unwrap();
    let session = &binding.interaction_session_id;
    let given = Given::default();
    let conversations =
        crate::agent_conversation::AgentConversationService::new(state.store.clone());

    let drained = start_queued_turn(&conversations, &given, &binding).await;
    assert!(drained.unwrap().is_none());
    assert!(given.inputs.lock().unwrap().is_empty());
    assert!(!state.store.has_queued_agent_turns(session).await.unwrap());

    let send = async |id: &str, input: &str| {
        let sent: dure_app::AgentStartTurnIntentV1 = serde_json::from_value(json!({
            "schemaVersion": 1,
            "interactionSessionId": session,
            "runtime": binding.runtime,
            "turnId": format!("turn-{id}"),
            "clientMessageId": id,
            "input": input,
            "requestedAtMs": crate::now_ms().unwrap(),
        }))
        .unwrap();
        conversations.start_turn(&given, &sent, None).await
    };
    // A provider that took nothing has read nothing.
    given.refuses.store(true, Ordering::SeqCst);
    assert!(send("person-1", "Then add the totals.").await.is_err());
    assert_eq!(
        state
            .store
            .unread_handovers(session, "")
            .await
            .unwrap()
            .len(),
        1
    );

    given.refuses.store(false, Ordering::SeqCst);
    let started = send("person-2", "Add the totals.").await.unwrap();
    assert_eq!(started.intent.input, "Add the totals.");
    let inputs = given.inputs.lock().unwrap().clone();
    let [first] = inputs.as_slice() else {
        panic!("{inputs:?}");
    };
    assert!(first.contains("the person moved it to Codex"), "{first}");
    assert!(first.contains("Export as CSV."), "{first}");
    assert!(
        first.contains("Do what you are asked at the end of this message"),
        "{first}"
    );
    assert!(
        first.ends_with("--- What you are asked now ---\nAdd the totals."),
        "{first}"
    );
    assert!(
        state
            .store
            .unread_handovers(session, "")
            .await
            .unwrap()
            .is_empty()
    );
}

/// The new provider refuses the turn that goes on where a stopped one ended:
/// it knows nothing of the work, so the next message brings the handover, once.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_refused_handover_goes_with_the_next_message() {
    let mut fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    crate::service_fixture::make_fixture_mutation_authority(&mut fixture.state);
    stopped_at_a_limit_with_codex_allowed(&fixture, None, Vec::new()).await;
    let state = std::sync::Arc::new(fixture.state);
    crate::agent_recovery::advance(&state, &agent())
        .await
        .unwrap();
    assert_eq!(selected_provider(&state).await, "codex");
    let binding = state.store.agent_interaction_for_agent(&agent()).await;
    let binding = binding.unwrap().unwrap();
    let session = &binding.interaction_session_id;
    let conversations =
        crate::agent_conversation::AgentConversationService::new(state.store.clone());
    let given = Given::default();
    given.refuses.store(true, Ordering::SeqCst);
    let refused = start_queued_turn(&conversations, &given, &binding).await;
    assert!(refused.is_err(), "{refused:?}");
    let waits = state.store.has_queued_agent_turns(session).await;
    assert!(!waits.unwrap());

    given.refuses.store(false, Ordering::SeqCst);
    let sent: dure_app::AgentStartTurnIntentV1 = serde_json::from_value(json!({
        "schemaVersion": 1,
        "interactionSessionId": session,
        "runtime": binding.runtime,
        "turnId": "turn-person",
        "clientMessageId": "person-1",
        "input": "Add the totals.",
        "requestedAtMs": crate::now_ms().unwrap(),
    }))
    .unwrap();
    conversations.start_turn(&given, &sent, None).await.unwrap();
    let unread = state.store.unread_handovers(session, "Thanks.").await;
    assert!(unread.unwrap().is_empty());
    let inputs = given.inputs.lock().unwrap().clone();
    let [first] = inputs.as_slice() else {
        panic!("{inputs:?}");
    };
    assert_eq!(
        first.matches("so Dure moved it to Codex").count(),
        1,
        "{first}"
    );
    assert!(
        first.ends_with("--- What you are asked now ---\nAdd the totals."),
        "{first}"
    );
}

/// Until its next message, a Chat that moved at rest is the only place its
/// handover is in: it isn't opened as a terminal. A command of Claude Code's
/// own goes as it was written, and the handover with the message after it.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_resting_handover_waits_for_a_message_claude_reads() {
    let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
    let state = &fixture.state;
    the_person_asked(state, "Export as CSV.").await;
    let selection = async || {
        let selection = state.store.agent_runtime_selection(&agent()).await;
        selection.unwrap().unwrap()
    };
    let conversations =
        crate::agent_conversation::AgentConversationService::new(state.store.clone());
    let given = Given::default();
    let settle = async || {
        let binding = state.store.agent_interaction_for_agent(&agent()).await;
        let binding = binding.unwrap().unwrap();
        let drained = start_queued_turn(&conversations, &given, &binding).await;
        assert!(drained.unwrap().is_none());
        binding
    };
    let claude_login = selection().await.execution_profile;
    let to_codex = go_on_with_codex(&fixture.codex_login);
    agent_runtime_transition_apply::apply(state, "move-to-codex", to_codex)
        .await
        .unwrap();
    settle().await;
    let revision = Some(selection().await.revision);
    let as_terminal = AgentRuntimeTransitionApplyBodyV1 {
        target_interaction_profile: dure_app::AgentInteractionProfileV1::NativeCli,
        expected_source_revision: revision,
        target_provider_id: None,
        ..go_on_with_codex(&fixture.codex_login)
    };
    let refused = agent_runtime_transition_apply::apply(state, "as-terminal", as_terminal)
        .await
        .unwrap_err();
    assert_eq!(
        refused.code,
        "agent_runtime_provider_conversation_unavailable"
    );
    assert!(
        refused.message.contains("Send the agent a message"),
        "{}",
        refused.message
    );
    assert_eq!(fixture.codex.stops.load(Ordering::SeqCst), 0);

    let to_claude = AgentRuntimeTransitionApplyBodyV1 {
        expected_source_revision: revision,
        target_provider_id: Some(ProviderIdV1::new("claude").unwrap()),
        ..go_on_with_codex(&claude_login)
    };
    agent_runtime_transition_apply::apply(state, "move-to-claude", to_claude)
        .await
        .unwrap();
    let binding = settle().await;
    let session = &binding.interaction_session_id;
    let sent: dure_app::AgentStartTurnIntentV1 = serde_json::from_value(json!({
        "schemaVersion": 1,
        "interactionSessionId": session,
        "runtime": binding.runtime,
        "turnId": "turn-person-1",
        "clientMessageId": "person-1",
        "input": "/review the export",
        "requestedAtMs": crate::now_ms().unwrap(),
    }))
    .unwrap();
    conversations.start_turn(&given, &sent, None).await.unwrap();
    assert_eq!(*given.inputs.lock().unwrap(), ["/review the export"]);
    let unread = async |input| state.store.unread_handovers(session, input).await.unwrap();
    assert_eq!(unread("/compact").await.len(), 0);
    assert_eq!(unread("/tmp/export.csv is empty").await.len(), 2);
    assert_eq!(unread("Add the totals.").await.len(), 2);

    // On the next provider the command is still one that Claude Code was
    // given alone.
    let to_codex = AgentRuntimeTransitionApplyBodyV1 {
        expected_source_revision: Some(selection().await.revision),
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Discard,
        ..go_on_with_codex(&fixture.codex_login)
    };
    agent_runtime_transition_apply::apply(state, "move-to-codex-again", to_codex)
        .await
        .unwrap();
    settle().await;
    assert_eq!(unread("Add the totals.").await.len(), 3);
}

/// A recovery group is a boundary for cross-provider moves too: when either
/// the source login or the target login is named in a recovery group of its
/// own provider, the move is refused with `"{C} isn't in a group with {A}."`
/// even when both accounts are personal plans (#4643).
#[tokio::test]
async fn a_move_to_another_providers_login_respects_recovery_groups() {
    use dure_app::{
        ProviderRecoveryGroupV1, ProviderRecoveryPolicyPutV1, ProviderRecoveryStore as _,
    };

    for (case, group_source) in [("source grouped", true), ("target grouped", false)] {
        let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        let state = &fixture.state;
        let source_ref = state
            .store
            .agent_runtime_selection(&agent())
            .await
            .unwrap()
            .unwrap()
            .execution_profile
            .reference_id()
            .unwrap_or("default")
            .to_owned();
        if group_source {
            state
                .store
                .put_provider_recovery_policy(
                    &ProviderRecoveryPolicyPutV1 {
                        schema_version: 1,
                        provider_id: ProviderIdV1::new("claude").unwrap(),
                        expected_revision: 0,
                        idempotency_key: "group-claude-source".into(),
                        enabled: true,
                        accounts: Vec::new(),
                        continue_after_reset: false,
                        groups: vec![ProviderRecoveryGroupV1 {
                            name: "Client X".into(),
                            accounts: vec![source_ref.clone(), "claude-backup".into()],
                        }],
                        go_on_with: None,
                        terminals_go_on_with: None,
                    },
                    10,
                )
                .await
                .unwrap();
        } else {
            let codex_ref = fixture
                .codex_login
                .reference_id()
                .expect("codex reference")
                .to_owned();
            state
                .store
                .put_provider_recovery_policy(
                    &ProviderRecoveryPolicyPutV1 {
                        schema_version: 1,
                        provider_id: ProviderIdV1::new("codex").unwrap(),
                        expected_revision: 0,
                        idempotency_key: "group-codex-target".into(),
                        enabled: true,
                        accounts: Vec::new(),
                        continue_after_reset: false,
                        groups: vec![ProviderRecoveryGroupV1 {
                            name: "Codex isolated".into(),
                            accounts: vec![codex_ref, "codex-backup".into()],
                        }],
                        go_on_with: None,
                        terminals_go_on_with: None,
                    },
                    10,
                )
                .await
                .unwrap();
        }
        let error = agent_runtime_transition_apply::apply(
            state,
            "move-refused-group",
            go_on_with_codex(&fixture.codex_login),
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.code, "agent_runtime_transition_request_invalid",
            "{case}"
        );
        let target_name = fixture.codex_login.reference_id().unwrap();
        assert_eq!(
            error.message,
            format!("{target_name} isn't in a group with {source_ref}."),
            "{case}"
        );
        assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0, "{case}");
        assert!(fixture.codex.opens.lock().unwrap().is_empty(), "{case}");
        assert_eq!(selected_provider(state).await, "claude", "{case}");
    }
}

/// A cross-provider move from a login signed in to the same provider account
/// as a grouped account (including `default`) is refused as `OutsideGroup`,
/// while a login whose provider account cannot be known does not count as
/// inside the group (#4643).
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_move_to_another_provider_matches_group_by_provider_account_and_skips_unknown() {
    use dure_app::{ProviderRecoveryGroupV1, ProviderRecoveryPolicyPutV1, ProviderRecoveryStore};

    for (case, default_account_uuid, expect_refused) in [
        (
            "same provider account as grouped account",
            Some("acct-shared-a"),
            true,
        ),
        (
            "unknown provider account does not count as in group",
            None,
            false,
        ),
    ] {
        let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        let state = &fixture.state;
        let claude_provider = ProviderIdV1::new("claude").unwrap();
        // Register a grouped Claude profile folder signed in to `acct-shared-a`.
        let grouped_dir = fixture.root.path().join("accounts/claude-grouped");
        dure_private_files::create_private_directory(&grouped_dir).unwrap();
        fs::write(
            grouped_dir.join(".claude.json"),
            json!({ "oauthAccount": {
                "accountUuid": "acct-shared-a",
                "organizationUuid": "user-claude",
                "organizationType": "claude_max",
            }})
            .to_string(),
        )
        .unwrap();
        state
            .credential_profiles
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "claude".into(),
                reference_id: "claude-grouped".into(),
                profile_directory_name: "claude-grouped".into(),
            })
            .await
            .unwrap();
        let mut default_oauth = serde_json::Map::new();
        if let Some(uuid) = default_account_uuid {
            default_oauth.insert("accountUuid".into(), json!(uuid));
        }
        default_oauth.insert("organizationUuid".into(), json!("user-claude"));
        default_oauth.insert("organizationType".into(), json!("claude_max"));
        fs::write(
            fixture.root.path().join(".claude.json"),
            json!({ "oauthAccount": default_oauth }).to_string(),
        )
        .unwrap();
        // Move the Claude agent onto Claude's `default` login before grouping.
        agent_runtime_transition_apply::apply(
            state,
            "move-to-claude-default",
            AgentRuntimeTransitionApplyBodyV1 {
                target_provider_id: None,
                ..go_on_with_codex(&AgentExecutionProfileV1::ProviderDefault)
            },
        )
        .await
        .unwrap();
        state
            .store
            .put_provider_recovery_policy(
                &ProviderRecoveryPolicyPutV1 {
                    schema_version: 1,
                    provider_id: claude_provider,
                    expected_revision: 0,
                    idempotency_key: "group-claude-provider-account".into(),
                    enabled: true,
                    accounts: Vec::new(),
                    continue_after_reset: false,
                    groups: vec![ProviderRecoveryGroupV1 {
                        name: "Client X".into(),
                        accounts: vec!["claude-grouped".into(), "claude-backup".into()],
                    }],
                    go_on_with: None,
                    terminals_go_on_with: None,
                },
                10,
            )
            .await
            .unwrap();

        let mut move_body = go_on_with_codex(&fixture.codex_login);
        move_body.expected_source_revision = Some(2);
        let result =
            agent_runtime_transition_apply::apply(state, "move-provider-account-group", move_body)
                .await;
        if expect_refused {
            let error = result.unwrap_err();
            let target_name = fixture.codex_login.reference_id().unwrap();
            assert_eq!(
                error.code, "agent_runtime_transition_request_invalid",
                "{case}"
            );
            assert_eq!(
                error.message,
                format!("{target_name} isn't in a group with default."),
                "{case}"
            );
            assert_eq!(selected_provider(state).await, "claude", "{case}");
        } else {
            result.expect(case);
            assert_eq!(selected_provider(state).await, "codex", "{case}");
        }
    }
}

/// If the recovery policy or registered accounts cannot be read, a move to
/// another provider must refuse with a retryable error rather than assuming
/// no groups exist and letting two personal logins cross a group boundary
/// (#4643).
#[tokio::test]
async fn a_move_to_another_provider_refuses_when_policy_or_accounts_cannot_be_read() {
    for (case, drop_sql) in [
        ("unreadable policy", "DROP TABLE provider_recovery_policies"),
        (
            "unreadable accounts",
            "DROP TABLE provider_credential_profiles",
        ),
    ] {
        let fixture = fixture(personal("user-claude"), personal("user-codex")).await;
        let state = &fixture.state;
        let options =
            sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path());
        let mut conn = <sqlx::SqliteConnection as sqlx::Connection>::connect_with(&options)
            .await
            .unwrap();
        // Disable foreign-key checks so dropping provider_credential_profiles
        // succeeds even when child tables reference it.
        sqlx::query("PRAGMA foreign_keys = OFF")
            .execute(&mut conn)
            .await
            .unwrap();
        sqlx::query(drop_sql).execute(&mut conn).await.unwrap();
        sqlx::Connection::close(conn).await.unwrap();

        let error = agent_runtime_transition_apply::apply(
            state,
            "move-refused-unreadable",
            go_on_with_codex(&fixture.codex_login),
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.disposition,
            BackendFailureDispositionV1::RetrySame,
            "{case}"
        );
        assert!(
            error.message.contains("Nothing was stopped or changed."),
            "{case}: unexpected message: {}",
            error.message
        );
        assert_eq!(fixture.claude.stops.load(Ordering::SeqCst), 0, "{case}");
        assert!(fixture.codex.opens.lock().unwrap().is_empty(), "{case}");
        assert_eq!(selected_provider(state).await, "claude", "{case}");
    }
}
