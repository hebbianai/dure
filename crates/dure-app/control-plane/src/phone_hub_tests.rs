use super::*;
use std::net::TcpListener;
use std::time::Duration;

/// A toolchain nobody runs: these tests never reach a Host.
fn toolchain(root: &Path) -> HmuxToolchainIdentity {
    HmuxToolchainIdentity {
        executable_path: root.join("hmux"),
        executable_device: "1".into(),
        executable_inode: "1".into(),
        executable_size: "1".into(),
        executable_modified: "1".into(),
        executable_sha256: "0".repeat(64),
        runtime_executable_path: root.join("hmux-runtime"),
        runtime_executable_device: "1".into(),
        runtime_executable_inode: "2".into(),
        runtime_executable_size: "1".into(),
        runtime_executable_modified: "1".into(),
        runtime_executable_sha256: "0".repeat(64),
        discovery_root: root.join("discovery"),
        discovery_device: "1".into(),
        discovery_inode: "3".into(),
    }
}

/// Transcript roots no test writes to.
fn nowhere() -> TranscriptLocations {
    TranscriptLocations {
        roots: dure_provider_profile::transcript::ProviderStateRoots::resolve(
            Path::new("/nonexistent-home"),
            None,
            None,
        ),
        home: None,
    }
}

/// A real relay on loopback.
fn relay() -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    let relay = Arc::new(dure_relay::Relay::new());
    std::thread::spawn(move || dure_relay::serve(&listener, &relay));
    endpoint
}

/// This service, holding the host lock, as `host_when_active` leaves it.
async fn hosting(dure_home: &Path) -> PhoneHubService {
    let service = PhoneHubService::new(dure_home, toolchain(dure_home), nowhere());
    service.host().await.unwrap();
    service
}

async fn ask(service: &PhoneHubService, operation: &str, body: Value) -> Value {
    service
        .dispatch(operation, &body)
        .await
        .unwrap_or_else(|error| panic!("{operation}: {}", error.code))
}

async fn wait_registered(service: &PhoneHubService) -> Value {
    for _ in 0..200 {
        let status = ask(service, STATUS, json!({ "schemaVersion": 1 })).await;
        if status["relay"]["registered"] == true {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the hub never registered with the relay");
}

#[tokio::test]
async fn a_backend_that_does_not_host_answers_nothing() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = PhoneHubService::new(dure_home.path(), toolchain(dure_home.path()), nowhere());

    let refused = service
        .dispatch(STATUS, &json!({ "schemaVersion": 1 }))
        .await
        .unwrap_err();
    assert_eq!(refused.code, "phone_hub_not_hosted");
}

/// Turning the hub on with no identity anywhere mints one, registers with
/// the relay, and pairs, lists and revokes phones as their one writer.
#[tokio::test]
async fn turning_the_hub_on_registers_and_pairs_phones() {
    let dure_home = tempfile::tempdir().unwrap();
    let relay = relay();
    let service = hosting(dure_home.path()).await;
    let status = ask(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    assert_eq!(status["features"], json!(["host.v1"]));
    assert_eq!(status["home"], "absent");

    ask(
        &service,
        ENABLE,
        json!({ "schemaVersion": 1, "relayEndpoint": relay, "ownerChannel": "stable" }),
    )
    .await;
    let status = wait_registered(&service).await;
    assert_eq!(status["home"], "hosted");
    assert_eq!(status["devices"], 0);

    let paired = ask(
        &service,
        PAIR,
        json!({ "schemaVersion": 1, "label": "phone" }),
    )
    .await;
    assert_eq!(paired["serverId"], status["serverId"]);
    assert_eq!(paired["fingerprint"], status["fingerprint"]);
    assert_eq!(paired["relayEndpoint"], relay);
    let devices = ask(&service, DEVICES, json!({ "schemaVersion": 1 })).await;
    assert_eq!(devices["devices"][0]["device_id"], paired["deviceId"]);

    let revoked = ask(
        &service,
        REVOKE,
        json!({ "schemaVersion": 1, "deviceId": paired["deviceId"] }),
    )
    .await;
    assert_eq!(revoked["revoked"], true);

    let off = ask(&service, DISABLE, json!({ "schemaVersion": 1 })).await;
    assert_eq!(off["relay"]["running"], false);
    service.shutdown().await;
}

/// A replacement backend waits for the host lock, which the first lets go
/// only after its relay link has stopped and been joined. It then restores
/// the relay from the home's record and takes the route.
#[tokio::test]
async fn a_replacement_takes_the_relay_route_when_the_first_lets_go() {
    let dure_home = tempfile::tempdir().unwrap();
    let relay = relay();
    let first = hosting(dure_home.path()).await;
    ask(
        &first,
        ENABLE,
        json!({ "schemaVersion": 1, "relayEndpoint": relay, "ownerChannel": "stable" }),
    )
    .await;
    let registered = wait_registered(&first).await;

    let next = tokio::spawn({
        let dure_home = dure_home.path().to_path_buf();
        async move { hosting(&dure_home).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !next.is_finished(),
        "two backends hosted one identity at once"
    );

    first.shutdown().await;
    let next = tokio::time::timeout(Duration::from_secs(10), next)
        .await
        .expect("the replacement never got the host lock")
        .unwrap();
    let status = wait_registered(&next).await;
    assert_eq!(status["serverId"], registered["serverId"]);
    assert_eq!(status["fingerprint"], registered["fingerprint"]);
    next.shutdown().await;
}
