use super::*;
use crate::local_protocol::{FreshPromptLetGoReason, FreshPromptProjection};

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
    replay.release_fresh_prompt(FreshPromptLetGoReason::WriteFailed);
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
    replay.release_fresh_prompt(FreshPromptLetGoReason::WriteFailed);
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

/// When the program's rest report closes a dialog that held a fresh brief and
/// also makes an inbox wake eligible for that conversation, the brief goes
/// first: the wake waits through the same terminal reservation rather than
/// taking the first turn and spending the brief's one attempt (#2448).
#[test]
fn an_inbox_wake_waits_for_a_held_fresh_brief_released_on_the_same_report() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let fresh = fresh_agent_prompt_target();
    let wake = existing_conversation_prompt_target();
    let while_working_wake = while_working_prompt_target();
    let other_conversation = AgentPromptTarget::ExistingConversation {
        expected_provider_id: "codex".into(),
        expected_conversation_id: "conversation-other".into(),
        accepts_input_while_working: false,
        limit_hold_until_unix_ms: None,
    };

    // Startup dialog holds the fresh brief.
    replay
        .ingest_output(b"\x1b]7501;state=blocked:kind=question:app=claude-code\x07")
        .unwrap();
    assert_eq!(
        replay.hold_fresh_prompt(AgentPromptKey::of(b"the brief")),
        FreshPromptHold::Started
    );
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Pending
    );
    assert_eq!(
        replay.agent_prompt_admission(&wake),
        AgentPromptAdmission::Refused
    );

    // One rest report closes the dialog, freeing the held brief and making
    // the conversation otherwise ready for the wake.
    replay
        .ingest_output(b"\x1b]7501;state=idle:app=claude-code\x07")
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Eligible
    );
    assert!(replay.prepare_agent_prompt(&fresh).is_some());
    assert_eq!(
        replay.agent_prompt_admission(&wake),
        AgentPromptAdmission::Pending,
        "an inbox wake must wait while a held fresh brief has not been delivered"
    );
    assert_eq!(replay.prepare_agent_prompt(&wake), None);
    assert_eq!(
        replay.agent_prompt_admission(&while_working_wake),
        AgentPromptAdmission::Pending,
        "a while-working wake must also wait behind the held fresh brief"
    );
    assert_eq!(
        replay.agent_prompt_admission(&other_conversation),
        AgentPromptAdmission::Refused,
        "a wake for another conversation stays refused instead of waiting"
    );

    // The held brief is delivered and released; its turn runs and completes.
    replay.fresh_prompt_write_began();
    replay
        .record_controller_submit(SubmitWrite::Brief, ProgramStatusRead::Settled)
        .unwrap();
    replay.fresh_prompt_write_ended();
    replay.release_fresh_prompt(FreshPromptLetGoReason::WriteFailed);
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Refused
    );
    assert_eq!(replay.prepare_agent_prompt(&wake), None);

    replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        ))
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&wake),
        AgentPromptAdmission::Refused
    );
    replay
        .apply_agent_state_report(state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        ))
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&wake),
        AgentPromptAdmission::Eligible,
        "once the brief's turn completes, the wake proceeds in its own turn"
    );
    assert!(replay.prepare_agent_prompt(&wake).is_some());
}

/// An in-flight fresh brief write (even before it is held) reserves the
/// terminal ahead of an inbox wake, and releasing the write without spending
/// the brief lets the wake proceed.
#[test]
fn an_inbox_wake_waits_while_a_fresh_brief_write_is_in_flight() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let fresh = fresh_agent_prompt_target();
    let wake = existing_conversation_prompt_target();

    replay.fresh_prompt_write_began();
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Eligible
    );
    assert_eq!(
        replay.agent_prompt_admission(&wake),
        AgentPromptAdmission::Pending
    );
    assert_eq!(replay.prepare_agent_prompt(&wake), None);

    replay.fresh_prompt_write_ended();
    assert_eq!(
        replay.agent_prompt_admission(&wake),
        AgentPromptAdmission::Eligible
    );
    assert!(replay.prepare_agent_prompt(&wake).is_some());
}

fn fresh_prompt(replay: &TerminalReplay) -> Option<FreshPromptProjection> {
    replay.agent_runtime_state.as_ref()?.fresh_prompt
}

/// A replay whose agent runs and whose brief is held and published as held.
fn holding(brief: AgentPromptKey) -> TerminalReplay {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    assert_eq!(fresh_prompt(&replay), None, "the Host was asked nothing");
    assert_eq!(replay.hold_fresh_prompt(brief), FreshPromptHold::Started);
    let published = replay.fresh_prompt_publication().expect("held is news");
    assert_eq!(published.fresh_prompt, Some(FreshPromptProjection::HELD));
    assert_eq!(replay.fresh_prompt_publication(), None, "said once");
    replay
}

/// What became of a held brief is published once with the agent's state, and
/// stays through what the provider reports later and its exit.
#[test]
fn a_held_briefs_end_is_published_and_outlasts_the_agent() {
    let brief = AgentPromptKey::of(b"the brief");
    for reason in [
        FreshPromptLetGoReason::PersonPrompt,
        FreshPromptLetGoReason::AgentExited,
        FreshPromptLetGoReason::WriteFailed,
    ] {
        let mut replay = holding(brief);
        let let_go = Some(FreshPromptProjection::let_go(reason));
        replay.release_fresh_prompt(reason);
        let published = replay.fresh_prompt_publication().expect("its end is news");
        assert_eq!(published.fresh_prompt, let_go);
        assert_eq!(replay.fresh_prompt_publication(), None, "said once");
        for observation in [
            AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
            AgentRuntimeObservation::exited(),
        ] {
            let state = replay
                .observe_agent_runtime_state(observation)
                .unwrap()
                .expect("a new state");
            assert_eq!(state.fresh_prompt, let_go);
        }
    }
}

/// Once its first bytes reached the terminal the brief is written, also when
/// the rest failed or the agent exits before its writer is done.
#[test]
fn a_brief_that_reached_the_terminal_is_never_said_to_be_let_go() {
    let brief = AgentPromptKey::of(b"the brief");
    let mut replay = holding(brief);
    replay.fresh_prompt_reached_terminal(AgentPromptKey::of(b"another brief"));
    assert_eq!(
        replay.fresh_prompt_projection(AgentRuntimeLifecycle::Running),
        Some(FreshPromptProjection::HELD),
        "another brief says nothing about this one"
    );
    replay.fresh_prompt_reached_terminal(brief);
    let exited = replay
        .observe_agent_runtime_state(AgentRuntimeObservation::exited())
        .unwrap()
        .expect("a new state");
    assert_eq!(exited.fresh_prompt, Some(FreshPromptProjection::WRITTEN));
    replay.release_fresh_prompt(FreshPromptLetGoReason::WriteFailed);
    assert_eq!(replay.fresh_prompt_publication(), None);
    assert_eq!(fresh_prompt(&replay), Some(FreshPromptProjection::WRITTEN));
}

/// A brief let go because the terminal took nothing of it may still be sent
/// again, and then nobody is asked to send it once more.
#[test]
fn a_let_go_brief_that_is_sent_again_is_held_or_written() {
    let brief = AgentPromptKey::of(b"the brief");
    let mut replay = holding(brief);
    replay.release_fresh_prompt(FreshPromptLetGoReason::WriteFailed);
    replay.fresh_prompt_publication().expect("its end is news");
    assert_eq!(replay.hold_fresh_prompt(brief), FreshPromptHold::Started);
    assert_eq!(
        replay.fresh_prompt_publication().unwrap().fresh_prompt,
        Some(FreshPromptProjection::HELD)
    );
    replay.release_fresh_prompt(FreshPromptLetGoReason::WriteFailed);
    replay.fresh_prompt_reached_terminal(brief);
    assert_eq!(
        replay.fresh_prompt_publication().unwrap().fresh_prompt,
        Some(FreshPromptProjection::WRITTEN)
    );
}

/// The agent's exit is the end of a brief still held, before its writer comes
/// to say so: the last state the Host publishes already tells. The person's
/// own prompt before that exit stays the reason.
#[test]
fn an_exit_lets_a_held_brief_go_in_the_same_state() {
    let brief = AgentPromptKey::of(b"the brief");
    let mut replay = holding(brief);
    let exited = replay
        .observe_agent_runtime_state(AgentRuntimeObservation::exited())
        .unwrap()
        .expect("a new state");
    assert_eq!(
        exited.fresh_prompt,
        Some(FreshPromptProjection::let_go(
            FreshPromptLetGoReason::AgentExited
        ))
    );

    let mut replay = holding(brief);
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("my own"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    let exited = replay
        .observe_agent_runtime_state(AgentRuntimeObservation::exited())
        .unwrap()
        .expect("a new state");
    assert_eq!(
        exited.fresh_prompt,
        Some(FreshPromptProjection::let_go(
            FreshPromptLetGoReason::PersonPrompt
        ))
    );
}

/// Another agent started in the same terminal after the first exited: the
/// first one's brief is nothing about it.
#[test]
fn an_exited_agents_brief_never_shows_on_the_next_agent() {
    let mut replay = holding(AgentPromptKey::of(b"the brief"));
    replay.release_fresh_prompt(FreshPromptLetGoReason::AgentExited);
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::exited())
        .unwrap();
    assert!(fresh_prompt(&replay).is_some());
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    assert_eq!(fresh_prompt(&replay), None);
}
