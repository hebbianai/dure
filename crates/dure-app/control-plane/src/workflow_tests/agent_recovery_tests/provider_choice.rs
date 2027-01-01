use super::*;

const CAPABILITY: &str = "agent_spawn.provider_choice.v1";

pub(super) fn readings(home: &Path, now: i64, first: i64, second: i64) {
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

pub(super) async fn allow_claude_and_codex(
    state: &mut ServiceState,
    runtime: &Arc<RecoveryRuntime>,
) -> ProviderRecoveryPolicyPutV1 {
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
    dure_private_files::create_private_directory(&dir).unwrap();
    // A managed login, unlike the system default, needs its own stored credential.
    crate::private_record::write_bytes(&dir.join(".credentials.json"), b"{}").unwrap();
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
    let policy = ProviderRecoveryPolicyPutV1 {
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
        go_on_with: None,
        terminals_go_on_with: None,
    };
    state
        .store
        .put_provider_recovery_policy(&policy, now_ms().unwrap())
        .await
        .unwrap();
    policy
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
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
    let mut policy = allow_claude_and_codex(state, &runtime).await;
    let home = state.descriptor.database_path.parent().unwrap();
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
    // Reading the suggestion does not journal, reserve a login or name
    // an agent. Unknown launch fields and older clients are rejected.
    let mut question = start("unused");
    question.operation = "agent_spawn.suggest_provider".into();
    question.body = json!({"schemaVersion":1});
    assert_eq!(
        dispatch(state, &question).await.unwrap_err().code,
        "backend_capability_required"
    );
    question.expected.required_capabilities = vec!["agent_spawn.suggest_provider.v1".into()];
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    let counts = async || {
        sqlx::query_as::<_,(i64,i64,i64)>("SELECT (SELECT count(*) FROM agent_spawn_receipts), (SELECT count(*) FROM agent_spawn_events), (SELECT count(*) FROM agent_start_names)")
            .fetch_one(&pool).await.unwrap()
    };
    let before = counts().await;
    for field in [
        "note",
        "idempotencyKey",
        "parent",
        "worktree",
        "providerConversationRef",
        "executionProfile",
        "providerId",
    ] {
        question.body = json!({"schemaVersion":1, (field):"unexpected"});
        assert_eq!(
            dispatch(state, &question).await.unwrap_err().code,
            "agent_spawn_request_invalid"
        );
    }
    question.body = json!({"schemaVersion":1,"hasSetupCommand":false});
    let suggestion = dispatch(state, &question).await.unwrap();
    assert_eq!(suggestion["providerId"], "codex");
    assert!(suggestion.get("receipt").is_none());
    assert_eq!(counts().await, before);
    pool.close().await;
    let first = preview("first").await;
    assert_eq!(suggestion["providerNotice"], first["providerNotice"]);
    assert_eq!(
        suggestion["executionProfile"],
        first["receipt"]["plan"]["request"]["executionProfile"]
    );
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
                go_on_with: None,
                terminals_go_on_with: None,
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

#[tokio::test]
async fn provider_choice_asks_for_the_default_login_even_without_a_stored_credential() {
    let (_root, mut state, runtime, _) = recovery_pool_fixture(&["east"], &[], |state, home| {
        state.credential_profiles = Arc::new(
            provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
                home.into(),
                state.store.clone(),
                Arc::new(Checks {
                    missing: Some("codex"),
                    slow: None,
                    paid: false,
                    status: Some(true),
                }),
            ),
        );
        false
    })
    .await;
    let state = Arc::get_mut(&mut state).unwrap();
    state.agent_providers =
        Arc::new(provider_extension::test_local_agent_provider_registry_with_chat(&["claude"]));
    let mut runtimes = structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
    runtimes
        .register(ProviderIdV1::new("claude").unwrap(), runtime.clone())
        .unwrap();
    state.structured_runtimes = Arc::new(runtimes);
    let _repo = super::super::child_result_delivery_tests::register_child_project(state).await;
    let mut wire = orchestration_backend_request(state, "start", "", Value::Null);
    wire.operation = "agent_spawn.suggest_provider".into();
    wire.expected.required_capabilities = vec!["agent_spawn.suggest_provider.v1".into()];
    wire.body = json!({"schemaVersion":1});
    let suggestion = dispatch(state, &wire).await.unwrap();
    assert_eq!(suggestion["providerId"], "claude");
    assert_eq!(
        suggestion["executionProfile"],
        json!({"kind":"provider_default"})
    );
    assert_eq!(suggestion["providerNotice"]["reason"], "only_login");

    wire.operation = crate::agent_start::OPERATION.into();
    wire.expected.required_capabilities =
        vec![crate::agent_start::CAPABILITY.into(), CAPABILITY.into()];
    wire.body = json!({"schemaVersion":1,"idempotencyKey":"default","note":"Compare options",
        "providerId":"auto","place":{"kind":"project","projectId":"child-result-project"},
        "worktree":{"kind":"project_root"},"prepareOnly":true});
    let start = dispatch(state, &wire).await.unwrap();
    let request = &start["receipt"]["plan"]["request"];
    assert_eq!(request["providerId"], "claude");
    assert_eq!(request["executionProfile"], suggestion["executionProfile"]);
    assert_eq!(start["providerNotice"]["reason"], "only_login");
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
}

/// Synthetic sign-in checks never prepare a login or run a provider.
struct Checks {
    missing: Option<&'static str>,
    slow: Option<&'static str>,
    paid: bool,
    status: Option<bool>,
}

impl provider_credential_profile::ProviderCredentialProfileLaunchPreparer for Checks {
    fn program_missing(&self, provider: &ProviderIdV1) -> bool {
        self.missing == Some(provider.as_str())
    }

    fn prepare(
        &self,
        _: &ProviderIdV1,
        _: &Path,
    ) -> Result<
        dure_provider_profile::PreparedProviderProfileLaunch,
        provider_credential_profile::ProviderCredentialLaunchFailureV1,
    > {
        panic!("preparation must not launch a provider")
    }

    fn observe_login(
        &self,
        provider: &ProviderIdV1,
        _: Option<&Path>,
        _: &[String],
        now: i64,
    ) -> crate::provider_login_observation::ProviderLoginObservationV1 {
        let mut login = crate::provider_login_observation::ProviderLoginObservationV1 {
            account: Some("fixture".into()),
            pay_by_use: self.paid,
            ..Default::default()
        };
        if provider.as_str() == "codex" {
            login.usage.weekly = Some(dure_provider_profile::login_usage::UsageWindowV1 {
                captured_at_ms: now,
                used_percent: 10.0,
                resets_at_ms: Some(now + 60_000),
            });
        }
        login
    }

    fn stored_login<'a>(
        &'a self,
        provider: &'a ProviderIdV1,
        _: &'a ProviderStateEnvironment,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = crate::provider_login_observation::StoredLoginV1>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            crate::provider_login_observation::StoredLoginV1 {
                present: (provider.as_str() == "claude").then_some(false),
                ..Default::default()
            }
        })
    }

    fn login_signed_in<'a>(
        &'a self,
        provider: &'a ProviderIdV1,
        _: &'a ProviderStateEnvironment,
        _: i64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<bool>> + Send + 'a>> {
        Box::pin(async move {
            if self.slow == Some(provider.as_str()) {
                std::future::pending::<()>().await;
            }
            self.status
        })
    }
}

#[tokio::test]
async fn provider_choice_reports_a_cutoff_and_only_preserves_the_sole_ordinary_login() {
    let (_root, mut state, runtime, _) = recovery_pool_fixture(&["east"], &[], |_, _| false).await;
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
    let _repo = super::super::child_result_delivery_tests::register_child_project(state).await;
    let mut wire = orchestration_backend_request(state, "start", "", Value::Null);
    wire.operation = crate::agent_start::OPERATION.into();
    wire.expected.required_capabilities =
        vec![crate::agent_start::CAPABILITY.into(), CAPABILITY.into()];
    for (key, missing, slow, paid) in [
        ("missing", Some("codex"), None, false),
        ("quick", None, Some("claude"), false),
        ("slow", Some("codex"), Some("claude"), false),
        ("uncertain", None, Some("claude"), true),
        ("absent-probe", Some("codex"), None, false),
        ("signed-out", Some("codex"), None, false),
        ("closed-early", Some("claude"), None, false),
        ("failed-list", Some("codex"), None, false),
        ("wrong-home", Some("codex"), None, false),
    ] {
        state.credential_profiles = Arc::new(
            provider_credential_profile::ProviderCredentialProfileRegistry::with_launch_preparer(
                state
                    .descriptor
                    .database_path
                    .parent()
                    .unwrap()
                    .to_path_buf(),
                state.store.clone(),
                Arc::new(Checks {
                    missing,
                    slow,
                    paid,
                    status: match key {
                        "absent-probe" => None,
                        "signed-out" => Some(false),
                        _ => Some(true),
                    },
                }),
            ),
        );
        wire.body = json!({"schemaVersion":1,"idempotencyKey":key,"note":"Compare options",
            "providerId":"auto","place":{"kind":"project","projectId":"child-result-project"},
            "worktree":{"kind":"project_root"},"prepareOnly":true});
        if matches!(key, "closed-early" | "failed-list" | "wrong-home") {
            wire.body["model"] = json!("fixture-model");
        }
        let failure = if key == "wrong-home" {
            "provider_catalog_credential_invalid"
        } else {
            "provider_catalog_closed"
        };
        let answer = crate::provider_model_catalog::CATALOG_FAILURE
            .scope(failure, dispatch(state, &wire))
            .await;
        if paid {
            assert_eq!(answer.unwrap_err().code, "agent_spawn_provider_checking");
            continue;
        }
        if matches!(key, "signed-out" | "wrong-home") {
            assert_eq!(answer.unwrap_err().code, "agent_spawn_no_provider_room");
            continue;
        }
        let answer = answer.unwrap();
        if key == "failed-list" {
            assert_eq!(
                answer["receipt"]["plan"]["request"]["model"],
                "fixture-model"
            );
        }
        let notice = &answer["providerNotice"];
        if key == "quick" {
            assert_eq!(notice["reason"], "room");
            assert_eq!(
                notice["leftOut"],
                json!([{"providerId":"claude","executionProfile":{"kind":"provider_default"},"reason":"unconfirmed"}])
            );
        } else {
            assert_eq!(
                answer["receipt"]["plan"]["request"]["providerId"],
                if key == "closed-early" {
                    "codex"
                } else {
                    "claude"
                }
            );
            assert_eq!(notice["reason"], "only_login");
            assert!(notice.get("leftOut").is_none());
        }
    }
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
}
