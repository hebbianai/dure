use super::*;

#[tokio::test]
#[ignore = "requires the pinned native engine and Chromium paths"]
async fn recovery_reclaims_closed_failed_create_slots_before_reopening_profile() {
    let chromium = PathBuf::from(std::env::var("DURE_BROWSER_TEST_CHROMIUM").unwrap());
    let fixture = Fixture::new(&chromium).await;
    let created = fixture.service.dispatch(&fixture.store, &json!({"kind":"profile_create","operation_id":"recovery:profile","label":"Recoverable"})).await.unwrap();
    let id = created["result"]["profile"]["profile"]["profileId"]
        .as_str()
        .unwrap();
    let native = fixture
        .service
        .root
        .address_for(fixture.service.root.durable())
        .unwrap()
        .join("browser-profiles");
    dure_private_files::create_private_directory(&native).unwrap();
    let root = native.join(format!("{:x}", Sha256::digest(id.as_bytes())));
    dure_private_files::create_private_directory(&root).unwrap();
    let claim = root.join("native-claim.json");
    crate::fixture_files::write_private(
        &claim,
        json!({"schemaVersion":1,"profileId":id,"instanceId":"legacy-owner"}).to_string(),
    );
    let evidence: Result<(), BackendDispatchError> = async {
        for index in 0..8 {
            let error = fixture.service.dispatch(&fixture.store, &json!({"kind":"create","operation_id":format!("recovery:blocked-{index}"),"profile_id":id})).await.unwrap_err();
            assert_eq!(error.code, "browser_profile_exit_unconfirmed");
        }
        assert_eq!(fixture.service.slots.available_permits(), 0);
        let error = fixture.service.dispatch(&fixture.store, &json!({"kind":"profile_recover","operation_id":"recovery:witness","profile_id":id})).await.unwrap_err();
        assert_eq!(error.code, "browser_profile_recovery_restart_required");
        // A fixture boot transition exercises legacy compatibility without
        // rebooting this test host. Native new-claim recovery has separate QA.
        let witness = root.join("native-recovery.json");
        let mut value: Value = serde_json::from_slice(&std::fs::read(&witness).unwrap()).unwrap();
        value["boot"] = "00000000-0000-0000-0000-000000000000".into();
        std::fs::write(&witness, value.to_string()).unwrap();
        fixture.service.dispatch(&fixture.store, &json!({"kind":"profile_recover","operation_id":"recovery:after-restart","profile_id":id})).await?;
        assert_eq!(fixture.service.slots.available_permits(), 8);
        let created = fixture.service.dispatch(&fixture.store, &json!({"kind":"create","operation_id":"recovery:reopen","profile_id":id})).await?;
        fixture.service.dispatch(&fixture.store, &json!({"kind":"close","operation_id":"recovery:close","resource":created["result"]["control"]["resource"]})).await?;
        Ok(())
    }.await;
    let cleanup = fixture.finish().await;
    assert!(evidence.is_ok(), "{evidence:?}");
    assert!(cleanup.is_ok(), "{cleanup:?}");
}
