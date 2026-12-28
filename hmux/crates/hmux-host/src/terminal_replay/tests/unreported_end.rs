//! A turn whose end the provider never reports (`unreported_end`).
//!
//! The sequences are the real ones of agy 1.6.2 (#2393): its hooks report
//! `working`, the person cancels, and the program says `idle` within 70 ms
//! while no hook runs.
use super::super::provider_prompt::REPORT_DELAY;
use super::*;
use crate::local_protocol::{ProgramStatusProjection, ProgramStatusState};

const WORKING: &[u8] = b"\x1b]7501;state=working:app=antigravity\x07";
const IDLE: &[u8] = b"\x1b]7501;state=idle:app=antigravity\x07";
const DONE: &[u8] = b"\x1b]7501;state=done:app=antigravity:msg=b25l\x07";
/// "Approve Bash: sleep 50".
const APPROVAL: &[u8] = b"\x1b]7501;state=blocked:kind=permission:app=antigravity:msg=QXBwcm92ZSBCYXNoOiBzbGVlcCA1MA==\x07";
const TICK: Duration = Duration::from_millis(50);

/// The agent on a turn its program and its hooks report.
fn working(ends_turn: fn(&ProgramStatusProjection) -> bool) -> TerminalReplay {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay.read_program_status_with(ProgramStatusAdapter {
        is_open_review: |_| false,
        ends_turn,
        silenced: false,
        menu_row: |_| None,
        limit_menu_heading: |_| None,
    });
    begins_turn(&mut replay);
    replay
}

/// As agy's adapter knows it.
fn at_rest(status: &ProgramStatusProjection) -> bool {
    matches!(
        status.state,
        ProgramStatusState::Idle | ProgramStatusState::Done
    )
}

fn begins_turn(replay: &mut TerminalReplay) {
    replay.ingest_output(WORKING).unwrap();
    reports_work(replay);
}

fn reports_work(replay: &mut TerminalReplay) {
    let mut step = state_report(
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    step.working_ttl_ms = Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
    replay.apply_agent_state_report(step).unwrap();
}

/// The Host's ticks from `from` for `time`.
fn passes(replay: &mut TerminalReplay, from: Instant, time: Duration) -> Instant {
    let until = from + time;
    let mut now = from;
    while now < until {
        replay.expire_agent_runtime_state(now).unwrap();
        now += TICK;
    }
    replay.expire_agent_runtime_state(until).unwrap();
    until
}

fn activity(replay: &TerminalReplay) -> AgentRuntimeActivity {
    replay.agent_runtime_state().unwrap().activity
}

/// Escape and Ctrl+C both end the turn, during an answer, a command or an
/// approval, and so does a program that says `done` where no hook did.
#[test]
fn a_cancelled_turn_waits_once_its_program_rests() {
    for (case, before, escape, rest) in [
        ("Escape", WORKING, true, IDLE),
        ("Ctrl+C", WORKING, false, IDLE),
        ("Escape at an approval", APPROVAL, true, IDLE),
        ("a background subagent's end", WORKING, false, DONE),
    ] {
        let mut replay = working(at_rest);
        let turns = replay.agent_runtime_state().unwrap().turn_completed_count;
        replay.ingest_output(before).unwrap();
        if escape {
            replay.record_controller_interrupt_request().unwrap();
        }
        replay.ingest_output(rest).unwrap();
        let now = passes(&mut replay, Instant::now(), REPORT_DELAY - TICK);
        assert_eq!(activity(&replay), AgentRuntimeActivity::Working, "{case}");
        let now = passes(&mut replay, now, TICK * 2);
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(state.activity, AgentRuntimeActivity::Waiting, "{case}");
        assert_eq!(state.attention, AgentRuntimeAttention::None, "{case}");
        assert_eq!(state.turn_completed_count, turns, "{case}");
        assert_eq!(
            replay.agent_prompt_admission(&existing_conversation_prompt_target()),
            AgentPromptAdmission::Eligible,
            "{case}"
        );
        // A stop someone asks for may go ahead. Work an earlier turn left may
        // outlast a cancel, so that rest is no idle time; `done` says that
        // all of it is over.
        assert!(replay.is_stop_boundary(), "{case}");
        assert_eq!(
            replay.semantic_idle_ms_at(now).is_some(),
            rest == DONE,
            "{case}"
        );

        // The next turn works, and its own report ends it.
        begins_turn(&mut replay);
        assert_eq!(activity(&replay), AgentRuntimeActivity::Working, "{case}");
    }
}

/// A long, quiet turn works for as long as its program says so. An Escape
/// that closed a menu, and a rest too short for a report, end nothing.
#[test]
fn a_quiet_turn_goes_on_while_its_program_works() {
    let mut replay = working(at_rest);
    replay.record_controller_interrupt_request().unwrap();
    let now = passes(&mut replay, Instant::now(), Duration::from_secs(600));
    assert_eq!(activity(&replay), AgentRuntimeActivity::Working);

    replay.ingest_output(IDLE).unwrap();
    let now = passes(&mut replay, now, REPORT_DELAY - TICK);
    // The next prompt went in, before its own first report.
    replay.ingest_output(WORKING).unwrap();
    let now = passes(&mut replay, now, Duration::from_secs(600));
    replay
        .ingest_output(&[IDLE, WORKING, IDLE].concat())
        .unwrap();
    passes(&mut replay, now, REPORT_DELAY - TICK);
    assert_eq!(
        activity(&replay),
        AgentRuntimeActivity::Working,
        "each rest is dated from its own start"
    );
}

/// A background command outlives the cancelled turn. As it ends, agy says
/// `working`, then `idle`, and the hook's report of that step arrives last.
#[test]
fn a_step_reported_after_the_turn_was_cancelled_ends_too() {
    let mut replay = working(at_rest);
    replay.ingest_output(IDLE).unwrap();
    let now = passes(&mut replay, Instant::now(), REPORT_DELAY);
    assert_eq!(activity(&replay), AgentRuntimeActivity::Waiting);

    let now = passes(&mut replay, now, Duration::from_secs(40));
    replay.ingest_output(&[WORKING, IDLE].concat()).unwrap();
    reports_work(&mut replay);
    assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
    let now = passes(&mut replay, now, REPORT_DELAY);
    assert_eq!(activity(&replay), AgentRuntimeActivity::Waiting);
    let idle = |replay: &TerminalReplay, now| replay.semantic_idle_ms_at(now).is_some();
    assert!(!idle(&replay, now), "other commands may still run");

    // An Enter at the empty prompt starts no turn and says nothing of them.
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert!(!idle(&replay, now), "an Enter ends no work");

    // The end of the next turn, which its hook reports, settles that.
    begins_turn(&mut replay);
    replay.ingest_output(DONE).unwrap();
    let completed = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
    );
    replay.apply_agent_state_report(completed).unwrap();
    assert!(idle(&replay, Instant::now()));
}

/// agy puts a message queued into the cancelled turn back on its line: the
/// agent waits, and no other message is typed over that one.
#[test]
fn a_message_queued_into_a_cancelled_turn_keeps_the_line() {
    let mut replay = working(at_rest);
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    replay.record_controller_interrupt_request().unwrap();
    replay.ingest_output(IDLE).unwrap();
    passes(&mut replay, Instant::now(), REPORT_DELAY);
    assert_eq!(activity(&replay), AgentRuntimeActivity::Waiting);
    assert!(replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Refused
    );
}

/// The rest of a program whose adapter does not say that it ends a turn, and
/// an agent that waits or runs background work, stay as reported.
#[test]
fn only_a_turn_whose_program_is_known_to_rest_after_it_ends() {
    let mut unknown = working(|_| false);
    unknown.ingest_output(IDLE).unwrap();
    passes(&mut unknown, Instant::now(), Duration::from_secs(60));
    assert_eq!(activity(&unknown), AgentRuntimeActivity::Working);

    let mut beside_work = working(at_rest);
    let mut ended = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    ended.background_work = true;
    ended.working_ttl_ms = Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
    beside_work.apply_agent_state_report(ended).unwrap();
    // While background work runs, the prompt accepts input immediately even
    // when agy keeps reporting OSC 7501 working.
    assert_eq!(
        beside_work.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Eligible
    );
    // `idle` does not prove background work finished, so it keeps background_work.
    beside_work.ingest_output(IDLE).unwrap();
    let before = beside_work.agent_runtime_state().cloned();
    let now = passes(&mut beside_work, Instant::now(), Duration::from_secs(60));
    let after = beside_work.agent_runtime_state().unwrap();
    assert!(after.background_work);
    assert_eq!(Some(after.revision), before.map(|state| state.revision));

    // Once agy reports `done` (all background work finished, with no second
    // Stop hook), the Host clears background_work after REPORT_DELAY and
    // restores semantic idle time.
    beside_work.ingest_output(DONE).unwrap();
    let now = passes(&mut beside_work, now, REPORT_DELAY - TICK);
    assert!(beside_work.agent_runtime_state().unwrap().background_work);
    let now = passes(&mut beside_work, now, TICK * 2);
    let settled = beside_work.agent_runtime_state().unwrap();
    assert_eq!(settled.activity, AgentRuntimeActivity::Waiting);
    assert!(!settled.background_work);
    assert!(beside_work.semantic_idle_ms_at(now).is_some());
}
