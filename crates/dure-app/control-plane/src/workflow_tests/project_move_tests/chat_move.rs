//! A terminal Agent's move into Chat waits for its rest in the row that keeps
//! a change of its account, model or effort (#3902). These read what a
//! request is answered, what the row keeps and what the reader asks for at
//! rest, against the fake Host. The real Host carries the move out in
//! `native_at_rest_tests`.

use super::*;
use crate::agent_runtime_transition_apply::{Look, try_at_rest_locked};
use dure_app::{
    AgentRuntimeAtRestChangeV1, AgentRuntimeAtRestEndKindV1, AgentRuntimeAtRestRowV1,
    AgentRuntimeAtRestStore,
};

const MODEL: &str = "gpt-6-astra";

fn agent() -> AgentIdV1 {
    AgentIdV1::new("coordinator-1").unwrap()
}

/// A terminal Agent in the middle of a turn.
async fn working_terminal() -> (TempDir, TempDir, ServiceState, FakeLauncher) {
    let (root, destination, mut state, launcher) = setup(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    source_busy::write_restart_inspection(
        &mut state,
        "codex",
        json!({"activity": "working"}),
        false,
        None,
    );
    (root, destination, state, launcher)
}

/// Its provider can run it as a Chat too.
fn offer_chat(state: &mut ServiceState, root: &TempDir) {
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            ProviderIdV1::new("codex").unwrap(),
            Arc::new(CountingStructuredRuntime {
                supports_new_sessions: true,
                attach_count: Arc::new(AtomicUsize::new(0)),
                attach_error: None,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "codex",
        root.path().join("codex-fixture").to_str().unwrap(),
        true,
    ));
}

/// What a person asks of the Agent on the account it runs on: to be `to`,
/// on `model` when they picked one.
fn asked(
    to: AgentInteractionProfileV1,
    model: Option<&str>,
) -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
    agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent(),
        target_interaction_profile: to,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: None,
        target_launch_selection: model.map(|model| dure_app::AgentRuntimeLaunchSelectionV1 {
            model: Some(dure_app::AgentSpawnModelSelectionV1::parse(model).unwrap()),
            effort: None,
            permission_mode: None,
        }),
        target_provider_id: None,
    }
}

/// The request as a client sends it: with `atRest` when it asks to wait,
/// built on the waiting change `replaces` names.
async fn request(
    state: &ServiceState,
    attempt: &str,
    body: &agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1,
    at_rest: Option<Value>,
) -> Result<Value, BackendDispatchError> {
    let mut request = orchestration_backend_request(state, attempt, "", Value::Null);
    request.operation = "agent_runtime.transition".into();
    request.expected.required_capabilities.clear();
    request.body = serde_json::to_value(body).unwrap();
    if let Some(at_rest) = at_rest {
        request.body["atRest"] = at_rest;
    }
    dispatch(state, &request).await
}

async fn held(state: &ServiceState) -> Option<AgentRuntimeAtRestChangeV1> {
    state
        .store
        .agent_runtime_at_rest_row(&agent())
        .await
        .unwrap()
        .and_then(AgentRuntimeAtRestRowV1::into_change)
}

async fn projection(state: &ServiceState) -> Value {
    serde_json::to_value(
        agent_runtime_transition_apply::inspect_projection(
            state,
            agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
                schema_version: 1,
                agent_id: agent(),
            },
        )
        .await
        .unwrap(),
    )
    .unwrap()
}

/// One row holds everything: a move into Chat asked for while a model change
/// waits replaces that row and carries both, and the other way round. A
/// request that names the terminal again takes the move back.
#[tokio::test]
async fn a_busy_terminal_agent_keeps_its_move_into_chat_with_what_else_was_chosen() {
    use AgentInteractionProfileV1::{NativeCli, StructuredProtocol};
    let moves = json!({"interactionProfile": "structured_protocol"});
    let picks = json!({"model": {"id": MODEL}});
    for (label, first, choice) in [
        ("the move first", asked(StructuredProtocol, None), &moves),
        ("the model first", asked(NativeCli, Some(MODEL)), &picks),
    ] {
        let (root, _destination, mut state, launcher) = working_terminal().await;
        offer_chat(&mut state, &root);

        let waits = request(&state, "first", &first, Some(json!({})))
            .await
            .unwrap_or_else(|error| panic!("{label}: {error:?}"));
        assert_eq!(waits["reasonCode"], "agent_working", "{label}: {waits}");
        assert!(waits.get("receipt").is_none(), "{label}: {waits}");
        assert_eq!(waits["atRest"]["choice"], *choice, "{label}: {waits}");

        let both = request(
            &state,
            "both",
            &asked(StructuredProtocol, Some(MODEL)),
            Some(json!({"replaces": waits["atRest"]["changeId"]})),
        )
        .await
        .unwrap_or_else(|error| panic!("{label}: {error:?}"));
        assert_eq!(
            both["atRest"]["choice"],
            json!({"model": {"id": MODEL}, "interactionProfile": "structured_protocol"}),
            "{label}: {both}"
        );
        assert_eq!(
            projection(&state).await["atRest"],
            both["atRest"],
            "{label}"
        );
        let kept = held(&state).await.unwrap();
        assert_eq!(
            kept.choice.interaction_profile,
            Some(StructuredProtocol),
            "{label}"
        );
        assert_eq!(
            kept.choice
                .model
                .and_then(|pick| pick.id)
                .as_ref()
                .map(dure_app::AgentSpawnModelSelectionV1::as_str),
            Some(MODEL),
            "{label}"
        );

        // The model alone again: the move is no longer asked for.
        let stays = request(
            &state,
            "stays",
            &asked(NativeCli, Some(MODEL)),
            Some(json!({"replaces": both["atRest"]["changeId"]})),
        )
        .await
        .unwrap_or_else(|error| panic!("{label}: {error:?}"));
        assert_eq!(stays["atRest"]["choice"], picks, "{label}: {stays}");
        assert_eq!(
            held(&state).await.unwrap().choice.interaction_profile,
            None,
            "{label}"
        );

        // Nothing was stopped or started, and the Agent is what it was.
        assert!(launcher.requests().is_empty(), "{label}");
        assert_eq!(
            state
                .store
                .active_agent_runtime_transition(&agent())
                .await
                .unwrap(),
            None,
            "{label}"
        );
        let selection = state
            .store
            .agent_runtime_selection(&agent())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (selection.interaction_profile, selection.revision),
            (NativeCli, 1),
            "{label}"
        );
    }
}

/// At rest the reader asks for the move as its person did: into Chat, on the
/// model they picked, naming no permission mode of its own. The fake Host
/// stops nothing, so the request goes no further than its journal.
#[tokio::test]
async fn at_rest_the_kept_move_is_asked_for_as_its_person_chose_it() {
    let (root, _destination, mut state, _launcher) = working_terminal().await;
    offer_chat(&mut state, &root);
    let waits = request(
        &state,
        "move",
        &asked(AgentInteractionProfileV1::StructuredProtocol, Some(MODEL)),
        Some(json!({})),
    )
    .await
    .unwrap();
    source_busy::write_restart_inspection(&mut state, "codex", json!({}), false, None);

    {
        let _agent_guard = state.agent_operations.acquire(&agent()).await;
        try_at_rest_locked(&state, &agent(), Look::AtRest).await;
    }

    let tried = state
        .store
        .active_agent_runtime_transition(&agent())
        .await
        .unwrap()
        .expect("the reader admits the move once its Agent rests");
    let intent = &tried.intent;
    assert_eq!(
        intent.target_interaction_profile,
        AgentInteractionProfileV1::StructuredProtocol
    );
    assert_eq!(
        intent.source.interaction_profile,
        AgentInteractionProfileV1::NativeCli
    );
    assert_eq!(
        intent.target_execution_profile,
        intent.source.execution_profile
    );
    assert!(
        intent
            .target_launch_selection
            .as_ref()
            .is_none_or(|launch| launch.permission_mode.is_none())
    );
    assert_eq!(
        intent
            .effective_launch_selection()
            .model
            .as_ref()
            .map(dure_app::AgentSpawnModelSelectionV1::as_str),
        Some(MODEL)
    );
    assert_eq!(
        intent.source_stop_policy,
        dure_app::AgentRuntimeSourceStopPolicyV1::Preserve
    );
    let mark = tried
        .ends_at_rest
        .as_ref()
        .expect("the try names its change");
    assert_eq!(mark.kind, AgentRuntimeAtRestEndKindV1::Applies);
    assert_eq!(
        mark.change_id.as_deref(),
        waits["atRest"]["changeId"].as_str()
    );
}

/// The person must not read "when it rests" for a move that could never
/// happen: a provider that runs no Chat refuses it now. A request that also
/// widens the permission mode, or one without the field, is answered busy
/// as before, and nothing is kept for it.
#[tokio::test]
async fn a_move_into_chat_that_cannot_happen_or_asks_for_more_does_not_wait() {
    use AgentInteractionProfileV1::StructuredProtocol;
    let (root, _destination, mut state, launcher) = working_terminal().await;

    let no_chat = request(
        &state,
        "no-chat",
        &asked(StructuredProtocol, None),
        Some(json!({})),
    )
    .await
    .unwrap_err();
    assert_eq!(
        no_chat.code, "agent_runtime_structured_profile_unavailable",
        "{no_chat:?}"
    );
    assert_eq!(held(&state).await, None);

    offer_chat(&mut state, &root);
    // A wider permission mode never waits, with the move or without it.
    let mut wider = asked(StructuredProtocol, None);
    wider.target_launch_selection = Some(dure_app::AgentRuntimeLaunchSelectionV1 {
        model: None,
        effort: None,
        permission_mode: Some(ProviderPermissionModeV1::SkipPermissions),
    });
    for (label, body, at_rest) in [
        ("wider-mode", &wider, Some(json!({}))),
        ("no-wait-asked", &asked(StructuredProtocol, None), None),
    ] {
        let refused = request(&state, label, body, at_rest).await.unwrap_err();
        assert_eq!(
            refused.code, "agent_runtime_source_busy",
            "{label}: {refused:?}"
        );
        assert_eq!(held(&state).await, None, "{label}");
    }
    assert!(launcher.requests().is_empty());
}
