//! A question or approval the provider reported, left in the terminal with
//! no report of its own (see `provider_prompt`). Claude Code runs no hook
//! when Escape denies its permission prompt (#1582), whether the person
//! pressed it or the Host wrote it as the deny answer, nor when Escape
//! interrupts the tool it approved (#1584): only its program status moves,
//! from `blocked` (or from `working` after the approval) to `idle`.
use super::*;
use crate::local_protocol::{AgentStartupGate, ProgramStatusState};

const WORKING: &[u8] = b"\x1b]7501;state=working:app=claude-code\x07";
const PERMISSION: &[u8] = b"\x1b]7501;state=blocked:kind=permission:app=claude-code\x07";
const QUESTION: &[u8] = b"\x1b]7501;state=blocked:kind=question:app=claude-code\x07";
const IDLE: &[u8] = b"\x1b]7501;state=idle:app=claude-code\x07";
const DONE: &[u8] = b"\x1b]7501;state=done:app=claude-code\x07";

/// A provider in a turn, with its program working.
fn in_a_turn() -> TerminalReplay {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        ))
        .unwrap();
    replay.ingest_output(WORKING).unwrap();
    replay
}

/// The provider reports that it asks `attention`. Returns what the Host
/// publishes.
fn report_prompt(
    replay: &mut TerminalReplay,
    attention: AgentRuntimeAttention,
) -> AgentRuntimeStateProjection {
    applied(
        replay
            .apply_agent_state_report(state_report(
                AgentRuntimeActivity::Waiting,
                attention,
                false,
            ))
            .unwrap(),
    )
}

fn report_approval(replay: &mut TerminalReplay) -> AgentRuntimeStateProjection {
    report_prompt(replay, AgentRuntimeAttention::ApprovalRequired)
}

/// A provider in a turn that reported `attention`, with the dialog the
/// program reports open for it (`dialog`). Returns the attention's name.
fn asked(attention: AgentRuntimeAttention, dialog: &[u8]) -> (TerminalReplay, String) {
    let mut replay = in_a_turn();
    let asked = report_prompt(&mut replay, attention);
    replay.ingest_output(dialog).unwrap();
    (replay, asked.attention_id.expect("the attention is named"))
}

fn approval_asked() -> (TerminalReplay, String) {
    asked(AgentRuntimeAttention::ApprovalRequired, PERMISSION)
}

/// The Host writes an approval's answer (Escape to deny, a digit to
/// approve) for a chat card or the phone: key input, and a key that inserts
/// nothing.
fn answer_through_the_host(replay: &mut TerminalReplay) {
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
fn a_dismissed_approval_ends_when_the_program_is_idle() {
    for (deny, how) in [
        (answer_through_the_host as fn(&mut TerminalReplay), "host"),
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
fn a_dismissed_question_ends_when_the_program_is_idle() {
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
    let attention_id = report_approval(&mut replay).attention_id.unwrap();
    assert_ne!(attention_id, question_id, "the approval is a new attention");
    replay.ingest_output(PERMISSION).unwrap();
    replay.ingest_output(IDLE).unwrap();
    assert_still_asked(&replay, &attention_id);
}

/// An approval the program works past was answered: its keys no longer go
/// to it, but its attention stands until the provider reports. A turn the
/// program finishes, straight from the dialog or after the work, is the
/// provider's to report, and its completion ends the episode and counts.
#[test]
fn an_approval_whose_turn_finishes_waits_for_the_providers_report() {
    for program in [&[WORKING, DONE][..], &[DONE]] {
        let (mut replay, attention_id) = approval_asked();
        answer_through_the_host(&mut replay);
        for status in program {
            replay.ingest_output(status).unwrap();
            let state = replay.agent_runtime_state().unwrap();
            assert_eq!(state.attention_id.as_deref(), Some(attention_id.as_str()));
            assert!(!replay.has_open_provider_prompt(), "the keys answered it");
        }
        let completed = applied(
            replay
                .apply_agent_state_report(state_report(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::None,
                    true,
                ))
                .unwrap(),
        );
        assert_eq!(
            (
                completed.attention,
                completed.attention_id,
                completed.turn_completed_count
            ),
            (AgentRuntimeAttention::None, None, 1)
        );
    }
}

/// The person approves, and presses Escape while the approved tool runs
/// (#1584): the program goes from `working` to `idle` and the provider
/// reports nothing. The idle reports of the episode change none of that,
/// and the episode ends once the program is idle, as for a dismissed
/// prompt, with no turn counted.
#[test]
fn an_approval_whose_work_is_interrupted_ends_when_the_program_is_idle() {
    let (mut replay, attention_id) = approval_asked();
    answer_through_the_host(&mut replay);
    replay.ingest_output(WORKING).unwrap();
    replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            false,
        ))
        .unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.attention_id.as_deref(), Some(attention_id.as_str()));
    assert!(!replay.has_open_provider_prompt());

    escape_in_the_terminal(&mut replay);
    let ended = replay
        .ingest_output(IDLE)
        .unwrap()
        .agent_runtime_state
        .expect("the ended episode is published");
    assert_eq!(
        (
            ended.activity,
            ended.attention,
            ended.attention_id.as_deref(),
            ended.turn_completed_count,
        ),
        (
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            None,
            0
        )
    );
    assert!(!replay.attention_response_admitted(&attention_id));
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
}

/// What the Host shows once the person interrupted the turn that asked: the
/// provider waits with no attention and no turn counted, nothing answers the
/// old request, and a sender's prompt is admitted.
fn assert_ended_by_the_interrupt(replay: &TerminalReplay, case: &str) {
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (
            state.activity,
            state.attention,
            state.attention_id.as_deref(),
            state.approval_request.is_some(),
            state.turn_completed_count,
        ),
        (
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            None,
            false,
            0
        ),
        "{case}"
    );
    assert!(!replay.has_open_provider_prompt(), "{case}");
    assert_eq!(admission(replay), AgentPromptAdmission::Eligible, "{case}");
}

/// The person's own hook approves the request (#1595), so no key reaches the
/// dialog: the program closes it by itself, before or after the provider's
/// report of it arrives, or never draws it. The approval stands while the
/// approved tool runs, and ends once the person's Escape interrupted that
/// tool and the program is idle.
#[test]
fn an_approval_a_hook_answered_ends_when_its_work_is_interrupted() {
    for (before_the_report, after_the_report, case) in [
        (
            &[PERMISSION, WORKING][..],
            &[][..],
            "closed before the report",
        ),
        (&[PERMISSION], &[WORKING], "closed after the report"),
        (&[], &[], "never drawn"),
    ] {
        let mut replay = in_a_turn();
        for status in before_the_report {
            replay.ingest_output(status).unwrap();
        }
        let attention_id = report_approval(&mut replay).attention_id.expect(case);
        for status in after_the_report {
            replay.ingest_output(status).unwrap();
        }
        assert_still_asked(&replay, &attention_id);

        escape_in_the_terminal(&mut replay);
        replay.ingest_output(IDLE).unwrap();
        assert_ended_by_the_interrupt(&replay, case);
        assert!(!replay.attention_response_admitted(&attention_id), "{case}");
    }
}

/// The provider's report takes a moment to arrive, and the person's Escape
/// can interrupt the approved tool within it. The request is then over as
/// soon as the program is idle, whether the report or the idle comes first.
#[test]
fn an_approval_reported_after_the_interrupt_ends_when_the_program_is_idle() {
    for idle_before_the_report in [true, false] {
        let mut replay = in_a_turn();
        replay.ingest_output(PERMISSION).unwrap();
        replay.ingest_output(WORKING).unwrap();
        escape_in_the_terminal(&mut replay);
        let case = if idle_before_the_report {
            replay.ingest_output(IDLE).unwrap();
            let reported = report_approval(&mut replay);
            assert_eq!(
                reported.attention,
                AgentRuntimeAttention::None,
                "a request that is over is never published"
            );
            "idle, then the report"
        } else {
            let attention_id = report_approval(&mut replay).attention_id.unwrap();
            assert_still_asked(&replay, &attention_id);
            replay.ingest_output(IDLE).unwrap();
            "the report, then idle"
        };
        assert_ended_by_the_interrupt(&replay, case);
    }
}

/// An Escape that closed a menu interrupts nothing: the turn goes on, and
/// the approval it then asks for waits for the person, who can still answer
/// it from anywhere.
#[test]
fn an_approval_asked_after_an_escape_that_interrupted_nothing_waits() {
    let mut replay = in_a_turn();
    escape_in_the_terminal(&mut replay);
    replay.ingest_output(PERMISSION).unwrap();
    let attention_id = report_approval(&mut replay).attention_id.unwrap();
    assert_still_asked(&replay, &attention_id);
    assert!(replay.attention_response_admitted(&attention_id));
}

/// Work that stops with no key input since the prompt was raised was not
/// stopped by the person: the provider's reports say what that was.
#[test]
fn work_that_stops_by_itself_ends_no_prompt() {
    let (mut replay, attention_id) = approval_asked();
    replay.ingest_output(WORKING).unwrap();
    replay.ingest_output(IDLE).unwrap();
    assert_still_asked(&replay, &attention_id);
    assert!(replay.attention_response_admitted(&attention_id));
}

/// Rest without a dialog the program reported open closes nothing, so it
/// cannot end a prompt that dialog would have been.
#[test]
fn a_rest_after_no_reported_dialog_ends_nothing() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay.ingest_output(IDLE).unwrap();
    let attention_id = report_approval(&mut replay).attention_id.unwrap();
    escape_in_the_terminal(&mut replay);
    replay
        .ingest_output(b"\x1b]7501;state=idle:msg=YWdhaW4=:app=claude-code\x07")
        .unwrap();
    assert_still_asked(&replay, &attention_id);
}

/// A gate such as the sign-in ends only when the provider reports it moved
/// past it: an Escape that leaves the sign-in screen, or that interrupted
/// the turn before the gate was reported, signs nobody in.
#[test]
fn a_dismissed_gate_waits_for_the_providers_report() {
    for escape_before_the_report in [false, true] {
        let mut replay = in_a_turn();
        if escape_before_the_report {
            escape_in_the_terminal(&mut replay);
            replay.ingest_output(IDLE).unwrap();
        }
        let mut gate = state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::InputRequired,
            false,
        );
        gate.startup_gate = Some(AgentStartupGate::Login);
        let asked = applied(replay.apply_agent_state_report(gate).unwrap());
        if !escape_before_the_report {
            replay
                .ingest_output(b"\x1b]7501;state=blocked:kind=auth:app=claude-code\x07")
                .unwrap();
            escape_in_the_terminal(&mut replay);
            replay.ingest_output(IDLE).unwrap();
        }
        let state = replay.agent_runtime_state().unwrap();
        assert!(asked.attention_id.is_some());
        assert_eq!(state.attention_id, asked.attention_id);
        assert_eq!(state.startup_gate, Some(AgentStartupGate::Login));
    }
}
