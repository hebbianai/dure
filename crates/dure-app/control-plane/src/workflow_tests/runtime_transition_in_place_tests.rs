//! A Chat that takes a pick of its model and effort with its next turn keeps
//! running through it (#2718).

use std::sync::Mutex;

use crate::hmux_session_inspection::AgentActivityEvidence;
use crate::provider_turn_settings::ProviderTurnSettings;

use super::*;

/// A live Codex Chat runtime that takes turn settings when `takes`, and
/// reports `activity`. It counts every stop and replacement it is asked for.
struct TurnSettingsRuntime {
    takes: bool,
    activity: Option<AgentActivityEvidence>,
    taken: Mutex<Vec<ProviderTurnSettings>>,
    stops: AtomicUsize,
    opens: AtomicUsize,
}

impl structured_provider_runtime::StructuredProviderRuntime for TurnSettingsRuntime {
    fn open(
        &self,
        _request: structured_provider_runtime::StructuredProviderOpenRequestV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'_, AgentInteractionBindingV1>
    {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn attach_existing<'a>(
        &'a self,
        _selection: &'a AgentRuntimeSelectionV1,
        binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        Box::pin(async move { Ok(binding.clone()) })
    }

    fn open_replacement<'a>(
        &'a self,
        _request: structured_provider_runtime::StructuredProviderOpenRequestV1,
        _transition: &'a dure_app::AgentRuntimeTransitionRecordV1,
        _provider_state_environment: hmux_client::ProviderStateEnvironment,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, AgentInteractionBindingV1>
    {
        self.opens.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_replacement_source<'a>(
        &'a self,
        _transition: &'a dure_app::AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, ()> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }

    fn source_activity<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<
        'a,
        Option<AgentActivityEvidence>,
    > {
        let activity = self.activity;
        Box::pin(async move { Ok(activity) })
    }

    fn takes_turn_settings<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, bool> {
        let takes = self.takes;
        Box::pin(async move { Ok(takes) })
    }

    fn take_turn_settings<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        settings: &'a ProviderTurnSettings,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<'a, bool> {
        self.taken.lock().unwrap().push(settings.clone());
        let takes = self.takes;
        Box::pin(async move { Ok(takes) })
    }

    fn retire_replacement_source<'a>(
        &'a self,
        _transition: &'a dure_app::AgentRuntimeTransitionRecordV1,
    ) -> structured_provider_runtime::StructuredProviderRuntimeFuture<
        'a,
        dure_app::AgentRuntimeReplacementAuthorityV1,
    > {
        Box::pin(async { Err(CountingStructuredRuntime::unavailable()) })
    }

    fn stop_current<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> structured_provider_runtime::StructuredStopFuture<'a> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(structured_provider_runtime::StructuredStop::fixture()) })
    }
}

/// A Codex Chat agent on `model`, run by a runtime that takes turn settings
/// when `takes` and reports `activity`.
async fn codex_chat(
    model: Option<&str>,
    takes: bool,
    activity: Option<AgentActivityEvidence>,
) -> (
    TempDir,
    ServiceState,
    AgentIdV1,
    AgentInteractionBindingV1,
    Arc<TurnSettingsRuntime>,
) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    state.agent_providers =
        Arc::new(provider_extension::test_codex_structured_agent_provider_registry());
    let agent_id = AgentIdV1::new("codex-chat-agent").unwrap();
    let provider_id = ProviderIdV1::new("codex").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider_id.clone(),
            display_name: "Codex Chat".into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    let (_, binding) = initialize_structured_source_on_model(
        &state,
        agent_id.clone(),
        provider_id.clone(),
        Some("conversation-retained"),
        model,
    )
    .await;
    let runtime = Arc::new(TurnSettingsRuntime {
        takes,
        activity,
        taken: Mutex::new(Vec::new()),
        stops: AtomicUsize::new(0),
        opens: AtomicUsize::new(0),
    });
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes.register(provider_id, runtime.clone()).unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    (root, state, agent_id, binding, runtime)
}

fn pick(
    agent_id: &AgentIdV1,
    model: Option<&str>,
    effort: Option<&str>,
    permission_mode: Option<ProviderPermissionModeV1>,
) -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
    agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: None,
        target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: model.map(|model| dure_app::AgentSpawnModelSelectionV1::parse(model).unwrap()),
            effort: effort
                .map(|effort| dure_app::AgentSpawnEffortSelectionV1::parse(effort).unwrap()),
            permission_mode,
        }),
        target_provider_id: None,
    }
}

fn turn_running() -> Option<AgentActivityEvidence> {
    Some(AgentActivityEvidence {
        working: true,
        ..Default::default()
    })
}

#[tokio::test]
async fn agent_conversation_only_sends_selection_on_an_opted_in_read() {
    let (_root, mut state, _, binding, _runtime) = codex_chat(None, true, None).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let body = json!({
        "schemaVersion": 1, "interactionSessionId": binding.interaction_session_id,
        "direction": "tail", "limit": 60,
    });
    let opening = child_result_delivery_tests::subscribe_over_test_connection(
        state.clone(),
        "agent_conversation.subscribe.v10",
        body.clone(),
    )
    .await;
    assert!(opening["result"]["read"]["page"].is_object(), "{opening}");
    assert!(opening["result"].get("selection").is_none());
    let mut capabilities = vec!["agent_conversation.read.v10"];
    for opted_in in [false, true] {
        if opted_in {
            capabilities.push("agent_conversation.read.selection.v1");
        }
        let request = test_request(
            &state,
            "agent_conversation.read",
            &capabilities,
            body.clone(),
        );
        let response = exchange_over_test_connection(state.clone(), &request).await;
        let answer: Value = serde_json::from_slice(&response).unwrap();
        assert!(answer["result"]["read"]["page"].is_object(), "{answer}");
        assert_eq!(answer["result"].get("selection").is_some(), opted_in);
    }
}

#[tokio::test]
async fn phone_hub_reads_the_selection_between_turns_and_at_rest_without_a_screen() {
    use agent_runtime_transition_apply::deferred::{HibernateBodyV1, hibernate};
    use dure_phone_hub::agent_chat::ChatBackend as _;

    let (_root, mut state, agent, binding, _runtime) = codex_chat(None, true, None).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let read = |hint| {
        let chats = crate::phone_hub::test_support::chat_backend(Arc::downgrade(&state));
        let body = json!({
            "schemaVersion": 1, "interactionSessionId": binding.interaction_session_id,
            "direction": "tail", "limit": 60,
        });
        tokio::task::spawn_blocking(move || {
            chats
                .request(
                    "local",
                    "agent_conversation.read",
                    body,
                    std::time::Duration::from_secs(5),
                    hint,
                    dure_phone_hub::permission::Asks::Reads,
                )
                .unwrap()
        })
    };
    let ordinary = read(None).await.unwrap();
    assert!(ordinary.get("selection").is_none());
    let read = || read(Some(dure_phone_hub::agent_chat::ChatHint::Selection));
    let original = read().await.unwrap();
    agent_runtime_transition_apply::apply(
        &state,
        "pick",
        pick(&agent, Some("gpt-5.4"), Some("high"), None),
    )
    .await
    .unwrap();
    let guard = state.agent_operations.acquire(&agent).await;
    let picked = read().await.unwrap();
    drop(guard);
    hibernate(
        &state,
        "rest",
        HibernateBodyV1 {
            schema_version: 1,
            agent_id: agent,
            expected_source_revision: 2,
            wake_after_stop: false,
            scheduled_work_holds: false,
            stop_background_work: false,
            stop_processes: Vec::new(),
            ended_conversation: None,
            expected_idle: None,
        },
    )
    .await
    .unwrap();
    let resting = read().await.unwrap();
    let expected = |model: Option<&str>| {
        json!({
            "authority": {"interactionProfile":"structured_protocol", "binding": binding},
            "model": model,
        })
    };
    assert_eq!(original["selection"], expected(None));
    assert_eq!(picked["selection"], expected(Some("gpt-5.4")));
    assert_eq!(resting["selection"], expected(Some("gpt-5.4")));
}

#[tokio::test]
async fn a_codex_chat_takes_a_pick_of_its_model_and_effort_without_a_restart() {
    let (_root, state, agent_id, binding, runtime) = codex_chat(None, true, None).await;

    let receipt = agent_runtime_transition_apply::apply(
        &state,
        "pick-model-effort",
        pick(&agent_id, Some("gpt-5.4"), Some("high"), None),
    )
    .await
    .unwrap();

    let receipt = serde_json::to_value(receipt).unwrap();
    assert_eq!(receipt["selectionRevision"], 2, "{receipt}");
    assert_eq!(receipt["model"], "gpt-5.4");
    assert_eq!(receipt["effort"], "high");
    assert_eq!(
        receipt["authority"]["binding"],
        serde_json::to_value(&binding).unwrap(),
        "the same runtime runs the pick"
    );
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
    let taken = runtime.taken.lock().unwrap().clone();
    assert_eq!(taken.len(), 1);
    assert_eq!(
        taken[0].model.as_ref().map(|model| model.as_str()),
        Some("gpt-5.4")
    );
    assert_eq!(
        taken[0].effort.as_ref().map(|effort| effort.as_str()),
        Some("high")
    );
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selection.revision, 2);
    assert!(
        state
            .store
            .active_agent_runtime_transition(&agent_id)
            .await
            .unwrap()
            .is_none()
    );

    let replayed = agent_runtime_transition_apply::apply(
        &state,
        "pick-model-effort",
        pick(&agent_id, Some("gpt-5.4"), Some("high"), None),
    )
    .await
    .unwrap();
    assert_eq!(serde_json::to_value(replayed).unwrap(), receipt);
    assert_eq!(
        runtime.taken.lock().unwrap().len(),
        1,
        "a replay takes nothing again"
    );
}

#[tokio::test]
async fn a_pick_during_a_turn_is_taken_for_the_turn_after_it() {
    let (_root, state, agent_id, _binding, runtime) =
        codex_chat(Some("gpt-5.5"), true, turn_running()).await;

    agent_runtime_transition_apply::apply(
        &state,
        "pick-during-turn",
        pick(&agent_id, Some("gpt-5.4"), None, None),
    )
    .await
    .unwrap();

    assert_eq!(runtime.taken.lock().unwrap().len(), 1);
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
}

/// A request that asks to wait for the Chat's rest (#3902) needs no wait
/// where the Chat takes the pick in place: it is answered at once, and
/// nothing is kept.
#[tokio::test]
async fn a_pick_that_asks_to_wait_is_taken_in_place_at_once() {
    use dure_app::AgentRuntimeAtRestStore;

    let (_root, mut state, agent_id, binding, runtime) =
        codex_chat(Some("gpt-5.5"), true, turn_running()).await;
    make_fixture_mutation_authority(&mut state);
    let mut request = orchestration_backend_request(&state, "pick-at-rest", "", Value::Null);
    request.operation = "agent_runtime.transition".into();
    request.expected.required_capabilities.clear();
    request.body = serde_json::to_value(pick(&agent_id, Some("gpt-5.4"), None, None)).unwrap();
    request.body["atRest"] = json!({});

    let answer = dispatch(&state, &request).await.unwrap();

    assert_eq!(answer["receipt"]["model"], "gpt-5.4", "{answer}");
    assert_eq!(
        answer["receipt"]["authority"]["binding"],
        serde_json::to_value(&binding).unwrap(),
        "the same runtime runs the pick"
    );
    assert!(answer.get("atRest").is_none(), "{answer}");
    assert_eq!(runtime.taken.lock().unwrap().len(), 1);
    assert_eq!(runtime.stops.load(Ordering::SeqCst), 0);
    assert_eq!(
        state
            .store
            .agent_runtime_at_rest_row(&agent_id)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn auto_a_permission_or_a_runtime_that_cant_take_it_restarts_as_before() {
    for (case, model, permission, takes) in [
        ("auto", None, None, true),
        (
            "permission",
            Some("gpt-5.5"),
            Some(ProviderPermissionModeV1::AutoEdit),
            true,
        ),
        ("runtime", Some("gpt-5.4"), None, false),
    ] {
        let (_root, state, agent_id, _binding, runtime) =
            codex_chat(Some("gpt-5.5"), takes, turn_running()).await;

        let error = agent_runtime_transition_apply::apply(
            &state,
            &format!("restart-{case}"),
            pick(&agent_id, model, None, permission),
        )
        .await
        .unwrap_err();

        assert_eq!(error.code, "agent_runtime_source_busy", "{case}: {error:?}");
        assert!(runtime.taken.lock().unwrap().is_empty(), "{case}");
        assert_eq!(runtime.stops.load(Ordering::SeqCst), 0, "{case}");
    }
}
