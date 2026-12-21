//! The Host's own wait for a first-run question the runtime expects from
//! provider state, such as Claude Code's one-time Code Mode question.
use super::super::brief_submit::BRIEF_ENTER_HOLD;
use super::super::first_run_prompt::{FIRST_RUN_PROMPT_GRACE, FirstRunPromptEnd};
use super::*;
use crate::local_protocol::AgentInputReason;

/// A Host whose runtime expects a first-run question, with its agent started
/// as process inspection sees it, and the time it started.
fn expecting_provider() -> (TerminalReplay, Instant) {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay.expect_first_run_prompt(Instant::now(), FirstRunPromptEnd::ProgramStatus);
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
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE - Duration::from_millis(50))
        .unwrap();
    assert_eq!(published(&replay), PLAIN, "not before the grace");
    replay
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE + Duration::from_millis(50))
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
            .expire_agent_runtime_state(
                started + FIRST_RUN_PROMPT_GRACE + Duration::from_millis(50),
            )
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
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE + Duration::from_millis(50))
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
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE + Duration::from_millis(50))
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
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE * 2)
        .unwrap();
    assert_eq!(published(&replay), RAISED, "now the Code Mode question");
}

/// When a newer Claude build reports its folder-trust dialog `blocked` and
/// then moves straight to its prompt at rest (`idle`), the dialog is the wait
/// while it is open and `first_run_prompt` is never raised.
#[test]
fn a_blocked_trust_dialog_followed_by_idle_never_raises_first_run_prompt() {
    let (mut replay, started) = expecting_provider();
    replay
        .ingest_output(
            b"\x1b]7501;state=blocked:app=claude-code:kind=permission:msg=dHJ1c3QgdGhpcyBmb2xkZXI=\x07",
        )
        .unwrap();
    replay
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE + Duration::from_millis(50))
        .unwrap();
    assert_eq!(
        published(&replay),
        (
            AgentRuntimeAttention::InputRequired,
            Some(AgentInputReason::TerminalDialog)
        ),
        "blocked trust dialog sets the first-run wait aside"
    );

    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay.ingest_output(b"\x1b]7501;state=clear\x07").unwrap();
    replay.ingest_output(IDLE).unwrap();
    replay
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE * 2)
        .unwrap();
    assert_eq!(published(&replay), PLAIN, "never raises after idle");
}

/// A program that reports its status within the grace showed no question,
/// and the Host raises nothing.
#[test]
fn a_program_that_reports_first_is_never_raised() {
    let (mut replay, started) = expecting_provider();
    replay.ingest_output(IDLE).unwrap();
    replay
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE * 3)
        .unwrap();
    assert_eq!(published(&replay), PLAIN);

    // A runtime that expects the question only after the program reported
    // expects nothing.
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay.ingest_output(IDLE).unwrap();
    replay.expect_first_run_prompt(Instant::now(), FirstRunPromptEnd::ProgramStatus);
    let started = Instant::now();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    assert!(!replay.input_reserved_for_person());
    replay
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE * 3)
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
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE + Duration::from_millis(50))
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
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE + Duration::from_millis(50))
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
    replay.expect_first_run_prompt(Instant::now(), FirstRunPromptEnd::ProgramStatus);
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
        .expire_agent_runtime_state(started + FIRST_RUN_PROMPT_GRACE + Duration::from_millis(50))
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
    replay.expect_first_run_prompt(Instant::now(), FirstRunPromptEnd::ProgramStatusOrReport);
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
/// (`first_run_prompt::unanswered`). Its first report admits a guarded send,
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
