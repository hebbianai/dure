//! What a running hub keeps of how to reach the sidebar's servers (#1246): a
//! real screen publishes it, a paired phone never sees it, and it ends with the
//! last phone, the switch and starting over. The record by itself is
//! `kept_boxes_tests.rs`'s.

use super::*;

/// What the screen knows of its servers and no phone, status or kept sidebar
/// may say.
#[cfg(unix)]
const PRIVATE: [&str; 8] = [
    "gate.invalid",
    "gatekeeper",
    "/keys/gate",
    "gate-alias",
    "gate-trust",
    "gate-route",
    "secret-1",
    "vault.invalid",
];

/// A sidebar with a server that signs in with a key at `host`, and one that
/// signs in with a password.
#[cfg(unix)]
fn servers(host: &str) -> SidebarLayout {
    serde_json::from_value(json!({
        "placements": {}, "desktop_order": [format!("Work at {}", host.len())],
        "remote_hosts": [
            {
                "id": "gate", "name": "Gate", "host": host, "port": 22,
                "user": "gatekeeper", "auth": "key", "secret_id": null,
                "key_path": "/keys/gate", "ssh_config_alias": "gate-alias",
                "known_hosts_name": "gate-trust", "route_digest": "gate-route",
            },
            {
                "id": "vault", "name": "Vault", "host": "vault.invalid", "port": 22,
                "user": "keeper", "auth": "password", "secret_id": "secret-1",
                "key_path": null, "ssh_config_alias": null, "known_hosts_name": null,
            },
        ],
    }))
    .unwrap()
}

fn file(dure_home: &Path) -> PathBuf {
    dure_home
        .join("phone-hub")
        .join(<Vec<dure_phone_hub::box_access::BoxAccess> as kept_file::Kept>::FILE)
}

/// Publish `sidebar` from `screen` and wait until the hub took it.
#[cfg(unix)]
async fn publish(service: &PhoneHubService, screen: &Attachment, sidebar: SidebarLayout) {
    let order = sidebar.desktop_order.clone();
    screen.publish_layout(sidebar);
    let kept = service.kept_layout().await.unwrap();
    until("the hub took the sidebar", async || {
        kept.layout().get().desktop_order == order
    })
    .await;
    service.kept_boxes().await.unwrap().flush();
}

async fn device(service: &PhoneHubService, operation_name: &str, device_id: &Value) -> Value {
    let body = json!({ "schemaVersion": 1, "deviceId": device_id });
    let answer = operation(service, operation_name, body).await;
    service.kept_boxes().await.unwrap().flush();
    answer
}

async fn draw(service: &PhoneHubService) -> Value {
    let body = json!({ "schemaVersion": 1, "label": "My phone" });
    operation(service, DRAW_CODE, body).await
}

async fn off(service: &PhoneHubService) -> Result<Value, BackendDispatchError> {
    service
        .dispatch(DISABLE, &json!({ "schemaVersion": 1 }))
        .await
}

/// The hub keeps how to reach a server in its own file alone: not a password
/// server's address, and no stored password's name. It outlives the screen and
/// this backend.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn how_servers_are_reached_is_kept_and_told_to_nobody() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let phone = Phone::pair(&service).await;
    let (screen, _) = attach(&service, "stable").await.expect("the owner");
    publish(&service, &screen, servers("gate.invalid")).await;

    let kept: Value =
        serde_json::from_slice(&std::fs::read(file(dure_home.path())).unwrap()).unwrap();
    assert_eq!(
        kept,
        json!({
            "box_access_version": 1,
            "boxes": [
                {
                    "id": "gate", "auth": "key", "host": "gate.invalid", "port": 22,
                    "user": "gatekeeper", "key_path": "/keys/gate",
                    "ssh_config_alias": "gate-alias", "known_hosts_name": "gate-trust",
                    "route_digest": "gate-route",
                },
                { "id": "vault", "auth": "password" },
            ],
        })
    );

    let told = async |service: &PhoneHubService| {
        let status = operation(service, STATUS, json!({ "schemaVersion": 1 })).await;
        let sidebar = dure_home.path().join("phone-hub").join(kept_layout::FILE);
        [
            format!("{:?}", phone.catalog().await),
            status.to_string(),
            std::fs::read_to_string(sidebar).unwrap_or_default(),
        ]
    };
    let says_nothing = |told: [String; 3]| {
        for (said, what) in told.iter().zip(["catalog", "status", "kept sidebar"]) {
            for private in PRIVATE {
                assert!(!said.contains(private), "the {what} says {private}: {said}");
            }
        }
    };
    let attached = told(&service).await;
    assert!(attached[0].contains("Gate"), "{}", attached[0]);
    says_nothing(attached);

    drop(screen);
    service.shutdown().await;
    let next = hosting(dure_home.path()).await;
    wait_registered(&next).await;
    let after = told(&next).await;
    assert!(after[0].contains("Gate"), "{}", after[0]);
    assert!(after[2].contains("Gate"), "{}", after[2]);
    says_nothing(after);
    let still: Value =
        serde_json::from_slice(&std::fs::read(file(dure_home.path())).unwrap()).unwrap();
    assert_eq!(still, kept);
    next.shutdown().await;
}

/// A server that moved is kept at its new address alone.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_moved_is_kept_at_its_new_address() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    Phone::pair(&service).await;
    let (screen, _) = attach(&service, "stable").await.expect("the owner");
    publish(&service, &screen, servers("gate.invalid")).await;
    publish(&service, &screen, servers("moved.gate.example")).await;
    let text = std::fs::read_to_string(file(dure_home.path())).unwrap();
    assert!(text.contains("moved.gate.example"), "{text}");
    assert!(!text.contains("gate.invalid"), "{text}");
    service.shutdown().await;
}

/// Turning the hub off deletes it, and what the attached screen publishes
/// meanwhile is not kept. The sidebar, which says no address, is.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn turning_the_hub_off_ends_what_is_kept_of_servers() {
    let dure_home = tempfile::tempdir().unwrap();
    let relay = relay();
    let service = hosting(dure_home.path()).await;
    turn_on(&service, &relay).await;
    Phone::pair(&service).await;
    let (screen, _) = attach(&service, "stable").await.expect("the owner");
    publish(&service, &screen, servers("gate.invalid")).await;
    assert!(file(dure_home.path()).exists());

    let status = off(&service).await.unwrap();
    assert_eq!(status["relay"]["running"], false);
    assert!(!file(dure_home.path()).exists());
    publish(&service, &screen, servers("moved.gate.example")).await;
    assert!(!file(dure_home.path()).exists());

    turn_on(&service, &relay).await;
    assert!(!file(dure_home.path()).exists(), "until it is told again");
    publish(&service, &screen, servers("gate.invalid")).await;
    assert!(file(dure_home.path()).exists());
    service.shutdown().await;
}

/// The hub is off also when the file can't be deleted, and the person hears
/// that something stayed. Trying again deletes it.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_file_that_stays_is_said_when_the_hub_is_turned_off() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    turn_on(&service, &relay()).await;
    Phone::pair(&service).await;
    let stuck = file(dure_home.path());
    std::fs::create_dir(&stuck).unwrap();

    let refused = off(&service).await.unwrap_err();
    assert!(
        refused.code.starts_with("phone_hub_storage_failed"),
        "{}",
        refused.code
    );
    let status = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    assert_eq!(status["relay"]["running"], false);

    std::fs::remove_dir(&stuck).unwrap();
    off(&service).await.unwrap();
    service.shutdown().await;
}

/// A home that broke keeps its folder: turning the hub off deletes the file
/// there, and starting over does before the folder is set aside.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_broken_home_is_left_without_how_servers_are_reached() {
    let start_over = json!({ "schemaVersion": 1, "ownerChannel": "stable" });
    for over in [false, true] {
        let dure_home = tempfile::tempdir().unwrap();
        let service = hosting(dure_home.path()).await;
        turn_on(&service, &relay()).await;
        Phone::pair(&service).await;
        let (screen, _) = attach(&service, "stable").await.expect("the owner");
        publish(&service, &screen, servers("gate.invalid")).await;
        std::fs::remove_file(dure_home.path().join("phone-hub/hub-certificate-key.der")).unwrap();
        let broken = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
        assert_eq!(broken["home"], "broken");
        assert!(file(dure_home.path()).exists(), "it may be put right");

        if over {
            operation(&service, START_OVER, start_over.clone()).await;
            let aside = dure_home.path().join("phone-hub.broken-1");
            assert!(aside.join("hub-devices.json").exists());
            assert!(
                !aside
                    .join(<Vec<dure_phone_hub::box_access::BoxAccess> as kept_file::Kept>::FILE)
                    .exists()
            );
        } else {
            off(&service).await.unwrap();
        }
        assert!(!file(dure_home.path()).exists());
        service.shutdown().await;
    }
}

/// Turning the hub off is kept also where its home broke since it was last
/// read: once that is put right, the hub is still off.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_hub_turned_off_as_its_home_broke_stays_off() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    turn_on(&service, &relay()).await;
    let key = dure_home.path().join("phone-hub/hub-certificate-key.der");
    let away = dure_home.path().join("key");
    std::fs::rename(&key, &away).unwrap();
    off(&service).await.unwrap();
    std::fs::rename(&away, &key).unwrap();
    let status = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    assert_eq!(status["home"], "hosted");
    assert_eq!(status["relay"]["running"], false);
    service.shutdown().await;
}

/// It is there for a phone alone. It goes with the last one, from memory too,
/// while the sidebar and the hub itself stay, and nothing the app publishes
/// after that is kept.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn it_goes_with_the_last_phone() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let (screen, _) = attach(&service, "stable").await.expect("the owner");
    publish(&service, &screen, servers("gate.invalid")).await;
    assert!(!file(dure_home.path()).exists(), "no phone is paired");

    let pair = json!({ "schemaVersion": 1, "label": "phone" });
    let first = operation(&service, PAIR, pair.clone()).await;
    let last = operation(&service, PAIR, pair).await;
    publish(&service, &screen, servers("moved.gate.example")).await;
    assert!(file(dure_home.path()).exists());
    let boxes = service.kept_boxes().await.unwrap();

    device(&service, REVOKE, &first["deviceId"]).await;
    assert!(file(dure_home.path()).exists(), "a phone is left");
    let revoked = device(&service, REVOKE, &last["deviceId"]).await;
    assert_eq!(revoked["revoked"], true);
    assert!(boxes.value().is_empty());
    assert!(!file(dure_home.path()).exists());
    publish(&service, &screen, servers("gate.invalid")).await;
    assert!(boxes.value().is_empty());
    assert!(!file(dure_home.path()).exists());
    service.shutdown().await;
}

/// A code somebody may still redeem counts as a phone. It ends when the code
/// is taken back, and when it runs out with nobody asking the hub anything.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn it_goes_with_the_last_code_nobody_redeemed() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let (screen, _) = attach(&service, "stable").await.expect("the owner");

    let code = draw(&service).await;
    publish(&service, &screen, servers("gate.invalid")).await;
    assert!(file(dure_home.path()).exists());
    device(&service, WITHDRAW_CODE, &code["deviceId"]).await;
    assert!(!file(dure_home.path()).exists());

    draw(&service).await;
    publish(&service, &screen, servers("moved.gate.example")).await;
    assert!(file(dure_home.path()).exists());
    // A code that ran out is one the hub has forgotten.
    let forgotten = Arc::new(PairingCodes::default());
    service
        .hosting
        .lock()
        .await
        .as_mut()
        .expect("hosting")
        .codes = forgotten;
    service.follow(&Weak::new(), true, false).await.unwrap();
    service.kept_boxes().await.unwrap().flush();
    assert!(!file(dure_home.path()).exists());
    service.shutdown().await;
}

/// Removing the last phone works also when the file can't be deleted, and the
/// hub deletes it as soon as it can, at the next start too.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn the_last_phone_goes_though_the_file_stays() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let pair = json!({ "schemaVersion": 1, "label": "phone" });
    let phone = operation(&service, PAIR, pair).await;
    let stuck = file(dure_home.path());
    std::fs::create_dir(&stuck).unwrap();

    let revoked = device(&service, REVOKE, &phone["deviceId"]).await;
    assert_eq!(revoked["revoked"], true);
    let boxes = service.kept_boxes().await.unwrap();
    {
        // The writer may still be trying. Between these two steps it would find
        // no file, and take that for its own work.
        let _disk = boxes.hold_disk();
        std::fs::remove_dir(&stuck).unwrap();
        std::fs::write(&stuck, "gate.invalid").unwrap();
    }
    operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    boxes.flush();
    assert!(!stuck.exists(), "a later request deletes it");
    service.shutdown().await;

    std::fs::write(&stuck, "gate.invalid").unwrap();
    let next = hosting(dure_home.path()).await;
    next.kept_boxes().await.unwrap().flush();
    assert!(!stuck.exists(), "the next start deletes it");
    next.shutdown().await;
}

/// A full Host's own hub has no screen and keeps none, also with a phone, and
/// deletes one it finds.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_full_hosts_own_hub_keeps_none() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    operation(
        &service,
        ENABLE,
        json!({ "schemaVersion": 1, "relayEndpoint": relay(), "host": true }),
    )
    .await;
    wait_registered(&service).await;
    let code = draw(&service).await;
    Phone::redeeming(&code, "Pixel").await.unwrap();
    service.shutdown().await;

    let good = json!({
        "box_access_version": 1, "boxes": [{ "id": "vault", "auth": "password" }],
    });
    crate::private_record::write(&file(dure_home.path()), &good).unwrap();
    let next = hosting(dure_home.path()).await;
    let boxes = next.kept_boxes().await.unwrap();
    boxes.flush();
    assert!(boxes.value().is_empty());
    assert!(!file(dure_home.path()).exists());
    next.shutdown().await;
}

/// Once the app is gone the hub reaches a server itself, by what is kept of it at
/// that moment, and says why it can't. A phone reads nothing of how.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_server_is_the_hubs_own_to_reach_once_the_app_is_gone() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let phone = Phone::pair(&service).await;
    let (screen, _) = attach(&service, "stable").await.expect("the owner");
    publish(&service, &screen, servers("gate.invalid")).await;
    drop(screen);
    until("the app is gone", async || {
        let status = operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
        status["screen"]["attached"] == false
    })
    .await;

    let catalog = phone.catalog().await;
    let why = |id: &str| {
        let mut unreachable = catalog.unreachable.iter();
        unreachable
            .find(|it| it.box_id == id)
            .unwrap()
            .detail
            .clone()
    };
    // A test has no SSH client to follow the alias with.
    assert!(why("gate").contains("SSH config"), "{}", why("gate"));
    assert!(why("vault").contains("password"), "{}", why("vault"));
    let said = format!("{catalog:?}");
    for private in PRIVATE {
        assert!(!said.contains(private), "{private}: {said}");
    }

    let known = {
        let hosting = service.hosting.lock().await;
        hosting.as_ref().expect("hosting").boxes_of_phones()
    };
    assert!(known.access("gate").is_some());
    // Also while a code is live, which keeps the file for the phone that may come.
    draw(&service).await;
    device(&service, REVOKE, &json!(phone.field("deviceId"))).await;
    assert!(file(dure_home.path()).exists());
    assert!(known.access("gate").is_none(), "nobody to dial for");
    Phone::pair(&service).await;
    assert!(known.access("gate").is_some());
    service.shutdown().await;
}
