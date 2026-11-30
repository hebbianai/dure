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

/// Issue #1054: the Run registry answers each Agent's recorded Run parent in
/// the shape a client records it. A parent Session names the Agent the store
/// recorded on it — here a lead that is itself a Run, through its planned
/// launch Session — and an Agent parent is its own lead.
#[tokio::test]
async fn run_parents_name_the_lead_the_store_recorded_on_the_parent_session() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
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
    let lead = preview("lead", Value::Null).await;
    let session = json!({
        "sessionId": lead["launch"]["sessionId"],
        "workspaceId": lead["workspaceId"],
    });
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
            lead["agentId"],
            orphan["agentId"],
            "agent-without-a-run",
            worker["agentId"],
        ],
    });
    let read = dispatch(&state, &wire).await.unwrap();
    let mut lead_parent = session.clone();
    lead_parent["leadAgentId"] = lead["agentId"].clone();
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
        })
    );

    wire.body = json!({ "schemaVersion": 1, "agentIds": [] });
    assert!(dispatch(&state, &wire).await.is_err());
}
