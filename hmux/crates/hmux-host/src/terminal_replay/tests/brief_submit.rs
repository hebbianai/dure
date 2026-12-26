//! A fresh brief whose Enter reached Claude Code before its prompt took keys
//! (#2360). Claude Code 2.1.347 keeps text typed before its prompt is up and
//! shows it on its line, but drops the Enter. It reports `idle` once its
//! prompt is up, `working` within milliseconds of an Enter it reads, and
//! nothing for one it dropped. The Host writes that Enter again, once, and
//! only when the program came to rest after the brief and was never busy.
//! Until the program shows it took the brief up, a sender's guarded write
//! waits behind it (#2361).
use super::super::brief_submit::{BRIEF_ENTER_HOLD, BRIEF_SUBMIT_SETTLE};
use super::super::line_reading::{LINE_SETTLE, TURNLESS_SUBMIT_SETTLE};
use super::emptied_line::input_box;
use super::line_steps::{draws, ticks_from, types};
use super::*;

const IDLE: &[u8] = b"\x1b]7501;state=idle:app=claude-code\x07";
const WORKING: &[u8] = b"\x1b]7501;state=working:app=claude-code\x07";
const DONE: &[u8] = b"\x1b]7501;state=done:app=claude-code\x07";
const PERMISSION: &[u8] = b"\x1b]7501;state=blocked:kind=permission:app=claude-code\x07";
const BRIEF: &str = "Run the release checks and report.";
/// Longer than any wait the Host makes for the brief's Enter.
const LONG: Duration = Duration::from_secs(20);

/// Claude Code, which reported itself ready before its prompt took keys.
fn reported_ready() -> TerminalReplay {
    let replay = TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
    provider_ready(replay).0
}

/// The same, whose prompt was up and at rest before the brief.
fn resting_at_its_prompt() -> TerminalReplay {
    let mut replay = reported_ready();
    draws(&mut replay, &input_box(30, 100, &[""]));
    draws(&mut replay, IDLE);
    replay
}

/// The brief's text and Enter cross the PTY in one admitted write.
fn types_the_brief(replay: &mut TerminalReplay) {
    replay.record_controller_key_input();
    replay
        .record_controller_submit(SubmitWrite::Brief, ProgramStatusRead::Settled)
        .unwrap();
}

/// A sender's message and its Enter cross the PTY in one admitted write.
fn types_a_message(replay: &mut TerminalReplay) {
    replay.record_controller_key_input();
    replay
        .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
        .unwrap();
}

/// Claude's prompt comes up with the brief's text on its line, at rest.
fn shows_the_brief_at_rest(replay: &mut TerminalReplay) {
    draws(replay, &input_box(30, 100, &[BRIEF]));
    draws(replay, IDLE);
}

/// The Host's periodic ticks from `start` over `duration`, then whether the
/// last one claims the brief's Enter.
fn claims_after(replay: &mut TerminalReplay, start: Instant, duration: Duration) -> bool {
    ticks_from(replay, start, duration);
    replay.claim_brief_resubmit(start + duration)
}

#[test]
fn an_enter_that_came_before_the_prompt_is_written_again_once() {
    let mut replay = reported_ready();
    types_the_brief(&mut replay);
    shows_the_brief_at_rest(&mut replay);
    let start = Instant::now();
    assert!(!claims_after(&mut replay, start, BRIEF_SUBMIT_SETTLE / 2));
    assert!(replay.has_pending_controller_input());
    assert!(claims_after(&mut replay, start, BRIEF_SUBMIT_SETTLE));
    assert!(replay.brief_resubmit_admitted());
    assert!(
        !replay.claim_brief_resubmit(start + LONG),
        "the Enter is claimed once"
    );

    // The Host's Enter crosses the PTY, and nothing more is ever written.
    replay.record_controller_key_input();
    replay
        .record_controller_submit(SubmitWrite::BriefResubmit, ProgramStatusRead::Settled)
        .unwrap();
    assert!(!replay.brief_resubmit_admitted());
    assert!(!claims_after(&mut replay, start, LONG));
    assert!(
        replay.has_pending_controller_input(),
        "the Enter waits for the provider's report of its turn"
    );

    // Claude takes the brief up.
    draws(&mut replay, WORKING);
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert!(!replay.has_pending_controller_input());
    assert!(!claims_after(&mut replay, start, LONG));
}

/// An agent started for a message takes it as soon as its provider reports
/// ready, which can be before its prompt reads keys, as a brief can (#3928).
#[test]
fn a_senders_enter_that_came_before_the_prompt_is_written_again_once() {
    let mut replay = reported_ready();
    types_a_message(&mut replay);
    shows_the_brief_at_rest(&mut replay);
    let start = Instant::now();
    assert!(!claims_after(&mut replay, start, BRIEF_SUBMIT_SETTLE / 2));
    assert!(claims_after(&mut replay, start, BRIEF_SUBMIT_SETTLE));
    assert!(replay.brief_resubmit_admitted());
    assert!(!replay.claim_brief_resubmit(start + LONG), "claimed once");
}

/// Text another sender typed before the prompt would join the message's line.
#[test]
fn another_sender_waits_behind_a_message_typed_before_the_prompt() {
    let mut replay = reported_ready();
    types_a_message(&mut replay);
    let start = Instant::now();
    assert!(replay.input_reserved_for_person_at(start + BRIEF_ENTER_HOLD / 2));
    assert!(!replay.input_reserved_for_person_at(start + BRIEF_ENTER_HOLD));
}

/// Past its start, a sender's Enter is read: nothing is written again.
#[test]
fn a_senders_enter_after_the_start_is_never_written_again() {
    let mut rested = resting_at_its_prompt();
    types_a_message(&mut rested);
    draws(&mut rested, &input_box(30, 100, &[BRIEF]));
    assert!(!claims_after(&mut rested, Instant::now(), LONG), "at rest");

    let mut worked = reported_ready();
    draws(&mut worked, WORKING);
    types_a_message(&mut worked);
    shows_the_brief_at_rest(&mut worked);
    assert!(!claims_after(&mut worked, Instant::now(), LONG), "at work");
}

/// The wait is for a rest without a break: a program that stops reporting
/// its rest, and reports it again later, starts the wait again.
#[test]
fn the_wait_starts_again_when_the_rest_breaks() {
    const CLEARED: &[u8] = b"\x1b]7501;state=clear:app=claude-code\x07";
    let mut replay = reported_ready();
    types_the_brief(&mut replay);
    let start = Instant::now();
    replay
        .ingest_output_at(&input_box(30, 100, &[BRIEF]), start)
        .unwrap();
    replay.ingest_output_at(IDLE, start).unwrap();
    let broken = start + BRIEF_SUBMIT_SETTLE / 2;
    replay.ingest_output_at(CLEARED, broken).unwrap();
    assert!(!replay.claim_brief_resubmit(start + LONG));
    let again = start + BRIEF_SUBMIT_SETTLE;
    replay.ingest_output_at(IDLE, again).unwrap();
    assert!(!replay.claim_brief_resubmit(again + BRIEF_SUBMIT_SETTLE / 2));
    assert!(replay.claim_brief_resubmit(again + BRIEF_SUBMIT_SETTLE));
}

/// A program already at rest when the brief arrived was reading keys, so it
/// read the Enter, however long its report takes or whatever the Enter did.
#[test]
fn an_enter_that_reached_a_resting_prompt_is_never_written_again() {
    let mut replay = resting_at_its_prompt();
    types_the_brief(&mut replay);
    draws(&mut replay, &input_box(30, 100, &[BRIEF]));
    let start = Instant::now();
    assert!(!claims_after(&mut replay, start, LONG));
    assert!(replay.has_pending_controller_input());
    // Nor when it reports its rest again.
    draws(&mut replay, DONE);
    assert!(!claims_after(&mut replay, start + LONG, LONG));
}

/// Claude may draw its prompt and then read the Enter it kept: the work it
/// reports, or the provider's report of the turn, shows it read it.
#[test]
fn a_brief_the_program_takes_up_after_its_prompt_came_is_left_alone() {
    let work = |replay: &mut TerminalReplay| draws(replay, WORKING);
    let work_and_rest = |replay: &mut TerminalReplay| {
        draws(replay, WORKING);
        draws(replay, DONE);
    };
    let turn = |replay: &mut TerminalReplay| {
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::working(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
    };
    for (case, takes_it_up) in [
        (
            "the program reports work",
            &work as &dyn Fn(&mut TerminalReplay),
        ),
        ("the program works and rests again", &work_and_rest),
        ("the provider reports the turn", &turn),
    ] {
        let mut replay = reported_ready();
        types_the_brief(&mut replay);
        shows_the_brief_at_rest(&mut replay);
        takes_it_up(&mut replay);
        let start = Instant::now();
        assert!(!claims_after(&mut replay, start, LONG), "{case}");
    }
}

/// An Enter the program took but reports late, from its prompt or from
/// typeahead it read once its prompt came, never gets a second one: work
/// reported within the wait ends it, and a prompt already at rest when the
/// brief arrived never starts it, however late the work comes.
#[test]
fn a_slow_but_taken_enter_never_gets_a_second_one() {
    let mut replay = reported_ready();
    types_the_brief(&mut replay);
    shows_the_brief_at_rest(&mut replay);
    let start = Instant::now();
    assert!(!claims_after(
        &mut replay,
        start,
        BRIEF_SUBMIT_SETTLE * 5 / 6
    ));
    draws(&mut replay, WORKING);
    assert!(!claims_after(&mut replay, start, LONG));
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    draws(&mut replay, DONE);
    assert!(!claims_after(&mut replay, start + LONG, LONG));

    let mut replay = resting_at_its_prompt();
    types_the_brief(&mut replay);
    draws(&mut replay, &input_box(30, 100, &[BRIEF]));
    let start = Instant::now();
    assert!(!claims_after(&mut replay, start, LONG));
    draws(&mut replay, WORKING);
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert!(!claims_after(&mut replay, start + LONG, LONG));
    assert!(!replay.brief_resubmit_admitted());
}

/// The person's key, a dialog the program reports, or a key that comes
/// after the claim leaves the brief on the line for the person.
#[test]
fn a_key_or_a_dialog_after_the_brief_leaves_it_to_the_person() {
    let mut replay = reported_ready();
    types_the_brief(&mut replay);
    shows_the_brief_at_rest(&mut replay);
    replay.record_controller_key_input();
    types(&mut replay, " Now.");
    let start = Instant::now();
    assert!(!claims_after(&mut replay, start, LONG), "a key");

    let mut replay = reported_ready();
    types_the_brief(&mut replay);
    shows_the_brief_at_rest(&mut replay);
    draws(&mut replay, PERMISSION);
    let start = Instant::now();
    assert!(!claims_after(&mut replay, start, LONG), "a dialog");

    let mut replay = reported_ready();
    types_the_brief(&mut replay);
    shows_the_brief_at_rest(&mut replay);
    let start = Instant::now();
    assert!(claims_after(&mut replay, start, BRIEF_SUBMIT_SETTLE));
    replay.record_controller_key_input();
    assert!(
        !replay.brief_resubmit_admitted(),
        "a key after the claim keeps the Host's Enter out"
    );
}

/// Without the program's status the Host cannot tell a dropped Enter from
/// a slow report, so the brief waits for its report as before.
#[test]
fn a_program_that_reports_no_status_is_never_second_guessed() {
    let mut replay = reported_ready();
    types_the_brief(&mut replay);
    draws(&mut replay, &input_box(30, 100, &[BRIEF]));
    let start = Instant::now();
    assert!(!claims_after(&mut replay, start, LONG));
    assert!(replay.has_pending_controller_input());
}

/// A sender's guarded write waits behind a brief's Enter the program may
/// not have read (#2361). Typed then, it would join the brief on the line
/// and, before the prompt takes keys, lose its Enter too, and its keys would
/// leave the brief to the person: neither would be sent. The program's work
/// or the provider's report of the turn frees the terminal. The Host's own
/// Enter reaches the program at rest, so the send still waits for the
/// program to take the brief up, 10 s at most from that Enter.
#[test]
fn a_send_waits_behind_a_briefs_enter_the_program_may_not_have_read() {
    let mut replay = reported_ready();
    types_the_brief(&mut replay);
    let start = Instant::now();
    assert!(
        replay.input_reserved_for_person_at(start),
        "before the program's prompt"
    );
    replay
        .ingest_output_at(&input_box(30, 100, &[BRIEF]), start)
        .unwrap();
    replay.ingest_output_at(IDLE, start).unwrap();
    assert!(
        replay.input_reserved_for_person_at(start),
        "at its prompt, the Enter unread"
    );
    assert!(claims_after(&mut replay, start, BRIEF_SUBMIT_SETTLE));
    let claimed = start + BRIEF_SUBMIT_SETTLE;
    assert!(
        replay.input_reserved_for_person_at(claimed),
        "until the Host's own Enter crosses"
    );
    replay.record_controller_key_input();
    replay
        .record_controller_submit(SubmitWrite::BriefResubmit, ProgramStatusRead::Settled)
        .unwrap();
    assert!(
        replay.input_reserved_for_person_at(claimed),
        "the Host's Enter reached the program at rest, which has not taken the brief up"
    );
    assert!(!replay.brief_resubmit_admitted());
    draws(&mut replay, WORKING);
    assert!(
        !replay.input_reserved_for_person_at(claimed),
        "the program took the brief up"
    );

    // A provider report ends the wait after the Host's Enter too.
    let mut replay = reported_ready();
    types_the_brief(&mut replay);
    shows_the_brief_at_rest(&mut replay);
    let start = Instant::now();
    assert!(claims_after(&mut replay, start, BRIEF_SUBMIT_SETTLE));
    replay.record_controller_key_input();
    replay
        .record_controller_submit(SubmitWrite::BriefResubmit, ProgramStatusRead::Settled)
        .unwrap();
    let resubmitted = start + BRIEF_SUBMIT_SETTLE;
    assert!(replay.input_reserved_for_person_at(resubmitted));
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert!(
        !replay.input_reserved_for_person_at(resubmitted),
        "a provider report"
    );

    // Nothing reports it: only so long after the Host's Enter.
    let mut replay = reported_ready();
    types_the_brief(&mut replay);
    shows_the_brief_at_rest(&mut replay);
    let start = Instant::now();
    assert!(claims_after(&mut replay, start, BRIEF_SUBMIT_SETTLE));
    replay.record_controller_key_input();
    replay
        .record_controller_submit(SubmitWrite::BriefResubmit, ProgramStatusRead::Settled)
        .unwrap();
    let resubmitted = Instant::now();
    assert!(replay.input_reserved_for_person_at(resubmitted + BRIEF_ENTER_HOLD / 2));
    assert!(!replay.input_reserved_for_person_at(resubmitted + BRIEF_ENTER_HOLD));

    let work = |replay: &mut TerminalReplay| draws(replay, WORKING);
    let turn = |replay: &mut TerminalReplay| {
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::working(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
    };
    for (case, takes_it_up) in [
        (
            "the program reports work",
            &work as &dyn Fn(&mut TerminalReplay),
        ),
        ("the provider reports the turn", &turn),
    ] {
        let mut replay = reported_ready();
        types_the_brief(&mut replay);
        takes_it_up(&mut replay);
        assert!(!replay.input_reserved_for_person(), "{case}");
    }
}

/// The wait is bounded: from the brief while the program has not come to
/// rest, and from its rest after, so a program that never comes to its
/// prompt, or a Host that writes no Enter of its own, keeps no sender out
/// for long.
#[test]
fn a_send_waits_behind_an_unread_enter_only_so_long() {
    let mut replay = reported_ready();
    types_the_brief(&mut replay);
    let start = Instant::now();
    assert!(replay.input_reserved_for_person_at(start + BRIEF_ENTER_HOLD / 2));
    assert!(
        !replay.input_reserved_for_person_at(start + BRIEF_ENTER_HOLD),
        "a program that never rests"
    );

    let mut replay = reported_ready();
    types_the_brief(&mut replay);
    let rest = Instant::now() + BRIEF_ENTER_HOLD / 2;
    replay
        .ingest_output_at(&input_box(30, 100, &[BRIEF]), rest)
        .unwrap();
    replay.ingest_output_at(IDLE, rest).unwrap();
    assert!(
        replay.input_reserved_for_person_at(rest + BRIEF_ENTER_HOLD * 3 / 4),
        "counted from its rest"
    );
    assert!(
        !replay.input_reserved_for_person_at(rest + BRIEF_ENTER_HOLD),
        "no Enter of the Host's came"
    );

    // A rest that breaks moves the start: the wait counts from that change,
    // not from the brief.
    const CLEARED: &[u8] = b"\x1b]7501;state=clear:app=claude-code\x07";
    let mut replay = reported_ready();
    types_the_brief(&mut replay);
    let rest = Instant::now() + BRIEF_ENTER_HOLD * 3 / 4;
    replay
        .ingest_output_at(&input_box(30, 100, &[BRIEF]), rest)
        .unwrap();
    replay.ingest_output_at(IDLE, rest).unwrap();
    let broken = rest + BRIEF_SUBMIT_SETTLE / 2;
    replay.ingest_output_at(CLEARED, broken).unwrap();
    assert!(
        replay.input_reserved_for_person_at(broken + BRIEF_ENTER_HOLD / 2),
        "counted from the break"
    );
    assert!(!replay.input_reserved_for_person_at(broken + BRIEF_ENTER_HOLD));
}

/// A prompt at rest reads the brief's Enter, but Claude Code 2.1.347, just
/// after its Code Mode question, added a send written within a moment of the
/// brief to the brief's line and sent both as one prompt (#2361). A send
/// waits until the program reports work, the provider the turn, or the Enter
/// settles as one that started no turn, and only so long. A sender's own
/// Enter at rest keeps no later sender back.
#[test]
fn a_send_waits_until_a_resting_program_takes_the_brief_up() {
    let work = |replay: &mut TerminalReplay| draws(replay, WORKING);
    let turn = |replay: &mut TerminalReplay| {
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::working(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
    };
    for (case, takes_it_up) in [
        (
            "the program reports work",
            &work as &dyn Fn(&mut TerminalReplay),
        ),
        ("the provider reports the turn", &turn),
    ] {
        let mut replay = resting_at_its_prompt();
        types_the_brief(&mut replay);
        assert!(replay.input_reserved_for_person(), "{case}: before it");
        takes_it_up(&mut replay);
        assert!(!replay.input_reserved_for_person(), "{case}");
    }

    // Back at its empty prompt with nothing reported: an Enter that started
    // no turn.
    let mut replay = resting_at_its_prompt();
    types_the_brief(&mut replay);
    draws(&mut replay, &input_box(30, 100, &[""]));
    let start = Instant::now();
    let settled = start + LINE_SETTLE * 2 + TURNLESS_SUBMIT_SETTLE;
    ticks_from(&mut replay, start, settled - start);
    assert!(!replay.has_pending_controller_input(), "started no turn");
    assert!(settled < start + BRIEF_ENTER_HOLD);
    assert!(!replay.input_reserved_for_person_at(settled));

    let mut replay = resting_at_its_prompt();
    types_the_brief(&mut replay);
    let start = Instant::now();
    assert!(replay.input_reserved_for_person_at(start + BRIEF_ENTER_HOLD / 2));
    assert!(
        !replay.input_reserved_for_person_at(start + BRIEF_ENTER_HOLD),
        "a program that never reports it"
    );

    let mut replay = resting_at_its_prompt();
    replay.record_controller_key_input();
    replay
        .record_controller_submit(SubmitWrite::Admitted, ProgramStatusRead::Settled)
        .unwrap();
    assert!(replay.has_pending_controller_input());
    assert!(!replay.input_reserved_for_person(), "a sender's own Enter");
}
