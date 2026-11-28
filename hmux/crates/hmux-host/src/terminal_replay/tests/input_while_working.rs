use super::*;

fn while_working_prompt_target() -> AgentPromptTarget {
    AgentPromptTarget::ExistingConversation {
        expected_provider_id: "codex".into(),
        expected_conversation_id: "conversation-1".into(),
        accepts_input_while_working: true,
    }
}

fn working_report() -> AgentStateReportObservation {
    let mut report = state_report(
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
        false,
    );
    report.working_ttl_ms = Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
    report
}

fn attention_report(attention: AgentRuntimeAttention) -> AgentStateReportObservation {
    state_report(AgentRuntimeActivity::Waiting, attention, false)
}

/// A provider whose prompt takes typed input during a turn (it queues the
/// text or steers the turn with it) is sent to while it works, as a person
/// typing in its terminal could. The turn itself is unchanged: the pane
/// stays busy for every idle operation.
#[test]
fn a_prompt_for_a_provider_that_takes_input_while_working_is_admitted_during_the_turn() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let now = Instant::now();
    let working = applied(
        replay
            .apply_agent_state_report_at(working_report(), now)
            .unwrap(),
    );

    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Refused
    );
    let target = while_working_prompt_target();
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
    assert_eq!(replay.prepare_agent_prompt(&target), Some(working.revision));
    assert_eq!(replay.agent_runtime_state(), Some(&working));
    assert!(!replay.is_semantically_quiescent());
}

/// Text and Enter would answer a question or approval, so any attention
/// refuses the prompt during a turn as it does at a ready prompt.
#[test]
fn input_while_working_never_answers_an_open_question_or_approval() {
    for attention in [
        AgentRuntimeAttention::ApprovalRequired,
        AgentRuntimeAttention::InputRequired,
    ] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let now = Instant::now();
        replay
            .apply_agent_state_report_at(working_report(), now)
            .unwrap();
        replay
            .apply_agent_state_report_at(attention_report(attention), now)
            .unwrap();
        assert_eq!(
            replay.agent_prompt_admission(&while_working_prompt_target()),
            AgentPromptAdmission::Refused,
            "{attention:?}"
        );
    }
}

/// The person's unsent text in the terminal holds the prompt back, and so
/// does input submitted during the turn until a provider report shows the
/// provider read it.
#[test]
fn input_while_working_waits_for_the_persons_draft_and_unread_submit() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let target = while_working_prompt_target();
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(working_report(), now)
        .unwrap();

    replay
        .record_controller_draft_edit(ControllerDraftEdit::Inserted(3))
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused
    );
    replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(3))
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );

    // The admitted prompt's own Enter is input submitted over this turn.
    replay.record_controller_submit().unwrap();
    assert!(replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Refused
    );
    // The provider's next report (Claude Code runs UserPromptSubmit for a
    // message it steers into the turn) acknowledges it.
    replay
        .apply_agent_state_report_at(working_report(), now)
        .unwrap();
    assert!(!replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&target),
        AgentPromptAdmission::Eligible
    );
}
