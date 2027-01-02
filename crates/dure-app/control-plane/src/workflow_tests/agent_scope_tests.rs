use super::*;
use crate::agent_scope;
use dure_app::{
    AGENT_SCOPE_CAPABILITY_V1, AgentGoalRecordV1, AgentGoalStatusV1, AgentScopePutRequestV1,
    AgentScopeQuoteInputV1, AgentScopeStore, AgentTimelineCursorV1, AgentTimelineEpochV1,
};

async fn scope_request(
    state: &ServiceState,
    operation: &str,
    body: Value,
    peer: Option<&agent_process::Peer>,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec![AGENT_SCOPE_CAPABILITY_V1.into()];
    wire.body = body;
    let authority = validate_request(&wire, state).map_err(BackendDispatchError::from)?;
    dispatch_authorized(state, authority, &wire, peer).await
}

async fn scope_via_orchestration(
    state: &ServiceState,
    method: &str,
    body: Value,
    peer: Option<&agent_process::Peer>,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, "orchestration.invoke", "", Value::Null);
    wire.operation = "orchestration.invoke".into();
    wire.expected.required_capabilities = vec![
        "orchestration.invoke".into(),
        AGENT_SCOPE_CAPABILITY_V1.into(),
    ];
    wire.body = json!({
        "apiVersion": "dure.orchestration/v1",
        "method": method,
        "body": body,
    });
    let authority = validate_request(&wire, state).map_err(BackendDispatchError::from)?;
    dispatch_authorized(state, authority, &wire, peer).await
}

fn error_code(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn owner_creates_updates_and_agents_read_current_and_historical_scope_cards() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let lead = "agent-lead-scope";
    let peer = "agent-peer-scope";

    // No scope card initially.
    let initial = scope_request(
        &state,
        agent_scope::GET_OPERATION,
        json!({ "schemaVersion": 1, "agentId": lead }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        initial,
        json!({ "schemaVersion": 1, "agentId": lead, "scope": null })
    );

    // Owner writes revision 1.
    let rev1 = scope_request(
        &state,
        agent_scope::PUT_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "expectedRevision": 0,
            "idempotencyKey": "scope-1",
            "objective": "Own area triage and coordination",
            "mayDecide": ["Split issues into slices"],
            "mustNotDo": ["Take feedback triage owned by peer"],
            "ownerQuotes": [{ "text": "Start with area triage only", "context": "kickoff" }],
            "changeNote": "Initial charter",
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(rev1["scope"]["revision"], 1);
    assert_eq!(
        rev1["scope"]["objective"],
        "Own area triage and coordination"
    );

    // Stale revision conflicts.
    let stale = scope_request(
        &state,
        agent_scope::PUT_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "expectedRevision": 0,
            "idempotencyKey": "scope-stale",
            "objective": "Stale",
        }),
        None,
    )
    .await;
    assert_eq!(error_code(stale), "agent_scope_conflict");

    // Owner updates scope to revision 2 (reassigned feedback triage).
    let rev2 = scope_request(
        &state,
        agent_scope::PUT_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "expectedRevision": 1,
            "idempotencyKey": "scope-2",
            "objective": "Own area triage and feedback triage",
            "mayDecide": ["Split issues into slices", "Accept reassigned feedback reports"],
            "mustNotDo": ["Merge changes outside this area"],
            "ownerQuotes": [
                { "text": "Start with area triage only", "context": "kickoff" },
                { "text": "Feedback triage moves to you now", "context": "owner update" },
            ],
            "changeNote": "Moved feedback triage here",
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(rev2["scope"]["revision"], 2);
    assert_eq!(
        rev2["scope"]["ownerQuotes"][0]["recordedAtMs"],
        rev1["scope"]["ownerQuotes"][0]["recordedAtMs"]
    );

    // The agent itself reads its own scope card via MCP without specifying agentId.
    let self_read = scope_via_orchestration(
        &state,
        agent_scope::GET_OPERATION,
        json!({ "schemaVersion": 1, "caller": { "agentId": lead } }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(self_read["receipt"]["agentId"], lead);
    assert_eq!(self_read["receipt"]["scope"]["revision"], 2);
    assert_eq!(
        self_read["receipt"]["scope"]["objective"],
        "Own area triage and feedback triage"
    );

    // A peer agent reads the lead's current scope card, rev 1, and full history via MCP.
    let peer_latest = scope_via_orchestration(
        &state,
        agent_scope::GET_OPERATION,
        json!({ "schemaVersion": 1, "agentId": lead, "caller": { "agentId": peer } }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(peer_latest["receipt"]["scope"]["revision"], 2);

    let peer_rev1 = scope_via_orchestration(
        &state,
        agent_scope::GET_OPERATION,
        json!({ "schemaVersion": 1, "agentId": lead, "revision": 1, "caller": { "agentId": peer } }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(peer_rev1["receipt"]["scope"]["revision"], 1);
    assert_eq!(
        peer_rev1["receipt"]["scope"]["objective"],
        "Own area triage and coordination"
    );

    let peer_history = scope_via_orchestration(
        &state,
        agent_scope::HISTORY_OPERATION,
        json!({ "schemaVersion": 1, "agentId": lead, "caller": { "agentId": peer }, "limit": 1 }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(peer_history["receipt"]["currentRevision"], 2);
    assert_eq!(
        peer_history["receipt"]["revisions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(peer_history["receipt"]["revisions"][0]["revision"], 2);
    assert_eq!(peer_history["receipt"]["hasMore"], true);
    assert_eq!(peer_history["receipt"]["nextBeforeRevision"], 2);

    let page2 = scope_via_orchestration(
        &state,
        agent_scope::HISTORY_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "beforeRevision": 2,
            "limit": 10,
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(page2["receipt"]["revisions"].as_array().unwrap().len(), 1);
    assert_eq!(page2["receipt"]["revisions"][0]["revision"], 1);
    assert_eq!(page2["receipt"]["hasMore"], false);
}

#[tokio::test]
async fn agents_cannot_edit_scope_cards_across_mcp_claims_remote_markers_or_process_ancestry() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let lead = "agent-lead-guard";

    let put_body = |key: &str| {
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "expectedRevision": 0,
            "idempotencyKey": key,
            "objective": "Unauthorized edit",
        })
    };

    // 1. MCP / orchestration.invoke route is always refused.
    assert_eq!(
        error_code(
            scope_via_orchestration(&state, agent_scope::PUT_OPERATION, put_body("mcp"), None)
                .await
        ),
        "agent_scope_owner_only"
    );

    // 2. Remote agent marker `by: "agent"` is refused.
    let mut remote_body = put_body("remote");
    remote_body["by"] = json!("agent");
    assert_eq!(
        error_code(scope_request(&state, agent_scope::PUT_OPERATION, remote_body, None).await),
        "agent_scope_owner_only"
    );

    // 3. Chat agent tool-shell claim `caller: { agentId }` is refused.
    let mut claim_body = put_body("claim");
    claim_body["caller"] = json!({ "agentId": lead });
    assert_eq!(
        error_code(scope_request(&state, agent_scope::PUT_OPERATION, claim_body, None).await),
        "agent_scope_owner_only"
    );

    // 4. Local OS process ancestry under a live managed agent session is refused even without caller/by.
    {
        let mut computer = state.phone_hub.secrets.test();
        computer.roots.insert(
            lead.into(),
            ProcessDescriptor {
                process_id: 20,
                start_marker: "start-20".into(),
            },
        );
        computer.parents = Some([(21, 20), (30, 1)].into());
    }
    let agent_peer = agent_process::Peer(ProcessDescriptor {
        process_id: 21,
        start_marker: "start-21".into(),
    });
    assert_eq!(
        error_code(
            scope_request(
                &state,
                agent_scope::PUT_OPERATION,
                put_body("env-stripped-agent"),
                Some(&agent_peer),
            )
            .await
        ),
        "agent_scope_owner_only"
    );

    // 5. Person outside any managed agent session (pid 30 -> init 1) succeeds.
    let person_peer = agent_process::Peer(ProcessDescriptor {
        process_id: 30,
        start_marker: "start-30".into(),
    });
    let saved = scope_request(
        &state,
        agent_scope::PUT_OPERATION,
        put_body("owner-ok"),
        Some(&person_peer),
    )
    .await
    .unwrap();
    assert_eq!(saved["scope"]["revision"], 1);
}

#[tokio::test]
async fn omitted_agent_id_without_agent_caller_is_refused_with_invalid_request() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let res = scope_request(
        &state,
        agent_scope::GET_OPERATION,
        json!({ "schemaVersion": 1 }),
        None,
    )
    .await;
    assert_eq!(error_code(res), "agent_scope_request_invalid");
}

#[tokio::test]
async fn chat_goal_continuation_includes_authoritative_scope_card_when_present() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let agent_id = AgentIdV1::new("agent-chat-scope").unwrap();
    let goal = AgentGoalRecordV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        revision: 2,
        objective: "Old objective sentence".into(),
        status: AgentGoalStatusV1::Active,
        detail: None,
        activation_cursor: AgentTimelineCursorV1 {
            epoch: AgentTimelineEpochV1::new("epoch-1").unwrap(),
            sequence: 1,
        },
        created_at_ms: 100,
        updated_at_ms: 100,
    };

    // Without a scope card, continuation prompt omits the scope block.
    let plain = crate::structured_provider_runtime::goal::continuation_input(&goal, None);
    assert!(!plain.contains("Authoritative scope card"));

    // With a scope card saved, continuation prompt carries its latest revision and rules.
    let scope = state
        .store
        .put_agent_scope(
            &AgentScopePutRequestV1 {
                schema_version: 1,
                agent_id: agent_id.clone(),
                expected_revision: 0,
                idempotency_key: "chat-scope-1".into(),
                objective: "Updated objective including reassigned triage".into(),
                may_decide: vec!["Approve agent UI fixtures".into()],
                must_not_do: vec!["Edit mobile code".into()],
                owner_quotes: vec![AgentScopeQuoteInputV1 {
                    text: "You now own feedback triage too".into(),
                    context: Some("owner chat".into()),
                    recorded_at_ms: None,
                }],
                change_note: Some("Expanded scope".into()),
            },
            500,
        )
        .await
        .unwrap();

    let with_scope =
        crate::structured_provider_runtime::goal::continuation_input(&goal, Some(&scope));
    assert!(with_scope.contains("Authoritative scope card (revision 1):"));
    assert!(with_scope.contains("Updated objective including reassigned triage"));
    assert!(with_scope.contains("Approve agent UI fixtures"));
    assert!(with_scope.contains("Edit mobile code"));
    assert!(with_scope.contains("\"You now own feedback triage too\" (owner chat)"));
}
