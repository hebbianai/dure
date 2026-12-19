//! A program that ends its turn with something left to review, and reports
//! that `blocked` though its own prompt is up and free. Its adapter knows, and
//! the Host takes the status as that adapter interprets it.
//!
//! The sequence is the real one of agy 1.6.1 (#2652): `working` through the
//! turn, then, with the turn's end, kind `permission` and "Approve plan".
use super::super::terminal_dialog::TERMINAL_DIALOG_GRACE;
use super::*;
use crate::local_protocol::{AgentInputReason, ProgramStatusProjection, ProgramStatusState};

const PROVIDER: &str = "antigravity";
const WORKING: &[u8] = b"\x1b]7501;state=working:app=antigravity\x07";
/// "Approve plan".
const REVIEW: &[u8] =
    b"\x1b]7501;state=blocked:kind=permission:app=antigravity:title=R2FyZGVuIE5vdGVzIFRvbWF0byBGYWN0cw==:msg=QXBwcm92ZSBwbGFu\x07";

/// "Trust this folder?", a dialog that takes the keys.
const DIALOG: &[u8] =
    b"\x1b]7501;state=blocked:kind=permission:app=antigravity:msg=VHJ1c3QgdGhpcyBmb2xkZXI/\x07";

/// What this program's adapter says of it (`dure_provider_hooks`).
fn interpret(status: ProgramStatusProjection) -> ProgramStatusProjection {
    if status.message.as_deref() != Some("Approve plan") {
        return status;
    }
    ProgramStatusProjection {
        state: ProgramStatusState::Done,
        blocked_kind: None,
        ..status
    }
}

/// What another agent's message asks the Host to type.
fn message() -> AgentPromptTarget {
    AgentPromptTarget::ExistingConversation {
        expected_provider_id: PROVIDER.into(),
        expected_conversation_id: "conversation-1".into(),
        accepts_input_while_working: false,
        limit_hold_until_unix_ms: None,
    }
}

/// The Host while the agent works on its turn.
fn working() -> TerminalReplay {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay.interpret_program_status(interpret);
    replay
        .observe_provider_conversation_identity(ProviderConversationIdentityObservation::new(
            PROVIDER,
            "conversation-1",
            ProviderConversationIdentitySource::ProviderEvent,
        ))
        .unwrap();
    replay.ingest_output(WORKING).unwrap();
    report(
        &mut replay,
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
    );
    replay
}

/// Its hook reports a step of the turn, or its end with `attention`.
fn report(
    replay: &mut TerminalReplay,
    activity: AgentRuntimeActivity,
    attention: AgentRuntimeAttention,
) {
    let ended = activity == AgentRuntimeActivity::Waiting;
    replay
        .apply_agent_state_report(state_report(activity, attention, ended))
        .unwrap();
}

/// What every view reads once any dialog's grace is up.
fn settled(replay: &mut TerminalReplay) -> AgentRuntimeStateProjection {
    replay
        .expire_agent_runtime_state(Instant::now() + TERMINAL_DIALOG_GRACE * 2)
        .unwrap();
    replay.agent_runtime_state().unwrap().clone()
}

/// Whether a switch may restart it and another agent's message go in.
fn is_free(replay: &TerminalReplay) -> bool {
    let free = replay.is_semantically_quiescent();
    assert_eq!(
        free,
        replay.agent_prompt_admission(&message()) == AgentPromptAdmission::Eligible,
        "one state decides both"
    );
    free
}

#[test]
fn an_agent_with_a_review_left_open_is_at_its_prompt() {
    // The program may say so before or after its hook reports the turn's end.
    for review_first in [true, false] {
        let mut replay = working();
        if review_first {
            replay.ingest_output(REVIEW).unwrap();
        }
        report(
            &mut replay,
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
        );
        if !review_first {
            replay.ingest_output(REVIEW).unwrap();
        }
        let state = settled(&mut replay);
        assert_eq!(
            (state.activity, state.attention, state.input_reason),
            (
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                None
            ),
            "nothing on the terminal waits for the person"
        );
        assert_eq!(
            state.program_status.unwrap().state,
            ProgramStatusState::Done,
            "its turn ended"
        );
        assert!(!replay.terminal_dialog_open());
        assert!(is_free(&replay));
    }
}

/// During the turn the report is nobody's end: the provider still works.
#[test]
fn a_review_reported_during_the_turn_leaves_the_agent_working() {
    let mut replay = working();
    replay.ingest_output(REVIEW).unwrap();
    let state = settled(&mut replay);
    assert_eq!(
        (state.activity, state.attention),
        (AgentRuntimeActivity::Working, AgentRuntimeAttention::None)
    );
    assert!(!is_free(&replay));
}

/// Its other dialogs hold the keys, before a review and in its place.
#[test]
fn a_dialog_the_same_program_reports_still_waits_for_the_person() {
    let mut replay = working();
    report(
        &mut replay,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
    );
    for (status, free) in [(DIALOG, false), (REVIEW, true), (DIALOG, false)] {
        replay.ingest_output(status).unwrap();
        let state = settled(&mut replay);
        assert_eq!(
            (state.attention, state.input_reason),
            if free {
                (AgentRuntimeAttention::None, None)
            } else {
                (
                    AgentRuntimeAttention::InputRequired,
                    Some(AgentInputReason::TerminalDialog),
                )
            }
        );
        assert_eq!(is_free(&replay), free);
    }
}

/// The program's words are the same for a plan the person has to approve, so
/// its adapter reports that approval with the turn's end (recorded after the
/// program's own report). It stands until the agent goes on.
#[test]
fn an_approval_reported_with_the_turns_end_stands_beside_the_review() {
    for review_first in [true, false] {
        let mut replay = working();
        if review_first {
            replay.ingest_output(REVIEW).unwrap();
            assert!(!is_free(&replay), "its hook has yet to report the end");
        }
        report(
            &mut replay,
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::ApprovalRequired,
        );
        if !review_first {
            replay.ingest_output(REVIEW).unwrap();
        }
        let state = settled(&mut replay);
        assert_eq!(
            (state.activity, state.attention, state.turn_completed_count),
            (
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::ApprovalRequired,
                1
            )
        );
        assert!(
            !is_free(&replay),
            "a message could be taken as the approval"
        );

        replay.ingest_output(WORKING).unwrap();
        report(
            &mut replay,
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
        );
        report(
            &mut replay,
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
        );
        replay
            .ingest_output(b"\x1b]7501;state=done:app=antigravity\x07")
            .unwrap();
        assert!(is_free(&replay), "the person answered, and that turn ended");
    }
}
