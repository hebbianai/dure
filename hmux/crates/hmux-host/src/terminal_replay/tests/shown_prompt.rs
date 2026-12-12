//! A question or approval of a provider reported through ordered events,
//! Claude Code's hooks, is what the program's dialog shows (see
//! `provider_prompt`). Claude Code 2.1.346 reports `blocked` as it runs its
//! PermissionRequest hooks, keeps it while any prompt waits, names what it
//! asks unless that is long, and reports no answer: not the person's, not
//! their own hook's (#1595, #1609).
use super::*;
use crate::local_protocol::{
    AgentApprovalChoice, AgentApprovalRequest, AgentStartupGate, AgentStateReportCausality,
};
use base64::Engine as _;

const WORKING: &[u8] = b"\x1b]7501;state=working:app=claude-code\x07";
/// A dialog whose name does not say what it asks, as for a long command.
const UNNAMED: &[u8] =
    b"\x1b]7501;state=blocked:kind=permission:msg=cGVybWlzc2lvbiBwcm9tcHQ=:app=claude-code\x07";
const IDLE: &[u8] = b"\x1b]7501;state=idle:app=claude-code\x07";
const DONE: &[u8] = b"\x1b]7501;state=done:app=claude-code\x07";

/// The dialog `name`.
fn dialog(name: &str) -> Vec<u8> {
    let name = base64::engine::general_purpose::STANDARD.encode(name);
    format!("\x1b]7501;state=blocked:kind=permission:msg={name}:app=claude-code\x07").into_bytes()
}

/// The dialog of the request `ask` reports as event `sequence`.
fn dialog_of(sequence: u64) -> Vec<u8> {
    dialog(&format!("approve Bash: command {sequence}"))
}

/// `report` as event `sequence` of the turn.
fn event(sequence: u64, report: AgentStateReportObservation) -> AgentStateReportObservation {
    AgentStateReportObservation {
        causality: Some(AgentStateReportCausality {
            sequence,
            work_id: Some("turn-1".into()),
        }),
        ..report
    }
}

fn working() -> AgentStateReportObservation {
    state_report(
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    )
}

/// A provider in a turn, with its program working. Its next event is the
/// second.
fn in_a_turn() -> TerminalReplay {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay
        .apply_agent_state_report(event(1, working()))
        .unwrap();
    replay.ingest_output(WORKING).unwrap();
    replay
}

/// A provider whose turn ended with background work running. Its next event
/// is the fourth.
fn with_background_work() -> TerminalReplay {
    let mut replay = in_a_turn();
    let mut background = working();
    background.background_work = true;
    let mut stopped = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    stopped.background_work = true;
    for (sequence, report) in [(2, background), (3, stopped)] {
        replay
            .apply_agent_state_report(event(sequence, report))
            .unwrap();
    }
    assert!(replay.agent_runtime_state().unwrap().background_work);
    replay
}

/// The provider asks to run command `sequence`, in event `sequence`.
fn ask(replay: &mut TerminalReplay, sequence: u64) {
    ask_as(replay, sequence, sequence);
}

/// The provider asks to run `command`, in event `sequence`.
fn ask_as(replay: &mut TerminalReplay, sequence: u64, command: u64) {
    replay
        .apply_agent_state_report(approval_event(sequence, command))
        .unwrap();
}

fn approval_event(sequence: u64, command: u64) -> AgentStateReportObservation {
    let mut asks = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::ApprovalRequired,
        false,
    );
    asks.approval_request = Some(AgentApprovalRequest {
        tool_name: "Bash".into(),
        summary: format!("command {command}"),
        choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
        dialog_name: Some(format!("approve Bash: command {command}")),
    });
    event(sequence, asks)
}

/// The turn's Stop as event `sequence`, settled.
fn stop(replay: &mut TerminalReplay, sequence: u64) {
    let mut ends = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
    );
    ends.turn_completion_id = Some("turn-1".into());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(event(sequence, ends), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
}

/// Key input the Host wrote or the person typed, Escape included.
fn escape(replay: &mut TerminalReplay) {
    replay.record_controller_key_input();
    replay.record_controller_interrupt_request().unwrap();
}

fn admission(replay: &TerminalReplay) -> AgentPromptAdmission {
    replay.agent_prompt_admission(&existing_conversation_prompt_target())
}

/// The approval waits for the person with what it asks: one answer is
/// admitted, and the terminal is theirs. Returns its attention's name.
fn assert_asks(replay: &TerminalReplay, sequence: u64) -> String {
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (state.activity, state.attention),
        (
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired
        )
    );
    let request = state.approval_request.as_ref().unwrap();
    assert_eq!(request.summary, format!("command {sequence}"));
    assert_eq!(
        request.dialog_name,
        Some(format!("approve Bash: command {sequence}"))
    );
    assert!(replay.has_open_provider_prompt());
    assert_eq!(admission(replay), AgentPromptAdmission::Refused);
    let attention_id = state.attention_id.clone().unwrap();
    assert!(replay.attention_response_admitted(&attention_id));
    attention_id
}

/// Nothing waits for the person, and no turn was counted.
fn assert_asks_nothing(replay: &TerminalReplay, activity: AgentRuntimeActivity, case: &str) {
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (
            state.activity,
            state.attention,
            state.attention_id.as_deref(),
            state.approval_request.is_some(),
            state.turn_completed_count,
        ),
        (activity, AgentRuntimeAttention::None, None, false, 0),
        "{case}"
    );
}

/// The approval ends as its dialog closes, while the approved tool still
/// runs, whether a key answered it or something the Host does not see, such
/// as the person's own hook. The provider works again, and an answer to it
/// is refused. The turn then ends and counts as any other.
#[test]
fn an_answered_approval_ends_as_its_dialog_closes() {
    for by_a_key in [false, true] {
        let who = if by_a_key { "a key" } else { "their hook" };
        let mut replay = in_a_turn();
        replay.ingest_output(&dialog_of(2)).unwrap();
        ask(&mut replay, 2);
        let attention_id = assert_asks(&replay, 2);
        if by_a_key {
            replay.record_controller_key_input();
        }
        let ended = replay
            .ingest_output(WORKING)
            .unwrap()
            .agent_runtime_state
            .expect("the ended episode is published");
        assert_eq!(ended.attention, AgentRuntimeAttention::None, "{who}");
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, who);
        assert!(!replay.has_open_provider_prompt(), "{who}");
        assert!(!replay.attention_response_admitted(&attention_id), "{who}");

        stop(&mut replay, 3);
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(
            (state.activity, state.attention, state.turn_completed_count),
            (
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                1
            ),
            "{who}"
        );
    }
}

/// The person's hook can answer before the provider's report arrives. The
/// request is over then, so it is never raised and the provider keeps
/// working. A fast hook may leave no dialog at all.
#[test]
fn a_request_answered_before_its_report_is_never_raised() {
    for (program, case) in [
        (&[dialog_of(2), WORKING.to_vec()][..], "the dialog closed"),
        (&[], "no dialog was drawn"),
    ] {
        let mut replay = in_a_turn();
        for status in program {
            replay.ingest_output(status).unwrap();
        }
        ask(&mut replay, 2);
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, case);
        stop(&mut replay, 3);
        assert_eq!(
            replay.agent_runtime_state().unwrap().turn_completed_count,
            1,
            "{case}"
        );
    }
}

/// The Host may read the dialog after the report. The request is raised as
/// the dialog that names it is read, with what it asks, and what ran in the
/// background as it asked runs on after it. A dialog that opens much later
/// or does not name it is not that request's.
#[test]
fn a_request_reported_before_its_dialog_is_read_is_raised_with_it() {
    for over_background_work in [false, true] {
        let mut replay = if over_background_work {
            with_background_work()
        } else {
            in_a_turn()
        };
        ask(&mut replay, 4);
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, "not read yet");
        let raised = replay
            .ingest_output(&dialog_of(4))
            .unwrap()
            .agent_runtime_state
            .expect("the raised request is published");
        assert_eq!(raised.attention, AgentRuntimeAttention::ApprovalRequired);
        assert_asks(&replay, 4);
        replay.ingest_output(WORKING).unwrap();
        assert_eq!(
            replay.agent_runtime_state().unwrap().background_work,
            over_background_work
        );
    }

    let soon = Duration::ZERO;
    for (shown, after) in [
        (dialog_of(4), Duration::from_secs(2)),
        (dialog_of(5), soon),
        (UNNAMED.to_vec(), soon),
    ] {
        let mut replay = in_a_turn();
        ask(&mut replay, 4);
        replay
            .ingest_output_at(&shown, Instant::now() + after)
            .unwrap();
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, "another dialog");
    }
}

/// What the Host says while the person is needed for a dialog that is no
/// request's: a wait without a request, which takes no answer.
fn assert_waits_in_the_terminal(replay: &TerminalReplay, case: &str) {
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (state.activity, state.attention, &state.approval_request),
        (
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired,
            &None
        ),
        "{case}"
    );
    assert_eq!(admission(replay), AgentPromptAdmission::Refused, "{case}");
    let attention_id = state.attention_id.as_deref().unwrap();
    assert!(!replay.attention_response_admitted(attention_id), "{case}");
}

/// A request is shown only over the dialog it names. Over any other the
/// person is still needed, in the terminal.
#[test]
fn a_request_is_shown_only_over_the_dialog_it_names() {
    for (shown, case) in [
        (dialog_of(3), "another command's"),
        (dialog("approve Write: command 2"), "another tool's"),
        (dialog("approve plan"), "one with no request"),
        (UNNAMED.to_vec(), "one that does not say"),
    ] {
        let mut replay = in_a_turn();
        replay.ingest_output(&shown).unwrap();
        ask(&mut replay, 2);
        assert_waits_in_the_terminal(&replay, case);
        replay.ingest_output(WORKING).unwrap();
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, case);

        // Nor when the report comes first.
        let mut replay = in_a_turn();
        ask(&mut replay, 2);
        replay.ingest_output(&shown).unwrap();
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, case);
    }

    // The dialog's own request is shown as it is reported.
    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_of(3)).unwrap();
    ask(&mut replay, 2);
    assert_waits_in_the_terminal(&replay, "not its own yet");
    ask(&mut replay, 3);
    assert_asks(&replay, 3);
}

/// An answer is admitted once, for the approval that stands: not for another,
/// nor once key input reached the terminal since it was raised, which may
/// have answered it. Keys from before it do not count.
#[test]
fn an_answer_is_admitted_only_for_the_current_unanswered_approval() {
    let mut replay = in_a_turn();
    assert!(!replay.attention_response_admitted("attention-1"));
    replay.record_controller_key_input();
    replay.ingest_output(&dialog_of(2)).unwrap();
    ask(&mut replay, 2);
    let attention_id = assert_asks(&replay, 2);
    assert!(!replay.attention_response_admitted("attention-elsewhere"));
    replay.record_controller_key_input();
    assert!(!replay.attention_response_admitted(&attention_id));

    replay.ingest_output(WORKING).unwrap();
    replay.ingest_output(&dialog_of(3)).unwrap();
    ask(&mut replay, 3);
    assert_asks(&replay, 3);
}

/// An answer is admitted only while the program's dialog, as the Host reads
/// the terminal now, is the request's own.
#[test]
fn an_answer_is_admitted_only_over_the_requests_dialog() {
    let asked = || {
        let mut replay = in_a_turn();
        replay.ingest_output(&dialog_of(2)).unwrap();
        ask(&mut replay, 2);
        let attention_id = assert_asks(&replay, 2);
        (replay, attention_id)
    };
    for (next, case) in [
        (dialog_of(3), "the next command's"),
        (dialog("approve Write: command 2"), "another tool's"),
        (dialog("approve plan"), "one with no request"),
        (UNNAMED.to_vec(), "one that does not say"),
        (WORKING.to_vec(), "none"),
        (IDLE.to_vec(), "its own prompt"),
        ([WORKING, &dialog_of(2)].concat(), "the same one again"),
    ] {
        let (mut replay, attention_id) = asked();
        replay.ingest_output(&next).unwrap();
        assert!(!replay.attention_response_admitted(&attention_id), "{case}");
    }

    // A Host that reads the terminal no more knows no dialog.
    let (mut replay, attention_id) = asked();
    replay.stop_reading_output();
    assert!(!replay.attention_response_admitted(&attention_id));

    // Nor does one whose program reports no status, or whose reporter sends
    // no order: the request is shown without its dialog, and takes no answer.
    for ordered in [true, false] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let mut asks = approval_event(2, 2);
        if ordered {
            replay
                .apply_agent_state_report(event(1, working()))
                .unwrap();
        } else {
            replay.ingest_output(&dialog_of(2)).unwrap();
            asks.causality = None;
        }
        let raised = applied(replay.apply_agent_state_report(asks).unwrap());
        assert_eq!(raised.approval_request.unwrap().dialog_name, None);
        assert!(!replay.attention_response_admitted(&raised.attention_id.unwrap()));
    }
}

/// Two requests wait at once: the program shows one, and the other once that
/// is answered, with no report in between. Each is shown over its own dialog,
/// whichever was reported first.
#[test]
fn requests_waiting_together_are_each_shown_over_their_dialog() {
    for reported in [[2, 3], [3, 2]] {
        let mut replay = in_a_turn();
        replay.ingest_output(&dialog_of(2)).unwrap();
        for (at, command) in reported.into_iter().enumerate() {
            ask_as(&mut replay, 2 + at as u64, command);
        }
        let first = assert_asks(&replay, 2);
        replay.record_controller_key_input();
        replay.ingest_output(&dialog_of(3)).unwrap();
        assert_ne!(assert_asks(&replay, 3), first);
        replay.ingest_output(WORKING).unwrap();
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, "both answered");
    }
}

/// Both may be reported before the Host reads the first dialog, and the
/// later event may arrive first. The one that is not shown waits as long as
/// the person takes to answer the other.
#[test]
fn requests_reported_before_their_dialog_is_read_wait_behind_it() {
    for reported in [[2, 3], [3, 2]] {
        for read_after in 0..=2 {
            let mut replay = in_a_turn();
            for (at, sequence) in reported.into_iter().enumerate() {
                if at == read_after {
                    replay.ingest_output(&dialog_of(2)).unwrap();
                }
                ask(&mut replay, sequence);
            }
            if read_after == 2 {
                replay.ingest_output(&dialog_of(2)).unwrap();
            }
            let case = format!("{reported:?}, read after {read_after}");
            let shown = |replay: &TerminalReplay| {
                let state = replay.agent_runtime_state().unwrap();
                let request = state.approval_request.as_ref();
                request.map(|request| request.summary.clone())
            };
            assert_eq!(shown(&replay).as_deref(), Some("command 2"), "{case}");
            let answered = Instant::now() + Duration::from_secs(60);
            replay.ingest_output_at(&dialog_of(3), answered).unwrap();
            assert_eq!(shown(&replay).as_deref(), Some("command 3"), "{case}");
        }
    }
}

/// Other reports may arrive between a request and the Host's read of its
/// dialog: another agent's tool call, or the turn's end beside its work.
#[test]
fn a_request_waits_for_its_dialog_past_other_reports() {
    let mut replay = in_a_turn();
    ask(&mut replay, 2);
    let mut agent = working();
    agent.background_work = true;
    replay.apply_agent_state_report(event(3, agent)).unwrap();
    let mut stopped = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    stopped.background_work = true;
    replay.apply_agent_state_report(event(4, stopped)).unwrap();
    replay.ingest_output(&dialog_of(2)).unwrap();
    assert_asks(&replay, 2);
    replay.ingest_output(WORKING).unwrap();
    assert!(replay.agent_runtime_state().unwrap().background_work);
}

/// The Host may read the end of one dialog and the next only after the next
/// request was reported. The old dialog's end is not the new request's.
#[test]
fn a_request_reported_before_the_last_dialogs_end_is_read_still_waits() {
    for in_one_read in [false, true] {
        let mut replay = in_a_turn();
        replay.ingest_output(&dialog_of(2)).unwrap();
        ask(&mut replay, 2);
        let first = assert_asks(&replay, 2);
        replay.record_controller_key_input();
        ask(&mut replay, 3);
        assert_eq!(
            replay.agent_runtime_state().unwrap().attention_id.as_ref(),
            Some(&first)
        );
        if in_one_read {
            replay
                .ingest_output(&[WORKING, &dialog_of(3)].concat())
                .unwrap();
        } else {
            replay.ingest_output(WORKING).unwrap();
            replay.ingest_output(&dialog_of(3)).unwrap();
        }
        assert_ne!(assert_asks(&replay, 3), first);
    }
}

/// While the program shows the prompt, no other report ends it: a background
/// agent's tool call, a message the person queued, the turn's end with work
/// still running, or the provider's own notice of the prompt. What they say
/// of the background shows once it is answered.
#[test]
fn a_shown_request_stands_whatever_else_is_reported() {
    let background = |mut report: AgentStateReportObservation| {
        report.background_work = true;
        report
    };
    let idle = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    let notice = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::ApprovalRequired,
        false,
    );
    for (case, report, background_after) in [
        ("an agent's tool call", background(working()), false),
        ("a queued message", working(), false),
        ("the turn's end beside work", background(idle.clone()), true),
        ("an idle report", idle, false),
        ("its notice", notice, false),
    ] {
        let mut replay = in_a_turn();
        replay.ingest_output(&dialog_of(2)).unwrap();
        ask(&mut replay, 2);
        let attention_id = assert_asks(&replay, 2);
        replay.apply_agent_state_report(event(3, report)).unwrap();
        assert_eq!(assert_asks(&replay, 2), attention_id, "{case}");
        replay.ingest_output(WORKING).unwrap();
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, case);
        assert_eq!(
            replay.agent_runtime_state().unwrap().background_work,
            background_after,
            "{case}"
        );
        // Nothing of it is left for the next dialog, whose own report raises
        // that request.
        replay.ingest_output(&dialog_of(4)).unwrap();
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, case);
    }
}

/// A request says nothing of the turn's end: a prompt typed over the turn
/// still waits for a turn of its own, so the old turn's Stop counts none.
#[test]
fn an_unshown_request_keeps_what_was_typed_over_its_turn() {
    let mut replay = in_a_turn();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
        .unwrap();
    ask(&mut replay, 2);
    stop(&mut replay, 3);
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        0
    );
}

/// Each request of a turn is its own: the next one is raised after the last
/// was answered, whoever answered that.
#[test]
fn the_next_request_is_raised_after_an_answered_one() {
    let mut replay = in_a_turn();
    let mut names = Vec::new();
    for sequence in 2..5 {
        replay.ingest_output(&dialog_of(sequence)).unwrap();
        ask(&mut replay, sequence);
        names.push(assert_asks(&replay, sequence));
        replay.ingest_output(WORKING).unwrap();
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, "answered");
    }
    names.dedup();
    assert_eq!(names.len(), 3, "each has its own name");
}

/// Output that is not about the dialog changes nothing of it.
#[test]
fn an_approval_stands_while_the_program_shows_its_dialog() {
    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_of(2)).unwrap();
    ask(&mut replay, 2);
    let attention_id = assert_asks(&replay, 2);
    for output in [
        dialog_of(2),
        b"plain output".to_vec(),
        b"\x1b]7501;state=working:id=agent:title=YmcgYQ==\x07".to_vec(),
    ] {
        replay.ingest_output(&output).unwrap();
        assert_eq!(assert_asks(&replay, 2), attention_id);
    }
}

/// The program comes to `idle` with no turn to report: the person denied the
/// request, their hook denied it and interrupted the turn, or an Escape
/// interrupted the approved tool, before or after the report arrived. The
/// provider waits, no turn is counted, and a sender's prompt is admitted.
#[test]
fn a_program_back_at_its_prompt_leaves_a_provider_that_waits() {
    type Step = fn(&mut TerminalReplay);
    let blocked: Step = |replay| drop(replay.ingest_output(&dialog_of(2)).unwrap());
    let works: Step = |replay| drop(replay.ingest_output(WORKING).unwrap());
    // The approved tool may have run for long.
    let idles: Step = |replay| {
        let later = Instant::now() + Duration::from_secs(60);
        drop(replay.ingest_output_at(IDLE, later).unwrap());
    };
    let reported: Step = |replay| ask(replay, 2);
    let cases: [(&str, &[Step]); 9] = [
        ("denied with Escape", &[blocked, reported, escape, idles]),
        ("denied by their hook", &[blocked, reported, idles]),
        (
            "denied before its report",
            &[blocked, escape, idles, reported],
        ),
        (
            "denied as its report came",
            &[blocked, escape, reported, idles],
        ),
        (
            "denied before the Host read its dialog",
            &[escape, blocked, reported, idles],
        ),
        (
            "the tool interrupted",
            &[blocked, reported, works, escape, idles],
        ),
        (
            "the tool interrupted, the report after the dialog",
            &[blocked, works, reported, escape, idles],
        ),
        (
            "the tool interrupted, the report after the key",
            &[blocked, works, escape, reported, idles],
        ),
        (
            "the tool interrupted, the report last",
            &[blocked, works, escape, idles, reported],
        ),
    ];
    for (case, steps) in cases {
        let mut replay = in_a_turn();
        for step in steps {
            step(&mut replay);
        }
        assert_asks_nothing(&replay, AgentRuntimeActivity::Waiting, case);
        assert!(!replay.has_interrupt_request(), "{case}");
        assert_eq!(
            replay.agent_prompt_admission(&existing_conversation_prompt_target()),
            AgentPromptAdmission::Eligible,
            "{case}"
        );
    }
}

/// A turn the program finished is the provider's to report: until its Stop
/// arrives the provider still works, so no sender's prompt lands before it.
#[test]
fn a_finished_turn_waits_for_its_stop() {
    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_of(2)).unwrap();
    ask(&mut replay, 2);
    replay.ingest_output(DONE).unwrap();
    assert_asks_nothing(&replay, AgentRuntimeActivity::Working, "done");
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    stop(&mut replay, 3);
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        1
    );
}

/// A background agent asks after the turn ended. Its answer leaves the
/// background work running as before: the provider's prompt takes input.
#[test]
fn a_background_agents_request_leaves_its_work_in_the_background() {
    for answered_before_the_report in [false, true] {
        let mut replay = with_background_work();
        replay.ingest_output(&dialog_of(4)).unwrap();
        if answered_before_the_report {
            replay.ingest_output(WORKING).unwrap();
            ask(&mut replay, 4);
        } else {
            ask(&mut replay, 4);
            assert_asks(&replay, 4);
            replay.ingest_output(WORKING).unwrap();
        }
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, "answered");
        assert!(replay.agent_runtime_state().unwrap().background_work);
        assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
    }
}

/// A program that reports no status shows the Host no dialog: the request is
/// raised at once, to answer in the terminal, and waits for the provider's
/// next report. So is one asked once the Host reads the terminal no more.
#[test]
fn without_a_program_status_the_provider_reports_alone_decide() {
    for stopped in [false, true] {
        let mut replay = if stopped {
            let mut replay = in_a_turn();
            replay.stop_reading_output();
            replay
        } else {
            let (mut replay, _) = provider_ready_for_agent_prompt();
            replay
                .apply_agent_state_report(event(1, working()))
                .unwrap();
            replay
        };
        ask(&mut replay, 2);
        replay.ingest_output(b"plain output").unwrap();
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(state.attention, AgentRuntimeAttention::ApprovalRequired);
        let request = state.approval_request.as_ref().unwrap();
        assert_eq!(request.summary, "command 2");
        assert_eq!(request.dialog_name, None);
        assert!(replay.has_open_provider_prompt());
        replay
            .apply_agent_state_report(event(3, working()))
            .unwrap();
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, "moved on");
    }
}

/// Only prompts follow the dialog. A failure shows whatever the program
/// reports, and a gate such as the sign-in ends only when the provider
/// reports it moved past it: leaving its screen signs nobody in.
#[test]
fn a_failure_and_a_gate_do_not_follow_the_dialog() {
    for (attention, startup_gate) in [
        (AgentRuntimeAttention::Error, None),
        (
            AgentRuntimeAttention::InputRequired,
            Some(AgentStartupGate::Login),
        ),
    ] {
        let mut replay = in_a_turn();
        let mut stopped = state_report(AgentRuntimeActivity::Waiting, attention, false);
        stopped.startup_gate = startup_gate;
        let raised = applied(replay.apply_agent_state_report(event(2, stopped)).unwrap());
        assert_eq!(raised.attention, attention);
        for status in [
            b"\x1b]7501;state=blocked:kind=auth:app=claude-code\x07".as_slice(),
            WORKING,
            IDLE,
        ] {
            replay.ingest_output(status).unwrap();
            let state = replay.agent_runtime_state().unwrap();
            assert_eq!(state.attention_id, raised.attention_id);
            assert_eq!(state.startup_gate, startup_gate);
        }
    }
}
