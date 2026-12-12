//! A question or approval the provider reported, left in the terminal with
//! no report of its own (see `provider_prompt`). Claude Code runs no hook
//! when Escape denies its permission prompt (#1582), whether the person
//! pressed it or the Host wrote it as the deny answer, nor when Escape
//! interrupts the tool it approved (#1584) or the person's own hook approved
//! (#1595): only its program status moves, from `blocked` (or from `working`
//! after the approval) to `idle`.
use super::*;
use crate::local_protocol::{
    AgentApprovalChoice, AgentApprovalRequest, AgentStartupGate, AgentStateReportCausality,
    ProgramStatusState,
};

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

/// `report` as event `sequence` of a provider reported through ordered
/// events, as Claude Code's hooks report it.
fn event(sequence: u64, report: AgentStateReportObservation) -> AgentStateReportObservation {
    AgentStateReportObservation {
        causality: Some(AgentStateReportCausality {
            sequence,
            work_id: Some("turn-1".into()),
        }),
        ..report
    }
}

/// A provider reported through ordered events in a turn, with its program
/// working. Its next event is the second.
fn in_a_turn_of_events() -> TerminalReplay {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let working = state_report(
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    replay.apply_agent_state_report(event(1, working)).unwrap();
    replay.ingest_output(WORKING).unwrap();
    replay
}

/// Event `sequence`: the provider asks to run `command`.
fn approval_event(sequence: u64, command: &str) -> AgentStateReportObservation {
    let mut asks = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::ApprovalRequired,
        false,
    );
    asks.approval_request = Some(AgentApprovalRequest {
        tool_name: "Bash".into(),
        summary: command.into(),
        choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
    });
    event(sequence, asks)
}

/// The provider asks in event `sequence`. Returns the attention's name.
fn ask(replay: &mut TerminalReplay, sequence: u64) -> String {
    let asked = applied(
        replay
            .apply_agent_state_report(approval_event(sequence, &format!("command {sequence}")))
            .unwrap(),
    );
    assert_eq!(asked.attention, AgentRuntimeAttention::ApprovalRequired);
    asked.attention_id.expect("the attention is named")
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
    let later = Instant::now() + Duration::from_secs(2);
    replay.ingest_output_at(PERMISSION, later).unwrap();
    replay.ingest_output_at(IDLE, later).unwrap();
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
        let mut replay = in_a_turn_of_events();
        for status in before_the_report {
            replay.ingest_output(status).unwrap();
        }
        let attention_id = ask(&mut replay, 2);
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

/// Where the person's Escape reaches a program that asks, before the
/// provider's report of the request arrives.
struct EscapeBeforeTheReport {
    case: &'static str,
    /// What the program reports before the key.
    before: &'static [&'static [u8]],
    /// What it reports after the key, short of `idle`.
    after: &'static [&'static [u8]],
}

const ESCAPES_BEFORE_THE_REPORT: [EscapeBeforeTheReport; 4] = [
    EscapeBeforeTheReport {
        case: "over the approved tool",
        before: &[PERMISSION, WORKING],
        after: &[],
    },
    EscapeBeforeTheReport {
        case: "over a dialog the hook answers",
        before: &[PERMISSION],
        after: &[WORKING],
    },
    EscapeBeforeTheReport {
        case: "over a dialog it dismisses",
        before: &[PERMISSION],
        after: &[],
    },
    EscapeBeforeTheReport {
        case: "over that dialog, before the Host read it",
        before: &[],
        after: &[PERMISSION],
    },
];

impl EscapeBeforeTheReport {
    fn replay(&self, replaces_an_approval: bool) -> TerminalReplay {
        let mut replay = in_a_turn_of_events();
        if replaces_an_approval {
            replay.ingest_output(PERMISSION).unwrap();
            replay.ingest_output(WORKING).unwrap();
            ask(&mut replay, 2);
        }
        for status in self.before {
            replay.ingest_output(status).unwrap();
        }
        escape_in_the_terminal(&mut replay);
        for status in self.after {
            replay.ingest_output(status).unwrap();
        }
        replay
    }
}

/// The provider's report takes a moment to arrive, and the person's Escape
/// can reach the terminal within it. The request may be the turn's first or
/// replace an approval nothing ended. It is over once the program is idle
/// all the same.
#[test]
fn an_approval_reported_after_the_interrupting_key_ends_when_the_program_is_idle() {
    for escape in ESCAPES_BEFORE_THE_REPORT {
        let case = escape.case;
        for replaces_an_approval in [false, true] {
            let mut replay = escape.replay(replaces_an_approval);
            ask(&mut replay, 3);
            replay.ingest_output(IDLE).unwrap();
            assert_ended_by_the_interrupt(
                &replay,
                &format!("{case}, replaces an approval: {replaces_an_approval}"),
            );
        }
    }
}

/// The report can also arrive once the program is idle, within the time a
/// hook has to report: the request is over before the Host hears of it, so
/// it is never raised.
#[test]
fn an_approval_reported_just_after_the_interrupt_is_never_raised() {
    for escape in ESCAPES_BEFORE_THE_REPORT {
        let case = escape.case;
        for replaces_an_approval in [false, true] {
            let mut replay = escape.replay(replaces_an_approval);
            replay.ingest_output(IDLE).unwrap();
            let idle = replay.agent_runtime_state().cloned();
            assert_eq!(
                replay
                    .apply_agent_state_report(approval_event(3, "the interrupted command"))
                    .unwrap(),
                AgentStateReportFold::NoOp,
                "{case}"
            );
            assert_eq!(replay.agent_runtime_state(), idle.as_ref(), "{case}");
            assert_eq!(admission(&replay), AgentPromptAdmission::Eligible, "{case}");
        }
    }
}

/// A request reported later than that is new, such as a background agent's:
/// the interrupt before it ends nothing of it, whatever the idle program
/// reports next. One reported after work nobody interrupted is the
/// provider's to end.
#[test]
fn an_approval_the_interrupt_did_not_end_waits() {
    let mut replay = in_a_turn_of_events();
    escape_in_the_terminal(&mut replay);
    replay.ingest_output(IDLE).unwrap();
    let later = Instant::now() + Duration::from_secs(4);
    let asked = applied(
        replay
            .apply_agent_state_report_at(approval_event(2, "a later command"), later)
            .unwrap(),
    );
    replay
        .ingest_output_at(b"\x1b]7501;state=idle:msg=YWdhaW4=\x07", later)
        .unwrap();
    assert_still_asked(&replay, asked.attention_id.as_deref().unwrap());

    let mut replay = in_a_turn_of_events();
    replay.ingest_output(IDLE).unwrap();
    let attention_id = ask(&mut replay, 2);
    assert_still_asked(&replay, &attention_id);
}

/// Only a prompt is over with the turn that asked it: a failure reported
/// just after an interrupt still shows.
#[test]
fn a_failure_reported_just_after_the_interrupt_shows() {
    let mut replay = in_a_turn_of_events();
    escape_in_the_terminal(&mut replay);
    replay.ingest_output(IDLE).unwrap();
    let failure = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::Error,
        false,
    );
    let reported = applied(replay.apply_agent_state_report(event(2, failure)).unwrap());
    assert_eq!(reported.attention, AgentRuntimeAttention::Error);
}

/// A reporter without source order follows its provider's own state, and
/// the program may show something else: Codex's driver reports the main
/// conversation while its `/side` chat is on screen. Keys that open that
/// chat, or interrupt its turn, say nothing of what the main conversation
/// asks before or after them.
#[test]
fn an_approval_of_a_conversation_off_screen_waits() {
    let mut replay = in_a_turn();
    replay.record_controller_key_input();
    replay.ingest_output(IDLE).unwrap();
    let attention_id = report_approval(&mut replay).attention_id.unwrap();
    assert_still_asked(&replay, &attention_id);

    let mut replay = in_a_turn();
    let attention_id = report_approval(&mut replay).attention_id.unwrap();
    escape_in_the_terminal(&mut replay);
    replay.ingest_output(IDLE).unwrap();
    assert_still_asked(&replay, &attention_id);
}

/// An Escape that closed a menu interrupts nothing: the turn goes on, and
/// the approval it then asks for waits for the person, as one asked without
/// that Escape does (`a_rest_nobody_answered_ends_nothing`).
#[test]
fn an_approval_asked_after_an_escape_that_interrupted_nothing_waits() {
    let mut replay = in_a_turn_of_events();
    escape_in_the_terminal(&mut replay);
    let later = Instant::now() + Duration::from_secs(2);
    replay.ingest_output_at(PERMISSION, later).unwrap();
    let attention_id = ask(&mut replay, 2);
    replay.ingest_output_at(IDLE, later).unwrap();
    assert_still_asked(&replay, &attention_id);
    assert!(replay.attention_response_admitted(&attention_id));
}

/// Work that stops with no key input since the prompt was raised was not
/// stopped by the person: the provider's reports say what that was.
#[test]
fn work_that_stops_by_itself_ends_no_prompt() {
    let mut replay = in_a_turn_of_events();
    replay.ingest_output(PERMISSION).unwrap();
    let attention_id = ask(&mut replay, 2);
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
/// past it: no Escape signs anybody in, whether it leaves the sign-in screen
/// or interrupts the program's work before or after the gate's report.
#[test]
fn a_dismissed_gate_waits_for_the_providers_report() {
    const SIGN_IN: &[u8] = b"\x1b]7501;state=blocked:kind=auth:app=claude-code\x07";
    let escape_to_idle = |replay: &mut TerminalReplay| {
        escape_in_the_terminal(replay);
        replay.ingest_output(IDLE).unwrap();
    };
    let report_gate = |replay: &mut TerminalReplay| {
        let mut gate = state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::InputRequired,
            false,
        );
        gate.startup_gate = Some(AgentStartupGate::Login);
        let asked = applied(replay.apply_agent_state_report(event(2, gate)).unwrap());
        asked.attention_id.expect("the gate is an attention")
    };
    let assert_gate_stands = |replay: &TerminalReplay, attention_id: &str, case: &str| {
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(state.attention_id.as_deref(), Some(attention_id), "{case}");
        assert_eq!(state.startup_gate, Some(AgentStartupGate::Login), "{case}");
    };

    for (program, case) in [(SIGN_IN, "its screen"), (WORKING, "work after it")] {
        let mut replay = in_a_turn_of_events();
        let attention_id = report_gate(&mut replay);
        replay.ingest_output(program).unwrap();
        escape_to_idle(&mut replay);
        assert_gate_stands(&replay, &attention_id, case);
    }
    let mut replay = in_a_turn_of_events();
    escape_to_idle(&mut replay);
    let attention_id = report_gate(&mut replay);
    assert_gate_stands(&replay, &attention_id, "work before it");
}
