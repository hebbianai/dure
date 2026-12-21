//! A background agent's question or approval that outlives the turn it was
//! asked in (#2705). As Claude Code 2.1.351 was recorded doing: a background
//! agent asks while the main turn runs, the turn ends while that dialog
//! stands (its Stop names the agent among the work it leaves), and the person
//! answers in the terminal. The program then reports `working` until the
//! agent's work ends, which can take minutes, and no hook runs in between.
//! The agent rests beside that work: its prompt takes a message.
use super::super::super::provider_prompt::REPORT_DELAY;
use super::question::{ask_question, question_dialog};
use super::*;

/// How the person answers in the terminal.
#[derive(Clone, Copy, Debug)]
enum Answer {
    /// Enter on the option the pointer is on.
    Enter,
    /// The key of an option, such as `1` to allow or `2` to deny.
    Key(&'static str),
    /// Escape, which denies.
    Escape,
    /// Down to the next option, then Enter. The Host cannot count what an
    /// arrow does to a line: at a prompt it may recall one.
    NextOption,
}

const ANSWERS: [Answer; 5] = [
    Answer::Enter,
    Answer::Key("1"),
    Answer::Key("2"),
    Answer::Escape,
    Answer::NextOption,
];

impl Answer {
    fn press(self, replay: &mut TerminalReplay) {
        match self {
            Self::Enter => {
                replay.record_controller_key_input();
                replay
                    .record_controller_submit(
                        SubmitWrite::OrdinaryEnter,
                        ProgramStatusRead::Settled,
                    )
                    .unwrap();
            }
            Self::Key(key) => {
                replay.record_controller_key_input();
                replay
                    .record_controller_draft_edit(
                        ControllerDraftEdit::inserted(key),
                        ProgramStatusRead::Settled,
                    )
                    .unwrap();
            }
            Self::Escape => escape(replay),
            Self::NextOption => {
                replay.record_controller_key_input();
                replay
                    .record_controller_draft_edit(
                        ControllerDraftEdit::InsertedUncounted,
                        ProgramStatusRead::Settled,
                    )
                    .unwrap();
                Self::Enter.press(replay);
            }
        }
    }
}

/// How the end of the main turn reaches the Host.
#[derive(Clone, Copy, Debug)]
enum TurnEnd {
    /// In order, as event 4.
    InOrder,
    /// After another agent's tool call, event 5, that began after it.
    Overtaken,
}

/// A background agent's tool call, as event `sequence`.
fn agents_tool_call(replay: &mut TerminalReplay, sequence: u64) {
    let mut call = working();
    call.background_work = true;
    replay
        .apply_agent_state_report(event(sequence, call))
        .unwrap();
}

/// The end of the main turn, which leaves its background work running.
fn turn_end() -> AgentStateReportObservation {
    let mut stopped = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    stopped.background_work = true;
    stopped
}

/// The main turn ends beside the work it leaves, as event 4.
fn turn_ends_beside_work(replay: &mut TerminalReplay, end: TurnEnd) {
    if matches!(end, TurnEnd::Overtaken) {
        agents_tool_call(replay, 5);
    }
    replay
        .apply_agent_state_report(event(4, turn_end()))
        .unwrap();
}

/// In a turn, a background agent asks to run command 3 (events 2 and 3), and
/// the turn ends while the program shows that dialog.
fn asked_by_an_agent_that_outlives_the_turn(end: TurnEnd) -> TerminalReplay {
    let mut replay = in_a_turn();
    agents_tool_call(&mut replay, 2);
    ask(&mut replay, 3);
    replay.ingest_output(&dialog_of(3)).unwrap();
    assert_asks(&replay, 3);
    turn_ends_beside_work(&mut replay, end);
    assert_asks(&replay, 3);
    replay
}

/// The program closed the dialog at `left` and works on. The agent rests
/// beside its background work: no turn of its own runs, and nothing waits
/// for the person. A turn the answer began, had the dialog closed before it,
/// is reported within `REPORT_DELAY`; until then a sender's prompt waits for
/// that report, and after it the prompt takes one.
fn assert_rests_beside_its_work(
    replay: &mut TerminalReplay,
    left: Instant,
    answer_submits: bool,
    case: &str,
) {
    assert_asks_nothing(replay, AgentRuntimeActivity::Working, case);
    assert!(
        replay.agent_runtime_state().unwrap().background_work,
        "{case}"
    );
    assert!(!replay.has_open_provider_prompt(), "{case}");
    replay
        .expire_agent_runtime_state(left + REPORT_DELAY - Duration::from_millis(1))
        .unwrap();
    let before = if answer_submits {
        AgentPromptAdmission::Refused
    } else {
        AgentPromptAdmission::Eligible
    };
    assert_eq!(admission(replay), before, "{case}");
    replay
        .expire_agent_runtime_state(left + REPORT_DELAY)
        .unwrap();
    assert!(!replay.has_pending_controller_input(), "{case}");
    assert_eq!(admission(replay), AgentPromptAdmission::Eligible, "{case}");
    assert!(!replay.is_semantically_quiescent(), "{case}");
}

/// The recorded order, whichever way the person answers and in whichever
/// order the turn's end arrives.
#[test]
fn an_answer_after_the_turn_ended_leaves_the_agent_resting_beside_its_work() {
    for end in [TurnEnd::InOrder, TurnEnd::Overtaken] {
        for answer in ANSWERS {
            let case = format!("{end:?}, {answer:?}");
            let mut replay = asked_by_an_agent_that_outlives_the_turn(end);
            answer.press(&mut replay);
            let left = Instant::now();
            replay.ingest_output_at(WORKING, left).unwrap();
            let submits = !matches!(answer, Answer::Escape);
            assert_rests_beside_its_work(&mut replay, left, submits, &case);
        }
    }
}

/// The agent asks again once the first answer let it go on: the second
/// request is raised over its own dialog, and its answer leaves the agent
/// resting beside its work as the first did.
#[test]
fn an_agent_that_asks_twice_after_the_turn_ended() {
    let mut replay = asked_by_an_agent_that_outlives_the_turn(TurnEnd::InOrder);
    Answer::Enter.press(&mut replay);
    let left = Instant::now();
    replay.ingest_output_at(WORKING, left).unwrap();
    assert_rests_beside_its_work(&mut replay, left, true, "the first");

    agents_tool_call(&mut replay, 6);
    ask(&mut replay, 7);
    replay.ingest_output(&dialog_of(7)).unwrap();
    assert_asks(&replay, 7);
    Answer::Enter.press(&mut replay);
    let left = Instant::now();
    replay.ingest_output_at(WORKING, left).unwrap();
    assert_rests_beside_its_work(&mut replay, left, true, "the second");
}

/// Two background agents ask at once, both before the turn ends. As the
/// person answers the first, the program shows the second's dialog, with no
/// report in between, and the person answers that too.
///
/// Under its own name a key there is surely that dialog's. Under the same
/// name, as when both ask for the same command, or for any long one, which
/// Claude names only `permission prompt`, the program says nothing new: an
/// arrow there may have recalled a prompt the Enter then sent, had the
/// dialog closed already, and no turn reported in time says it did not. A
/// digit there stands as typed text until the screen shows the line empty
/// (`counted_text_gone`), which this fixture never draws.
#[test]
fn a_second_agents_dialog_that_follows_the_first_at_once() {
    let same_name = [Answer::Enter, Answer::Escape, Answer::NextOption];
    for (name, command, answers) in [
        ("another name", 5, &ANSWERS[..]),
        ("the same name", 3, &same_name[..]),
    ] {
        for answer in answers {
            let case = format!("{name}, {answer:?}");
            let mut replay = in_a_turn();
            agents_tool_call(&mut replay, 2);
            ask(&mut replay, 3);
            agents_tool_call(&mut replay, 4);
            ask_as(&mut replay, 5, command);
            replay.ingest_output(&dialog_of(3)).unwrap();
            replay
                .apply_agent_state_report(event(6, turn_end()))
                .unwrap();
            Answer::Enter.press(&mut replay);
            replay.ingest_output(&dialog_of(command)).unwrap();
            answer.press(&mut replay);
            let left = Instant::now();
            replay.ingest_output_at(WORKING, left).unwrap();
            assert_rests_beside_its_work(&mut replay, left, true, &case);
        }
    }
}

/// A prompt the person types at the program's prompt once the dialog closed
/// is no answer, and leaving the dialog does not settle it. It waits for its
/// own report or its own look at the prompt, as any Enter beside background
/// work does: while the program never draws it sent, it stands past the time
/// the answer before it would have been settled.
#[test]
fn a_prompt_typed_after_the_answer_waits_for_its_report() {
    let mut replay = asked_by_an_agent_that_outlives_the_turn(TurnEnd::InOrder);
    Answer::Enter.press(&mut replay);
    let left = Instant::now();
    replay.ingest_output_at(WORKING, left).unwrap();
    replay.record_controller_key_input();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("Say hi."),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    let later = left + 3 * REPORT_DELAY;
    replay.expire_agent_runtime_state(later).unwrap();
    assert!(replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission_at(&existing_conversation_prompt_target(), later),
        AgentPromptAdmission::Refused
    );
    replay
        .apply_agent_state_report(event(7, working()))
        .unwrap();
    assert!(!replay.has_pending_controller_input());
}

/// Text the person typed at the prompt between two dialogs, then sent with
/// an Enter the next dialog may have taken instead, may still stand unsent
/// under it: the Enter waits for its own report, as any prompt does, and no
/// message is written over that text.
#[test]
fn text_typed_between_two_dialogs_waits_for_its_own_report() {
    let mut replay = in_a_turn();
    agents_tool_call(&mut replay, 2);
    ask(&mut replay, 3);
    agents_tool_call(&mut replay, 4);
    ask(&mut replay, 5);
    replay.ingest_output(&dialog_of(3)).unwrap();
    replay
        .apply_agent_state_report(event(6, turn_end()))
        .unwrap();
    Answer::Enter.press(&mut replay);
    replay.ingest_output(WORKING).unwrap();
    replay.record_controller_key_input();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("Say hi."),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay.ingest_output(&dialog_of(5)).unwrap();
    Answer::Enter.press(&mut replay);
    let left = Instant::now();
    replay.ingest_output_at(WORKING, left).unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&while_working_prompt_target()),
        AgentPromptAdmission::Refused,
        "leaving the dialog settles no text the Host counted"
    );
    replay
        .expire_agent_runtime_state(left + 3 * REPORT_DELAY)
        .unwrap();
    assert!(replay.has_pending_controller_input());
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    replay
        .apply_agent_state_report(event(7, working()))
        .unwrap();
    assert!(!replay.has_pending_controller_input());
}

/// A question a background agent asks goes the same way as its approval.
#[test]
fn a_question_answered_after_the_turn_ended() {
    let mut replay = in_a_turn();
    agents_tool_call(&mut replay, 2);
    ask_question(&mut replay, 3);
    replay.ingest_output(&question_dialog()).unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().attention,
        AgentRuntimeAttention::InputRequired
    );
    turn_ends_beside_work(&mut replay, TurnEnd::InOrder);
    Answer::Enter.press(&mut replay);
    let left = Instant::now();
    replay.ingest_output_at(WORKING, left).unwrap();
    assert_rests_beside_its_work(&mut replay, left, true, "a question");
}

/// The answer began a turn after all, as one does when the dialog closed
/// just before the key reached the program: that turn's report comes in
/// time, and the agent works on it, its prompt closed.
#[test]
fn a_turn_the_answer_began_is_awaited() {
    let mut replay = asked_by_an_agent_that_outlives_the_turn(TurnEnd::InOrder);
    Answer::Enter.press(&mut replay);
    let left = Instant::now();
    replay.ingest_output_at(WORKING, left).unwrap();
    let mut begins = working();
    begins.causality = Some(AgentStateReportCausality {
        sequence: 6,
        work_id: Some("turn-2".into()),
    });
    replay.apply_agent_state_report(begins).unwrap();
    replay
        .expire_agent_runtime_state(left + REPORT_DELAY)
        .unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (state.activity, state.background_work),
        (AgentRuntimeActivity::Working, false)
    );
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
}

/// An earlier turn's end, overtaken by the events of the turn the agent
/// asked in, says nothing of that turn: it still runs once the answer is in.
#[test]
fn an_earlier_turns_overtaken_end_leaves_the_turn_running() {
    let (mut replay, _) = provider_at_its_prompt();
    replay
        .apply_agent_state_report(event(2, working()))
        .unwrap();
    replay.ingest_output(WORKING).unwrap();
    agents_tool_call(&mut replay, 3);
    ask(&mut replay, 4);
    replay.ingest_output(&dialog_of(4)).unwrap();
    assert_asks(&replay, 4);
    let mut earlier = turn_end();
    earlier.causality = Some(AgentStateReportCausality {
        sequence: 1,
        work_id: Some("turn-0".into()),
    });
    replay.apply_agent_state_report(earlier).unwrap();
    Answer::Enter.press(&mut replay);
    replay.ingest_output(WORKING).unwrap();
    assert_asks_nothing(&replay, AgentRuntimeActivity::Working, "earlier end");
    assert!(!replay.agent_runtime_state().unwrap().background_work);
}

/// The turn's end arrives after the person answered, overtaken by the
/// agent's next tool call, while the program still shows the dialog: the
/// answer lets that work go on all the same.
#[test]
fn an_end_that_arrives_after_the_answer() {
    let mut replay = in_a_turn();
    agents_tool_call(&mut replay, 2);
    ask(&mut replay, 3);
    replay.ingest_output(&dialog_of(3)).unwrap();
    agents_tool_call(&mut replay, 5);
    Answer::Enter.press(&mut replay);
    replay
        .apply_agent_state_report(event(4, turn_end()))
        .unwrap();
    let left = Instant::now();
    replay.ingest_output_at(WORKING, left).unwrap();
    assert_rests_beside_its_work(&mut replay, left, true, "a late end");
}

/// The turn's end arrives once the program left the dialog, overtaken by the
/// agent's next tool call: the answer let that work go on all the same.
#[test]
fn an_end_that_arrives_after_the_dialog_closed() {
    for answer in ANSWERS {
        let case = format!("{answer:?}");
        let mut replay = in_a_turn();
        agents_tool_call(&mut replay, 2);
        ask(&mut replay, 3);
        replay.ingest_output(&dialog_of(3)).unwrap();
        agents_tool_call(&mut replay, 5);
        answer.press(&mut replay);
        let left = Instant::now();
        replay.ingest_output_at(WORKING, left).unwrap();
        replay
            .apply_agent_state_report(event(4, turn_end()))
            .unwrap();
        let submits = !matches!(answer, Answer::Escape);
        assert_rests_beside_its_work(&mut replay, left, submits, &case);
    }
}

/// A Stop hook kept the turn going, and the end of that continuation
/// overtook the first Stop while it settles: that later end counts the turn
/// and says what is left, as when the two arrive in order.
#[test]
fn an_overtaken_end_leaves_a_later_end_to_settle() {
    let mut replay = in_a_turn();
    let counted = replay.agent_runtime_state().unwrap().turn_completed_count;
    let mut ends = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
    );
    ends.turn_completion_id = Some("turn-1".into());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(event(3, ends), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(event(2, turn_end()), now)
        .unwrap();
    replay
        .expire_agent_runtime_state(now + Duration::from_secs(1))
        .unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(
        (state.activity, state.turn_completed_count),
        (AgentRuntimeActivity::Waiting, counted + 1)
    );
}

/// No dialog stands when the turn ends: the agent rests beside the work it
/// left, in whichever order that end arrives.
#[test]
fn a_turn_that_ends_beside_its_work_with_no_dialog() {
    for end in [TurnEnd::InOrder, TurnEnd::Overtaken] {
        let case = format!("{end:?}");
        let mut replay = in_a_turn();
        agents_tool_call(&mut replay, 2);
        turn_ends_beside_work(&mut replay, end);
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(
            (state.activity, state.background_work),
            (AgentRuntimeActivity::Working, true),
            "{case}"
        );
        assert_eq!(admission(&replay), AgentPromptAdmission::Eligible, "{case}");
        // The agent's next tool call says nothing of the main turn.
        agents_tool_call(&mut replay, 6);
        assert!(
            replay.agent_runtime_state().unwrap().background_work,
            "{case}"
        );
    }
}

/// A Stop hook kept the turn going: its end, overtaken by the turn's next
/// tool call and the approval that call asks for, says nothing of what the
/// approval lets go on, which is the turn itself.
#[test]
fn an_end_the_turn_went_on_from() {
    let mut replay = in_a_turn();
    replay
        .apply_agent_state_report(event(3, working()))
        .unwrap();
    ask(&mut replay, 4);
    replay.ingest_output(&dialog_of(4)).unwrap();
    replay
        .apply_agent_state_report(event(2, turn_end()))
        .unwrap();
    assert_asks(&replay, 4);
    Answer::Enter.press(&mut replay);
    replay.ingest_output(WORKING).unwrap();
    assert_asks_nothing(&replay, AgentRuntimeActivity::Working, "the turn went on");
    assert!(!replay.agent_runtime_state().unwrap().background_work);
}

/// A report around the end of a main turn that leaves a background agent
/// running.
#[derive(Clone, Copy, Debug)]
enum Around {
    /// The main turn's end, which leaves the agent running.
    End,
    /// The provider's own turn works, as a continuation its Stop hook kept
    /// going does.
    OwnTurn,
    /// The background agent's next tool call.
    AgentsCall,
    /// The provider's own turn completes, leaving nothing.
    Completion,
}

/// A provider in a turn whose background agent works (event 2), once the
/// reports `arrivals` reached the Host in that order, each as the event its
/// number says.
fn after(arrivals: &[(u64, Around)]) -> TerminalReplay {
    let mut replay = in_a_turn();
    agents_tool_call(&mut replay, 2);
    for &(sequence, report) in arrivals {
        let report = match report {
            Around::End => turn_end(),
            Around::OwnTurn => working(),
            Around::AgentsCall => {
                agents_tool_call(&mut replay, sequence);
                continue;
            }
            Around::Completion => {
                let mut completed = state_report(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::None,
                    true,
                );
                completed.turn_completion_id = Some("turn-1".into());
                completed
            }
        };
        replay
            .apply_agent_state_report(event(sequence, report))
            .unwrap();
    }
    replay
}

/// A Stop hook kept the turn going once its end (event 3) left a background
/// agent running: the provider's own turn works again (event 4), and the
/// agent's next tool call (event 5) may overtake that report and the end.
/// The agent works on its own turn, so a message waits for it, in whichever
/// order they arrive, as when all three arrive in order. The turn's next end
/// leaves the agent resting beside its work again (#2785).
#[test]
fn a_turn_that_works_again_after_its_end_beside_work() {
    use Around::{AgentsCall, End, OwnTurn};
    for arrivals in [
        [(3, End), (4, OwnTurn), (5, AgentsCall)],
        [(3, End), (5, AgentsCall), (4, OwnTurn)],
        [(5, AgentsCall), (3, End), (4, OwnTurn)],
    ] {
        let case = format!("{:?}", arrivals.map(|(at, _)| at));
        let mut replay = after(&arrivals);
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(
            (state.activity, state.background_work),
            (AgentRuntimeActivity::Working, false),
            "{case}"
        );
        assert_eq!(admission(&replay), AgentPromptAdmission::Refused, "{case}");

        replay
            .apply_agent_state_report(event(6, turn_end()))
            .unwrap();
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(
            (state.activity, state.background_work),
            (AgentRuntimeActivity::Working, true),
            "{case}"
        );
        assert_eq!(admission(&replay), AgentPromptAdmission::Eligible, "{case}");
    }
}

/// A background agent asks (event 5) once the turn's end (event 3) left it
/// running, and the turn its Stop hook kept going works (event 4), its
/// report overtaken by the agent's: the answer lets that turn go on, as
/// when the reports arrive in order.
#[test]
fn an_answer_lets_the_turn_that_works_again_go_on() {
    for overtaken in [false, true] {
        let case = if overtaken { "overtaken" } else { "in order" };
        let mut replay = after(&[(3, Around::End)]);
        let works_again = |replay: &mut TerminalReplay| {
            replay
                .apply_agent_state_report(event(4, working()))
                .unwrap();
        };
        if !overtaken {
            works_again(&mut replay);
        }
        ask(&mut replay, 5);
        replay.ingest_output(&dialog_of(5)).unwrap();
        if overtaken {
            works_again(&mut replay);
        }
        assert_asks(&replay, 5);
        Answer::Enter.press(&mut replay);
        replay.ingest_output(WORKING).unwrap();
        assert_asks_nothing(&replay, AgentRuntimeActivity::Working, case);
        assert!(
            !replay.agent_runtime_state().unwrap().background_work,
            "{case}"
        );
    }
}

/// The turn its Stop hook kept going (event 4) asks (event 6), and the person
/// denies it with Escape before the report of its tool call (event 5)
/// arrived: that turn is over, and the agent rests beside the work its end
/// (event 3) left. The report, arriving last, says nothing of what followed.
#[test]
fn a_late_report_of_a_turn_interrupted_since() {
    let mut replay = after(&[(3, Around::End), (4, Around::OwnTurn)]);
    replay.ingest_output(&dialog_of(6)).unwrap();
    ask(&mut replay, 6);
    escape(&mut replay);
    idles(&mut replay);
    let rests = |replay: &TerminalReplay| {
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(
            (state.activity, state.background_work),
            (AgentRuntimeActivity::Working, true)
        );
    };
    rests(&replay);
    replay
        .apply_agent_state_report(event(5, working()))
        .unwrap();
    rests(&replay);
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
}

/// The provider's own turn worked (event 3) before its end left a background
/// agent running (event 4): that report, overtaken by the end or the agent's
/// next tool call (event 5), says nothing of what follows the end, and the
/// agent rests beside its work.
#[test]
fn a_report_of_the_turn_before_its_end_beside_work() {
    use Around::{AgentsCall, End, OwnTurn};
    for arrivals in [
        [(4, End), (3, OwnTurn), (5, AgentsCall)],
        [(4, End), (5, AgentsCall), (3, OwnTurn)],
        [(5, AgentsCall), (4, End), (3, OwnTurn)],
    ] {
        let case = format!("{:?}", arrivals.map(|(at, _)| at));
        let replay = after(&arrivals);
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(
            (state.activity, state.background_work),
            (AgentRuntimeActivity::Working, true),
            "{case}"
        );
        assert_eq!(admission(&replay), AgentPromptAdmission::Eligible, "{case}");
    }
}

/// The continuation a Stop hook kept going (event 4) completed (event 6)
/// before its report arrived: that later end counts the turn and says what is
/// left, whatever arrives after it.
#[test]
fn a_later_completion_ends_the_turn_that_worked_again() {
    use Around::{Completion, End, OwnTurn};
    for arrivals in [
        [(3, End), (6, Completion), (4, OwnTurn)],
        [(6, Completion), (3, End), (4, OwnTurn)],
    ] {
        let case = format!("{:?}", arrivals.map(|(at, _)| at));
        let counted = in_a_turn()
            .agent_runtime_state()
            .unwrap()
            .turn_completed_count;
        let now = Instant::now();
        let mut replay = after(&arrivals);
        replay
            .expire_agent_runtime_state(now + Duration::from_secs(1))
            .unwrap();
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(
            (
                state.activity,
                state.background_work,
                state.turn_completed_count
            ),
            (AgentRuntimeActivity::Waiting, false, counted + 1),
            "{case}"
        );
    }
}
