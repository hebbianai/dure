//! A question the provider asks as it starts, where its program reports no
//! status the Host reads: Codex's about hooks nobody approved (#2628).
//! Codex's driver reports that Codex is ready before Codex asks, then the
//! question, and once the person answered it a start of work and the rest
//! after it. The question takes the digit of an option, so that digit is no
//! draft; every other key stays protected.
use super::*;
use crate::local_protocol::AgentStartupGate;

fn says(
    replay: &mut TerminalReplay,
    activity: AgentRuntimeActivity,
    attention: AgentRuntimeAttention,
) {
    replay
        .apply_agent_state_report(state_report(activity, attention, false))
        .unwrap();
}

fn asks(replay: &mut TerminalReplay) {
    says(
        replay,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
    );
}

/// Codex starts its conversation once the person answered, with no turn.
fn goes_on(replay: &mut TerminalReplay) {
    for activity in [AgentRuntimeActivity::Working, AgentRuntimeActivity::Waiting] {
        says(replay, activity, AgentRuntimeAttention::None);
    }
}

/// Codex is ready, in a new conversation.
fn at_rest() -> TerminalReplay {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    says(
        &mut replay,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
    );
    replay
}

/// Codex is ready and then asks, in a new conversation the Host hears of
/// only after the answer, or in one this session resumes.
fn asked_at_start(resumed: bool) -> TerminalReplay {
    let mut replay = if resumed {
        provider_ready_for_agent_prompt().0
    } else {
        at_rest()
    };
    asks(&mut replay);
    replay
}

/// Stopped at a sign-in before any question about hooks.
fn at_a_sign_in() -> TerminalReplay {
    let mut replay = provider_ready_for_agent_prompt().0;
    let mut report = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    report.startup_gate = Some(AgentStartupGate::Login);
    replay.apply_agent_state_report(report).unwrap();
    replay
}

/// A write in the terminal, as the Host folds it.
#[derive(Clone, Copy, Debug)]
enum Key {
    Typed(&'static str),
    /// A key sequence the Host cannot count: an arrow, or an Enter or Escape
    /// the terminal encoded, as the keypad's Enter in Codex's keyboard mode.
    Encoded,
    Enter,
    Escape,
    /// Ctrl+C.
    NonInserting,
}

/// Presses `key`. The Host sees no dialog the program reports, so it reads
/// nothing of the program before a person's key.
fn press(replay: &mut TerminalReplay, key: Key) {
    let read = ProgramStatusRead::Unsettled;
    replay.record_controller_key_input();
    match key {
        Key::Typed(text) => {
            replay.record_controller_draft_edit(ControllerDraftEdit::inserted(text), read)
        }
        Key::Encoded => {
            replay.record_controller_draft_edit(ControllerDraftEdit::InsertedUncounted, read)
        }
        Key::Enter => replay.record_controller_submit(SubmitWrite::OrdinaryEnter, read),
        Key::Escape => replay.record_controller_interrupt_request(),
        Key::NonInserting => replay.record_controller_non_inserting_key(),
    }
    .unwrap();
}

/// The digit of an option answers the question. The line is empty once Codex
/// goes on, so a message goes in at once. Until then the question keeps the
/// keys for the person.
#[test]
fn a_digit_that_answers_the_question_is_no_draft() {
    for resumed in [false, true] {
        let mut replay = asked_at_start(resumed);
        press(&mut replay, Key::Typed("3"));
        assert!(!replay.has_unsubmitted_controller_draft());
        assert!(
            replay.has_pending_controller_input() && replay.input_reserved_for_person(),
            "it waits as an answer"
        );

        goes_on(&mut replay);
        assert!(!replay.has_pending_controller_input());
        assert!(!replay.input_reserved_for_person());
        if resumed {
            assert_eq!(
                replay.agent_prompt_admission(&existing_conversation_prompt_target()),
                AgentPromptAdmission::Eligible
            );
        }
    }
}

/// Only a digit that no key which may have answered came before is surely
/// the question's. Anything else may stand on the line once Codex goes on,
/// so it stays the person's draft.
#[test]
fn text_that_may_have_reached_the_line_stays_a_draft() {
    use Key::{Encoded, Enter, Escape, NonInserting, Typed};

    for keys in [
        vec![Typed("3"), Typed("h")],
        vec![Typed("3"), Typed("3")],
        vec![Enter, Typed("3")],
        vec![Escape, Typed("3")],
        vec![NonInserting, Typed("3")],
        vec![Encoded, Typed("3")],
        vec![Typed("3h")],
        vec![Typed("h")],
    ] {
        let mut replay = asked_at_start(false);
        for key in keys.iter().copied() {
            press(&mut replay, key);
        }
        goes_on(&mut replay);
        assert!(replay.has_unsubmitted_controller_draft(), "{keys:?}");
        assert!(replay.input_reserved_for_person(), "{keys:?}");
    }
}

/// A key pressed before the Host heard of the question, at a sign-in too, may
/// have answered it already, and text typed by then may stand on the line.
#[test]
fn a_digit_after_keys_pressed_before_the_question_stays_a_draft() {
    for first in [Key::Enter, Key::Escape, Key::Typed("h")] {
        for (case, mut replay) in [("at rest", at_rest()), ("a sign-in", at_a_sign_in())] {
            press(&mut replay, first);
            asks(&mut replay);
            press(&mut replay, Key::Typed("3"));
            goes_on(&mut replay);
            assert!(
                replay.has_unsubmitted_controller_draft(),
                "{first:?}, {case}"
            );
        }
    }
}

/// A digit typed at any other wait may stand on a line of the person's: a
/// question asked in a turn or after one can take text or stand beside
/// Codex's `/side` chat, a sign-in can stand beside the prompt, and a program
/// that reports its status says itself whether a dialog takes the keys.
#[test]
fn a_digit_at_any_other_question_stays_a_draft() {
    let after_a_start = || {
        let mut replay = asked_at_start(false);
        goes_on(&mut replay);
        asks(&mut replay);
        replay
    };
    let beside_the_programs_own_status = || {
        let mut replay = asked_at_start(false);
        replay
            .ingest_output(b"\x1b]7501;state=idle:app=codex\x07")
            .unwrap();
        replay
    };
    for (case, mut replay) in [
        ("after a turn's report", after_a_start()),
        ("at a sign-in", at_a_sign_in()),
        ("a program with a status", beside_the_programs_own_status()),
        ("no question", at_rest()),
    ] {
        press(&mut replay, Key::Typed("3"));
        assert!(replay.has_unsubmitted_controller_draft(), "{case}");
    }
}
