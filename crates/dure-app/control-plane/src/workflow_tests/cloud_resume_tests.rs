use super::*;
use crate::agent_runtime_transition_apply::{apply, project_move};
use crate::timeline_bridge_test_support::newest_page;
use crate::workflow_tests::child_result_delivery_tests::{
    apply_registered_child, register_child_project,
};

const CODEX: &str = r#"#!/bin/sh
set -eu
if [ "$1" = --version ]; then echo codex-cli 0.179.0; exit; fi
trap '' INT
echo "$*" >> "$0.args"
echo "$CODEX_HOME" >> "$0.login"
cat >> "$0.input"
echo '{"type":"thread.started","thread_id":"889433a9-049b-4b5a-af2f-8a8be49e0a34"}'
echo '{"type":"turn.started"}'
if [ "$4" != resume ]; then
  while [ -d "$0.hold" ]; do sleep 0.05; done
fi
echo '{"type":"turn.completed"}'
"#;

#[tokio::test]
async fn codex_cloud_resumes_a_kept_agent_after_backend_replacement() {
    resume(false).await;
}

#[tokio::test]
async fn codex_cloud_fences_a_still_running_client_and_drains_the_chat_queue() {
    resume(true).await;
}

async fn resume(running: bool) {
    let (root, mut state, launcher, _) = backend().await;
    let _repo = register_child_project(&state).await;
    let mut service = install_codex_chat(&root, &mut state, CODEX);
    let dir = root.path();
    if running {
        fs::create_dir(dir.join("codex.hold")).unwrap();
    }
    register_legacy_test_credential(&root, &state).await;
    let account = state
        .credential_profiles
        .registered_reference(&ProviderIdV1::new("codex").unwrap(), "acc-test")
        .await
        .unwrap();
    let login = account.profile();
    let child = apply_registered_child(
        &state,
        json!({"worktree":{"kind":"cloud","environmentId":"ws~asenvcfg_saved"},
            "executionProfile":{"kind":"credential_reference","reference_id":login.reference_id,
                "credential_generation": login.credential_generation}, "interactionPreference":null}),
        Some("First"),
    ).await;
    let agent = &child.plan.agent_id;
    let original = service.binding_for_agent(agent).await.unwrap().unwrap();
    let session = &original.interaction_session_id;
    let request = json!({"schemaVersion":1,"agentId":agent,"expectedSourceRevision":1,
        "targetInteractionProfile":"structured_protocol"});
    if running {
        service
            .enqueue_turn(
                &dure_app::AgentStartTurnIntentV1 {
                    schema_version: 1,
                    interaction_session_id: session.clone(),
                    runtime: original.runtime.clone(),
                    turn_id: dure_app::AgentTurnIdV1::new("waiting").unwrap(),
                    client_message_id: dure_app::AgentClientMessageIdV1::new("waiting").unwrap(),
                    input: "Queued".into(),
                    requested_at_ms: now_ms().unwrap(),
                },
                None,
                dure_app::AgentQueuedInputRouteV1::Sent,
            )
            .await
            .unwrap();
    } else {
        eventually(async || newest_page(&service, &original).await.active_turn.is_none())
            .await
            .unwrap();
        for (key, change) in [
            (
                "login",
                json!({"targetExecutionProfile":{"kind":"provider_default"}}),
            ),
            (
                "provider",
                json!({"targetProviderId":"claude","targetExecutionProfile":{"kind":"provider_default"}}),
            ),
            ("terminal", json!({"targetInteractionProfile":"native_cli"})),
        ] {
            let mut body = request.clone();
            body.as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            let error = apply(&state, key, serde_json::from_value(body).unwrap())
                .await
                .unwrap_err();
            assert_eq!(error.code, "cloud_runtime_unsupported", "{key}");
        }
        let movement = json!({"schemaVersion":1,"agentId":agent,"projectId":"elsewhere","idempotencyKey":"move"});
        let error = project_move::preview(&state, serde_json::from_value(movement).unwrap())
            .await
            .unwrap_err();
        assert_eq!(error.code, "cloud_runtime_unsupported");
        assert!(state.agent_conversation_runtimes.resolve(&original).is_ok());
        assert!(
            state
                .store
                .active_agent_runtime_transition(agent)
                .await
                .unwrap()
                .is_none()
        );
    }
    agent_runtime_close_apply::apply(
        &state,
        "keep",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: agent.clone(),
        },
    )
    .await
    .unwrap();
    assert!(
        state
            .agent_conversation_runtimes
            .resolve(&original)
            .is_err()
    );
    if running {
        assert!(newest_page(&service, &original).await.active_turn.is_some());
    } else {
        state = reopen_goal_runtime_fixture(&state, &dir.join("domain.sqlite")).await;
        service = install_codex_chat(&root, &mut state, CODEX);
    }
    let body: crate::agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 =
        serde_json::from_value(request).unwrap();
    if !running {
        // Kept for another project meanwhile: the agent still goes on with its
        // own account. A project's set that leaves the account out refuses it.
        crate::project_accounts::keep_for(&state.home, "codex", "acc-test", "elsewhere");
        let project = child.plan.request.project_id.clone();
        dure_provider_profile::write_project_accounts(
            &state.home,
            &dure_app::ProjectAllowedAccountsRecordV1 {
                schema_version: 1,
                project_id: project.clone(),
                accounts: Vec::new(),
                updated_at_ms: 1,
            },
        )
        .unwrap();
        let error = apply(&state, "outside", body.clone()).await.unwrap_err();
        assert_eq!(error.code, dure_app::PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1);
        dure_provider_profile::clear_project_accounts(&state.home, &project).unwrap();
    }
    let receipt = apply(&state, "resume", body.clone()).await.unwrap();
    assert_eq!(apply(&state, "resume", body).await.unwrap(), receipt);
    let current = service.binding_for_agent(agent).await.unwrap().unwrap();
    assert_eq!(current.interaction_session_id, *session);
    assert_eq!(current.timeline_epoch, original.timeline_epoch);
    assert_eq!(current.execution_profile, original.execution_profile);
    assert_eq!(
        current.provider_conversation_ref,
        original.provider_conversation_ref
    );
    assert_ne!(current.runtime, original.runtime);
    assert!(state.agent_conversation_runtimes.resolve(&current).is_ok());
    let resumed = newest_page(&service, &current).await;
    assert!(resumed.active_turn.is_none());
    assert_eq!(
        crate::managed_structured_runtime::cloud::without_push_request(
            &fs::read_to_string(dir.join("codex.input")).unwrap()
        ),
        "First"
    );
    if running {
        let losses: Vec<_> = resumed
            .rows
            .iter()
            .filter_map(|row| row.item.codex_cloud_client_exit(&current.provider_id))
            .collect();
        assert_eq!(losses.len(), 1);
        assert!(
            !losses[0].followed,
            "nobody waits for a turn that was stopped"
        );
        assert!(losses[0].resumable && losses[0].reason.contains("may still be working"));
        assert_eq!(resumed.queued_inputs.inputs.len(), 1);
        fs::remove_dir(dir.join("codex.hold")).unwrap();
        crate::agent_conversation::continuation::advance(&state, agent, None)
            .await
            .unwrap();
    } else {
        let mut send = orchestration_backend_request(&state, "next", "", Value::Null);
        send.operation = "agent_conversation.deliver_input".into();
        send.expected.required_capabilities = vec!["agent_conversation.deliver_input.v1".into()];
        send.body = json!({"schemaVersion":1,"interactionSessionId":session,
            "turnId":"next","clientMessageId":"next","input":"Next","requestedAtMs":now_ms().unwrap()});
        assert_eq!(
            dispatch(&state, &send).await.unwrap()["delivery"],
            "started"
        );
    }
    eventually(async || newest_page(&service, &current).await.active_turn.is_none())
        .await
        .unwrap();
    assert!(
        newest_page(&service, &current)
            .await
            .queued_inputs
            .inputs
            .is_empty()
    );
    assert_eq!(
        crate::managed_structured_runtime::cloud::without_push_request(
            &fs::read_to_string(dir.join("codex.input")).unwrap()
        ),
        if running { "FirstQueued" } else { "FirstNext" }
    );
    assert_eq!(
        fs::read_to_string(dir.join("codex.args")).unwrap(),
        "exec --cloud --json --env ws~asenvcfg_saved -\nexec --cloud --json resume 889433a9-049b-4b5a-af2f-8a8be49e0a34 -\n"
    );
    assert_eq!(
        fs::read_to_string(dir.join("codex.login")).unwrap(),
        format!(
            "{}\n",
            dunce::canonicalize(dir)
                .unwrap()
                .join("accounts/codex-test")
                .display()
        )
        .repeat(2)
    );
    assert!(launcher.requests().is_empty());
}

mod codex_cloud_busy;

#[tokio::test]
async fn pr_review_a_cloud_agent_cannot_be_the_project_reader() {
    let (root, mut state, _, _) = backend().await;
    let _repo = register_child_project(&state).await;
    let _service = install_codex_chat(&root, &mut state, CODEX);
    let child = apply_registered_child(
        &state,
        json!({"agentName":"finch","worktree":{"kind":"cloud"},"interactionPreference":null}),
        Some("First"),
    )
    .await;
    let id = child.plan.agent_id;
    assert!(state.store.agent_runs_in_cloud(&id).await.unwrap());
    let mut wire = orchestration_backend_request(&state, "reader", "", Value::Null);
    wire.operation = "projects.reader".into();
    wire.expected.required_capabilities = vec![wire.operation.clone()];
    wire.body = json!({"schemaVersion":1,"projectId":"child-result-project","readerId":id});
    let response = crate::dispatch(&state, &wire).await.unwrap();
    assert_eq!(
        response["message"], "finch can't answer here. Choose a local reader on Linux or macOS.",
        "{response}"
    );
    assert!(
        state
            .store
            .project_reader("child-result-project")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn private_messages_are_refused_before_the_phone_or_work_can_keep_them() {
    use crate::workflow_tests::{
        phone_hub_chat_tests::{hosted, send_to},
        team_personal_tests as personal,
    };
    use dure_hub_protocol::agent_chat::{AgentChatActionState, AgentChatRefusal};
    let (root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let _repo = register_child_project(&state).await;
    let service = install_codex_chat(
        &root,
        &mut state,
        &CODEX.replace("$CODEX_HOME", "${CODEX_HOME:-}"),
    );
    let (state, phone) = hosted(state).await;
    let child = apply_registered_child(
        &state,
        json!({"agentName":"finch","worktree":{"kind":"cloud","environmentId":"ws~asenvcfg_saved"},"interactionPreference":null}),
        Some("First"),
    )
    .await;
    let agent = &child.plan.agent_id;
    let binding = service.binding_for_agent(agent).await.unwrap().unwrap();
    let text = "Write to madeupmarker@fictionalmail.dev";
    for press in ["a", "a"] {
        let result = send_to(&phone, agent.as_str(), press, text).await;
        assert_eq!(result.code, Some(AgentChatRefusal::Rejected));
        assert_eq!(result.private_kinds, Some(vec!["email".to_string()]));
        assert!(!format!("{result:?}").contains("madeupmarker"));
    }
    for id in ["agent-first", "agent-second"] {
        let body = json!({"schemaVersion":1,"interactionSessionId":binding.interaction_session_id,"turnId":id,"clientMessageId":id,"input":text,"requestedAtMs":now_ms().unwrap()});
        let failure = state
            .agent_conversations
            .dispatch(
                crate::agent_conversation_api::DELIVER_INPUT_OPERATION,
                &body,
            )
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(failure.code(), "cloud_task_private");
        assert!(!format!("{failure:?}").contains("madeupmarker"));
    }
    assert!(
        !serde_json::to_string(&newest_page(&service, &binding).await)
            .unwrap()
            .contains("madeupmarker")
    );
    assert_eq!(
        send_to(&phone, agent.as_str(), "b", text).await.state,
        AgentChatActionState::Done
    );
    let notes = personal::notes(&state).await;
    personal::add(&state, agent.as_str(), &notes).await;
    use crate::workflow_tests::team_personal_phone_tests::personal_request;
    use dure_hub_protocol::personal::{PersonalFailure, PersonalOutcome};
    let post = |id: &str| json!({"do":"post","conversation":notes,"body":"Use /Users/othermarker/app","clientId":id,"readThrough":0});
    for _ in 0..2 {
        let outcome = personal_request(&phone, post("post1")).await;
        assert_eq!(
            outcome,
            PersonalOutcome::Failed(PersonalFailure::InvalidRequest)
        );
    }
    let read = personal::query(&state, None, &personal::latest(&notes))
        .await
        .unwrap();
    assert!(!read.to_string().contains("othermarker"));
    assert!(matches!(
        personal_request(&phone, post("post2")).await,
        PersonalOutcome::Result(_)
    ));
    let read = personal::query(&state, None, &personal::latest(&notes))
        .await
        .unwrap();
    assert!(read.to_string().contains("othermarker"));
    // Its answer was lost: the phone repeats the press, also after a restart
    // forgot what was asked, and the kept post is not posted again.
    for restarted in [false, true] {
        if restarted {
            *state.work_presses.lock().unwrap() = Default::default();
        }
        assert!(matches!(
            personal_request(&phone, post("post2")).await,
            PersonalOutcome::Result(_)
        ));
        let again = personal::query(&state, None, &personal::latest(&notes))
            .await
            .unwrap();
        let count = |page: &Value| page.to_string().matches("othermarker").count();
        assert_eq!(count(&again), count(&read));
    }
}

#[tokio::test]
async fn automatic_turns_omit_repeated_details_but_keep_the_local_words() {
    let (root, mut state, _, _) = backend().await;
    let _repo = register_child_project(&state).await;
    let service = install_codex_chat(
        &root,
        &mut state,
        &CODEX.replace("$CODEX_HOME", "${CODEX_HOME:-}"),
    );
    let child=apply_registered_child(&state,json!({"agentName":"finch","worktree":{"kind":"cloud","environmentId":"ws~asenvcfg_saved"},"interactionPreference":null}),Some("First")).await;
    let binding = service
        .binding_for_agent(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    let wait = || async {
        eventually(async || newest_page(&service, &binding).await.active_turn.is_none())
            .await
            .unwrap()
    };
    wait().await;
    for id in [
        "result-one",
        "result-two",
        "schedule",
        "goal",
        "pull-request",
        "remote",
    ] {
        let intent = crate::agent_inbox::input_intent(
            &binding,
            id.to_owned(),
            format!("{id} /Users/fictionalmarker/src"),
        )
        .unwrap();
        state
            .agent_conversations
            .start_turn_intent(&intent, None)
            .await
            .unwrap();
        wait().await;
        let wire = fs::read_to_string(root.path().join("codex.input")).unwrap();
        assert!(!wire.contains("fictionalmarker"));
        assert!(wire.contains(&format!("{id} [home folder]/src")));
    }
    let page = newest_page(&service, &binding).await;
    assert!(
        serde_json::to_string(&page)
            .unwrap()
            .contains("fictionalmarker")
    );
    let omitted = state
        .store
        .cloud_omissions(binding.interaction_session_id.as_str())
        .await
        .unwrap();
    assert_eq!(omitted.len(), 6);
    assert!(omitted.iter().all(|(_, count)| *count == 1));

    use crate::agent_conversation_api::{DELIVER_INPUT_OPERATION, ReadForm};
    use dure_app::{
        AgentInputOriginV1::Person, AgentNoticeV1, AgentQueuedTurnStore as _, ProviderIdV1,
    };
    let handover = crate::agent_inbox::input_intent(
        &binding,
        "moved".into(),
        "Earlier: /Users/movedmarker/work".into(),
    )
    .unwrap();
    let moved = AgentNoticeV1::provider_move(
        ProviderIdV1::new("claude").unwrap(),
        ProviderIdV1::new("codex").unwrap(),
        None,
    );
    state
        .store
        .enqueue_agent_turn_from(&handover, None, Some(&moved))
        .await
        .unwrap();
    assert!(
        state
            .store
            .take_resting_handover(
                &binding.interaction_session_id,
                &binding.runtime,
                now_ms().unwrap()
            )
            .await
            .unwrap()
    );
    let send = async |id: &str, text: &str| {
        let body = json!({"schemaVersion":1,"interactionSessionId":binding.interaction_session_id,"turnId":id,"clientMessageId":id,"input":text,"requestedAtMs":now_ms().unwrap()});
        state
            .agent_conversations
            .dispatch_as(DELIVER_INPUT_OPERATION, &body, ReadForm::V7, Some(Person))
            .await
            .unwrap()
    };
    let words = "Now open /Users/chosenmarker/file";
    assert_eq!(
        send("ask", words).await.unwrap_err().code(),
        "cloud_task_private"
    );
    send("confirm", words).await.unwrap();
    wait().await;
    let wire = fs::read_to_string(root.path().join("codex.input")).unwrap();
    assert!(wire.contains("Earlier: [home folder]/work"));
    assert!(wire.contains(words));
    assert!(!wire.contains("movedmarker"));

    // A legacy personal input already in the queue has no check mark.
    let legacy = crate::agent_inbox::input_intent(
        &binding,
        "legacy".into(),
        "Keep /Users/legacymarker/file".into(),
    )
    .unwrap();
    service
        .enqueue_turn(
            &legacy,
            Some(Person),
            dure_app::AgentQueuedInputRouteV1::Sent,
        )
        .await
        .unwrap();
    crate::agent_conversation::continuation::advance(&state, &binding.agent_id, None)
        .await
        .unwrap();
    wait().await;
    let wire = fs::read_to_string(root.path().join("codex.input")).unwrap();
    assert!(wire.contains(&legacy.input));

    // What the project itself keeps private counts for later messages too.
    let project = &child.plan.request.project_id;
    let mut profile = dure_app::ProjectRedactionProfileV1::empty(project.clone(), 1);
    let rule = json!({"name":"client","kind":"literal","pattern":"Fictional Client","caseSensitive":false});
    profile
        .upsert_pattern(serde_json::from_value(rule).unwrap(), 1)
        .unwrap();
    dure_provider_profile::write_project_redaction(&state.home, &profile).unwrap();
    let automatic = async |id: &str| {
        let intent = crate::agent_inbox::input_intent(
            &binding,
            id.to_owned(),
            format!("{id} for fictional client"),
        )
        .unwrap();
        state
            .agent_conversations
            .start_turn_intent(&intent, None)
            .await
            .unwrap();
        wait().await;
        fs::read_to_string(root.path().join("codex.input")).unwrap()
    };
    let wire = automatic("named").await;
    assert!(wire.contains("named for [redacted:client]"));
    let words = "Write to Fictional Client";
    let refused = send("rule-ask", words).await.unwrap_err();
    assert_eq!(refused.code(), "cloud_task_private");
    assert!(!format!("{refused:?}").contains("Fictional"));
    send("rule-confirm", words).await.unwrap();
    wait().await;
    let wire = fs::read_to_string(root.path().join("codex.input")).unwrap();
    assert!(wire.contains(words));

    // Rules that can't be read let nothing past them.
    let file = dure_provider_profile::project_redaction_path(&state.home, project);
    fs::write(&file, "{").unwrap();
    assert_eq!(
        send("unread", "Go on").await.unwrap_err().code(),
        "project_redaction_unreadable"
    );
    let wire = automatic("unchecked").await;
    assert!(!wire.contains("unchecked for"));
    assert!(wire.contains("redaction rules can't be read"));
    dure_provider_profile::clear_project_redaction(&state.home, project).unwrap();

    let next = "Read /Users/sharedmarker/notes";
    assert_eq!(
        send("ask-next", next).await.unwrap_err().code(),
        "cloud_task_private"
    );
    send("allow-next", next).await.unwrap();
    wait().await;
    send("repeat", "Review /Users/sharedmarker/notes")
        .await
        .unwrap();
    wait().await;
    let key = "-----BEGIN PRIVATE KEY-----\nfictionalmarker\n-----END PRIVATE KEY-----";
    assert_eq!(
        send("key-first", key).await.unwrap_err().code(),
        "cloud_task_private"
    );
    send("key-second", key).await.unwrap();
    wait().await;
    assert_eq!(
        send("key-third", key).await.unwrap_err().code(),
        "cloud_task_private"
    );
}
