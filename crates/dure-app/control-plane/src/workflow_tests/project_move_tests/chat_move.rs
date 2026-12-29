//! A terminal Agent's move into Chat waits for its rest in the row that keeps
//! a change of its account, model or effort (#3902). These read what a
//! request is answered, what the row keeps and what the reader asks for at
//! rest, against the fake Host. Prompts the Agent scheduled for later hold
//! the move, and only the move: what else the row holds goes ahead in the
//! terminal, and the row then holds the move alone. Where the Host can't
//! show them, the records of a Claude conversation name them. The real Host
//! carries the move out in `native_at_rest_chat_tests`.

use super::*;
use crate::agent_runtime_transition_apply::{Look, Tried, try_at_rest_locked};
use dure_app::{
    AgentRuntimeAtRestChangeV1, AgentRuntimeAtRestChoiceV1, AgentRuntimeAtRestEndKindV1,
    AgentRuntimeAtRestRowV1, AgentRuntimeAtRestStore, AgentTurnFailureReasonV1,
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

/// Its `provider` can run it as a Chat too.
fn offer_chat(state: &mut ServiceState, root: &TempDir, provider: &str) {
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(
            ProviderIdV1::new(provider).unwrap(),
            Arc::new(CountingStructuredRuntime {
                supports_new_sessions: true,
                attach_count: Arc::new(AtomicUsize::new(0)),
                attach_error: None,
            }),
        )
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        provider,
        root.path().join("codex-fixture").to_str().unwrap(),
        true,
    ));
}

/// A terminal Agent of `provider` that can run as a Chat too, as its Host
/// shows it: at rest but for what `shown` says.
async fn terminal_that_can_chat(
    provider: &'static str,
    shown: Value,
) -> (TempDir, TempDir, ServiceState, FakeLauncher) {
    let (root, destination, mut state, launcher) = setup_provider(Vec::new(), provider).await;
    make_fixture_mutation_authority(&mut state);
    source_busy::write_restart_inspection(&mut state, provider, shown, false, None);
    offer_chat(&mut state, &root, provider);
    (root, destination, state, launcher)
}

/// What a Host reports once the provider's turn settled on `reason`.
fn settled_on(reason: &str) -> Value {
    json!({"attention": "error", "attention_id": "error-1", "turn_failure": reason})
}

/// The fake Host shows the terminal session the Agent runs in since its last
/// change committed, on the same conversation: at rest but for what `shown`
/// says.
async fn show_its_terminal(state: &ServiceState, shown: Value) {
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent())
        .await
        .unwrap()
        .unwrap();
    let provider = selection(state).await.provider_id;
    let extended = |mut value: Value, with: Value| {
        value
            .as_object_mut()
            .unwrap()
            .extend(with.as_object().unwrap().clone());
        value
    };
    let session = json!({"session_id": authority.binding.session_id,
        "workspace_id": authority.runtime_workspace_id,
        "runner_principal": authority.runner_principal,
        "runner_instance": authority.runner_instance, "channel_epoch": authority.channel_epoch,
        "host_instance_id": authority.host_instance_id,
        "terminal_epoch": authority.terminal_epoch, "provider_id": provider.as_str()});
    let runtime = extended(
        json!({"terminal_epoch": authority.terminal_epoch, "revision": "1",
            "observed_through_output_seq": "0", "lifecycle": "running", "activity": "waiting",
            "attention": "none", "attention_id": null, "source": "provider_event",
            "turn_completed_count": "1"}),
        shown,
    );
    let identity = extended(
        session.clone(),
        json!({"revision": "1", "observed_through_output_seq": "0",
            "conversation_id": CONVERSATION, "source": "provider_event"}),
    );
    let shown = extended(
        session,
        json!({"schema_version": 1, "session_class": "managed", "lifecycle": "ready",
            "health": "healthy", "output_seq": "0", "created_unix_ms": "1",
            "capabilities": [hmux_session_protocol::MANAGED_PROVIDER_SCHEDULED_WORK_STOP_CAPABILITY,
                hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY],
            "controllerInputPending": false, "agentRuntimeState": runtime,
            "providerConversationIdentity": identity}),
    );
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", authority.binding.session_id)),
        shown.to_string(),
    )
    .unwrap();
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

/// The provider's own login instead of the account the Agent runs on, as
/// `to`.
fn on_its_own_login(
    to: AgentInteractionProfileV1,
) -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
    agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        target_execution_profile: Some(AgentExecutionProfileV1::ProviderDefault),
        ..asked(to, None)
    }
}

/// What the loop does once a Host reading shows the Agent at rest.
async fn look(state: &ServiceState) -> Tried {
    let _agent_guard = state.agent_operations.acquire(&agent()).await;
    try_at_rest_locked(state, &agent(), Look::AtRest).await
}

async fn selection(state: &ServiceState) -> AgentRuntimeSelectionV1 {
    state
        .store
        .agent_runtime_selection(&agent())
        .await
        .unwrap()
        .unwrap()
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

/// What holds a waiting change is a reading of its session now (#2961):
/// prompts scheduled for later hold a move into Chat and no other change, and
/// a session that ended holds nothing, nor does asking start it again.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn what_holds_a_terminal_agents_change_is_read_from_its_session() {
    use AgentInteractionProfileV1::{NativeCli, StructuredProtocol};
    async fn reason(state: &ServiceState) -> Value {
        let mut request = orchestration_backend_request(state, "read", "", Value::Null);
        request.operation = "agent_runtime.at_rest.inspect".into();
        request.expected.required_capabilities.clear();
        request.body = json!({"schemaVersion": 1, "agentId": "coordinator-1"});
        dispatch(state, &request).await.unwrap()["reasonCode"].clone()
    }
    for (label, change, scheduled) in [
        ("a model", asked(NativeCli, Some(MODEL)), Value::Null),
        (
            "a move into Chat",
            asked(StructuredProtocol, None),
            json!("agent_background_work"),
        ),
    ] {
        let (root, _destination, mut state, launcher) = working_terminal().await;
        offer_chat(&mut state, &root, "codex");
        request(&state, "waits", &change, Some(json!({})))
            .await
            .unwrap_or_else(|error| panic!("{label}: {error:?}"));
        let kept = held(&state).await;
        assert_eq!(reason(&state).await, "agent_working", "{label}");

        for (shown, holds) in [
            (
                json!({"activity": "working", "background_work": true}),
                json!("agent_background_work"),
            ),
            (
                json!({"activity": "working", "background_work": true, "scheduled_only": true}),
                scheduled,
            ),
            (json!({}), Value::Null),
            (json!({"lifecycle": "exited"}), Value::Null),
        ] {
            show_its_terminal(&state, shown.clone()).await;
            assert_eq!(reason(&state).await, holds, "{label}: {shown}");
        }
        // Text that was not sent holds either change beside those prompts.
        show_its_terminal(
            &state,
            json!({"activity": "working", "background_work": true, "scheduled_only": true}),
        )
        .await;
        for session in fs::read_dir(&state.hmux_identity.discovery_root).unwrap() {
            let path = session.unwrap().path();
            if !path.is_file() {
                continue;
            }
            let Ok(mut shown) = serde_json::from_slice::<Value>(&fs::read(&path).unwrap()) else {
                continue;
            };
            if shown.get("controllerInputPending").is_some() {
                shown["controllerInputPending"] = json!(true);
                fs::write(&path, shown.to_string()).unwrap();
            }
        }
        assert_eq!(reason(&state).await, "controller_input_pending", "{label}");
        assert!(launcher.requests().is_empty(), "{label}");
        assert_eq!(held(&state).await, kept, "{label}");
    }
}

/// One row holds everything: a move into Chat asked for while a model change
/// waits replaces that row and carries both, and the other way round. A
/// request that names the terminal again takes the move back.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_busy_terminal_agent_keeps_its_move_into_chat_with_what_else_was_chosen() {
    use AgentInteractionProfileV1::{NativeCli, StructuredProtocol};
    let moves = json!({"interactionProfile": "structured_protocol"});
    let picks = json!({"model": {"id": MODEL}});
    for (label, first, choice) in [
        ("the move first", asked(StructuredProtocol, None), &moves),
        ("the model first", asked(NativeCli, Some(MODEL)), &picks),
    ] {
        let (root, _destination, mut state, launcher) = working_terminal().await;
        offer_chat(&mut state, &root, "codex");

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
        let selection = selection(&state).await;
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
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn at_rest_the_kept_move_is_asked_for_as_its_person_chose_it() {
    let (root, _destination, mut state, _launcher) = working_terminal().await;
    offer_chat(&mut state, &root, "codex");
    let waits = request(
        &state,
        "move",
        &asked(AgentInteractionProfileV1::StructuredProtocol, Some(MODEL)),
        Some(json!({})),
    )
    .await
    .unwrap();
    source_busy::write_restart_inspection(&mut state, "codex", json!({}), false, None);

    look(&state).await;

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

    offer_chat(&mut state, &root, "codex");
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

/// The move a reader's try asks for under `change_id`: into Chat, from what
/// the Agent runs on now and on the same login.
fn assert_asks_for_the_move(
    tried: &AgentRuntimeTransitionRecordV1,
    change_id: &str,
    runs_on: &AgentRuntimeSelectionV1,
) {
    let intent = &tried.intent;
    assert_eq!(
        intent.target_interaction_profile,
        AgentInteractionProfileV1::StructuredProtocol
    );
    assert_eq!(
        (&intent.source.execution_profile, intent.source.revision),
        (&runs_on.execution_profile, runs_on.revision)
    );
    assert_eq!(intent.target_execution_profile, runs_on.execution_profile);
    assert_applies(tried, change_id);
}

/// The try's journal names the change that applies itself: it ends no work.
fn assert_applies(tried: &AgentRuntimeTransitionRecordV1, change_id: &str) {
    let mark = tried
        .ends_at_rest
        .as_ref()
        .expect("the try names its change");
    assert_eq!(
        (mark.kind, mark.change_id.as_deref()),
        (AgentRuntimeAtRestEndKindV1::Applies, Some(change_id))
    );
}

/// What else the change chose went ahead in the terminal and committed. The
/// row holds the move alone, with no cause: what was applied no longer
/// waits, so a change the backend makes later is not undone. Returns what
/// the Agent runs on, still in a terminal.
async fn assert_only_the_move_waits(
    state: &ServiceState,
    change_id: &str,
) -> AgentRuntimeSelectionV1 {
    use AgentInteractionProfileV1::{NativeCli, StructuredProtocol};
    let kept = held(state).await.expect("the move waits on");
    assert_eq!(
        (kept.change_id.as_str(), kept.cause.as_deref()),
        (change_id, None)
    );
    assert_eq!(
        kept.choice,
        AgentRuntimeAtRestChoiceV1 {
            interaction_profile: Some(StructuredProtocol),
            ..Default::default()
        }
    );
    assert_eq!(
        projection(state).await["atRest"]["choice"],
        json!({"interactionProfile": "structured_protocol"})
    );
    let runs_on = selection(state).await;
    assert_eq!(
        (runs_on.interaction_profile, runs_on.revision),
        (NativeCli, 2)
    );
    runs_on
}

/// A try while prompts are still scheduled has nothing else to change, so it
/// waits and asks for nothing: answered as unchanged, it would read as done
/// and take the move with it.
async fn assert_a_try_waits(state: &ServiceState, change_id: &str) {
    for _ in 0..2 {
        assert_eq!(look(state).await, Tried::Waits);
        assert_eq!(source_busy::active_switch(state).await, None);
        assert_eq!(
            held(state).await.map(|kept| (kept.change_id, kept.cause)),
            Some((change_id.to_owned(), None))
        );
    }
    assert_eq!(projection(state).await["atRest"]["changeId"], change_id);
    assert_eq!(selection(state).await.revision, 2);
}

/// Once the prompts are gone a try asks for the move, from what the Agent
/// runs on now.
async fn assert_the_move_is_made(
    state: &ServiceState,
    change_id: &str,
    runs_on: &AgentRuntimeSelectionV1,
) {
    look(state).await;
    let moved = source_busy::active_switch(state)
        .await
        .expect("the move is made once the prompts are gone");
    assert_asks_for_the_move(&moved, change_id, runs_on);
}

/// Prompts its Agent scheduled for later hold the move into Chat, and only
/// the move: a Chat is told nothing of them. The account chosen with it goes
/// ahead in the terminal, as it would without the move, so an Agent that
/// loops does not keep its old account for a day. The row stays for the
/// move.
#[tokio::test]
async fn scheduled_prompts_hold_the_move_and_the_account_goes_ahead_in_the_terminal() {
    use AgentInteractionProfileV1::{NativeCli, StructuredProtocol};
    let (_root, _destination, state, launcher) =
        terminal_that_can_chat("codex", source_busy::only_scheduled()).await;

    let waits = request(
        &state,
        "both",
        &on_its_own_login(StructuredProtocol),
        Some(json!({})),
    )
    .await
    .unwrap();
    // No refusal and no cause: the wait ends by itself.
    assert_eq!(waits["reasonCode"], "agent_background_work", "{waits}");
    assert!(waits.get("receipt").is_none(), "{waits}");
    assert_eq!(
        waits["atRest"]["choice"],
        json!({"account": {"id": null}, "interactionProfile": "structured_protocol"}),
        "{waits}"
    );
    assert!(waits["atRest"].get("cause").is_none(), "{waits}");
    let change_id = waits["atRest"]["changeId"].as_str().unwrap();

    // The account is asked for at once, in the terminal, whose first prompt
    // says what became of the scheduled ones.
    let admitted = source_busy::active_switch(&state)
        .await
        .expect("the account goes ahead");
    assert_eq!(admitted.intent.target_interaction_profile, NativeCli);
    assert_eq!(
        admitted.intent.target_execution_profile,
        AgentExecutionProfileV1::ProviderDefault
    );
    assert_eq!(admitted.intent.pending_scheduled_prompts, Some(Vec::new()));
    assert_applies(&admitted, change_id);
    assert_eq!(held(&state).await.unwrap().change_id, change_id);

    source_busy::commit_to_a_terminal(&state, &admitted).await;
    let runs_on = assert_only_the_move_waits(&state, change_id).await;
    assert_eq!(
        runs_on.execution_profile,
        AgentExecutionProfileV1::ProviderDefault
    );
    show_its_terminal(&state, source_busy::only_scheduled()).await;
    assert_a_try_waits(&state, change_id).await;
    show_its_terminal(&state, json!({})).await;
    assert_the_move_is_made(&state, change_id, &runs_on).await;
    assert!(launcher.requests().is_empty());
}

/// The same at its account's limit, where the Host says nothing of what the
/// turn left and the account change goes over everything: the records name
/// the prompt. Nothing holds the account, which goes at once in the
/// terminal and continues the turn there, and the move waits.
#[tokio::test]
async fn at_its_limit_the_account_goes_at_once_in_the_terminal_and_the_move_waits() {
    use AgentInteractionProfileV1::{NativeCli, StructuredProtocol};
    let (root, _destination, state, _launcher) =
        terminal_that_can_chat("claude", settled_on("usage_limit")).await;
    source_busy::record_cron_job(root.path(), "job-1");

    let waits = request(
        &state,
        "limit",
        &on_its_own_login(StructuredProtocol),
        Some(json!({})),
    )
    .await
    .unwrap();
    assert_eq!(waits["reasonCode"], "agent_background_work", "{waits}");
    assert_eq!(
        waits["atRest"]["choice"],
        json!({"account": {"id": null}, "interactionProfile": "structured_protocol"}),
        "{waits}"
    );
    let change_id = waits["atRest"]["changeId"].as_str().unwrap();

    let admitted = source_busy::active_switch(&state)
        .await
        .expect("nothing holds an account change at a limit");
    assert_eq!(admitted.intent.target_interaction_profile, NativeCli);
    assert!(admitted.intent.moves_account());
    assert_eq!(
        admitted.intent.continues_turn_stopped_by,
        Some(AgentTurnFailureReasonV1::UsageLimit)
    );
    assert_applies(&admitted, change_id);

    source_busy::commit_to_a_terminal(&state, &admitted).await;
    let runs_on = assert_only_the_move_waits(&state, change_id).await;
    assert_eq!(
        runs_on.execution_profile,
        AgentExecutionProfileV1::ProviderDefault
    );
    // The turn it continued there ended, and its Host shows the prompt.
    show_its_terminal(&state, source_busy::only_scheduled()).await;
    assert_a_try_waits(&state, change_id).await;
    source_busy::record_cron_delete(root.path(), "job-1");
    show_its_terminal(&state, json!({})).await;
    assert_the_move_is_made(&state, change_id, &runs_on).await;
}

/// Where its login's reading names the limit, not its Host, the Host still
/// shows the prompts scheduled for later. They hold the move there too, and
/// the account goes at once in the terminal, also over text that was typed
/// and not sent: at a limit that holds nothing.
#[tokio::test]
async fn at_a_limit_its_login_reads_the_host_holds_the_move_for_scheduled_prompts() {
    use AgentInteractionProfileV1::{NativeCli, StructuredProtocol};
    for unsent in [false, true] {
        let (_root, _destination, mut state, _launcher) =
            terminal_that_can_chat("claude", source_busy::only_scheduled()).await;
        let shown = source_busy::only_scheduled();
        source_busy::write_restart_inspection(&mut state, "claude", shown, unsent, None);
        source_busy::read_login(&state, &[("weekly", None, 100.0)]);

        let waits = request(
            &state,
            "limit-read",
            &on_its_own_login(StructuredProtocol),
            Some(json!({})),
        )
        .await
        .unwrap();
        assert_eq!(
            waits["reasonCode"], "agent_background_work",
            "unsent text {unsent}: {waits}"
        );
        let change_id = waits["atRest"]["changeId"].as_str().unwrap();

        let admitted = source_busy::active_switch(&state)
            .await
            .unwrap_or_else(|| panic!("unsent text {unsent}: the account goes ahead"));
        assert_eq!(admitted.intent.target_interaction_profile, NativeCli);
        assert!(admitted.intent.moves_account());
        assert_applies(&admitted, change_id);
        assert_eq!(
            held(&state).await.unwrap().choice.interaction_profile,
            Some(StructuredProtocol)
        );
    }
}

/// A turn that ended on an error tells its Host nothing of what it left, so
/// the session reads as at rest. The records say whether the conversation
/// scheduled a prompt for later or set itself a wakeup: the move alone waits
/// for either, and a try asks for nothing. **Apply now**, the same request
/// without the wait, goes into Chat as before.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn after_a_turn_that_ended_on_an_error_the_move_waits_for_what_the_records_schedule() {
    use AgentInteractionProfileV1::StructuredProtocol;
    type Record = fn(&std::path::Path);
    fn cron_job(root: &std::path::Path) {
        source_busy::record_cron_job(root, "job-1");
    }
    fn wakeup(root: &std::path::Path) {
        source_busy::record_wakeup(root, 12 * 60_000);
    }
    let cases: [(&str, Option<Record>); 3] = [
        ("a scheduled prompt", Some(cron_job as Record)),
        ("a wakeup", Some(wakeup as Record)),
        ("nothing scheduled", None),
    ];
    for (label, record) in cases {
        let (root, _destination, state, launcher) =
            terminal_that_can_chat("claude", settled_on("provider_error")).await;
        if let Some(record) = record {
            record(root.path());
        }
        let moves = asked(StructuredProtocol, None);
        let answered = request(&state, "move", &moves, Some(json!({}))).await;

        if record.is_none() {
            // Nothing is scheduled: the move is made, and nothing waits.
            let moved = source_busy::active_switch(&state)
                .await
                .unwrap_or_else(|| panic!("{label}: {answered:?}"));
            assert_eq!(
                moved.intent.target_interaction_profile, StructuredProtocol,
                "{label}"
            );
            assert_eq!(held(&state).await, None, "{label}");
            continue;
        }
        let waits = answered.unwrap_or_else(|error| panic!("{label}: {error:?}"));
        assert_eq!(
            waits["reasonCode"], "agent_background_work",
            "{label}: {waits}"
        );
        assert_eq!(
            waits["atRest"]["choice"],
            json!({"interactionProfile": "structured_protocol"}),
            "{label}: {waits}"
        );
        let change_id = waits["atRest"]["changeId"].as_str().unwrap();
        for _ in 0..2 {
            assert_eq!(source_busy::active_switch(&state).await, None, "{label}");
            assert_eq!(
                held(&state).await.map(|kept| (kept.change_id, kept.cause)),
                Some((change_id.to_owned(), None)),
                "{label}"
            );
            assert_eq!(look(&state).await, Tried::Waits, "{label}");
        }
        assert!(launcher.requests().is_empty(), "{label}");

        // Apply now: its person ends the scheduled prompts with the move.
        let _ = request(&state, "apply-now", &moves, None).await;
        let now = source_busy::active_switch(&state)
            .await
            .unwrap_or_else(|| panic!("{label}: apply now is admitted"));
        assert_eq!(
            now.intent.target_interaction_profile, StructuredProtocol,
            "{label}"
        );
        let mark = now.ends_at_rest.as_ref().expect("it ends the waiting move");
        assert_eq!(
            (mark.kind, mark.change_id.as_deref()),
            (AgentRuntimeAtRestEndKindV1::Immediate, Some(change_id)),
            "{label}"
        );
    }
}

/// The session a change starts for what it chose besides the move has just
/// resumed the conversation. Its Host shows it at rest, though Claude Code
/// brought the scheduled prompts back with it: the records still name them,
/// so the move waits on, and is made once they name none.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn the_records_hold_the_move_in_the_session_its_own_change_started() {
    use AgentInteractionProfileV1::{NativeCli, StructuredProtocol};
    let (root, _destination, state, launcher) =
        terminal_that_can_chat("claude", settled_on("provider_error")).await;
    source_busy::record_cron_job(root.path(), "job-1");

    let waits = request(
        &state,
        "both",
        &asked(StructuredProtocol, Some(MODEL)),
        Some(json!({})),
    )
    .await
    .unwrap();
    assert_eq!(waits["reasonCode"], "agent_background_work", "{waits}");
    assert_eq!(
        waits["atRest"]["choice"],
        json!({"model": {"id": MODEL}, "interactionProfile": "structured_protocol"}),
        "{waits}"
    );
    let change_id = waits["atRest"]["changeId"].as_str().unwrap();

    // The model goes ahead in the terminal, on the account it runs on.
    let admitted = source_busy::active_switch(&state)
        .await
        .expect("the model goes ahead");
    assert_eq!(admitted.intent.target_interaction_profile, NativeCli);
    assert_eq!(
        admitted.intent.target_execution_profile,
        admitted.intent.source.execution_profile
    );
    assert_eq!(
        admitted
            .intent
            .effective_launch_selection()
            .model
            .as_ref()
            .map(dure_app::AgentSpawnModelSelectionV1::as_str),
        Some(MODEL)
    );
    assert_applies(&admitted, change_id);
    source_busy::commit_to_a_terminal(&state, &admitted).await;
    let runs_on = assert_only_the_move_waits(&state, change_id).await;
    assert_eq!(
        runs_on
            .model
            .as_ref()
            .map(dure_app::AgentSpawnModelSelectionV1::as_str),
        Some(MODEL)
    );

    // Its new session, just started: at rest for its Host.
    show_its_terminal(&state, json!({})).await;
    assert_a_try_waits(&state, change_id).await;

    source_busy::record_cron_delete(root.path(), "job-1");
    assert_the_move_is_made(&state, change_id, &runs_on).await;
    assert!(launcher.requests().is_empty());
}

/// A prompt its Agent scheduled between the request and its stop holds the
/// move too: the stop asks the records again and keeps the session.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_prompt_scheduled_before_the_stop_keeps_the_terminal_for_the_move() {
    use AgentInteractionProfileV1::StructuredProtocol;
    let (root, _destination, state, launcher) = terminal_that_can_chat("claude", json!({})).await;
    let answered = request(
        &state,
        "move",
        &asked(StructuredProtocol, None),
        Some(json!({})),
    )
    .await;
    let admitted = source_busy::active_switch(&state)
        .await
        .unwrap_or_else(|| panic!("at rest the move is admitted: {answered:?}"));
    assert_eq!(
        admitted.intent.target_interaction_profile,
        StructuredProtocol
    );

    source_busy::record_cron_job(root.path(), "job-1");
    let outcome = agent_runtime_transition_apply::drive_locked(&state, admitted, None)
        .await
        .unwrap();
    assert!(
        matches!(
            outcome,
            agent_runtime_transition_apply::TransitionDriveOutcome::SourceRetained(
                crate::agent_runtime_stop_boundary::RetainedReason {
                    code: Some(ref code),
                    login: None,
                }
            ) if code == "agent_background_work"
        ),
        "unexpected outcome: {outcome:?}"
    );
    assert!(launcher.requests().is_empty());
}

/// A request that asked to wait and may not, as one that also widens the
/// permission mode, is the request it would be without the wait: prompts
/// the records name hold nothing of it, at rest or after a turn that ended
/// on an error.
#[tokio::test]
#[cfg_attr(windows, ignore = "only one account yet (#1954)")]
async fn a_move_that_may_not_wait_goes_over_what_the_records_schedule() {
    use AgentInteractionProfileV1::StructuredProtocol;
    for shown in [json!({}), settled_on("provider_error")] {
        let (root, _destination, state, _launcher) =
            terminal_that_can_chat("claude", shown.clone()).await;
        source_busy::record_cron_job(root.path(), "job-1");
        let mut wider = asked(StructuredProtocol, None);
        wider.target_launch_selection = Some(dure_app::AgentRuntimeLaunchSelectionV1 {
            model: None,
            effort: None,
            permission_mode: Some(ProviderPermissionModeV1::SkipPermissions),
        });

        let answered = request(&state, "wider", &wider, Some(json!({}))).await;
        let moved = source_busy::active_switch(&state)
            .await
            .unwrap_or_else(|| panic!("shown {shown}: {answered:?}"));
        assert_eq!(moved.intent.target_interaction_profile, StructuredProtocol);
        assert_eq!(held(&state).await, None);
    }
}
