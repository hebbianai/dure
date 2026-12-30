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
