//! A prompt to an agent started again on its conversation whose provider
//! reports nothing until its first turn (#4104): the launch named the
//! conversation, and the program's own status says that it rests.
use super::*;

const IDLE: &str = "state=idle";
const SIGN_IN: &str = "state=blocked:kind=auth";

/// Process inspection found the agent, and nothing reported since.
fn started_again() -> TerminalReplay {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    names(
        &mut replay,
        "conversation-1",
        ProviderConversationIdentitySource::LaunchRequest,
    );
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    replay
}

fn names(
    replay: &mut TerminalReplay,
    conversation: &str,
    source: ProviderConversationIdentitySource,
) {
    replay
        .observe_provider_conversation_identity(ProviderConversationIdentityObservation::new(
            "codex",
            conversation,
            source,
        ))
        .unwrap();
}

fn program_says(replay: &mut TerminalReplay, status: &str) {
    replay
        .ingest_output(format!("\x1b]7501;{status}:app=fixture\x07").as_bytes())
        .unwrap();
}

fn admission(replay: &TerminalReplay) -> AgentPromptAdmission {
    // One that takes input while it works gains nothing before its report.
    let admission = replay.agent_prompt_admission(&existing_conversation_prompt_target());
    assert_eq!(
        replay.agent_prompt_admission(&while_working_prompt_target()),
        admission
    );
    admission
}

#[test]
fn a_prompt_goes_in_only_while_the_program_itself_says_that_it_rests() {
    let mut replay = started_again();
    assert_eq!(
        admission(&replay),
        AgentPromptAdmission::Refused,
        "a silent program may show a startup question"
    );
    for (status, expected) in [
        (SIGN_IN, AgentPromptAdmission::Refused),
        (IDLE, AgentPromptAdmission::Eligible),
        ("state=working", AgentPromptAdmission::Refused),
        ("state=error", AgentPromptAdmission::Refused),
        ("state=done", AgentPromptAdmission::Eligible),
        (
            "state=blocked:kind=permission",
            AgentPromptAdmission::Refused,
        ),
    ] {
        program_says(&mut replay, status);
        assert_eq!(admission(&replay), expected, "{status}");
    }
}

#[test]
fn it_goes_to_no_other_conversation_and_a_fresh_brief_still_waits() {
    let mut replay = started_again();
    program_says(&mut replay, IDLE);
    for (provider, conversation) in [("codex", "conversation-2"), ("claude", "conversation-1")] {
        assert_eq!(
            replay.agent_prompt_admission(&AgentPromptTarget::ExistingConversation {
                expected_provider_id: provider.into(),
                expected_conversation_id: conversation.into(),
                accepts_input_while_working: false,
                limit_hold_until_unix_ms: None,
            }),
            AgentPromptAdmission::Refused
        );
    }
    assert_eq!(
        replay.agent_prompt_admission(&fresh_agent_prompt_target()),
        AgentPromptAdmission::Pending
    );
}

/// The provider's report decides from then on, as it does without a launch.
#[test]
fn a_provider_that_reported_its_state_alone_names_no_conversation() {
    let mut replay = started_again();
    program_says(&mut replay, IDLE);
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap();
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
    names(
        &mut replay,
        "conversation-1",
        ProviderConversationIdentitySource::ProviderEvent,
    );
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
}

/// As Cursor does at its start, which says nothing about its prompt.
#[test]
fn a_provider_that_reported_its_conversation_alone_waits_for_its_state() {
    let mut replay = started_again();
    program_says(&mut replay, IDLE);
    names(
        &mut replay,
        "conversation-1",
        ProviderConversationIdentitySource::ProviderEvent,
    );
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
}

/// The person opened another conversation in the agent. Its report is refused
/// as a whole, as before, and the launch's word on the conversation ends with
/// it, until the provider names that conversation itself.
#[test]
fn a_report_that_names_another_conversation_ends_the_launchs_word() {
    let mut replay = started_again();
    program_says(&mut replay, IDLE);
    assert_eq!(admission(&replay), AgentPromptAdmission::Eligible);
    assert_eq!(
        replay.apply_agent_state_report_with_identity(
            state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                false,
            ),
            Some(ProviderConversationIdentityObservation::new(
                "codex",
                "conversation-2",
                ProviderConversationIdentitySource::ProviderEvent,
            )),
        ),
        Err(TerminalReplayError::ProviderConversationIdentityConflict)
    );
    assert_eq!(admission(&replay), AgentPromptAdmission::Refused);
}

/// What is submitted at the prompt may open another conversation, as a command
/// does, which this provider reports only with its first turn there. The
/// answer to a startup question opens none; it counts as work until its lease
/// ends.
#[test]
fn the_launchs_word_ends_with_the_first_submit_that_answers_no_question() {
    let target = existing_conversation_prompt_target();
    for (submitted_while, write, stands) in [
        (IDLE, SubmitWrite::OrdinaryEnter, false),
        (IDLE, SubmitWrite::OrdinaryText, false),
        (IDLE, SubmitWrite::Admitted, false),
        (SIGN_IN, SubmitWrite::OrdinaryText, false),
        (SIGN_IN, SubmitWrite::OrdinaryEnter, true),
    ] {
        let case = format!("{submitted_while}: {write:?}");
        let mut replay = started_again();
        program_says(&mut replay, submitted_while);
        replay
            .record_controller_submit(write, ProgramStatusRead::Settled)
            .unwrap();
        program_says(&mut replay, IDLE);
        assert_eq!(admission(&replay), AgentPromptAdmission::Refused, "{case}");
        replay
            .expire_agent_runtime_state(
                Instant::now() + Duration::from_millis(DEFAULT_WORKING_TTL_MS),
            )
            .unwrap();
        // The rule itself: the person's Enter may hold the prompt besides.
        assert_eq!(
            replay.takes_a_prompt_before_its_first_report(&target),
            stands,
            "{case}"
        );
        if stands {
            assert_eq!(admission(&replay), AgentPromptAdmission::Eligible, "{case}");
        }
    }
}

/// Moving an agent to Chat stops its terminal here. No turn ran, so the stop
/// ends no work, whether or not the launch named a conversation. It is no idle
/// time: hibernation still waits for the provider's word.
#[test]
fn a_provider_at_rest_before_its_first_report_may_be_stopped() {
    let fresh = || {
        let mut replay = replay_with_limits(TerminalReplayLimits::default());
        replay
            .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
                AgentRuntimeStateSource::ProcessLifecycle,
            ))
            .unwrap();
        replay
    };
    for mut replay in [started_again(), fresh()] {
        assert!(!replay.is_stop_boundary(), "a silent program");
        for (status, stops) in [
            (SIGN_IN, false),
            (IDLE, true),
            ("state=working", false),
            ("state=blocked:kind=permission", false),
            // A turn ran, and nobody said what it left running.
            ("state=done", false),
        ] {
            program_says(&mut replay, status);
            assert_eq!(replay.is_stop_boundary(), stops, "{status}");
        }
        assert!(!replay.is_semantically_quiescent());
        assert_eq!(
            replay.semantic_idle_ms_at(Instant::now() + Duration::from_secs(60)),
            None
        );
    }
}

/// The person's unsent text, what they submitted and a brief the Host holds
/// would be lost with the terminal.
#[test]
fn input_before_the_first_report_keeps_the_provider() {
    let mut typed = started_again();
    program_says(&mut typed, IDLE);
    typed
        .record_controller_draft_edit(
            ControllerDraftEdit::InsertedUncounted,
            ProgramStatusRead::Settled,
        )
        .unwrap();
    assert!(!typed.is_stop_boundary());

    let mut submitted = started_again();
    program_says(&mut submitted, IDLE);
    submitted
        .record_controller_submit(SubmitWrite::OrdinaryText, ProgramStatusRead::Settled)
        .unwrap();
    program_says(&mut submitted, IDLE);
    // Past the time the submit itself counts as work.
    submitted
        .expire_agent_runtime_state(Instant::now() + Duration::from_millis(DEFAULT_WORKING_TTL_MS))
        .unwrap();
    assert!(!submitted.is_stop_boundary());

    let mut briefed = started_again();
    program_says(&mut briefed, IDLE);
    briefed.fresh_prompt_write_began();
    assert!(!briefed.is_stop_boundary(), "its brief waits for the start");
    briefed.hold_fresh_prompt(AgentPromptKey::of(b"the brief"));
    briefed.fresh_prompt_write_ended();
    assert!(!briefed.is_stop_boundary(), "the Host holds its brief");
}
