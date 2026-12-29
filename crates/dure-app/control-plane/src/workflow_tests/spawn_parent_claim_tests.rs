use super::child_result_delivery_tests::{
    PARENT_SESSION, PARENT_WORKSPACE, parent_message, report_child, spawn_child_linked_to,
};
use super::native_session_lookup_tests::{seed_agent, seed_native_owner};
use super::*;
use crate::child_result_delivery::{self, ChildParent, ChildResultDeliveries};
use dure_app::AgentSpawnParentV1;

const PROJECT: &str = "parent-claim-project";
const LEAD: &str = "lead-agent";
const LEAD_WORKSPACE: &str = "lead-workspace";

fn session(session_id: &str) -> Value {
    json!({ "sessionId": session_id, "workspaceId": LEAD_WORKSPACE })
}

/// Registers the project the previews start their Runs in. The repository
/// is returned so it outlives the previews.
async fn register_preview_project(state: &ServiceState) -> TempDir {
    let repository = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        PROJECT.into(),
        "Parent claim fixture".into(),
        repository
            .path()
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    repository
}

/// Previews a Run with these parent fields under `key`.
async fn preview(state: &ServiceState, key: &str, parent: Value) -> Result<Value, String> {
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let mut request = json!({
        "schemaVersion": 1,
        "idempotencyKey": key,
        "projectId": PROJECT,
        "providerId": "codex",
        "agentName": "worker",
        "interactionPreference": "native_cli",
        "worktree": { "kind": "project_root" },
        "promptDigest": null,
    });
    for (field, value) in parent.as_object().unwrap() {
        request[field] = value.clone();
    }
    preview_agent_spawn(state, &authority, &request)
        .await
        .map_err(|error| error.message)
}

/// The parent fields a previewed Run recorded.
async fn recorded(state: &ServiceState, key: &str, parent: Value) -> Value {
    let request = preview(state, key, parent).await.unwrap()["receipt"]["plan"]["request"].clone();
    json!({ "parent": request["parent"], "parentAgent": request["parentAgent"] })
}

fn parent_record(parent: Option<Value>, agent: Option<&str>) -> Value {
    json!({
        "parent": parent.unwrap_or(Value::Null),
        "parentAgent": agent.map_or(Value::Null, |agent_id| json!({ "agentId": agent_id })),
    })
}

/// Gives `agent` a runtime selection, as a Run or a managed launch does.
async fn select_runtime(state: &ServiceState, agent: &str, profile: AgentInteractionProfileV1) {
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: AgentIdV1::new(agent).unwrap(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            interaction_profile: profile,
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

/// Publishes the next binding of `agent`, as a rehost does once its
/// replacement runs.
async fn rehost(state: &ServiceState, agent: &str, session_id: &str) {
    let agent_id = AgentIdV1::new(agent).unwrap();
    let mut authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    authority.binding.session_id = session_id.into();
    authority.binding.binding_generation += 1;
    authority.binding.bound_at_ms += 1;
    authority.terminal_epoch = format!("terminal-{session_id}");
    authority.updated_at_ms += 1;
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&authority)
        .await
        .unwrap();
}

/// #1107: the app's Agent list still shows the lead on its launch Session
/// after a CLI rehost. A Run started right then records the lead's Agent and
/// the Session the backend's binding names, and a replay keeps that record.
#[tokio::test]
async fn a_claimed_agent_is_recorded_with_the_session_its_binding_names_after_a_rehost() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let _repository = register_preview_project(&state).await;
    seed_native_owner(&state, LEAD, "lead-launch", LEAD_WORKSPACE).await;
    select_runtime(&state, LEAD, AgentInteractionProfileV1::NativeCli).await;
    rehost(&state, LEAD, "lead-rehost-1").await;
    assert!(control_plane_capabilities().contains(&"agent_spawn.parent_claim.v1".to_string()));

    // The claim carries the Session the app still shows.
    let claim = json!({ "parentClaim": { "agentId": LEAD, "session": session("lead-launch") } });
    let expected = parent_record(Some(session("lead-rehost-1")), Some(LEAD));
    assert_eq!(
        recorded(&state, "after-rehost", claim.clone()).await,
        expected
    );

    // A replay returns the Run as recorded, after the lead moved on again.
    rehost(&state, LEAD, "lead-rehost-2").await;
    assert_eq!(recorded(&state, "after-rehost", claim).await, expected);
    // The same key can't record another parent.
    for other in [
        json!({ "parentClaim": { "agentId": "agent-other" } }),
        json!({ "parentClaim": { "session": session("lead-launch") } }),
        json!({ "parent": session("lead-launch") }),
    ] {
        assert_eq!(
            preview(&state, "after-rehost", other).await.unwrap_err(),
            "agent_spawn_idempotency_conflict"
        );
    }

    // An Agent alone is recorded with its current Session too.
    assert_eq!(
        recorded(
            &state,
            "agent-only",
            json!({ "parentClaim": { "agentId": LEAD } })
        )
        .await,
        parent_record(Some(session("lead-rehost-2")), Some(LEAD))
    );
}

#[tokio::test]
async fn a_background_start_keeps_the_agent_that_left_its_session() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let _repository = register_preview_project(&state).await;
    seed_native_owner(&state, LEAD, "previous", LEAD_WORKSPACE).await;
    rehost(&state, LEAD, "current").await;
    let claim = json!({"parentClaim":{"session":session("previous")}});
    assert_eq!(
        recorded(&state, "background", claim).await,
        parent_record(Some(session("previous")), Some(LEAD))
    );
}

#[tokio::test]
async fn a_local_start_prefers_the_current_agent_of_a_reused_session() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let _repository = register_preview_project(&state).await;
    seed_native_owner(&state, LEAD, "previous", LEAD_WORKSPACE).await;
    rehost(&state, LEAD, "current").await;
    seed_native_owner(&state, "second", "previous", LEAD_WORKSPACE).await;
    let claim = json!({"parentClaim":{"session":session("previous")}});
    assert_eq!(
        recorded(&state, "reused", claim).await,
        parent_record(Some(session("previous")), Some("second"))
    );
}

#[tokio::test]
async fn a_remote_start_can_name_the_one_agent_that_left_its_session() {
    use super::client_link_tests::link_request;

    let (_root, state, _, _) = fixture(Vec::new()).await;
    seed_native_owner(&state, LEAD, "previous", LEAD_WORKSPACE).await;
    rehost(&state, LEAD, "current").await;
    let identify = |session: Value| {
        link_request(
            &state,
            "client_link.client",
            json!({"schemaVersion":1,"agent":{"session":session}}),
        )
    };
    let client = identify(session("previous")).await.unwrap();
    assert_eq!(client["agentId"], LEAD);
    assert!(client["clientId"].is_string());
    let wrong = json!({"sessionId":"previous","workspaceId":"another"});
    assert_eq!(
        identify(wrong).await.unwrap_err().code,
        "client_link_agent_unknown"
    );
    seed_native_owner(&state, "second", "previous", LEAD_WORKSPACE).await;
    assert_eq!(
        identify(session("previous")).await.unwrap()["agentId"],
        "second"
    );
    rehost(&state, "second", "elsewhere").await;
    assert_eq!(
        identify(session("previous")).await.unwrap_err().code,
        "client_link_agent_unknown"
    );
}

/// A terminal pane names only the Session it runs in. The Run records that
/// Session and the one Agent bound to it, as a Message records its sender.
#[tokio::test]
async fn a_claimed_session_is_recorded_with_the_one_agent_bound_to_it() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let _repository = register_preview_project(&state).await;
    seed_native_owner(&state, LEAD, "lead-session", LEAD_WORKSPACE).await;

    assert_eq!(
        recorded(
            &state,
            "bound-session",
            json!({ "parentClaim": { "session": session("lead-session") } })
        )
        .await,
        parent_record(Some(session("lead-session")), Some(LEAD))
    );
    // A plain shell's Session has no Agent.
    assert_eq!(
        recorded(
            &state,
            "shell-session",
            json!({ "parentClaim": { "session": session("shell-session") } })
        )
        .await,
        parent_record(Some(session("shell-session")), None)
    );
}

/// The backend's runtime selection decides whether the Agent has a terminal
/// Session, and an Agent it has no record of is recorded as reported.
#[tokio::test]
async fn a_claimed_agent_without_a_terminal_binding_records_what_the_backend_knows() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let _repository = register_preview_project(&state).await;
    // A Chat agent that once ran in a terminal keeps that binding on record.
    seed_native_owner(&state, "chat-agent", "chat-old-terminal", LEAD_WORKSPACE).await;
    select_runtime(
        &state,
        "chat-agent",
        AgentInteractionProfileV1::StructuredProtocol,
    )
    .await;
    assert_eq!(
        recorded(
            &state,
            "chat",
            json!({ "parentClaim": { "agentId": "chat-agent", "session": session("chat-old-terminal") } })
        )
        .await,
        parent_record(None, Some("chat-agent"))
    );

    // A managed Agent the backend binds no Session to keeps the claimed one.
    seed_agent(&state, "unbound-agent").await;
    select_runtime(
        &state,
        "unbound-agent",
        AgentInteractionProfileV1::NativeCli,
    )
    .await;
    assert_eq!(
        recorded(
            &state,
            "unbound",
            json!({ "parentClaim": { "agentId": "unbound-agent", "session": session("app-session") } })
        )
        .await,
        parent_record(Some(session("app-session")), Some("unbound-agent"))
    );

    // An Agent only the app knows is recorded as an older client sends it.
    assert_eq!(
        recorded(
            &state,
            "app-only-terminal",
            json!({ "parentClaim": { "agentId": "app-only", "session": session("app-session") } })
        )
        .await,
        parent_record(Some(session("app-session")), None)
    );
    assert_eq!(
        recorded(
            &state,
            "app-only-chat",
            json!({ "parentClaim": { "agentId": "app-only" } })
        )
        .await,
        parent_record(None, Some("app-only"))
    );
}

#[tokio::test]
async fn a_parent_claim_is_the_only_parent_field_and_names_a_parent() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let _repository = register_preview_project(&state).await;
    for (key, body) in [
        ("empty", json!({ "parentClaim": {} })),
        (
            "bad-session",
            json!({ "parentClaim": { "session": { "sessionId": "a b", "workspaceId": "w" } } }),
        ),
        ("bad-agent", json!({ "parentClaim": { "agentId": "" } })),
        (
            "unknown-field",
            json!({ "parentClaim": { "agentId": LEAD, "lead": true } }),
        ),
        (
            "with-parent",
            json!({ "parentClaim": { "agentId": LEAD }, "parent": session("lead-session") }),
        ),
        (
            "with-agent",
            json!({ "parentClaim": { "agentId": LEAD }, "parentAgent": { "agentId": LEAD } }),
        ),
    ] {
        assert_eq!(
            preview(&state, key, body).await.unwrap_err(),
            "agent_spawn_request_invalid",
            "{key}"
        );
    }
}

/// A Run that records an Agent this backend doesn't manage beside the
/// Session the Agent runs in still tells that Session, as a Run that
/// recorded only the Session does.
#[tokio::test]
async fn an_unmanaged_parent_agent_hears_its_children_in_the_recorded_session() {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed]).await;
    let (context, _) = prepare_exact_session_run(&state).await;
    // The fixture's coordinator is bound to its terminal Session, with no
    // runtime selection: the app runs it, not this backend.
    let coordinator = AgentIdV1::new("coordinator-1").unwrap();
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentClaim": { "agentId": coordinator.as_str() } }),
    )
    .await;
    let parent_session = AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    };
    assert_eq!(child.plan.request.parent, Some(parent_session.clone()));
    assert_eq!(
        child
            .plan
            .request
            .parent_agent
            .as_ref()
            .map(|parent| &parent.agent_id),
        Some(&coordinator)
    );
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let id = child_result_delivery::interaction_id(
        &child.operation_id,
        &ChildParent::Agent {
            agent_id: coordinator,
            session: Some(parent_session),
        },
        &format!("turn_completed:{}:1", authority.terminal_epoch),
    );
    assert_eq!(
        parent_message(&state, &context, &id).await["common"]["title"],
        "fix-12 finished a turn"
    );
    let wakes = prompt_deliverer.requests();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].session.session_id, PARENT_SESSION);
}
