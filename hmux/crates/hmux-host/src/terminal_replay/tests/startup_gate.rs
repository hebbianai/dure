use super::super::terminal_dialog::TERMINAL_DIALOG_GRACE;
use super::*;
use crate::local_protocol::{
    AgentApprovalChoice, AgentApprovalRequest, AgentInputReason, AgentStartupGate,
    AgentStateReportCausality, AgentTurnFailure,
};

/// What a provider adapter reports when it read a signed-out account before
/// any conversation: the provider waits for a person at its sign-in screen.
fn sign_in_report() -> AgentStateReportObservation {
    let mut report = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    report.startup_gate = Some(AgentStartupGate::Login);
    report
}

/// The Host keeps a reported sign-in gate exactly as long as the attention
/// it arrived with, so a provider that exits from that screen leaves a typed
/// cause. Nothing here reads terminal output.
#[test]
fn a_reported_sign_in_gate_lasts_for_its_attention_episode() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let projection = applied(
        replay
            .apply_agent_state_report_at(sign_in_report(), now)
            .unwrap(),
    );
    assert_eq!(projection.attention, AgentRuntimeAttention::InputRequired);
    assert_eq!(replay.agent_startup_gate(), Some(AgentStartupGate::Login));

    // A waiting report without attention keeps the episode, and the gate.
    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                false,
            ),
            now,
        )
        .unwrap();
    assert_eq!(replay.agent_startup_gate(), Some(AgentStartupGate::Login));

    // Work after sign-in ends both.
    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Working,
                AgentRuntimeAttention::None,
                false,
            ),
            now,
        )
        .unwrap();
    assert_eq!(replay.agent_startup_gate(), None);
}

#[test]
fn another_attention_without_the_gate_ends_it() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(sign_in_report(), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::ApprovalRequired,
                false,
            ),
            now,
        )
        .unwrap();
    assert_eq!(replay.agent_startup_gate(), None);
}

/// Choosing a sign-in method at the screen is input, not evidence that the
/// account signed in; the gate stays until the provider reports otherwise.
#[test]
fn input_at_the_sign_in_screen_keeps_the_gate() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .apply_agent_state_report_at(sign_in_report(), Instant::now())
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(replay.agent_startup_gate(), Some(AgentStartupGate::Login));
}

/// Observers read the gate from the published projection, beside the input
/// request it arrived with, so they can tell a signed-out provider from one
/// that asked a question.
#[test]
fn the_gate_is_projected_beside_its_input_request() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let signed_out = applied(
        replay
            .apply_agent_state_report_at(sign_in_report(), now)
            .unwrap(),
    );
    assert_eq!(signed_out.startup_gate, Some(AgentStartupGate::Login));
    assert!(signed_out.is_settled_startup_gate());

    // A question in a later turn is a new input request without the gate.
    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Working,
                AgentRuntimeAttention::None,
                false,
            ),
            now,
        )
        .unwrap();
    let question = applied(
        replay
            .apply_agent_state_report_at(
                state_report(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::InputRequired,
                    false,
                ),
                now,
            )
            .unwrap(),
    );
    assert_eq!(question.startup_gate, None);
    assert_ne!(question.attention_id, signed_out.attention_id);
}

/// A provider stopped at an expired sign-in runs nothing until a person
/// signs in, so a fenced managed stop that preserves its conversation, such
/// as an account switch, loses no work. It is never idle time.
#[test]
fn a_settled_sign_in_gate_is_a_stop_boundary_but_never_idle() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(sign_in_report(), now)
        .unwrap();
    assert!(replay.is_stop_boundary());
    assert!(!replay.is_semantically_quiescent());
    assert_eq!(
        replay.semantic_idle_ms_at(now + Duration::from_secs(60)),
        None
    );
}

/// A question is answered by a person, never by a stop.
#[test]
fn an_input_request_without_a_gate_is_not_a_stop_boundary() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .apply_agent_state_report_at(
            state_report(
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::InputRequired,
                false,
            ),
            Instant::now(),
        )
        .unwrap();
    assert!(!replay.is_stop_boundary());
}

/// A person typing at the sign-in prompt (for example `/login`) is signing
/// in there, so the gate no longer admits an automatic stop.
#[test]
fn key_input_at_the_gate_keeps_the_session() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay
        .apply_agent_state_report_at(sign_in_report(), Instant::now())
        .unwrap();
    replay.record_controller_key_input();
    assert!(!replay.is_stop_boundary());
}

/// What Claude's hook sends, in source order: the hook numbers every event
/// and names the turn it belongs to when Claude does.
fn sequenced(
    mut report: AgentStateReportObservation,
    sequence: u64,
    work_id: Option<&str>,
) -> AgentStateReportObservation {
    report.causality = Some(AgentStateReportCausality {
        sequence,
        work_id: work_id.map(str::to_string),
    });
    report
}

/// Claude Code's `auth_success` notification: idle, naming the gate passed.
fn signed_in_report() -> AgentStateReportObservation {
    let mut report = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    );
    report.resolved_startup_gate = Some(AgentStartupGate::Login);
    report
}

/// A sign-in that succeeded ends the gate's episode without a turn, but the
/// provider still shows its confirmation of it until the person presses
/// Enter, and its program status does not report that as a dialog. So the
/// wait the person has left reads as that terminal dialog, under a new
/// attention. The reports arrive as the hook sends them, the gate on its
/// failed turn's StopFailure and the sign-in on a later event; ordered
/// evidence already owns the epoch, yet the newer resolution applies.
#[test]
fn a_resolved_sign_in_ends_its_episode_and_leaves_its_confirmation_for_the_person() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let gate = applied(
        replay
            .apply_agent_state_report_at(sequenced(sign_in_report(), 4, Some("prompt-0001")), now)
            .unwrap(),
    );
    // A plain idle notification keeps the episode, as any provider's does.
    replay
        .apply_agent_state_report_at(sequenced(idle_report(), 5, None), now)
        .unwrap();
    assert_eq!(replay.agent_startup_gate(), Some(AgentStartupGate::Login));

    let confirmation = applied(
        replay
            .apply_agent_state_report_at(sequenced(signed_in_report(), 6, None), now)
            .unwrap(),
    );
    assert_eq!(replay.agent_startup_gate(), None);
    assert_eq!(confirmation.startup_gate, None);
    assert_eq!(confirmation.attention, AgentRuntimeAttention::InputRequired);
    assert_eq!(
        confirmation.input_reason,
        Some(AgentInputReason::TerminalDialog)
    );
    assert!(confirmation.attention_id.is_some());
    assert_ne!(confirmation.attention_id, gate.attention_id);
    assert!(!replay.is_semantically_quiescent());

    // A replayed or reordered copy of the resolution is no newer than what
    // the Host has seen.
    assert!(matches!(
        replay
            .apply_agent_state_report_at(sequenced(signed_in_report(), 6, None), now)
            .unwrap(),
        AgentStateReportFold::NoOp
    ));
    assert_eq!(replay.agent_runtime_state(), Some(&confirmation));

    // The person's Enter answers the confirmation, and once that settles
    // the agent is idle again.
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    let idle = settle_answer(&mut replay).expect("the settled answer ends the wait");
    assert_eq!(idle.attention, AgentRuntimeAttention::None);
    assert_eq!(idle.attention_id, None);
    assert_eq!(idle.input_reason, None);
    assert!(replay.is_semantically_quiescent());
}

/// A plain idle notification, which keeps its attention episode.
fn idle_report() -> AgentStateReportObservation {
    state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        false,
    )
}

/// The person closes the confirmation with Enter or with Escape; Claude Code
/// 2.1.332 takes either.
#[derive(Clone, Copy, Debug)]
enum Answer {
    Enter,
    Escape,
}

fn answer(replay: &mut TerminalReplay, answer: Answer) {
    match answer {
        Answer::Enter => {
            replay
                .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
                .unwrap();
        }
        Answer::Escape => {
            replay.record_controller_interrupt_request().unwrap();
        }
    }
}

/// An answer holds the keys through its grace: the provider may still draw
/// the confirmation while it finishes the sign-in. Returns what the poll
/// after the grace publishes.
fn settle_answer(replay: &mut TerminalReplay) -> Option<AgentRuntimeStateProjection> {
    let answered = Instant::now();
    assert!(
        replay
            .expire_agent_runtime_state(answered)
            .unwrap()
            .is_none()
    );
    assert!(
        replay.terminal_dialog_open(),
        "the confirmation holds the keys until its answer settles"
    );
    replay
        .expire_agent_runtime_state(answered + TERMINAL_DIALOG_GRACE)
        .unwrap()
}

/// While the confirmation shows, its keys are the person's: a sender's text
/// and Enter would be dropped by it and the Enter would dismiss it, so the
/// prompt waits. The person's bare Enter or Escape closes it and starts no
/// turn here, so nothing reports after it: once its grace passes with the
/// program not working, the prompts held through the sign-out go next.
#[test]
fn a_sign_in_confirmation_holds_senders_until_the_persons_answer_settles() {
    let existing = existing_conversation_prompt_target();
    for closed_with in [Answer::Enter, Answer::Escape] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let now = Instant::now();
        replay
            .apply_agent_state_report_at(sequenced(sign_in_report(), 1, Some("prompt-0001")), now)
            .unwrap();
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Refused
        );
        replay
            .apply_agent_state_report_at(sequenced(signed_in_report(), 2, None), now)
            .unwrap();
        assert!(replay.terminal_dialog_open());
        assert!(replay.input_reserved_for_person());
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Refused,
            "a prompt written now would land in the confirmation"
        );

        answer(&mut replay, closed_with);
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Refused,
            "{closed_with:?}: the provider may still draw the confirmation"
        );
        let closed = settle_answer(&mut replay).expect("the wait ends");
        assert_eq!(closed.input_reason, None, "{closed_with:?}");
        assert!(!replay.terminal_dialog_open(), "{closed_with:?}");
        assert!(
            !replay.has_pending_controller_input(),
            "{closed_with:?}: the answer is no prompt that waits for its provider's report"
        );
        assert!(!replay.input_reserved_for_person(), "{closed_with:?}");
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Eligible,
            "{closed_with:?}"
        );
    }
}

/// Closing the confirmation after a turn that failed on the sign-in makes
/// Claude Code retry that turn. Work the program or the provider reports
/// before the answer's grace passes means the answer started it: the
/// confirmation is closed, and the turn's own reports and rest settle the
/// Enter, never the grace.
#[test]
fn an_answer_that_starts_a_retry_settles_with_that_turn() {
    let existing = existing_conversation_prompt_target();
    for retry_seen_by in ["program status", "provider report"] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let now = Instant::now();
        replay
            .apply_agent_state_report_at(sequenced(sign_in_report(), 1, Some("prompt-0001")), now)
            .unwrap();
        replay
            .apply_agent_state_report_at(sequenced(signed_in_report(), 2, None), now)
            .unwrap();
        answer(&mut replay, Answer::Enter);
        if retry_seen_by == "program status" {
            replay
                .ingest_output(b"\x1b]7501;state=working:app=claude-code\x07")
                .unwrap();
        } else {
            replay
                .apply_agent_state_report_at(
                    sequenced(
                        state_report(
                            AgentRuntimeActivity::Working,
                            AgentRuntimeAttention::None,
                            false,
                        ),
                        3,
                        Some("prompt-0002"),
                    ),
                    now,
                )
                .unwrap();
        }
        assert!(!replay.terminal_dialog_open(), "{retry_seen_by}");
        replay
            .expire_agent_runtime_state(Instant::now() + TERMINAL_DIALOG_GRACE)
            .unwrap();
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Refused,
            "{retry_seen_by}: the retry runs"
        );
        if retry_seen_by == "program status" {
            assert!(
                replay.has_pending_controller_input(),
                "the grace settles no Enter the program went on working from"
            );
            replay
                .ingest_output(b"\x1b]7501;state=idle:app=claude-code\x07")
                .unwrap();
            assert!(!replay.has_pending_controller_input());
        }
    }
}

/// The confirmation lasts like the gate it follows: the episode's idle
/// reports keep it, and a turn the provider reports means its prompt is back.
#[test]
fn a_sign_in_confirmation_lasts_until_the_provider_moves_on() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(sequenced(sign_in_report(), 1, Some("prompt-0001")), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(sequenced(signed_in_report(), 2, None), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(sequenced(idle_report(), 3, None), now)
        .unwrap();
    assert!(replay.terminal_dialog_open());
    let working = applied(
        replay
            .apply_agent_state_report_at(
                sequenced(
                    state_report(
                        AgentRuntimeActivity::Working,
                        AgentRuntimeAttention::None,
                        false,
                    ),
                    4,
                    Some("prompt-0002"),
                ),
                now,
            )
            .unwrap(),
    );
    assert!(!replay.terminal_dialog_open());
    assert_eq!(working.activity, AgentRuntimeActivity::Working);
    assert_eq!(working.input_reason, None);
}

/// An agent that exits takes its confirmation along: nothing holds the keys
/// of a provider that is gone.
#[test]
fn a_sign_in_confirmation_ends_with_its_agent() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(sequenced(sign_in_report(), 1, Some("prompt-0001")), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(sequenced(signed_in_report(), 2, None), now)
        .unwrap();
    assert!(replay.terminal_dialog_open());
    let exited = replay
        .observe_agent_runtime_state(AgentRuntimeObservation::exited())
        .unwrap()
        .expect("the exit publishes");
    assert_eq!(exited.input_reason, None);
    assert!(!replay.terminal_dialog_open());
    assert!(!replay.input_reserved_for_person());
}

/// A person may run the sign-in themselves, at no gate: Claude Code's
/// `/login`, to switch accounts or before any turn failed on it. It is a
/// local command, so no provider report acknowledges its submit, and that
/// holds senders while its screens show. Its success then shows the same
/// confirmation, which the Host holds and raises as at a gate, and the
/// success is the provider's word that it took up the `/login` submit.
#[test]
fn a_sign_in_a_person_ran_holds_senders_until_its_confirmation_closes() {
    let existing = existing_conversation_prompt_target();
    for closed_with in [Answer::Enter, Answer::Escape] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let now = Instant::now();
        replay
            .apply_agent_state_report_at(
                sequenced(
                    state_report(
                        AgentRuntimeActivity::Working,
                        AgentRuntimeAttention::None,
                        false,
                    ),
                    1,
                    Some("prompt-0001"),
                ),
                now,
            )
            .unwrap();
        let mut ended = state_report(
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        );
        ended.turn_completion_id = Some("prompt-0001".into());
        replay
            .apply_agent_state_report_at(sequenced(ended, 2, Some("prompt-0001")), now)
            .unwrap();
        replay
            .expire_agent_runtime_state(now + Duration::from_secs(1))
            .unwrap();
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Eligible
        );

        // `/login` and Enter.
        replay
            .record_controller_draft_edit(
                ControllerDraftEdit::inserted("xxxxxx"),
                ProgramStatusRead::Settled,
            )
            .unwrap();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Refused
        );

        let confirmation = applied(
            replay
                .apply_agent_state_report_at(sequenced(signed_in_report(), 3, None), now)
                .unwrap(),
        );
        assert_eq!(
            confirmation.input_reason,
            Some(AgentInputReason::TerminalDialog),
            "{closed_with:?}"
        );
        assert!(!replay.has_pending_controller_input(), "{closed_with:?}");
        assert!(replay.terminal_dialog_open(), "{closed_with:?}");
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Refused,
            "{closed_with:?}: a prompt written now would land in the confirmation"
        );

        answer(&mut replay, closed_with);
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Refused,
            "{closed_with:?}"
        );
        settle_answer(&mut replay).expect("the wait ends");
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Eligible,
            "{closed_with:?}"
        );
        assert_eq!(
            replay.agent_runtime_state().unwrap().turn_completed_count,
            1,
            "{closed_with:?}: the sign-in is no turn"
        );
    }
}

/// A sign-in a person ran says nothing of the provider's work: a turn it
/// reported working, or background work after an ended turn, stands under
/// the confirmation, and the session stays busy.
#[test]
fn a_sign_in_a_person_ran_leaves_the_work_the_provider_reported() {
    let now = Instant::now();
    for background_work in [false, true] {
        let mut replay = replay_with_limits(TerminalReplayLimits::default());
        let mut working = state_report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        );
        working.working_ttl_ms = Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
        replay
            .apply_agent_state_report_at(sequenced(working, 1, Some("prompt-0001")), now)
            .unwrap();
        if background_work {
            let mut ended = idle_report();
            ended.background_work = true;
            replay
                .apply_agent_state_report_at(sequenced(ended, 2, Some("prompt-0001")), now)
                .unwrap();
        }
        let before = replay.agent_runtime_state.clone().unwrap();
        replay
            .apply_agent_state_report_at(sequenced(signed_in_report(), 3, None), now)
            .unwrap();
        let observed = replay.agent_runtime_state.as_ref().unwrap();
        assert_eq!(observed.activity, before.activity, "{background_work}");
        assert_eq!(
            observed.background_work, before.background_work,
            "{background_work}"
        );
        assert!(replay.terminal_dialog_open(), "{background_work}");
        assert!(!replay.is_semantically_quiescent(), "{background_work}");
    }
}

/// Background work goes on under the confirmation: a subagent's tool call
/// reports working, but the provider's foreground still shows the
/// confirmation, so senders stay held until the person closes it.
#[test]
fn a_sign_in_confirmation_holds_senders_through_background_work() {
    let existing = existing_conversation_prompt_target();
    for closed_with in [Answer::Enter, Answer::Escape] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let now = Instant::now();
        let mut working = state_report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        );
        working.working_ttl_ms = Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
        replay
            .apply_agent_state_report_at(sequenced(working, 1, Some("prompt-0001")), now)
            .unwrap();
        // The turn stopped with a background agent still running.
        let mut ended = idle_report();
        ended.background_work = true;
        replay
            .apply_agent_state_report_at(sequenced(ended, 2, Some("prompt-0001")), now)
            .unwrap();
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Eligible
        );

        // `/login` and Enter, then its success.
        replay
            .record_controller_draft_edit(
                ControllerDraftEdit::inserted("xxxxxx"),
                ProgramStatusRead::Settled,
            )
            .unwrap();
        replay
            .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
            .unwrap();
        replay
            .apply_agent_state_report_at(sequenced(signed_in_report(), 3, None), now)
            .unwrap();
        assert!(replay.terminal_dialog_open(), "{closed_with:?}");

        // The background agent's next tool call.
        let mut subagent = state_report(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
            false,
        );
        subagent.background_work = true;
        subagent.working_ttl_ms = Some(AGENT_STATE_REPORT_MAX_WORKING_TTL_MS);
        replay
            .apply_agent_state_report_at(sequenced(subagent, 4, Some("prompt-0001")), now)
            .unwrap();
        assert!(
            replay.agent_runtime_state.as_ref().unwrap().background_work,
            "{closed_with:?}: the report applied"
        );
        assert!(replay.terminal_dialog_open(), "{closed_with:?}");
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Refused,
            "{closed_with:?}: a prompt written now would land in the confirmation"
        );

        answer(&mut replay, closed_with);
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Refused,
            "{closed_with:?}"
        );
        settle_answer(&mut replay);
        assert!(!replay.terminal_dialog_open(), "{closed_with:?}");
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Eligible,
            "{closed_with:?}"
        );
    }
}

/// An answer the program goes on working past settles when the program
/// rests, not when its grace passes: until then the turn it started may
/// still be drawing over the confirmation.
#[test]
fn an_answer_the_program_works_past_settles_when_the_program_rests() {
    let existing = existing_conversation_prompt_target();
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(sequenced(sign_in_report(), 1, Some("prompt-0001")), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(sequenced(signed_in_report(), 2, None), now)
        .unwrap();
    replay
        .ingest_output(b"\x1b]7501;state=working:app=claude-code\x07")
        .unwrap();
    answer(&mut replay, Answer::Enter);
    replay
        .expire_agent_runtime_state(Instant::now() + TERMINAL_DIALOG_GRACE)
        .unwrap();
    assert!(
        replay.terminal_dialog_open(),
        "the grace settles no answer while the program works"
    );
    assert!(replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&existing),
        AgentPromptAdmission::Refused
    );

    replay
        .ingest_output(b"\x1b]7501;state=idle:app=claude-code\x07")
        .unwrap();
    replay
        .expire_agent_runtime_state(Instant::now() + TERMINAL_DIALOG_GRACE)
        .unwrap();
    assert!(!replay.terminal_dialog_open());
    assert!(!replay.has_pending_controller_input());
    assert_eq!(
        replay.agent_prompt_admission(&existing),
        AgentPromptAdmission::Eligible
    );
}

/// A sign-in resolves only the gate: an approval, a question or an error
/// raised in its place outlives it, with its request or failure, as a plain
/// idle report would leave it. Its confirmation still holds the keys until
/// the person closes it, even where the attention alone would admit a
/// prompt (an error ends the turn).
#[test]
fn a_resolved_sign_in_leaves_any_other_attention_in_place() {
    let now = Instant::now();
    let existing = existing_conversation_prompt_target();
    let mut approval = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::ApprovalRequired,
        false,
    );
    approval.approval_request = Some(AgentApprovalRequest {
        tool_name: "Bash".into(),
        summary: "rm -rf build".into(),
        choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
        dialog: None,
        dialog_name: None,
        whole: true,
        always: None,
    });
    let mut failure = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::Error,
        false,
    );
    failure.turn_failure = Some(AgentTurnFailure::ProviderError);
    let question = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    for raised in [approval, failure, question] {
        let (mut replay, _) = provider_ready_for_agent_prompt();
        let before = applied(
            replay
                .apply_agent_state_report_at(sequenced(raised, 1, Some("prompt-0001")), now)
                .unwrap(),
        );
        let admitted_before = replay.agent_prompt_admission(&existing);
        let after = replay
            .apply_agent_state_report_at(sequenced(signed_in_report(), 2, None), now)
            .unwrap();
        assert!(
            matches!(after, AgentStateReportFold::NoOp),
            "a resolution with no gate current changed {before:?}: {after:?}"
        );
        let kept = |replay: &TerminalReplay| {
            let state = replay.agent_runtime_state().unwrap();
            assert_eq!(state.attention, before.attention);
            assert_eq!(state.attention_id, before.attention_id);
            assert_eq!(state.approval_request, before.approval_request);
            assert_eq!(state.turn_failure, before.turn_failure);
            assert_eq!(state.input_reason, before.input_reason);
        };
        kept(&replay);
        assert!(replay.terminal_dialog_open(), "{:?}", before.attention);
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            AgentPromptAdmission::Refused,
            "{:?}",
            before.attention
        );

        answer(&mut replay, Answer::Escape);
        settle_answer(&mut replay);
        kept(&replay);
        assert!(!replay.terminal_dialog_open(), "{:?}", before.attention);
        assert_eq!(
            replay.agent_prompt_admission(&existing),
            admitted_before,
            "{:?}",
            before.attention
        );
    }
}

/// The fold scopes a resolution by itself, apart from the causal order
/// check: an unsequenced approval and an unsequenced resolution, which that
/// check lets through, leave the approval with its request in place, and
/// the confirmation still holds the keys.
#[test]
fn an_unsequenced_resolution_leaves_an_approval_in_place() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let mut approval = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::ApprovalRequired,
        false,
    );
    approval.approval_request = Some(AgentApprovalRequest {
        tool_name: "Bash".into(),
        summary: "rm -rf build".into(),
        choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
        dialog: None,
        dialog_name: None,
        whole: true,
        always: None,
    });
    let before = applied(replay.apply_agent_state_report_at(approval, now).unwrap());
    let after = replay
        .apply_agent_state_report_at(signed_in_report(), now)
        .unwrap();
    assert!(
        matches!(after, AgentStateReportFold::NoOp),
        "a resolution with no gate current changed {before:?}: {after:?}"
    );
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.attention, AgentRuntimeAttention::ApprovalRequired);
    assert_eq!(state.attention_id, before.attention_id);
    assert_eq!(state.approval_request, before.approval_request);
    assert!(replay.terminal_dialog_open());
    assert!(replay.input_reserved_for_person());
}

/// A sign-in raised on the same input request as a question answered in the
/// terminal is a new prompt: observers that notify once per attention see a
/// new one, not the question continued.
#[test]
fn a_gate_raised_after_a_question_is_a_new_attention() {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    let question = applied(
        replay
            .apply_agent_state_report_at(
                sequenced(
                    state_report(
                        AgentRuntimeActivity::Waiting,
                        AgentRuntimeAttention::InputRequired,
                        false,
                    ),
                    1,
                    Some("prompt-0001"),
                ),
                now,
            )
            .unwrap(),
    );
    let gate = applied(
        replay
            .apply_agent_state_report_at(sequenced(sign_in_report(), 2, Some("prompt-0001")), now)
            .unwrap(),
    );
    assert_eq!(gate.attention, AgentRuntimeAttention::InputRequired);
    assert_eq!(gate.startup_gate, Some(AgentStartupGate::Login));
    assert_ne!(gate.attention_id, question.attention_id);

    // The same gate reported again continues its own episode.
    replay
        .apply_agent_state_report_at(sequenced(sign_in_report(), 3, Some("prompt-0001")), now)
        .unwrap();
    assert_eq!(
        replay.agent_runtime_state().unwrap().attention_id,
        gate.attention_id
    );
}

/// Claude Code's "Login successful. Press Enter to continue" closes only on
/// the answer the Host sees, and no program report says it is still drawn.
/// A key that may answer nothing there, such as Space, is never taken as its
/// answer (#1585): it stays the person's draft, and the confirmation still
/// holds prompts after its grace instead of reading closed.
#[test]
fn a_stray_key_at_the_sign_in_confirmation_stays_the_persons_draft() {
    let existing = existing_conversation_prompt_target();
    let (mut replay, _) = provider_ready_for_agent_prompt();
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(sequenced(sign_in_report(), 1, Some("prompt-0001")), now)
        .unwrap();
    replay
        .apply_agent_state_report_at(sequenced(signed_in_report(), 2, None), now)
        .unwrap();
    assert!(replay.terminal_dialog_open());
    replay.record_controller_key_input();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted(" "),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    assert!(replay.has_unsubmitted_controller_draft());

    replay
        .expire_agent_runtime_state(Instant::now() + TERMINAL_DIALOG_GRACE)
        .unwrap();
    assert!(
        replay.terminal_dialog_open(),
        "the confirmation still holds the keys"
    );
    assert_eq!(
        replay.agent_prompt_admission(&existing),
        AgentPromptAdmission::Refused
    );
}

/// A startup gate stops the start, not the brief: a fresh agent's brief
/// waits behind a reported sign-in, through the confirmation the provider
/// shows after it, and is admitted once the person's answer settles. A prompt
/// to a running conversation is still refused at the gate, as before.
#[test]
fn a_fresh_brief_waits_behind_a_startup_gate_until_the_person_passes_it() {
    let fresh = fresh_agent_prompt_target();
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(sequenced(sign_in_report(), 1, None), now)
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Pending
    );
    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Refused
    );
    replay
        .apply_agent_state_report_at(sequenced(signed_in_report(), 2, None), now)
        .unwrap();
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Pending,
        "the confirmation's keys are the person's"
    );
    answer(&mut replay, Answer::Enter);
    settle_answer(&mut replay).expect("the settled answer ends the wait");
    assert_eq!(
        replay.agent_prompt_admission(&fresh),
        AgentPromptAdmission::Eligible
    );
}

/// What a launcher reports when provider state predicts a first-run prompt
/// that the provider shows before it reports anything, such as Claude Code's
/// Code Mode question.
fn first_run_prompt_report() -> AgentStateReportObservation {
    let mut report = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::InputRequired,
        false,
    );
    report.startup_gate = Some(AgentStartupGate::FirstRunPrompt);
    report
}

/// A provider the Host started and that has said nothing of its own yet: the
/// terminal's program is the agent, so its program status is the agent's.
fn silent_provider() -> TerminalReplay {
    let mut replay = replay_with_limits(TerminalReplayLimits::default());
    replay.observe_direct_agent_launch();
    replay
        .observe_agent_runtime_state(AgentRuntimeObservation::waiting(
            AgentRuntimeStateSource::ProcessLifecycle,
        ))
        .unwrap();
    replay
}

/// The prediction stands as a person's wait, which readers that predate its
/// kind decode as a plain `input_required`, and the provider's next report,
/// however late, ends it: its session start says it is past the question.
#[test]
fn a_late_session_start_ends_a_predicted_first_run_prompt() {
    let mut replay = silent_provider();
    let now = Instant::now();
    let gated = applied(
        replay
            .apply_agent_state_report_at(first_run_prompt_report(), now)
            .unwrap(),
    );
    assert_eq!(gated.attention, AgentRuntimeAttention::InputRequired);
    assert_eq!(gated.startup_gate, None, "the kind is never published");
    assert_eq!(
        replay.agent_startup_gate(),
        Some(AgentStartupGate::FirstRunPrompt)
    );
    assert_eq!(
        gated.source,
        AgentRuntimeStateSource::ProcessLifecycle,
        "a prediction is not the provider's word"
    );

    let started = applied(
        replay
            .apply_agent_state_report_at(
                state_report(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::None,
                    false,
                ),
                now + Duration::from_secs(45),
            )
            .unwrap(),
    );
    assert_eq!(started.attention, AgentRuntimeAttention::None);
    assert_eq!(started.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(replay.agent_startup_gate(), None);
}

/// The program reports its status only past the prompt, as Claude Code does
/// once its prompt is drawn, and its `blocked` for a dialog of its own: the
/// first status ends the prediction, and a dialog the program reports is the
/// Host's own wait from then on.
#[test]
fn the_programs_first_status_ends_a_predicted_first_run_prompt() {
    for status in [
        b"\x1b]7501;state=idle:app=claude-code\x07".as_slice(),
        b"\x1b]7501;state=blocked:app=claude-code\x07".as_slice(),
    ] {
        let mut replay = silent_provider();
        replay
            .apply_agent_state_report_at(first_run_prompt_report(), Instant::now())
            .unwrap();
        replay.ingest_output(status).unwrap();
        assert_eq!(replay.agent_startup_gate(), None, "{status:?}");
        let published = replay.agent_runtime_state().unwrap();
        assert_eq!(published.startup_gate, None, "{status:?}");
        assert_eq!(
            published.attention,
            AgentRuntimeAttention::None,
            "{status:?}: the dialog is raised only after its grace"
        );
    }
}

/// A prediction that arrives after the provider said anything of its own is
/// out of date: the provider is past any prompt it shows before that.
#[test]
fn a_predicted_first_run_prompt_after_the_provider_spoke_changes_nothing() {
    for spoke_by in ["provider report", "program status"] {
        let mut replay = silent_provider();
        let now = Instant::now();
        if spoke_by == "provider report" {
            replay
                .apply_agent_state_report_at(
                    state_report(
                        AgentRuntimeActivity::Waiting,
                        AgentRuntimeAttention::None,
                        false,
                    ),
                    now,
                )
                .unwrap();
        } else {
            replay
                .ingest_output(b"\x1b]7501;state=idle:app=claude-code\x07")
                .unwrap();
        }
        let before = replay.agent_runtime_state().cloned();
        assert!(
            matches!(
                replay
                    .apply_agent_state_report_at(first_run_prompt_report(), now)
                    .unwrap(),
                AgentStateReportFold::NoOp
            ),
            "{spoke_by}"
        );
        assert_eq!(replay.agent_startup_gate(), None, "{spoke_by}");
        assert_eq!(replay.agent_runtime_state().cloned(), before, "{spoke_by}");
    }
}

/// The provider's own report of another gate, or of work, replaces the
/// prediction like any later report.
#[test]
fn a_providers_own_gate_replaces_a_predicted_first_run_prompt() {
    let mut replay = silent_provider();
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(first_run_prompt_report(), now)
        .unwrap();
    let signed_out = applied(
        replay
            .apply_agent_state_report_at(sign_in_report(), now)
            .unwrap(),
    );
    assert_eq!(signed_out.startup_gate, Some(AgentStartupGate::Login));
    assert_eq!(replay.agent_startup_gate(), Some(AgentStartupGate::Login));
}

/// The person's Enter answers the prompt the launcher predicted, as it
/// answers any question of a provider that has not reported yet: the wait
/// ends at once, and the provider's own ordered reports that follow still
/// land, its session start and the turn its carried brief starts.
#[test]
fn the_persons_answer_ends_a_predicted_first_run_prompt_and_the_providers_reports_follow() {
    let mut replay = silent_provider();
    let now = Instant::now();
    replay
        .apply_agent_state_report_at(first_run_prompt_report(), now)
        .unwrap();
    replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap();
    assert_eq!(replay.agent_startup_gate(), None);
    assert_eq!(
        replay.agent_runtime_state().unwrap().attention,
        AgentRuntimeAttention::None
    );

    replay
        .apply_agent_state_report_at(
            sequenced(
                state_report(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::None,
                    false,
                ),
                1,
                None,
            ),
            now,
        )
        .unwrap();
    replay
        .apply_agent_state_report_at(
            sequenced(
                state_report(
                    AgentRuntimeActivity::Working,
                    AgentRuntimeAttention::None,
                    false,
                ),
                2,
                Some("prompt-0001"),
            ),
            now,
        )
        .unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(state.activity, AgentRuntimeActivity::Working);
    assert_eq!(state.attention, AgentRuntimeAttention::None);
    assert_eq!(state.source, AgentRuntimeStateSource::ProviderEvent);
}
