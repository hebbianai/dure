use super::child_result_delivery_tests::{chat_coordinator, manage_coordinator};
use super::native_session_lookup_tests::{seed_native_agent, seed_native_owner};
use super::*;

const OPERATION: &str = "agent_runtime.conversation.resolve.v1";

async fn resolve(state: &Arc<ServiceState>, provider: &str, conversation: &str) -> Value {
    resolve_in(state, provider, conversation, None).await
}

async fn resolve_in(
    state: &Arc<ServiceState>,
    provider: &str,
    conversation: &str,
    folder: Option<Value>,
) -> Value {
    let mut body = json!({
        "schemaVersion": 1,
        "providerId": provider,
        "providerConversationRef": conversation,
    });
    if let Some(folder) = folder {
        body["folder"] = folder;
    }
    let found = request_over_test_connection(Arc::clone(state), OPERATION, OPERATION, body).await;
    assert_eq!(found["kind"], BACKEND_RESPONSE_KIND, "{found}");
    found["result"].clone()
}

fn answer(agents: Value) -> Value {
    json!({ "schemaVersion": 1, "agents": agents, "complete": true })
}

#[tokio::test]
async fn a_conversation_names_every_agent_that_has_it_now() {
    let (_root, state, launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    assert!(control_plane_capabilities().contains(&OPERATION.to_string()));
    seed_native_owner(&state, "agent-a", "session-a", "workspace-a").await;
    let state = Arc::new(state);
    let a = json!({ "agentId": "agent-a", "session": null, "ended": false });
    assert_eq!(
        resolve(&state, "claude", "conversation-1").await,
        answer(json!([a]))
    );
    // The conversation is exactly one provider's and exactly that ID.
    for (provider, conversation) in [("codex", "conversation-1"), ("claude", "conversation-10")] {
        assert_eq!(
            resolve(&state, provider, conversation).await,
            answer(json!([]))
        );
    }
    // Two were started on it: the caller is told of both, and picks neither.
    seed_native_owner(&state, "agent-b", "session-b", "workspace-b").await;
    assert_eq!(
        resolve(&state, "claude", "conversation-1").await,
        answer(json!([a, { "agentId": "agent-b", "session": null, "ended": false }]))
    );
    // More than a caller can use are said to be more.
    for index in 0..8 {
        let name = format!("agent-c{index}");
        seed_native_owner(&state, &name, &format!("session-{name}"), &name).await;
    }
    let many = resolve(&state, "claude", "conversation-1").await;
    assert_eq!(many["agents"].as_array().unwrap().len(), 8);
    assert_eq!(many["complete"], false);
    assert!(launcher.requests().is_empty());
}

#[tokio::test]
async fn a_stopped_agent_still_has_its_conversation_and_a_removed_one_does_not() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let (chat, _) = chat_coordinator(&state).await;
    let conversation = "coordinator-conversation";
    let agent_id = chat.binding.agent_id.clone();
    let state = Arc::new(state);
    let found =
        |ended: bool| answer(json!([{ "agentId": agent_id, "session": null, "ended": ended }]));
    assert_eq!(resolve(&state, "codex", conversation).await, found(false));
    let close = chat.stop(&state).await;
    assert_eq!(resolve(&state, "codex", conversation).await, found(true));

    let intent = state
        .store
        .agent_runtime_close(&close)
        .await
        .unwrap()
        .unwrap()
        .intent;
    state
        .store
        .admit_agent_runtime_removal(
            &intent,
            &dure_app::AgentRuntimeRemovalPlanV1 {
                checkout: None,
                managed_roots: Vec::new(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        resolve(&state, "codex", conversation).await,
        answer(json!([]))
    );
}

/// A terminal Agent this backend runs whose conversation nobody recorded.
async fn seed_unrecorded(state: &ServiceState, agent: &str) {
    seed_native_agent(state, agent, &format!("session-{agent}"), agent, None).await;
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: AgentIdV1::new(agent).unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn an_agent_whose_conversation_nobody_recorded_is_named_where_it_worked() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    seed_native_owner(&state, "agent-known", "session-known", "workspace-known").await;
    seed_unrecorded(&state, "agent-unrecorded").await;
    let state = Arc::new(state);
    let ask = async |provider: &str, folder: &str| {
        resolve_in(
            &state,
            provider,
            "conversation-2",
            Some(json!({ "projectId": "lookup-project", "worktreePath": folder })),
        )
        .await
    };
    let unrecorded = |in_folder: bool| {
        json!({
            "agents": [{
                "agentId": "agent-unrecorded",
                "session": {
                    "sessionId": "session-agent-unrecorded",
                    "workspaceId": "agent-unrecorded",
                },
                "inFolder": in_folder,
            }],
            "complete": true,
        })
    };
    let here = ask("claude", "/work/lookup").await;
    assert_eq!(here["agents"], json!([]));
    assert_eq!(here["unrecorded"], unrecorded(true));
    assert_eq!(
        ask("claude", "/work/other").await["unrecorded"],
        unrecorded(false)
    );
    assert_eq!(
        ask("codex", "/work/lookup").await["unrecorded"],
        json!({ "agents": [], "complete": true })
    );
    // Without a folder the answer is the one asked for.
    assert!(
        resolve(&state, "claude", "conversation-2")
            .await
            .get("unrecorded")
            .is_none()
    );
}

/// The coordinator's recorded conversation.
async fn recorded(state: &ServiceState) -> Option<String> {
    state
        .store
        .agent_checkpoint_binding_authority(&AgentIdV1::new("coordinator-1").unwrap())
        .await
        .unwrap()
        .unwrap()
        .binding
        .provider_conversation_id
}

/// The coordinator's Host answers, naming this conversation.
fn host_names(state: &ServiceState, conversation: &str) {
    let session = existing_session_run_body()["session"].clone();
    let generation = json!({
        "session_id": session["sessionId"],
        "workspace_id": session["workspaceId"],
        "runner_principal": session["runnerPrincipal"],
        "runner_instance": session["runnerInstance"],
        "channel_epoch": session["channelEpoch"],
        "host_instance_id": session["hostInstanceId"],
        "terminal_epoch": session["terminalEpoch"],
        "provider_id": session["providerId"],
    });
    let mut identity = generation.clone();
    identity["conversation_id"] = json!(conversation);
    let mut descriptor = generation;
    for (field, value) in json!({
        "schema_version": 1,
        "session_class": "managed",
        "lifecycle": "ready",
        "health": "healthy",
        "output_seq": "4",
        "providerConversationIdentity": identity,
    })
    .as_object()
    .unwrap()
    {
        descriptor[field] = value.clone();
    }
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join("session-coordinator-session.json"),
        descriptor.to_string(),
    )
    .unwrap();
}

#[tokio::test]
async fn each_look_at_a_sessions_host_records_the_conversation_it_names() {
    let (_root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    assert_eq!(recorded(&state).await, None);
    invoke_orchestration(&state, "enroll", "run.create", existing_session_run_body()).await;
    assert_eq!(recorded(&state).await, None, "its Host named none yet");
    let look = |request_id: &'static str| {
        invoke_orchestration(
            &state,
            request_id,
            "dispatch.context.get.exact-session",
            json!({ "schemaVersion": 1, "session": existing_session_run_body()["session"] }),
        )
    };
    host_names(&state, "conversation-1");
    // An Agent another operation is changing is left for the next look, which
    // answers all the same.
    let changing = state
        .agent_operations
        .acquire(&AgentIdV1::new("coordinator-1").unwrap())
        .await;
    look("while-changing").await;
    assert_eq!(recorded(&state).await, None);
    drop(changing);
    look("first-named").await;
    assert_eq!(recorded(&state).await.as_deref(), Some("conversation-1"));
    // Claude's `/clear` goes on in another conversation.
    host_names(&state, "conversation-2");
    look("after-clear").await;
    assert_eq!(recorded(&state).await.as_deref(), Some("conversation-2"));
    // A stop that has not finished froze the conversation it read, and
    // compares the binding with it later. The look still answers.
    let coordinator = manage_coordinator(&state).await;
    let source = state
        .store
        .agent_runtime_selection(&coordinator)
        .await
        .unwrap()
        .unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&coordinator)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
            schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
            operation_id: OperationIdV1::new("unfinished-stop").unwrap(),
            idempotency_key: "unfinished-stop-key".into(),
            source,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
            stopped_transition: None,
            requested_at_ms: 10,
        })
        .await
        .unwrap();
    host_names(&state, "conversation-3");
    look("while-stopping").await;
    assert_eq!(recorded(&state).await.as_deref(), Some("conversation-2"));
}

#[tokio::test]
async fn a_record_an_agent_left_behind_names_nobody() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let (chat, _) = chat_coordinator(&state).await;
    // The terminal it ran in before it moved to Chat keeps its binding.
    let mut terminal = state
        .store
        .agent_checkpoint_binding_authority(&AgentIdV1::new("coordinator-1").unwrap())
        .await
        .unwrap()
        .unwrap();
    terminal.binding.agent_id = chat.binding.agent_id.clone();
    terminal.binding.session_id = "chat-coordinator-terminal".into();
    terminal.binding.provider_conversation_id = Some("left-behind".into());
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&terminal)
        .await
        .unwrap();
    let state = Arc::new(state);
    assert_eq!(
        resolve(&state, "codex", "left-behind").await,
        answer(json!([]))
    );
}

#[tokio::test]
async fn a_chat_agent_that_was_not_stopped_is_not_switched_only_if_ended() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let (chat, _) = chat_coordinator(&state).await;
    let selection = state
        .store
        .agent_runtime_selection(&chat.binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let refused = agent_runtime_transition_apply::apply(
        &state,
        "chat-only-if-ended",
        agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 {
            schema_version: 1,
            agent_id: chat.binding.agent_id.clone(),
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            expected_source_revision: Some(selection.revision),
            expected_operation_id: None,
            expected_journal_revision: None,
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            only_if_ended: true,
            share_conversations: false,
            target_execution_profile: None,
            target_launch_selection: None,
            target_provider_id: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(
        refused.code, "agent_runtime_source_not_ended",
        "{refused:?}"
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&chat.binding.agent_id)
            .await
            .unwrap()
            .unwrap(),
        selection
    );
}

#[tokio::test]
async fn a_request_that_is_not_exact_is_refused() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    let state = Arc::new(state);
    for body in [
        json!({ "schemaVersion": 2, "providerId": "claude", "providerConversationRef": "c-1" }),
        json!({ "schemaVersion": 1, "providerId": "claude", "providerConversationRef": "" }),
        json!({ "schemaVersion": 1, "providerId": "claude" }),
        json!({ "schemaVersion": 1, "providerId": "claude", "providerConversationRef": "c-1", "all": true }),
    ] {
        let refused =
            request_over_test_connection(Arc::clone(&state), OPERATION, OPERATION, body).await;
        assert_eq!(refused["kind"], BACKEND_ERROR_KIND, "{refused}");
        assert_eq!(
            refused["error"]["code"],
            "agent_runtime_conversation_resolve_request_invalid"
        );
    }
}
