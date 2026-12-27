//! A sender's message that its Enter left on the line (#4487), as Claude Code
//! 2.1.358 leaves one that names picture files: it puts the pictures and the
//! rest of the text on its line, and reports nothing. The Host writes that
//! Enter again, once, and while the message stands no other joins it.
use super::super::left_message::{LEFT_MESSAGE_SETTLE, MESSAGE_TAKEN};
use super::emptied_line::input_box;
use super::line_steps::{draws, types};
use super::*;

const IDLE: &[u8] = b"\x1b]7501;state=idle:app=claude-code\x07";
const WORKING: &[u8] = b"\x1b]7501;state=working:app=claude-code\x07";
const PERMISSION: &[u8] = b"\x1b]7501;state=blocked:kind=permission:app=claude-code\x07";
const LEFT: &[&str] = &["[Image #1] [Image #2] [Pasted text #3 +4 lines]"];
const EMPTY: &[&str] = &[""];
/// Longer than any wait the Host makes for the message.
const LONG: Duration = Duration::from_secs(20);
const TICK: Duration = Duration::from_millis(750);

fn shows(replay: &mut TerminalReplay, lines: &[&str]) {
    draws(replay, &input_box(30, 100, lines));
}

/// Claude at its empty prompt, which has reported no status.
fn at_a_silent_prompt() -> TerminalReplay {
    let replay = TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
    let (mut replay, _) = provider_ready(replay);
    shows(&mut replay, EMPTY);
    replay
}

/// The same, which last reported `status`.
fn at_its_prompt(status: &[u8]) -> TerminalReplay {
    let mut replay = at_a_silent_prompt();
    draws(&mut replay, status);
    replay
}

/// Text and Enter, or the Host's own Enter, cross the PTY in one write.
fn submits(replay: &mut TerminalReplay, write: SubmitWrite) {
    replay.record_controller_key_input();
    replay
        .record_controller_submit(write, ProgramStatusRead::Settled)
        .unwrap();
}

/// The Host's periodic ticks from `start` over `duration`: how many claimed
/// its own Enter.
fn claims_over(replay: &mut TerminalReplay, start: Instant, duration: Duration) -> usize {
    let mut elapsed = Duration::ZERO;
    let mut claims = 0;
    while elapsed <= duration {
        replay.expire_agent_runtime_state(start + elapsed).unwrap();
        claims += usize::from(replay.claim_resubmit(start + elapsed));
        elapsed += TICK;
    }
    claims
}

/// A message left on the line of Claude, which last reported `status`.
fn left_on_the_line(status: &[u8]) -> TerminalReplay {
    let mut replay = at_its_prompt(status);
    submits(&mut replay, SubmitWrite::Admitted);
    shows(&mut replay, LEFT);
    replay
}

/// A queue can still show the submitted words during a step. Even when
/// the queue key was refused, those words cannot authorize a second Enter
/// or another message on the same line.
#[test]
fn a_queued_message_never_gets_a_second_enter_or_another_messages_text() {
    use super::person_enter::antigravity;
    let target = AgentPromptTarget::ExistingConversation {
        expected_provider_id: "antigravity".into(),
        expected_conversation_id: "conversation-1".into(),
        accepts_input_while_working: true,
        limit_hold_until_unix_ms: None,
    };
    for shortcut in [true, false] {
        let mut replay =
            TerminalReplay::new(fence(), 30, 100, TerminalReplayLimits::default()).unwrap();
        replay
            .observe_provider_conversation_identity(ProviderConversationIdentityObservation::new(
                "antigravity",
                "conversation-1",
                ProviderConversationIdentitySource::ProviderEvent,
            ))
            .unwrap();
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::working(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        draws(&mut replay, b"\x1b]7501;state=working:app=antigravity\x07");
        draws(&mut replay, &antigravity(""));
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Eligible
        );
        submits(&mut replay, SubmitWrite::Queueable);
        let submitted = Instant::now();
        assert!(replay.input_reserved_within(DraftGuardScope::QueuedPrompt));
        assert!(!replay.queued_line_cleared(submitted + TICK));
        draws(&mut replay, &antigravity("queued request"));
        assert!(replay.message_left_on_line());
        assert!(!replay.queued_line_cleared(submitted + TICK));
        assert_ne!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Eligible
        );
        draws(&mut replay, &antigravity(""));
        assert!(!replay.queued_line_cleared(submitted + Duration::from_millis(15)));
        assert!(replay.queued_line_cleared(submitted + TICK));
        assert!(!replay.queued_line_cleared(submitted + Duration::from_millis(2001)));
        if shortcut {
            replay.record_controller_key_input();
            replay.record_controller_non_inserting_key().unwrap();
            assert!(!replay.queued_line_cleared(submitted + TICK));
            // A key at the emptied prompt ends tracking of the taken text.
            assert!(replay.sent_message.is_none());
        } else {
            draws(&mut replay, &antigravity("queued request"));
            assert!(replay.message_left_on_line());
        }
        assert_eq!(claims_over(&mut replay, Instant::now(), LONG), 0);
        if !shortcut {
            assert_ne!(
                replay.agent_prompt_admission(&target),
                AgentPromptAdmission::Eligible
            );
        }
        draws(&mut replay, &antigravity(""));
        assert_eq!(
            replay.agent_prompt_admission(&target),
            AgentPromptAdmission::Eligible
        );
    }
}

#[test]
fn the_enter_of_a_message_left_on_the_line_is_written_again_once() {
    for (case, status) in [("at rest", IDLE), ("during a turn", WORKING)] {
        for write in [SubmitWrite::Admitted, SubmitWrite::Brief] {
            let mut replay = at_its_prompt(status);
            submits(&mut replay, write);
            shows(&mut replay, LEFT);
            let start = Instant::now();
            assert_eq!(
                claims_over(&mut replay, start, LEFT_MESSAGE_SETTLE - TICK),
                0,
                "{case}"
            );
            let later = start + LEFT_MESSAGE_SETTLE + TICK;
            assert!(replay.claim_resubmit(later), "{case}");
            assert!(!replay.claim_resubmit(later), "{case}");
            assert!(replay.resubmit_admitted(), "{case}");

            submits(&mut replay, SubmitWrite::Resubmit);
            assert!(!replay.resubmit_admitted(), "{case}");
            shows(&mut replay, LEFT);
            assert_eq!(claims_over(&mut replay, later + LONG, LONG), 0, "{case}");
        }
    }
}

/// Claude keeps a short rest of the text as it is, on rows of its own.
#[test]
fn a_message_of_several_rows_is_found_too() {
    for lines in [
        &["[Image #1] Compare this with", "the last release", ""][..],
        &["[Image #1]", "", "Compare it."][..],
    ] {
        let mut replay = at_its_prompt(IDLE);
        submits(&mut replay, SubmitWrite::Admitted);
        shows(&mut replay, lines);
        assert!(replay.claim_resubmit(Instant::now() + LONG));
    }
}

/// The prompt shows empty until large pictures are read.
#[test]
fn a_message_that_reaches_the_line_late_is_found() {
    let mut replay = at_its_prompt(IDLE);
    submits(&mut replay, SubmitWrite::Admitted);
    shows(&mut replay, EMPTY);
    let start = Instant::now();
    assert_eq!(claims_over(&mut replay, start, MESSAGE_TAKEN / 2), 0);
    shows(&mut replay, LEFT);
    assert!(replay.claim_resubmit(start + LONG));
}

/// Once the program took the message, text on the line is not that message.
#[test]
fn text_that_comes_after_the_message_was_taken_is_left_alone() {
    let mut replay = at_its_prompt(IDLE);
    submits(&mut replay, SubmitWrite::Admitted);
    shows(&mut replay, EMPTY);
    let start = Instant::now();
    assert_eq!(claims_over(&mut replay, start, LONG), 0);
    shows(&mut replay, LEFT);
    assert_eq!(claims_over(&mut replay, start + LONG, LONG), 0);
    assert!(!replay.input_reserved_for_person());
}

/// What the person types at the emptied prompt is theirs: once they erase it,
/// it holds nobody, even before the program has drawn that.
#[test]
fn text_the_person_typed_after_the_message_and_erased_holds_nobody() {
    let mut replay = at_its_prompt(IDLE);
    submits(&mut replay, SubmitWrite::Admitted);
    shows(&mut replay, EMPTY);
    replay.record_controller_key_input();
    types(&mut replay, "2");
    shows(&mut replay, &["2"]);
    assert!(replay.input_reserved_within(DraftGuardScope::Whole));
    replay.record_controller_key_input();
    replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(1), ProgramStatusRead::Unsettled)
        .unwrap();
    assert!(!replay.message_left_on_line());
    assert!(!replay.input_reserved_within(DraftGuardScope::Whole));
}

#[test]
fn an_enter_that_may_answer_something_else_is_not_written() {
    let mut key = left_on_the_line(IDLE);
    key.record_controller_key_input();
    assert_eq!(claims_over(&mut key, Instant::now(), LONG), 0, "a key");

    let mut dialog = left_on_the_line(IDLE);
    draws(&mut dialog, PERMISSION);
    assert_eq!(
        claims_over(&mut dialog, Instant::now(), LONG),
        0,
        "a dialog"
    );

    let mut command = at_its_prompt(IDLE);
    submits(&mut command, SubmitWrite::Admitted);
    shows(&mut command, &["/model"]);
    assert_eq!(
        claims_over(&mut command, Instant::now(), LONG),
        0,
        "a command"
    );

    let mut silent = at_a_silent_prompt();
    submits(&mut silent, SubmitWrite::Admitted);
    shows(&mut silent, LEFT);
    assert_eq!(
        claims_over(&mut silent, Instant::now(), LONG),
        0,
        "no program status"
    );

    let mut picker = at_its_prompt(IDLE);
    submits(&mut picker, SubmitWrite::Admitted);
    draws(
        &mut picker,
        "\x1b[H\x1b[2J  Select model\r\n\r\n  ❯ 1. Default\x1b[3;3H".as_bytes(),
    );
    assert_eq!(
        claims_over(&mut picker, Instant::now(), LONG),
        0,
        "a picker in the prompt's place"
    );

    let mut person = at_its_prompt(IDLE);
    types(&mut person, "Compare these.");
    shows(&mut person, &["Compare these."]);
    submits(&mut person, SubmitWrite::OrdinaryEnter);
    shows(&mut person, LEFT);
    assert_eq!(
        claims_over(&mut person, Instant::now(), LONG),
        0,
        "the person's own Enter"
    );
}

/// A change between the claim and the write keeps the Host's Enter out.
#[test]
fn a_claimed_enter_is_not_written_once_the_line_changed() {
    let claimed = || {
        let mut replay = left_on_the_line(IDLE);
        assert!(replay.claim_resubmit(Instant::now() + LONG));
        replay
    };
    let mut taken = claimed();
    shows(&mut taken, EMPTY);
    assert!(!taken.resubmit_admitted(), "the program took the message");
    let mut key = claimed();
    key.record_controller_key_input();
    assert!(!key.resubmit_admitted(), "a key");
}

/// Another message never joins the one on the line: a guarded write waits and
/// a prompt to the conversation is held as behind a person's unsent text,
/// also after the Host's Enter or the person's key, until the line is empty.
#[test]
fn a_message_left_on_the_line_holds_other_senders() {
    for after in [None, Some(SubmitWrite::Resubmit)] {
        let mut replay = left_on_the_line(WORKING);
        if let Some(write) = after {
            submits(&mut replay, write);
            shows(&mut replay, LEFT);
        } else {
            replay.record_controller_key_input();
        }
        assert!(replay.input_reserved_within(DraftGuardScope::Whole));
        assert!(!replay.input_reserved_within(DraftGuardScope::OverDraft));
        assert!(replay.unsent_text_holds_prompts());
        assert_ne!(
            replay.agent_prompt_admission(&existing_conversation_prompt_target()),
            AgentPromptAdmission::Eligible
        );
        shows(&mut replay, EMPTY);
        assert!(!replay.input_reserved_within(DraftGuardScope::Whole));
        assert!(!replay.unsent_text_holds_prompts());
    }
}

/// The Host's Enter is pressed after the text, where no line starts: the next
/// message is found at the same prompt once the first began its turn.
#[test]
fn a_second_message_left_on_the_line_is_found_like_the_first() {
    let mut replay = left_on_the_line(IDLE);
    for _ in 0..2 {
        assert!(replay.claim_resubmit(Instant::now() + LONG));
        submits(&mut replay, SubmitWrite::Resubmit);
        shows(&mut replay, EMPTY);
        draws(&mut replay, WORKING);
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::working(
                AgentRuntimeStateSource::ProviderEvent,
            ))
            .unwrap();
        submits(&mut replay, SubmitWrite::Admitted);
        shows(&mut replay, LEFT);
        assert!(replay.input_reserved_within(DraftGuardScope::Whole));
    }
    assert!(replay.claim_resubmit(Instant::now() + LONG));
}

/// A frame the program has not finished shows neither the message nor an empty
/// prompt, so what the last whole one showed stands.
#[test]
fn a_frame_still_being_drawn_changes_nothing() {
    let mut replay = left_on_the_line(IDLE);
    let start = Instant::now();
    assert!(replay.claim_resubmit(start + LONG));
    draws(&mut replay, b"\x1b[?2026h\x1b[H\x1b[2J");
    assert!(replay.input_reserved_within(DraftGuardScope::Whole));
    assert!(replay.resubmit_admitted());
    draws(&mut replay, &input_box(30, 100, EMPTY));
    assert!(replay.message_left_on_line());
    draws(&mut replay, b"\x1b[?2026l");
    assert!(!replay.message_left_on_line());
    assert!(!replay.resubmit_admitted());
}

/// An Enter refused at the writer is claimed again; a written one never is.
#[test]
fn a_claimed_enter_that_was_not_written_is_due_again() {
    let mut replay = left_on_the_line(IDLE);
    let claimed = Instant::now() + LONG;
    assert!(replay.claim_resubmit(claimed));
    assert!(!replay.claim_resubmit(claimed + LEFT_MESSAGE_SETTLE / 2));
    assert!(replay.claim_resubmit(claimed + LEFT_MESSAGE_SETTLE));
    submits(&mut replay, SubmitWrite::Resubmit);
    shows(&mut replay, LEFT);
    assert!(!replay.claim_resubmit(claimed + 2 * LONG));
}
