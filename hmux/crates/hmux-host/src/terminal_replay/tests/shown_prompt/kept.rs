//! An approval a turn's completion kept, because nothing said it was answered,
//! ends once the program leaves its dialog (#1664).
use super::*;

/// The approval of command 2, raised over its dialog, and the turn reported
/// complete while that dialog stays open.
fn kept_through_the_completion() -> TerminalReplay {
    let mut replay = in_a_turn();
    replay.ingest_output(&dialog_of(2)).unwrap();
    ask(&mut replay, 2);
    assert_asks(&replay, 2);
    stop(&mut replay, 3);
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.attention, AgentRuntimeAttention::ApprovalRequired);
    replay
}

#[test]
fn an_approval_kept_through_its_turns_end_ends_as_its_dialog_closes() {
    for (case, after) in [("idle", IDLE), ("working", WORKING)] {
        let mut replay = kept_through_the_completion();
        replay.ingest_output(after).unwrap();
        let state = replay.agent_runtime_state().unwrap();
        assert_eq!(
            (state.attention, state.approval_request.is_some()),
            (AgentRuntimeAttention::None, false),
            "{case}"
        );
        assert!(!replay.has_open_provider_prompt(), "{case}");
    }
}

#[test]
fn an_approval_kept_through_its_turns_end_stands_while_its_dialog_does() {
    let mut replay = kept_through_the_completion();
    replay.ingest_output(&dialog_of(2)).unwrap();
    replay
        .expire_agent_runtime_state(Instant::now() + Duration::from_secs(5))
        .unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().attention,
        AgentRuntimeAttention::ApprovalRequired
    );
}
