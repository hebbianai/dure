use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
async fn reserve_request(state: &Arc<ServiceState>, operation: &str, body: Value) -> Value {
    request_over_test_connection(
        Arc::clone(state),
        operation,
        "resource_reservation.v1",
        body,
    )
    .await
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
async fn reserve_request_with_caps(
    state: &Arc<ServiceState>,
    operation: &str,
    capabilities: &[&str],
    body: Value,
) -> Value {
    let request = test_request(state, operation, capabilities, body);
    serde_json::from_slice(&exchange_over_test_connection(Arc::clone(state), &request).await)
        .unwrap()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn reservations_blackouts_and_precedence_work_over_the_backend_wire() {
    assert!(control_plane_capabilities().contains(&"resource_reservation.v1".to_string()));
    let (_root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);

    // Reserve staging-db now for 15 minutes as worker-a.
    let first = reserve_request(
        &state,
        "resource_reservation.reserve",
        json!({
            "schemaVersion": 1,
            "resource": "staging-db",
            "holder": "worker-a",
            "durationMs": 15 * 60 * 1000,
            "note": "schema smoke",
        }),
    )
    .await;
    assert_eq!(first["kind"], BACKEND_RESPONSE_KIND, "{first}");
    assert_eq!(first["result"]["allowed"], true);
    assert_eq!(first["result"]["recorded"], true);
    assert_eq!(first["result"]["precedence"], 0);
    let first_id = first["result"]["reservation"]["reservationId"]
        .as_str()
        .unwrap()
        .to_string();

    // Check as worker-b (equal precedence) -> blocked, names worker-a and nextAvailableAtMs.
    let check = reserve_request(
        &state,
        "resource_reservation.reserve",
        json!({
            "schemaVersion": 1,
            "resource": "staging-db",
            "holder": "worker-b",
            "durationMs": 10 * 60 * 1000,
            "dryRun": true,
        }),
    )
    .await;
    assert_eq!(check["result"]["allowed"], false, "{check}");
    assert_eq!(check["result"]["recorded"], false);
    assert_eq!(check["result"]["conflicts"][0]["holder"], "worker-a");
    assert_eq!(
        check["result"]["nextAvailableAtMs"],
        first["result"]["reservation"]["endsAtMs"]
    );

    // Owner sets precedence 100 for release-bot on staging-db.
    let rule = reserve_request(
        &state,
        "resource_reservation.precedence_set",
        json!({
            "schemaVersion": 1,
            "resource": "staging-db",
            "holder": "release-bot",
            "precedence": 100,
            "note": "releases go first",
        }),
    )
    .await;
    assert_eq!(rule["kind"], BACKEND_RESPONSE_KIND, "{rule}");
    assert_eq!(rule["result"]["rule"]["precedence"], 100);

    // release-bot preempts worker-a.
    let preempt = reserve_request(
        &state,
        "resource_reservation.reserve",
        json!({
            "schemaVersion": 1,
            "resource": "staging-db",
            "holder": "release-bot",
            "durationMs": 10 * 60 * 1000,
        }),
    )
    .await;
    assert_eq!(preempt["result"]["allowed"], true, "{preempt}");
    assert_eq!(preempt["result"]["recorded"], true);
    assert_eq!(preempt["result"]["precedence"], 100);
    assert_eq!(preempt["result"]["preempted"][0]["reservationId"], first_id);

    // Owner adds an all-day hard blackout on locked-svc -> blocks even release-bot.
    let blk = reserve_request(
        &state,
        "resource_reservation.blackout_put",
        json!({
            "schemaVersion": 1,
            "resource": "locked-svc",
            "startMinuteUtc": 0,
            "endMinuteUtc": 1440,
            "label": "frozen for incident",
        }),
    )
    .await;
    assert_eq!(blk["kind"], BACKEND_RESPONSE_KIND, "{blk}");
    let blk_id = blk["result"]["blackout"]["blackoutId"]
        .as_str()
        .unwrap()
        .to_string();

    let blocked_by_blk = reserve_request(
        &state,
        "resource_reservation.reserve",
        json!({
            "schemaVersion": 1,
            "resource": "locked-svc",
            "holder": "release-bot",
            "durationMs": 5 * 60 * 1000,
            "dryRun": true,
        }),
    )
    .await;
    assert_eq!(blocked_by_blk["result"]["allowed"], false);
    assert_eq!(
        blocked_by_blk["result"]["blackouts"][0]["blackout"]["blackoutId"],
        blk_id
    );
    assert!(blocked_by_blk["result"]["nextAvailableAtMs"].is_null());

    // List all returns the reservation, blackout, and precedence rule (without sessionId).
    let listed = reserve_request(
        &state,
        "resource_reservation.list",
        json!({ "schemaVersion": 1 }),
    )
    .await;
    assert_eq!(
        listed["result"]["reservations"].as_array().unwrap().len(),
        1
    );
    assert!(
        listed["result"]["reservations"][0]
            .get("sessionId")
            .is_none()
    );
    assert_eq!(listed["result"]["blackouts"].as_array().unwrap().len(), 1);
    assert_eq!(
        listed["result"]["precedenceRules"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Owner release by resource without holder or all is refused safely.
    let need_holder = reserve_request(
        &state,
        "resource_reservation.release",
        json!({ "schemaVersion": 1, "resource": "staging-db" }),
    )
    .await;
    assert_eq!(need_holder["kind"], BACKEND_ERROR_KIND, "{need_holder}");
    assert_eq!(
        need_holder["error"]["details"]["reasonCode"],
        "holder_or_all_required"
    );

    // Release by resource with explicit holder & clean up blackout and precedence.
    let released = reserve_request(
        &state,
        "resource_reservation.release",
        json!({ "schemaVersion": 1, "resource": "staging-db", "holder": "release-bot" }),
    )
    .await;
    assert_eq!(released["result"]["released"].as_array().unwrap().len(), 1);

    let removed_blk = reserve_request(
        &state,
        "resource_reservation.blackout_remove",
        json!({ "schemaVersion": 1, "blackoutId": blk_id }),
    )
    .await;
    assert_eq!(removed_blk["result"]["removed"]["blackoutId"], blk_id);

    let removed_prec = reserve_request(
        &state,
        "resource_reservation.precedence_remove",
        json!({ "schemaVersion": 1, "resource": "staging-db", "holder": "release-bot" }),
    )
    .await;
    assert_eq!(removed_prec["result"]["removed"]["holder"], "release-bot");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn non_owner_ssh_and_persistent_callers_cannot_mutate_policy_spoof_or_release_others() {
    let (_root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);

    // Owner configures high precedence for vip-bot and agent-vip, and reserves shared-mac.
    let _ = reserve_request(
        &state,
        "resource_reservation.precedence_set",
        json!({ "schemaVersion": 1, "resource": "*", "holder": "vip-bot", "precedence": 200 }),
    )
    .await;
    let _ = reserve_request(
        &state,
        "resource_reservation.precedence_set",
        json!({ "schemaVersion": 1, "resource": "*", "holder": "agent-vip", "precedence": 300 }),
    )
    .await;
    let owner_res = reserve_request(
        &state,
        "resource_reservation.reserve",
        json!({
            "schemaVersion": 1,
            "resource": "shared-mac",
            "holder": "worker-a",
            "durationMs": 20 * 60 * 1000,
        }),
    )
    .await;
    let owner_res_id = owner_res["result"]["reservation"]["reservationId"]
        .as_str()
        .unwrap()
        .to_string();

    let agent_claim = json!({ "agentId": "agent-vip" });

    // Agent caller claim cannot add or remove blackouts or precedence.
    for (op, body) in [
        (
            "resource_reservation.blackout_put",
            json!({
                "schemaVersion": 1,
                "resource": "shared-mac",
                "startMinuteUtc": 60,
                "endMinuteUtc": 120,
                "caller": agent_claim,
            }),
        ),
        (
            "resource_reservation.blackout_remove",
            json!({ "schemaVersion": 1, "blackoutId": "blk-1", "caller": agent_claim }),
        ),
        (
            "resource_reservation.precedence_set",
            json!({
                "schemaVersion": 1,
                "resource": "*",
                "holder": "agent-ordinary",
                "precedence": 999,
                "caller": agent_claim,
            }),
        ),
        (
            "resource_reservation.precedence_remove",
            json!({ "schemaVersion": 1, "resource": "*", "holder": "vip-bot", "caller": agent_claim }),
        ),
    ] {
        let refused = reserve_request(&state, op, body).await;
        assert_eq!(refused["kind"], BACKEND_ERROR_KIND, "{op}: {refused}");
        assert_eq!(refused["error"]["code"], "backend_operation_unavailable");
        assert_eq!(refused["error"]["details"]["reasonCode"], "owner_required");
    }

    // Passing caller={agentId:"agent-vip"} without OS peer proof fails closed on write
    // and never grants agent-vip's precedence even on dryRun.
    let spoof_write = reserve_request(
        &state,
        "resource_reservation.reserve",
        json!({
            "schemaVersion": 1,
            "resource": "shared-mac",
            "holder": "vip-bot",
            "durationMs": 10 * 60 * 1000,
            "caller": agent_claim,
        }),
    )
    .await;
    assert_eq!(spoof_write["kind"], BACKEND_ERROR_KIND, "{spoof_write}");
    assert_eq!(
        spoof_write["error"]["details"]["reasonCode"],
        "caller_verification_required"
    );

    let spoof_check = reserve_request(
        &state,
        "resource_reservation.reserve",
        json!({
            "schemaVersion": 1,
            "resource": "shared-mac",
            "holder": "vip-bot",
            "durationMs": 10 * 60 * 1000,
            "dryRun": true,
            "caller": agent_claim,
        }),
    )
    .await;
    assert_eq!(spoof_check["result"]["allowed"], false, "{spoof_check}");
    assert_eq!(spoof_check["result"]["precedence"], 0);

    // SSH gateway cannot mutate policy, write reservations, or release over SSH,
    // while read-only --check (dryRun: true) still inspects without owner/VIP elevation.
    let ssh_caps = &["resource_reservation.v1", "backend.transport.ssh_gateway"];
    let ssh_policy = reserve_request_with_caps(
        &state,
        "resource_reservation.precedence_set",
        ssh_caps,
        json!({ "schemaVersion": 1, "resource": "*", "holder": "x", "precedence": 10 }),
    )
    .await;
    assert_eq!(ssh_policy["kind"], BACKEND_ERROR_KIND, "{ssh_policy}");
    assert_eq!(
        ssh_policy["error"]["details"]["reasonCode"],
        "local_host_required"
    );

    let ssh_write = reserve_request_with_caps(
        &state,
        "resource_reservation.reserve",
        ssh_caps,
        json!({
            "schemaVersion": 1,
            "resource": "shared-mac",
            "holder": "vip-bot",
            "durationMs": 10 * 60 * 1000,
        }),
    )
    .await;
    assert_eq!(ssh_write["kind"], BACKEND_ERROR_KIND, "{ssh_write}");
    assert_eq!(
        ssh_write["error"]["details"]["reasonCode"],
        "local_host_required"
    );

    let ssh_release = reserve_request_with_caps(
        &state,
        "resource_reservation.release",
        ssh_caps,
        json!({ "schemaVersion": 1, "reservationId": owner_res_id }),
    )
    .await;
    assert_eq!(ssh_release["kind"], BACKEND_ERROR_KIND, "{ssh_release}");
    assert_eq!(
        ssh_release["error"]["details"]["reasonCode"],
        "local_host_required"
    );

    let ssh_check = reserve_request_with_caps(
        &state,
        "resource_reservation.reserve",
        ssh_caps,
        json!({
            "schemaVersion": 1,
            "resource": "shared-mac",
            "holder": "vip-bot",
            "durationMs": 10 * 60 * 1000,
            "dryRun": true,
        }),
    )
    .await;
    assert_eq!(ssh_check["result"]["allowed"], false, "{ssh_check}");
    assert_eq!(ssh_check["result"]["precedence"], 0);

    // Persistent connection (peer == None) fails closed for policy, writes, and release.
    let mut persistent_req = test_request(
        &state,
        "resource_reservation.precedence_set",
        &["resource_reservation.v1", "backend.connection.persistent"],
        json!({ "schemaVersion": 1, "resource": "*", "holder": "x", "precedence": 10 }),
    );
    persistent_req["connection"] = json!({ "mode": "persistent_v1" });
    let persistent_refused: Value = serde_json::from_slice(
        &exchange_over_test_connection(Arc::clone(&state), &persistent_req).await,
    )
    .unwrap();
    assert_eq!(
        persistent_refused["kind"], BACKEND_ERROR_KIND,
        "{persistent_refused}"
    );
    assert_eq!(
        persistent_refused["error"]["details"]["reasonCode"],
        "owner_required"
    );

    let mut persistent_write = test_request(
        &state,
        "resource_reservation.reserve",
        &["resource_reservation.v1", "backend.connection.persistent"],
        json!({
            "schemaVersion": 1,
            "resource": "free-res",
            "holder": "worker-x",
            "durationMs": 10 * 60 * 1000,
        }),
    );
    persistent_write["connection"] = json!({ "mode": "persistent_v1" });
    let persistent_write_refused: Value = serde_json::from_slice(
        &exchange_over_test_connection(Arc::clone(&state), &persistent_write).await,
    )
    .unwrap();
    assert_eq!(
        persistent_write_refused["kind"], BACKEND_ERROR_KIND,
        "{persistent_write_refused}"
    );
    assert_eq!(
        persistent_write_refused["error"]["details"]["reasonCode"],
        "caller_verification_required"
    );

    // Non-owner cannot release worker-a's reservation.
    let release_other = reserve_request(
        &state,
        "resource_reservation.release",
        json!({
            "schemaVersion": 1,
            "reservationId": owner_res_id,
            "caller": agent_claim,
        }),
    )
    .await;
    assert_eq!(release_other["kind"], BACKEND_ERROR_KIND, "{release_other}");
    assert_eq!(
        release_other["error"]["details"]["reasonCode"],
        "owner_or_holder_required"
    );

    // Server-side gateway peer detection fails closed even when client omits SSH_GATEWAY_CAPABILITY.
    let own_peer = agent_process::Peer(
        hmux_client::exact_local_process_generation(std::process::id()).unwrap(),
    );
    for (op, body) in [
        (
            "resource_reservation.blackout_put",
            json!({
                "schemaVersion": 1,
                "resource": "shared-mac",
                "startMinuteUtc": 0,
                "endMinuteUtc": 60,
            }),
        ),
        (
            "resource_reservation.precedence_set",
            json!({ "schemaVersion": 1, "resource": "*", "holder": "x", "precedence": 10 }),
        ),
        (
            "resource_reservation.reserve",
            json!({
                "schemaVersion": 1,
                "resource": "free-res",
                "holder": "vip-bot",
                "durationMs": 60_000,
            }),
        ),
        (
            "resource_reservation.release",
            json!({ "schemaVersion": 1, "reservationId": owner_res_id }),
        ),
    ] {
        let err = resource_reservation::invoke(
            &state,
            op,
            &body,
            &["resource_reservation.v1".to_string()],
            Some(&own_peer),
            true,
        )
        .await
        .expect_err("gateway peer without SSH capability must still fail closed");
        assert_eq!(err.code, "backend_operation_unavailable", "{op}");
        assert_eq!(
            err.details.as_ref().and_then(|d| d["reasonCode"].as_str()),
            Some("local_host_required"),
            "{op}"
        );
    }
    // Read-only --check over gateway peer still works without preempting or overriding blackouts.
    let gw_check = resource_reservation::invoke(
        &state,
        "resource_reservation.reserve",
        &json!({
            "schemaVersion": 1,
            "resource": "shared-mac",
            "holder": "vip-bot",
            "durationMs": 60_000,
            "dryRun": true,
        }),
        &["resource_reservation.v1".to_string()],
        Some(&own_peer),
        true,
    )
    .await
    .unwrap();
    assert_eq!(gw_check["allowed"], false);
    assert_eq!(gw_check["precedence"], 0);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn verified_agent_peer_cannot_bypass_negative_precedence_and_read_only_backend_allows_list() {
    use crate::workflow_launch::HmuxWorkflowSessionLauncher;
    use dure_session_runtime::workflow_launch::started_hosts::Generation;

    let (_root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let launcher = HmuxWorkflowSessionLauncher::new("/nowhere/runtime".into(), "/nowhere".into());
    let started_hosts = launcher.started_hosts().clone();
    state.credential_aware_workflow_launcher = Arc::new(launcher);
    let state = Arc::new(state);

    // Owner configures negative precedence (-100 for agent-low, -50 for mid-holder),
    // reserves staging-db for mid-holder, and adds an overridable blackout (min 0).
    let _ = reserve_request(
        &state,
        "resource_reservation.precedence_set",
        json!({ "schemaVersion": 1, "resource": "*", "holder": "agent-low", "precedence": -100 }),
    )
    .await;
    let _ = reserve_request(
        &state,
        "resource_reservation.precedence_set",
        json!({ "schemaVersion": 1, "resource": "*", "holder": "mid-holder", "precedence": -50 }),
    )
    .await;
    let mid = reserve_request(
        &state,
        "resource_reservation.reserve",
        json!({
            "schemaVersion": 1,
            "resource": "staging-db",
            "holder": "mid-holder",
            "durationMs": 20 * 60 * 1000,
        }),
    )
    .await;
    assert_eq!(mid["result"]["allowed"], true);
    assert_eq!(mid["result"]["precedence"], -50);

    // Bind the current test process as the live host of `agent-low`, so socket
    // requests resolve through real OS peer inspection as VerifiedAgent("agent-low").
    let generation = Generation::new("ws-low", "sess-low", "host-low", "epoch-low");
    let host = hmux_client::exact_local_process_generation(std::process::id()).unwrap();
    started_hosts.started(generation.clone(), host.clone());
    started_hosts.give("agent-low", &generation);
    state
        .phone_hub
        .secrets
        .test()
        .roots
        .insert("agent-low".into(), host);

    // Sending SSH_GATEWAY_CAPABILITY does NOT let agent-low self-downgrade to Unverified
    // or escalate from -100 to 0.
    let attempt_ssh_flag = reserve_request_with_caps(
        &state,
        "resource_reservation.reserve",
        &["resource_reservation.v1", "backend.transport.ssh_gateway"],
        json!({
            "schemaVersion": 1,
            "resource": "staging-db",
            "holder": "release-bot",
            "durationMs": 5 * 60 * 1000,
        }),
    )
    .await;
    assert_eq!(
        attempt_ssh_flag["kind"], BACKEND_RESPONSE_KIND,
        "{attempt_ssh_flag}"
    );
    assert_eq!(attempt_ssh_flag["result"]["allowed"], false);
    assert_eq!(attempt_ssh_flag["result"]["precedence"], -100);

    // Using persistent_v1 fails closed instead of escalating to precedence 0.
    let mut persistent = test_request(
        &state,
        "resource_reservation.reserve",
        &["resource_reservation.v1", "backend.connection.persistent"],
        json!({
            "schemaVersion": 1,
            "resource": "staging-db",
            "holder": "release-bot",
            "durationMs": 5 * 60 * 1000,
        }),
    );
    persistent["connection"] = json!({ "mode": "persistent_v1" });
    let persistent_resp: Value = serde_json::from_slice(
        &exchange_over_test_connection(Arc::clone(&state), &persistent).await,
    )
    .unwrap();
    assert_eq!(
        persistent_resp["kind"], BACKEND_ERROR_KIND,
        "{persistent_resp}"
    );
    assert_eq!(
        persistent_resp["error"]["details"]["reasonCode"],
        "caller_verification_required"
    );

    // On a free resource, VerifiedAgent records its immutable agentId and precedence -100,
    // cannot use `--all` even on an empty resource, and can release its own reservation.
    let own = reserve_request(
        &state,
        "resource_reservation.reserve",
        json!({
            "schemaVersion": 1,
            "resource": "agent-slot",
            "holder": "release-bot",
            "durationMs": 10 * 60 * 1000,
        }),
    )
    .await;
    assert_eq!(own["result"]["allowed"], true, "{own}");
    assert_eq!(own["result"]["recorded"], true);
    assert_eq!(own["result"]["precedence"], -100);
    assert_eq!(own["result"]["reservation"]["agentId"], "agent-low");

    let empty_all = reserve_request(
        &state,
        "resource_reservation.release",
        json!({
            "schemaVersion": 1,
            "resource": "empty-slot",
            "all": true,
        }),
    )
    .await;
    assert_eq!(empty_all["kind"], BACKEND_ERROR_KIND, "{empty_all}");
    assert_eq!(
        empty_all["error"]["details"]["reasonCode"],
        "owner_or_holder_required"
    );

    let released_own = reserve_request(
        &state,
        "resource_reservation.release",
        json!({
            "schemaVersion": 1,
            "resource": "agent-slot",
        }),
    )
    .await;
    assert_eq!(
        released_own["kind"], BACKEND_RESPONSE_KIND,
        "{released_own}"
    );
    assert_eq!(
        released_own["result"]["released"].as_array().unwrap().len(),
        1
    );

    // If agent-low's session root becomes stale/unverified, it fails closed to Unverified
    // rather than escalating to VerifiedSession (precedence 0).
    state.phone_hub.secrets.test().roots.remove("agent-low");
    let stale_write = reserve_request(
        &state,
        "resource_reservation.reserve",
        json!({
            "schemaVersion": 1,
            "resource": "staging-db",
            "holder": "release-bot",
            "durationMs": 5 * 60 * 1000,
        }),
    )
    .await;
    assert_eq!(stale_write["kind"], BACKEND_ERROR_KIND, "{stale_write}");
    assert_eq!(
        stale_write["error"]["details"]["reasonCode"],
        "caller_verification_required"
    );

    // A read-only (non-mutation-authority) backend still serves list and rejects mutations.
    let (_ro_root, ro_state, _ro_launcher, _ro_deliverer) = fixture(Vec::new()).await;
    let ro_state = Arc::new(ro_state);
    let ro_list = reserve_request(
        &ro_state,
        "resource_reservation.list",
        json!({ "schemaVersion": 1 }),
    )
    .await;
    assert_eq!(ro_list["kind"], BACKEND_RESPONSE_KIND, "{ro_list}");
    let ro_write = reserve_request(
        &ro_state,
        "resource_reservation.reserve",
        json!({
            "schemaVersion": 1,
            "resource": "staging-db",
            "holder": "worker-a",
            "durationMs": 60_000,
        }),
    )
    .await;
    assert_eq!(ro_write["kind"], BACKEND_ERROR_KIND, "{ro_write}");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn invalid_reservation_requests_return_terminal_request_invalid() {
    let (_root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);

    for (op, body) in [
        (
            "resource_reservation.reserve",
            json!({ "schemaVersion": 1, "resource": "-bad", "holder": "a", "durationMs": 60000 }),
        ),
        (
            "resource_reservation.reserve",
            json!({ "schemaVersion": 1, "resource": "ok", "holder": "a" }),
        ),
        (
            "resource_reservation.reserve",
            json!({
                "schemaVersion": 1,
                "resource": "ok",
                "holder": "a",
                "durationMs": 60000,
                "endsAtMs": 9999999999999_i64,
            }),
        ),
        ("resource_reservation.list", json!({ "schemaVersion": 2 })),
        (
            "resource_reservation.release",
            json!({ "schemaVersion": 1 }),
        ),
        (
            "resource_reservation.blackout_put",
            json!({ "schemaVersion": 1, "resource": "ok", "startMinuteUtc": 60, "endMinuteUtc": 60 }),
        ),
    ] {
        let resp = reserve_request(&state, op, body).await;
        assert_eq!(resp["kind"], BACKEND_ERROR_KIND, "{op}: {resp}");
        assert_eq!(resp["error"]["code"], "request_invalid", "{op}: {resp}");
        assert_eq!(resp["error"]["details"]["disposition"], "terminal");
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn publish_hmux_session(
    discovery_root: &std::path::Path,
    workspace_id: &str,
    session_id: &str,
    session_class: hmux_host::local_discovery::SessionClass,
) -> hmux_host::local_discovery::LifetimeLock {
    use hmux_host::local_discovery::{
        ClaimLinkage, DiscoveryKey, DiscoveryRoot, HostLifetimeIdentity, LocalEndpoint,
        LocalEndpointKind, ManifestCommon, ReadyManifest, StartingManifest,
    };
    use hmux_host::local_protocol::{ProcessProof, ProtocolVersion, RuntimeContext, VersionRange};

    let own = hmux_client::exact_local_process_generation(std::process::id()).unwrap();
    let root = DiscoveryRoot::create(discovery_root).unwrap();
    let session = root
        .session(DiscoveryKey::new(workspace_id, session_id, "runner-res-test", 1).unwrap())
        .unwrap();
    let common = ManifestCommon {
        schema_version: 1,
        host_build_version: "fixture-build".into(),
        supported_protocol: VersionRange {
            minimum: ProtocolVersion { major: 1, minor: 0 },
            maximum: ProtocolVersion { major: 1, minor: 1 },
        },
        capabilities: Vec::new().into(),
        lifetime: HostLifetimeIdentity {
            workspace_id: workspace_id.into(),
            session_id: session_id.into(),
            runner_principal: "fixture-runner".into(),
            runner_instance: "runner-res-test".into(),
            channel_epoch: 1,
        },
        host_instance_id: "fixture-host".into(),
        provider_id: "codex".into(),
        runtime_context: RuntimeContext::default(),
        claim_linkage: ClaimLinkage {
            claim_id: None,
            kickoff_action_id: None,
        },
        host_process: ProcessProof {
            process_id: own.process_id,
            start_marker: own.start_marker.clone(),
        },
        created_unix_ms: 1,
        session_class,
        session_name: session_class.is_standalone().then(|| session_id.into()),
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
                    process_id: own.process_id,
                    start_marker: own.start_marker,
                },
                terminal_epoch: "fixture-terminal".into(),
                ready_output_seq: 1,
                endpoint: LocalEndpoint {
                    kind: LocalEndpointKind::UnixSocket,
                    address: discovery_root
                        .join(format!("{session_id}.sock"))
                        .to_string_lossy()
                        .into_owned(),
                },
                capability_token: "fixture-capability-token".into(),
                ready_unix_ms: 3,
            },
        )
        .unwrap();
    lock
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn managed_and_historical_hmux_sessions_fail_closed_while_standalone_session_is_verified() {
    use hmux_host::local_discovery::SessionClass;

    // 1. A Ready SessionClass::Managed Hmux session absent from StartedHosts
    // (e.g. post-restart or reattached Chat agent) fails closed instead of
    // escalating to VerifiedSession (precedence 0).
    let (_m_root, mut managed_state, _m_launcher, _m_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut managed_state);
    let managed_state = Arc::new(managed_state);
    let _managed_lock = publish_hmux_session(
        &managed_state.hmux_identity.discovery_root,
        "ws-chat",
        "codex-chat-1",
        SessionClass::Managed,
    );
    let managed_attempt = reserve_request(
        &managed_state,
        "resource_reservation.reserve",
        json!({
            "schemaVersion": 1,
            "resource": "staging-db",
            "holder": "chat-agent",
            "durationMs": 5 * 60 * 1000,
        }),
    )
    .await;
    assert_eq!(
        managed_attempt["kind"], BACKEND_ERROR_KIND,
        "{managed_attempt}"
    );
    assert_eq!(
        managed_attempt["error"]["details"]["reasonCode"],
        "caller_verification_required"
    );

    // 2. A true standalone SessionClass::Standalone Hmux session with no agent
    // binding or history resolves as VerifiedSession and can reserve & release its own slot.
    let (_s_root, mut stand_state, _s_launcher, _s_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut stand_state);
    let stand_state = Arc::new(stand_state);
    let _stand_lock = publish_hmux_session(
        &stand_state.hmux_identity.discovery_root,
        "ws-stand",
        "sess-stand",
        SessionClass::Standalone,
    );
    let stand_res = reserve_request(
        &stand_state,
        "resource_reservation.reserve",
        json!({
            "schemaVersion": 1,
            "resource": "staging-db",
            "holder": "standalone-shell",
            "durationMs": 5 * 60 * 1000,
        }),
    )
    .await;
    assert_eq!(stand_res["kind"], BACKEND_RESPONSE_KIND, "{stand_res}");
    assert_eq!(stand_res["result"]["allowed"], true);
    assert_eq!(stand_res["result"]["recorded"], true);
    assert!(stand_res["result"]["reservation"]["agentId"].is_null());

    let stand_rel = reserve_request(
        &stand_state,
        "resource_reservation.release",
        json!({
            "schemaVersion": 1,
            "resource": "staging-db",
        }),
    )
    .await;
    assert_eq!(stand_rel["kind"], BACKEND_RESPONSE_KIND, "{stand_rel}");
    assert_eq!(stand_rel["result"]["released"].as_array().unwrap().len(), 1);

    // 3. Once that session appears in agent_runtime_session_history (rebound /
    // historical agent session with no current session_bindings row), it fails closed.
    let hist_agent = known_agent(&stand_state, "agent-hist", "proj-hist").await;
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(stand_state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO agent_runtime_session_history (session_id, runtime_workspace_id, agent_id, first_bound_at_ms)
         VALUES ('sess-stand', 'ws-stand', ?1, 1)",
    )
    .bind(hist_agent.as_str())
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let historical_attempt = reserve_request(
        &stand_state,
        "resource_reservation.reserve",
        json!({
            "schemaVersion": 1,
            "resource": "staging-db",
            "holder": "rebound-agent",
            "durationMs": 5 * 60 * 1000,
        }),
    )
    .await;
    assert_eq!(
        historical_attempt["kind"], BACKEND_ERROR_KIND,
        "{historical_attempt}"
    );
    assert_eq!(
        historical_attempt["error"]["details"]["reasonCode"],
        "caller_verification_required"
    );
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
#[tokio::test]
async fn resource_reservations_are_unsupported_without_os_peer_identity() {
    assert!(!control_plane_capabilities().contains(&"resource_reservation.v1".to_string()));
    let (_root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let err = resource_reservation::invoke(
        &state,
        "resource_reservation.list",
        &json!({ "schemaVersion": 1 }),
        &[],
        None,
        false,
    )
    .await
    .expect_err("platforms without OS peer identity must refuse resource_reservation operations");
    assert_eq!(err.code, "backend_operation_unsupported");
}
