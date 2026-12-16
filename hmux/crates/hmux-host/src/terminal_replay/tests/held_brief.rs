use super::*;

#[test]
fn one_brief_is_held_at_a_time_and_its_repeat_finds_it_held() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let brief = AgentPromptKey::of(b"the brief");
    assert_eq!(replay.hold_fresh_prompt(brief), FreshPromptHold::Started);
    assert_eq!(
        replay.hold_fresh_prompt(brief),
        FreshPromptHold::AlreadyHeld
    );
    let other = AgentPromptKey::of(b"another brief");
    assert_eq!(replay.hold_fresh_prompt(other), FreshPromptHold::Taken);
    replay.release_fresh_prompt();
    assert_eq!(replay.hold_fresh_prompt(other), FreshPromptHold::Started);
}

/// Text the person types before the provider reported anything is their
/// prompt: it ends a held brief's attempt at once. Keys that only choose,
/// a refusal that passes, or a dialog do not.
#[test]
fn a_held_briefs_attempt_ends_only_when_it_is_spent_or_the_agent_exits() {
    let fresh = fresh_agent_prompt_target();
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::InsertedUncounted,
            ProgramStatusRead::Settled,
        )
        .unwrap();
    assert!(!replay.fresh_prompt_attempt_over(&fresh));
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("hi"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    assert!(replay.fresh_prompt_attempt_over(&fresh));
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Refused
    );
}

/// A brief on its way goes before a sender's guarded write: while a write of
/// it waits for the start or is being written, and while the Host holds it,
/// the terminal is reserved. Its last write's end or its release frees it.
#[test]
fn a_brief_on_its_way_reserves_the_terminal_until_its_writes_end() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    assert!(!replay.input_reserved_for_person());
    replay.fresh_prompt_write_began();
    replay.fresh_prompt_write_began();
    assert!(replay.input_reserved_for_person());
    replay.fresh_prompt_write_ended();
    assert!(replay.input_reserved_for_person(), "its repeat still waits");

    // The last write's wait ran out with the start converging: held.
    assert_eq!(
        replay.hold_fresh_prompt(AgentPromptKey::of(b"the brief")),
        FreshPromptHold::Started
    );
    replay.fresh_prompt_write_ended();
    assert!(replay.input_reserved_for_person(), "held");
    replay.release_fresh_prompt();
    assert!(!replay.input_reserved_for_person());

    replay.fresh_prompt_write_ended();
    assert!(
        !replay.input_reserved_for_person(),
        "an end no write began counts nothing"
    );
}

/// Before the provider's first report, a held brief keeps the terminal only
/// while the start moves: for its grace after the hold or the program's last
/// status change. A provider that never reports, as one whose hooks fail,
/// gets senders' writes again. Once the provider reported, the brief goes
/// first however long it waits.
#[test]
fn a_held_brief_keeps_the_terminal_only_while_the_start_moves_before_a_report() {
    use super::super::held_brief::HELD_BRIEF_START_GRACE;

    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    let held_at = Instant::now();
    assert_eq!(
        replay.hold_fresh_prompt_at(AgentPromptKey::of(b"the brief"), held_at),
        FreshPromptHold::Started
    );
    assert!(replay.input_reserved_for_person_at(held_at + HELD_BRIEF_START_GRACE / 2));
    assert!(
        !replay.input_reserved_for_person_at(held_at + HELD_BRIEF_START_GRACE),
        "a start that stopped moving without a report"
    );

    // The program comes to rest: the start moved, and the provider reports
    // within the grace from here.
    replay
        .ingest_output(b"\x1b]7501;state=idle:app=claude-code\x07")
        .unwrap();
    let moved_at = Instant::now();
    assert!(replay.input_reserved_for_person_at(moved_at + HELD_BRIEF_START_GRACE / 2));
    assert!(!replay.input_reserved_for_person_at(moved_at + HELD_BRIEF_START_GRACE));

    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                false,
            ),
            moved_at,
        )
        .unwrap();
    assert!(
        replay.input_reserved_for_person_at(moved_at + HELD_BRIEF_START_GRACE * 30),
        "after the provider's report"
    );
}
