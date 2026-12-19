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

/// The Host of a running agent whose adapter knows its reviews, the program
/// at work on a turn.
fn started() -> TerminalReplay {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay.recognize_open_reviews(|status| status.message.as_deref() == Some("Approve plan"));
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::new(
            AgentRuntimeLifecycle::Running,
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    replay
        .observe_provider_conversation_identity(ProviderConversationIdentityObservation::new(
            PROVIDER,
            "conversation-1",
            ProviderConversationIdentitySource::ProviderEvent,
        ))
        .unwrap();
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
    let mut end_of_the_agent_before = working();
    reports_end(&mut end_of_the_agent_before, AgentRuntimeAttention::None);
    end_of_the_agent_before
        .program_status
        .agent_started(Instant::now());
    for replay in [
        &mut never_reported,
        &mut end_lost,
        &mut unnamed_end,
        &mut unnamed_late_end,
        &mut end_before_a_queued_turn,
        &mut end_of_the_agent_before,
        &mut end_of_the_last_turn,
    ] {
        replay.ingest_output(REVIEW).unwrap();
        assert!(holds_guarded_writes(replay));
        assert!(!is_free(replay));
        let status = settled(replay).program_status.unwrap();
        assert_eq!(status.state, ProgramStatusState::Blocked);
        assert!(holds_guarded_writes(replay));
    }
    assert_eq!(shows(&mut never_reported), AT_A_DIALOG);
    assert_eq!(shows(&mut end_of_the_last_turn), AT_A_DIALOG);
}

/// Its other dialogs hold the keys after such a turn too.
#[test]
fn a_dialog_the_same_program_reports_still_waits_for_the_person() {
    let mut replay = working();
    reports_end(&mut replay, AgentRuntimeAttention::None);
    for (status, shown) in [
        (DIALOG, AT_A_DIALOG),
        (REVIEW, AT_ITS_PROMPT),
        (DIALOG, AT_A_DIALOG),
    ] {
        replay.ingest_output(status).unwrap();
        assert_eq!(shows(&mut replay), shown);
        assert_eq!(holds_guarded_writes(&replay), shown == AT_A_DIALOG);
    }
}
