use std::cell::Cell;

use hmux_client::{
    AgentApprovalChoice, AgentApprovalRequest, AgentRuntimeActivity, AgentRuntimeAttention,
    AgentRuntimeLifecycle, AgentRuntimeStateDescriptor, AgentRuntimeStateSource,
    EndpointDescriptor, EndpointKind, ExactSessionProbeResult, ProcessDescriptor, ProtocolVersion,
    ProviderConversationIdentityDescriptor, ProviderConversationIdentitySource, SessionClass,
    SessionDescriptor, SessionInspection, SessionLifecycle, SessionRetirementPolicy,
    SessionRetirementReceipt, SessionRetirementReceiptReason, SessionRetirementReceiptState,
    SessionSelector, VersionRange,
};

use super::observer::{
    project_agent_runtime_state, project_provider_conversation_identity, ObserverQuestionRequest,
};
use super::retirement::project_receipt;
use super::session::{
    project_exact_session_inspection, project_session, project_session_with_health,
    ClientSelectionKind, ProbeHealth, SessionPlatform,
};
use super::validate_identifier;

/// A platform whose evidence answers are fixed, counting how often each
/// stale-Host question is asked.
#[derive(Default)]
struct Facts {
    host_dead: bool,
    socket_owner_absent: bool,
    host_questions: Cell<usize>,
    socket_questions: Cell<usize>,
}

impl SessionPlatform for Facts {
    fn client_selection(&self, _session: &SessionDescriptor) -> ClientSelectionKind {
        ClientSelectionKind::DirectRust
    }

    fn healthy(&self, _session: &SessionDescriptor) -> ProbeHealth {
        ProbeHealth::CurrentHealthy
    }

    fn host_process_definitely_dead(&self, _session: &SessionDescriptor) -> bool {
        self.host_questions.set(self.host_questions.get() + 1);
        self.host_dead
    }

    fn host_socket_owner_absent(&self, _session: &SessionDescriptor) -> bool {
        self.socket_questions.set(self.socket_questions.get() + 1);
        self.socket_owner_absent
    }
}

fn descriptor(session_class: SessionClass, lifecycle: SessionLifecycle) -> SessionDescriptor {
    SessionDescriptor {
        schema_version: 1,
        session_id: "session-1".into(),
        session_name: None,
        workspace_id: "workspace-1".into(),
        session_class,
        lifecycle,
        provider_id: "codex".into(),
        runtime_host: None,
        worktree_alias: None,
        branch: None,
        launch_program: Some("codex".into()),
        runner_principal: "principal-1".into(),
        runner_instance: "runner-1".into(),
        channel_epoch: "7".into(),
        host_instance_id: "host-1".into(),
        terminal_epoch: "terminal-1".into(),
        output_seq: "11".into(),
        host_build_version: "build-1".into(),
        supported_protocol: VersionRange {
            minimum: ProtocolVersion { major: 1, minor: 0 },
            maximum: ProtocolVersion { major: 1, minor: 0 },
        },
        capabilities: vec!["terminal_state_binary_v1".into()],
        retirement_policy: None,
        host_process: ProcessDescriptor {
            process_id: 10,
            start_marker: "host-start".into(),
        },
        provider_process: ProcessDescriptor {
            process_id: 11,
            start_marker: "provider-start".into(),
        },
        endpoint: EndpointDescriptor {
            kind: EndpointKind::UnixSocket,
            address: "/tmp/hmux-wire-test.sock".into(),
        },
        created_unix_ms: "1".into(),
        lifecycle_changed_unix_ms: "2".into(),
        exit: None,
        failure: None,
    }
}

fn runtime_state(attention: AgentRuntimeAttention) -> AgentRuntimeStateDescriptor {
    AgentRuntimeStateDescriptor {
        approval_request: None,
        question_request: None,
        terminal_epoch: "epoch-1".into(),
        revision: "7".into(),
        observed_through_output_seq: "42".into(),
        lifecycle: AgentRuntimeLifecycle::Running,
        activity: AgentRuntimeActivity::Waiting,
        attention,
        attention_since_unix_ms: None,
        compacting_since_unix_ms: None,
        quiet_since_unix_ms: None,
        attention_id: None,
        source: AgentRuntimeStateSource::ProviderEvent,
        progress: None,
        turn_completed_count: "3".into(),
        last_turn_by_person: false,
        program_status: None,
        background_work: false,
        scheduled_only: false,
        held_prompts: None,
        turn_failure: None,
        startup_gate: None,
        input_reason: None,
        fresh_prompt: None,
        limit_menu_since_unix_ms: None,
    }
}

/// Every platform emits this one summary shape: an absent name, diagnostic,
/// runtime host, retirement policy or liveness claim is an explicit `null`,
/// and the stop fence names the exact manifest generation.
#[test]
fn a_ready_managed_session_serializes_the_one_summary_shape() {
    let summary = project_session(
        &Facts::default(),
        descriptor(SessionClass::Managed, SessionLifecycle::Ready),
    );

    assert_eq!(
        serde_json::to_value(summary).unwrap(),
        serde_json::json!({
            "sessionId": "session-1",
            "sessionName": null,
            "workspaceId": "workspace-1",
            "sessionClass": "managed",
            "lifecycle": "ready",
            "manifestLifecycle": "ready",
            "health": "current_healthy",
            "hostBuildVersion": "build-1",
            "clientSelection": "direct_rust",
            "inputAllowed": true,
            "detachOnly": false,
            "diagnostic": null,
            "runtimeHost": null,
            "hostProcessAlive": null,
            "terminalEpoch": "terminal-1",
            "stopFence": {
                "runnerPrincipal": "principal-1",
                "runnerInstance": "runner-1",
                "channelEpoch": "7",
                "hostInstanceId": "host-1",
                "terminalEpoch": "terminal-1",
            },
            "outputSeq": "11",
            "capabilities": ["terminal_state_binary_v1"],
            "retirementPolicy": null,
        })
    );
}

#[test]
fn an_exited_manifest_projects_as_exited_without_a_probe() {
    let summary = project_session(
        &Facts::default(),
        descriptor(SessionClass::Standalone, SessionLifecycle::Exited),
    );

    assert_eq!(summary.lifecycle, "exited");
    assert_eq!(summary.health, "exited");
    assert!(!summary.input_allowed);
    assert!(summary.detach_only);
    assert_eq!(summary.stop_fence, None);
}

#[test]
fn stale_host_evidence_is_asked_only_of_a_stale_transport() {
    let facts = Facts {
        host_dead: true,
        socket_owner_absent: true,
        ..Facts::default()
    };

    let healthy = project_session_with_health(
        &facts,
        descriptor(SessionClass::Managed, SessionLifecycle::Ready),
        ProbeHealth::CurrentHealthy,
    );
    assert_eq!(healthy.host_process_alive, None);
    assert_eq!(healthy.host_socket_owner_absent, None);
    assert_eq!(
        (facts.host_questions.get(), facts.socket_questions.get()),
        (0, 0)
    );

    let stale = project_session_with_health(
        &facts,
        descriptor(SessionClass::Managed, SessionLifecycle::Ready),
        ProbeHealth::StaleTransport,
    );
    assert_eq!(stale.host_process_alive, Some(false));
    assert_eq!(stale.host_socket_owner_absent, Some(true));

    // A standalone Host has no managed replacement to unlock.
    let standalone = project_session_with_health(
        &facts,
        descriptor(SessionClass::Standalone, SessionLifecycle::Ready),
        ProbeHealth::StaleTransport,
    );
    assert_eq!(standalone.host_process_alive, Some(false));
    assert_eq!(standalone.host_socket_owner_absent, None);
    assert_eq!(
        (facts.host_questions.get(), facts.socket_questions.get()),
        (2, 1)
    );
}

#[test]
fn a_live_host_pid_is_never_claimed_alive() {
    let stale = project_session_with_health(
        &Facts::default(),
        descriptor(SessionClass::Managed, SessionLifecycle::Ready),
        ProbeHealth::StaleTransport,
    );

    let serialized = serde_json::to_value(stale).unwrap();
    assert_eq!(serialized["hostProcessAlive"], serde_json::Value::Null);
    assert!(serialized.get("hostSocketOwnerAbsent").is_none());
}

#[test]
fn stale_transport_projection_is_unavailable_and_detach_only() {
    let summary = project_session_with_health(
        &Facts::default(),
        descriptor(SessionClass::Managed, SessionLifecycle::Ready),
        ProbeHealth::StaleTransport,
    );
    assert_eq!(summary.lifecycle, "unavailable");
    assert_eq!(summary.health, "stale_transport");
    assert!(!summary.input_allowed);
    assert!(summary.detach_only);
    assert_eq!(
        summary
            .diagnostic
            .as_ref()
            .map(|diagnostic| diagnostic.code),
        Some("hmux_stale_transport")
    );
}

#[test]
fn unprobed_projection_never_claims_health_or_writable_input() {
    let summary = project_session_with_health(
        &Facts::default(),
        descriptor(SessionClass::Managed, SessionLifecycle::Ready),
        ProbeHealth::Unprobed,
    );
    assert_eq!(summary.lifecycle, "unavailable");
    assert_eq!(summary.health, "unprobed");
    assert!(!summary.input_allowed);
    assert!(summary.detach_only);
    assert_eq!(
        summary
            .diagnostic
            .as_ref()
            .map(|diagnostic| diagnostic.code),
        Some("hmux_health_unprobed")
    );
}

#[test]
fn version_matched_cli_health_is_read_only_and_detach_only() {
    let summary = project_session_with_health(
        &Facts::default(),
        descriptor(SessionClass::Managed, SessionLifecycle::Ready),
        ProbeHealth::CompatibleOldReadOnly,
    );
    assert_eq!(summary.lifecycle, "ready");
    assert_eq!(summary.health, "compatible_old_healthy");
    assert!(!summary.input_allowed);
    assert!(summary.detach_only);
    assert_eq!(
        summary
            .diagnostic
            .as_ref()
            .map(|diagnostic| diagnostic.code),
        Some("hmux_version_matched_client_read_only")
    );
}

#[test]
fn exact_inspection_follows_the_health_hmux_client_classified() {
    let found = |lifecycle| {
        let projected = project_exact_session_inspection(
            &Facts::default(),
            ExactSessionProbeResult::Inspection(Box::new(SessionInspection::unprobed(descriptor(
                SessionClass::Managed,
                lifecycle,
            )))),
        );
        serde_json::to_value(projected).unwrap()
    };

    let ready = found(SessionLifecycle::Ready);
    assert_eq!(ready["outcome"], "found");
    assert_eq!(ready["session"]["health"], "unprobed");
    assert!(ready.get("agentRuntimeState").is_none());
    assert_eq!(
        found(SessionLifecycle::Exited)["session"]["health"],
        "exited"
    );
}

#[test]
fn exact_discovery_absence_preserves_workspace_identity_on_the_wire() {
    let projected = project_exact_session_inspection(
        &Facts::default(),
        ExactSessionProbeResult::NotFound(SessionSelector::new(
            "shared-id",
            Some("workspace-b".into()),
        )),
    );
    assert_eq!(
        serde_json::to_value(projected).unwrap(),
        serde_json::json!({
            "outcome": "not_found",
            "sessionId": "shared-id",
            "workspaceId": "workspace-b",
        })
    );
}

#[test]
fn agent_runtime_state_projection_carries_turn_completed_count() {
    let projected = project_agent_runtime_state(runtime_state(AgentRuntimeAttention::None));
    assert_eq!(projected.turn_completed_count, "3");
    assert_eq!(projected.activity, "waiting");
    let serialized = serde_json::to_value(projected).unwrap();
    assert!(serialized.get("heldPrompts").is_none());
    assert_eq!(serialized["attentionId"], serde_json::Value::Null);
}

#[test]
fn agent_runtime_state_projection_says_when_only_scheduled_work_is_left() {
    for scheduled_only in [true, false] {
        let projected = project_agent_runtime_state(AgentRuntimeStateDescriptor {
            activity: AgentRuntimeActivity::Working,
            background_work: true,
            scheduled_only,
            ..runtime_state(AgentRuntimeAttention::None)
        });
        let serialized = serde_json::to_value(projected).unwrap();
        assert_eq!(serialized["backgroundWork"], true);
        assert_eq!(serialized.get("scheduledOnly").is_some(), scheduled_only);
    }
}

#[test]
fn agent_runtime_state_projection_carries_whether_an_approval_is_said_whole() {
    for whole in [true, false] {
        let request = AgentApprovalRequest {
            tool_name: "Bash".into(),
            summary: "ls".into(),
            choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
            whole,
            dialog: None,
            dialog_name: Some("approve Bash: ls".into()),
            always: None,
            reason: None,
        };
        let projected = project_agent_runtime_state(AgentRuntimeStateDescriptor {
            approval_request: Some(request.into()),
            ..runtime_state(AgentRuntimeAttention::ApprovalRequired)
        });
        let projected = serde_json::to_value(projected).unwrap();
        let said = projected["approvalRequest"].get("whole");
        assert_eq!(said, whole.then_some(&serde_json::Value::Bool(true)));
    }
}

#[test]
fn agent_runtime_state_projection_carries_the_rule_always_allow_saves_and_the_reason() {
    let request = AgentApprovalRequest {
        tool_name: "Bash".into(),
        summary: "npm run build".into(),
        choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
        whole: true,
        dialog: None,
        dialog_name: Some("approve Bash: npm run build".into()),
        always: Some(hmux_client::AgentApprovalAlways {
            rule: "Bash(npm run *)".into(),
        }),
        reason: Some("This command requires approval.".into()),
    };
    let projected = project_agent_runtime_state(AgentRuntimeStateDescriptor {
        approval_request: Some(request.into()),
        ..runtime_state(AgentRuntimeAttention::ApprovalRequired)
    });
    let projected = serde_json::to_value(projected).unwrap();
    // The vector the chats' parser is tested with.
    let vector: serde_json::Value = serde_json::from_str(include_str!(
        "../../../testdata/approval-request-always-v1.json"
    ))
    .unwrap();
    assert_eq!(projected["approvalRequest"], vector["approvalRequest"]);
}

#[test]
fn agent_runtime_state_projection_carries_the_question_in_camel_case() {
    let request = hmux_client::AgentQuestionRequest {
        questions: vec![hmux_client::AgentQuestion {
            header: "Checks".into(),
            question: "Which checks should run?".into(),
            options: vec![
                hmux_client::AgentQuestionOption {
                    label: "Lint".into(),
                    description: "Style".into(),
                },
                hmux_client::AgentQuestionOption {
                    label: "Tests".into(),
                    description: String::new(),
                },
            ],
            multi_select: true,
            other_answer: true,
        }],
        dialog_name: Some("answer: Which checks should run? (Lint · Tests)".into()),
        ..Default::default()
    };
    let projected = project_agent_runtime_state(AgentRuntimeStateDescriptor {
        attention_id: Some("attention-9".into()),
        question_request: Some(Box::new(request)),
        ..runtime_state(AgentRuntimeAttention::InputRequired)
    });
    assert!(!format!("{projected:?}").contains("Which checks"));
    assert_eq!(
        serde_json::to_value(projected).unwrap()["questionRequest"],
        serde_json::json!({ "questions": [{
            "header": "Checks",
            "question": "Which checks should run?",
            "options": [{ "label": "Lint", "description": "Style" }, { "label": "Tests" }],
            "multiSelect": true,
            "otherAnswer": true,
        }], "dialogName": "answer: Which checks should run? (Lint · Tests)" })
    );
}

/// Only a question that takes the person's answers whole says so: a chat
/// then sends them, and otherwise picks an option by its key as before.
#[test]
fn agent_runtime_state_projection_says_when_a_question_takes_answers() {
    let projected = |takes_answers| {
        let request = hmux_client::AgentQuestionRequest {
            takes_answers,
            ..Default::default()
        };
        serde_json::to_value(ObserverQuestionRequest::from(request)).unwrap()
    };
    assert_eq!(
        projected(true),
        serde_json::json!({ "questions": [], "takesAnswers": true })
    );
    assert_eq!(projected(false), serde_json::json!({ "questions": [] }));
}

#[test]
fn a_quiet_foreground_turn_keeps_the_host_clock_without_provider_progress() {
    let state = AgentRuntimeStateDescriptor {
        activity: AgentRuntimeActivity::Working,
        quiet_since_unix_ms: Some(1_700_000_000_000),
        ..runtime_state(AgentRuntimeAttention::None)
    };
    let wire = serde_json::to_value(project_agent_runtime_state(state)).unwrap();
    assert_eq!(wire["quietSinceUnixMs"], 1_700_000_000_000_u64);
    assert!(wire.get("progress").is_none());
}

#[test]
fn agent_runtime_state_projection_says_when_the_attention_began() {
    let projected = |attention_since_unix_ms| {
        serde_json::to_value(project_agent_runtime_state(AgentRuntimeStateDescriptor {
            attention_id: Some("attention-9".into()),
            attention_since_unix_ms,
            ..runtime_state(AgentRuntimeAttention::ApprovalRequired)
        }))
        .unwrap()
    };
    assert_eq!(
        projected(Some(1_700_000_000_000))["attentionSinceUnixMs"],
        1_700_000_000_000_u64
    );
    // An older Host doesn't say.
    assert!(projected(None).get("attentionSinceUnixMs").is_none());
}

#[test]
fn agent_runtime_state_projection_says_why_the_turn_failed() {
    let projected = |turn_failure| {
        serde_json::to_value(project_agent_runtime_state(AgentRuntimeStateDescriptor {
            attention_id: Some("attention-9".into()),
            turn_failure,
            ..runtime_state(AgentRuntimeAttention::Error)
        }))
        .unwrap()
    };
    assert_eq!(
        projected(Some(hmux_session_protocol::AgentTurnFailure::RateLimit))["turnFailure"],
        "rate_limit"
    );
    // An older Host doesn't say.
    assert!(projected(None).get("turnFailure").is_none());
}

#[test]
fn agent_runtime_state_projection_carries_the_sign_in_gate() {
    let projected = project_agent_runtime_state(AgentRuntimeStateDescriptor {
        attention_id: Some("attention-9".into()),
        startup_gate: Some(hmux_client::AgentStartupGate::Login),
        ..runtime_state(AgentRuntimeAttention::InputRequired)
    });
    assert_eq!(
        serde_json::to_value(projected).unwrap()["startupGate"],
        "login"
    );
}

#[test]
fn agent_runtime_state_projection_carries_the_prompts_unsent_input_holds() {
    let projected = project_agent_runtime_state(AgentRuntimeStateDescriptor {
        held_prompts: Some(hmux_session_protocol::HeldAgentPromptsProjection {
            count: 3,
            since_unix_ms: 1_700_000_000_000,
            opened_by_enter: false,
            draft: Some(hmux_session_protocol::HeldDraftProjection {
                revision: 4,
                preview: "unsent text".into(),
            }),
            senders: vec![
                hmux_session_protocol::HeldMessageSender {
                    agent_id: Some("agent-lead".into()),
                    label: None,
                    decision_answer: false,
                    messages: 2,
                },
                hmux_session_protocol::HeldMessageSender {
                    agent_id: None,
                    label: None,
                    decision_answer: true,
                    messages: 1,
                },
            ],
        }),
        ..runtime_state(AgentRuntimeAttention::None)
    });
    assert_eq!(
        serde_json::to_value(projected).unwrap()["heldPrompts"],
        serde_json::json!({
            "count": 3,
            "sinceUnixMs": 1_700_000_000_000_u64,
            "senders": [
                { "agentId": "agent-lead", "messages": 2 },
                { "decisionAnswer": true, "messages": 1 },
            ],
        }),
        "session listings carry the count and who sent the messages, never the person's \
         unsent text"
    );

    let opened = project_agent_runtime_state(AgentRuntimeStateDescriptor {
        held_prompts: Some(hmux_session_protocol::HeldAgentPromptsProjection {
            count: 1,
            since_unix_ms: 1_700_000_000_000,
            opened_by_enter: true,
            draft: None,
            senders: Vec::new(),
        }),
        ..runtime_state(AgentRuntimeAttention::None)
    });
    assert_eq!(
        serde_json::to_value(opened).unwrap()["heldPrompts"],
        serde_json::json!({
            "count": 1,
            "sinceUnixMs": 1_700_000_000_000_u64,
            "openedByEnter": true,
        })
    );
}

#[test]
fn agent_runtime_state_projection_names_only_the_input_reasons_it_knows() {
    let projected = |input_reason| {
        serde_json::to_value(project_agent_runtime_state(AgentRuntimeStateDescriptor {
            attention_id: Some("attention-9".into()),
            input_reason,
            ..runtime_state(AgentRuntimeAttention::InputRequired)
        }))
        .unwrap()
    };
    assert_eq!(
        projected(Some(
            hmux_session_protocol::AgentInputReason::TerminalDialog
        ))["inputReason"],
        "terminal_dialog"
    );
    assert_eq!(
        projected(Some(hmux_session_protocol::AgentInputReason::HeldPrompts))["inputReason"],
        "held_prompts"
    );
    for unknown in [None, Some(hmux_session_protocol::AgentInputReason::Unknown)] {
        assert!(projected(unknown).get("inputReason").is_none());
    }
}

#[test]
fn provider_conversation_projection_preserves_complete_fence_and_opaque_identity() {
    let projected =
        project_provider_conversation_identity(ProviderConversationIdentityDescriptor {
            session_id: "session-1".into(),
            workspace_id: "workspace-1".into(),
            runner_principal: "local-user".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: "4".into(),
            host_instance_id: "host-1".into(),
            terminal_epoch: "terminal-1".into(),
            revision: "2".into(),
            observed_through_output_seq: "42".into(),
            provider_id: "codex".into(),
            conversation_id: "conversation:opaque-1".into(),
            source: ProviderConversationIdentitySource::ProviderEvent,
        });

    assert_eq!(projected.session_id, "session-1");
    assert_eq!(projected.workspace_id, "workspace-1");
    assert_eq!(projected.channel_epoch, "4");
    assert_eq!(projected.host_instance_id, "host-1");
    assert_eq!(projected.terminal_epoch, "terminal-1");
    assert_eq!(projected.revision, "2");
    assert_eq!(projected.observed_through_output_seq, "42");
    assert_eq!(projected.conversation_id, "conversation:opaque-1");
    assert_eq!(projected.source, "provider_event");
}

#[test]
fn observer_identifiers_are_bounded() {
    assert!(validate_identifier("id", "pane-1").is_ok());
    assert!(validate_identifier("id", &"x".repeat(256)).is_ok());
    assert!(validate_identifier("id", "").is_err());
    assert!(validate_identifier("id", "pane\n1").is_err());
    assert!(validate_identifier("id", &"x".repeat(257)).is_err());
}

#[test]
fn persistence_failure_projects_without_a_fallback_action() {
    let receipt = project_receipt(
        SessionRetirementReceipt {
            request_id: "request-1".to_string(),
            state: SessionRetirementReceiptState::SessionPreserved,
            reason: Some(SessionRetirementReceiptReason::PersistenceUnavailable),
            policy: None,
        },
        None,
    );
    assert_eq!(receipt.reason.as_deref(), Some("persistence_unavailable"));
    assert_eq!(receipt.policy, None);
}

#[test]
fn departure_receipt_serializes_the_tauri_contract_without_protocol_names() {
    let receipt = project_receipt(
        SessionRetirementReceipt {
            request_id: "request-1".to_string(),
            state: SessionRetirementReceiptState::RetirementArmed,
            reason: None,
            policy: Some(
                SessionRetirementPolicy::AfterGracefulLastClientDepartureV1 {
                    grace_period_ms: 2_000,
                },
            ),
        },
        None,
    );

    assert_eq!(
        serde_json::to_value(receipt).unwrap(),
        serde_json::json!({
            "state": "retirement_armed",
            "policy": {
                "kind": "after_graceful_last_client_departure_v1",
                "gracePeriodMs": 2_000
            }
        })
    );
}
