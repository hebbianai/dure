//! A program that ends its turn with something left to review, and reports
//! that `blocked` though its own prompt is up and free. It says the same for
//! a plan the person has to approve, so the Host holds its keys until the
//! provider's own report says that the turn ended and asks for nothing.
//!
//! The sequences are the real ones of agy 1.6.1 (#2652): `working` through
//! the turn, then its hook reports the turn's end, then, with the hook
//! answered, the program reports kind `permission` and "Approve plan".
use super::super::terminal_dialog::TERMINAL_DIALOG_GRACE;
use super::*;
use crate::local_protocol::{AgentInputReason, ProgramStatusState};
use std::sync::atomic::{AtomicU64, Ordering};

const PROVIDER: &str = "antigravity";
/// What agy sends as it starts, before it reports anything.
const PROBE: &[u8] = b"\x1b]7501;?\x07";
const WORKING: &[u8] = b"\x1b]7501;state=working:app=antigravity\x07";
/// "Approve plan".
const REVIEW: &[u8] =
    b"\x1b]7501;state=blocked:kind=permission:app=antigravity:title=R2FyZGVuIE5vdGVzIFRvbWF0byBGYWN0cw==:msg=QXBwcm92ZSBwbGFu\x07";
/// "Trust this folder?", a dialog that takes the keys.
const DIALOG: &[u8] =
    b"\x1b]7501;state=blocked:kind=permission:app=antigravity:msg=VHJ1c3QgdGhpcyBmb2xkZXI/\x07";

const AT_ITS_PROMPT: (AgentRuntimeAttention, Option<AgentInputReason>) =
    (AgentRuntimeAttention::None, None);
const AT_A_DIALOG: (AgentRuntimeAttention, Option<AgentInputReason>) = (
    AgentRuntimeAttention::InputRequired,
    Some(AgentInputReason::TerminalDialog),
);

/// What another agent's message asks the Host to type.
fn message() -> AgentPromptTarget {
    AgentPromptTarget::ExistingConversation {
        expected_provider_id: PROVIDER.into(),
        expected_conversation_id: "conversation-1".into(),
        accepts_input_while_working: false,
        limit_hold_until_unix_ms: None,
    }
}

/// The Host of an agent whose adapter knows its reviews, while its launch
/// starts it: the Host has not seen the program yet.
fn launching() -> TerminalReplay {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .observe_agent_identity(
            AgentIdentityObservation::process_inspection(None)
                .current_until(Instant::now() + Duration::from_secs(2)),
        )
        .unwrap();
    replay.read_program_status_with(ProgramStatusAdapter {
        is_open_review: |status| status.message.as_deref() == Some("Approve plan"),
        ends_turn: |_| false,
        controller_turn: |_, _| None,
        silenced: false,
        menu_row: |_| None,
        limit_menu_heading: |_| None,
        startup_dialog: |_| None,
    });
    replay
        .observe_provider_conversation_identity(ProviderConversationIdentityObservation::new(
            PROVIDER,
            "conversation-1",
            ProviderConversationIdentitySource::ProviderEvent,
        ))
        .unwrap();
    replay
}

/// An inspection of the terminal's processes finds the agent.
fn is_seen(replay: &mut TerminalReplay) {
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::new(
            AgentRuntimeLifecycle::Running,
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
}

/// The same once the Host has seen the program, which has said nothing yet.
fn launched() -> TerminalReplay {
    let mut replay = launching();
    replay.ingest_output(PROBE).unwrap();
    is_seen(&mut replay);
    replay
}

/// The same with the program at work on a turn.
fn started() -> TerminalReplay {
    let mut replay = launched();
    replay.ingest_output(WORKING).unwrap();
    replay
}

/// The same once its hook has reported a step of the turn.
fn working() -> TerminalReplay {
    let mut replay = started();
    reports_work(&mut replay);
    replay
}

fn reports_work(replay: &mut TerminalReplay) {
    let step = state_report(
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    replay.apply_agent_state_report(step).unwrap();
}

/// The end of a turn, as an adapter that read what it wrote reports it.
fn turn_end(asks: AgentRuntimeAttention) -> AgentStateReportObservation {
    static TURNS: AtomicU64 = AtomicU64::new(1);
    let named = asks == AgentRuntimeAttention::None;
    AgentStateReportObservation {
        turn_completion_id: named
            .then(|| format!("turn-{}", TURNS.fetch_add(1, Ordering::Relaxed))),
        ..state_report(AgentRuntimeActivity::Waiting, asks, true)
    }
}

fn reports_end(replay: &mut TerminalReplay, asks: AgentRuntimeAttention) {
    replay.apply_agent_state_report(turn_end(asks)).unwrap();
}

/// What every view reads once any dialog's grace is up.
fn settled(replay: &mut TerminalReplay) -> AgentRuntimeStateProjection {
    replay
        .expire_agent_runtime_state(Instant::now() + TERMINAL_DIALOG_GRACE * 2)
        .unwrap();
    replay.agent_runtime_state().unwrap().clone()
}

fn shows(replay: &mut TerminalReplay) -> (AgentRuntimeAttention, Option<AgentInputReason>) {
    let state = settled(replay);
    (state.attention, state.input_reason)
}

/// Whether nothing is kept from it: a switch may restart it, and another
/// agent's message and a draft-guarded write (`dure send`) go in.
fn is_free(replay: &TerminalReplay) -> bool {
    !holds_guarded_writes(replay)
        && replay.is_semantically_quiescent()
        && replay.agent_prompt_admission(&message()) == AgentPromptAdmission::Eligible
}

/// Whether even a write that goes over the person's draft waits. An agent at
/// work takes such writes, so only this keeps them from a review.
fn holds_guarded_writes(replay: &TerminalReplay) -> bool {
    replay.input_reserved_within(DraftGuardScope::OverDraft)
}

#[test]
fn a_review_left_by_a_turn_that_asks_for_nothing_is_that_turns_end() {
    // The hook's report comes first, and the other way round when it is late.
    for review_first in [false, true] {
        let mut replay = working();
        if review_first {
            replay.ingest_output(REVIEW).unwrap();
            assert!(
                holds_guarded_writes(&replay),
                "nothing says yet that this is no plan"
            );
        }
        reports_end(&mut replay, AgentRuntimeAttention::None);
        if !review_first {
            replay.ingest_output(REVIEW).unwrap();
        }
        assert!(!holds_guarded_writes(&replay));
        let state = settled(&mut replay);
        assert!(is_free(&replay));
        assert_eq!((state.attention, state.input_reason), AT_ITS_PROMPT);
        assert_eq!(state.activity, AgentRuntimeActivity::Waiting);
        assert_eq!(state.turn_completed_count, 1);
        let status = state.program_status.unwrap();
        assert_eq!(status.state, ProgramStatusState::Done);
        assert_eq!(status.message.as_deref(), Some("Approve plan"));
    }
}

/// Every write keeps waiting, as it did while the program worked.
#[test]
fn a_plan_the_turn_asks_to_approve_holds_every_write() {
    for review_first in [false, true] {
        let mut replay = working();
        if review_first {
            replay.ingest_output(REVIEW).unwrap();
        }
        reports_end(&mut replay, AgentRuntimeAttention::ApprovalRequired);
        if !review_first {
            replay.ingest_output(REVIEW).unwrap();
        }
        assert!(holds_guarded_writes(&replay));
        assert!(!is_free(&replay));
        assert_eq!(
            shows(&mut replay),
            (AgentRuntimeAttention::ApprovalRequired, None)
        );

        // The person answers: the agent goes on, and that turn ends.
        replay.ingest_output(WORKING).unwrap();
        reports_work(&mut replay);
        reports_end(&mut replay, AgentRuntimeAttention::None);
        replay
            .ingest_output(b"\x1b]7501;state=done:app=antigravity\x07")
            .unwrap();
        settled(&mut replay);
        assert!(is_free(&replay));
    }
}

/// An agent started by hand runs no hook of Dure's, a hook can fail, and one
/// that does not know what the turn wrote, as an older one, names no turn.
#[test]
fn a_review_no_report_explains_holds_every_write() {
    let mut never_reported = started();
    let mut end_lost = working();
    let mut unnamed_end = working();
    let mut unnamed_late_end = working();
    let unnamed = AgentStateReportObservation {
        turn_completion_id: None,
        ..turn_end(AgentRuntimeAttention::None)
    };
    unnamed_end
        .apply_agent_state_report(unnamed.clone())
        .unwrap();
    unnamed_late_end.ingest_output(REVIEW).unwrap();
    unnamed_late_end.apply_agent_state_report(unnamed).unwrap();
    // The last turn's end says nothing of the turn the program is in since,
    // also when it goes from one to the next without another status.
    let mut end_before_a_queued_turn = working();
    reports_end(&mut end_before_a_queued_turn, AgentRuntimeAttention::None);
    end_before_a_queued_turn.ingest_output(WORKING).unwrap();
    let mut end_of_the_last_turn = working();
    reports_end(&mut end_of_the_last_turn, AgentRuntimeAttention::None);
    end_of_the_last_turn
        .ingest_output(b"\x1b]7501;state=done:app=antigravity\x07")
        .unwrap();
    end_of_the_last_turn.ingest_output(WORKING).unwrap();
    for replay in [
        &mut never_reported,
        &mut end_lost,
        &mut unnamed_end,
        &mut unnamed_late_end,
        &mut end_before_a_queued_turn,
        &mut end_of_the_last_turn,
    ] {
        replay.ingest_output(REVIEW).unwrap();
        assert!(holds_guarded_writes(replay));
        assert!(!is_free(replay));
        let status = settled(replay).program_status.unwrap();
        assert_eq!(status.state, ProgramStatusState::Blocked);
        assert!(holds_guarded_writes(replay));
    }
    // Nor of the next program, once the agent has exited.
    let mut end_of_the_agent_before = working();
    reports_end(&mut end_of_the_agent_before, AgentRuntimeAttention::None);
    end_of_the_agent_before
        .observe_agent_runtime_state(AgentRuntimeObservation::exited())
        .unwrap();
    end_of_the_agent_before.ingest_output(REVIEW).unwrap();
    assert!(holds_guarded_writes(&end_of_the_agent_before));
    assert_eq!(shows(&mut never_reported), AT_A_DIALOG);
    assert_eq!(shows(&mut end_of_the_last_turn), AT_A_DIALOG);
}

/// Its other dialogs hold the keys after such a turn too. A review it repeats
/// before its next turn, as agy repeats a status once the conversation has a
/// title, is still that turn's.
#[test]
fn a_dialog_the_same_program_reports_still_waits_for_the_person() {
    let mut replay = working();
    reports_end(&mut replay, AgentRuntimeAttention::None);
    for (status, shown) in [
        (DIALOG, AT_A_DIALOG),
        (REVIEW, AT_ITS_PROMPT),
        (DIALOG, AT_A_DIALOG),
        (REVIEW, AT_ITS_PROMPT),
    ] {
        replay.ingest_output(status).unwrap();
        assert_eq!(shows(&mut replay), shown);
        assert_eq!(holds_guarded_writes(&replay), shown == AT_A_DIALOG);
    }
}

/// The person's Enter may have opened another conversation.
#[test]
fn a_named_end_is_of_no_use_after_the_persons_next_enter() {
    let mut replay = working();
    reports_end(&mut replay, AgentRuntimeAttention::None);
    settled(&mut replay);
    enters(&mut replay);
    replay.ingest_output(REVIEW).unwrap();
    assert!(holds_guarded_writes(&replay));
}

fn enters(replay: &mut TerminalReplay) {
    replay
        .record_controller_submit(
            super::super::agent_runtime::SubmitWrite::OrdinaryEnter,
            super::super::agent_runtime::ProgramStatusRead::Settled,
        )
        .unwrap();
}

/// What the launch of a resumed conversation reports of its last turn.
fn resumed_turn() -> AgentStateReportObservation {
    AgentStateReportObservation {
        turn_completion_id: Some("turn-before".into()),
        ..state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            false,
        )
    }
}

fn names_resumed_turn(replay: &mut TerminalReplay) {
    replay.apply_agent_state_report(resumed_turn()).unwrap();
}

/// agy says "Approve plan" again as it loads a conversation whose last turn
/// left an artifact (#2652), half a second after it starts. No hook runs.
#[test]
fn a_resumed_note_is_free() {
    type Step = fn(&mut TerminalReplay);
    let starts: Step = |replay| drop(replay.ingest_output(PROBE).unwrap());
    let review: Step = |replay| drop(replay.ingest_output(REVIEW).unwrap());
    let works: Step = |replay| drop(replay.ingest_output(WORKING).unwrap());
    for steps in [
        vec![starts, is_seen as Step, names_resumed_turn, review],
        vec![starts, is_seen, review, names_resumed_turn],
        // The launch speaks before its program runs, and the Host sees that
        // program only at its next inspection.
        vec![names_resumed_turn, starts, is_seen, review],
        vec![names_resumed_turn, starts, review, is_seen],
        vec![starts, review, names_resumed_turn, is_seen],
        // One that works while it loads, and the launch's second report.
        vec![
            names_resumed_turn,
            starts,
            is_seen,
            works,
            review,
            names_resumed_turn,
        ],
    ] {
        let mut replay = launching();
        for step in steps {
            step(&mut replay);
        }
        let state = settled(&mut replay);
        assert_eq!((state.attention, state.input_reason), AT_ITS_PROMPT);
        assert!(!holds_guarded_writes(&replay));
        // In all else it is a resumed agent like one that only says `idle`:
        // agents' messages wait for its own first report.
        let mut idle = launched();
        idle.ingest_output(b"\x1b]7501;state=idle:app=antigravity\x07")
            .unwrap();
        settled(&mut idle);
        assert_eq!(
            replay.agent_prompt_admission(&message()),
            idle.agent_prompt_admission(&message())
        );
        assert_eq!(
            replay.is_semantically_quiescent(),
            idle.is_semantically_quiescent()
        );
        assert!(
            replay.is_stop_boundary(),
            "a resumed note freed before any input must be a stop boundary"
        );
        // Nobody who waits for a finished turn hears of one, and nobody
        // hears the turn's name.
        assert_eq!(state.turn_completed_count, 0);
        let served = serde_json::to_string(&state).unwrap();
        assert!(!served.contains("turn-before"), "{served}");
    }
}

#[test]
fn a_resumed_open_plan_stays_blocked() {
    let mut replay = launched();
    replay.ingest_output(REVIEW).unwrap();
    assert!(holds_guarded_writes(&replay));
    assert!(!replay.is_stop_boundary());
    assert_eq!(shows(&mut replay), AT_A_DIALOG);
}

/// Only the resumed open review freed before input is a stop boundary; a plain
/// `done`, a key press, a draft edit, or a later status keeps the terminal.
#[test]
fn a_resumed_note_stop_boundary_ends_on_input_or_new_status() {
    let freed = || {
        let mut replay = launched();
        names_resumed_turn(&mut replay);
        replay.ingest_output(REVIEW).unwrap();
        settled(&mut replay);
        assert!(replay.is_stop_boundary());
        replay
    };

    let mut plain_done = launched();
    plain_done
        .ingest_output(b"\x1b]7501;state=done:app=antigravity\x07")
        .unwrap();
    settled(&mut plain_done);
    assert!(!plain_done.is_stop_boundary());

    let mut after_plain_done = freed();
    after_plain_done
        .ingest_output(b"\x1b]7501;state=done:app=antigravity\x07")
        .unwrap();
    assert!(!after_plain_done.is_stop_boundary());

    let mut after_dialog = freed();
    after_dialog.ingest_output(DIALOG).unwrap();
    assert!(!after_dialog.is_stop_boundary());

    let mut after_working = freed();
    after_working.ingest_output(WORKING).unwrap();
    assert!(!after_working.is_stop_boundary());

    let mut after_key = freed();
    after_key.record_controller_input();
    assert!(!after_key.is_stop_boundary());

    let mut after_draft = freed();
    after_draft
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("wait"),
            super::super::agent_runtime::ProgramStatusRead::Settled,
        )
        .unwrap();
    assert!(!after_draft.is_stop_boundary());
    // Erasing the draft clears pending input, but `resumed_review_freed`
    // stays cleared so the terminal is still not a stop boundary.
    after_draft
        .record_controller_draft_edit(
            ControllerDraftEdit::Erased(4),
            super::super::agent_runtime::ProgramStatusRead::Settled,
        )
        .unwrap();
    assert!(!after_draft.has_pending_controller_input());
    assert!(!after_draft.is_stop_boundary());

    let mut after_enter = freed();
    enters(&mut after_enter);
    assert!(!after_enter.is_stop_boundary());

    let mut after_clear = freed();
    after_clear
        .ingest_output(b"\x1b]7501;state=clear\x07")
        .unwrap();
    assert!(!after_clear.is_stop_boundary());
}

/// Its word is on what the resume itself shows: once, before any input and
/// before the agent's own hooks say anything.
#[test]
fn a_resumed_turn_speaks_for_nothing_later() {
    let mut a_later_review = launched();
    names_resumed_turn(&mut a_later_review);
    a_later_review.ingest_output(REVIEW).unwrap();
    assert!(!holds_guarded_writes(&a_later_review));
    a_later_review.ingest_output(DIALOG).unwrap();

    let mut after_a_key = launched();
    names_resumed_turn(&mut after_a_key);
    after_a_key.record_controller_input();

    let edits = |replay: &mut TerminalReplay, edit| {
        replay
            .record_controller_draft_edit(
                edit,
                super::super::agent_runtime::ProgramStatusRead::Settled,
            )
            .unwrap();
    };
    let mut after_typed_text = launched();
    names_resumed_turn(&mut after_typed_text);
    edits(&mut after_typed_text, ControllerDraftEdit::inserted("wait"));

    // An arrow chooses in what the program shows and leaves the line alone.
    let mut after_an_arrow = launched();
    after_an_arrow.ingest_output(REVIEW).unwrap();
    edits(&mut after_an_arrow, ControllerDraftEdit::InsertedUncounted);

    let mut after_an_enter = launched();
    enters(&mut after_an_enter);

    let mut after_a_turn = launched();
    reports_work(&mut after_a_turn);

    for replay in [
        &mut a_later_review,
        &mut after_a_key,
        &mut after_typed_text,
        &mut after_an_arrow,
        &mut after_an_enter,
        &mut after_a_turn,
    ] {
        replay.ingest_output(REVIEW).unwrap();
        assert!(replay.program_reports_blocked());
        names_resumed_turn(replay);
        assert!(replay.program_reports_blocked());
    }
}

/// It says nothing of what the agent does now, so a wake still waits for the
/// agent's own first report.
#[test]
fn a_resumed_turn_is_no_report_of_the_agent() {
    let mut replay = launched();
    let before = replay.agent_runtime_state().cloned();
    names_resumed_turn(&mut replay);
    assert_eq!(replay.agent_runtime_state().cloned(), before);
    assert_eq!(replay.provider_start, ProviderStart::Unreported);
    for contradictory in [
        AgentStateReportObservation {
            activity: AgentRuntimeActivity::Working,
            ..resumed_turn()
        },
        AgentStateReportObservation {
            attention: AgentRuntimeAttention::ApprovalRequired,
            ..resumed_turn()
        },
    ] {
        assert!(matches!(
            replay.apply_agent_state_report(contradictory),
            Err(TerminalReplayError::InvalidAgentRuntimeState)
        ));
    }
}
