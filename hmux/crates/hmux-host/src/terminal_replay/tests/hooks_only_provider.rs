//! A provider that reports only through its hooks: no program status of its
//! own and no first-run question the runtime expects, as Antigravity's agy,
//! whose brief rides its launch command, when its program status is off (see
//! `open_review` for when it is on). Its startup screens (sign-in, folder trust, an update
//! notice) can be up while it already runs, and it says nothing until a turn
//! starts; after a restart it resumes its conversation without a word. So
//! nothing may be typed for it as a wake before its first report, and once it
//! has reported, neither a wake nor guarded input may be held by the waits
//! that exist for providers with a first-run question or a typed brief
//! (#1925, #2222; #2364).
use super::super::start_hold::{
    NAMED_OBSTACLE_GRACE, StartEnd, StartObstacle, UNNAMED_OBSTACLE_GRACE,
};
use super::start_hold::start_behind;
use super::*;
use crate::local_protocol::AgentInputReason;

const PROVIDER: &str = "antigravity";

/// A wake to the conversation the agent runs: what Dure's backend asks the
/// Host to type for a tracked message.
fn wake() -> AgentPromptTarget {
    AgentPromptTarget::ExistingConversation {
        expected_provider_id: PROVIDER.into(),
        expected_conversation_id: "conversation-1".into(),
        accepts_input_while_working: false,
        limit_hold_until_unix_ms: None,
    }
}

/// The provider's process as the Host sees it before the provider says
/// anything: a new launch, or a restart resuming its conversation. With
/// `first_run_question`, the runtime expects one, as it does for Claude Code:
/// the hold this provider must never get.
fn launched(first_run_question: bool) -> (TerminalReplay, Instant) {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    let started = Instant::now();
    if first_run_question {
        replay.expect_start(
            started,
            start_behind(StartObstacle::FirstRunPrompt, StartEnd::ProgramStatus),
        );
    }
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    (replay, started)
}

/// Its hooks report the conversation, then a turn that ended with
/// `attention`, however it ended.
fn reported(replay: &mut TerminalReplay, at: Instant, attention: AgentRuntimeAttention) {
    replay
        .observe_provider_conversation_identity(ProviderConversationIdentityObservation::new(
            PROVIDER,
            "conversation-1",
            ProviderConversationIdentitySource::ProviderEvent,
        ))
        .unwrap();
    replay
        .apply_agent_state_report_at(
            state_report(AgentRuntimeActivity::Waiting, attention, false),
            at,
        )
        .unwrap();
}

fn published(replay: &TerminalReplay) -> (AgentRuntimeAttention, Option<AgentInputReason>) {
    let state = replay.agent_runtime_state().unwrap();
    (state.attention, state.input_reason)
}

/// Before its first report the Host types no wake, also long after any grace,
/// because a startup screen may be up; and it holds nothing for a first-run
/// question this provider never shows.
fn assert_silent_launch(replay: &mut TerminalReplay, started: Instant) {
    assert_eq!(
        replay.agent_prompt_admission(&wake()),
        AgentPromptAdmission::Refused,
        "a wake before the provider's first report"
    );
    assert_eq!(replay.prepare_agent_prompt(&wake()), None);
    let late = started + UNNAMED_OBSTACLE_GRACE * 4;
    replay.expire_agent_runtime_state(late).unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&wake()),
        AgentPromptAdmission::Refused,
        "silence past every grace is still no report"
    );
    assert_eq!(
        published(replay),
        (AgentRuntimeAttention::None, None),
        "no first-run question is raised for this provider"
    );
    assert!(
        !replay.input_reserved_for_person_at(late),
        "guarded input is not held for a first-run question"
    );
}

/// Once it has reported, the wake and guarded input go in at once.
fn assert_reported_launch(replay: &mut TerminalReplay, at: Instant) {
    assert_eq!(
        replay.agent_prompt_admission(&wake()),
        AgentPromptAdmission::Eligible
    );
    assert!(replay.prepare_agent_prompt(&wake()).is_some());
    assert!(!replay.input_reserved_for_person_at(at));
    assert_eq!(
        replay.agent_runtime_state().unwrap().source,
        AgentRuntimeStateSource::ProviderEvent
    );
}

/// (1) A new launch: its brief rode the launch command, so nothing is typed
/// until its turn reports; then a tracked message's wake goes in.
#[test]
fn a_new_launch_takes_a_wake_only_after_its_first_report() {
    let (mut replay, started) = launched(false);
    assert_silent_launch(&mut replay, started);
    let at = started + UNNAMED_OBSTACLE_GRACE * 5;
    reported(&mut replay, at, AgentRuntimeAttention::None);
    assert_reported_launch(&mut replay, at);
}

/// (2) A restart resumes the conversation in a new process that says nothing:
/// the wake waits for its first report, whichever way that turn ended, and
/// then goes in.
#[test]
fn a_restarted_conversation_takes_a_wake_only_after_its_first_report_however_the_turn_ended() {
    for attention in [AgentRuntimeAttention::None, AgentRuntimeAttention::Error] {
        let (mut replay, started) = launched(false);
        assert_silent_launch(&mut replay, started);
        let at = started + UNNAMED_OBSTACLE_GRACE * 5;
        reported(&mut replay, at, attention);
        assert_reported_launch(&mut replay, at);
    }
}

/// (3) An idle agent of this provider takes a plain guarded send and a
/// tracked message's wake at once: neither the first-run wait nor the wait
/// for a brief on its way holds them.
#[test]
fn an_idle_agent_takes_guarded_input_and_a_wake_without_a_hold() {
    let (mut replay, started) = launched(false);
    let at = started + Duration::from_millis(500);
    reported(&mut replay, at, AgentRuntimeAttention::None);
    assert!(!replay.input_reserved_for_person());
    assert_reported_launch(&mut replay, at);
}

/// The control: give this provider the first-run wait a provider with such a
/// question gets, and the checks above no longer hold. Its silent launch then
/// reserves guarded input and raises a first-run question past the grace.
#[test]
fn the_checks_above_fail_with_the_first_run_wait_forced_on() {
    let (mut replay, started) = launched(true);
    assert!(
        replay.input_reserved_for_person_at(started),
        "the forced wait holds guarded input before any report"
    );
    replay
        .expire_agent_runtime_state(started + NAMED_OBSTACLE_GRACE * 4)
        .unwrap();
    assert_eq!(
        published(&replay),
        (
            AgentRuntimeAttention::InputRequired,
            Some(AgentInputReason::FirstRunPrompt)
        ),
        "the forced wait raises a first-run question"
    );
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (mut forced, started) = launched(true);
            assert_silent_launch(&mut forced, started);
        }))
        .is_err(),
        "the silent-launch checks catch the forced wait"
    );
}
