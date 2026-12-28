//! The Host's own wait for a start its provider has not got past: behind a
//! first-run question the launch asked for, such as Claude Code's one-time
//! Code Mode question, behind a missing sign-in, or behind something nobody
//! can name.
use super::super::brief_submit::BRIEF_ENTER_HOLD;
use super::super::start_hold::{
    ExpectedStart, NAMED_OBSTACLE_GRACE, StartEnd, StartObstacle, UNNAMED_OBSTACLE_GRACE,
};
use super::*;
use crate::local_protocol::{AgentInputReason, AgentStartupGate, AgentStateReportCausality};
use std::sync::{Arc, Mutex};

/// A start that stands behind `obstacle` for as long as it is asked.
pub(super) fn start_behind(obstacle: StartObstacle, ends: StartEnd) -> ExpectedStart {
    ExpectedStart {
        provider: None,
        ends,
        obstacle: Arc::new(move || obstacle),
    }
}

/// A Host whose runtime expects a first-run question, with its agent started
/// as process inspection sees it, and the time it started.
fn expecting_provider() -> (TerminalReplay, Instant) {
    expecting(start_behind(
        StartObstacle::FirstRunPrompt,
        StartEnd::ProgramStatus,
    ))
}

/// The same for the start `expected`.
fn expecting(expected: ExpectedStart) -> (TerminalReplay, Instant) {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay.expect_start(Instant::now(), expected);
    let started = Instant::now();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    (replay, started)
}

fn idle_report() -> AgentStateReportObservation {
    state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    )
}

fn published(replay: &TerminalReplay) -> (AgentRuntimeAttention, Option<AgentInputReason>) {
    let state = replay.agent_runtime_state().unwrap();
    (state.attention, state.input_reason)
}

const RAISED: (AgentRuntimeAttention, Option<AgentInputReason>) = (
    AgentRuntimeAttention::InputRequired,
    Some(AgentInputReason::FirstRunPrompt),
);
const PLAIN: (AgentRuntimeAttention, Option<AgentInputReason>) =
    (AgentRuntimeAttention::None, None);
const IDLE: &[u8] = b"\x1b]7501;state=idle:app=claude-code\x07";

/// A silent provider is behind the question once its grace is up, and not
/// before; the program's status at rest, however late, ends the wait.
#[test]
fn a_silent_provider_is_raised_after_its_grace_and_a_late_status_ends_it() {
    let (mut replay, started) = expecting_provider();
    replay
        .expire_agent_runtime_state(started + NAMED_OBSTACLE_GRACE - Duration::from_millis(50))
        .unwrap();
    assert_eq!(published(&replay), PLAIN, "not before the grace");
    replay
        .expire_agent_runtime_state(started + NAMED_OBSTACLE_GRACE + Duration::from_millis(50))
        .unwrap();
    assert_eq!(published(&replay), RAISED);
    assert_eq!(
        replay.agent_runtime_state().unwrap().source,
        AgentRuntimeStateSource::ProcessLifecycle,
        "the Host's own wait is published over what it observed"
    );

    replay.ingest_output(IDLE).unwrap();
    replay
        .expire_agent_runtime_state(started + Duration::from_secs(45))
        .unwrap();
    assert_eq!(published(&replay), PLAIN);
    replay
        .expire_agent_runtime_state(started + Duration::from_secs(60))
        .unwrap();
    assert_eq!(published(&replay), PLAIN, "it never comes back");
}

/// A provider report alone never ends the question's hold (#2398): a start
/// report can come before the question is drawn, and the question still
/// takes the keys. The terminal stays reserved, a fresh brief waits and the
/// wait is raised after the grace, with no time bound, until the program
/// reports its status at rest or at work, or the agent exits.
#[test]
fn a_provider_report_alone_never_ends_the_questions_hold() {
    let fresh = fresh_agent_prompt_target();
    for ends in ["at rest", "at work", "exit"] {
        let (mut replay, started) = expecting_provider();
        replay
            .apply_agent_state_report_at(idle_report(), started)
            .unwrap();
        assert!(
            replay.input_reserved_for_person(),
            "{ends}: after the report"
        );
        assert_eq!(
            replay.agent_prompt_admission(&fresh),
            AgentPromptAdmission::Pending,
            "{ends}: the brief waits"
        );
        replay
            .expire_agent_runtime_state(started + NAMED_OBSTACLE_GRACE + Duration::from_millis(50))
            .unwrap();
        assert_eq!(published(&replay), RAISED, "{ends}: raised after the grace");
        replay
            .expire_agent_runtime_state(started + Duration::from_secs(600))
            .unwrap();
        assert!(replay.input_reserved_for_person(), "{ends}: no time bound");
        match ends {
            "at rest" => {
                replay.ingest_output(IDLE).unwrap();
            }
            "at work" => {
                replay
                    .ingest_output(b"\x1b]7501;state=working:app=claude-code\x07")
                    .unwrap();
            }
            _ => {
                replay
                    .observe_agent_runtime_state(AgentRuntimeObservation::exited())
                    .unwrap();
            }
        }
        assert!(!replay.input_reserved_for_person(), "{ends}: it ends");
        if ends != "exit" {
            assert_eq!(
                replay.agent_prompt_admission(&fresh),
                AgentPromptAdmission::Eligible,
                "{ends}: the brief goes"
            );
        }
    }
}

/// The program reports its status only once its prompt is up: the first
/// status at rest ends the wait at once.
#[test]
fn the_programs_status_at_rest_ends_the_wait() {
    let (mut replay, started) = expecting_provider();
    replay
        .expire_agent_runtime_state(started + NAMED_OBSTACLE_GRACE + Duration::from_millis(50))
        .unwrap();
    assert_eq!(published(&replay), RAISED);
    replay.ingest_output(IDLE).unwrap();
    assert_eq!(published(&replay), PLAIN);
}

/// Claude Code 2.1.347 asks about the folder first and reports that dialog
/// `blocked`; once it is answered it clears its status and shows the Code
/// Mode question without a word. The dialog is the wait while it is open,
/// and the Code Mode question is raised after it.
#[test]
fn a_dialog_the_program_reports_first_sets_the_wait_aside_until_it_closes() {
    let (mut replay, started) = expecting_provider();
    replay
        .ingest_output(
            b"\x1b]7501;state=blocked:app=claude-code:kind=permission:msg=dHJ1c3QgdGhpcyBmb2xkZXI=\x07",
        )
        .unwrap();
    replay
        .expire_agent_runtime_state(started + NAMED_OBSTACLE_GRACE + Duration::from_millis(50))
        .unwrap();
    assert_eq!(
        published(&replay),
        (
            AgentRuntimeAttention::InputRequired,
            Some(AgentInputReason::TerminalDialog)
        ),
        "the program's own dialog is the wait"
    );

    // The person trusts the folder; the program clears its status.
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay.ingest_output(b"\x1b]7501;state=clear\x07").unwrap();
    replay
        .expire_agent_runtime_state(started + NAMED_OBSTACLE_GRACE * 2)
        .unwrap();
    assert_eq!(published(&replay), RAISED, "now the Code Mode question");
}

/// A program that reports its status within the grace showed no question,
/// and the Host raises nothing.
#[test]
fn a_program_that_reports_first_is_never_raised() {
    let (mut replay, started) = expecting_provider();
    replay.ingest_output(IDLE).unwrap();
    replay
        .expire_agent_runtime_state(started + NAMED_OBSTACLE_GRACE * 3)
        .unwrap();
    assert_eq!(published(&replay), PLAIN);

    // A runtime that expects the question only after the program reported
    // expects nothing.
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay.ingest_output(IDLE).unwrap();
    replay.expect_start(
        Instant::now(),
        start_behind(StartObstacle::FirstRunPrompt, StartEnd::ProgramStatus),
    );
    let started = Instant::now();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    assert!(!replay.input_reserved_for_person());
    replay
        .expire_agent_runtime_state(started + NAMED_OBSTACLE_GRACE * 3)
        .unwrap();
    assert_eq!(published(&replay), PLAIN);
}

/// The person's keys alone end nothing, as they may answer another
/// question. After the answer the program reports its rest (Claude Code
/// 2.1.347 about 0.1 s after it), which ends the wait, and the provider's
/// own ordered reports land as usual: its session start and the turn its
/// brief starts.
#[test]
fn the_programs_rest_after_the_persons_answer_ends_the_wait() {
    let (mut replay, started) = expecting_provider();
    replay
        .expire_agent_runtime_state(started + NAMED_OBSTACLE_GRACE + Duration::from_millis(50))
        .unwrap();
    assert_eq!(published(&replay), RAISED);
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();

    let sequenced = |mut report: AgentStateReportObservation, sequence, work_id: Option<&str>| {
        report.causality = Some(crate::local_protocol::AgentStateReportCausality {
            sequence,
            work_id: work_id.map(str::to_string),
        });
        report
    };
    let now = Instant::now();
    replay.ingest_output(IDLE).unwrap();
    replay
        .apply_agent_state_report_at(sequenced(idle_report(), 1, None), now)
        .unwrap();
    assert_ne!(
        replay.agent_runtime_state().unwrap().input_reason,
        Some(AgentInputReason::FirstRunPrompt),
        "the program's rest ends it"
    );
    replay
        .apply_agent_state_report_at(
            sequenced(
                state_report(
                    AgentRuntimeActivity::Working,
                    AgentRuntimeAttention::None,
                    false,
                ),
                2,
                Some("prompt-0001"),
            ),
            now,
        )
        .unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.activity, AgentRuntimeActivity::Working);
    assert_eq!(state.attention, AgentRuntimeAttention::None);
    assert_eq!(state.source, AgentRuntimeStateSource::ProviderEvent);
}

/// A fresh brief its sender left with the Host waits through the wait: the
/// person's answer is theirs, and the program's rest and the provider's
/// start report after it admit the brief, which Claude then takes as its
/// first prompt.
#[test]
fn a_fresh_brief_waits_through_the_question_until_the_program_comes_to_its_prompt() {
    let fresh = fresh_agent_prompt_target();
    let (mut replay, started) = expecting_provider();
    replay
        .expire_agent_runtime_state(started + NAMED_OBSTACLE_GRACE + Duration::from_millis(50))
        .unwrap();
    assert_eq!(published(&replay), RAISED);
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Pending
    );

    // The person answers the question.
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Pending,
        "the answer is no prompt of the brief's"
    );

    replay
        .apply_agent_state_report_at(idle_report(), started + Duration::from_secs(20))
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Pending,
        "the start report alone is no proof the question is gone"
    );
    replay.ingest_output(IDLE).unwrap();
    replay
        .expire_agent_runtime_state(started + Duration::from_secs(21))
        .unwrap();
    assert_eq!(published(&replay), PLAIN);
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Eligible
    );
}

/// A sender's draft-guarded write (`dure send`, `dure enter`, `dure
/// send-keys`) waits while the terminal's input is the person's. The
/// question takes the keys before the provider says anything, so its Enter
/// would answer it: the terminal stays reserved from the runtime's read,
/// before the agent starts and through the grace, past the person's answer
/// and the provider's report, until the program's own status.
#[test]
fn the_expected_question_reserves_the_terminal_until_the_program_reports() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay.expect_start(
        Instant::now(),
        start_behind(StartObstacle::FirstRunPrompt, StartEnd::ProgramStatus),
    );
    assert!(
        replay.input_reserved_for_person(),
        "before the agent starts"
    );
    let started = Instant::now();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    assert!(
        replay.input_reserved_for_person(),
        "within the grace, the question may already show"
    );
    replay
        .expire_agent_runtime_state(started + NAMED_OBSTACLE_GRACE + Duration::from_millis(50))
        .unwrap();
    assert_eq!(published(&replay), RAISED);
    assert!(replay.input_reserved_for_person(), "once raised");

    // The person answers; their key alone ends nothing.
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert!(replay.input_reserved_for_person(), "after the answer");

    replay
        .apply_agent_state_report_at(idle_report(), started + Duration::from_secs(20))
        .unwrap();
    assert!(
        replay.input_reserved_for_person(),
        "the provider's report alone does not free it"
    );
    replay.ingest_output(IDLE).unwrap();
    assert!(
        !replay.input_reserved_for_person(),
        "the program's status at rest frees it"
    );
}

/// A program status at rest frees the terminal as it ends the wait, and an
/// agent that exited behind its question reserves nothing.
#[test]
fn the_programs_rest_or_the_agents_exit_frees_the_terminal() {
    let (mut replay, _) = expecting_provider();
    assert!(replay.input_reserved_for_person());
    replay.ingest_output(IDLE).unwrap();
    assert!(!replay.input_reserved_for_person(), "at rest");

    let (mut replay, _) = expecting_provider();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::exited())
        .unwrap();
    assert!(!replay.input_reserved_for_person(), "exited");
}

/// The folder-trust question Claude Code reports `blocked` before this one
/// reserves the terminal as a dialog, and the Code Mode question it shows
/// silently once trust is answered keeps it reserved.
#[test]
fn the_terminal_stays_reserved_from_a_reported_dialog_into_the_question() {
    let (mut replay, _) = expecting_provider();
    replay
        .ingest_output(
            b"\x1b]7501;state=blocked:app=claude-code:kind=permission:msg=dHJ1c3QgdGhpcyBmb2xkZXI=\x07",
        )
        .unwrap();
    assert!(replay.terminal_dialog_open());
    assert!(replay.input_reserved_for_person(), "folder trust");
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay.ingest_output(b"\x1b]7501;state=clear\x07").unwrap();
    assert!(!replay.terminal_dialog_open());
    assert!(replay.input_reserved_for_person(), "the Code Mode question");

    // Down still chooses in the next question even after the first answer.
    replay.record_controller_input();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay.apply_agent_state_report(idle_report()).unwrap();
    replay.ingest_output(IDLE).unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&fresh_agent_prompt_target()),
        AgentPromptAdmission::Eligible
    );
}

/// After an early start report, the person's Enter at the question is its
/// answer, as at a dialog: the brief waits through it, and the program's
/// rest settles it and lets the brief go.
#[test]
fn an_answer_after_an_early_report_is_settled_by_the_programs_rest() {
    let fresh = fresh_agent_prompt_target();
    let (mut replay, started) = expecting_provider();
    replay
        .apply_agent_state_report_at(idle_report(), started)
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Pending,
        "the answer is no prompt of the brief's"
    );
    replay.ingest_output(IDLE).unwrap();
    assert!(
        !replay.has_pending_controller_input(),
        "the program's rest settles the answer"
    );
    assert!(!replay.input_reserved_for_person());
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Eligible
    );
}

/// Where the terminal may drop the program's status (a Windows ConPTY), the
/// provider's first report ends the question too: the hold would otherwise
/// last until the agent exits.
#[test]
fn where_a_report_ends_the_question_the_first_report_ends_it() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay.expect_start(
        Instant::now(),
        start_behind(
            StartObstacle::FirstRunPrompt,
            StartEnd::ProgramStatusOrReport,
        ),
    );
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    assert!(replay.input_reserved_for_person());
    replay
        .apply_agent_state_report_at(idle_report(), Instant::now())
        .unwrap();
    assert!(!replay.input_reserved_for_person());
}

/// A provider that reports no program status and asks no first-run question
/// (Codex, Antigravity) never enters the question's hold: the runtime arms it
/// only for a provider whose launch declares a question it has not answered
/// (`provider_start::expected`). Its first report admits a guarded send,
/// and a brief it took holds senders only until its turn report, 10 s at
/// most (`brief_submit`).
#[test]
fn a_status_less_provider_without_a_first_run_question_is_never_held_by_one() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    replay
        .apply_agent_state_report_at(idle_report(), Instant::now())
        .unwrap();
    assert!(
        !replay.input_reserved_for_person(),
        "its first report admits a guarded send"
    );

    replay.record_controller_key_input();
    replay
        .record_controller_submit(SubmitWrite::Brief, ProgramStatusRead::Settled)
        .unwrap();
    let written = Instant::now();
    assert!(
        replay.input_reserved_for_person_at(written),
        "behind its brief"
    );
    assert!(
        !replay.input_reserved_for_person_at(written + BRIEF_ENTER_HOLD),
        "10 s at most"
    );
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert!(
        !replay.input_reserved_for_person_at(written),
        "its turn report frees it"
    );
}

/// Keys the person presses at the question after an early start report
/// answer the question: they take nothing from the brief, however the Host
/// read the program as they arrived, and the brief goes once the program
/// comes to its prompt.
#[test]
fn keys_that_answer_the_question_after_an_early_report_keep_the_briefs_attempt() {
    let fresh = fresh_agent_prompt_target();
    for read in [ProgramStatusRead::Settled, ProgramStatusRead::Unsettled] {
        let (mut replay, started) = expecting_provider();
        replay
            .apply_agent_state_report_at(idle_report(), started)
            .unwrap();
        // An arrow key to choose, then Enter.
        replay.record_controller_key_input();
        replay
            .record_controller_draft_edit(ControllerDraftEdit::InsertedUncounted, read)
            .unwrap();
        replay.record_controller_key_input();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, read)
            .unwrap();
        assert!(!replay.fresh_prompt_attempt_over(&fresh), "{read:?}");
        replay.ingest_output(IDLE).unwrap();
        assert_eq!(
            replay.agent_prompt_admission(&fresh),
            AgentPromptAdmission::Eligible,
            "{read:?}"
        );
    }
}

/// Keys the person presses at the question before the provider reported
/// anything are settled by its first report, as any key before it is: an
/// arrow and then Escape, which starts without Code Mode, leave nothing
/// pending at its prompt, and the brief goes once the program comes to it.
#[test]
fn keys_before_any_report_that_dismiss_the_question_leave_nothing_pending() {
    let fresh = fresh_agent_prompt_target();
    for read in [ProgramStatusRead::Settled, ProgramStatusRead::Unsettled] {
        let (mut replay, started) = expecting_provider();
        replay.record_controller_key_input();
        replay
            .record_controller_draft_edit(ControllerDraftEdit::InsertedUncounted, read)
            .unwrap();
        replay.record_controller_key_input();
        replay.record_controller_interrupt_request().unwrap();
        replay
            .apply_agent_state_report_at(idle_report(), started)
            .unwrap();
        replay.ingest_output(IDLE).unwrap();
        assert!(!replay.has_pending_controller_input(), "{read:?}");
        assert!(!replay.fresh_prompt_attempt_over(&fresh), "{read:?}");
        assert_eq!(
            replay.agent_prompt_admission(&fresh),
            AgentPromptAdmission::Eligible,
            "{read:?}"
        );
    }
}

/// A Host whose runtime launched a provider that reports its start, on an
/// account whose state names `obstacle`, and a handle that changes it.
fn reporting_provider(
    obstacle: StartObstacle,
) -> (TerminalReplay, Instant, Arc<Mutex<StartObstacle>>) {
    let state = Arc::new(Mutex::new(obstacle));
    let read = Arc::clone(&state);
    let (replay, started) = expecting(ExpectedStart {
        provider: None,
        ends: StartEnd::ProgramStatusOrReport,
        obstacle: Arc::new(move || *read.lock().unwrap()),
    });
    (replay, started, state)
}

fn named(replay: &TerminalReplay) -> (Option<AgentStartupGate>, Option<AgentInputReason>) {
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        state.attention == AgentRuntimeAttention::InputRequired,
        state.startup_gate.is_some() || state.input_reason.is_some()
    );
    (state.startup_gate, state.input_reason)
}

const NOTHING: (Option<AgentStartupGate>, Option<AgentInputReason>) = (None, None);

/// A silent start nothing explains is raised too, after a longer grace, as a
/// slow computer explains a short silence (#4102).
#[test]
fn a_silent_start_nothing_explains_waits_on_the_person() {
    let (mut replay, started, _) = reporting_provider(StartObstacle::Unnamed);
    assert!(
        replay.input_reserved_for_person(),
        "something may take the keys from the start"
    );
    replay
        .expire_agent_runtime_state(started + UNNAMED_OBSTACLE_GRACE - Duration::from_millis(50))
        .unwrap();
    assert_eq!(named(&replay), NOTHING, "not before the grace");
    replay
        .expire_agent_runtime_state(started + UNNAMED_OBSTACLE_GRACE + Duration::from_millis(50))
        .unwrap();
    assert_eq!(named(&replay), (None, Some(AgentInputReason::StartHeld)));
    assert_eq!(
        replay.agent_prompt_admission(&fresh_agent_prompt_target()),
        AgentPromptAdmission::Pending,
        "the brief waits for the start"
    );
}

/// The provider's first report ends such a start, before its grace or long
/// after, whether or not the program reports a status; so does that status.
#[test]
fn the_first_report_or_status_ends_a_start_that_asked_nothing() {
    for raised_first in [false, true] {
        for by_status in [false, true] {
            let (mut replay, started, _) = reporting_provider(StartObstacle::Unnamed);
            let at = if raised_first {
                started + UNNAMED_OBSTACLE_GRACE * 2
            } else {
                started + Duration::from_secs(1)
            };
            replay.expire_agent_runtime_state(at).unwrap();
            assert_eq!(named(&replay) != NOTHING, raised_first);
            if by_status {
                replay.ingest_output(IDLE).unwrap();
            } else {
                replay
                    .apply_agent_state_report_at(idle_report(), at)
                    .unwrap();
            }
            replay
                .expire_agent_runtime_state(at + UNNAMED_OBSTACLE_GRACE * 2)
                .unwrap();
            assert_eq!(named(&replay), NOTHING, "{raised_first} {by_status}");
            assert!(!replay.input_reserved_for_person());
        }
    }
}

/// An account that was never signed in is named by the gate a provider's own
/// sign-in report has, so every reader of that gate knows it. What stands in
/// the way is read again: after the sign-in, something else may.
#[test]
fn a_missing_sign_in_is_raised_as_the_sign_in_gate_until_the_person_signed_in() {
    let (mut replay, started, state) = reporting_provider(StartObstacle::SignIn { certain: true });
    let at = started + NAMED_OBSTACLE_GRACE + Duration::from_millis(50);
    replay.expire_agent_runtime_state(at).unwrap();
    assert_eq!(named(&replay), (Some(AgentStartupGate::Login), None));
    assert!(
        replay.is_stop_boundary(),
        "nothing runs there, so a move to a signed-in account may stop it"
    );
    let raised = replay.agent_runtime_state().unwrap().attention_id.clone();
    replay
        .expire_agent_runtime_state(at + Duration::from_secs(5))
        .unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().attention_id,
        raised,
        "one wait, told once"
    );

    *state.lock().unwrap() = StartObstacle::FirstRunPrompt;
    replay
        .expire_agent_runtime_state(at + Duration::from_secs(10))
        .unwrap();
    assert_eq!(
        named(&replay),
        (None, Some(AgentInputReason::FirstRunPrompt))
    );
    assert_ne!(replay.agent_runtime_state().unwrap().attention_id, raised);

    replay.ingest_output(IDLE).unwrap();
    assert_eq!(named(&replay), NOTHING);
}

/// Once the person signed in, or answered the question, however late, the start
/// gets a whole longer grace before its silence is raised without a name: the
/// one wait is not told as two.
#[test]
fn a_cleared_obstacle_gives_the_start_a_whole_longer_grace() {
    for obstacle in [
        StartObstacle::SignIn { certain: true },
        StartObstacle::FirstRunPrompt,
    ] {
        let (mut replay, started, state) = reporting_provider(obstacle);
        let at = started + UNNAMED_OBSTACLE_GRACE * 4;
        replay.expire_agent_runtime_state(at).unwrap();
        assert_ne!(named(&replay), NOTHING);
        *state.lock().unwrap() = StartObstacle::Unnamed;
        let cleared = at + Duration::from_secs(5);
        replay.expire_agent_runtime_state(cleared).unwrap();
        assert_eq!(named(&replay), NOTHING, "{obstacle:?}");
        assert!(
            replay.input_reserved_for_person(),
            "the start is still held"
        );
        replay
            .expire_agent_runtime_state(cleared + UNNAMED_OBSTACLE_GRACE - Duration::from_secs(1))
            .unwrap();
        assert_eq!(named(&replay), NOTHING, "{obstacle:?}");
        replay
            .expire_agent_runtime_state(cleared + UNNAMED_OBSTACLE_GRACE)
            .unwrap();
        assert_eq!(named(&replay), (None, Some(AgentInputReason::StartHeld)));
    }
}

/// Where a shell starts the provider, its profile may choose another account
/// than the one read, so a slow start is not called signed out.
#[test]
fn an_uncertain_missing_sign_in_only_names_a_long_silence() {
    let (mut replay, started, _) = reporting_provider(StartObstacle::SignIn { certain: false });
    replay
        .expire_agent_runtime_state(started + UNNAMED_OBSTACLE_GRACE - Duration::from_millis(50))
        .unwrap();
    assert_eq!(named(&replay), NOTHING);
    replay
        .expire_agent_runtime_state(started + UNNAMED_OBSTACLE_GRACE + Duration::from_millis(50))
        .unwrap();
    assert_eq!(named(&replay), (Some(AgentStartupGate::Login), None));
}

/// Submits `text` as a person does: typed key by key and then Enter, or
/// written with its Enter as a paste.
fn submit_line(replay: &mut TerminalReplay, text: &str, pasted: bool) {
    let read = ProgramStatusRead::Settled;
    if pasted {
        replay
            .record_controller_submit(SubmitWrite::OrdinaryText, read)
            .unwrap();
        return;
    }
    for key in text.chars() {
        replay
            .record_controller_draft_edit(ControllerDraftEdit::inserted(&key.to_string()), read)
            .unwrap();
    }
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, read)
        .unwrap();
}

/// A provider that never reports is not cut off from messages for good: where
/// nothing explains its silence, a line of text the person submits shows that
/// its prompt was up. A bare Enter or one character may answer a screen.
#[test]
fn a_persons_line_ends_a_silence_nothing_explains() {
    for pasted in [false, true] {
        let (mut replay, started, _) = reporting_provider(StartObstacle::Unnamed);
        let at = started + UNNAMED_OBSTACLE_GRACE + Duration::from_millis(50);
        replay.expire_agent_runtime_state(at).unwrap();
        assert_eq!(named(&replay), (None, Some(AgentInputReason::StartHeld)));
        for answer in ["", "1", "12"] {
            submit_line(&mut replay, answer, false);
            assert!(replay.input_reserved_for_person(), "{answer:?}");
        }
        submit_line(&mut replay, "fix the build", pasted);
        assert!(!replay.start_held(), "pasted: {pasted}");
        replay
            .expire_agent_runtime_state(at + UNNAMED_OBSTACLE_GRACE * 4)
            .unwrap();
        assert_eq!(named(&replay), NOTHING, "it never comes back");
    }
}

/// Text still unsent when the provider first reports stands at its prompt, even
/// where the account read as signed out, as a shell's profile may choose
/// another one: it stays the person's, and no brief is typed over it.
#[test]
fn text_unsent_at_the_first_report_is_the_persons() {
    let fresh = fresh_agent_prompt_target();
    let (mut replay, started, _) = reporting_provider(StartObstacle::SignIn { certain: false });
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("fix the build"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay
        .apply_agent_state_report_at(idle_report(), started)
        .unwrap();
    replay.ingest_output(IDLE).unwrap();
    assert!(replay.has_unsubmitted_controller_draft());
    assert!(replay.fresh_prompt_attempt_over(&fresh));
}

/// A pasted sign-in code is a line of text too, so a named obstacle stays.
#[test]
fn a_persons_line_leaves_a_named_obstacle() {
    for obstacle in [
        StartObstacle::SignIn { certain: true },
        StartObstacle::SignIn { certain: false },
        StartObstacle::FirstRunPrompt,
    ] {
        for pasted in [false, true] {
            let (mut replay, started, _) = reporting_provider(obstacle);
            submit_line(&mut replay, "code-1234", pasted);
            assert!(replay.input_reserved_for_person(), "{obstacle:?}");
            replay
                .expire_agent_runtime_state(started + UNNAMED_OBSTACLE_GRACE * 2)
                .unwrap();
            assert_ne!(named(&replay), NOTHING, "{obstacle:?}");
        }
    }
}

/// A person who pressed Enter there is signing in, so an account switch must
/// not stop the session, however long they take.
#[test]
fn an_enter_before_the_sign_in_is_raised_keeps_the_session() {
    let (mut replay, started, _) = reporting_provider(StartObstacle::SignIn { certain: true });
    submit_line(&mut replay, "", false);
    let at = started + NAMED_OBSTACLE_GRACE + Duration::from_millis(50);
    for later in [Duration::ZERO, Duration::from_secs(60)] {
        replay.expire_agent_runtime_state(at + later).unwrap();
        assert_eq!(named(&replay), (Some(AgentStartupGate::Login), None));
        assert!(!replay.is_stop_boundary(), "after {later:?}");
    }
}

/// The code a person pastes at the sign-in is no prompt of theirs: the brief
/// that waits there keeps its attempt and goes once the provider reports. Text
/// they type after they signed in is their own prompt.
#[test]
fn a_sign_in_code_leaves_the_brief_its_attempt() {
    let fresh = fresh_agent_prompt_target();
    for pasted in [false, true] {
        for signed_in_first in [false, true] {
            let (mut replay, started, state) =
                reporting_provider(StartObstacle::SignIn { certain: true });
            replay
                .expire_agent_runtime_state(started + NAMED_OBSTACLE_GRACE * 2)
                .unwrap();
            if signed_in_first {
                *state.lock().unwrap() = StartObstacle::Unnamed;
            }
            submit_line(&mut replay, "code-1234", pasted);
            assert_eq!(
                replay.fresh_prompt_attempt_over(&fresh),
                signed_in_first,
                "pasted: {pasted}"
            );
            if signed_in_first {
                continue;
            }
            *state.lock().unwrap() = StartObstacle::Unnamed;
            submit_line(&mut replay, "", false);
            replay
                .apply_agent_state_report_at(idle_report(), Instant::now())
                .unwrap();
            replay.ingest_output(IDLE).unwrap();
            assert!(!replay.has_pending_controller_input(), "pasted: {pasted}");
            assert_eq!(
                replay.agent_prompt_admission(&fresh),
                AgentPromptAdmission::Eligible,
                "pasted: {pasted}"
            );
        }
    }
}

/// Claude Code's onboarding, as it reports it: the sign-in comes first, with an
/// order of its own, then more screens that take an Enter, then the start. The
/// sign-in shows no start, so the brief keeps its attempt through the screens
/// between, and the start that follows it counts.
#[test]
fn a_sign_in_before_the_start_leaves_the_brief_for_the_start() {
    let ordered = |mut report: AgentStateReportObservation, sequence| {
        report.causality = Some(AgentStateReportCausality {
            sequence,
            work_id: None,
        });
        report
    };
    let fresh = fresh_agent_prompt_target();
    for ends in [StartEnd::ProgramStatus, StartEnd::ProgramStatusOrReport] {
        let state = Arc::new(Mutex::new(StartObstacle::SignIn { certain: true }));
        let read = Arc::clone(&state);
        let (mut replay, started) = expecting(ExpectedStart {
            provider: None,
            ends,
            obstacle: Arc::new(move || *read.lock().unwrap()),
        });
        replay
            .expire_agent_runtime_state(started + NAMED_OBSTACLE_GRACE * 2)
            .unwrap();
        submit_line(&mut replay, "", false);
        submit_line(&mut replay, "code-1234", true);

        *state.lock().unwrap() = StartObstacle::Unnamed;
        let mut signed_in = idle_report();
        signed_in.resolved_startup_gate = Some(AgentStartupGate::Login);
        replay
            .apply_agent_state_report_at(ordered(signed_in, 1), Instant::now())
            .unwrap();
        for _screen in ["Login successful", "Security notes"] {
            submit_line(&mut replay, "", false);
            assert!(!replay.fresh_prompt_attempt_over(&fresh), "{ends:?}");
            assert_eq!(
                replay.agent_prompt_admission(&fresh),
                AgentPromptAdmission::Pending,
                "{ends:?}"
            );
            assert!(replay.input_reserved_for_person(), "{ends:?}");
        }

        replay
            .apply_agent_state_report_at(ordered(idle_report(), 2), Instant::now())
            .unwrap();
        replay.ingest_output(IDLE).unwrap();
        replay
            .expire_agent_runtime_state(Instant::now() + Duration::from_secs(5))
            .unwrap();
        assert_eq!(
            replay.agent_runtime_state().unwrap().source,
            AgentRuntimeStateSource::ProviderEvent,
            "{ends:?}: the start counts"
        );
        assert_eq!(
            replay.agent_prompt_admission(&fresh),
            AgentPromptAdmission::Eligible,
            "{ends:?}"
        );
    }
}

/// A code typed while the browser finished the sign-in stands in the line when
/// its confirmation takes the Enter. That line shows no prompt either.
#[test]
fn a_line_at_the_sign_in_confirmation_shows_no_start() {
    let (mut replay, _, state) = reporting_provider(StartObstacle::SignIn { certain: true });
    let read = ProgramStatusRead::Settled;
    for key in ["c", "o"] {
        replay
            .record_controller_draft_edit(ControllerDraftEdit::inserted(key), read)
            .unwrap();
    }
    *state.lock().unwrap() = StartObstacle::Unnamed;
    let mut signed_in = idle_report();
    signed_in.resolved_startup_gate = Some(AgentStartupGate::Login);
    replay
        .apply_agent_state_report_at(signed_in, Instant::now())
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, read)
        .unwrap();
    replay
        .expire_agent_runtime_state(Instant::now() + Duration::from_secs(5))
        .unwrap();
    assert!(
        replay.start_held(),
        "the screens after the sign-in still wait"
    );
}
