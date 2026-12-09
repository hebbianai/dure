//! Steps the tests of the person's line share: the program draws, the
//! person types, an agent's message waits, and the Host's periodic tick
//! looks at the line.
use super::*;

pub(super) const MESSAGE: &[u8] = b"Dure inbox message: 0123";

pub(super) fn draws(replay: &mut TerminalReplay, screen: &[u8]) {
    replay.ingest_output(screen).unwrap();
}

pub(super) fn types(replay: &mut TerminalReplay, text: &str) {
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted(text),
            ProgramStatusRead::Unsettled,
        )
        .unwrap();
}

/// An agent's message the person's unsent input holds; what that publishes.
pub(super) fn holds_a_message(replay: &mut TerminalReplay) -> AgentRuntimeStateProjection {
    replay
        .hold_agent_prompt(AgentPromptKey::of(MESSAGE), 1_000)
        .unwrap()
        .expect("the unsent input holds the message")
}

/// The Host's periodic ticks over the next `duration`; what the last one
/// that published says.
pub(super) fn ticks_for(
    replay: &mut TerminalReplay,
    duration: Duration,
) -> Option<AgentRuntimeStateProjection> {
    ticks_from(replay, Instant::now(), duration)
}

/// `ticks_for`, from `start`.
pub(super) fn ticks_from(
    replay: &mut TerminalReplay,
    start: Instant,
    duration: Duration,
) -> Option<AgentRuntimeStateProjection> {
    let interval = Duration::from_millis(750);
    let mut published = None;
    let mut elapsed = Duration::ZERO;
    while elapsed <= duration {
        let projection = replay.expire_agent_runtime_state(start + elapsed).unwrap();
        published = projection.or(published);
        elapsed += interval;
    }
    published
}

/// What a held message's release shows: it is published, no unsent input
/// is left, and an agent prompt is admitted.
pub(super) fn assert_released(
    replay: &TerminalReplay,
    published: Option<AgentRuntimeStateProjection>,
) {
    assert_eq!(
        published.expect("the release is published").held_prompts,
        None
    );
    assert!(!replay.has_unsubmitted_controller_draft());
    assert!(!replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Eligible
    );
}
