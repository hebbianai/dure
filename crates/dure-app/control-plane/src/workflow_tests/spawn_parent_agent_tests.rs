use super::*;

/// A Chat agent has no terminal Session, so a Run it starts records the Agent
/// itself. The link crosses the public preview wire, is listed with the Run,
/// and the listing's capability is advertised.
#[tokio::test]
async fn parent_agent_crosses_the_preview_wire_and_is_listed_with_the_run() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let repository = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        "parent-agent-project".into(),
        "Parent agent fixture".into(),
        repository
            .path()
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let preview = preview_agent_spawn(
        &state,
        &authority,
        &json!({
            "schemaVersion": 1,
            "idempotencyKey": "parent-agent-child",
            "projectId": "parent-agent-project",
            "providerId": "codex",
            "agentName": "child",
            "interactionPreference": "native_cli",
            "worktree": { "kind": "project_root" },
            "promptDigest": null,
            "parentAgent": { "agentId": "agent-coordinator" },
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        preview["receipt"]["plan"]["request"]["parentAgent"],
        json!({ "agentId": "agent-coordinator" })
    );

    let mut wire = orchestration_backend_request(&state, "parent-agent-list", "", Value::Null);
    wire.operation = "agent_spawn.list".into();
    wire.expected.required_capabilities = vec![
        "agent_spawn.list".into(),
        "agent_spawn.parent_agent.v1".into(),
    ];
    wire.body = json!({ "schemaVersion": 1, "after": null, "selector": null });
    let listed = dispatch(&state, &wire).await.unwrap();
    assert_eq!(
        listed["runs"][0]["parentAgent"],
        json!({ "agentId": "agent-coordinator" })
    );
    assert!(listed["runs"][0].get("parent").is_none());
}

/// A lead bound to `session-lead` in `workspace-lead`, as the store records
/// any Agent whose runtime it bound.
async fn bind_lead(state: &ServiceState) -> AgentIdV1 {
    use dure_app::DomainStore as _;
    let agent_id = AgentIdV1::new("agent-lead").unwrap();
    let workspace_id = WorkspaceIdV1::new("workspace-lead").unwrap();
    let project_id = ProjectIdV1::new("project-lead").unwrap();
    state
        .store
        .upsert_project(&dure_app::ProjectRecordV1 {
            project_id: project_id.clone(),
            root_path: "/workspace/lead".into(),
            display_name: "Lead".into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_workspace(&dure_app::WorkspaceRecordV1 {
            workspace_id: workspace_id.clone(),
            project_id,
            root_path: "/workspace/lead".into(),
            base_commit_sha: None,
            created_at_ms: 20,
            updated_at_ms: 20,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_agent(&dure_app::AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id,
            provider_id: ProviderIdV1::new("provider.codex").unwrap(),
            display_name: "Lead".into(),
            created_at_ms: 30,
            updated_at_ms: 30,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&dure_app::AgentCheckpointBindingAuthorityV1 {
            schema_version: dure_app::AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: dure_app::SessionBindingRecordV1 {
                agent_id: agent_id.clone(),
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: "session-lead".into(),
                provider_conversation_id: None,
                credential_reference_id: None,
                binding_generation: 1,
                bound_at_ms: 40,
            },
            runtime_workspace_id: "workspace-lead".into(),
            runner_principal: "runner-principal".into(),
            runner_instance: "runner-instance".into(),
            channel_epoch: "1".into(),
            host_instance_id: "host-lead".into(),
            terminal_epoch: "terminal-lead".into(),
            updated_at_ms: 40,
        })
        .await
        .unwrap();
    agent_id
}

/// Issue #1054: the Run registry answers each Agent's recorded Run parent in
/// the shape a client records it. A parent Session names the Agent the store
/// recorded on it, and an Agent parent is its own lead. A Run record that
/// can't be read is listed apart, and the others still answer.
#[tokio::test]
async fn run_parents_name_the_lead_the_store_recorded_on_the_parent_session() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let lead = bind_lead(&state).await;
    let repository = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        "run-parents-project".into(),
        "Run parents fixture".into(),
        repository
            .path()
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let preview = |key: &str, parent: Value| {
        let mut body = json!({
            "schemaVersion": 1,
            "idempotencyKey": key,
            "projectId": "run-parents-project",
            "providerId": "codex",
            "agentName": key,
            "interactionPreference": "native_cli",
            "worktree": { "kind": "project_root" },
            "promptDigest": null,
        });
        if let Value::Object(parent) = parent {
            body.as_object_mut().unwrap().extend(parent);
        }
        let state = &state;
        let authority = &authority;
        async move {
            preview_agent_spawn(state, authority, &body).await.unwrap()["receipt"]["plan"].clone()
        }
    };
    let session = json!({ "sessionId": "session-lead", "workspaceId": "workspace-lead" });
    let worker = preview("worker", json!({ "parent": session })).await;
    let chat_worker = preview(
        "chat-worker",
        json!({ "parentAgent": { "agentId": "agent-coordinator" } }),
    )
    .await;
    let orphan = preview(
        "orphan",
        json!({ "parent": { "sessionId": "gone-session", "workspaceId": "gone-workspace" } }),
    )
    .await;

    let mut wire = orchestration_backend_request(&state, "run-parents", "", Value::Null);
    wire.operation = "agent_spawn.parents".into();
    wire.expected.required_capabilities = vec!["agent_spawn.parents.v1".into()];
    wire.body = json!({
        "schemaVersion": 1,
        "agentIds": [
            worker["agentId"],
            chat_worker["agentId"],
            lead.as_str(),
            orphan["agentId"],
            "agent-without-a-run",
            worker["agentId"],
        ],
    });
    let read = dispatch(&state, &wire).await.unwrap();
    let mut lead_parent = session.clone();
    lead_parent["leadAgentId"] = json!(lead);
    assert_eq!(
        read,
        json!({
            "schemaVersion": 1,
            "runParents": [
                { "agentId": worker["agentId"], "runParent": lead_parent },
                {
                    "agentId": chat_worker["agentId"],
                    "runParent": { "agentId": "agent-coordinator" },
                },
                {
                    "agentId": orphan["agentId"],
                    "runParent": { "sessionId": "gone-session", "workspaceId": "gone-workspace" },
                },
            ],
            "unread": [],
        })
    );

    // One Run record that no longer reads back is listed apart.
    let fault_pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE agent_spawn_events SET body_json = '{}' WHERE agent_id = ?1")
        .bind(orphan["agentId"].as_str().unwrap())
        .execute(&fault_pool)
        .await
        .unwrap();
    fault_pool.close().await;
    let read = dispatch(&state, &wire).await.unwrap();
    assert_eq!(read["runParents"].as_array().unwrap().len(), 2);
    assert_eq!(read["runParents"][0]["runParent"], lead_parent);
    assert_eq!(read["unread"], json!([orphan["agentId"]]));

    wire.body = json!({ "schemaVersion": 1, "agentIds": [] });
    assert!(dispatch(&state, &wire).await.is_err());
}
