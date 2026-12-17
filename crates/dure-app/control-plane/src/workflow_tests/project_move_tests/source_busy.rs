//! A busy refusal must say which Host evidence kept the source, so a caller
//! can wait for, finish or answer that work instead of guessing. These cases
//! reuse the project-move fixture's exact fake Host descriptor.
use super::*;

fn write_runtime_inspection(state: &mut ServiceState, runtime: Value, pending: bool) {
    let mut agent_state = json!({"terminal_epoch": "coordinator-terminal", "revision": "3",
        "observed_through_output_seq": "9", "lifecycle": "running", "activity": "waiting",
        "attention": "none", "attention_id": null, "source": "provider_event", "turn_completed_count": "1"});
    agent_state
        .as_object_mut()
        .unwrap()
        .extend(runtime.as_object().unwrap().clone());
    write_observed_inspection(
        state,
        "ready",
        None,
        Some(json!({
            "output_seq": "9",
            "capabilities": [hmux_session_protocol::MANAGED_PROVIDER_SCHEDULED_WORK_STOP_CAPABILITY],
            "controllerInputPending": pending,
            "agentRuntimeState": agent_state,
            "providerConversationIdentity": {"session_id": "coordinator-session", "workspace_id": "coordinator-workspace",
                "runner_principal": "coordinator-runner", "runner_instance": "coordinator-instance", "channel_epoch": "1",
                "host_instance_id": "coordinator-host", "terminal_epoch": "coordinator-terminal", "revision": "1",
                "observed_through_output_seq": "9", "provider_id": "codex", "conversation_id": CONVERSATION, "source": "provider_event"}
        })),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &state.hmux_identity.runtime_executable_path,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
}

fn busy_cases() -> Vec<(Value, bool, &'static str)> {
    vec![
        (json!({"activity": "working"}), false, "agent_working"),
        // A Host that negotiated the background-work fact keeps `working` and
        // adds the fact; the refusal names it instead of a running turn.
        (
            json!({"activity": "working", "background_work": true}),
            false,
            "agent_background_work",
        ),
        (
            json!({"attention": "approval_required", "attention_id": "approval-1"}),
            false,
            "agent_attention_required",
        ),
        (
            json!({"activity": "working", "attention": "input_required", "attention_id": "question-1"}),
            false,
            "agent_attention_required",
        ),
        // The Host raises this wait itself for unsent input that holds the
        // agent's messages: the input blocks the switch, not a question.
        (
            json!({"attention": "input_required", "attention_id": "held-1", "input_reason": "held_prompts"}),
            true,
            "controller_input_pending",
        ),
        (json!({"lifecycle": "starting"}), false, "agent_starting"),
    ]
}

fn reason(error: &BackendDispatchError) -> Option<&str> {
    error
        .details
        .as_ref()
        .and_then(|details| details["reasonCode"].as_str())
}

/// A person's switch to another account, to a session of this kind.
fn switch_to(
    target: AgentInteractionProfileV1,
) -> agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
    agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: AgentIdV1::new("coordinator-1").unwrap(),
        target_interaction_profile: target,
        expected_source_revision: Some(1),
        expected_operation_id: None,
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        target_execution_profile: Some(AgentExecutionProfileV1::ProviderDefault),
        target_launch_selection: None,
    }
}

/// What a Host reports while only prompts scheduled to run later are pending.
fn only_scheduled() -> Value {
    json!({"activity": "working", "background_work": true, "scheduled_only": true})
}

async fn active_switch(state: &ServiceState) -> Option<AgentRuntimeTransitionRecordV1> {
    state
        .store
        .active_agent_runtime_transition(&AgentIdV1::new("coordinator-1").unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn account_switch_busy_refusal_names_the_host_evidence_and_changes_nothing() {
    for (runtime, pending, expected) in busy_cases() {
        let (_root, _destination, mut state, launcher) = setup(Vec::new()).await;
        write_runtime_inspection(&mut state, runtime.clone(), pending);
        let error = agent_runtime_transition_apply::apply(
            &state,
            &format!("busy-switch-{expected}"),
            switch_to(AgentInteractionProfileV1::NativeCli),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "agent_runtime_source_busy", "{runtime}");
        assert_eq!(reason(&error), Some(expected), "{runtime}: {error:?}");
        assert_eq!(
            error.disposition,
            BackendFailureDispositionV1::RetrySame,
            "the same request may be retried once the source is idle"
        );
        assert!(launcher.requests().is_empty());
        let selection = state
            .store
            .agent_runtime_selection(&AgentIdV1::new("coordinator-1").unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(selection.revision, 1, "a refusal never changes the account");
    }
}

#[tokio::test]
async fn project_move_preview_names_why_a_live_source_is_not_idle() {
    let mut cases = busy_cases();
    cases.push((json!({}), true, "controller_input_pending"));
    cases.push((only_scheduled(), false, "agent_background_work"));
    for (runtime, pending, expected) in cases {
        let (_root, _destination, mut state, launcher) = setup(Vec::new()).await;
        write_runtime_inspection(&mut state, runtime.clone(), pending);
        let error = preview(&state, &format!("busy-move-{expected}"))
            .await
            .unwrap_err();
        assert_eq!(error.code, "agent_runtime_source_busy", "{runtime}");
        assert_eq!(reason(&error), Some(expected), "{runtime}: {error:?}");
        assert!(launcher.requests().is_empty());
    }
}

/// Scheduled prompts alone hold everything but a restart someone asked for
/// into a Terminal session, which can be told about them.
#[tokio::test]
async fn only_a_requested_terminal_restart_goes_ahead_over_scheduled_prompts() {
    let (_root, _destination, mut state, launcher) = setup(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    write_runtime_inspection(&mut state, only_scheduled(), false);
    let to_chat = agent_runtime_transition_apply::apply(
        &state,
        "scheduled-to-chat",
        switch_to(AgentInteractionProfileV1::StructuredProtocol),
    )
    .await
    .unwrap_err();
    let mut hibernate =
        orchestration_backend_request(&state, "scheduled-hibernate", "", Value::Null);
    hibernate.operation = "agent_runtime.hibernate".into();
    hibernate.expected.required_capabilities.clear();
    hibernate.body =
        json!({ "schemaVersion": 1, "agentId": "coordinator-1", "expectedSourceRevision": 1 });
    let hibernated = dispatch(&state, &hibernate).await.unwrap_err();
    for refused in [to_chat, hibernated] {
        assert_eq!(refused.code, "agent_runtime_source_busy", "{refused:?}");
        assert_eq!(reason(&refused), Some("agent_background_work"));
    }
    // Unsent text beside the schedule is what holds the restart.
    write_runtime_inspection(&mut state, only_scheduled(), true);
    let typed = agent_runtime_transition_apply::apply(
        &state,
        "scheduled-with-draft",
        switch_to(AgentInteractionProfileV1::NativeCli),
    )
    .await
    .unwrap_err();
    assert_eq!(reason(&typed), Some("controller_input_pending"));
    assert_eq!(active_switch(&state).await, None);

    // Admitted, with what its provider held recorded; the fake Host stops
    // nothing, so this switch goes no further.
    write_runtime_inspection(&mut state, only_scheduled(), false);
    let _ = agent_runtime_transition_apply::apply(
        &state,
        "scheduled-switch",
        switch_to(AgentInteractionProfileV1::NativeCli),
    )
    .await;
    let admitted = active_switch(&state).await.unwrap();
    assert_eq!(admitted.intent.pending_scheduled_prompts, Some(Vec::new()));
    assert!(launcher.requests().is_empty());
}

/// The stop ends a provider that still holds exactly what the switch was
/// admitted over: a job that fired or was deleted since is not named to the
/// next session as scheduled.
#[tokio::test]
async fn a_switch_admitted_over_other_scheduled_prompts_stops_nothing() {
    let (_root, _destination, mut state, launcher) = setup(Vec::new()).await;
    write_runtime_inspection(&mut state, only_scheduled(), false);
    let _ = agent_runtime_transition_apply::apply(
        &state,
        "scheduled-changed",
        switch_to(AgentInteractionProfileV1::NativeCli),
    )
    .await;
    let mut admitted = active_switch(&state).await.unwrap();
    admitted.intent.pending_scheduled_prompts = Some(vec![scheduled_prompt()]);
    assert!(matches!(
        agent_runtime_transition_apply::drive_locked(&state, admitted)
            .await
            .unwrap(),
        agent_runtime_transition_apply::TransitionDriveOutcome::SourceRetained
    ));
    assert!(launcher.requests().is_empty());
}

fn scheduled_prompt() -> dure_app::AgentRuntimeScheduledPromptV1 {
    dure_app::AgentRuntimeScheduledPromptV1::new("e5a8992b", Some("41 * * * *".into()), true)
        .unwrap()
}

/// The new session's first prompt names what was scheduled, and so does that
/// of the session a person starts after the first target failed.
#[tokio::test]
async fn the_next_terminal_session_is_told_what_was_scheduled_after_a_failed_one_too() {
    let (_root, _destination, mut state, launcher) = setup(vec![
        LaunchOutcome::Reject("fixture_target_rejected"),
        LaunchOutcome::Reject("fixture_target_rejected"),
    ])
    .await;
    write_runtime_inspection(&mut state, only_scheduled(), false);
    let _ = agent_runtime_transition_apply::apply(
        &state,
        "scheduled-told",
        switch_to(AgentInteractionProfileV1::NativeCli),
    )
    .await;
    let admitted = active_switch(&state).await.unwrap();
    let mut stopped = state
        .store
        .advance_agent_runtime_transition(&dure_app::AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: admitted.intent.operation_id.clone(),
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: admitted.updated_at_ms,
        })
        .await
        .unwrap();
    stopped.intent.pending_scheduled_prompts = Some(vec![scheduled_prompt()]);
    assert!(matches!(
        agent_runtime_transition_apply::drive_locked(&state, stopped)
            .await
            .unwrap(),
        agent_runtime_transition_apply::TransitionDriveOutcome::RepairRequired
    ));
    let told = launcher.requests()[0].initial_prompt.clone().unwrap();
    assert!(told.contains("e5a8992b (41 * * * *, recurring)"), "{told}");

    let _ = agent_runtime_transition_apply::apply(
        &state,
        "scheduled-told-again",
        switch_to(AgentInteractionProfileV1::NativeCli),
    )
    .await;
    let successor = active_switch(&state).await.unwrap();
    assert_ne!(successor.intent.operation_id, admitted.intent.operation_id);
    assert_eq!(successor.intent.pending_scheduled_prompts, Some(Vec::new()));
    assert!(launcher.requests()[1].initial_prompt.is_some());
}

/// Commits `admitted` through the journal, without a Host: its target is a
/// terminal session the fake Host never started.
async fn commit_to_a_terminal(state: &ServiceState, admitted: &AgentRuntimeTransitionRecordV1) {
    let operation_id = &admitted.intent.operation_id;
    let launch = dure_app::agent_runtime_native_launch_identity_v1(operation_id);
    let at_ms = admitted.updated_at_ms;
    let mut authority = state
        .store
        .agent_checkpoint_binding_authority(&admitted.intent.source.agent_id)
        .await
        .unwrap()
        .unwrap();
    authority.binding.binding_generation += 1;
    authority.binding.session_id = launch.session_id;
    // The switch is to the provider's default login.
    authority.binding.credential_reference_id = None;
    authority.binding.bound_at_ms = at_ms;
    authority.host_instance_id = "switched-host".into();
    authority.terminal_epoch = "switched-terminal".into();
    authority.updated_at_ms = at_ms;
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&authority)
        .await
        .unwrap();
    let mut revision = admitted.journal_revision;
    for advance in [
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
        AgentRuntimeTransitionAdvanceV1::TargetStarted {
            workspace: None,
            launch_idempotency_key: Some(launch.launch_idempotency_key),
            authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli { authority }),
        },
        AgentRuntimeTransitionAdvanceV1::Committed,
    ] {
        revision = state
            .store
            .advance_agent_runtime_transition(&dure_app::AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: operation_id.clone(),
                expected_journal_revision: revision,
                advance,
                advanced_at_ms: at_ms,
            })
            .await
            .unwrap()
            .journal_revision;
    }
}

/// The answer to the switch names what it ended, also when it is asked again.
/// A later request for the runtime that is already selected ended nothing, so
/// its answer names nothing.
#[tokio::test]
async fn only_the_switch_that_ended_a_schedule_reports_it() {
    let (_root, _destination, mut state, _launcher) = setup(Vec::new()).await;
    write_runtime_inspection(&mut state, only_scheduled(), false);
    let switch = switch_to(AgentInteractionProfileV1::NativeCli);
    let _ = agent_runtime_transition_apply::apply(&state, "scheduled-ended", switch.clone()).await;
    commit_to_a_terminal(&state, &active_switch(&state).await.unwrap()).await;

    for (attempt, body, reported) in [
        ("scheduled-ended", switch.clone(), Some(&json!([]))),
        (
            "already-selected",
            agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
                expected_source_revision: Some(2),
                ..switch
            },
            None,
        ),
    ] {
        let receipt = agent_runtime_transition_apply::apply(&state, attempt, body)
            .await
            .unwrap();
        let receipt = serde_json::to_value(&receipt).unwrap();
        assert_eq!(receipt["selectionRevision"], 2, "{receipt}");
        assert_eq!(receipt.get("scheduledBeforeRestart"), reported, "{receipt}");
    }
}
