//! A question or approval the provider reported, dismissed in the terminal
//! with no report of its own (#1582). Claude Code runs no hook when Escape
//! denies its permission prompt, whether the person pressed it or the Host
//! wrote it as the deny answer: only its program status moves from `blocked`
//! straight to `idle`.
use super::*;
use crate::local_protocol::{AgentStartupGate, ProgramStatusState};

const WORKING: &[u8] = b"\x1b]7501;state=working:app=claude-code\x07";
const PERMISSION: &[u8] = b"\x1b]7501;state=blocked:kind=permission:app=claude-code\x07";
const QUESTION: &[u8] = b"\x1b]7501;state=blocked:kind=question:app=claude-code\x07";
const IDLE: &[u8] = b"\x1b]7501;state=idle:app=claude-code\x07";

/// A provider in a turn that reported `attention`, with the dialog the
/// program reports open for it (`dialog`). Returns the attention's name.
fn asked(attention: AgentRuntimeAttention, dialog: &[u8]) -> (TerminalReplay, String) {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        ))
        .unwrap();
    replay.ingest_output(WORKING).unwrap();
    let asked = applied(
        replay
            .apply_agent_state_report(state_report(
                AgentRuntimeActivity::Waiting,
                attention,
                false,
            ))
            .unwrap(),
    );
    replay.ingest_output(dialog).unwrap();
    (replay, asked.attention_id.expect("the attention is named"))
}

fn approval_asked() -> (TerminalReplay, String) {
    asked(AgentRuntimeAttention::ApprovalRequired, PERMISSION)
}

/// The Host writes the deny answer (Escape) for a chat card or the phone:
/// key input, and a key that inserts nothing.
fn deny_through_the_host(replay: &mut TerminalReplay) {
    replay.record_controller_key_input();
    replay.record_controller_non_inserting_key().unwrap();
}

/// The person presses Escape in the terminal.
fn escape_in_the_terminal(replay: &mut TerminalReplay) {
    replay.record_controller_key_input();
    replay.record_controller_interrupt_request().unwrap();
}

fn admission(replay: &TerminalReplay) -> AgentPromptAdmission {
    replay.agent_prompt_admission(&existing_conversation_prompt_target())
}

/// What a still-open prompt looks like: the attention stands under its
/// name, the Host keeps the terminal for the person and admits one answer.
fn assert_still_asked(replay: &TerminalReplay, attention_id: &str) {
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.attention_id.as_deref(), Some(attention_id));
    assert!(replay.has_open_provider_prompt());
    assert_eq!(admission(replay), AgentPromptAdmission::Refused);
}

/// The deny answer or Escape dismissed the prompt and the program went back
/// to its own prompt. The episode ends there: the provider waits with no
/// attention and no turn counted, a second answer refuses, and a sender's
/// prompt is admitted again.
#[test]
fn a_dismissed_approval_ends_when_the_program_rests() {
    for (deny, how) in [
        (deny_through_the_host as fn(&mut TerminalReplay), "host"),
        (escape_in_the_terminal, "terminal"),
    ] {
        let (mut replay, attention_id) = approval_asked();
        deny(&mut replay);
        assert_still_asked(&replay, &attention_id);

        let ended = replay
            .ingest_output(IDLE)
            .unwrap()
            .agent_runtime_state
            .expect("the ended episode is published");
        assert_eq!(
            (
                ended.lifecycle,
                ended.activity,
                ended.attention,
                ended.attention_id.as_deref(),
                ended.approval_request.is_some(),
                ended.turn_completed_count,
                ended.source,
            ),
            (
                AgentRuntimeLifecycle::Running,
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                None,
                false,
                0,
                AgentRuntimeStateSource::ProviderEvent,
            ),
            "denied through the {how}"
        );
        assert_eq!(
            ended.program_status.map(|status| status.state),
            Some(ProgramStatusState::Idle)
        );
        assert!(!replay.has_open_provider_prompt(), "{how}");
        assert!(!replay.attention_response_admitted(&attention_id), "{how}");
        assert_eq!(
            admission(&replay),
            AgentPromptAdmission::Eligible,
            "denied through the {how}"
        );
    }
}

/// A question dismissed the same way ends the same way.
#[test]
fn a_dismissed_question_ends_when_the_program_rests() {
    let (mut replay, attention_id) = asked(AgentRuntimeAttention::InputRequired, QUESTION);
    escape_in_the_terminal(&mut replay);
    replay.ingest_output(IDLE).unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (state.attention, state.attention_id.as_deref()),
        (AgentRuntimeAttention::None, None)
    );
    assert!(!replay.attention_response_admitted(&attention_id));
}

/// Without key input since the prompt was raised, nothing answered it: a
/// program that reports rest over its own dialog only redrew it. Keys that
/// answered an earlier prompt answer nothing the provider asks next.
#[test]
fn a_rest_nobody_answered_ends_nothing() {
    let (mut replay, attention_id) = approval_asked();
    replay.ingest_output(IDLE).unwrap();
    assert_still_asked(&replay, &attention_id);
    assert!(replay.attention_response_admitted(&attention_id));

    let (mut replay, question_id) = asked(AgentRuntimeAttention::InputRequired, QUESTION);
    escape_in_the_terminal(&mut replay);
    assert!(!replay.attention_response_admitted(&question_id));
    replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired,
            false,
        ))
        .unwrap();
    let attention_id = replay
        .agent_runtime_state()
        .and_then(|state| state.attention_id.clone())
        .unwrap();
    assert_ne!(attention_id, question_id, "the approval is a new attention");
    replay.ingest_output(PERMISSION).unwrap();
    replay.ingest_output(IDLE).unwrap();
    assert_still_asked(&replay, &attention_id);
}

/// An approval the program works past was answered: the provider's own
/// reports settle that turn. Its rest after the work closes no dialog.
#[test]
fn an_answer_the_program_works_past_waits_for_the_providers_report() {
    let (mut replay, attention_id) = approval_asked();
    deny_through_the_host(&mut replay);
    replay.ingest_output(WORKING).unwrap();
    replay.ingest_output(IDLE).unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.attention_id.as_deref(), Some(attention_id.as_str()));
    assert_eq!(state.attention, AgentRuntimeAttention::ApprovalRequired);
}

/// Rest without a dialog the program reported open closes nothing, so it
/// cannot end a prompt that dialog would have been.
#[test]
fn a_rest_after_no_reported_dialog_ends_nothing() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay.ingest_output(IDLE).unwrap();
    let asked = applied(
        replay
            .apply_agent_state_report(state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::ApprovalRequired,
                false,
            ))
            .unwrap(),
    );
    let attention_id = asked.attention_id.unwrap();
    escape_in_the_terminal(&mut replay);
    replay
        .ingest_output(b"\x1b]7501;state=idle:msg=YWdhaW4=:app=claude-code\x07")
        .unwrap();
    assert_still_asked(&replay, &attention_id);
}

/// A gate such as the sign-in ends only when the provider reports it moved
/// past it: an Escape that leaves the sign-in screen signs nobody in.
#[test]
fn a_dismissed_gate_waits_for_the_providers_report() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let mut gate = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    gate.startup_gate = Some(AgentStartupGate::Login);
    let asked = applied(replay.apply_agent_state_report(gate).unwrap());
    replay
        .ingest_output(b"\x1b]7501;state=blocked:kind=auth:app=claude-code\x07")
        .unwrap();
    escape_in_the_terminal(&mut replay);
    replay.ingest_output(IDLE).unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.attention_id, asked.attention_id);
    assert_eq!(state.startup_gate, Some(AgentStartupGate::Login));
}
