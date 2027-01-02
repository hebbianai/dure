use super::*;
use crate::agent_scope;
use dure_app::{
    AGENT_SCOPE_CAPABILITY_V1, AgentClientMessageIdV1, AgentGoalPutRequestV1, AgentGoalRecordV1,
    AgentGoalStatusV1, AgentGoalStore, AgentGoalTurnRequestV1, AgentGoalWriter,
    AgentProviderRuntimeFenceV1, AgentScopePutRequestV1, AgentScopeQuoteInputV1, AgentScopeStore,
    AgentStartTurnIntentV1, AgentTimelineCursorV1, AgentTimelineEpochV1, AgentTurnIdV1,
};

fn configure_test_peers(state: &ServiceState, agent_roots: &[(&str, u32)], parents: &[(u32, u32)]) {
    let mut computer = state.phone_hub.secrets.test();
    computer.roots.clear();
    for (agent, pid) in agent_roots {
        computer.roots.insert(
            (*agent).into(),
            ProcessDescriptor {
                process_id: *pid,
                start_marker: format!("start-{pid}"),
            },
        );
    }
    computer.parents = Some(parents.iter().copied().collect());
}

fn peer(pid: u32) -> agent_process::Peer {
    agent_process::Peer(ProcessDescriptor {
        process_id: pid,
        start_marker: format!("start-{pid}"),
    })
}

async fn scope_request(
    state: &ServiceState,
    operation: &str,
    body: Value,
    caller_peer: Option<&agent_process::Peer>,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec![AGENT_SCOPE_CAPABILITY_V1.into()];
    wire.body = body;
    let authority = validate_request(&wire, state).map_err(BackendDispatchError::from)?;
    dispatch_authorized(state, authority, &wire, caller_peer).await
}

async fn scope_via_orchestration(
    state: &ServiceState,
    method: &str,
    body: Value,
    caller_peer: Option<&agent_process::Peer>,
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
    dispatch_authorized(state, authority, &wire, caller_peer).await
}

fn error_code(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
#[cfg_attr(windows, ignore = "scope cards aren't offered yet (#1954)")]
async fn owner_creates_updates_and_agents_read_current_and_historical_scope_cards() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    configure_test_peers(&state, &[], &[(30, 1)]);
    let owner = peer(30);
    let lead = "agent-lead-scope";
    let peer_agent = "agent-peer-scope";

    // No scope card initially.
    let initial = scope_request(
        &state,
        agent_scope::GET_OPERATION,
        json!({ "schemaVersion": 1, "agentId": lead }),
        Some(&owner),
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
        Some(&owner),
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
        Some(&owner),
    )
    .await;
    assert_eq!(error_code(stale), "request_conflict");

    // Reusing an idempotency key with a different payload conflicts.
    let reused_key = scope_request(
        &state,
        agent_scope::PUT_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "expectedRevision": 0,
            "idempotencyKey": "scope-1",
            "objective": "Different payload",
        }),
        Some(&owner),
    )
    .await;
    assert_eq!(error_code(reused_key), "idempotency_conflict");

    // Validation error names the offending field.
    let blank = scope_request(
        &state,
        agent_scope::PUT_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "expectedRevision": 1,
            "idempotencyKey": "scope-blank",
            "objective": "   ",
        }),
        Some(&owner),
    )
    .await;
    let blank_body = backend_error_body(blank.unwrap_err());
    assert_eq!(blank_body["code"], "backend_request_invalid");
    assert!(
        blank_body["message"]
            .as_str()
            .unwrap_or("")
            .contains("objective:")
    );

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
        Some(&owner),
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
        json!({ "schemaVersion": 1, "agentId": lead, "caller": { "agentId": peer_agent } }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(peer_latest["receipt"]["scope"]["revision"], 2);

    let peer_rev1 = scope_via_orchestration(
        &state,
        agent_scope::GET_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "revision": 1,
            "caller": { "agentId": peer_agent },
        }),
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
        json!({ "schemaVersion": 1, "agentId": lead, "caller": { "agentId": peer_agent }, "limit": 1 }),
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
#[cfg_attr(windows, ignore = "scope cards aren't offered yet (#1954)")]
async fn agents_cannot_edit_scope_cards_across_mcp_claims_remote_markers_or_process_ancestry() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let lead = "agent-lead-guard";
    configure_test_peers(&state, &[(lead, 20)], &[(21, 20), (30, 1)]);
    let agent_peer = peer(21);
    let person_peer = peer(30);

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
            scope_via_orchestration(
                &state,
                agent_scope::PUT_OPERATION,
                put_body("mcp"),
                Some(&person_peer),
            )
            .await
        ),
        "agent_scope_owner_only"
    );

    // 2. Remote agent marker `by: "agent"` is refused.
    let mut remote_body = put_body("remote");
    remote_body["by"] = json!("agent");
    assert_eq!(
        error_code(
            scope_request(
                &state,
                agent_scope::PUT_OPERATION,
                remote_body,
                Some(&person_peer)
            )
            .await
        ),
        "agent_scope_owner_only"
    );

    // 3. Chat agent tool-shell claim `caller: { agentId }` is refused.
    let mut claim_body = put_body("claim");
    claim_body["caller"] = json!({ "agentId": lead });
    assert_eq!(
        error_code(
            scope_request(
                &state,
                agent_scope::PUT_OPERATION,
                claim_body,
                Some(&person_peer)
            )
            .await
        ),
        "agent_scope_owner_only"
    );

    // 4. Local OS process ancestry under a live managed agent session is refused even without caller/by.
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

    // 5. Missing peer fails closed everywhere so persistent connections and
    //    platforms without peer identity cannot bypass OS checks.
    assert_eq!(
        error_code(
            scope_request(
                &state,
                agent_scope::PUT_OPERATION,
                put_body("no-peer"),
                None
            )
            .await
        ),
        "agent_scope_owner_only"
    );

    // 6. SSH gateway requests are refused even with no `by` and no `caller` claim.
    assert_eq!(
        error_code(
            agent_scope::invoke(
                &state,
                agent_scope::PUT_OPERATION,
                &put_body("ssh-gateway-peer"),
                dure_app::AgentScopeWriterV1::Person,
                Some(&person_peer),
                true,
            )
            .await
        ),
        "agent_scope_owner_only"
    );

    // 7. Person outside any managed agent session (pid 30 -> init 1) succeeds.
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

#[cfg(unix)]
#[tokio::test]
async fn real_unix_socket_passes_peer_and_refuses_persistent_bypass_on_scope_put() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let lead = "agent-socket-scope";

    // Single-request real socket connection from this test process (not inside
    // any live Hmux agent session) succeeds because handle_connection forwards peer.
    let ok = request_over_test_connection(
        Arc::clone(&state),
        agent_scope::PUT_OPERATION,
        AGENT_SCOPE_CAPABILITY_V1,
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "expectedRevision": 0,
            "idempotencyKey": "socket-1",
            "objective": "Socket verified scope",
        }),
    )
    .await;
    assert_eq!(ok["result"]["scope"]["revision"], 1, "{ok}");

    // A persistent connection drops `peer` (`alone == false`), so agent_scope.put
    // must fail closed with agent_scope_owner_only instead of bypassing OS checks.
    let mut persistent = test_request(
        &state,
        agent_scope::PUT_OPERATION,
        &[AGENT_SCOPE_CAPABILITY_V1, PERSISTENT_CONNECTION_CAPABILITY],
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "expectedRevision": 1,
            "idempotencyKey": "socket-persistent",
            "objective": "Bypass attempt",
        }),
    );
    persistent["connection"] = json!({ "mode": PERSISTENT_CONNECTION_MODE });
    let refused: Value = serde_json::from_slice(
        &exchange_over_test_connection(Arc::clone(&state), &persistent).await,
    )
    .unwrap();
    assert_eq!(
        refused["error"]["code"], "agent_scope_owner_only",
        "{refused}"
    );

    // An SSH gateway request (no `by` and no `caller`) is refused on the wire.
    let gateway = test_request(
        &state,
        agent_scope::PUT_OPERATION,
        &[AGENT_SCOPE_CAPABILITY_V1, "backend.transport.ssh_gateway"],
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "expectedRevision": 1,
            "idempotencyKey": "socket-ssh-gateway",
            "objective": "Remote SSH edit",
        }),
    );
    let refused_gateway: Value =
        serde_json::from_slice(&exchange_over_test_connection(Arc::clone(&state), &gateway).await)
            .unwrap();
    assert_eq!(
        refused_gateway["error"]["code"], "agent_scope_owner_only",
        "{refused_gateway}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn large_scope_history_pages_fit_under_cli_256kib_wire_limit() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let lead = "agent-large-wire-scope";

    for rev in 0..3_u64 {
        let saved = request_over_test_connection(
            Arc::clone(&state),
            agent_scope::PUT_OPERATION,
            AGENT_SCOPE_CAPABILITY_V1,
            json!({
                "schemaVersion": 1,
                "agentId": lead,
                "expectedRevision": rev,
                "idempotencyKey": format!("wire-big-{rev}"),
                "objective": format!("rev {rev} {}", "a".repeat(10_000)),
                "mayDecide": vec!["b".repeat(1_500); 16],
                "mustNotDo": vec!["c".repeat(1_500); 16],
                "ownerQuotes": vec![json!({ "text": "d".repeat(3_200), "context": "owner note" }); 15],
            }),
        )
        .await;
        assert_eq!(saved["result"]["scope"]["revision"], rev + 1, "{saved}");
    }

    let mut seen = Vec::new();
    let mut before: Option<u64> = None;
    loop {
        let mut body = json!({ "schemaVersion": 1, "agentId": lead, "limit": 50 });
        if let Some(cursor) = before {
            body["beforeRevision"] = json!(cursor);
        }
        let req = test_request(
            &state,
            agent_scope::HISTORY_OPERATION,
            &[AGENT_SCOPE_CAPABILITY_V1],
            body,
        );
        let raw = exchange_over_test_connection(Arc::clone(&state), &req).await;
        assert!(
            raw.len() <= 256 * 1024,
            "history wire response exceeded 256 KiB CLI limit: {} bytes",
            raw.len()
        );
        let response: Value = serde_json::from_slice(&raw).unwrap();
        let result = &response["result"];
        for card in result["revisions"].as_array().unwrap() {
            seen.push(card["revision"].as_u64().unwrap());
        }
        if !result["hasMore"].as_bool().unwrap() {
            break;
        }
        before = Some(result["nextBeforeRevision"].as_u64().unwrap());
    }
    assert_eq!(seen, vec![3, 2, 1]);
}

#[cfg(unix)]
fn publish_catalog_session(
    discovery_root: &std::path::Path,
    workspace_id: &str,
    session_id: &str,
    provider_id: &str,
    session_class: hmux_host::local_discovery::SessionClass,
    process: &ProcessDescriptor,
) -> (
    hmux_host::local_discovery::DiscoveryRoot,
    hmux_host::local_discovery::LifetimeLock,
) {
    use hmux_host::local_discovery::{
        ClaimLinkage, DiscoveryKey, DiscoveryRoot, HostLifetimeIdentity, LocalEndpoint,
        LocalEndpointKind, ManifestCommon, ReadyManifest, StartingManifest,
    };
    use hmux_host::local_protocol::{ProcessProof, ProtocolVersion, RuntimeContext, VersionRange};

    let root = DiscoveryRoot::create(discovery_root).unwrap();
    let session = root
        .session(DiscoveryKey::new(workspace_id, session_id, "test-runner", 1).unwrap())
        .unwrap();
    let common = ManifestCommon {
        schema_version: 1,
        host_build_version: "test-build".into(),
        supported_protocol: VersionRange {
            minimum: ProtocolVersion { major: 1, minor: 0 },
            maximum: ProtocolVersion { major: 1, minor: 1 },
        },
        capabilities: Vec::new().into(),
        lifetime: HostLifetimeIdentity {
            workspace_id: workspace_id.into(),
            session_id: session_id.into(),
            runner_principal: "test-runner".into(),
            runner_instance: "test-runner".into(),
            channel_epoch: 1,
        },
        host_instance_id: format!("host-{session_id}"),
        provider_id: provider_id.into(),
        runtime_context: RuntimeContext::default(),
        claim_linkage: ClaimLinkage {
            claim_id: None,
            kickoff_action_id: None,
        },
        host_process: ProcessProof {
            process_id: process.process_id,
            start_marker: process.start_marker.clone(),
        },
        created_unix_ms: 1,
        session_class,
        session_name: session_class.is_standalone().then(|| session_id.to_owned()),
        retirement_policy: None,
        launch_program: None,
    };
    let lock = session.acquire_lifetime_lock().unwrap();
    session
        .publish_starting(
            &lock,
            StartingManifest {
                common: common.clone(),
                starting_unix_ms: 2,
            },
        )
        .unwrap();
    session
        .publish_ready(
            &lock,
            ReadyManifest {
                common,
                provider_process: ProcessProof {
                    process_id: process.process_id,
                    start_marker: process.start_marker.clone(),
                },
                terminal_epoch: "epoch-1".into(),
                ready_output_seq: 1,
                endpoint: LocalEndpoint {
                    kind: LocalEndpointKind::UnixSocket,
                    address: discovery_root
                        .join(format!("{session_id}.sock"))
                        .to_string_lossy()
                        .into_owned(),
                },
                capability_token: "token".into(),
                ready_unix_ms: 3,
            },
        )
        .unwrap();
    (root, lock)
}

#[cfg(unix)]
#[tokio::test]
async fn live_hmux_catalog_distinguishes_unbound_shells_from_agent_sessions() {
    use hmux_host::local_discovery::SessionClass;

    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let lead = "agent-catalog-scope";
    let self_process = hmux_client::exact_local_process_generation(std::process::id()).unwrap();

    // 1. Dure Desktop's built-in user terminal pane is Managed + local-shell (unbound):
    //    the owner must be allowed to edit scope cards from inside it.
    let (_root1, _lock1) = publish_catalog_session(
        &state.hmux_identity.discovery_root,
        "ws-shell",
        "sess-managed-shell",
        "local-shell",
        SessionClass::Managed,
        &self_process,
    );
    let rev1 = request_over_test_connection(
        Arc::clone(&state),
        agent_scope::PUT_OPERATION,
        AGENT_SCOPE_CAPABILITY_V1,
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "expectedRevision": 0,
            "idempotencyKey": "catalog-managed-shell",
            "objective": "Edited from Dure managed shell pane",
        }),
    )
    .await;
    assert_eq!(rev1["result"]["scope"]["revision"], 1, "{rev1}");

    // 2. Unbound Standalone local-shell pane is also allowed for the owner.
    let (_root2, _lock2) = publish_catalog_session(
        &state.hmux_identity.discovery_root,
        "ws-shell",
        "sess-standalone-shell",
        "local-shell",
        SessionClass::Standalone,
        &self_process,
    );
    let rev2 = request_over_test_connection(
        Arc::clone(&state),
        agent_scope::PUT_OPERATION,
        AGENT_SCOPE_CAPABILITY_V1,
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "expectedRevision": 1,
            "idempotencyKey": "catalog-standalone-shell",
            "objective": "Edited from standalone shell pane",
        }),
    )
    .await;
    assert_eq!(rev2["result"]["scope"]["revision"], 2, "{rev2}");

    // 3. Once an agent is bound to that standalone local-shell session, an
    //    env-stripped caller inside it is refused with agent_scope_owner_only.
    let bound_agent = AgentIdV1::new("agent-bound-shell").unwrap();
    let ws_id = WorkspaceIdV1::new("ws-shell").unwrap();
    let proj_id = ProjectIdV1::new("proj-shell").unwrap();
    let provider_id = ProviderIdV1::new("claude").unwrap();
    state
        .store
        .upsert_project(&ProjectRecordV1 {
            project_id: proj_id.clone(),
            root_path: "/tmp/proj-shell".into(),
            display_name: "Shell".into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: ws_id.clone(),
            project_id: proj_id,
            root_path: "/tmp/proj-shell".into(),
            base_commit_sha: None,
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: bound_agent.clone(),
            workspace_id: ws_id,
            provider_id,
            display_name: "Bound Shell Agent".into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
            schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: SessionBindingRecordV1 {
                agent_id: bound_agent,
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: "sess-standalone-shell".into(),
                provider_conversation_id: None,
                credential_reference_id: None,
                binding_generation: 1,
                bound_at_ms: 10,
            },
            runtime_workspace_id: "ws-shell".into(),
            runner_principal: "test-runner".into(),
            runner_instance: "test-runner".into(),
            channel_epoch: "1".into(),
            host_instance_id: "host-sess-standalone-shell".into(),
            terminal_epoch: "epoch-1".into(),
            updated_at_ms: 10,
        })
        .await
        .unwrap();

    let blocked_bound = request_over_test_connection(
        Arc::clone(&state),
        agent_scope::PUT_OPERATION,
        AGENT_SCOPE_CAPABILITY_V1,
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "expectedRevision": 2,
            "idempotencyKey": "catalog-bound-shell",
            "objective": "Bypass from bound standalone shell",
        }),
    )
    .await;
    assert_eq!(
        blocked_bound["error"]["code"], "agent_scope_owner_only",
        "{blocked_bound}"
    );

    // 4. An unbound Standalone agent-provider session (e.g. claude) is also refused.
    let (_root3, mut state3, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state3);
    let state3 = Arc::new(state3);
    let (_disc3, _lock3) = publish_catalog_session(
        &state3.hmux_identity.discovery_root,
        "ws-agent",
        "sess-claude",
        "claude",
        SessionClass::Standalone,
        &self_process,
    );

    let blocked_agent = request_over_test_connection(
        Arc::clone(&state3),
        agent_scope::PUT_OPERATION,
        AGENT_SCOPE_CAPABILITY_V1,
        json!({
            "schemaVersion": 1,
            "agentId": lead,
            "expectedRevision": 0,
            "idempotencyKey": "catalog-claude",
            "objective": "Bypass from standalone claude session",
        }),
    )
    .await;
    assert_eq!(
        blocked_agent["error"]["code"], "agent_scope_owner_only",
        "{blocked_agent}"
    );
}

#[tokio::test]
#[cfg_attr(windows, ignore = "scope cards aren't offered yet (#1954)")]
async fn omitted_agent_id_without_agent_caller_is_refused_with_invalid_request() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let res = scope_request(
        &state,
        agent_scope::GET_OPERATION,
        json!({ "schemaVersion": 1 }),
        None,
    )
    .await;
    assert_eq!(error_code(res), "backend_request_invalid");
}

#[tokio::test]
async fn chat_goal_continuation_includes_scope_card_and_handles_scope_edit() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let agent_id = AgentIdV1::new("agent-chat-scope").unwrap();
    let workspace_id = WorkspaceIdV1::new("ws-chat-scope").unwrap();
    let project_id = ProjectIdV1::new("proj-chat-scope").unwrap();
    let provider_id = ProviderIdV1::new("claude").unwrap();
    state
        .store
        .upsert_project(&ProjectRecordV1 {
            project_id: project_id.clone(),
            root_path: "/tmp/proj-chat-scope".into(),
            display_name: "Chat Scope".into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_workspace(&WorkspaceRecordV1 {
            workspace_id: workspace_id.clone(),
            project_id,
            root_path: "/tmp/proj-chat-scope".into(),
            base_commit_sha: None,
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent_id.clone(),
            workspace_id,
            provider_id: provider_id.clone(),
            display_name: "Chat Scope Agent".into(),
            created_at_ms: 10,
            updated_at_ms: 10,
        })
        .await
        .unwrap();
    let session_id = AgentInteractionSessionIdV1::new("chat-scope-session").unwrap();
    let runtime = AgentProviderRuntimeFenceV1 {
        runtime_generation: "rt-1".into(),
        provider_epoch: "ep-1".into(),
    };
    let epoch = AgentTimelineEpochV1::new("epoch-1").unwrap();
    let binding = AgentInteractionBindingV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: session_id.clone(),
        agent_id: agent_id.clone(),
        provider_id,
        execution_profile: AgentExecutionProfileV1::ProviderDefault,
        provider_conversation_ref: None,
        runtime: runtime.clone(),
        timeline_epoch: epoch.clone(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: 10,
        updated_at_ms: 10,
    };
    state
        .store
        .create_agent_interaction(&binding)
        .await
        .unwrap();

    let goal = state
        .store
        .put_agent_goal(
            &AgentGoalPutRequestV1 {
                schema_version: 1,
                agent_id: agent_id.clone(),
                expected_revision: 0,
                idempotency_key: "goal-1".into(),
                objective: "Old objective sentence".into(),
                status: AgentGoalStatusV1::Active,
                detail: None,
            },
            AgentGoalWriter::Person,
            100,
        )
        .await
        .unwrap();

    // Without a scope card, continuation prompt omits the scope block.
    let plain = crate::structured_provider_runtime::goal::continuation_input(&goal, None);
    assert!(!plain.contains("Scope card (revision"));

    // With scope card rev 1 saved, continuation prompt carries its rules.
    let scope1 = state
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

    let with_scope1 =
        crate::structured_provider_runtime::goal::continuation_input(&goal, Some(&scope1));
    assert!(with_scope1.contains("Scope card (revision 1):"));
    assert!(with_scope1.contains("Updated objective including reassigned triage"));
    assert!(with_scope1.contains("Approve agent UI fixtures"));
    assert!(with_scope1.contains("Edit mobile code"));
    assert!(with_scope1.contains("Owner's words, as recorded on this card:"));
    assert!(with_scope1.contains("\"You now own feedback triage too\" (owner chat)"));
    assert!(with_scope1.contains(
        "A scope card is no approval for money, limits, credentials, or wider permissions."
    ));

    // Prepare a goal continuation turn at cursor (epoch-1, 0) with scope rev 1.
    let cursor = AgentTimelineCursorV1 { epoch, sequence: 0 };
    let first = state
        .store
        .prepare_agent_goal_turn(&AgentGoalTurnRequestV1 {
            agent_id: agent_id.clone(),
            goal_revision: goal.revision,
            expected_cursor: cursor.clone(),
            intent: AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: session_id.clone(),
                runtime: runtime.clone(),
                turn_id: AgentTurnIdV1::new("goal-turn-1").unwrap(),
                client_message_id: AgentClientMessageIdV1::new("goal-turn-1").unwrap(),
                input: with_scope1,
                requested_at_ms: 600,
            },
        })
        .await
        .unwrap()
        .unwrap();
    assert!(first.newly_prepared);

    // Owner updates scope card to rev 2 before a retry at the same cursor.
    let scope2 = state
        .store
        .put_agent_scope(
            &AgentScopePutRequestV1 {
                schema_version: 1,
                agent_id: agent_id.clone(),
                expected_revision: 1,
                idempotency_key: "chat-scope-2".into(),
                objective: "Further refined objective".into(),
                may_decide: vec![],
                must_not_do: vec![],
                owner_quotes: vec![],
                change_note: Some("Refined".into()),
            },
            700,
        )
        .await
        .unwrap();
    let with_scope2 =
        crate::structured_provider_runtime::goal::continuation_input(&goal, Some(&scope2));

    // A stale/racing prepare_agent_goal_turn at the same cursor after a scope
    // edit returns Ok(None) (no IdempotencyConflict) and leaves the goal Active.
    let replay = state
        .store
        .prepare_agent_goal_turn(&AgentGoalTurnRequestV1 {
            agent_id: agent_id.clone(),
            goal_revision: goal.revision,
            expected_cursor: cursor,
            intent: AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: session_id,
                runtime,
                turn_id: AgentTurnIdV1::new("goal-turn-1").unwrap(),
                client_message_id: AgentClientMessageIdV1::new("goal-turn-1").unwrap(),
                input: with_scope2,
                requested_at_ms: 800,
            },
        })
        .await
        .unwrap();
    assert!(replay.is_none());
    let kept_goal: AgentGoalRecordV1 = state.store.agent_goal(&agent_id).await.unwrap().unwrap();
    assert_eq!(kept_goal.status, AgentGoalStatusV1::Active);
}
