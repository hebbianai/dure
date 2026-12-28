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
        controller_turn: |_, _| None,
        silenced: false,
        menu_row: |_| None,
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

fn program_replay() -> TerminalReplay {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.read_program_status_with(ProgramStatusAdapter {
        is_open_review: |_| false,
        ends_turn: dure_provider_hooks::program_status::ends_turn,
        controller_turn: dure_provider_hooks::program_status::controller_turn,
        silenced: false,
        menu_row: |_| None,
    });
    replay
}

fn controller(provider: AgentProvider) -> TerminalReplay {
    let mut replay = program_replay();
    replay
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(provider)))
        .unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    replay
}

fn launch(replay: &mut TerminalReplay, provider: AgentProvider, args: &[&str]) {
    let args = args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
    if let Some(agent) =
        dure_provider_hooks::program_status::empty_launch_turn(provider.as_str(), &args)
    {
        replay.observe_empty_launch_turn(agent);
    }
}

fn submit(replay: &mut TerminalReplay) {
    replay
        .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(activity(replay), AgentRuntimeActivity::Working);
}

fn report(replay: &mut TerminalReplay, app: &str, state: &str) {
    report_at(replay, app, state, Instant::now());
}

fn report_at(replay: &mut TerminalReplay, app: &str, state: &str, now: Instant) {
    replay
        .ingest_output_at(
            format!("\x1b]7501;state={state}:app={app}\x1b\\").as_bytes(),
            now,
        )
        .unwrap();
}

#[test]
fn controller_turns_outlast_silence_and_only_done_counts() {
    use AgentProvider::{Copilot, Goose, Hermes, Kimi, OhMyPi};
    for (provider, app) in [
        (Goose, "goose"),
        (Hermes, "hermes"),
        (Kimi, "kimi-code"),
        (OhMyPi, "omp"),
        (Copilot, "copilot"),
    ] {
        let mut replay = controller(provider);
        // Goose run --interactive --text= answers an empty turn on launch
        // and on resume. Its done must not finish the next message.
        report(&mut replay, app, "working");
        report(&mut replay, app, "done");
        submit(&mut replay);
        let now = passes(&mut replay, Instant::now(), REPORT_DELAY);
        assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
        report_at(&mut replay, app, "working", now);
        let now = passes(&mut replay, now, Duration::from_secs(45));
        assert_eq!(activity(&replay), AgentRuntimeActivity::Working, "{app}");
        report_at(&mut replay, app, "done", now);
        let settle = Duration::from_millis(if provider == Hermes { 1900 } else { 950 });
        passes(&mut replay, now, settle);
        let finished = replay.agent_runtime_state().unwrap();
        assert_eq!(
            finished.source,
            AgentRuntimeStateSource::ControllerInput,
            "{app}"
        );
        assert_eq!(finished.activity, AgentRuntimeActivity::Waiting, "{app}");
        assert_eq!(finished.attention, AgentRuntimeAttention::None, "{app}");
        assert!(!finished.is_semantically_quiescent(), "{app}");
        assert!(!replay.is_stop_boundary(), "{app}");
        assert_eq!(finished.turn_completed_count, 1);
        assert!(finished.last_turn_by_person);

        submit(&mut replay);
        report(&mut replay, app, "working");
        report(&mut replay, app, "idle");
        let cancel = if provider == Hermes {
            Duration::from_millis(2600)
        } else {
            settle
        };
        let now = passes(&mut replay, Instant::now(), cancel);
        assert_eq!(activity(&replay), AgentRuntimeActivity::Waiting);
        assert_eq!(
            replay.agent_runtime_state().unwrap().turn_completed_count,
            1
        );
        assert_eq!(replay.semantic_idle_ms_at(now), None);
    }
}

#[test]
fn a_retry_or_a_brief_rest_between_queued_messages_never_publishes_waiting() {
    let mut replay = controller(AgentProvider::Hermes);
    submit(&mut replay);
    report(&mut replay, "hermes", "working");
    submit(&mut replay);
    report(&mut replay, "hermes", "done");
    let now = passes(&mut replay, Instant::now(), Duration::from_millis(1400));
    assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
    report_at(&mut replay, "hermes", "working", now);
    let now = passes(&mut replay, now, Duration::from_secs(35));
    report_at(&mut replay, "hermes", "error", now);
    let now = passes(&mut replay, now, Duration::from_secs(10));
    assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
    replay
        .ingest_output_at(
            b"\x1b]7501;state=working:app=hermes\x1b\\\x1b]7501;state=done:app=hermes\x1b\\",
            now,
        )
        .unwrap();
    passes(&mut replay, now, Duration::from_millis(1900));
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        1
    );
    // The next turn counts even without a new submit.
    let later = now + Duration::from_secs(3);
    report_at(&mut replay, "hermes", "working", later);
    report_at(&mut replay, "hermes", "done", later);
    passes(&mut replay, later, Duration::from_secs(3));
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        2
    );
}

#[test]
fn an_error_that_stands_ends_without_a_completion() {
    let mut replay = controller(AgentProvider::OhMyPi);
    submit(&mut replay);
    report(&mut replay, "omp", "working");
    report(&mut replay, "omp", "error");
    passes(&mut replay, Instant::now(), Duration::from_secs(125));
    let failed = replay.agent_runtime_state().unwrap();
    assert_eq!(failed.source, AgentRuntimeStateSource::ControllerInput);
    assert_eq!(failed.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(failed.attention, AgentRuntimeAttention::Error);
    assert!(failed.attention_id.is_some());
    assert!(!failed.is_settled_turn_failure());
    assert!(!replay.is_stop_boundary());
    assert_eq!(failed.turn_completed_count, 0);
}

#[test]
fn only_current_root_work_can_extend_a_controller_lease_and_it_is_bounded() {
    for trace in [
        b"\x1b]7501;state=working:app=omp\x07".as_slice(),
        b"\x1b]7501;state=working:app=goose:id=child\x07",
        b"\x1b]7501;state=working:app=goose\x07\x1b]7501;state=clear\x07",
        b"\x1b]7501;state=idle:app=goose\x07",
        b"",
    ] {
        let mut replay = controller(AgentProvider::Goose);
        submit(&mut replay);
        if !trace.is_empty() {
            replay.ingest_output(trace).unwrap();
        }
        let now = passes(&mut replay, Instant::now(), REPORT_DELAY);
        assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
        replay
            .expire_agent_runtime_state(now + Duration::from_secs(30))
            .unwrap();
        assert_eq!(activity(&replay), AgentRuntimeActivity::Waiting);
        assert_eq!(
            replay.agent_runtime_state().unwrap().turn_completed_count,
            0
        );
    }

    let mut replay = controller(AgentProvider::Goose);
    submit(&mut replay);
    report(&mut replay, "goose", "working");
    replay
        .expire_agent_runtime_state(Instant::now() + Duration::from_secs(86401))
        .unwrap();
    assert!(!replay.is_stop_boundary());
    assert_eq!(activity(&replay), AgentRuntimeActivity::Waiting);
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        0
    );
}

#[test]
fn a_controller_program_cannot_end_a_hook_turn_or_outlive_exit() {
    let mut replay = controller(AgentProvider::Goose);
    reports_work(&mut replay);
    report(&mut replay, "goose", "working");
    report(&mut replay, "goose", "done");
    passes(&mut replay, Instant::now(), REPORT_DELAY + TICK);
    assert_eq!(activity(&replay), AgentRuntimeActivity::Working);

    let mut replay = controller(AgentProvider::Goose);
    submit(&mut replay);
    report(&mut replay, "goose", "working");
    report(&mut replay, "goose", "done");
    replay.expire_agent_runtime_state(Instant::now()).unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::exited())
        .unwrap();
    passes(&mut replay, Instant::now(), REPORT_DELAY);
    let exited = replay.agent_runtime_state().unwrap();
    assert_eq!(exited.lifecycle, AgentRuntimeLifecycle::Exited);
    assert_eq!(exited.turn_completed_count, 0);
    assert!(exited.program_status.is_none());
}

/// Both runtimes normally tick at 750 ms. Date the rest from the PTY
/// read and request the earlier tick when a full poll would overshoot.
#[test]
fn a_report_between_ticks_sets_the_next_settlement_deadline() {
    let mut replay = controller(AgentProvider::Hermes);
    submit(&mut replay);
    let start = Instant::now();
    let tick = Duration::from_millis(750);
    let work = b"\x1b]7501;state=working:app=hermes\x1b\\";
    replay.ingest_output_at(work, start).unwrap();
    replay
        .ingest_output_at(b"\x1b]7501;state=idle:app=hermes\x1b\\", start + TICK)
        .unwrap();
    replay.expire_agent_runtime_state(start + tick * 3).unwrap();
    assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
    replay.ingest_output_at(work, start + tick * 3).unwrap();
    let done = start + tick * 4 + TICK;
    replay
        .ingest_output_at(b"\x1b]7501;state=done:app=hermes\x1b\\", done)
        .unwrap();
    let poll = start + tick * 6;
    replay.expire_agent_runtime_state(poll).unwrap();
    assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
    let due = replay.program_rest_deadline(poll).unwrap();
    assert_eq!(due, done + Duration::from_millis(1500));
    replay.expire_agent_runtime_state(due).unwrap();
    assert_eq!(activity(&replay), AgentRuntimeActivity::Waiting);
    assert_eq!(replay.program_rest_deadline(due), None);
}

#[test]
fn a_cancelled_automated_prompt_does_not_own_the_next_persons_turn() {
    let mut replay = controller(AgentProvider::Goose);
    replay
        .record_controller_submit_with_origin(
            SubmitWrite::OrdinaryText,
            ProgramStatusRead::Settled,
            Some(false),
        )
        .unwrap();
    report(&mut replay, "goose", "working");
    report(&mut replay, "goose", "idle");
    passes(&mut replay, Instant::now(), Duration::from_millis(300));
    assert_eq!(activity(&replay), AgentRuntimeActivity::Waiting);

    submit(&mut replay);
    report(&mut replay, "goose", "working");
    report(&mut replay, "goose", "done");
    passes(&mut replay, Instant::now(), Duration::from_millis(300));
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.turn_completed_count, 1);
    assert!(state.last_turn_by_person);
}

#[test]
fn cancelling_a_first_prompt_cannot_prove_a_fresh_restart_safe() {
    for (provider, app) in [
        (AgentProvider::Hermes, "hermes"),
        (AgentProvider::Goose, "goose"),
        (AgentProvider::Kimi, "kimi-code"),
    ] {
        let mut replay = controller(provider);
        submit(&mut replay);
        report(&mut replay, app, "working");
        report(&mut replay, app, "idle");
        let now = passes(&mut replay, Instant::now(), Duration::from_secs(3));
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(state.activity, AgentRuntimeActivity::Waiting);
        assert_eq!(state.source, AgentRuntimeStateSource::ControllerInput);
        assert_eq!(state.turn_completed_count, 0);
        assert!(!replay.provider_reports_turns());
        assert!(!replay.is_stop_boundary());
        assert_eq!(replay.semantic_idle_ms_at(now), None);
    }
}

#[test]
fn a_late_queued_turn_reports_its_own_work_and_completion_once() {
    let mut replay = controller(AgentProvider::Hermes);
    submit(&mut replay);
    report(&mut replay, "hermes", "working");
    submit(&mut replay);
    report(&mut replay, "hermes", "done");
    let now = passes(&mut replay, Instant::now(), Duration::from_secs(3));
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        1
    );
    report_at(&mut replay, "hermes", "working", now);
    assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
    assert!(!replay.is_stop_boundary());
    let now = passes(&mut replay, now, Duration::from_secs(45));
    assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
    report_at(&mut replay, "hermes", "done", now);
    let now = passes(&mut replay, now, Duration::from_secs(2));
    assert_eq!(activity(&replay), AgentRuntimeActivity::Waiting);
    report_at(&mut replay, "hermes", "done", now);
    passes(&mut replay, now, Duration::from_secs(3));
    let end = replay.agent_runtime_state().unwrap();
    assert_eq!(end.turn_completed_count, 2);
    assert_eq!(end.source, AgentRuntimeStateSource::ControllerInput);
    assert!(!replay.is_stop_boundary());
}

#[test]
fn program_done_leaves_background_commands_protected() {
    let mut replay = controller(AgentProvider::Copilot);
    submit(&mut replay);
    report(&mut replay, "copilot", "working");
    report(&mut replay, "copilot", "done");
    let now = passes(&mut replay, Instant::now(), Duration::from_secs(1));
    assert_eq!(activity(&replay), AgentRuntimeActivity::Waiting);
    assert!(!replay.is_stop_boundary());
    assert!(!replay.is_scheduled_work_stop_boundary());
    assert_eq!(replay.semantic_idle_ms_at(now), None);
    replay
        .ingest_output_at(
            b"\x1b]7501;state=working:app=copilot\x07\x1b]7501;state=done:app=copilot\x07",
            now,
        )
        .unwrap();
    passes(&mut replay, now, Duration::from_secs(1));
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        2
    );
}

#[test]
fn a_program_can_recover_from_error_without_a_submit() {
    for resumes in [true, false] {
        let mut replay = controller(AgentProvider::OhMyPi);
        submit(&mut replay);
        report(&mut replay, "omp", "working");
        report(&mut replay, "omp", "error");
        let now = passes(&mut replay, Instant::now(), Duration::from_secs(125));
        assert_eq!(
            replay.agent_runtime_state().unwrap().attention,
            AgentRuntimeAttention::Error
        );
        if resumes {
            report_at(&mut replay, "omp", "working", now);
            let state = replay.agent_runtime_state().unwrap();
            assert_eq!(state.activity, AgentRuntimeActivity::Working);
            assert_eq!(state.attention, AgentRuntimeAttention::None);
            assert!(state.attention_id.is_none());
        }
        report_at(&mut replay, "omp", "done", now);
        passes(&mut replay, now, Duration::from_secs(1));
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(state.attention, AgentRuntimeAttention::None);
        assert_eq!(state.turn_completed_count, 1);
        assert!(!replay.is_stop_boundary());
    }
}

#[test]
fn steering_a_launch_brief_keeps_one_completion_and_no_claim_on_the_next_turn() {
    let mut replay = controller(AgentProvider::Goose);
    launch(
        &mut replay,
        AgentProvider::Goose,
        &["run", "--interactive", "--text=brief"],
    );
    report(&mut replay, "goose", "working");
    submit(&mut replay);
    let now = passes(&mut replay, Instant::now(), Duration::from_secs(45));
    assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
    report_at(&mut replay, "goose", "done", now);
    let now = passes(&mut replay, now, Duration::from_secs(1));
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        1
    );
    assert!(replay.agent_runtime_state().unwrap().last_turn_by_person);
    report_at(&mut replay, "goose", "working", now);
    report_at(&mut replay, "goose", "done", now);
    passes(&mut replay, now, Duration::from_secs(1));
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.turn_completed_count, 2);
    assert!(!state.last_turn_by_person);
}

#[test]
fn goose_skips_only_the_empty_first_turn_in_direct_app_and_ssh_launches() {
    for resume in [false, true] {
        for brief in [false, true] {
            let text = if brief {
                "--text=task brief"
            } else {
                "--text="
            };
            let mut direct = vec!["run", "--interactive", text];
            if resume {
                direct.extend(["--resume", "--session-id", "previous"]);
            }
            // The app quotes only words that need it. SSH quotes every word.
            let app = format!(
                concat!(
                    r#"PATH='/channel/bin':"${{HOME:+$HOME/.local/bin:}}${{PATH:-}}" "#,
                    r#"exec '/bin/sh' '-c' 'unset CARGO; export DURE_APP_CHANNEL="$1"; "#,
                    r#"shift; exec "$@"' 'dure-managed-environment' 'dev' goose {}"#,
                ),
                direct
                    .join(" ")
                    .replace("--text=task brief", "'--text=task brief'")
            );
            let ssh = format!(
                concat!(
                    r#"export PATH="${{PATH:+$PATH:}}$HOME/.local/bin"; "#,
                    r#"if ! command -v 'goose' >/dev/null 2>&1 && [ -s "$HOME/.nvm/nvm.sh" ]; "#,
                    r#"then NVM_DIR="$HOME/.nvm"; export NVM_DIR; . "$NVM_DIR/nvm.sh"; "#,
                    "nvm use --silent node >/dev/null; fi; ",
                    "command -v 'goose' >/dev/null 2>&1 || exit 127; exec 'goose' '{}'",
                ),
                direct.join("' '")
            );
            let setup = format!(
                "setup && exec '/bin/sh' '-lc' '{}'",
                ssh.replace('\'', r#"'"'"'"#)
            );
            for args in [
                &direct[..],
                &["-lc", &app],
                &["-lc", &ssh],
                &["-lc", &setup],
            ] {
                let mut replay = controller(AgentProvider::Goose);
                launch(&mut replay, AgentProvider::Goose, args);
                if resume {
                    replay
                        .observe_provider_conversation_identity(
                            ProviderConversationIdentityObservation::new(
                                "goose",
                                "previous",
                                ProviderConversationIdentitySource::LaunchRequest,
                            ),
                        )
                        .unwrap();
                }
                report(&mut replay, "goose", "working");
                assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
                report(&mut replay, "goose", "done");
                passes(&mut replay, Instant::now(), Duration::from_secs(3));
                let state = replay.agent_runtime_state().unwrap();
                assert_eq!(state.activity, AgentRuntimeActivity::Waiting);
                assert_eq!(state.turn_completed_count, u64::from(brief), "{args:?}");
                assert_eq!(state.source, AgentRuntimeStateSource::ProcessLifecycle);
                report(&mut replay, "goose", "idle");
                assert_eq!(replay.is_stop_boundary(), !brief);

                submit(&mut replay);
                report(&mut replay, "goose", "working");
                report(&mut replay, "goose", "done");
                passes(&mut replay, Instant::now(), Duration::from_secs(3));
                let state = replay.agent_runtime_state().unwrap();
                assert_eq!(state.turn_completed_count, u64::from(brief) + 1);
                assert!(state.last_turn_by_person);
                report(&mut replay, "goose", "idle");
                assert!(!replay.is_stop_boundary());
            }
        }
    }
}

#[test]
fn only_the_first_goose_turn_is_empty_even_if_it_fails_or_is_cancelled() {
    for end in ["done", "idle", "error"] {
        let mut replay = controller(AgentProvider::Goose);
        launch(
            &mut replay,
            AgentProvider::Goose,
            &["run", "--interactive", "--text="],
        );
        report(&mut replay, "goose", "working");
        report(&mut replay, "goose", end);
        let now = passes(&mut replay, Instant::now(), Duration::from_secs(1));
        assert_eq!(
            replay.agent_runtime_state().unwrap().turn_completed_count,
            0
        );
        report_at(&mut replay, "goose", "working", now);
        report_at(&mut replay, "goose", "done", now);
        passes(&mut replay, now, Duration::from_secs(1));
        assert_eq!(
            replay.agent_runtime_state().unwrap().turn_completed_count,
            1,
            "{end}"
        );
    }
}

#[test]
fn input_during_goose_startup_counts_once_whether_merged_or_taken_next() {
    for separate in [false, true] {
        let mut replay = controller(AgentProvider::Goose);
        launch(
            &mut replay,
            AgentProvider::Goose,
            &["run", "--interactive", "--text="],
        );
        report(&mut replay, "goose", "working");
        submit(&mut replay);
        if separate {
            // The editor takes the queued message as the empty turn ends.
            report(&mut replay, "goose", "done");
            report(&mut replay, "goose", "working");
        }
        report(&mut replay, "goose", "done");
        passes(&mut replay, Instant::now(), Duration::from_secs(1));
        assert_eq!(
            replay.agent_runtime_state().unwrap().turn_completed_count,
            1
        );
    }
}

#[test]
fn idle_starts_no_turn_and_a_launch_answer_counts_without_a_host_submit() {
    use AgentProvider::{Copilot, Hermes, Kimi, OhMyPi};
    for (provider, app, empty, brief) in [
        (
            Hermes,
            "hermes",
            &["chat", "--tui"][..],
            &["chat", "--tui", "-q", "task brief"][..],
        ),
        (OhMyPi, "omp", &[], &["--", "task brief"]),
        (Copilot, "copilot", &[], &["--interactive", "task brief"]),
        // Kimi's brief is written by the Host (covered separately).
        (Kimi, "kimi-code", &[], &[]),
    ] {
        for (args, answer) in [(empty, false), (brief, true)] {
            let mut replay = controller(provider);
            launch(&mut replay, provider, args);
            report(&mut replay, app, "idle");
            if answer {
                report(&mut replay, app, "working");
                report(&mut replay, app, "done");
            }
            passes(&mut replay, Instant::now(), Duration::from_secs(3));
            assert_eq!(
                replay.agent_runtime_state().unwrap().turn_completed_count,
                u64::from(answer),
                "{app} {args:?}"
            );
        }
    }
}

#[test]
fn a_slow_start_counts_only_when_the_program_reports_work_and_done() {
    for write in [SubmitWrite::Admitted, SubmitWrite::OrdinaryEnter] {
        let mut replay = controller(AgentProvider::Kimi);
        replay
            .record_controller_submit(write, ProgramStatusRead::Settled)
            .unwrap();
        let now = passes(&mut replay, Instant::now(), Duration::from_secs(31));
        assert_eq!(activity(&replay), AgentRuntimeActivity::Waiting);
        assert_eq!(
            replay.agent_runtime_state().unwrap().turn_completed_count,
            0
        );
        report_at(&mut replay, "kimi-code", "working", now);
        report_at(&mut replay, "kimi-code", "done", now);
        passes(&mut replay, now, Duration::from_secs(1));
        assert_eq!(
            replay.agent_runtime_state().unwrap().turn_completed_count,
            1
        );
    }
}

#[test]
fn an_explicit_prompt_after_a_failed_turn_owns_its_own_answer() {
    let mut replay = controller(AgentProvider::Goose);
    replay
        .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
        .unwrap();
    report(&mut replay, "goose", "working");
    report(&mut replay, "goose", "error");
    passes(&mut replay, Instant::now(), Duration::from_secs(1));
    submit(&mut replay);
    report(&mut replay, "goose", "working");
    report(&mut replay, "goose", "done");
    passes(&mut replay, Instant::now(), Duration::from_secs(1));
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.turn_completed_count, 1);
    assert!(state.last_turn_by_person);
}

#[test]
fn a_brief_written_by_the_host_owns_one_completion() {
    let mut replay = controller(AgentProvider::Kimi);
    replay
        .record_controller_submit(SubmitWrite::Brief, ProgramStatusRead::Settled)
        .unwrap();
    report(&mut replay, "kimi-code", "working");
    assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
    report(&mut replay, "kimi-code", "done");
    let now = passes(&mut replay, Instant::now(), Duration::from_secs(1));
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.source, AgentRuntimeStateSource::ControllerInput);
    assert_eq!(state.turn_completed_count, 1);
    assert!(!state.last_turn_by_person);
    assert!(!replay.is_stop_boundary());
    report_at(&mut replay, "kimi-code", "idle", now);
    assert!(!replay.is_stop_boundary());
}

#[test]
fn a_managed_launch_shows_initial_work_and_can_stop_once_idle_without_input() {
    let mut replay = program_replay();
    replay.observe_direct_agent_launch();
    launch(
        &mut replay,
        AgentProvider::Goose,
        &["run", "--interactive", "--text="],
    );
    replay
        .observe_agent_identity(AgentIdentityObservation::managed_launch(
            AgentProvider::Goose,
        ))
        .unwrap();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    report(&mut replay, "goose", "idle");
    assert!(replay.agent_runtime_state().is_none());
    report(&mut replay, "goose", "working");
    assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
    report(&mut replay, "goose", "idle");
    passes(&mut replay, Instant::now(), Duration::from_secs(1));
    assert_eq!(activity(&replay), AgentRuntimeActivity::Waiting);
    assert!(replay.is_stop_boundary());
}

#[test]
fn work_seen_before_identification_skips_only_a_matching_empty_launch() {
    for (empty, count) in [
        (None, 1),
        (Some(AgentProvider::Goose), 0),
        (Some(AgentProvider::Hermes), 1),
    ] {
        let mut replay = program_replay();
        replay.observe_direct_agent_launch();
        if let Some(provider) = empty {
            replay.observe_empty_launch_turn(provider);
        }
        report(&mut replay, "goose", "working");
        replay
            .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
                AgentProvider::Goose,
            )))
            .unwrap();
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                AgentRuntimeStateSource::ProcessLifecycle,
            ))
            .unwrap();
        assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
        report(&mut replay, "goose", "done");
        passes(&mut replay, Instant::now(), Duration::from_secs(1));
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(state.turn_completed_count, count);
        assert_eq!(state.source, AgentRuntimeStateSource::ProcessLifecycle);
        assert!(!state.last_turn_by_person);
        report(&mut replay, "goose", "idle");
        assert_eq!(replay.is_stop_boundary(), count == 0);
    }
}

#[test]
fn matching_work_vetoes_a_stop_even_beside_a_waiting_provider_report() {
    let mut replay = controller(AgentProvider::Goose);
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert!(replay.is_stop_boundary());
    report(&mut replay, "omp", "working");
    assert!(replay.is_stop_boundary());
    report(&mut replay, "goose", "working");
    assert!(!replay.is_stop_boundary());
    assert_eq!(replay.semantic_idle_ms_at(Instant::now()), None);
    assert!(replay.provider_reports_turns());
}

#[test]
fn a_submit_after_identification_keeps_work_reported_before_the_next_tick() {
    let mut replay = program_replay();
    replay.observe_direct_agent_launch();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    report(&mut replay, "goose", "working");
    replay
        .observe_agent_identity(AgentIdentityObservation::process_inspection(Some(
            AgentProvider::Goose,
        )))
        .unwrap();
    submit(&mut replay);
    let now = passes(&mut replay, Instant::now(), Duration::from_secs(45));
    assert_eq!(activity(&replay), AgentRuntimeActivity::Working);
    report_at(&mut replay, "goose", "done", now);
    passes(&mut replay, now, Duration::from_secs(1));
    assert_eq!(
        replay.agent_runtime_state().unwrap().turn_completed_count,
        1
    );
}
