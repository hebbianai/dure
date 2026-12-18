//! What a running hub keeps of how to reach the sidebar's servers (#1246): a
//! real screen publishes it, a paired phone never sees it, and the switch and
//! starting over end it. The record by itself is `kept_boxes_tests.rs`'s.

use super::*;

/// What the screen knows of its servers and no phone, status or kept sidebar
/// may say.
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
    dure_home.join("phone-hub").join(kept_boxes::FILE)
}

/// Publish `sidebar` from `screen` and wait until the hub took it.
async fn publish(service: &PhoneHubService, screen: &Attachment, sidebar: SidebarLayout) {
    let order = sidebar.desktop_order.clone();
    screen.publish_layout(sidebar);
    let kept = service.kept_layout().await.unwrap();
    until("the hub took the sidebar", async || {
        kept.layout().get().desktop_order == order
    })
    .await;
}

async fn off(service: &PhoneHubService) -> Result<Value, BackendDispatchError> {
    service
        .dispatch(DISABLE, &json!({ "schemaVersion": 1 }))
        .await
}

/// The hub keeps how to reach a server in its own file alone: not a password
/// server's address, and no stored password's name. It outlives the screen and
/// this backend.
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

/// A server that moved is kept at its new address alone, also while a phone is
/// connected.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_moved_is_kept_at_its_new_address() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting_on_relay(dure_home.path(), PushService::new(None)).await;
    let phone = Phone::pair(&service).await;
    phone.catalog().await;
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
#[tokio::test(flavor = "multi_thread")]
async fn turning_the_hub_off_ends_what_is_kept_of_servers() {
    let dure_home = tempfile::tempdir().unwrap();
    let relay = relay();
    let service = hosting(dure_home.path()).await;
    turn_on(&service, &relay).await;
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
async fn a_file_that_stays_is_said_when_the_hub_is_turned_off() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    turn_on(&service, &relay()).await;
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
#[tokio::test(flavor = "multi_thread")]
async fn a_broken_home_is_left_without_how_servers_are_reached() {
    let start_over = json!({ "schemaVersion": 1, "ownerChannel": "stable" });
    for over in [false, true] {
        let dure_home = tempfile::tempdir().unwrap();
        let service = hosting(dure_home.path()).await;
        turn_on(&service, &relay()).await;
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
            assert!(!aside.join(kept_boxes::FILE).exists());
        } else {
            off(&service).await.unwrap();
        }
        assert!(!file(dure_home.path()).exists());
        service.shutdown().await;
    }
}
