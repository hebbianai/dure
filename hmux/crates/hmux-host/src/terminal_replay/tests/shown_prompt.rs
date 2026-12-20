//! A question or approval of a provider reported through ordered events,
//! Claude Code's hooks, is what the program's dialog shows (see
//! `provider_prompt`). Claude Code 2.1.346 reports `blocked` as it runs its
//! PermissionRequest hooks, keeps it while any prompt waits, names what it
//! asks unless that is long, and reports no answer: not the person's, not
//! their own hook's (#1595, #1609).
use super::super::held_prompts::HELD_PROMPTS_GRACE;
use super::*;
use crate::local_protocol::{
    AgentApprovalChoice, AgentApprovalDialog, AgentApprovalDialogDrawing, AgentApprovalRequest,
    AgentInputReason, AgentStartupGate, AgentStateReportCausality,
};
use base64::Engine as _;

mod always;
mod kept;
mod offered;
mod outlived_turn;
mod plan;
mod question;

const WORKING: &[u8] = b"\x1b]7501;state=working:app=claude-code\x07";
/// A dialog whose name does not say what it asks, as for a long command.
const UNNAMED: &[u8] =
    b"\x1b]7501;state=blocked:kind=permission:msg=cGVybWlzc2lvbiBwcm9tcHQ=:app=claude-code\x07";
const IDLE: &[u8] = b"\x1b]7501;state=idle:app=claude-code\x07";
const DONE: &[u8] = b"\x1b]7501;state=done:app=claude-code\x07";

/// The dialog `name`, as the program reports it.
fn dialog(name: &str) -> Vec<u8> {
    dialog_of_kind("permission", name)
}

fn dialog_of_kind(kind: &str, name: &str) -> Vec<u8> {
    let name = base64::engine::general_purpose::STANDARD.encode(name);
    format!("\x1b]7501;state=blocked:kind={kind}:msg={name}:app=claude-code\x07").into_bytes()
}

/// What the program draws, its cursor at the pointer, to ask for `command`.
fn drawing(command: &str) -> Vec<u8> {
    let (top, request) = ("─".repeat(80), "╌".repeat(80));
    let rows = [
        &*top,
        " Bash command",
        "",
        &*request,
        &*format!(" {command}"),
        &*request,
        "",
        " Do you want to proceed?",
        " ❯ 1. Yes",
        "   2. No",
        "",
        " esc to cancel",
    ];
    format!("\x1b[2J\x1b[H{}\x1b[9;2H", rows.join("\r\n")).into_bytes()
}

/// The dialog of the request `ask` reports as event `sequence`, drawn and
/// reported.
fn dialog_of(sequence: u64) -> Vec<u8> {
    let command = format!("command {sequence}");
    [
        drawing(&command),
        dialog(&format!("approve Bash: {command}")),
    ]
    .concat()
}

/// The Host's periodic poll.
fn tick(replay: &mut TerminalReplay) {
    replay.expire_agent_runtime_state(Instant::now()).unwrap();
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

/// A provider that waits, in a terminal its dialogs fit.
fn provider_at_its_prompt() -> (TerminalReplay, AgentRuntimeStateProjection) {
    provider_ready(TerminalReplay::new(fence(), 24, 80, TerminalReplayLimits::default()).unwrap())
}

/// A provider in a turn, with its program working. Its next event is the
/// second.
fn in_a_turn() -> TerminalReplay {
    let (mut replay, _) = provider_at_its_prompt();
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
        whole: true,
        dialog: Some(AgentApprovalDialog {
            name: format!("approve Bash: command {command}"),
            drawing: Some(Box::new(AgentApprovalDialogDrawing {
                titles: vec!["Bash command".into()],
                subjects: vec![],
                lines: vec![format!("command {command}")],
                more_lines: false,
                questions: vec!["Do you want to proceed?".into()],
                first_option: "1. Yes".into(),
                hint: "esc to cancel".into(),
                keys: vec!["1".into(), "Escape".into()],
                always: None,
            })),
            terminal_only: false,
        }),
        dialog_name: None,
        always: None,
        reason: None,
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

/// The turn's Stop as event `sequence`, settled, with nothing left but prompts
/// scheduled to run later.
fn stop_with_only_scheduled_work(replay: &mut TerminalReplay, sequence: u64) {
    let mut ends = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    ends.background_work = true;
    ends.scheduled_only = true;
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
        (&request.dialog, &request.dialog_name),
        (&None, &Some(format!("approve Bash: command {sequence}"))),
    );
    assert!(replay.has_open_provider_prompt());
    assert_eq!(admission(replay), AgentPromptAdmission::Refused);
    let attention_id = state.attention_id.clone().unwrap();
    for (key, takes) in [
        ("1", true),
        ("Escape", true),
        ("2", false),
        ("Enter", false),
    ] {
        assert_eq!(admits(replay, &attention_id, key), takes, "{key}");
    }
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
        assert!(!admits(&replay, &attention_id, "1"), "{who}");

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
/// background as it asked runs on after it. A dialog that opens much later is
/// not that request's.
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

    let mut replay = in_a_turn();
    ask(&mut replay, 4);
    replay
        .ingest_output_at(&dialog_of(4), Instant::now() + Duration::from_secs(2))
        .unwrap();
    assert_asks_nothing(&replay, AgentRuntimeActivity::Working, "much later");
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
    assert!(!admits(replay, attention_id, "1"), "{case}");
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

        // The same when the report comes first.
        let mut replay = in_a_turn();
        ask(&mut replay, 2);
        replay.ingest_output(&shown).unwrap();
        assert_waits_in_the_terminal(&replay, case);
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
    assert!(!admits(&replay, "attention-1", "1"));
    replay.record_controller_key_input();
    replay.ingest_output(&dialog_of(2)).unwrap();
    ask(&mut replay, 2);
    let attention_id = assert_asks(&replay, 2);
    assert!(!admits(&replay, "attention-elsewhere", "1"));
    replay.record_controller_key_input();
    assert!(!admits(&replay, &attention_id, "1"));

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
        assert!(!admits(&replay, &attention_id, "1"), "{case}");
    }

    // A Host that reads the terminal no more knows no dialog.
    let (mut replay, attention_id) = asked();
    replay.stop_reading_output();
    assert!(!admits(&replay, &attention_id, "1"));

    // Nor does one whose program reports no status, or whose reporter sends
    // no order: the request is shown without its dialog, and takes no answer.
    for ordered in [true, false] {
        let (mut replay, _) = provider_at_its_prompt();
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
        assert!(!admits(&replay, &raised.attention_id.unwrap(), "1"));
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
        b"\x1b]0;a title\x07".to_vec(),
        b"\x1b]7501;state=working:id=agent:title=YmcgYQ==\x07".to_vec(),
    ] {
        replay.ingest_output(&output).unwrap();
        assert_eq!(assert_asks(&replay, 2), attention_id);
    }
}

type Step = fn(&mut TerminalReplay);

/// The program shows the dialog of command 2.
fn shows_its_dialog(replay: &mut TerminalReplay) {
    replay.ingest_output(&dialog_of(2)).unwrap();
}

/// The program works, as on the approved tool.
fn works(replay: &mut TerminalReplay) {
    replay.ingest_output(WORKING).unwrap();
}

/// The program is back at its prompt. The approved tool may have run for
/// long.
fn idles(replay: &mut TerminalReplay) {
    let later = Instant::now() + Duration::from_secs(60);
    replay.ingest_output_at(IDLE, later).unwrap();
}

/// The provider asks to run command 2, in its next event.
fn reports_the_request(replay: &mut TerminalReplay) {
    let sequence = replay.report_causality.as_ref().unwrap().sequence + 1;
    ask_as(replay, sequence, 2);
}

/// How a request of the turn ends with no turn to report: the person denied
/// it, their hook denied it and interrupted the turn, or an Escape
/// interrupted the approved tool, before or after the report arrived.
const INTERRUPTED: [(&str, &[Step]); 9] = [
    (
        "denied with Escape",
        &[shows_its_dialog, reports_the_request, escape, idles],
    ),
    (
        "denied by their hook",
        &[shows_its_dialog, reports_the_request, idles],
    ),
    (
        "denied before its report",
        &[shows_its_dialog, escape, idles, reports_the_request],
    ),
    (
        "denied as its report came",
        &[shows_its_dialog, escape, reports_the_request, idles],
    ),
    (
        "denied before the Host read its dialog",
        &[escape, shows_its_dialog, reports_the_request, idles],
    ),
    (
        "the tool interrupted",
        &[shows_its_dialog, reports_the_request, works, escape, idles],
    ),
    (
        "the tool interrupted, the report after the dialog",
        &[shows_its_dialog, works, reports_the_request, escape, idles],
    ),
    (
        "the tool interrupted, the report after the key",
        &[shows_its_dialog, works, escape, reports_the_request, idles],
    ),
    (
        "the tool interrupted, the report last",
        &[shows_its_dialog, works, escape, idles, reports_the_request],
    ),
];

/// The program comes to `idle` with no turn to report (`INTERRUPTED`). The
/// provider waits, no turn is counted, and a sender's prompt is admitted.
#[test]
fn a_program_back_at_its_prompt_leaves_a_provider_that_waits() {
    for (case, steps) in INTERRUPTED {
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
        assert!(replay.is_semantically_quiescent(), "{case}");
    }
}

/// The last turn ended beside work it left: cron jobs, a wakeup, a shell. A
/// job fires a turn, or the person sends one, and it ends with no turn to
/// report (`INTERRUPTED`). Claude Code 2.1.346 keeps that work through the
/// interrupt and runs no hook for it (#1714), so the provider is back where
/// that work left it: its prompt takes input, and the session is busy. Only
/// the end of a later turn says what is left.
#[test]
fn an_interrupted_turn_leaves_the_work_an_earlier_turn_left() {
    for (case, steps) in INTERRUPTED {
        let mut replay = with_background_work();
        replay
            .apply_agent_state_report(event(4, working()))
            .unwrap();
        assert!(!replay.agent_runtime_state().unwrap().background_work);
        for step in steps {
            step(&mut replay);
        }
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, case);
        assert!(
            replay.agent_runtime_state().unwrap().background_work,
            "{case}"
        );
        assert!(!replay.has_interrupt_request(), "{case}");
        assert_eq!(admission(&replay), AgentPromptAdmission::Eligible, "{case}");
        assert!(!replay.is_semantically_quiescent(), "{case}");

        // The next turn's end says that nothing is left.
        replay
            .apply_agent_state_report(event(6, working()))
            .unwrap();
        stop(&mut replay, 7);
        let ended = replay.agent_runtime_state().unwrap();
        assert_eq!(ended.activity, AgentRuntimeActivity::Waiting, "{case}");
        assert!(replay.is_semantically_quiescent(), "{case}");
    }
}

/// The last turn left only prompts scheduled to run later, so a stop may end
/// the provider. A later turn ends with no turn to report (`INTERRUPTED`): the
/// scheduled work stands, but that turn may have started work no report
/// named. The provider is busy and no stop boundary until a turn's end proves
/// again that only scheduled prompts are left.
#[test]
fn an_interrupted_turn_after_only_scheduled_work_is_no_stop_boundary() {
    for (case, steps) in INTERRUPTED {
        let mut replay = in_a_turn();
        stop_with_only_scheduled_work(&mut replay, 3);
        replay.ingest_output(DONE).unwrap();
        assert!(replay.is_scheduled_work_stop_boundary(), "{case}");
        replay
            .apply_agent_state_report(event(4, working()))
            .unwrap();
        replay.ingest_output(WORKING).unwrap();
        for step in steps {
            step(&mut replay);
        }
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, case);
        let state = replay.agent_runtime_state().unwrap();
        assert!(
            state.background_work && !state.scheduled_only,
            "{case}: {state:?}"
        );
        assert!(!replay.is_scheduled_work_stop_boundary(), "{case}");
        assert_eq!(admission(&replay), AgentPromptAdmission::Eligible, "{case}");

        // The next turn's end proves it again.
        let next = replay.report_causality.as_ref().unwrap().sequence + 1;
        replay
            .apply_agent_state_report(event(next, working()))
            .unwrap();
        replay.ingest_output(WORKING).unwrap();
        stop_with_only_scheduled_work(&mut replay, next + 1);
        replay.ingest_output(DONE).unwrap();
        assert!(replay.is_scheduled_work_stop_boundary(), "{case}");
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

/// A stop may end a provider with only scheduled prompts left while its
/// program rests. One that shows a dialog waits for the person, and one at
/// work took up a scheduled prompt whose report is still on its way.
#[test]
fn a_program_that_asks_or_works_is_no_scheduled_work_stop_boundary() {
    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_of(2)).unwrap();
    ask(&mut replay, 2);
    stop_with_only_scheduled_work(&mut replay, 3);
    for (status, at_boundary) in [(None, false), (Some(DONE), true), (Some(WORKING), false)] {
        if let Some(status) = status {
            replay.ingest_output(status).unwrap();
        }
        assert_eq!(
            replay.is_scheduled_work_stop_boundary(),
            at_boundary,
            "{:?}",
            replay.agent_runtime_state()
        );
    }
}

/// The turn left only prompts scheduled to run later. A request raised after
/// that asks for work of its own, which runs once it is answered.
#[test]
fn work_that_goes_on_after_an_answer_is_not_only_scheduled() {
    let mut replay = in_a_turn();
    stop_with_only_scheduled_work(&mut replay, 3);
    replay.ingest_output(DONE).unwrap();
    assert!(replay.is_scheduled_work_stop_boundary());
    // The end of the turn overtook the request's report.
    ask_as(&mut replay, 2, 4);
    replay.ingest_output(&dialog_of(4)).unwrap();
    assert_asks(&replay, 4);
    for (status, case) in [(None, "it asks"), (Some(WORKING), "its tool runs")] {
        if let Some(status) = status {
            replay.ingest_output(status).unwrap();
        }
        let state = replay.agent_runtime_state().unwrap();
        assert!(!state.scheduled_only, "{case}: {state:?}");
        assert!(!replay.is_scheduled_work_stop_boundary(), "{case}");
    }
}

/// A turn's end that says nothing is left counts as soon as it arrives,
/// though the next turn's begin supersedes it before it settles: an
/// interrupted turn after it leaves a provider that waits.
#[test]
fn a_superseded_turn_end_leaves_nothing_behind() {
    let mut replay = with_background_work();
    replay
        .apply_agent_state_report(event(4, working()))
        .unwrap();
    let mut ends = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
    );
    ends.turn_completion_id = Some("turn-1".into());
    replay.apply_agent_state_report(event(5, ends)).unwrap();
    replay
        .apply_agent_state_report(event(6, working()))
        .unwrap();
    let (case, steps) = INTERRUPTED[0];
    for step in steps {
        step(&mut replay);
    }
    assert_asks_nothing(&replay, AgentRuntimeActivity::Waiting, case);
    assert!(!replay.agent_runtime_state().unwrap().background_work);
    assert!(replay.is_semantically_quiescent());
}

/// After such an interrupted turn, the person's unsent text holds a
/// sender's messages at a prompt that would take them, so once their grace
/// is up they wait on the person, as at a waiting prompt.
#[test]
fn messages_held_after_an_interrupted_turn_wait_on_the_person() {
    let mut replay = with_background_work();
    replay
        .apply_agent_state_report(event(4, working()))
        .unwrap();
    for step in INTERRUPTED[0].1 {
        step(&mut replay);
    }
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("xxxxx"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay
        .hold_agent_prompt(AgentPromptKey::of(b"inbox message 1"), 1_000)
        .unwrap();
    let raised = replay
        .expire_agent_runtime_state(Instant::now() + HELD_PROMPTS_GRACE)
        .unwrap()
        .expect("the grace is up");
    assert_eq!(
        (raised.attention, raised.input_reason),
        (
            AgentRuntimeAttention::InputRequired,
            Some(AgentInputReason::HeldPrompts)
        )
    );
    assert!(!replay.is_semantically_quiescent());
}

/// A turn's end that a later event overtook still names work that may run:
/// hooks that overlap, such as a background agent's tool call beside the
/// turn's Stop, can arrive in either order. The provider rests beside that
/// work, and an interrupted turn after it leaves that work, as one after a
/// Stop read in order does.
#[test]
fn an_overtaken_turn_end_still_leaves_its_work() {
    let mut replay = in_a_turn();
    let mut agents_call = working();
    agents_call.background_work = true;
    replay
        .apply_agent_state_report(event(3, agents_call))
        .unwrap();
    let mut stopped = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    stopped.background_work = true;
    let AgentStateReportFold::Applied(rests) =
        replay.apply_agent_state_report(event(2, stopped)).unwrap()
    else {
        panic!("the overtaken end leaves the turn running");
    };
    assert_eq!(
        (rests.activity, rests.background_work),
        (AgentRuntimeActivity::Working, true)
    );
    replay
        .apply_agent_state_report(event(4, working()))
        .unwrap();
    let (case, steps) = INTERRUPTED[0];
    for step in steps {
        step(&mut replay);
    }
    assert_asks_nothing(&replay, AgentRuntimeActivity::Working, case);
    assert!(replay.agent_runtime_state().unwrap().background_work);
    assert!(!replay.is_semantically_quiescent());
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
            let (mut replay, _) = provider_at_its_prompt();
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

/// Two requests whose dialogs have one name wait at once: the dialog on the
/// terminal may be either's, so it is shown without a request and takes no
/// answer, in any order of reports. So is the next one of the turn, however
/// late. In the next turn the same command can be asked and answered.
#[test]
fn requests_that_share_a_name_are_answered_in_the_terminal() {
    type Step = fn(&mut TerminalReplay);
    let shown: Step = |replay| drop(replay.ingest_output(&dialog_of(2)).unwrap());
    let first: Step = |replay| ask_as(replay, 2, 2);
    let second: Step = |replay| ask_as(replay, 3, 2);
    let cases: [(&str, &[Step]); 5] = [
        ("over the dialog", &[shown, first, second]),
        ("around the dialog", &[first, shown, second]),
        ("before the dialog", &[first, second, shown]),
        ("over it, out of order", &[shown, second, first]),
        ("before it, out of order", &[second, first, shown]),
    ];
    for (case, steps) in cases {
        let mut replay = in_a_turn();
        for step in steps {
            step(&mut replay);
        }
        assert_waits_in_the_terminal(&replay, case);
        replay.ingest_output(WORKING).unwrap();
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, case);
        replay.ingest_output(&dialog_of(2)).unwrap();
        assert_waits_in_the_terminal(&replay, case);

        let now = Instant::now();
        replay.ingest_output_at(WORKING, now).unwrap();
        let later = now + Duration::from_secs(60);
        replay.ingest_output_at(&dialog_of(2), later).unwrap();
        ask_as(&mut replay, 4, 2);
        assert_waits_in_the_terminal(&replay, case);

        replay.ingest_output(WORKING).unwrap();
        stop(&mut replay, 5);
        replay.ingest_output(&dialog_of(2)).unwrap();
        ask_as(&mut replay, 6, 2);
        assert_asks(&replay, 2);
    }
}

/// A request whose dialog did not open in time is waited for no longer, but
/// may still be asked: a background agent's dialog opens only after the
/// person's own hooks ran. Until the turn and its background work end, no
/// other request takes an answer under its name.
#[test]
fn a_forgotten_request_keeps_its_name() {
    let forgotten = |background: bool| {
        let mut replay = if background {
            with_background_work()
        } else {
            in_a_turn()
        };
        let now = Instant::now();
        ask_as(&mut replay, 4, 2);
        // Another request's dialog, much later, finds it expired.
        let later = now + Duration::from_secs(10);
        replay.ingest_output_at(&dialog_of(3), later).unwrap();
        replay.ingest_output_at(WORKING, later).unwrap();
        replay
    };
    let asked_again = |mut replay: TerminalReplay, sequence| {
        replay.ingest_output(&dialog_of(2)).unwrap();
        ask_as(&mut replay, sequence, 2);
        replay
    };
    for background in [false, true] {
        let replay = asked_again(forgotten(background), 5);
        assert_waits_in_the_terminal(&replay, "its name again");
        // Another name is its own.
        let mut replay = forgotten(background);
        replay.ingest_output(&dialog_of(5)).unwrap();
        ask(&mut replay, 5);
        assert_asks(&replay, 5);
    }

    // A failed turn says nothing of the dialog that stands.
    let mut replay = with_background_work();
    replay.ingest_output(&dialog_of(2)).unwrap();
    ask_as(&mut replay, 4, 2);
    assert_asks(&replay, 2);
    let failed = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::Error,
        false,
    );
    replay.apply_agent_state_report(event(5, failed)).unwrap();
    ask_as(&mut replay, 6, 2);
    assert_waits_in_the_terminal(&replay, "over the dialog of the failed turn");

    // One reported while the program said nothing of itself yet, in order or
    // not, or while a sign-in stood.
    for (first, case) in [(1, "in order"), (2, "overtaken")] {
        let (mut replay, _) = provider_at_its_prompt();
        for sequence in [first, 3 - first] {
            let report = if sequence == first {
                working()
            } else {
                approval_event(sequence, 2)
            };
            replay
                .apply_agent_state_report(event(sequence, report))
                .unwrap();
        }
        replay.ingest_output(WORKING).unwrap();
        assert_waits_in_the_terminal(&asked_again(replay, 3), case);
    }
    let mut replay = in_a_turn();
    let mut signed_out = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    signed_out.startup_gate = Some(AgentStartupGate::Login);
    replay
        .apply_agent_state_report(event(2, signed_out))
        .unwrap();
    ask_as(&mut replay, 3, 2);
    replay
        .apply_agent_state_report(event(4, working()))
        .unwrap();
    assert_waits_in_the_terminal(&asked_again(replay, 5), "a sign-in stood");

    // A turn that stops beside its background work leaves that to ask.
    let mut replay = forgotten(true);
    let mut stopped = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    stopped.background_work = true;
    replay.apply_agent_state_report(event(5, stopped)).unwrap();
    assert_waits_in_the_terminal(&asked_again(replay, 6), "its background work runs");
    for stop in [stop, stop_with_only_scheduled_work] {
        let mut replay = forgotten(false);
        stop(&mut replay, 5);
        assert_asks(&asked_again(replay, 6), 2);
    }
    let mut replay = forgotten(true);
    replay.ingest_output(IDLE).unwrap();
    assert_asks(&asked_again(replay, 6), 2);
    // Also an interrupted turn, after work that no prompt stood beside.
    let mut replay = forgotten(false);
    replay
        .apply_agent_state_report(event(5, working()))
        .unwrap();
    replay.ingest_output(IDLE).unwrap();
    assert_asks(&asked_again(replay, 6), 2);
}

/// A request is shown only by a dialog that opened at most three seconds
/// before its report. One that stood longer under its name is another's, and
/// the request waits for its own.
#[test]
fn a_request_is_shown_only_by_a_dialog_that_just_opened() {
    let ago = |seconds| Instant::now().checked_sub(Duration::from_secs(seconds));
    for (seconds, shown) in [(2, true), (4, false)] {
        let mut replay = in_a_turn();
        let Some(opened) = ago(seconds) else { return };
        replay.ingest_output_at(&dialog_of(2), opened).unwrap();
        ask(&mut replay, 2);
        if shown {
            assert_asks(&replay, 2);
            continue;
        }
        assert_waits_in_the_terminal(&replay, "another's dialog");
        // Neither does anything else the program reports meanwhile.
        replay
            .ingest_output(b"\x1b]7501;state=working:id=agent:title=YmcgYQ==\x07")
            .unwrap();
        assert_waits_in_the_terminal(&replay, "another's dialog");
        replay.ingest_output(WORKING).unwrap();
        replay.ingest_output(&dialog_of(2)).unwrap();
        assert_asks(&replay, 2);
    }

    // The time is the name's: another dialog stood before it.
    let Some(opened) = ago(60) else { return };
    let mut replay = in_a_turn();
    replay.ingest_output_at(&dialog_of(3), opened).unwrap();
    replay.ingest_output(&dialog_of(2)).unwrap();
    ask(&mut replay, 2);
    assert_asks(&replay, 2);
}

/// The program goes from an answered dialog to the next one directly. No key
/// answered that one yet.
#[test]
fn the_next_dialog_takes_its_own_answer() {
    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_of(2)).unwrap();
    ask(&mut replay, 2);
    ask(&mut replay, 3);
    let first = assert_asks(&replay, 2);
    replay.record_controller_key_input();
    replay.record_controller_non_inserting_key().unwrap();
    assert!(!admits(&replay, &first, "1"));
    replay.ingest_output(&dialog_of(3)).unwrap();
    assert_ne!(assert_asks(&replay, 3), first);
}

/// A dialog that does not show its request as it is still names it: the
/// request is shown over it, to answer in the terminal, and another request of
/// that name with it.
#[test]
fn a_request_its_dialog_does_not_show_is_answered_in_the_terminal() {
    let unanswerable = |sequence| {
        let mut asks = approval_event(sequence, 2);
        let request = asks.approval_request.as_mut().unwrap();
        request.dialog.as_mut().unwrap().drawing = None;
        asks
    };
    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_of(2)).unwrap();
    let raised = applied(replay.apply_agent_state_report(unanswerable(2)).unwrap());
    let request = raised.approval_request.unwrap();
    assert_eq!(request.summary, "command 2");
    assert_eq!((request.dialog, request.dialog_name), (None, None));
    let attention_id = raised.attention_id.unwrap();
    assert!(!admits(&replay, &attention_id, "1") && !admits(&replay, &attention_id, "Escape"));
    ask_as(&mut replay, 3, 2);
    assert_waits_in_the_terminal(&replay, "another of that name");
}

/// An answer's key is admitted only into the dialog on the live screen: not
/// while anything else is drawn, a change of the screen is under way, or keys
/// may have answered the dialog before its request was raised.
#[test]
fn an_answer_is_admitted_only_while_the_screen_takes_it() {
    for (output, case) in [
        (b"\x1b[2J\x1b[Ha menu".to_vec(), "a menu"),
        (drawing("command 3"), "another command"),
        (b"\x1b[12;1H\x1b[2K".to_vec(), "half of it"),
        (b"\x1b[12;1H".to_vec(), "the cursor elsewhere"),
        (b"\x1b[?2026h".to_vec(), "an update under way"),
    ] {
        let mut replay = in_a_turn();
        replay.ingest_output(&dialog_of(2)).unwrap();
        ask(&mut replay, 2);
        let attention_id = assert_asks(&replay, 2);
        replay.ingest_output(&output).unwrap();
        for key in ["1", "Escape"] {
            assert!(!admits(&replay, &attention_id, key), "{case}: {key}");
        }
        // The request still waits, and takes its answer once it is back.
        replay.ingest_output(b"\x1b[?2026l").unwrap();
        replay.ingest_output(&dialog_of(2)).unwrap();
        assert_eq!(assert_asks(&replay, 2), attention_id, "{case}");
    }

    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_of(2)).unwrap();
    escape(&mut replay);
    ask(&mut replay, 2);
    let state = replay.agent_runtime_state().unwrap();
    let attention_id = state.attention_id.clone().unwrap();
    assert!(!admits(&replay, &attention_id, "1"), "a key came before it");
}

/// Where the Host could not apply all of the program's output first, an
/// approval takes an answer only after the program was quiet, and never more
/// or less than one key.
#[test]
fn an_unsettled_answer_waits_for_a_quiet_program() {
    let mut replay = in_a_turn();
    let shown = Instant::now();
    replay.ingest_output_at(&dialog_of(2), shown).unwrap();
    ask(&mut replay, 2);
    let answer = AttentionResponse {
        expected_attention_id: assert_asks(&replay, 2),
        key: Some("1".into()),
        arrived_at: shown,
    };
    for (after_ms, read, admitted) in [
        (0, ProgramStatusRead::Settled, true),
        (0, ProgramStatusRead::Unsettled, false),
        (249, ProgramStatusRead::Unsettled, false),
        (250, ProgramStatusRead::Unsettled, true),
    ] {
        let at = shown + Duration::from_millis(after_ms);
        assert_eq!(
            replay.attention_response_admitted(&answer, read, at),
            admitted,
            "{after_ms} ms, {read:?}"
        );
    }
    let chord = AttentionResponse {
        key: None,
        ..answer
    };
    assert!(!replay.attention_response_admitted(&chord, ProgramStatusRead::Settled, shown));
}

/// A question asked while another dialog is open is raised with its own, and
/// the second of two at once with the second dialog.
#[test]
fn a_question_asked_behind_another_dialog_is_raised_with_its_own() {
    let question = |name: &str| dialog_of_kind("question", name);
    let ask_question = |replay: &mut TerminalReplay, sequence| {
        let asks = state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::InputRequired,
            false,
        );
        replay
            .apply_agent_state_report(event(sequence, asks))
            .unwrap();
    };
    let attention = |replay: &TerminalReplay| {
        let state = replay.agent_runtime_state().unwrap();
        (state.attention, state.attention_id.clone())
    };
    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_of(2)).unwrap();
    ask(&mut replay, 2);
    ask_question(&mut replay, 4);
    ask_question(&mut replay, 3);
    assert_asks(&replay, 2);
    let answered = Instant::now() + Duration::from_secs(60);
    replay
        .ingest_output_at(&question("one?"), answered)
        .unwrap();
    let first = attention(&replay);
    assert_eq!(first.0, AgentRuntimeAttention::InputRequired);
    let at = answered + Duration::from_secs(60);
    replay.ingest_output_at(WORKING, at).unwrap();
    replay.ingest_output_at(&question("two?"), at).unwrap();
    let second = attention(&replay);
    assert_eq!(second.0, AgentRuntimeAttention::InputRequired);
    assert_ne!(second.1, first.1);
}

/// What waits is forgotten once the program is back at its own prompt, and
/// the oldest once too many wait.
#[test]
fn waiting_requests_are_forgotten() {
    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_of(2)).unwrap();
    for sequence in 2..4 {
        ask(&mut replay, sequence);
    }
    replay.ingest_output(IDLE).unwrap();
    replay.ingest_output(&dialog_of(3)).unwrap();
    assert_asks_nothing(&replay, AgentRuntimeActivity::Waiting, "idle");

    // Over the first one's dialog, sixteen more: those all wait. One more
    // pushes out the oldest, and then no dialog of the turn is sure to be any
    // request's, not even the one that stands.
    for (more, sure) in [(16, true), (17, false)] {
        let mut replay = in_a_turn();
        replay.ingest_output(&dialog_of(2)).unwrap();
        for sequence in 2..=2 + more {
            ask(&mut replay, sequence);
        }
        for command in [2, 3, 10] {
            replay.ingest_output(&dialog_of(command)).unwrap();
            if sure {
                assert_asks(&replay, command);
            } else {
                assert_waits_in_the_terminal(&replay, "one was pushed out");
            }
        }
        replay.ingest_output(WORKING).unwrap();
        stop(&mut replay, 30);
        replay.ingest_output(&dialog_of(31)).unwrap();
        ask(&mut replay, 31);
        assert_asks(&replay, 31);
    }
}

/// A sign-in the provider is stopped at stays what it waits for, whatever
/// dialog opens over it and whoever still waits for one.
#[test]
fn a_gate_stands_over_the_dialog_of_a_waiting_request() {
    let mut replay = in_a_turn();
    ask(&mut replay, 2);
    let mut stopped = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    stopped.startup_gate = Some(AgentStartupGate::Login);
    let raised = applied(replay.apply_agent_state_report(event(3, stopped)).unwrap());
    for shown in [dialog_of(2), dialog("permission prompt")] {
        replay.ingest_output(&shown).unwrap();
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(state.attention_id, raised.attention_id);
        assert_eq!(state.startup_gate, Some(AgentStartupGate::Login));
    }
}

/// A report a later event overtook adds only a prompt that may still wait: not
/// one the Host already read, and nothing where the program reports nothing.
#[test]
fn an_overtaken_report_adds_only_a_prompt_that_may_wait() {
    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_of(2)).unwrap();
    ask(&mut replay, 2);
    let attention_id = assert_asks(&replay, 2);
    for (report, case) in [
        (approval_event(2, 2), "read already"),
        (event(1, working()), "no prompt"),
    ] {
        let fold = replay.apply_agent_state_report(report).unwrap();
        assert!(matches!(fold, AgentStateReportFold::NoOp), "{case}");
        assert_eq!(assert_asks(&replay, 2), attention_id, "{case}");
    }

    let (mut replay, _) = provider_at_its_prompt();
    replay
        .apply_agent_state_report(event(3, working()))
        .unwrap();
    let fold = replay
        .apply_agent_state_report(approval_event(2, 2))
        .unwrap();
    assert!(matches!(fold, AgentStateReportFold::NoOp));
    assert_asks_nothing(&replay, AgentRuntimeActivity::Working, "no status");
}
