//! A switch at the account's limit never waits for an idle moment (#2662).
//! Anywhere else its stop takes only an idle session, and one whose input is
//! held for a moment is still that (#4040).

use super::*;
use hmux_client::{
    MANAGED_STOP_BROKER_SUBCOMMAND, MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND,
    ManagedStopBrokerResponse, ManagedStopConversationFence, ManagedStopFailure,
    ManagedStopOutcome, ManagedStopReceipt, ManagedStopRefusalReason, ManagedStopRequest,
};
use sha2::{Digest, Sha256};

/// What one account switch of a terminal Agent did to its source, whose Host
/// reports `agent_runtime_state`. Its Host refuses stops fenced on an idle
/// reading as [`FencedStops`] says, and stops it when only the conversation
/// fences the stop.
struct SwitchedSource {
    retained: bool,
    committed: bool,
    outcome: String,
    stop_calls: usize,
    fenced_on_quiescence: bool,
    stopped_unfenced: bool,
    /// What the backend's log says kept it.
    logged_causes: Vec<Value>,
}

/// How the Host answers stops fenced on an idle reading: it refuses the first
/// `refused` of them, and may say why.
struct FencedStops {
    refused: usize,
    reason: Option<ManagedStopRefusalReason>,
}

async fn switch_source(case: &str, agent_runtime_state: Value) -> SwitchedSource {
    let refuses_all = FencedStops {
        refused: usize::MAX,
        reason: None,
    };
    switch_source_answering(case, agent_runtime_state, refuses_all).await
}

async fn switch_source_answering(
    case: &str,
    agent_runtime_state: Value,
    fenced_stops: FencedStops,
) -> SwitchedSource {
    let agent_id = AgentIdV1::new(format!("limit-stop-{case}")).unwrap();
    // A switch whose stop went through starts its target on the new account.
    let (root, mut state, _, _, _) = fixture_with_source_launch_authority(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::BypassApprovals,
        "coordinator-terminal",
        SourceLaunchAuthorityFixture {
            agent_id: agent_id.clone(),
            conversation_id: Some("conversation-1".into()),
            agent_provider_id: ProviderIdV1::new("codex").unwrap(),
            ..SourceLaunchAuthorityFixture::default()
        },
    )
    .await;
    let source = AgentRuntimeSelectionV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        interaction_profile: AgentInteractionProfileV1::NativeCli,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        permission_mode: ProviderPermissionModeV1::SkipPermissions,
        model: None,
        effort: None,
        revision: 1,
        selected_by_operation_id: None,
        updated_at_ms: 10,
    };
    state
        .store
        .initialize_agent_runtime_selection(&source)
        .await
        .unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let session =
        WorkflowSessionGenerationV1::from_checkpoint_authority(&authority, &source.provider_id);
    let mut current = ready_hmux_session_json(&session, "conversation-1", None, Some(1));
    for (key, value) in agent_runtime_state.as_object().unwrap() {
        current["agentRuntimeState"][key] = value.clone();
    }
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
        serde_json::to_vec(&current).unwrap(),
    )
    .unwrap();

    let operation_id = OperationIdV1::new(format!("limit-stop-{case}")).unwrap();
    // The target a switch starts reads as ready beside its source, as a
    // launched session does, in the Agent's own workspace.
    let target = WorkflowSessionGenerationV1 {
        session_id: dure_app::agent_runtime_native_launch_identity_v1(&operation_id).session_id,
        workspace_id: "workspace-1".into(),
        provider_id: source.provider_id.clone(),
        runner_principal: "worker-runner".into(),
        runner_instance: "worker-instance".into(),
        channel_epoch: "2".into(),
        host_instance_id: "worker-host".into(),
        terminal_epoch: "worker-terminal".into(),
    };
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", target.session_id)),
        serde_json::to_vec(&ready_hmux_session_json(
            &target,
            "conversation-1",
            None,
            Some(1),
        ))
        .unwrap(),
    )
    .unwrap();
    let admitted = state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            idempotency_key: format!("limit-stop-{case}-key"),
            source,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: authority.clone(),
            },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::resume(
                "conversation-1",
            )
            .unwrap(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: AgentExecutionProfileV1::ProviderDefault,
            target_launch_selection: Some(dure_app::AgentRuntimeLaunchSelectionV1 {
                model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-5").unwrap()),
                effort: None,
                permission_mode: None,
            }),
            workspace_move: None,
            requested_at_ms: 20,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();

    let stopped = |identity: String| {
        let request = ManagedStopRequest::new(
            format!("runtime-stop-{:x}", Sha256::digest(identity.as_bytes())),
            &authority.binding.session_id,
            &authority.runtime_workspace_id,
        )
        .and_then(|request| {
            request.with_expected_fence(
                &authority.runner_principal,
                &authority.runner_instance,
                authority.channel_epoch.parse().unwrap(),
                &authority.host_instance_id,
                &authority.terminal_epoch,
            )
        })
        .and_then(|request| {
            request.with_expected_conversation(
                ManagedStopConversationFence::new("codex", Some("conversation-1".into())).unwrap(),
            )
        })
        .unwrap();
        ManagedStopBrokerResponse::Completed(Box::new(
            ManagedStopReceipt::from_request(&request, ManagedStopOutcome::Stopped, "stopped")
                .unwrap(),
        ))
    };
    let runtime = state.hmux_identity.runtime_executable_path.clone();
    for (suffix, response) in [
        (
            "reconcile",
            ManagedStopBrokerResponse::refused(
                "hmux_managed_stop_intent_not_found",
                "no prior stop intent",
            ),
        ),
        (
            "refused",
            ManagedStopBrokerResponse::Refused(ManagedStopFailure {
                code: "hmux_managed_stop_unavailable".into(),
                message: "input reached the session".into(),
                reason: fenced_stops.reason,
            }),
        ),
        // The stop a switch takes when it doesn't wait for an idle moment.
        (
            "stop",
            stopped(format!(
                "dure-agent-runtime-stop/v1\0{}\00",
                operation_id.as_str()
            )),
        ),
        // The one fenced on the idle reading its Host reports.
        (
            "fenced",
            stopped(format!(
                "dure-agent-runtime-quiescent-stop/v1\0{}\01\09",
                operation_id.as_str()
            )),
        ),
    ] {
        let payload = serde_json::to_vec(&response).unwrap();
        let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
        frame.extend(payload);
        fs::write(format!("{}.{}", runtime.display(), suffix), frame).unwrap();
    }
    let calls = root.path().join("limit-stop.calls");
    write_fixture_executable(
        &runtime,
        format!(
            "#!/bin/sh\ncat > \"$0.request\"\nprintf '%s\\n' \"$2\" >> '{calls}'\ncase \"$2\" in\n  \
             {MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND}) exec cat \"$0.reconcile\" ;;\n  \
             {MANAGED_STOP_BROKER_SUBCOMMAND})\n    \
             if grep -aq expectedQuiescence \"$0.request\"; then\n      \
             printf 'quiescence\\n' >> '{calls}'\n      \
             [ \"$(grep -c quiescence '{calls}')\" -gt {refused} ] && exec cat \"$0.fenced\"\n      \
             exec cat \"$0.refused\"\n    fi\n    \
             grep -aq expectedConversation \"$0.request\" && printf 'conversation\\n' >> '{calls}'\n    \
             exec cat \"$0.stop\" ;;\n  *) exit 64 ;;\nesac\n",
            calls = calls.display(),
            refused = fenced_stops.refused.min(1_000),
        ),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        &runtime,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
    make_fixture_mutation_authority(&mut state);

    let _ = crate::backend_log::take_recorded();
    let outcome = {
        let _guard = state.agent_operations.acquire(&agent_id).await;
        agent_runtime_transition_apply::drive_locked(&state, admitted, None).await
    };
    let recorded = state
        .store
        .agent_runtime_transition(&operation_id)
        .await
        .unwrap()
        .unwrap();
    let retained = recorded.state == AgentRuntimeTransitionStateV1::SourceRetained;
    assert_eq!(
        retained,
        matches!(
            outcome,
            Ok(agent_runtime_transition_apply::TransitionDriveOutcome::SourceRetained(_))
        ),
        "{case}: {outcome:?}"
    );
    let calls = fs::read_to_string(&calls).unwrap_or_default();
    SwitchedSource {
        retained,
        committed: matches!(
            outcome,
            Ok(agent_runtime_transition_apply::TransitionDriveOutcome::Committed(_))
        ),
        outcome: format!("{outcome:?}"),
        stop_calls: calls
            .lines()
            .filter(|call| *call == MANAGED_STOP_BROKER_SUBCOMMAND)
            .count(),
        fenced_on_quiescence: calls.lines().any(|call| call == "quiescence"),
        stopped_unfenced: calls.lines().any(|call| call == "conversation"),
        logged_causes: crate::backend_log::take_recorded()
            .iter()
            .filter(|event| event.name() == "source_kept")
            .filter_map(|event| event.field("cause").cloned())
            .collect(),
    }
}

/// At its account's limit a session runs nothing, so its switch stops it
/// with the exact stop fenced only to the conversation the new account
/// resumes, as a discarding change does: input reaching it meanwhile can't
/// keep it. Anywhere else the stop still takes only an idle session: one
/// that changed is kept as it was, and one whose error waits for the person
/// isn't stopped at all.
#[tokio::test]
async fn a_switch_at_the_limit_stops_its_session_without_waiting_for_idle() {
    for failure in ["rate_limit", "usage_limit"] {
        let switched = switch_source(
            failure,
            json!({"attention": "error", "attention_id": "attention-1", "turn_failure": failure}),
        )
        .await;
        assert!(!switched.retained, "{failure}");
        assert!(switched.committed, "{failure}: {}", switched.outcome);
        assert!(!switched.fenced_on_quiescence, "{failure}");
        assert!(switched.stopped_unfenced, "{failure}");
        assert_eq!(switched.stop_calls, 1, "{failure}: {}", switched.outcome);
    }

    // Anywhere else the stop takes only an idle session: one that changed
    // after its idle reading is kept as it was.
    let idle = switch_source("idle", json!({})).await;
    assert!(idle.retained, "idle: {}", idle.outcome);
    assert!(idle.fenced_on_quiescence, "idle: {}", idle.outcome);
    assert!(!idle.stopped_unfenced, "idle: {}", idle.outcome);
    assert_eq!(idle.stop_calls, 1, "idle: {}", idle.outcome);
    // Hmux didn't say why, so the answer and the log say it was Hmux (#4040).
    assert!(
        idle.outcome.contains(r#"Some("hmux_declined")"#),
        "{}",
        idle.outcome
    );
    assert_eq!(idle.logged_causes, ["hmux_declined"]);

    // A turn that settled on another provider error is no limit: its error
    // waits for the person, so the session isn't idle and nothing stops it.
    let provider_error = switch_source(
        "provider-error",
        json!({"attention": "error", "attention_id": "attention-1",
            "turn_failure": "provider_error"}),
    )
    .await;
    assert!(provider_error.retained, "{}", provider_error.outcome);
    assert_eq!(provider_error.stop_calls, 0, "{}", provider_error.outcome);
    assert_eq!(
        provider_error.outcome,
        r#"Ok(SourceRetained(RetainedReason { code: Some("agent_attention_required"), login: None }))"#
    );
}

/// A Host refuses an idle-only stop as a changed runtime while it holds the
/// session's input, which its own output reader does for moments. A fresh
/// reading that shows nothing changed says it was only that, so the same stop
/// is tried again rather than the switch refused (#4040).
#[tokio::test]
async fn a_switch_tries_its_stop_again_when_a_fresh_reading_shows_no_change() {
    let held_for_a_moment = FencedStops {
        refused: 2,
        reason: Some(ManagedStopRefusalReason::RuntimeChanged),
    };
    let switched = switch_source_answering("held-input", json!({}), held_for_a_moment).await;
    assert!(switched.committed, "{}", switched.outcome);
    assert_eq!(switched.stop_calls, 3, "{}", switched.outcome);
    assert!(!switched.stopped_unfenced, "{}", switched.outcome);
    assert!(switched.logged_causes.is_empty());

    // One that never lets go keeps its session once that time is up,
    // and the answer and the log name what the Host said.
    let held_throughout = FencedStops {
        refused: usize::MAX,
        reason: Some(ManagedStopRefusalReason::RuntimeChanged),
    };
    let kept = switch_source_answering("held-throughout", json!({}), held_throughout).await;
    assert!(kept.retained, "{}", kept.outcome);
    assert!(kept.stop_calls > 1, "{}", kept.outcome);
    assert!(!kept.stopped_unfenced, "{}", kept.outcome);
    assert!(
        kept.outcome.contains(r#"Some("host_reports_change")"#),
        "{}",
        kept.outcome
    );
    assert_eq!(kept.logged_causes, ["host_reports_change"]);
}
