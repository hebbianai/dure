//! A hook that waits for a person's answers is no attachment (#2359).
use super::*;
use hmux_host::local_protocol::{
    AGENT_RUNTIME_STATE_CAPABILITY, AgentQuestionWaitOutcome, AgentStateReportCausality,
    NoAnswerReason,
};

/// The Host retires on the last person's departure, as it would without the
/// hook, and that ends the wait.
#[test]
fn an_idle_host_retires_while_a_hook_waits() {
    let state = tempfile::tempdir().unwrap();
    let mut fixture = IdleRetirementFixture::create_idle_shell(&state, "idle-retirement-hook");
    let report = |sequence, activity, attention, question_request| AgentStateReport {
        approval_request: None,
        question_request,
        progress: None,
        identity_only: false,
        activity,
        attention,
        turn_completed: false,
        turn_completion_id: None,
        causality: Some(AgentStateReportCausality {
            sequence,
            work_id: Some("turn-1".into()),
        }),
        working_ttl_ms: None,
        conversation_identity: None,
        expected_observation: None,
        background_work: false,
        scheduled_only: false,
        startup_gate: None,
        turn_failure: None,
        resolved_startup_gate: None,
        compacting: None,
        compaction_pending: false,
    };
    let asked = hmux_client::AgentQuestionRequest {
        questions: vec![hmux_client::AgentQuestion {
            header: String::new(),
            question: "Which database?".into(),
            options: vec![hmux_client::AgentQuestionOption {
                label: "SQLite".into(),
                description: String::new(),
            }],
            multi_select: false,
            other_answer: true,
        }],
        ..Default::default()
    };
    for report in [
        report(
            1,
            hmux_client::AgentRuntimeActivity::Working,
            hmux_client::AgentRuntimeAttention::None,
            None,
        ),
        report(
            2,
            hmux_client::AgentRuntimeActivity::Waiting,
            hmux_client::AgentRuntimeAttention::InputRequired,
            Some(asked),
        ),
    ] {
        let outcome = fixture.session.report_agent_state(report, None).unwrap();
        assert_eq!(outcome, AgentStateReportOutcome::Applied);
    }

    let mut person = fixture
        .session
        .connect_with_options(
            ConnectionOptions::new(LocalAttachRole::Observer, None).with_optional_capabilities(&[
                SESSION_RETIREMENT_CAPABILITY,
                AGENT_RUNTIME_STATE_CAPABILITY,
            ]),
        )
        .unwrap();
    let session = fixture.session.clone();
    let hook = std::thread::spawn(move || session.wait_for_question_answers(2, None));
    read_until_it_takes_answers(&mut person);

    let receipt = retry_transient_retirement_observation(|| person.depart_gracefully());
    assert_eq!(
        (receipt.state, receipt.reason),
        (SessionRetirementReceiptState::RetirementArmed, None),
        "the hook is no other client"
    );
    drop(person);
    fixture.wait_for_retirement();
    match hook.join().unwrap() {
        Ok(outcome) => assert_eq!(
            outcome,
            AgentQuestionWaitOutcome::NotAnswered {
                reason: NoAnswerReason::QuestionClosed,
            }
        ),
        // The Host was gone before its last word was read.
        Err(error) => assert_eq!(error.code(), "hmux_question_wait_host_gone"),
    }
}

/// Reads it from the person's own connection. The Host may still count a second
/// one, opened only to look, when the person departs.
fn read_until_it_takes_answers(person: &mut LocalConnection) {
    let deadline = Instant::now() + STATE_WAIT;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "no hook waits");
        person.set_read_timeout(Some(left)).unwrap();
        if let FrameBody::AgentRuntimeState(state) = person.read_body().expect("no hook waits") {
            if state
                .question_request
                .is_some_and(|request| request.takes_answers)
            {
                return;
            }
        }
    }
}
