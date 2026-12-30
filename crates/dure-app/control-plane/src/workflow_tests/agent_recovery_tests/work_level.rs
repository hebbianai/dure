use super::*;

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
