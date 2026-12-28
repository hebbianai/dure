//! A desktop card's answers to a question of an agent in a real Hmux
//! terminal (#2359): handed to the hook that waits for them as the person
//! gave them, or, where none waits, one option typed by its key as before.

#[cfg(target_os = "linux")]
mod ssh;

use super::*;
use phone_hub_native_tests::asking_provider;
use std::time::{Duration, Instant};

struct Asking {
    state: ServiceState,
    hmux: RealHmux,
    source: WorkflowSessionGenerationV1,
    typed: PathBuf,
    attention_id: String,
}

/// An agent whose terminal shows the dialog of its question.
async fn asking(more: &[Value]) -> Asking {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let typed = root.path().join("typed-into-claude");
    write_fixture_executable(root.path().join("claude-fixture"), asking_provider(&typed));
    let hmux = RealHmux::install(root, &mut state);
    let source = launch_provider(&state, &hmux, "asking-agent", "claude", Some(CONVERSATION)).await;
    bind_source(&state, &AgentIdV1::new("agent-asking").unwrap(), &source).await;
    state_reporter::report_conversation(
        &hmux,
        &source,
        hmux_client::AgentRuntimeActivity::Waiting,
        hmux_client::AgentRuntimeAttention::None,
        false,
        Some(CONVERSATION),
    );
    let mut asked = json!({
        "hook_event_name": "PermissionRequest", "session_id": CONVERSATION,
        "tool_name": "AskUserQuestion", "tool_input": { "questions": [{
            "question": "Which database?", "header": "Database", "multiSelect": false,
            "options": [
                { "label": "PostgreSQL", "description": "Relational" },
                { "label": "SQLite" },
            ],
        }] },
    });
    asked["tool_input"]["questions"]
        .as_array_mut()
        .unwrap()
        .extend_from_slice(more);
    let request = dure_provider_hooks::claude::claude_hook_report(&asked, None)
        .unwrap()
        .and_then(|claude| claude.report.question_request)
        .expect("Claude asks a question");
    state_reporter::report_question(&hmux, &source, CONVERSATION, request, || {
        fs::write(typed.with_extension("ask"), "").unwrap();
        state_reporter::await_agent_state(&hmux, &source, |state| state.program_status.is_some());
    });
    let attention_id = runtime(&hmux, &source).attention_id.unwrap();
    Asking {
        state,
        hmux,
        source,
        typed,
        attention_id,
    }
}

fn runtime(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
) -> hmux_client::AgentRuntimeStateDescriptor {
    hmux_client::inspect_local_session(
        &hmux_client::LocalSessionCatalog::new(&hmux.discovery),
        hmux.session(source),
    )
    .agent_runtime_state
    .expect("the agent runs")
}

impl Asking {
    /// What the backend answers the desktop's `operation` with `answer`.
    async fn sends(&self, operation: &str, answer: Value) -> Result<Value, String> {
        let mut request =
            orchestration_backend_request(&self.state, "answer-question", "", Value::Null);
        request.operation = operation.into();
        request.expected.required_capabilities.clear();
        request.body = json!({
            "schemaVersion": 1,
            "agentId": "agent-asking",
            "expectedSelectionRevision": 1,
            "expectedTerminalEpoch": self.source.terminal_epoch,
            "attentionId": self.attention_id,
        });
        let body = request.body.as_object_mut().unwrap();
        body.extend(answer.as_object().unwrap().clone());
        dispatch(&self.state, &request)
            .await
            .map_err(|error| error.code)
    }

    async fn answers(&self, answers: Value) -> Result<Value, String> {
        self.sends(
            "agent_runtime.native.answer_questions",
            json!({ "answers": answers }),
        )
        .await
    }

    fn receipt(&self, state: &str) -> Value {
        json!({ "schemaVersion": 1, "receipt": {
            "terminalEpoch": self.source.terminal_epoch,
            "attentionId": self.attention_id,
            "state": state,
        } })
    }

    fn typed(&self) -> Vec<u8> {
        fs::read(&self.typed).unwrap_or_default()
    }
}

fn waiting_hook(
    asking: &Asking,
) -> std::thread::JoinHandle<
    Result<hmux_session_protocol::AgentQuestionWaitOutcome, hmux_client::ClientError>,
> {
    // As the broker of Claude's hook waits: with a grant of its own.
    let grant = hmux_client::prepare_managed_attach_receipt(
        &hmux_client::LocalSessionCatalog::new(&asking.hmux.discovery),
        &hmux_client::ManagedAttachRequest::new(
            &asking.source.session_id,
            &asking.source.workspace_id,
        )
        .unwrap(),
    )
    .unwrap();
    let session = hmux_client::LocalSession::from_manifest(grant.manifest().clone()).unwrap();
    let proof = grant.authorization_proof_reference().to_owned();
    // The question is the turn's second report (`report_question`).
    let hook = std::thread::spawn(move || session.wait_for_question_answers(2, Some(proof)));
    state_reporter::await_agent_state(&asking.hmux, &asking.source, |state| {
        state
            .question_request
            .as_ref()
            .is_some_and(|question| question.takes_answers)
    });

    hook
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires isolated real Hmux; run scripts/qa/hmux-control-plane-smoke.mjs"]
async fn native_question_answers_reach_the_hook_that_waits_as_they_were_given() {
    let asking = asking(&[]).await;
    let hook = waiting_hook(&asking);

    let given =
        json!([{ "question": "Which database?", "labels": [], "ownWords": " Redis, or none " }]);
    let mut unknown = given.clone();
    unknown[0]["labels"] = json!(["MySQL"]);
    unknown[0]["ownWords"] = Value::Null;
    assert_eq!(
        asking.answers(unknown).await,
        Err("hmux_question_answer_unknown_label".into())
    );
    assert_eq!(
        asking.answers(given.clone()).await,
        Ok(asking.receipt("handed_over"))
    );
    assert_eq!(
        hook.join().unwrap().unwrap(),
        hmux_session_protocol::AgentQuestionWaitOutcome::Answered {
            answers: vec![hmux_session_protocol::AgentQuestionAnswer {
                question: "Which database?".into(),
                labels: Vec::new(),
                own_words: Some(" Redis, or none ".into()),
            }],
        }
    );
    assert_eq!(
        asking.answers(given).await,
        Err("agent_runtime_native_already_answered".into())
    );
    assert_eq!(asking.typed(), b"", "answers are no keys");
    asking.hmux.stop(&asking.source);
}

/// As on a Host or with a hook that predates the wait.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires isolated real Hmux; run scripts/qa/hmux-control-plane-smoke.mjs"]
async fn native_question_answers_without_a_waiting_hook_leave_the_key_as_before() {
    let asking = asking(&[]).await;
    assert_eq!(
        asking
            .answers(json!([{ "question": "Which database?", "labels": ["SQLite"] }]))
            .await,
        Err("agent_runtime_native_answer_unavailable".into())
    );
    assert_eq!(asking.typed(), b"");
    let pick = json!({ "question": "Which database?", "option": "SQLite" });
    assert_eq!(
        asking
            .sends("agent_runtime.native.answer_question", pick)
            .await,
        Ok(asking.receipt("written_to_pty"))
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while asking.typed().is_empty() {
        assert!(Instant::now() < deadline, "the key never arrived");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(asking.typed(), b"2");
    asking.hmux.stop(&asking.source);
}
