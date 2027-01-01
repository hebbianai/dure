use super::*;
use dure_app::AgentSpawnJournalStore;

mod queue;

const CAP: &str = "agent_spawn.work_level.v1";
const PROVIDER: &str = "agent_spawn.provider_choice.v1";
const SUGGEST: &str = "agent_spawn.suggest_provider.v1";

fn start(state: &ServiceState, key: &str, level: Value) -> BackendRequest {
    let mut request = orchestration_backend_request(state, "work", "", Value::Null);
    request.operation = crate::agent_start::OPERATION.into();
    request.expected.required_capabilities = vec![
        crate::agent_start::CAPABILITY.into(),
        PROVIDER.into(),
        CAP.into(),
    ];
    request.body = json!({"schemaVersion":1, "idempotencyKey":key, "note":"Describe the changes",
        "providerId":"auto", "place":{"kind":"project", "projectId":"child-result-project"},
        "worktree":{"kind":"project_root"}, "prepareOnly":true, "workLevel":level});
    request
}

fn question(state: &ServiceState, level: Value) -> BackendRequest {
    let mut request = start(state, "unused", Value::Null);
    request.operation = "agent_spawn.suggest_provider".into();
    request.expected.required_capabilities = vec![SUGGEST.into(), CAP.into()];
    request.body = json!({"schemaVersion":1,"providerId":"auto","workLevel":level});
    request
}

/// Give each synthetic login a presence marker and a completed model
/// listing. The ordinary sign-in and usage checks still run.
async fn warm_catalogs(state: &ServiceState, catalog: &Value) {
    use dure_provider_profile::login_evidence::{Identity, ModelList, ModelOwner};
    let provider = ProviderIdV1::new("claude").unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    let home = state.descriptor.database_path.parent().unwrap();
    for account in policy.accounts {
        let id = &account.profile.reference_id;
        let file = home.join(format!("accounts/claude-{id}/.credentials.json"));
        fs::write(file, b"{}").unwrap();
        let now = now_ms().unwrap();
        let profile = account.execution_profile();
        let registry = &state.credential_profiles;
        let seen = registry
            .observe_profile_login(&provider, &profile, now)
            .await
            .unwrap();
        let (stamp, files) = registry
            .suggestion_stamp(&provider, &profile)
            .await
            .unwrap();
        assert_eq!(stamp.present, Some(true));
        let login = registry.lookup.bind(
            Identity {
                provider: provider.clone(),
                profile,
                account: seen.account,
                model_owner: seen.group_identity.map(ModelOwner::AccountGroup).or(files),
                paid: seen.pay_by_use,
                written: stamp.written_at_ms,
            },
            now,
        );
        let models = catalog.clone();
        assert!(
            login
                .models(now, false, std::future::ready(Some(models)))
                .is_none()
        );
        tokio::task::yield_now().await;
        assert_eq!(
            login.models(now, false, async { panic!("duplicate listing") }),
            Some(ModelList::Current(catalog.clone()))
        );
    }
}

async fn set(state: &ServiceState, level: &str, revision: u64, choices: Value) {
    let edit = serde_json::from_value(
        json!({"schemaVersion":1,"expectedRevision":revision,"level":level,
        "change":{"kind":"set","choices":choices}}),
    )
    .unwrap();
    let written = state.store.edit_work_level(&edit).await.unwrap();
    assert!(matches!(written, dure_app::WorkLevelWriteV1::Saved(_)));
}

#[tokio::test]
async fn work_levels_require_separate_support_and_refuse_ambiguous_requests() {
    let (_root, state, _, _) = recovery_pool_fixture(&[], &[], |_, _| false).await;
    for missing in [CAP, PROVIDER] {
        let mut wire = start(&state, "ambiguous", json!({"kind":"easy"}));
        wire.expected
            .required_capabilities
            .retain(|cap| cap != missing);
        wire.expected
            .required_capabilities
            .push("work_levels.v1".into());
        assert_eq!(
            dispatch(&state, &wire).await.unwrap_err().code,
            "backend_capability_required"
        );
    }
    let mut old = question(&state, json!({"kind":"easy"}));
    old.expected.required_capabilities.pop();
    assert_eq!(
        dispatch(&state, &old).await.unwrap_err().code,
        "backend_capability_required"
    );
    for invalid in [
        json!({"providerId":"claude"}),
        json!({"model":"opaque"}),
        json!({"accountChoice":"automatic"}),
        json!({"executionProfile":{"kind":"provider_default"}}),
        json!({"workLevel":{"kind":"hard","executionProfile":{"kind":"provider_default"}}}),
        json!({"workLevel":{"kind":"unknown"}}),
        json!({"workLevel":{"kind":"easy","choices":[]}}),
        json!({"workLevel":null}),
    ] {
        let mut wire = question(&state, json!({"kind":"medium"}));
        wire.body
            .as_object_mut()
            .unwrap()
            .extend(invalid.as_object().unwrap().clone());
        assert_eq!(
            dispatch(&state, &wire).await.unwrap_err().code,
            "agent_spawn_request_invalid",
            "{invalid}"
        );
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn work_levels_pin_both_account_and_effort_for_one_preparation_then_replay_the_plan() {
    let now = now_ms().unwrap() / 1000;
    let (_root, mut state, _, _) = recovery_pool_fixture_on(
        "claude",
        None,
        &["east", "west"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            let read = |id: &str, used: i64| {
                json!({"credentialId":id,"capturedAt":now,"attemptedAt":now,
            "windows":[{"id":"week","kind":"weekly","usedPercent":used,"resetsAt":now+86_400}]})
            };
            fs::write(
                home.join("claude-usage-snapshots.json"),
                json!({"schemaVersion":1,
            "snapshots":[read("east",10),read("west",80)]})
                .to_string(),
            )
            .unwrap();
            false
        },
        None,
    )
    .await;
    let state = Arc::get_mut(&mut state).unwrap();
    state.agent_providers =
        Arc::new(provider_extension::test_local_agent_provider_registry_with_chat(&["claude"]));
    let _project = super::super::child_result_delivery_tests::register_child_project(state).await;
    let service = ProviderIdV1::new("claude").unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&service)
        .await
        .unwrap()
        .unwrap();
    let profile = |id: &str| {
        policy
            .accounts
            .iter()
            .find(|a| a.profile.reference_id == id)
            .unwrap()
            .execution_profile()
    };
    let model = "claude-opus-5-6";
    set(
        state,
        "medium",
        0,
        json!([{"providerId":"claude","model":model,
        "effort":{"kind":"auto","low":"high","high":"xhigh"}}]),
    )
    .await;
    let catalog = json!({"schemaVersion":1, "models":[{"value":model,"supportedEffortLevels":["medium","high","xhigh"]}]});
    warm_catalogs(state, &catalog).await;
    crate::provider_model_catalog::TEST_CATALOG
        .scope(catalog, async {
            let kind = json!({"kind":"medium"});
            let predicted = dispatch(state, &question(state, kind.clone()))
                .await
                .unwrap();
            assert_eq!(predicted["levelRevision"], 1);
            assert_eq!(predicted["executionProfile"], json!(profile("east")));
            assert_eq!(predicted["effort"], "high");
            let mut unsupported = question(state, kind.clone());
            unsupported.body["effort"] = json!("low");
            let refused = dispatch(state, &unsupported).await.unwrap_err();
            assert_eq!(refused.code, "agent_spawn_no_provider_room");
            assert_eq!(
                refused.details.unwrap()["logins"][0]["reason"],
                "unsupported"
            );
            let other = question(state, json!({"kind":"medium","providerId":"codex"}));
            let refused = dispatch(state, &other).await.unwrap_err();
            assert_eq!(
                refused.details.unwrap(),
                json!({"logins":[],
                "services":[{"providerId":"codex","reason":"not_listed"}]})
            );
            set(state, "easy", 1, json!([])).await;
            let saved = state.store.work_levels(None).await.unwrap();
            let mut one = start(
                state,
                "one",
                json!({"kind":"medium","levelRevision":1,"providerId":"claude",
            "executionProfile":profile("west")}),
            );
            one.expected
                .required_capabilities
                .push("agent_spawn.started_by_agent.v1".into());
            one.body["startedByAgent"] = json!(true);
            one.body["effort"] = json!("medium");
            let first = dispatch(state, &one).await.unwrap();
            let plan = &first["receipt"]["plan"]["request"];
            assert_eq!(plan["executionProfile"], json!(profile("west")));
            assert_eq!(plan["effort"], "medium");
            assert!(plan.get("workLevel").is_none());
            // Re-read through the released journal reader. The choice is in
            // a separate row, so the strict receipt still round-trips.
            let stored = state
                .store
                .agent_spawn_receipt_by_idempotency_key("one")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(json!(stored), first["receipt"]);
            assert!(
                state
                    .store
                    .agent_spawn_started_by_agent(&stored.operation_id)
                    .await
                    .unwrap()
            );
            assert!(
                state
                    .store
                    .recorded_work_level(&stored.operation_id)
                    .await
                    .unwrap()
                    .is_some()
            );
            assert_eq!(first["providerNotice"]["workLevel"]["reason"], "override");
            let ordinary = start(state, "two", kind);
            let second = dispatch(state, &ordinary).await.unwrap();
            assert_eq!(
                second["receipt"]["plan"]["request"]["executionProfile"],
                json!(profile("east"))
            );
            assert_eq!(second["receipt"]["plan"]["request"]["effort"], "high");
            assert_eq!(state.store.work_levels(None).await.unwrap(), saved);
            set(state, "medium", 2, json!([])).await;
            let replay = dispatch(state, &one).await.unwrap();
            assert_eq!(replay["receipt"], first["receipt"]);
            for (field, value) in [
                ("effort", json!("high")),
                (
                    "workLevel",
                    json!({"kind":"medium","levelRevision":1,"providerId":"claude",
                    "executionProfile":profile("east")}),
                ),
            ] {
                let original = std::mem::replace(&mut one.body[field], value);
                assert_eq!(
                    dispatch(state, &one).await.unwrap_err().code,
                    "agent_spawn_idempotency_conflict"
                );
                one.body[field] = original;
            }
            one.body["workLevel"]["kind"] = json!("easy");
            assert_eq!(
                dispatch(state, &one).await.unwrap_err().code,
                "agent_spawn_idempotency_conflict"
            );
            let stale = start(state, "stale", json!({"kind":"medium","levelRevision":1}));
            let refused = dispatch(state, &stale).await.unwrap_err();
            assert_eq!(
                refused.details.unwrap(),
                json!({"conflict":true,"workLevel":"medium","levelRevision":1})
            );
            let empty = dispatch(state, &start(state, "empty", json!({"kind":"medium"})))
                .await
                .unwrap_err();
            assert_eq!(empty.code, "agent_spawn_no_provider_room");
            assert_eq!(empty.details.unwrap(), json!({"logins":[],"services":[]}));
        })
        .await;
}

#[tokio::test]
async fn work_levels_catalog_keeps_defaults_separate_from_saved_lists_and_checks_registration() {
    let (_root, state, _, _) = recovery_pool_fixture_on(
        "claude",
        None,
        &["east", "west"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            false
        },
        None,
    )
    .await;
    set(&state, "medium", 0, json!([])).await;
    let saved = state.store.work_levels(None).await.unwrap();
    let request = |reference: &str, folder: &str| {
        let mut wire = orchestration_backend_request(&state, "catalog", "", Value::Null);
        wire.operation = "provider_catalog.read".into();
        wire.expected.required_capabilities = vec!["provider_catalog.read".into()];
        wire.body = json!({"schemaVersion":1, "providerId":"claude",
            "credentialProfile":{"referenceId":reference,"profileDirectoryName":folder}});
        wire
    };
    let opus = json!({"value":"claude-opus-5-6","supportedEffortLevels":["high","xhigh"]});
    let east = json!({"schemaVersion":1,"models":[opus]});
    crate::provider_model_catalog::TEST_CATALOG
        .scope(east.clone(), async {
            let found = dispatch(&state, &request("east", "claude-east"))
                .await
                .unwrap();
            assert_eq!(found["models"], east["models"]);
            assert_eq!(found["workLevels"]["state"], "ready");
            assert_eq!(
                found["workLevels"]["levels"]["medium"][0]["model"],
                opus["value"]
            );
            for (reference, folder, reason) in [
                ("east", "claude-west", "unconfirmed"),
                ("other", "claude-other", "not_allowed"),
            ] {
                let answer = dispatch(&state, &request(reference, folder)).await.unwrap();
                assert_eq!(answer["models"], east["models"]);
                assert_eq!(
                    answer["workLevels"],
                    json!({"state":"unavailable","reason":reason})
                );
            }
            let mut own = request("east", "claude-east");
            own.body["credentialProfile"] = Value::Null;
            let default = dispatch(&state, &own).await.unwrap();
            assert_eq!(default["workLevels"]["reason"], "not_allowed");
        })
        .await;
    crate::provider_model_catalog::TEST_CATALOG
        .scope(json!({"schemaVersion":1,"models":[]}), async {
            let other = dispatch(&state, &request("west", "claude-west"))
                .await
                .unwrap();
            assert_eq!(
                other["workLevels"],
                json!({"state":"ready","levels":{"hard":[],"medium":[],"easy":[]}})
            );
        })
        .await;
    assert_eq!(state.store.work_levels(None).await.unwrap(), saved);
}

async fn catalog_for_own_login(provider: &str) -> Value {
    let (_root, state, _, _) = recovery_pool_fixture(&["east"], &[], |state, home| {
        logins_signed_in(state, home);
        false
    })
    .await;
    let mut request = orchestration_backend_request(&state, "catalog", "", Value::Null);
    request.operation = "provider_catalog.read".into();
    request.expected.required_capabilities = vec!["provider_catalog.read".into()];
    request.body = json!({"schemaVersion":1,"providerId":provider});
    let catalog = json!({"schemaVersion":1,"models":[
        {"value":"claude-opus-5-6","supportedEffortLevels":["high","xhigh"]}
    ]});
    let answer = crate::provider_model_catalog::TEST_CATALOG
        .scope(catalog.clone(), dispatch(&state, &request))
        .await
        .unwrap();
    assert_eq!(answer["models"], catalog["models"]);
    answer["workLevels"].clone()
}

#[tokio::test]
async fn work_levels_catalog_grok_has_no_sign_in_check() {
    assert_eq!(
        catalog_for_own_login("grok").await,
        json!({"state":"unavailable","reason":"unconfirmed"})
    );
}

#[tokio::test]
async fn work_levels_catalog_antigravity_needs_a_selected_account() {
    assert_eq!(
        catalog_for_own_login("antigravity").await,
        json!({"state":"unavailable","reason":"unconfirmed"})
    );
}

#[tokio::test]
async fn work_levels_catalog_needs_no_account_id_to_describe_the_providers_own_models() {
    let levels = catalog_for_own_login("claude").await;
    assert_eq!(levels["state"], "ready");
    assert_eq!(levels["levels"]["medium"][0]["model"], "claude-opus-5-6");
}

#[tokio::test]
async fn work_levels_only_use_the_requested_list_and_effort() {
    let (_root, mut state, _, _) = recovery_pool_fixture_on(
        "claude",
        None,
        &["east"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            false
        },
        None,
    )
    .await;
    let state = Arc::get_mut(&mut state).unwrap();
    state.agent_providers =
        Arc::new(provider_extension::test_local_agent_provider_registry_with_chat(&["claude"]));
    let catalog = json!({"schemaVersion":1,"models":[
        {"value":"claude-fable-5-2","supportedEffortLevels":["high","xhigh"]},
        {"value":"claude-sonnet-5-6","supportedEffortLevels":["medium"]},
        {"value":"claude-opus-5-6","supportedEffortLevels":["high"]}]});
    warm_catalogs(state, &catalog).await;
    crate::provider_model_catalog::TEST_CATALOG.scope(catalog, async {
        // The registry still offers a Codex system login. Its identity
        // cannot be confirmed by this fixture, so an unreadable Claude
        // login must not qualify under the only-login rule.
        let hard = question(state, json!({"kind":"hard"}));
        let unknown = dispatch(state, &hard).await.unwrap_err();
        assert_eq!(unknown.code, "agent_spawn_no_provider_room");
        let details = unknown.details.unwrap();
        let logins = details["logins"].as_array().unwrap();
        assert_eq!(logins.len(), 2);
        let reason = if cfg!(windows) { "unconfirmed" } else { "unknown" };
        assert!(logins.iter().any(|row| row["providerId"] == "claude" && row["reason"] == reason));
        assert!(logins.iter().any(|row| row["providerId"] == "codex" && row["reason"] == "unconfirmed"));
        let home = state.descriptor.database_path.parent().unwrap();
        let now = now_ms().unwrap() / 1000 - 1;
        fs::write(
            home.join("claude-usage-snapshots.json"),
            json!({"schemaVersion":1,"snapshots":[{
                "credentialId":"east","capturedAt":now,"attemptedAt":now,
                "windows":[{"id":"week","kind":"weekly","usedPercent":20,"resetsAt":now+86400}]
            }]}).to_string(),
        ).unwrap();
        for (level, model, effort) in [
            ("hard","claude-fable-5-2","xhigh"),
            ("easy","claude-sonnet-5-6","medium"),
        ] {
            let answer = dispatch(state,&question(state,json!({"kind":level}))).await;
            if cfg!(windows) {
                // A fresh reading cannot replace registered profile links (#1954).
                let error = answer.unwrap_err();
                assert_eq!(error.code, "agent_spawn_no_provider_room");
                assert!(error.details.unwrap()["logins"].as_array().unwrap().iter().any(|row|
                    row["providerId"] == "claude" && row["reason"] == "unconfirmed"));
                continue;
            }
            let result = answer.unwrap();
            assert_eq!(result["levelRevision"],0);
            assert_eq!(result["model"],model);
            assert_eq!(result["effort"],effort);
            assert_eq!(result["providerNotice"]["workLevel"]["reason"],"fixed");
            assert_eq!(result["providerNotice"]["leftOut"][0]["providerId"], "codex");
        }
        let medium = question(state,json!({"kind":"medium"}));
        // A lower endpoint alone does not support the suggested pair.
        assert_eq!(dispatch(state,&medium).await.unwrap_err().code,"agent_spawn_no_provider_room");
        let unconfirmed = json!([{"providerId":"grok","model":"opaque","effort":{"kind":"fixed","value":"high"}}]);
        set(state, "medium", 0, unconfirmed.clone()).await;
        let denied = dispatch(state,&medium).await.unwrap_err();
        assert_eq!(denied.code,"agent_spawn_no_provider_room");
        assert_eq!(denied.details.unwrap(),json!({"logins":[],"services":[{"providerId":"grok","reason":"unconfirmed"}]}));
        let saved = state.store.work_levels(None).await.unwrap();
        assert_eq!(json!(saved.levels["medium"]),unconfirmed);
        assert_eq!(saved.revision,1);
    }).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn work_levels_auto_effort_projects_to_each_reset_before_adding_the_remaining_room() {
    const SPAN: i64 = 6 * 3600;
    let (_root, mut state, _, _) = recovery_pool_fixture_on(
        "claude",
        None,
        &["east", "west"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            false
        },
        None,
    )
    .await;
    let state = Arc::get_mut(&mut state).unwrap();
    state.agent_providers =
        Arc::new(provider_extension::test_local_agent_provider_registry_with_chat(&["claude"]));
    let home = state.descriptor.database_path.parent().unwrap();
    let now = now_ms().unwrap() / 1000 - 2;
    let sample = |login: &str, reset: i64, previous: Option<f64>| {
        json!({"credentialId":login,"capturedAt":now,"attemptedAt":now,
            "windows":[{"id":"week","kind":"weekly","usedPercent":50,"resetsAt":reset}],
            "pace":previous.map(|used| json!([["weekly",{"capturedAt":now-SPAN,"usedPercent":used,"resetsAt":reset}]]))})
    };
    let catalog = json!({"schemaVersion":1,"models":[
        {"value":"claude-opus-5-6","supportedEffortLevels":["high","xhigh"]}]});
    warm_catalogs(state, &catalog).await;
    crate::provider_model_catalog::TEST_CATALOG
        .scope(catalog, async {
            let medium = question(state, json!({"kind":"medium"}));
            // East projects to 10 points left. West projects to 30, then just
            // below 30, then has no comparable sample. Neither list is saved.
            for (previous, expected, reason) in [
                (Some(40.0), "xhigh", "plenty"),
                (Some(39.999), "high", "low"),
                (None, "high", "low"),
            ] {
                fs::write(
                    home.join("claude-usage-snapshots.json"),
                    json!({"schemaVersion":1,"snapshots":[
                        sample("east",now+SPAN,Some(10.0)), sample("west",now+2*SPAN,previous)
                    ]})
                    .to_string(),
                )
                .unwrap();
                let choice = dispatch(state, &medium).await.unwrap();
                assert_eq!(choice["effort"], expected, "{choice}");
                assert_eq!(choice["providerNotice"]["workLevel"]["reason"], reason);
                assert_eq!(choice["levelRevision"], 0);
            }
            assert_eq!(state.store.work_levels(None).await.unwrap().revision, 0);
        })
        .await;
}

#[tokio::test]
async fn work_levels_separate_unconfirmed_services_from_full_and_excluded_logins() {
    let now = now_ms().unwrap() / 1000;
    let (_root, mut state, _, _) = recovery_pool_fixture_on(
        "claude",
        None,
        &["east"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            fs::write(
                home.join("claude-usage-snapshots.json"),
                json!({"schemaVersion":1,
                "snapshots":[{"credentialId":"east","capturedAt":now-2,"attemptedAt":now-2,
                "windows":[{"id":"week","kind":"weekly","usedPercent":100,"resetsAt":now+86400}]}]})
                .to_string(),
            )
            .unwrap();
            false
        },
        None,
    )
    .await;
    let state = Arc::get_mut(&mut state).unwrap();
    state.agent_providers =
        Arc::new(provider_extension::test_local_agent_provider_registry_with_chat(&["claude"]));
    let home = state.descriptor.database_path.parent().unwrap();
    let directory = home.join("accounts/claude-west");
    dure_private_files::create_private_directory(&directory).unwrap();
    let west = state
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
    let model = "claude-opus-5-6";
    let fixed = json!({"kind":"fixed","value":"high"});
    set(
        state,
        "hard",
        0,
        json!([
            {"providerId":"claude","model":model,"effort":fixed},
            {"providerId":"kimi","model":"one","effort":fixed},
            {"providerId":"kimi","model":"two","effort":fixed},
        ]),
    )
    .await;
    let catalog =
        json!({"schemaVersion":1,"models":[{"value":model,"supportedEffortLevels":["high"]}]});
    warm_catalogs(state, &catalog).await;
    crate::provider_model_catalog::TEST_CATALOG
        .scope(catalog, async {
            let mut request = question(state, json!({"kind":"hard"}));
            let mixed = dispatch(state, &request)
                .await
                .unwrap_err()
                .details
                .unwrap();
            assert_eq!(
                mixed["services"],
                json!([{"providerId":"kimi","reason":"unconfirmed"}])
            );
            assert_eq!(mixed["logins"].as_array().unwrap().len(), 1);
            if cfg!(windows) {
                // A kind needs the registered login's model list first (#1954).
                assert_eq!(mixed["logins"][0]["reason"], "unconfirmed");
                assert!(mixed.get("nextRoomAtMs").is_none());
            } else {
                assert_eq!(mixed["logins"][0]["reason"], "limit");
                assert_eq!(mixed["nextRoomAtMs"], (now + 86400) * 1000);
            }
            let pin = AgentExecutionProfileV1::CredentialReference {
                reference_id: west.reference_id,
                credential_generation: Some(west.credential_generation),
            };
            request.body["workLevel"] =
                json!({"kind":"hard","providerId":"claude","executionProfile":pin});
            let excluded = dispatch(state, &request)
                .await
                .unwrap_err()
                .details
                .unwrap();
            assert_eq!(
                excluded,
                json!({"services":[],"logins":[
                    {"providerId":"claude","executionProfile":pin,"reason":"not_allowed"}
                ]})
            );
            request.body = json!({"schemaVersion":1});
            request.expected.required_capabilities = vec![SUGGEST.into()];
            let auto = dispatch(state, &request)
                .await
                .unwrap_err()
                .details
                .unwrap();
            assert!(auto.get("services").is_none());
            let logins = auto["logins"].as_array().unwrap();
            assert_eq!(logins.len(), 2);
            // Ordinary Auto can report the full window without a model list.
            let full = logins
                .iter()
                .find(|entry| entry["providerId"] == "claude")
                .unwrap();
            assert_eq!(full["reason"], "limit");
            assert_eq!(
                full["executionProfile"],
                mixed["logins"][0]["executionProfile"]
            );
            assert_eq!(auto["nextRoomAtMs"], (now + 86400) * 1000);
            if !cfg!(windows) {
                assert_eq!(full, &mixed["logins"][0]);
            }
            assert!(logins.iter().any(|entry| entry["providerId"] == "codex"
                && entry["reason"] == "unsupported"
                && entry["executionProfile"]["kind"] == "provider_default"));
        })
        .await;
}

#[tokio::test]
async fn work_levels_follow_the_fresh_service_readings_only_until_prepared() {
    use super::provider_choice::{allow_claude_and_codex, readings};
    let now = now_ms().unwrap() / 1000;
    let (_root, mut state, runtime, _) = recovery_pool_fixture(&["east"], &[], |state, home| {
        logins_signed_in(state, home);
        readings(home, now, 10, 80);
        false
    })
    .await;
    let state = Arc::get_mut(&mut state).unwrap();
    allow_claude_and_codex(state, &runtime).await;
    let _repo = super::super::child_result_delivery_tests::register_child_project(state).await;
    let home = state.descriptor.database_path.parent().unwrap();
    let row = |id: &str| json!({"value":id,"supportedEffortLevels":["high"]});
    *runtime.login_probe.lock().unwrap() = Some(Probe::Catalog(vec![row("first")]));
    let choose = |provider: &str, id: &str| {
        json!({"providerId":provider,"model":id,
        "effort":{"kind":"fixed","value":"high"}})
    };
    set(
        state,
        "hard",
        0,
        json!([choose("claude", "second"), choose("codex", "first")]),
    )
    .await;
    let plan = async |key: &str| {
        let request = start(state, key, json!({"kind":"hard"}));
        let catalog = json!({"schemaVersion":1,"models":[row("second")]});
        crate::provider_model_catalog::TEST_CATALOG
            .scope(catalog, dispatch(state, &request))
            .await
    };
    if cfg!(windows) {
        // Registered profiles need links that Windows cannot prepare yet (#1954).
        // Even a fresh balance for each provider must not stand in for that check.
        let refusal = plan("one").await.unwrap_err();
        assert_eq!(refusal.code, "agent_spawn_no_provider_room");
        let details = refusal.details.unwrap();
        let logins = details["logins"].as_array().unwrap();
        assert_eq!(logins.len(), 2);
        for id in ["claude", "codex"] {
            assert!(
                logins
                    .iter()
                    .any(|row| row["providerId"] == id && row["reason"] == "unconfirmed")
            );
        }
        assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
        return;
    }
    let first = plan("one").await.unwrap();
    let chosen = &first["receipt"]["plan"]["request"];
    assert_eq!(chosen["providerId"], "codex");
    assert_eq!(chosen["model"], "first");
    readings(home, now, 80, 10);
    let second = plan("two").await.unwrap();
    let chosen = &second["receipt"]["plan"]["request"];
    assert_eq!(chosen["providerId"], "claude");
    assert_eq!(chosen["model"], "second");
    readings(home, now, 100, 100);
    let refusal = plan("three").await.unwrap_err();
    assert_eq!(refusal.code, "agent_spawn_no_provider_room");
    let details = refusal.details.unwrap();
    assert_eq!(details["nextRoomAtMs"], (now + 86400) * 1000);
    assert_eq!(details["services"], json!([]));
    assert_eq!(details["logins"].as_array().unwrap().len(), 2);
    assert_eq!(plan("one").await.unwrap()["receipt"], first["receipt"]);
    assert_eq!(runtime.opens.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn work_levels_report_a_missing_choice_before_a_project_account_restriction() {
    let (_root, state, _, _) = recovery_pool_fixture(&[], &[], |_, _| false).await;
    let _project = super::super::child_result_delivery_tests::register_child_project(&state).await;
    dure_provider_profile::write_project_accounts(
        &state.home,
        &dure_app::ProjectAllowedAccountsRecordV1 {
            schema_version: 1,
            project_id: dure_app::ProjectIdV1::new("child-result-project").unwrap(),
            accounts: vec![dure_app::ProjectAllowedAccountV1 {
                provider_id: ProviderIdV1::new("claude").unwrap(),
                account_id: "east".into(),
                provider_identity: None,
            }],
            updated_at_ms: now_ms().unwrap(),
        },
    )
    .unwrap();
    set(&state, "easy", 0, json!([])).await;
    set(
        &state,
        "hard",
        1,
        json!([{
            "providerId":"claude","model":"fixture","effort":{"kind":"fixed","value":"high"}
        }]),
    )
    .await;
    let stale = start(&state, "stale", json!({"kind":"easy","levelRevision":0}));
    let error = dispatch(&state, &stale).await.unwrap_err();
    assert_eq!(error.code, "agent_spawn_revision_conflict");
    assert_eq!(
        error.details.unwrap(),
        json!({"conflict":true,"workLevel":"easy","levelRevision":0})
    );
    let empty = start(&state, "empty", json!({"kind":"easy"}));
    let mut pin = question(&state, json!({"kind":"hard","providerId":"codex"}));
    pin.body["projectId"] = json!("child-result-project");
    pin.expected
        .required_capabilities
        .push(dure_app::PROJECT_ACCOUNTS_CAPABILITY_V1.into());
    for (request, services) in [
        (empty, json!([])),
        (pin, json!([{"providerId":"codex","reason":"not_listed"}])),
    ] {
        let error = dispatch(&state, &request).await.unwrap_err();
        assert_eq!(error.code, "agent_spawn_no_provider_room");
        assert_eq!(
            error.details.unwrap(),
            json!({"logins":[],"services":services})
        );
    }
}
