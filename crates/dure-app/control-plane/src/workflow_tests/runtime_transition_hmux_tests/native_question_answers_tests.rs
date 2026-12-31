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

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires isolated real Hmux; run scripts/qa/hmux-control-plane-smoke.mjs"]
async fn native_question_answers_resume_choice() {
    use crate::resume_choice::{ANSWER, CAPABILITY, GET, Reader, remember};
    use hmux_client::ResumeChoice::{Full, Summary};

    for saved in [None, Some(Full), Some(Summary)] {
        let (root, mut state, _, _) = fixture(Vec::new()).await;
        write_fixture_executable(
            root.path().join("claude-fixture"),
            format!(
                r#"#!/bin/sh
stty raw -echo
typed='{}'/"$2"
while [ ! -e "$typed.open" ]; do sleep 0.02; done
printf '\033[2J\033[H  ❯ 1. Resume from summary (instant, recommended)\r\n'
printf "    2. Resume full session as-is\r\n    3. Don't ask again\r\n\r\n"
printf '  enter to confirm · esc to cancel\033]7501;state=blocked:app=claude-code\007'
dd bs=1 count=1 2>/dev/null > "$typed"
while [ ! -e "$typed.done" ]; do sleep 0.02; done
printf '\033[2J\033[H\033]7501;state=idle:app=claude-code\007RESUMED'
exec cat >> "$typed"
"#,
                root.path().display()
            ),
        );
        let hmux = RealHmux::install(root, &mut state);
        make_fixture_mutation_authority(&mut state);
        let state = Arc::new(state);
        if saved == Some(Full) {
            remember(&state, Full).unwrap();
        }
        let launch = async |conversation: &str| {
            let typed = hmux.root.join(conversation);
            let id = AgentIdV1::new(format!("agent-{conversation}")).unwrap();
            let source =
                launch_provider(&state, &hmux, conversation, "claude", Some(conversation)).await;
            bind_source_conversation(&state, &id, &source, Some(conversation)).await;
            state_reporter::report_conversation(
                &hmux,
                &source,
                hmux_client::AgentRuntimeActivity::Waiting,
                hmux_client::AgentRuntimeAttention::None,
                false,
                Some(conversation),
            );
            fs::write(typed.with_extension("open"), "").unwrap();
            state_reporter::await_agent_state(&hmux, &source, |state| {
                state.input_reason == Some(hmux_session_protocol::AgentInputReason::ResumeChoice)
            });
            (id, source, typed)
        };
        let (id, source, typed) = launch(CONVERSATION).await;
        let other = if saved == Some(Summary) {
            Some(launch(CONTINUED).await)
        } else {
            None
        };

        let mut pass = crate::host_pass::HostPass::default();
        let mut reader = Reader::new(&state);
        let mut read = async || {
            pass.read(
                &state,
                &mut [&mut crate::host_pass::ProviderConversations, &mut reader],
            )
            .await
            .unwrap();
        };
        read().await;
        if let Some((_, _, second)) = &other {
            // Both agents are waiting when the person changes Settings.
            assert!(fs::read(second).unwrap_or_default().is_empty());
            assert!(fs::read(&typed).unwrap_or_default().is_empty());
            remember(&state, Summary).unwrap();
        }
        read().await;
        if saved.is_none() {
            assert!(fs::read(&typed).unwrap_or_default().is_empty());
            state.storage_inspection.set_test_allow_desktop_caller(true);
            state
                .storage_inspection
                .set_test_signed_desktop_caller(true);
            let send = async |op: &str, body| {
                request_over_test_connection(state.clone(), op, CAPABILITY, body).await
            };
            let choice =
                async || send(GET, json!({"schemaVersion":1})).await["result"]["choice"].clone();
            let mut answer = json!({
                "schemaVersion": 1, "agentId": id, "expectedSelectionRevision": 1,
                "expectedTerminalEpoch": source.terminal_epoch, "attentionId": "stale",
                "question": "Resume this long conversation?", "option": "Always resume full session as-is"
            });
            assert!(send(ANSWER, answer.clone()).await["error"].is_object());
            assert_eq!(choice().await, "ask");
            answer["attentionId"] = json!(runtime(&hmux, &source).attention_id.unwrap());
            let result = send(ANSWER, answer).await;
            assert_eq!(
                result["result"]["receipt"]["state"], "written_to_pty",
                "{result}"
            );
            assert_eq!(choice().await, "full");
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        for (id, source, typed) in std::iter::once((id, source, typed)).chain(other) {
            let notice = || state.resume_choices.notice(&id, &source.terminal_epoch);
            while fs::read(&typed).unwrap_or_default().is_empty() {
                assert!(Instant::now() < deadline, "missing answer for {saved:?}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert_eq!(notice(), None, "the answer has not closed the menu yet");
            fs::write(typed.with_extension("done"), "").unwrap();
            if saved.is_some() {
                while notice() != saved {
                    assert!(Instant::now() < deadline, "missing receipt for {saved:?}");
                    read().await;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                state_reporter::report(
                    &hmux,
                    &source,
                    hmux_client::AgentRuntimeActivity::Working,
                    hmux_client::AgentRuntimeAttention::None,
                    false,
                );
                while notice().is_some() {
                    assert!(Instant::now() < deadline, "receipt survived a new turn");
                    read().await;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                state_reporter::report(
                    &hmux,
                    &source,
                    hmux_client::AgentRuntimeActivity::Waiting,
                    hmux_client::AgentRuntimeAttention::None,
                    true,
                );
                read().await;
                assert_eq!(notice(), None, "receipt returned after the turn ended");
            }
            assert_eq!(
                fs::read(&typed).unwrap(),
                if saved == Some(Summary) { b"\r" } else { b"2" }
            );
            hmux.stop(&source);
        }
    }
}
