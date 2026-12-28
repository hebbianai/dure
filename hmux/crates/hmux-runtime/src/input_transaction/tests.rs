mod attention_response;
mod cli_editors;
mod controller_input;
mod draft_resolution;
mod resubmit;

use super::*;
use hmux_host::local_protocol::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeStateSource, AgentTurnFailure,
    ProcessProof, ProviderConversationIdentitySource,
};
use hmux_host::terminal_replay::{
    AgentRuntimeObservation, AgentStateReportObservation, ProviderConversationIdentityObservation,
    TerminalReplayLimits,
};
use hmux_runtime_contract::DraftGuardedInput;
#[cfg(unix)]
use std::io;
use std::time::Instant;
use terminal_state_protocol::{
    AgentPromptInputIntent, ExistingConversationPromptTarget, FreshAgentPromptTarget, InputIntent,
    ProcessObservedFreshAgentPromptTarget, agent_prompt_input_intent, input_intent,
};

fn fence() -> SessionFence {
    SessionFence {
        workspace_id: "workspace".into(),
        session_id: "session".into(),
        runner_principal: "local-user".into(),
        runner_instance: "runner-1".into(),
        channel_epoch: 1,
        host_instance_id: "host-1".into(),
        terminal_epoch: "terminal-1".into(),
    }
}

fn host(bracketed_paste: bool) -> SessionHost {
    let fence = fence();
    let mut host = SessionHost::new(
        fence.clone(),
        ProcessProof {
            process_id: 11,
            start_marker: "provider-start".into(),
        },
        24,
        80,
        TerminalReplayLimits::default(),
        2,
    )
    .unwrap();
    if bracketed_paste {
        host.ingest_output(&fence, b"\x1b[?2004h").unwrap();
    }
    host
}

fn ready_host(bracketed_paste: bool) -> SessionHost {
    let fence = fence();
    let mut host = host(bracketed_paste);
    host.observe_provider_conversation_identity(
        &fence,
        ProviderConversationIdentityObservation::new(
            "codex",
            "conversation-1",
            ProviderConversationIdentitySource::ProviderEvent,
        ),
    )
    .unwrap();
    host.observe_agent_runtime_state(
        &fence,
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
    )
    .unwrap();
    host
}

fn fresh_prompt(prompt: &[u8]) -> InputIntent {
    InputIntent {
        intent: Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
            utf8: prompt.to_vec(),
            admission_wait_ms: 0,
            hold_until_admitted: false,
            target: Some(agent_prompt_input_intent::Target::FreshAgent(
                FreshAgentPromptTarget {},
            )),
        })),
    }
}

fn existing_prompt(prompt: &[u8], conversation_id: &str) -> InputIntent {
    InputIntent {
        intent: Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
            utf8: prompt.to_vec(),
            admission_wait_ms: 0,
            hold_until_admitted: false,
            target: Some(agent_prompt_input_intent::Target::ExistingConversation(
                ExistingConversationPromptTarget {
                    expected_provider_id: "codex".into(),
                    expected_conversation_id: conversation_id.into(),
                    accepts_input_while_working: false,
                    limit_hold_until_unix_ms: 0,
                    held_messages: None,
                    own_enter_wait_ms: 0,
                },
            )),
        })),
    }
}

/// A prompt whose provider adapter declares that its prompt takes typed
/// input while a turn runs.
fn while_working_prompt(prompt: &[u8]) -> InputIntent {
    let mut intent = existing_prompt(prompt, "conversation-1");
    if let Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
        target: Some(agent_prompt_input_intent::Target::ExistingConversation(target)),
        ..
    })) = intent.intent.as_mut()
    {
        target.accepts_input_while_working = true;
    }
    intent
}

fn process_observed_fresh_prompt(prompt: &[u8]) -> InputIntent {
    InputIntent {
        intent: Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
            utf8: prompt.to_vec(),
            admission_wait_ms: 25,
            hold_until_admitted: false,
            target: Some(
                agent_prompt_input_intent::Target::ProcessObservedFreshAgent(
                    ProcessObservedFreshAgentPromptTarget {},
                ),
            ),
        })),
    }
}

fn legacy_fresh_prompt(prompt: &[u8]) -> InputIntent {
    InputIntent {
        intent: Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
            utf8: prompt.to_vec(),
            admission_wait_ms: 25,
            hold_until_admitted: false,
            target: None,
        })),
    }
}

fn admission(input: &InputIntent) -> InputAdmission {
    InputAdmission::from_validated_structured(
        input.intent.as_ref().unwrap(),
        Some(AgentPromptCapabilitySelection::Targeted),
        true,
        true,
        "codex",
        FencedInputGrants::default(),
    )
    .unwrap()
}

#[test]
fn launcher_observations_never_replace_a_hook_report() {
    use hmux_host::local_protocol::ScreenSnapshotProfile;
    use hmux_runtime_contract::windows_launch::windows_managed_launch_prefix;
    for id in ["claude", "codex"] {
        let mut command = windows_managed_launch_prefix("dure-control-plane", "stable", None);
        command.push(format!("{id}.exe"));
        let launch = crate::direct_launch::windows_program(
            id,
            std::path::Path::new(&command[0]),
            &command[1..],
        );
        let mut host = host(false);
        host.apply_agent_state_report(
            &fence(),
            waiting_report(AgentRuntimeAttention::ApprovalRequired, false),
        )
        .unwrap();
        let state = |host: &SessionHost| {
            host.current_snapshot(ScreenSnapshotProfile::ViewportOnly)
                .unwrap()
                .agent_runtime_state
                .unwrap()
        };
        let reported = state(&host);
        assert_eq!(reported.source, AgentRuntimeStateSource::ProviderEvent);
        launch.observe_agent(&mut host, &fence()).unwrap();
        assert_eq!(state(&host), reported);
    }
}

#[test]
fn a_windows_launcher_waits_for_the_editor_and_rechecks_it_at_the_write() {
    use hmux_host::terminal_replay::AgentPromptAdmission;
    use hmux_runtime_contract::windows_launch::windows_managed_launch_prefix;
    let mut host = host(false);
    let mut command = windows_managed_launch_prefix("dure-control-plane.exe", "stable", None);
    command.push("qwen.exe".into());
    let launch = crate::direct_launch::windows_program(
        "qwen-code",
        std::path::Path::new(&command[0]),
        &command[1..],
    );
    host.observe_direct_agent_launch(&fence()).unwrap();
    launch.observe_agent(&mut host, &fence()).unwrap();
    // It may be at work on the task it was started with, and says nothing.
    // Whoever would stop or replace it at rest finds no state.
    let shows_no_state = |host: &SessionHost| {
        let snapshot = host
            .current_snapshot(hmux_host::local_protocol::ScreenSnapshotProfile::ViewportOnly)
            .unwrap();
        assert_eq!(snapshot.agent_runtime_state, None);
    };
    shows_no_state(&host);
    let input = process_observed_fresh_prompt(b"second message");
    let admission = InputAdmission::from_validated_structured(
        input.intent.as_ref().unwrap(),
        Some(AgentPromptCapabilitySelection::Targeted),
        true,
        false,
        "qwen-code",
        FencedInputGrants::default(),
    )
    .unwrap();
    let (target, _) = admission.agent_prompt().unwrap();
    let readiness = |host: &SessionHost| host.agent_prompt_admission(&fence(), target).unwrap();
    assert_eq!(readiness(&host), AgentPromptAdmission::Pending);

    let rule = "─".repeat(80);
    let editor =
        format!("\x1b[H\x1b[2JFirst answer\r\n{rule}\r\n>   Message\r\n{rule}\x1b[3;3H\x1b[?25h");
    host.ingest_output(&fence(), editor.as_bytes()).unwrap();
    assert_eq!(readiness(&host), AgentPromptAdmission::Eligible);

    let write = |host: &mut SessionHost, writes: &mut Vec<Vec<u8>>| {
        apply_recorded(
            host,
            &mut SubmitScanner::default(),
            PtyInput::Structured(&input),
            admission.clone(),
            writes,
        )
    };
    let mut writes = Vec::new();
    for question in ["Trust this folder?", "Sign in", "Update now?"] {
        let screen = format!("\x1b[H\x1b[2J{question}\r\n>  Yes\r\n   No\x1b[2;3H");
        host.ingest_output(&fence(), screen.as_bytes()).unwrap();
        assert_eq!(readiness(&host), AgentPromptAdmission::Pending);
        assert_eq!(
            write(&mut host, &mut writes),
            InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
        );
        assert!(writes.is_empty());
    }
    host.ingest_output(&fence(), editor.as_bytes()).unwrap();
    assert_eq!(
        write(&mut host, &mut writes),
        InputTransactionOutcome::Written
    );
    assert_eq!(writes, [b"second message\r".to_vec()]);
    shows_no_state(&host);

    // The provider's own report is what makes its state known.
    host.apply_agent_state_report(&fence(), waiting_report(AgentRuntimeAttention::None, false))
        .unwrap();
    let reported = host
        .current_snapshot(hmux_host::local_protocol::ScreenSnapshotProfile::ViewportOnly)
        .unwrap()
        .agent_runtime_state
        .unwrap();
    assert_eq!(reported.source, AgentRuntimeStateSource::ProviderEvent);
}

#[test]
fn process_observed_target_binds_the_host_launch_provider() {
    let input = process_observed_fresh_prompt(b"ship it");
    let parsed = InputAdmission::from_validated_structured(
        input.intent.as_ref().unwrap(),
        Some(AgentPromptCapabilitySelection::Targeted),
        true,
        false,
        "claude",
        FencedInputGrants::default(),
    )
    .unwrap();

    assert!(matches!(
        parsed.agent_prompt(),
        Some((
            hmux_host::terminal_replay::AgentPromptTarget::ProcessObservedFreshAgent {
                expected_provider_id,
            },
            wait,
        )) if expected_provider_id == "claude" && wait == Duration::from_millis(25)
    ));
    assert_eq!(
        InputAdmission::from_validated_structured(
            input.intent.as_ref().unwrap(),
            Some(AgentPromptCapabilitySelection::LegacyFresh),
            true,
            false,
            "claude",
            FencedInputGrants::default(),
        ),
        Err(PROCESS_OBSERVED_AGENT_PROMPT_CAPABILITY),
        "the new target never collapses into the legacy targetless lane"
    );
    assert_eq!(
        InputAdmission::from_validated_structured(
            input.intent.as_ref().unwrap(),
            Some(AgentPromptCapabilitySelection::Targeted),
            false,
            false,
            "claude",
            FencedInputGrants::default(),
        ),
        Err(PROCESS_OBSERVED_AGENT_PROMPT_CAPABILITY),
        "the additive target requires its own negotiated wire capability"
    );
}

#[test]
fn targetless_prompt_normalizes_only_at_the_legacy_capability_boundary() {
    let input = legacy_fresh_prompt(b"ship it");
    let intent = input.intent.as_ref().unwrap();
    assert_eq!(
        InputAdmission::from_validated_structured(
            intent,
            Some(AgentPromptCapabilitySelection::Targeted),
            true,
            false,
            "codex",
            FencedInputGrants::default(),
        ),
        Err(LEGACY_INITIAL_AGENT_PROMPT_CAPABILITY)
    );
    let admission = InputAdmission::from_validated_structured(
        intent,
        Some(AgentPromptCapabilitySelection::LegacyFresh),
        false,
        false,
        "codex",
        FencedInputGrants::default(),
    )
    .unwrap();
    assert!(matches!(
        admission.agent_prompt(),
        Some((hmux_host::terminal_replay::AgentPromptTarget::FreshAgent, wait))
            if wait == Duration::from_millis(25)
    ));
}

#[test]
fn legacy_targetless_prompt_uses_the_same_host_atomic_fresh_transaction() {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    let input = legacy_fresh_prompt(b"ship it");
    let admission = InputAdmission::from_validated_structured(
        input.intent.as_ref().unwrap(),
        Some(AgentPromptCapabilitySelection::LegacyFresh),
        false,
        false,
        "codex",
        FencedInputGrants::default(),
    )
    .unwrap();
    let mut writes = Vec::new();

    let outcome = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        admission,
        |bytes| {
            writes.push(bytes.to_vec());
            PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
        },
    )
    .unwrap();

    assert_eq!(outcome.outcome, InputTransactionOutcome::Written);
    assert_eq!(writes.len(), 1);
    assert!(writes[0].starts_with(b"ship it"));

    let repeated = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        InputAdmission::from_validated_structured(
            input.intent.as_ref().unwrap(),
            Some(AgentPromptCapabilitySelection::LegacyFresh),
            false,
            false,
            "codex",
            FencedInputGrants::default(),
        )
        .unwrap(),
        |bytes| {
            writes.push(bytes.to_vec());
            PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
        },
    )
    .unwrap();
    assert_eq!(
        repeated.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
    assert_eq!(writes.len(), 1);
}

#[test]
fn repeated_initial_admission_invokes_one_compound_writer() {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    let input = fresh_prompt(b"ship it");
    let mut writes = Vec::new();

    let first = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        admission(&input),
        |bytes| {
            writes.push(bytes.to_vec());
            PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
        },
    )
    .unwrap();
    assert_eq!(first.outcome, InputTransactionOutcome::Written);
    assert!(first.admitted_agent_runtime_revision.is_some());
    assert_eq!(writes, [b"ship it\r".to_vec()]);

    host.observe_agent_runtime_state(
        &fence(),
        AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
    )
    .unwrap();
    let second = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        admission(&input),
        |bytes| {
            writes.push(bytes.to_vec());
            PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
        },
    )
    .unwrap();
    assert_eq!(
        second.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
    assert_eq!(writes.len(), 1);
}

#[test]
fn existing_conversation_mismatch_refuses_before_the_writer() {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    let input = existing_prompt(b"wrong conversation", "conversation-2");
    let transaction = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        admission(&input),
        |_| panic!("identity mismatch must be refused before the writer"),
    )
    .unwrap();
    assert_eq!(
        transaction.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
}

#[test]
fn zero_byte_fresh_prompt_failure_is_definite_and_retryable() {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    let input = fresh_prompt(b"ship it");
    let first = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        admission(&input),
        |bytes| {
            PtyWriteOutcome::from_progress(
                bytes.len(),
                0,
                Err(OperationReceiptReason::PtyWriteFailed),
            )
        },
    )
    .unwrap();
    assert_eq!(
        first.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::PtyWriteFailed)
    );
    assert_eq!(first.admitted_agent_runtime_revision, None);

    let mut retried = false;
    let second = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        admission(&input),
        |bytes| {
            retried = true;
            PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
        },
    )
    .unwrap();
    assert_eq!(second.outcome, InputTransactionOutcome::Written);
    assert!(retried);
}

#[test]
fn partial_fresh_prompt_failure_consumes_the_one_shot() {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    let input = fresh_prompt(b"ship it");
    let first = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        admission(&input),
        |bytes| {
            PtyWriteOutcome::from_progress(
                bytes.len(),
                2,
                Err(OperationReceiptReason::PtyWriteFailed),
            )
        },
    )
    .unwrap();
    assert_eq!(
        first.outcome,
        InputTransactionOutcome::Failed(OperationReceiptReason::PtyWriteFailed)
    );
    assert!(first.admitted_agent_runtime_revision.is_some());

    let second = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        admission(&input),
        |_| panic!("a partial prompt must consume fresh authority"),
    )
    .unwrap();
    assert_eq!(
        second.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
}

#[test]
fn zero_byte_existing_prompt_failure_preserves_idle_state_for_retry() {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    let input = existing_prompt(b"continue", "conversation-1");
    let first = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        admission(&input),
        |bytes| {
            PtyWriteOutcome::from_progress(
                bytes.len(),
                0,
                Err(OperationReceiptReason::PtyWriteFailed),
            )
        },
    )
    .unwrap();
    assert_eq!(
        first.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::PtyWriteFailed)
    );
    assert_eq!(first.runtime_state, None);
    assert_eq!(first.admitted_agent_runtime_revision, None);

    let mut retried = false;
    let second = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&input),
        ControllerInputEffect::DraftCapable,
        admission(&input),
        |bytes| {
            retried = true;
            PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
        },
    )
    .unwrap();
    assert_eq!(second.outcome, InputTransactionOutcome::Written);
    assert!(retried);
}

#[test]
fn escape_then_provider_idle_preserves_only_a_real_draft() {
    for structured in [false, true] {
        for had_draft in [false, true] {
            let mut host = ready_host(false);
            let mut scanner = SubmitScanner::default();
            if had_draft {
                host.record_controller_input(&fence()).unwrap();
            }
            host.observe_agent_runtime_state(
                &fence(),
                AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
            )
            .unwrap();
            let escape = InputIntent {
                intent: Some(input_intent::Intent::Key(
                    terminal_state_protocol::KeyInputIntent {
                        key: "Escape".into(),
                        code: "Escape".into(),
                        ..Default::default()
                    },
                )),
            };
            let effect = if structured {
                ControllerInputEffect::from_non_resize_structured(escape.intent.as_ref().unwrap())
                    .unwrap()
            } else {
                ControllerInputEffect::DraftCapable
            };
            let written = apply_input_transaction(
                &mut host,
                &fence(),
                &mut scanner,
                if structured {
                    PtyInput::Structured(&escape)
                } else {
                    PtyInput::Bytes(b"\x1b")
                },
                effect,
                InputAdmission::Ordinary,
                |bytes| PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(())),
            )
            .unwrap();
            assert_eq!(written.outcome, InputTransactionOutcome::Written);
            let idle = host
                .observe_agent_runtime_state(
                    &fence(),
                    AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
                )
                .unwrap()
                .unwrap();
            let stop_fence = hmux_host::local_protocol::ManagedProviderStopQuiescenceFence {
                terminal_epoch: idle.terminal_epoch,
                runtime_revision: idle.revision,
                observed_through_output_seq: idle.observed_through_output_seq,
                ends_scheduled_work: false,
            };
            assert_eq!(
                host.matches_agent_runtime_quiescence(&fence(), &stop_fence)
                    .unwrap(),
                !had_draft,
                "Escape must not create or erase a draft: structured={structured}, had_draft={had_draft}",
            );
        }
    }
}

/// Claude Code runs no hook when a person interrupts a turn with Escape, so
/// the Host would refuse the inbox prompt until the working lease expired. A
/// bare Escape during a provider-reported working turn admits the
/// existing-conversation prompt, whether the client sent the structured key
/// or the lone byte; the prompt's own submit ends the request.
#[test]
fn escape_during_a_provider_working_turn_admits_the_existing_conversation_prompt() {
    for structured in [false, true] {
        let mut host = ready_host(false);
        let mut scanner = SubmitScanner::default();
        host.observe_agent_runtime_state(
            &fence(),
            AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
        )
        .unwrap();
        let prompt = existing_prompt(b"read your inbox", "conversation-1");
        let refused = apply_input_transaction(
            &mut host,
            &fence(),
            &mut scanner,
            PtyInput::Structured(&prompt),
            ControllerInputEffect::DraftCapable,
            admission(&prompt),
            |_| panic!("a working turn must refuse the prompt before its first byte"),
        )
        .unwrap();
        assert_eq!(
            refused.outcome,
            InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
        );

        let escape = InputIntent {
            intent: Some(input_intent::Intent::Key(
                terminal_state_protocol::KeyInputIntent {
                    key: "Escape".into(),
                    code: "Escape".into(),
                    ..Default::default()
                },
            )),
        };
        let (input, effect) = if structured {
            (
                PtyInput::Structured(&escape),
                ControllerInputEffect::from_non_resize_structured(escape.intent.as_ref().unwrap())
                    .unwrap(),
            )
        } else {
            (
                PtyInput::Bytes(b"\x1b"),
                ControllerInputEffect::DraftCapable,
            )
        };
        let written = apply_input_transaction(
            &mut host,
            &fence(),
            &mut scanner,
            input,
            effect,
            InputAdmission::Ordinary,
            |bytes| PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(())),
        )
        .unwrap();
        assert_eq!(written.outcome, InputTransactionOutcome::Written);
        assert!(
            host.has_interrupt_request(&fence()).unwrap(),
            "structured={structured}"
        );

        let mut writes = Vec::new();
        let admitted = apply_input_transaction(
            &mut host,
            &fence(),
            &mut scanner,
            PtyInput::Structured(&prompt),
            ControllerInputEffect::DraftCapable,
            admission(&prompt),
            |bytes| {
                writes.push(bytes.to_vec());
                PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
            },
        )
        .unwrap();
        assert_eq!(
            admitted.outcome,
            InputTransactionOutcome::Written,
            "structured={structured}"
        );
        assert!(admitted.admitted_agent_runtime_revision.is_some());
        let written = writes.concat();
        assert!(
            written
                .windows(b"read your inbox".len())
                .any(|window| window == b"read your inbox")
        );
        assert!(
            !host.has_interrupt_request(&fence()).unwrap(),
            "the prompt's submit starts a turn with its own reports"
        );
        let second = apply_input_transaction(
            &mut host,
            &fence(),
            &mut scanner,
            PtyInput::Structured(&prompt),
            ControllerInputEffect::DraftCapable,
            admission(&prompt),
            |_| panic!("the new turn must wait for its provider acknowledgement"),
        )
        .unwrap();
        assert_eq!(
            second.outcome,
            InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
        );
    }
}

#[test]
fn input_while_working_is_honoured_only_when_negotiated() {
    let prompt = while_working_prompt(b"also check the logs");
    for negotiated in [false, true] {
        let admission = InputAdmission::from_validated_structured(
            prompt.intent.as_ref().unwrap(),
            Some(AgentPromptCapabilitySelection::Targeted),
            true,
            negotiated,
            "codex",
            FencedInputGrants::default(),
        )
        .unwrap();
        assert!(
            matches!(
                admission.agent_prompt(),
                Some((
                    hmux_host::terminal_replay::AgentPromptTarget::ExistingConversation {
                        accepts_input_while_working,
                        ..
                    },
                    _,
                )) if *accepts_input_while_working == negotiated
            ),
            "negotiated={negotiated}"
        );
    }
}

#[test]
fn a_prompt_for_a_provider_that_takes_input_while_working_is_written_during_the_turn() {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    host.observe_agent_runtime_state(
        &fence(),
        AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
    )
    .unwrap();
    let prompt = while_working_prompt(b"also check the logs");
    // Until the program says it is working, a dialog may be open.
    let silent = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&prompt),
        ControllerInputEffect::DraftCapable,
        admission(&prompt),
        |_| panic!("a turn whose program reports nothing must refuse the prompt"),
    )
    .unwrap();
    assert_eq!(
        silent.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
    host.ingest_output(&fence(), b"\x1b]7501;state=working:app=claude-code\x07")
        .unwrap();
    let idle_only = existing_prompt(b"read your inbox", "conversation-1");
    let refused = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&idle_only),
        ControllerInputEffect::DraftCapable,
        admission(&idle_only),
        |_| panic!("an idle-only prompt must wait for the turn to end"),
    )
    .unwrap();
    assert_eq!(
        refused.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );

    let mut writes = Vec::new();
    let admitted = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&prompt),
        ControllerInputEffect::DraftCapable,
        admission(&prompt),
        |bytes| {
            writes.push(bytes.to_vec());
            PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
        },
    )
    .unwrap();
    assert_eq!(admitted.outcome, InputTransactionOutcome::Written);
    assert!(admitted.admitted_agent_runtime_revision.is_some());
    let written = writes.concat();
    assert!(
        written
            .windows(b"also check the logs".len())
            .any(|window| window == b"also check the logs")
    );
    assert!(written.ends_with(b"\r"), "body and submit are one write");

    // Its submit is input the provider has not read yet: a second prompt
    // waits for the provider's next report, as after a person's Enter.
    let second = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&prompt),
        ControllerInputEffect::DraftCapable,
        admission(&prompt),
        |_| panic!("unread submitted input must refuse the next prompt"),
    )
    .unwrap();
    assert_eq!(
        second.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
}

#[test]
fn control_only_write_consumes_fresh_prompt_authority_without_a_draft() {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    let ordinary = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Bytes(b"\x1b[I"),
        ControllerInputEffect::ControlOnly,
        InputAdmission::Ordinary,
        |bytes| PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(())),
    )
    .unwrap();
    assert_eq!(ordinary.outcome, InputTransactionOutcome::Written);
    assert!(ordinary.runtime_state.is_none());

    let initial = fresh_prompt(b"must not write");
    let mut prompt_write_called = false;
    let delivered = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&initial),
        ControllerInputEffect::DraftCapable,
        admission(&initial),
        |bytes| {
            prompt_write_called = true;
            PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
        },
    )
    .unwrap();
    assert_eq!(
        delivered.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
    assert!(!prompt_write_called);
}

#[test]
fn only_a_nonempty_failed_control_write_consumes_fresh_prompt_authority() {
    for bytes_written in [0, 1] {
        let mut host = ready_host(false);
        let mut scanner = SubmitScanner::default();
        let control = apply_input_transaction(
            &mut host,
            &fence(),
            &mut scanner,
            PtyInput::Bytes(b"\x1b[I"),
            ControllerInputEffect::ControlOnly,
            InputAdmission::Ordinary,
            |bytes| {
                PtyWriteOutcome::from_progress(
                    bytes.len(),
                    bytes_written,
                    Err(OperationReceiptReason::PtyWriteFailed),
                )
            },
        )
        .unwrap();
        assert_eq!(
            control.outcome,
            if bytes_written == 0 {
                InputTransactionOutcome::NotWritten(OperationReceiptReason::PtyWriteFailed)
            } else {
                InputTransactionOutcome::Failed(OperationReceiptReason::PtyWriteFailed)
            }
        );

        let initial = fresh_prompt(b"must not cross a damaged control sequence");
        let mut retried = false;
        let delivered = apply_input_transaction(
            &mut host,
            &fence(),
            &mut scanner,
            PtyInput::Structured(&initial),
            ControllerInputEffect::DraftCapable,
            admission(&initial),
            |bytes| {
                retried = true;
                PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
            },
        )
        .unwrap();
        if bytes_written == 0 {
            assert_eq!(delivered.outcome, InputTransactionOutcome::Written);
            assert!(retried);
        } else {
            assert_eq!(
                delivered.outcome,
                InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged,)
            );
            assert!(!retried);
        }
    }
}

#[test]
fn every_non_ready_initial_prompt_refuses_before_the_writer() {
    let input = fresh_prompt(b"must not write");
    let assert_refused = |mut host: SessionHost, expected_fence: SessionFence| {
        let mut scanner = SubmitScanner::default();
        let transaction = apply_input_transaction(
            &mut host,
            &expected_fence,
            &mut scanner,
            PtyInput::Structured(&input),
            ControllerInputEffect::DraftCapable,
            admission(&input),
            |_| panic!("Host refusal must precede the PTY writer"),
        );
        match transaction {
            Ok(transaction) => assert_eq!(
                transaction.outcome,
                InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged,)
            ),
            Err(failure) => assert!(!failure.may_have_written()),
        }
    };

    assert_refused(host(false), fence());

    let mut working = ready_host(false);
    working
        .observe_agent_runtime_state(
            &fence(),
            AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
        )
        .unwrap();
    assert_refused(working, fence());

    for attention in [
        AgentRuntimeAttention::InputRequired,
        AgentRuntimeAttention::ApprovalRequired,
        AgentRuntimeAttention::Error,
    ] {
        let mut host = ready_host(false);
        host.apply_agent_state_report(&fence(), waiting_report(attention, false))
            .unwrap();
        assert_refused(host, fence());
    }

    let stale = SessionFence {
        terminal_epoch: "terminal-stale".into(),
        ..fence()
    };
    assert_refused(ready_host(false), stale);
}

#[test]
fn initial_prompt_encoding_is_one_terminal_mode_aware_payload() {
    for (bracketed_paste, expected) in [
        (false, &b"ship it\r"[..]),
        (true, &b"\x1b[200~ship it\x1b[201~\r"[..]),
    ] {
        let mut host = ready_host(bracketed_paste);
        let mut scanner = SubmitScanner::default();
        let input = fresh_prompt(b"ship it");
        let mut encoded = Vec::new();
        apply_input_transaction(
            &mut host,
            &fence(),
            &mut scanner,
            PtyInput::Structured(&input),
            ControllerInputEffect::DraftCapable,
            admission(&input),
            |bytes| {
                encoded.extend_from_slice(bytes);
                PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
            },
        )
        .unwrap();
        assert_eq!(encoded, expected);
    }
}

#[test]
fn inexact_success_is_not_representable_as_a_complete_write() {
    for reported in [2, 5] {
        let outcome = PtyWriteOutcome::from_progress(4, reported, Ok(()));

        assert_eq!(outcome.bytes_written, reported.min(4));
        assert_eq!(outcome.outcome, Err(OperationReceiptReason::PtyWriteFailed));
    }
}

#[cfg(unix)]
#[test]
fn partial_nonblocking_delivery_retains_exact_prefix_and_failure_certainty() {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    let mut input = PreparedInput::new(
        &mut host,
        &fence(),
        PtyInput::Bytes(b"status\r"),
        ControllerInputEffect::DraftCapable,
        InputAdmission::Ordinary,
    )
    .unwrap();
    let step = input
        .advance(
            &mut host,
            &fence(),
            &mut scanner,
            ProgramStatusRead::Settled,
            |bytes| {
                assert_eq!(bytes, b"status\r");
                PtyWriteOutcome::nonblocking(bytes.len(), Ok(1))
            },
        )
        .unwrap();
    assert!(matches!(step, InputStep::Pending(_)));
    assert_eq!(input.bytes_written(), 1);
    assert_eq!(
        input.failure(OperationReceiptReason::HostExiting),
        InputTransactionOutcome::Failed(OperationReceiptReason::PtyWriteFailed)
    );
    let step = input
        .advance(
            &mut host,
            &fence(),
            &mut scanner,
            ProgramStatusRead::Settled,
            |bytes| {
                assert_eq!(bytes, b"tatus\r");
                PtyWriteOutcome::nonblocking(bytes.len(), Err(io::ErrorKind::WouldBlock.into()))
            },
        )
        .unwrap();
    assert!(matches!(step, InputStep::Pending(_)));
    assert_eq!(input.bytes_written(), 1);
}

#[cfg(unix)]
#[test]
fn a_fresh_prompt_completes_once_across_write_chunks_and_output_mode_changes() {
    let mut host = ready_host(true);
    let mut scanner = SubmitScanner::default();
    let intent = fresh_prompt(b"ship it");
    let mut input = PreparedInput::new(
        &mut host,
        &fence(),
        PtyInput::Structured(&intent),
        ControllerInputEffect::DraftCapable,
        admission(&intent),
    )
    .unwrap();
    let mut written = Vec::new();
    let step = input
        .advance(
            &mut host,
            &fence(),
            &mut scanner,
            ProgramStatusRead::Settled,
            |bytes| {
                written.extend_from_slice(&bytes[..1]);
                PtyWriteOutcome::nonblocking(bytes.len(), Ok(1))
            },
        )
        .unwrap();
    assert!(matches!(step, InputStep::Pending(_)));
    let admitted = input.admitted_revision();
    assert!(admitted.is_some());
    host.ingest_output(&fence(), b"\x1b[?2004l").unwrap();
    let step = input
        .advance(
            &mut host,
            &fence(),
            &mut scanner,
            ProgramStatusRead::Settled,
            |bytes| {
                written.extend_from_slice(bytes);
                PtyWriteOutcome::nonblocking(bytes.len(), Ok(bytes.len()))
            },
        )
        .unwrap();
    let InputStep::Complete(transaction) = step else {
        panic!("input remained pending")
    };
    assert_eq!(transaction.outcome, InputTransactionOutcome::Written);
    assert_eq!(transaction.admitted_agent_runtime_revision, admitted);
    assert_eq!(written, b"\x1b[200~ship it\x1b[201~\r");
    let repeated = apply_input_transaction(
        &mut host,
        &fence(),
        &mut scanner,
        PtyInput::Structured(&intent),
        ControllerInputEffect::DraftCapable,
        admission(&intent),
        |_| panic!("a consumed fresh prompt must not write twice"),
    )
    .unwrap();
    assert_eq!(
        repeated.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
}

#[cfg(unix)]
#[test]
fn existing_conversation_prompt_names_a_draft_typed_before_its_first_byte() {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    let intent = existing_prompt(b"read your inbox", "conversation-1");
    let mut input = PreparedInput::new(
        &mut host,
        &fence(),
        PtyInput::Structured(&intent),
        ControllerInputEffect::DraftCapable,
        admission(&intent),
    )
    .unwrap();
    assert!(matches!(
        input
            .advance(
                &mut host,
                &fence(),
                &mut scanner,
                ProgramStatusRead::Settled,
                |bytes| {
                    PtyWriteOutcome::nonblocking(bytes.len(), Err(io::ErrorKind::WouldBlock.into()))
                }
            )
            .unwrap(),
        InputStep::Pending(_)
    ));
    host.record_controller_input(&fence()).unwrap();
    let InputStep::Complete(transaction) = input
        .advance(
            &mut host,
            &fence(),
            &mut scanner,
            ProgramStatusRead::Settled,
            |_| panic!("a prompt must never merge into a person's draft"),
        )
        .unwrap()
    else {
        panic!("refusal remained pending")
    };
    assert_eq!(
        transaction.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft)
    );
    assert_eq!(input.bytes_written(), 0);
}

#[cfg(unix)]
#[test]
fn zero_byte_wait_rechecks_prompt_authority_before_delivery() {
    let mut host = ready_host(false);
    let mut scanner = SubmitScanner::default();
    let intent = fresh_prompt(b"ship it");
    let mut input = PreparedInput::new(
        &mut host,
        &fence(),
        PtyInput::Structured(&intent),
        ControllerInputEffect::DraftCapable,
        admission(&intent),
    )
    .unwrap();
    assert!(matches!(
        input
            .advance(
                &mut host,
                &fence(),
                &mut scanner,
                ProgramStatusRead::Settled,
                |bytes| {
                    PtyWriteOutcome::nonblocking(bytes.len(), Err(io::ErrorKind::WouldBlock.into()))
                }
            )
            .unwrap(),
        InputStep::Pending(_)
    ));
    host.record_controller_input(&fence()).unwrap();
    let InputStep::Complete(transaction) = input
        .advance(
            &mut host,
            &fence(),
            &mut scanner,
            ProgramStatusRead::Settled,
            |_| panic!("changed prompt authority must reject before delivery"),
        )
        .unwrap()
    else {
        panic!("refusal remained pending")
    };
    assert_eq!(
        transaction.outcome,
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
    assert_eq!(input.bytes_written(), 0);
}

fn draft_guarded(text: &[u8], submit: bool) -> InputIntent {
    draft_guarded_with_keys(text, &[], submit)
}

/// The same, over the person's unsubmitted draft (`--ignore-draft`).
fn over_draft(text: &[u8], submit: bool) -> InputIntent {
    let mut input = draft_guarded(text, submit);
    if let Some(input_intent::Intent::DraftGuarded(guarded)) = input.intent.as_mut() {
        guarded.over_draft = true;
    }
    input
}

fn draft_guarded_with_keys(text: &[u8], keys: &[&str], submit: bool) -> InputIntent {
    InputIntent {
        intent: Some(input_intent::Intent::DraftGuarded(
            terminal_state_protocol::DraftGuardedInputIntent {
                utf8: text.to_vec(),
                submit,
                admission_wait_ms: 0,
                keys: keys
                    .iter()
                    .map(|key| terminal_state_protocol::KeyInputIntent {
                        key: (*key).into(),
                        code: (*key).into(),
                        modifiers: 0,
                        repeat: false,
                    })
                    .collect(),
                over_draft: false,
            },
        )),
    }
}

fn guarded_admission(input: &InputIntent) -> InputAdmission {
    InputAdmission::from_validated_structured(
        input.intent.as_ref().unwrap(),
        None,
        false,
        false,
        "codex",
        FencedInputGrants {
            draft_guarded: DraftGuardedInput::Granted(
                hmux_runtime_contract::DraftGuardExtensions {
                    keys: true,
                    over_draft: true,
                },
            ),
            ..FencedInputGrants::default()
        },
    )
    .unwrap()
}

fn apply_recorded(
    host: &mut SessionHost,
    scanner: &mut SubmitScanner,
    input: PtyInput<'_>,
    admission: InputAdmission,
    writes: &mut Vec<Vec<u8>>,
) -> InputTransactionOutcome {
    apply_input_transaction(
        host,
        &fence(),
        scanner,
        input,
        ControllerInputEffect::DraftCapable,
        admission,
        |bytes| {
            writes.push(bytes.to_vec());
            PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
        },
    )
    .unwrap()
    .outcome
}

#[test]
fn draft_guarded_input_is_refused_without_a_byte_until_a_person_submits() {
    // Plain shells and provider-reported sessions share the same guard. An
    // agent's prompt may be gone after the Enter, so there a message also
    // waits until the provider reports the turn it started.
    for (mut session, of_an_agent) in [(host(true), false), (ready_host(true), true)] {
        let mut scanner = SubmitScanner::default();
        let mut writes = Vec::new();
        assert_eq!(
            apply_recorded(
                &mut session,
                &mut scanner,
                PtyInput::Bytes(b"and a shorter cycle ("),
                InputAdmission::Ordinary,
                &mut writes,
            ),
            InputTransactionOutcome::Written
        );

        let report = draft_guarded(b"lane report", true);
        assert_eq!(
            apply_recorded(
                &mut session,
                &mut scanner,
                PtyInput::Structured(&report),
                guarded_admission(&report),
                &mut writes,
            ),
            InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft)
        );
        assert_eq!(writes, vec![b"and a shorter cycle (".to_vec()]);
        assert!(session.unsent_text_holds_prompts(&fence()).unwrap());

        assert_eq!(
            apply_recorded(
                &mut session,
                &mut scanner,
                PtyInput::Bytes(b"10 seconds)\r"),
                InputAdmission::Ordinary,
                &mut writes,
            ),
            InputTransactionOutcome::Written
        );
        assert!(!session.unsent_text_holds_prompts(&fence()).unwrap());
        if of_an_agent {
            assert_eq!(
                apply_recorded(
                    &mut session,
                    &mut scanner,
                    PtyInput::Structured(&report),
                    guarded_admission(&report),
                    &mut writes,
                ),
                InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft)
            );
            assert_eq!(writes.last().unwrap(), b"10 seconds)\r");
            let mut turn = waiting_report(AgentRuntimeAttention::None, false);
            turn.activity = AgentRuntimeActivity::Working;
            session.apply_agent_state_report(&fence(), turn).unwrap();
        }
        assert_eq!(
            apply_recorded(
                &mut session,
                &mut scanner,
                PtyInput::Structured(&report),
                guarded_admission(&report),
                &mut writes,
            ),
            InputTransactionOutcome::Written
        );
        assert_eq!(
            writes.last().unwrap(),
            b"\x1b[200~lane report\x1b[201~\r",
            "body and submit are one PTY write"
        );
        assert!(
            !session.unsent_text_holds_prompts(&fence()).unwrap(),
            "the guarded submit leaves no draft behind"
        );
    }
}

/// A provider's plain waiting report. Tests that need another fact set it
/// with struct update syntax, so a new report field changes only this
/// constructor.
fn waiting_report(
    attention: AgentRuntimeAttention,
    turn_completed: bool,
) -> AgentStateReportObservation {
    AgentStateReportObservation {
        progress: None,
        activity: AgentRuntimeActivity::Waiting,
        attention,
        turn_completed,
        turn_completion_id: None,
        causality: None,
        working_ttl_ms: None,
        expected_observation: None,
        background_work: false,
        scheduled_only: false,
        startup_gate: None,
        resolved_startup_gate: None,
        compaction: None,
        approval_request: None,
        question_request: None,
        turn_failure: None,
    }
}

#[test]
fn draft_guarded_input_never_answers_an_open_question_or_approval() {
    for attention in [
        AgentRuntimeAttention::InputRequired,
        AgentRuntimeAttention::ApprovalRequired,
    ] {
        let mut host = ready_host(true);
        let mut scanner = SubmitScanner::default();
        let mut writes = Vec::new();
        host.apply_agent_state_report(&fence(), waiting_report(attention, false))
            .unwrap();
        assert!(!host.unsent_text_holds_prompts(&fence()).unwrap());
        assert!(
            host.input_reserved_within(
                &fence(),
                hmux_host::terminal_replay::DraftGuardScope::Whole
            )
            .unwrap()
        );

        let report = draft_guarded(b"lane report", true);
        assert_eq!(
            apply_recorded(
                &mut host,
                &mut scanner,
                PtyInput::Structured(&report),
                guarded_admission(&report),
                &mut writes,
            ),
            InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft),
            "{attention:?}: an open prompt keeps automation out"
        );
        assert!(writes.is_empty(), "{attention:?}: nothing reached the PTY");

        // An idle notification without attention leaves the prompt open.
        host.apply_agent_state_report(&fence(), waiting_report(AgentRuntimeAttention::None, false))
            .unwrap();
        assert!(
            host.input_reserved_within(
                &fence(),
                hmux_host::terminal_replay::DraftGuardScope::Whole
            )
            .unwrap()
        );

        // Once the turn ends past its prompt, the same send is written.
        host.apply_agent_state_report(&fence(), waiting_report(AgentRuntimeAttention::None, true))
            .unwrap();
        assert!(
            !host
                .input_reserved_within(&fence(), hmux_host::terminal_replay::DraftGuardScope::Whole)
                .unwrap()
        );
        assert_eq!(
            apply_recorded(
                &mut host,
                &mut scanner,
                PtyInput::Structured(&report),
                guarded_admission(&report),
                &mut writes,
            ),
            InputTransactionOutcome::Written,
            "{attention:?}: an answered prompt releases the guard"
        );
        assert_eq!(writes, vec![b"\x1b[200~lane report\x1b[201~\r".to_vec()]);
    }
}

/// `dure send` never types into a dialog the program reports open (OSC 7501
/// `blocked`), on a plain shell as beside a reported agent: Claude Code's
/// auto-mode offer is never reported by a hook, and Enter would confirm its
/// preselected answer. Once the program reports it moved on, the same send
/// is written.
#[test]
fn draft_guarded_input_never_answers_a_dialog_the_program_reports_open() {
    for mut session in [host(true), ready_host(true)] {
        let mut scanner = SubmitScanner::default();
        let mut writes = Vec::new();
        session
            .ingest_output(
                &fence(),
                b"\x1b]7501;state=blocked:kind=question:app=claude-code\x07",
            )
            .unwrap();
        assert!(
            session
                .input_reserved_within(&fence(), hmux_host::terminal_replay::DraftGuardScope::Whole)
                .unwrap()
        );

        let report = draft_guarded(b"lane report", true);
        assert_eq!(
            apply_recorded(
                &mut session,
                &mut scanner,
                PtyInput::Structured(&report),
                guarded_admission(&report),
                &mut writes,
            ),
            InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft),
            "the dialog keeps automation out"
        );
        assert!(writes.is_empty(), "nothing reached the PTY");

        session
            .ingest_output(&fence(), b"\x1b]7501;state=idle:app=claude-code\x07")
            .unwrap();
        assert_eq!(
            apply_recorded(
                &mut session,
                &mut scanner,
                PtyInput::Structured(&report),
                guarded_admission(&report),
                &mut writes,
            ),
            InputTransactionOutcome::Written
        );
        assert_eq!(writes, vec![b"\x1b[200~lane report\x1b[201~\r".to_vec()]);
    }
}

/// A key batch that ends in Enter (`dure send-keys … Down Enter`) is one
/// guarded write: it never answers a dialog the program reports open, so
/// not even its arrow reaches the dialog, and once the program reports it
/// moved on the whole batch is written as one PTY transaction.
#[test]
fn draft_guarded_keys_never_answer_a_dialog_the_program_reports_open() {
    for mut session in [host(true), ready_host(true)] {
        let mut scanner = SubmitScanner::default();
        let mut writes = Vec::new();
        session.ingest_output(&fence(), PROGRAM_BLOCKED).unwrap();

        let keys = draft_guarded_with_keys(b"", &["ArrowDown", "Enter"], false);
        assert_eq!(
            apply_recorded(
                &mut session,
                &mut scanner,
                PtyInput::Structured(&keys),
                guarded_admission(&keys),
                &mut writes,
            ),
            InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft),
            "the dialog keeps automated keys out"
        );
        assert!(writes.is_empty(), "nothing reached the PTY");

        session.ingest_output(&fence(), PROGRAM_IDLE).unwrap();
        assert_eq!(
            apply_recorded(
                &mut session,
                &mut scanner,
                PtyInput::Structured(&keys),
                guarded_admission(&keys),
                &mut writes,
            ),
            InputTransactionOutcome::Written
        );
        assert_eq!(writes, vec![b"\x1b[B\r".to_vec()]);
        assert!(
            !session.unsent_text_holds_prompts(&fence()).unwrap(),
            "the batch's own Enter leaves no draft behind"
        );
    }
}

#[test]
fn a_provider_error_does_not_hold_draft_guarded_input() {
    let mut host = ready_host(true);
    let mut scanner = SubmitScanner::default();
    let mut writes = Vec::new();
    host.apply_agent_state_report(
        &fence(),
        waiting_report(AgentRuntimeAttention::Error, false),
    )
    .unwrap();
    let report = draft_guarded(b"lane report", true);
    assert_eq!(
        apply_recorded(
            &mut host,
            &mut scanner,
            PtyInput::Structured(&report),
            guarded_admission(&report),
            &mut writes,
        ),
        InputTransactionOutcome::Written
    );
}

fn unix_ms_now() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// A message from another agent whose sender knows the provider's limit
/// lasts until `limit_hold_until_unix_ms`, as an inbox wake sends it.
fn agent_message(prompt: &[u8], limit_hold_until_unix_ms: u64) -> InputIntent {
    InputIntent {
        intent: Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
            utf8: prompt.to_vec(),
            admission_wait_ms: 0,
            hold_until_admitted: false,
            target: Some(agent_prompt_input_intent::Target::ExistingConversation(
                ExistingConversationPromptTarget {
                    expected_provider_id: "codex".into(),
                    expected_conversation_id: "conversation-1".into(),
                    accepts_input_while_working: false,
                    limit_hold_until_unix_ms,
                    held_messages: None,
                    own_enter_wait_ms: 0,
                },
            )),
        })),
    }
}

fn host_at_limit(failure: AgentTurnFailure) -> SessionHost {
    let mut host = ready_host(true);
    host.apply_agent_state_report(
        &fence(),
        AgentStateReportObservation {
            turn_failure: Some(failure),
            ..waiting_report(AgentRuntimeAttention::Error, false)
        },
    )
    .unwrap();
    host
}

fn apply_once(
    host: &mut SessionHost,
    intent: &InputIntent,
    admission: InputAdmission,
) -> InputTransactionOutcome {
    apply_recorded(
        host,
        &mut SubmitScanner::default(),
        PtyInput::Structured(intent),
        admission,
        &mut Vec::new(),
    )
}

/// Before the reset its sender declared, a message from another agent is
/// held with its own reason and nothing written. Only that sender, which
/// declared the hold, is told so.
#[test]
fn a_known_provider_limit_holds_a_declared_agent_message() {
    for failure in [AgentTurnFailure::UsageLimit, AgentTurnFailure::RateLimit] {
        let mut host = host_at_limit(failure);
        let message = agent_message(b"read your inbox", unix_ms_now() + 3_600_000);
        assert_eq!(
            apply_recorded(
                &mut host,
                &mut SubmitScanner::default(),
                PtyInput::Structured(&message),
                admission(&message),
                &mut Vec::new(),
            ),
            InputTransactionOutcome::NotWritten(OperationReceiptReason::ProviderLimit),
            "{failure:?}"
        );
    }
}

/// Everything else at a limit is admitted as before: a message whose reset
/// has passed or is unknown, the person's own prompt or keys, the owner's
/// continuation, and a guarded send, whose sender never declares a hold and
/// so never receives a reason an older client cannot read.
#[test]
fn a_provider_limit_holds_nothing_undeclared_or_past_its_reset() {
    let past = agent_message(b"after the reset", unix_ms_now() - 1);
    let unknown = agent_message(b"reset unknown", 0);
    let person = existing_prompt(b"continue", "conversation-1");
    let guarded = draft_guarded(b"lane report", true);
    for (intent, admission) in [
        (&past, admission(&past)),
        (&unknown, admission(&unknown)),
        (&person, admission(&person)),
        (&guarded, guarded_admission(&guarded)),
    ] {
        let mut host = host_at_limit(AgentTurnFailure::RateLimit);
        assert_eq!(
            apply_once(&mut host, intent, admission),
            InputTransactionOutcome::Written
        );
    }
    let mut host = host_at_limit(AgentTurnFailure::RateLimit);
    assert_eq!(
        apply_recorded(
            &mut host,
            &mut SubmitScanner::default(),
            PtyInput::Bytes(b"/login\r"),
            InputAdmission::Ordinary,
            &mut Vec::new(),
        ),
        InputTransactionOutcome::Written
    );
}

/// A draft the person typed before the limit is named instead of the hold,
/// as it is without a limit: the message is counted among those the draft
/// holds, and its sender learns the agent reads it once the draft is sent.
#[test]
fn a_draft_typed_before_the_limit_is_named_instead_of_the_hold() {
    let mut host = ready_host(true);
    let mut scanner = SubmitScanner::default();
    let mut writes = Vec::new();
    assert_eq!(
        apply_recorded(
            &mut host,
            &mut scanner,
            PtyInput::Bytes(b"and then"),
            InputAdmission::Ordinary,
            &mut writes,
        ),
        InputTransactionOutcome::Written
    );
    host.apply_agent_state_report(
        &fence(),
        AgentStateReportObservation {
            turn_failure: Some(AgentTurnFailure::UsageLimit),
            ..waiting_report(AgentRuntimeAttention::Error, false)
        },
    )
    .unwrap();
    let message = agent_message(b"read your inbox", unix_ms_now() + 3_600_000);
    assert_eq!(
        apply_recorded(
            &mut host,
            &mut scanner,
            PtyInput::Structured(&message),
            admission(&message),
            &mut writes,
        ),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft)
    );
}

/// The Unix Host's bounded wait names the hold too: an agent message waits
/// for nothing there and is refused with the limit as its reason.
#[cfg(unix)]
#[test]
fn the_unix_wait_names_a_held_agent_message() {
    use crate::agent_prompt_admission::AgentPromptWaitOutcome;
    use hmux_host::terminal_replay::AgentPromptAdmission;

    let mut host = host_at_limit(AgentTurnFailure::UsageLimit);
    let message = agent_message(b"read your inbox", unix_ms_now() + 3_600_000);
    let message = admission(&message);
    assert_eq!(
        message.host_readiness(&host, &fence()).unwrap(),
        AgentPromptAdmission::Refused
    );
    assert_eq!(
        message.wait_refusal(&mut host, &fence(), AgentPromptWaitOutcome::Refused, false),
        (OperationReceiptReason::ProviderLimit, None)
    );
}

#[test]
fn draft_guarded_text_without_submit_becomes_the_draft_that_guards_the_next_send() {
    let mut host = ready_host(true);
    // At its prompt: behind a message typed before that, other senders wait.
    host.ingest_output(&fence(), PROGRAM_IDLE).unwrap();
    let mut scanner = SubmitScanner::default();
    let mut writes = Vec::new();
    let draft = draft_guarded(b"review me", false);
    assert_eq!(
        apply_recorded(
            &mut host,
            &mut scanner,
            PtyInput::Structured(&draft),
            guarded_admission(&draft),
            &mut writes,
        ),
        InputTransactionOutcome::Written
    );
    assert_eq!(writes, vec![b"\x1b[200~review me\x1b[201~".to_vec()]);

    let report = draft_guarded(b"lane report", true);
    assert_eq!(
        apply_recorded(
            &mut host,
            &mut scanner,
            PtyInput::Structured(&report),
            guarded_admission(&report),
            &mut writes,
        ),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft)
    );
    assert_eq!(
        writes.len(),
        1,
        "a refused guarded write never reaches the PTY"
    );

    // A write over the draft joins it and sends both.
    let report = over_draft(b"lane report", true);
    assert_eq!(
        apply_recorded(
            &mut host,
            &mut scanner,
            PtyInput::Structured(&report),
            guarded_admission(&report),
            &mut writes,
        ),
        InputTransactionOutcome::Written
    );
    assert!(writes.len() > 1, "the write over the draft reached the PTY");
    assert!(
        !host
            .input_reserved_within(&fence(), hmux_host::terminal_replay::DraftGuardScope::Whole)
            .unwrap(),
        "its submit sent the draft with it"
    );
}

/// A write over the draft still waits for a dialog the program reports, as
/// every guarded write does: its Enter would answer it.
#[test]
fn a_write_over_the_draft_is_refused_while_the_program_reports_a_dialog() {
    let mut host = ready_host(true);
    let mut scanner = SubmitScanner::default();
    let mut writes = Vec::new();
    apply_recorded(
        &mut host,
        &mut scanner,
        PtyInput::Bytes(b"half typed"),
        InputAdmission::Ordinary,
        &mut writes,
    );
    host.ingest_output(&fence(), PROGRAM_BLOCKED).unwrap();
    let report = over_draft(b"lane report", true);
    assert_eq!(
        apply_recorded(
            &mut host,
            &mut scanner,
            PtyInput::Structured(&report),
            guarded_admission(&report),
            &mut writes,
        ),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft)
    );
    assert_eq!(writes.len(), 1, "nothing of it reached the PTY");
}

#[test]
fn escape_does_not_release_the_draft_guard() {
    let mut host = ready_host(true);
    let mut scanner = SubmitScanner::default();
    let mut writes = Vec::new();
    apply_recorded(
        &mut host,
        &mut scanner,
        PtyInput::Bytes(b"half typed"),
        InputAdmission::Ordinary,
        &mut writes,
    );
    apply_recorded(
        &mut host,
        &mut scanner,
        PtyInput::Bytes(b"\x1b"),
        InputAdmission::Ordinary,
        &mut writes,
    );
    let report = draft_guarded(b"lane report", true);
    assert_eq!(
        apply_recorded(
            &mut host,
            &mut scanner,
            PtyInput::Structured(&report),
            guarded_admission(&report),
            &mut writes,
        ),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft)
    );
}

#[test]
fn draft_guarded_input_requires_its_negotiated_capability() {
    let report = draft_guarded(b"lane report", true);
    assert_eq!(
        InputAdmission::from_validated_structured(
            report.intent.as_ref().unwrap(),
            Some(AgentPromptCapabilitySelection::Targeted),
            true,
            false,
            "codex",
            FencedInputGrants::default(),
        ),
        Err(hmux_runtime_contract::TERMINAL_DRAFT_GUARDED_INPUT_CAPABILITY)
    );
    let keys = draft_guarded_with_keys(b"", &["Enter"], false);
    assert_eq!(
        InputAdmission::from_validated_structured(
            keys.intent.as_ref().unwrap(),
            None,
            false,
            false,
            "codex",
            FencedInputGrants {
                draft_guarded: DraftGuardedInput::Granted(
                    hmux_runtime_contract::DraftGuardExtensions::default()
                ),
                ..FencedInputGrants::default()
            },
        ),
        Err(hmux_runtime_contract::TERMINAL_DRAFT_GUARDED_KEYS_INPUT_CAPABILITY),
        "keys need their own capability beside the guard"
    );
    let over = over_draft(b"lane report", true);
    let with = |over_draft| FencedInputGrants {
        draft_guarded: DraftGuardedInput::Granted(hmux_runtime_contract::DraftGuardExtensions {
            keys: true,
            over_draft,
        }),
        ..FencedInputGrants::default()
    };
    assert_eq!(
        InputAdmission::from_validated_structured(
            over.intent.as_ref().unwrap(),
            None,
            false,
            false,
            "codex",
            with(false),
        ),
        Err(hmux_runtime_contract::TERMINAL_DRAFT_GUARDED_OVER_DRAFT_INPUT_CAPABILITY),
        "a write over the draft needs its own capability beside the guard"
    );
    assert!(matches!(
        InputAdmission::from_validated_structured(
            over.intent.as_ref().unwrap(),
            None,
            false,
            false,
            "codex",
            with(true),
        ),
        Ok(InputAdmission::DraftGuarded {
            scope: hmux_host::terminal_replay::DraftGuardScope::OverDraft,
            ..
        })
    ));
}

const PROGRAM_BLOCKED: &[u8] = b"\x1b]7501;state=blocked:kind=question:app=claude-code\x07";
const PROGRAM_IDLE: &[u8] = b"\x1b]7501;state=idle:app=claude-code\x07";

/// The person's keys in a dialog the program reports open, each written as
/// its own legacy byte frame after a decision that read the program's status
/// as `read`, then whether a fresh brief is written after the program rests.
fn fresh_brief_after_dialog_keys(
    keys: &[&[u8]],
    read: ProgramStatusRead,
    provider_reports: &[AgentRuntimeObservation],
) -> InputTransactionOutcome {
    let mut session = ready_host(false);
    let mut scanner = SubmitScanner::default();
    let mut writes = Vec::new();
    session.ingest_output(&fence(), PROGRAM_BLOCKED).unwrap();
    for key in keys {
        let mut input = PreparedInput::new(
            &mut session,
            &fence(),
            PtyInput::Bytes(key),
            ControllerInputEffect::DraftCapable,
            InputAdmission::Ordinary,
        )
        .unwrap();
        let step = input
            .advance(&mut session, &fence(), &mut scanner, read, |bytes| {
                PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(()))
            })
            .unwrap();
        assert!(matches!(
            step,
            InputStep::Complete(InputTransaction {
                outcome: InputTransactionOutcome::Written,
                ..
            })
        ));
    }
    for report in provider_reports {
        session
            .observe_agent_runtime_state(&fence(), *report)
            .unwrap();
    }
    session.ingest_output(&fence(), PROGRAM_IDLE).unwrap();
    let brief = fresh_prompt(b"the brief");
    apply_recorded(
        &mut session,
        &mut scanner,
        PtyInput::Structured(&brief),
        admission(&brief),
        &mut writes,
    )
}

/// An arrow choosing an option and a bare Enter answer the dialog and begin
/// no conversation, so the brief is written once the program rests. A second
/// Up and Enter may be a recalled history entry reaching the provider's
/// prompt (#902): a conversation the brief no longer starts.
#[test]
fn keys_that_only_answer_a_dialog_leave_a_fresh_brief_its_attempt() {
    assert_eq!(
        fresh_brief_after_dialog_keys(&[b"\x1b[B", b"\r"], ProgramStatusRead::Settled, &[]),
        InputTransactionOutcome::Written
    );
    assert_eq!(
        fresh_brief_after_dialog_keys(
            &[b"\x1b[B", b"\r", b"\x1b[A", b"\r"],
            ProgramStatusRead::Settled,
            &[]
        ),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
}

/// On a read that proves nothing the dialog may already have closed: the same
/// keys consume the brief's attempt, as any input does.
#[test]
fn keys_decided_on_an_unsettled_read_consume_the_fresh_brief() {
    assert_eq!(
        fresh_brief_after_dialog_keys(&[b"\x1b[B", b"\r"], ProgramStatusRead::Unsettled, &[]),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
}

/// The person's keys as the Windows Host writes them, each `quiet` after the
/// program's last output, then whether a fresh brief is written after the
/// program rests. `status` is what the program last reported before them.
fn fresh_brief_after_windows_keys(
    status: &[u8],
    keys: &[&[u8]],
    quiet: Duration,
) -> InputTransactionOutcome {
    let mut session = ready_host(false);
    let mut scanner = SubmitScanner::default();
    session.ingest_output(&fence(), status).unwrap();
    let last_output = Instant::now();
    for key in keys {
        let prepared = PreparedInput::new(
            &mut session,
            &fence(),
            PtyInput::Bytes(key),
            ControllerInputEffect::DraftCapable,
            InputAdmission::Ordinary,
        )
        .unwrap();
        let written = complete_synchronously(
            prepared,
            &mut session,
            &fence(),
            &mut scanner,
            last_output + quiet,
            |bytes| PtyWriteOutcome::from_progress(bytes.len(), bytes.len(), Ok(())),
        )
        .unwrap();
        assert_eq!(written.outcome, InputTransactionOutcome::Written);
    }
    session.ingest_output(&fence(), PROGRAM_IDLE).unwrap();
    let brief = fresh_prompt(b"the brief");
    apply_recorded(
        &mut session,
        &mut scanner,
        PtyInput::Structured(&brief),
        admission(&brief),
        &mut Vec::new(),
    )
}

/// Longer than a program must be quiet before a key counts as its dialog's.
const QUIET: Duration = Duration::from_millis(300);
const LOST: InputTransactionOutcome =
    InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged);

/// The Windows Host can not apply the provider's output before it writes. Once
/// the program was quiet, its reported dialog is the one a key reached: a
/// number, Enter, or an arrow and Enter answer it, and the brief keeps its
/// attempt (#4363).
#[test]
fn a_windows_answer_to_a_quiet_programs_dialog_keeps_the_fresh_brief() {
    for keys in [
        &[b"1" as &[u8]] as &[&[u8]],
        &[b"\r"],
        &[b"\x1b[B", b"\r"],
        &[b"1", b"\r"],
    ] {
        assert_eq!(
            fresh_brief_after_windows_keys(PROGRAM_BLOCKED, keys, QUIET),
            InputTransactionOutcome::Written,
            "{keys:?}"
        );
    }
}

/// Without that proof the dialog may have closed, so every key consumes the
/// brief's attempt as before: right after output, and while the program
/// reports no dialog, however long it was quiet.
#[test]
fn a_windows_key_without_that_proof_consumes_the_fresh_brief() {
    for keys in [&[b"1" as &[u8]] as &[&[u8]], &[b"\r"], &[b"\x1b[B", b"\r"]] {
        assert_eq!(
            fresh_brief_after_windows_keys(PROGRAM_BLOCKED, keys, Duration::ZERO),
            LOST,
            "right after output: {keys:?}"
        );
        for status in [PROGRAM_IDLE, b"a dialog the program does not report"] {
            assert_eq!(
                fresh_brief_after_windows_keys(status, keys, QUIET),
                LOST,
                "no dialog reported: {keys:?}"
            );
        }
    }
}

/// A prompt of the person's own is never followed by the brief, however quiet
/// the program was: text typed at the prompt, text and Enter in one write, and
/// whatever follows a key that may have closed the dialog before the Host
/// read so, a recalled prompt among it.
#[test]
fn a_windows_prompt_of_the_persons_own_consumes_the_fresh_brief() {
    for keys in [
        &[b"h" as &[u8], b"i", b"\r"] as &[&[u8]],
        &[b"my own"],
        &[b"1\r"],
        &[b"1", b"h"],
        &[b"\r", b"h"],
        &[b"1", b"1"],
        &[b"1", b"\x1b[A", b"\r"],
        &[b"\r", b"\x1b[A", b"\r"],
    ] {
        assert_eq!(
            fresh_brief_after_windows_keys(PROGRAM_BLOCKED, keys, QUIET),
            LOST,
            "{keys:?}"
        );
    }
}

/// A dialog answer the provider then reports a turn for started that turn
/// after all: the dialog had closed. The brief no longer has a fresh agent to
/// brief, even once that turn ends.
#[test]
fn a_dialog_answer_that_started_a_turn_consumes_the_fresh_brief() {
    assert_eq!(
        fresh_brief_after_dialog_keys(
            &[b"\x1b[B", b"\r"],
            ProgramStatusRead::Settled,
            &[
                AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
                AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
            ],
        ),
        InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged)
    );
    assert_eq!(
        fresh_brief_after_dialog_keys(
            &[b"\x1b[B", b"\r"],
            ProgramStatusRead::Settled,
            &[AgentRuntimeObservation::waiting(
                AgentRuntimeStateSource::ProviderEvent
            )],
        ),
        InputTransactionOutcome::Written,
        "a report of rest is no turn"
    );
}

/// Every pass before the first byte settles a sender's write. Any other
/// write settles only while the Host sees a dialog, and only then reads it.
#[cfg(unix)]
#[test]
fn a_write_settles_before_it_decides_on_every_pass_that_wrote_nothing() {
    let guarded = InputAdmission::DraftGuarded {
        wait: Duration::from_secs(1),
        scope: hmux_host::terminal_replay::DraftGuardScope::Whole,
    };
    let not_read = || -> bool { panic!("the Host is read only for a write it may settle") };
    assert!(guarded.settles_before_write(true, not_read));
    assert!(!guarded.settles_before_write(false, not_read));
    assert!(InputAdmission::Ordinary.settles_before_write(true, || true));
    assert!(!InputAdmission::Ordinary.settles_before_write(true, || false));
    assert!(!InputAdmission::Ordinary.settles_before_write(false, not_read));
}

/// A write the settled output still holds back waits only for what remains
/// of its budget, and refuses once that is spent.
#[cfg(unix)]
#[test]
fn a_held_back_write_waits_only_for_what_remains_of_its_budget() {
    let guarded = InputAdmission::DraftGuarded {
        wait: Duration::from_secs(1),
        scope: hmux_host::terminal_replay::DraftGuardScope::Whole,
    };
    assert_eq!(
        guarded.remaining_host_wait(Duration::from_millis(400)),
        Some(Duration::from_millis(600))
    );
    assert_eq!(guarded.remaining_host_wait(Duration::from_secs(1)), None);
    assert_eq!(guarded.remaining_host_wait(Duration::from_secs(2)), None);
    assert_eq!(
        InputAdmission::Ordinary.remaining_host_wait(Duration::ZERO),
        None
    );
}

#[test]
fn a_working_terminal_can_queue_three_messages_without_opening_the_persons_line() {
    let mut host = host(true);
    let mut scanner = SubmitScanner::default();
    let fence = fence();
    host.observe_provider_conversation_identity(
        &fence,
        ProviderConversationIdentityObservation::new(
            "antigravity",
            "conversation-1",
            ProviderConversationIdentitySource::ProviderEvent,
        ),
    )
    .unwrap();
    host.observe_agent_runtime_state(
        &fence,
        AgentRuntimeObservation::working(AgentRuntimeStateSource::ProviderEvent),
    )
    .unwrap();
    host.ingest_output(&fence, b"\x1b]7501;state=working:app=antigravity\x07")
        .unwrap();
    let mut writes = Vec::new();
    let mut shortcut = draft_guarded_with_keys(b"", &["m"], false);
    let Some(input_intent::Intent::DraftGuarded(guarded)) = shortcut.intent.as_mut() else {
        unreachable!()
    };
    guarded.keys[0].code = "KeyM".into();
    guarded.keys[0].modifiers = 2;
    let guard = InputAdmission::from_validated_structured(
        shortcut.intent.as_ref().unwrap(),
        None,
        false,
        false,
        "antigravity",
        FencedInputGrants {
            draft_guarded: DraftGuardedInput::Granted(
                hmux_runtime_contract::DraftGuardExtensions {
                    keys: true,
                    over_draft: false,
                },
            ),
            ..FencedInputGrants::default()
        },
    )
    .unwrap();
    let prompt = |body: &[u8], conversation: &str| {
        let mut prompt = existing_prompt(body, conversation);
        let Some(input_intent::Intent::AgentPrompt(AgentPromptInputIntent {
            target: Some(agent_prompt_input_intent::Target::ExistingConversation(target)),
            ..
        })) = prompt.intent.as_mut()
        else {
            unreachable!()
        };
        target.expected_provider_id = "antigravity".into();
        target.accepts_input_while_working = true;
        prompt
    };
    let mut send = |host: &mut SessionHost, input: &InputIntent, admission| {
        apply_recorded(
            host,
            &mut scanner,
            PtyInput::Structured(input),
            admission,
            &mut writes,
        )
    };
    let refused_key = InputTransactionOutcome::NotWritten(OperationReceiptReason::UnsubmittedDraft);
    assert_eq!(send(&mut host, &shortcut, guard.clone()), refused_key);
    let draw = |host: &mut SessionHost, text: &str| {
        let rule = "─".repeat(80);
        let frame = format!(
            "\x1b[?25h\x1b[H\x1b[2J\x1b[21;1H{rule}\r\n> {text}\r\n{rule}\x1b[22;{}H",
            text.len() + 3,
        );
        host.ingest_output(&fence, frame.as_bytes()).unwrap();
    };
    draw(&mut host, "");
    let mut forwarded = Vec::new();
    let mut queue = Vec::new();
    for body in [b"one", b"two", b"end"] {
        let message = prompt(body, "conversation-1");
        assert_eq!(
            send(&mut host, &message, admission(&message)),
            InputTransactionOutcome::Written
        );
        // The provider can process a key before the preceding paste. It
        // takes the message 15 ms after Enter and only forwards what is
        // already in its queue when it handles the key.
        let enter = Instant::now();
        let mut taken = false;
        draw(&mut host, "");
        loop {
            let elapsed = enter.elapsed();
            if !taken && elapsed >= Duration::from_millis(15) {
                queue.push(body);
                taken = true;
                draw(&mut host, "paste");
            }
            if elapsed >= Duration::from_millis(300) {
                draw(&mut host, "");
            }
            let outcome = send(&mut host, &shortcut, guard.clone());
            if outcome == InputTransactionOutcome::Written {
                forwarded.append(&mut queue);
                assert!(elapsed >= Duration::from_millis(300));
                break;
            }
            assert_eq!(outcome, refused_key);
            assert!(elapsed < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(send(&mut host, &shortcut, guard.clone()), refused_key);
    }
    assert_eq!(forwarded, [b"one", b"two", b"end"]);
    let refused = InputTransactionOutcome::NotWritten(OperationReceiptReason::AgentRuntimeChanged);
    let wrong = prompt(b"wrong", "other");
    assert_eq!(send(&mut host, &wrong, admission(&wrong)), refused);
    let guarded = prompt(b"unsafe", "conversation-1");
    host.ingest_output(
        &fence,
        b"\x1b]7501;state=blocked:kind=question:app=antigravity\x07",
    )
    .unwrap();
    assert_eq!(send(&mut host, &guarded, admission(&guarded)), refused);
    assert_eq!(send(&mut host, &shortcut, guard.clone()), refused_key);
    host.ingest_output(&fence, b"\x1b]7501;state=working:app=antigravity\x07")
        .unwrap();
    host.record_controller_draft_edit(
        &fence,
        hmux_host::terminal_replay::ControllerDraftEdit::inserted("draft"),
        ProgramStatusRead::Settled,
    )
    .unwrap();
    assert!(matches!(
        send(&mut host, &guarded, admission(&guarded)),
        InputTransactionOutcome::NotWritten(_)
    ));
    assert_eq!(send(&mut host, &shortcut, guard), refused_key);
    assert_eq!(writes.len(), 6);
    for pair in writes.chunks_exact(2) {
        assert!(pair[0].ends_with(b"\r"));
        assert_eq!(pair[1], b"\x1bm");
    }
}
