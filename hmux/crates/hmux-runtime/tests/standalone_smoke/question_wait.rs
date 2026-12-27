//! A hook that waits for a person's answers is no attachment (#2359).
use super::*;
use hmux_host::local_protocol::{
    AgentQuestionWaitOutcome, AgentStateReportCausality, NoAnswerReason,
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

    let mut person = fixture.connect_for_retirement();
    let session = fixture.session.clone();
    let hook = std::thread::spawn(move || session.wait_for_question_answers(2, None));
    wait_until_it_takes_answers(&fixture);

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

fn wait_until_it_takes_answers(fixture: &IdleRetirementFixture) {
    let deadline = Instant::now() + STATE_WAIT;
    loop {
        let observer = LocalSessionObserver::connect(
            &fixture.catalog,
            &SessionSelector::new(
                &fixture.descriptor.session_id,
                Some(fixture.descriptor.workspace_id.clone()),
            ),
            ObserverAttachOptions::default(),
        )
        .unwrap();
        let state = observer
            .attachment()
            .initial_snapshot
            .agent_runtime_state
            .clone();
        observer.detach().unwrap();
        let request = state.and_then(|state| state.question_request);
        if request.is_some_and(|request| request.takes_answers) {
            return;
        }
        assert!(Instant::now() < deadline, "no hook waits");
        std::thread::sleep(Duration::from_millis(20));
    }
}
