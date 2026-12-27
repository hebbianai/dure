use super::*;

const CAPABILITY: &str = "agent_spawn.provider_choice.v1";

fn readings(home: &Path, now: i64, first: i64, second: i64) {
    let at = now - 10;
    let reset = now + 24 * 3600;
    fs::write(
        home.join("codex-usage-snapshots.json"),
        json!({
            "schemaVersion":1,"snapshots":[{
                "credentialId":"east","capturedAt":at,"attemptedAt":at,"error":null,
                "rateLimits":[{"limitId":"codex","usedPercent":5,"resetsAt":now+600,
                    "usedPercentWeekly":first,"weeklyResetsAt":reset}]
            }]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        home.join("claude-usage-snapshots.json"),
        json!({
            "schemaVersion":1,"snapshots":[{
                "credentialId":"west","capturedAt":at,"attemptedAt":at,"error":null,
                "windows":[{"id":"week","kind":"weekly","usedPercent":second,"resetsAt":reset}]
            }]
        })
        .to_string(),
    )
    .unwrap();
}

#[tokio::test]
async fn provider_choice_uses_target_readings_and_never_reassigns_a_planned_start() {
    let now = now_ms().unwrap() / 1000;
    let (_root, mut state, runtime, _) =
        recovery_pool_fixture(&["east", "unselected"], &[], |state, home| {
            logins_signed_in(state, home);
            readings(home, now, 10, 80);
            false
        })
        .await;
    let state = Arc::get_mut(&mut state).unwrap();
    state.agent_providers = Arc::new(
        provider_extension::test_local_agent_provider_registry_with_chat(&["codex", "claude"]),
    );
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    for id in ["codex", "claude"] {
        runtimes
            .register(ProviderIdV1::new(id).unwrap(), runtime.clone())
            .unwrap();
    }
    state.structured_runtimes = Arc::new(runtimes);
    let home = state.descriptor.database_path.parent().unwrap();
    let dir = home.join("accounts/claude-west");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let profile = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "claude".into(),
                reference_id: "west".into(),
                profile_directory_name: "claude-west".into(),
            },
        )
        .await
        .unwrap();
    write_provider_login(
        home,
        "claude",
        Some("claude-west"),
        "personal-west",
        "claude_max",
    );
    let mut policy = ProviderRecoveryPolicyPutV1 {
        schema_version: 1,
        provider_id: profile.provider_id.clone(),
        expected_revision: 0,
        idempotency_key: "allow-west".into(),
        enabled: true,
        continue_after_reset: false,
        accounts: vec![ProviderRecoveryAccountV1 {
            profile,
            name: "West".into(),
        }],
        groups: vec![],
    };
    state
        .store
        .put_provider_recovery_policy(&policy, now_ms().unwrap())
        .await
        .unwrap();
    let _repo = super::super::child_result_delivery_tests::register_child_project(state).await;
    let start = |key: &str| {
        let mut wire = orchestration_backend_request(state, "start", "", Value::Null);
        wire.operation = crate::agent_start::OPERATION.into();
        wire.expected.required_capabilities =
            vec![crate::agent_start::CAPABILITY.into(), CAPABILITY.into()];
        wire.body = json!({"schemaVersion":1, "idempotencyKey":key, "note":"Describe the changes",
            "providerId":"auto", "place":{"kind":"project", "projectId":"child-result-project"},
            "worktree":{"kind":"project_root"}, "prepareOnly":true});
        wire
    };
    let mut missing = start("missing");
    missing.expected.required_capabilities.pop();
    assert_eq!(
        dispatch(state, &missing).await.unwrap_err().code,
        "backend_capability_required"
    );
    let mut fixed = start("explicit");
    fixed.body["executionProfile"] = json!({"kind":"provider_default"});
    assert_eq!(
        dispatch(state, &fixed).await.unwrap_err().code,
        "agent_spawn_request_invalid"
    );
    let preview = async |key: &str| dispatch(state, &start(key)).await.unwrap();
    let first = preview("first").await;
    assert_eq!(first["receipt"]["plan"]["request"]["providerId"], "codex");
    assert_eq!(first["providerNotice"]["leftPercent"], 90);
    assert_eq!(first["providerNotice"]["window"], "weekly");
    assert_eq!(
        first["receipt"]["plan"]["request"]["permissionMode"],
        "default"
    );
    readings(home, now, 80, 10);
    let second = preview("second").await;
    assert_eq!(second["receipt"]["plan"]["request"]["providerId"], "claude");
    assert_eq!(
        second["receipt"]["plan"]["request"]["executionProfile"]["reference_id"],
        "west"
    );
    assert_eq!(second["providerNotice"]["accountName"], "West");
    let retry = preview("first").await;
    assert_eq!(retry["receipt"], first["receipt"]);
    assert_eq!(retry["providerNotice"]["reason"], "planned");
    readings(home, now, 10, 10);
    let (a, b) = tokio::join!(preview("third"), preview("fourth"));
    assert_ne!(
        a["receipt"]["plan"]["request"]["providerId"],
        b["receipt"]["plan"]["request"]["providerId"]
    );
    policy.enabled = false;
    policy.expected_revision = 1;
    policy.idempotency_key = "remove-west".into();
    state
        .store
        .put_provider_recovery_policy(&policy, now_ms().unwrap())
        .await
        .unwrap();
    readings(home, now, 100, 1);
    fs::write(
        home.join("accounts/codex-unselected/auth.json"),
        r#"{"auth_mode":"apikey"}"#,
    )
    .unwrap();
    let full = dispatch(state, &start("full")).await.unwrap_err();
    assert_eq!(full.code, "agent_spawn_no_provider_room");
    let details = full.details.unwrap();
    let entries = details["logins"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["reason"], "unknown");
    assert_eq!(entries[1]["reason"], "limit");
    assert_eq!(entries[1]["limit"]["window"], "weekly");
    assert_eq!(entries[1]["executionProfile"]["reference_id"], "east");
    assert_eq!(entries[2]["reason"], "paid");
    assert_eq!(details["nextRoomAtMs"], (now + 24 * 3600) * 1000);
    readings(home, now - 1900, 1, 1);
    assert_eq!(
        dispatch(state, &start("stale")).await.unwrap_err().code,
        "agent_spawn_no_provider_room"
    );
    fs::remove_file(home.join("codex-usage-snapshots.json")).unwrap();
    assert_eq!(
        dispatch(state, &start("unknown")).await.unwrap_err().code,
        "agent_spawn_no_provider_room"
    );
    // Neither service has an active list. Each contributes just its own
    // selected login, irrespective of the other registered accounts.
    let provider = ProviderIdV1::new("codex").unwrap();
    let previous = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                expected_revision: previous.revision,
                idempotency_key: "disable".into(),
                enabled: false,
                accounts: vec![],
                continue_after_reset: false,
                groups: vec![],
            },
            now_ms().unwrap(),
        )
        .await
        .unwrap();
    let mut selections = dure_app::AppSelectedAccountsV1 {
        schema_version: 1,
        app_channel: crate::provider_extension::app_channel().unwrap(),
        accounts: [
            (provider.clone(), "east".into()),
            (policy.provider_id.clone(), "west".into()),
        ]
        .into_iter()
        .collect(),
    };
    state
        .store
        .put_app_selected_accounts(&selections)
        .await
        .unwrap();
    readings(home, now, 5, 90);
    let direct = preview("selected").await;
    assert_eq!(
        direct["receipt"]["plan"]["request"]["executionProfile"]["reference_id"],
        "east"
    );
    selections.accounts.remove(&provider);
    state
        .store
        .put_app_selected_accounts(&selections)
        .await
        .unwrap();
    let default = preview("default").await;
    assert_eq!(
        default["receipt"]["plan"]["request"]["providerId"],
        "claude"
    );
    // A missing selection never makes the other login the sole one.
    selections
        .accounts
        .insert(policy.provider_id.clone(), "forgotten".into());
    state
        .store
        .put_app_selected_accounts(&selections)
        .await
        .unwrap();
    let error = dispatch(state, &start("only")).await.unwrap_err();
    assert_eq!(error.code, "agent_spawn_no_provider_room");
    let details = error.details.unwrap();
    assert_eq!(
        details["logins"][0]["executionProfile"]["reference_id"],
        "forgotten"
    );
    assert_eq!(details["logins"][0]["reason"], "unconfirmed");
    assert_eq!(details["logins"][1]["reason"], "unknown");
    assert!(details.get("nextRoomAtMs").is_none());
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
}
