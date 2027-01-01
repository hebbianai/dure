//! A full Host's own hub (#2247): a computer turns it on over SSH, no app is
//! its screen, phones join it only by a code, and its relay link runs only
//! while a phone is paired or may pair.

use super::*;
use dure_hub_protocol::redemption::KnownAs;

/// A copy of `dure_home`'s hub home, in a Dure home of its own.
pub(super) fn copied(dure_home: &Path) -> tempfile::TempDir {
    let copy = tempfile::tempdir().unwrap();
    let directory = crate::ensure_owner_subdirectory(copy.path(), "phone-hub").unwrap();
    for file in std::fs::read_dir(dure_home.join("phone-hub")).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), directory.join(file.file_name())).unwrap();
    }
    copy
}

/// Turn `hub` on as a full Host's own hub at `relay`, as a computer does
/// over SSH, and wait for the relay to take it.
pub(super) async fn turn_on_host(hub: &PhoneHubService, relay: &str) -> Value {
    operation(
        hub,
        ENABLE,
        json!({ "schemaVersion": 1, "relayEndpoint": relay, "host": true }),
    )
    .await;
    wait_registered(hub).await
}

pub(super) async fn refused(hub: &PhoneHubService, operation: &str, body: Value) -> String {
    hub.dispatch(operation, &body)
        .await
        .expect_err("refused")
        .code
}

pub(super) async fn status_of(hub: &PhoneHubService) -> Value {
    operation(hub, STATUS, json!({ "schemaVersion": 1 })).await
}

pub(super) async fn link_runs(hub: &PhoneHubService) -> bool {
    hub.hosting
        .lock()
        .await
        .as_ref()
        .expect("hosting")
        .link
        .status()
        .running
}

/// One step of the backend's own pace, as `host_while` takes it.
pub(super) async fn paced(hub: &PhoneHubService) {
    hub.follow(&Weak::new(), true, false).await.unwrap();
}

/// What keeps the link up for a while is over: whoever turned the hub on drew
/// no code in its time, and a removed phone had its moment to hear so.
pub(super) async fn turned_on_long_ago(hub: &PhoneHubService) {
    let mut hosting = hub.hosting.lock().await;
    let hosting = hosting.as_mut().expect("hosting");
    hosting.wanted_until = None;
    hosting.last_words_until = None;
}

/// A hub that is dropped without a shutdown leaves nothing running: its relay
/// link's thread would otherwise hold all that the hub serves for good.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_dropped_hub_ends_its_link_and_lets_go_of_what_it_served() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    turn_on(&service, &relay()).await;
    let (link, kept) = {
        let hosting = service.hosting.lock().await;
        let hosting = hosting.as_ref().expect("hosting");
        (Arc::downgrade(&hosting.link), Arc::downgrade(&hosting.kept))
    };
    drop(service);
    until("the link's thread ended", async || link.strong_count() == 0).await;
    until("the kept layout went", async || kept.strong_count() == 0).await;
}

async fn draw(hub: &PhoneHubService) -> Value {
    operation(
        hub,
        DRAW_CODE,
        json!({ "schemaVersion": 1, "label": "My phone" }),
    )
    .await
}

/// Who the phone is at the computer that drew its code.
fn at_the_laptop() -> KnownAs {
    KnownAs {
        computer: identity::fingerprint_of_der(b"the laptop's certificate"),
        device_id: "device_0123456789abcdef".into(),
    }
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "phone hub is not enabled on Windows")]
async fn only_the_computers_hub_takes_server_keys() {
    use dure_hub_protocol::server_key::{HubServerKeyResult, ServerKey};
    let key: ServerKey =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ"
            .parse()
            .unwrap();
    for computer in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let service = hosting(home.path()).await;
        if computer {
            turn_on(&service, &relay()).await;
        } else {
            turn_on_host(&service, &relay()).await;
        }
        let registry = test_support::phone_registry(&service).await;
        Phone::redeeming_with_key(&draw(&service).await, "first", None, Some(key.clone()))
            .await
            .unwrap();
        let first = registry.list(None).unwrap().remove(0);
        assert_eq!(first.server_key.is_some(), computer);
        let phone = Phone::redeeming(&draw(&service).await, "second")
            .await
            .unwrap();
        assert!(
            registry
                .ask_server_key(phone.field("deviceId"), true)
                .unwrap()
        );
        let result: HubServerKeyResult = phone
            .ask(HubRequest::ServerKeyV1 {
                public_key: Some(key.clone()),
            })
            .await;
        assert_eq!(result.saved, computer);
        assert_eq!(
            registry.list(None).unwrap()[1].server_key.is_some(),
            computer
        );
        service.shutdown().await;
    }
}

/// Phones join a full Host's own hub only by a code, which names who each
/// phone is at the computer that drew it. No app is its screen, and its
/// phones read its rows with no sidebar.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_hosts_own_hub_pairs_phones_by_code_alone() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    let status = status_of(&service).await;
    assert!(
        status["features"]
            .as_array()
            .unwrap()
            .contains(&json!("host_hub.v1")),
        "{status}"
    );
    assert_eq!(status["hostHub"], false);

    let status = turn_on_host(&service, &relay()).await;
    assert_eq!(status["home"], "hosted");
    assert_eq!(status["hostHub"], true);
    assert_eq!(status["ownerChannel"], Value::Null);
    assert_eq!(
        refused(
            &service,
            PAIR,
            json!({ "schemaVersion": 1, "label": "phone" })
        )
        .await,
        CODES_ONLY
    );

    let code = draw(&service).await;
    assert_eq!(code["serverId"], status["serverId"]);
    let phone = Phone::redeeming_as(&code, "Pixel", Some(at_the_laptop()))
        .await
        .unwrap();
    let devices = operation(&service, DEVICES, json!({ "schemaVersion": 1 })).await;
    assert_eq!(devices["devices"][0]["device_id"], code["deviceId"]);
    assert_eq!(
        devices["devices"][0]["known_as"],
        serde_json::to_value(at_the_laptop()).unwrap()
    );
    assert_eq!(phone.catalog().await.layout, None);
    // The person's own computer asks about it once it has connected, and tells
    // this hub.
    let devices = operation(&service, DEVICES, json!({ "schemaVersion": 1 })).await;
    assert_eq!(devices["devices"][0]["answers_allowed"], false);

    #[cfg(unix)]
    for channel in ["stable", "dev"] {
        let refused = attach(&service, channel).await.expect_err("no app's");
        assert!(matches!(refused, AttachError::Refused(Refusal::NotOwner)));
    }
    service.shutdown().await;
}

/// What the app with the key of `seed` sends when the person answers.
fn signed(seed: u8, server_id: &Value, device_id: &Value, allow: bool, at_ms: u64) -> Value {
    use ring::signature::{Ed25519KeyPair, KeyPair as _};
    let (server_id, device_id) = (server_id.as_str().unwrap(), device_id.as_str().unwrap());
    let key = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
    let bytes = dure_phone_hub::signed_answers::signed_bytes(server_id, device_id, allow, at_ms);
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|byte| format!("{byte:02x}")).collect() };
    json!({
        "schemaVersion": 1,
        "deviceId": device_id,
        "allow": allow,
        "atMs": at_ms,
        "key": hex(key.public_key().as_ref()),
        "signature": hex(key.sign(&bytes).as_ref()),
    })
}

/// The app with the key of `seed` puts its key there, as it does over SSH.
fn put_key(dure_home: &Path, seed: u8) {
    let key = signed(seed, &json!(""), &json!(""), true, 0)["key"].clone();
    let file = dure_home.join(dure_phone_hub::signed_answers::KEY_FILE);
    crate::private_record::write(&file, &json!({ "key": key })).unwrap();
}

/// A Host's phone may answer for the person once the app whose key is there says
/// so, signed for this hub. No request puts a key there, and each answer counts
/// once.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_hosts_phone_answers_once_the_persons_app_signed_for_it() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    let server = turn_on_host(&service, &relay()).await["serverId"].clone();
    let code = draw(&service).await;
    let device = &code["deviceId"];
    let allowed = async || {
        let devices = operation(&service, DEVICES, json!({ "schemaVersion": 1 })).await;
        devices["devices"][0]["answers_allowed"].clone()
    };
    let refused = async |body: Value| refused(&service, PHONE_ANSWERS, body).await;
    put_key(dure_home.path(), 1);
    // Whoever reads the code is not known yet, so nobody can be allowed.
    let unread = refused(signed(1, &server, device, true, 5)).await;
    assert_eq!(unread, "phone_answers_phone_unknown");
    let phone = Phone::redeeming_as(&code, "Pixel", None).await.unwrap();
    phone.catalog().await;

    let key_file = dure_home
        .path()
        .join(dure_phone_hub::signed_answers::KEY_FILE);
    std::fs::remove_file(&key_file).unwrap();
    let no_key = refused(signed(1, &server, device, true, 5)).await;
    assert_eq!(no_key, "phone_answers_no_key");
    assert!(!key_file.exists());
    assert_eq!(allowed().await, false);

    put_key(dure_home.path(), 1);
    let mut changed = signed(1, &server, device, false, 5);
    changed["allow"] = json!(true);
    let elsewhere = signed(1, &json!("another-server"), device, true, 5);
    for body in [changed, elsewhere] {
        assert_eq!(refused(body).await, "phone_answers_not_signed");
    }
    let other = refused(signed(2, &server, device, true, 5)).await;
    assert_eq!(other, "phone_answers_other_app");
    assert_eq!(allowed().await, false);

    let allow = signed(1, &server, device, true, 5);
    // The second is the first sent again, as when its reply was lost.
    for _ in 0..2 {
        operation(&service, PHONE_ANSWERS, allow.clone()).await;
        assert_eq!(allowed().await, true);
    }
    operation(
        &service,
        PHONE_ANSWERS,
        signed(1, &server, device, false, 6),
    )
    .await;
    // The answer before, sent again.
    assert_eq!(refused(allow).await, "phone_answers_clock_behind");
    assert_eq!(allowed().await, false);

    // The person replaced the key with another app's.
    put_key(dure_home.path(), 2);
    let before = refused(signed(1, &server, device, true, 7)).await;
    assert_eq!(before, "phone_answers_other_app");
    // Its clock is behind the first one's.
    operation(&service, PHONE_ANSWERS, signed(2, &server, device, true, 3)).await;
    assert_eq!(allowed().await, true);
    // With the first one's back, its old answers still don't count.
    put_key(dure_home.path(), 1);
    let repeated = refused(signed(1, &server, device, true, 5)).await;
    assert_eq!(repeated, "phone_answers_clock_behind");

    // A key file that others may write, or a link, is one the app can replace.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o666)).unwrap();
        let loose = refused(signed(1, &server, device, true, 9)).await;
        assert_eq!(loose, "phone_answers_other_app");
        let linked = dure_home.path().join("linked");
        std::fs::rename(&key_file, &linked).unwrap();
        std::fs::set_permissions(&linked, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&linked, &key_file).unwrap();
        let link = refused(signed(1, &server, device, true, 9)).await;
        assert_eq!(link, "phone_answers_other_app");
    }
    service.shutdown().await;
}

/// An app's hub takes no such answer: its app writes it.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn an_apps_hub_takes_no_signed_answer() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    let server = turn_on(&service, &relay()).await["serverId"].clone();
    let body = signed(1, &server, &json!("device_1"), true, 5);
    assert_eq!(
        refused(&service, PHONE_ANSWERS, body).await,
        CHOICES_FROM_SCREEN
    );
    service.shutdown().await;
}

/// A full Host's own hub never begins where an app's identity may be, and
/// a home stays the one it is: an app's never becomes a Host's, nor the
/// other way round. A request names exactly one owner.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_hosts_own_hub_never_takes_an_apps_place() {
    let relay = relay();
    let host = json!({ "schemaVersion": 1, "relayEndpoint": relay, "host": true });
    for marker in [
        dure_session_runtime::app_instance_marker::APP_INSTANCE_LOCK.to_string(),
        format!(
            "channels/beta/{}",
            dure_session_runtime::app_instance_marker::APP_INSTANCE_LOCK
        ),
    ] {
        let dure_home = tempfile::tempdir().unwrap();
        let file = dure_home.path().join(&marker);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "").unwrap();
        let service = hosting(dure_home.path()).await;
        assert_eq!(refused(&service, ENABLE, host.clone()).await, APP_HOME);
        assert_eq!(status_of(&service).await["home"], "absent", "{marker}");
        service.shutdown().await;
    }

    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    turn_on(&service, &relay).await;
    assert_eq!(refused(&service, ENABLE, host.clone()).await, APP_HOME);
    assert_eq!(status_of(&service).await["ownerChannel"], "stable");
    service.shutdown().await;

    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    turn_on_host(&service, &relay).await;
    let app = json!({ "schemaVersion": 1, "relayEndpoint": relay, "ownerChannel": "stable" });
    assert_eq!(refused(&service, ENABLE, app).await, HOST_HOME);
    for body in [
        json!({ "schemaVersion": 1, "relayEndpoint": relay }),
        json!({ "schemaVersion": 1, "relayEndpoint": relay, "ownerChannel": "@host" }),
        json!({ "schemaVersion": 1, "relayEndpoint": relay, "ownerChannel": "Stable" }),
        json!({
            "schemaVersion": 1, "relayEndpoint": relay, "ownerChannel": "stable", "host": true,
        }),
        json!({ "schemaVersion": 1, "relayEndpoint": relay, "host": true, "appData": "/app" }),
    ] {
        assert_eq!(
            refused(&service, ENABLE, body.clone()).await,
            "phone_hub_request_invalid",
            "{body}"
        );
    }
    assert_eq!(status_of(&service).await["hostHub"], true);
    service.shutdown().await;
}

/// A broken Host's hub begins again as a Host's, and not where an app has
/// used the Dure home since.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_broken_hosts_own_hub_starts_over_as_the_hosts() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    turn_on_host(&service, &relay()).await;
    let broken = || {
        std::fs::remove_file(dure_home.path().join("phone-hub/hub-certificate-key.der")).unwrap();
    };
    broken();
    let start_over = json!({ "schemaVersion": 1, "host": true });
    let status = operation(&service, START_OVER, start_over.clone()).await;
    assert_eq!(
        (status["home"].clone(), status["hostHub"].clone()),
        (json!("hosted"), json!(true))
    );

    broken();
    std::fs::write(
        dure_home
            .path()
            .join(dure_session_runtime::app_instance_marker::APP_INSTANCE_LOCK),
        "",
    )
    .unwrap();
    assert_eq!(refused(&service, START_OVER, start_over).await, APP_HOME);
    service.shutdown().await;
}

/// No screen turns a full Host's own hub off, so it holds a place at the
/// relay only while a phone may reach it: while the computer that turned it
/// on draws a code, while a code may be redeemed, and while a phone is
/// paired. A backend that starts again takes its phones' route by itself,
/// and an unused hub's it does not.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_hosts_own_hubs_link_runs_only_while_a_phone_may_reach_it() {
    let dure_home = tempfile::tempdir().unwrap();
    let relay = relay();
    let service = hosting(dure_home.path()).await;
    turn_on_host(&service, &relay).await;
    paced(&service).await;
    assert!(link_runs(&service).await, "turned on to draw a code");
    turned_on_long_ago(&service).await;
    paced(&service).await;
    assert!(!link_runs(&service).await);
    assert_eq!(status_of(&service).await["relay"]["running"], false);
    // A code drawn now names the relay the hub registers with again.
    let code = draw(&service).await;
    assert_eq!(code["relayEndpoint"], relay);
    assert!(link_runs(&service).await);
    wait_registered(&service).await;
    operation(
        &service,
        WITHDRAW_CODE,
        json!({ "schemaVersion": 1, "deviceId": code["deviceId"] }),
    )
    .await;
    assert!(!link_runs(&service).await);

    turn_on_host(&service, &relay).await;
    let code = draw(&service).await;
    turned_on_long_ago(&service).await;
    paced(&service).await;
    assert!(link_runs(&service).await, "the code may still be redeemed");
    operation(
        &service,
        WITHDRAW_CODE,
        json!({ "schemaVersion": 1, "deviceId": code["deviceId"] }),
    )
    .await;
    assert!(!link_runs(&service).await);

    turn_on_host(&service, &relay).await;
    let code = draw(&service).await;
    let phone = Phone::redeeming(&code, "Pixel").await.unwrap();
    service.shutdown().await;
    let restarted = hosting(dure_home.path()).await;
    wait_registered(&restarted).await;
    phone.catalog().await;
    turned_on_long_ago(&restarted).await;
    paced(&restarted).await;
    assert!(link_runs(&restarted).await, "a phone is paired");

    operation(
        &restarted,
        REVOKE,
        json!({ "schemaVersion": 1, "deviceId": code["deviceId"] }),
    )
    .await;
    assert!(link_runs(&restarted).await, "the removed phone may ask why");
    turned_on_long_ago(&restarted).await;
    paced(&restarted).await;
    assert!(!link_runs(&restarted).await);
    restarted.shutdown().await;
    let unused = hosting(dure_home.path()).await;
    paced(&unused).await;
    assert!(!link_runs(&unused).await);
    unused.shutdown().await;
}

/// Its phones reach a full Host's own hub through the relay they paired at,
/// so another computer that turns it on elsewhere changes nothing for them.
/// One without phones goes where it is turned on.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_hosts_own_hub_keeps_the_relay_its_phones_reach() {
    let (first, second) = (relay(), relay());
    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    assert_eq!(
        turn_on_host(&service, &first).await["relay"]["endpoint"],
        first
    );
    assert_eq!(
        turn_on_host(&service, &second).await["relay"]["endpoint"],
        second
    );

    let phone = Phone::redeeming(&draw(&service).await, "Pixel")
        .await
        .unwrap();
    assert_eq!(phone.field("relayEndpoint"), second);
    let status = turn_on_host(&service, &first).await;
    assert_eq!(status["relay"]["endpoint"], second);
    phone.catalog().await;
    assert_eq!(draw(&service).await["relayEndpoint"], second);
    service.shutdown().await;
}

/// No screen tells a full Host's own hub the person's alert rules, so a
/// computer does, and they hold across a restart. An app's home takes them from
/// its screen alone.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_hosts_own_hub_takes_the_persons_rules_from_a_computer() {
    let rules = json!({
        "schemaVersion": 1, "managedAgentDone": true, "agentMessages": true,
    });
    let relay = relay();
    let app_home = tempfile::tempdir().unwrap();
    let app = hosting(app_home.path()).await;
    turn_on(&app, &relay).await;
    assert_eq!(
        refused(&app, ALERT_RULES, rules.clone()).await,
        CHOICES_FROM_SCREEN
    );
    app.shutdown().await;

    let dure_home = tempfile::tempdir().unwrap();
    let service = hosting(dure_home.path()).await;
    turn_on_host(&service, &relay).await;
    // Told before there is a phone, as by a computer that sets the hub up.
    operation(&service, ALERT_RULES, rules).await;
    let code = draw(&service).await;
    Phone::redeeming(&code, "Pixel").await.unwrap();
    service.shutdown().await;

    let restarted = hosting(dure_home.path()).await;
    let alerting = restarted.alerting().expect("the hub raises alerts");
    assert_eq!(
        alerting.owner.rules(),
        // An older computer's rule for managed agents is taken and left
        // (#3124).
        AlertRules {
            agent_messages: true,
        }
    );
    restarted.shutdown().await;
}

/// A copied or restored home names no relay route of its own until it is
/// turned on there, and then only as the kind of home it was: an app's
/// copied identity never becomes a Host's, with its phones, nor the other
/// way round. A copy of a Host's own hub keeps its rules meanwhile.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    windows,
    ignore = "the phone hub can't be turned on on Windows yet (#1954)"
)]
async fn a_copied_home_is_turned_on_only_as_the_kind_it_was() {
    let relay = relay();
    let host = json!({ "schemaVersion": 1, "relayEndpoint": relay, "host": true });
    let app = json!({ "schemaVersion": 1, "relayEndpoint": relay, "ownerChannel": "stable" });

    let apps = tempfile::tempdir().unwrap();
    let original = hosting(apps.path()).await;
    turn_on(&original, &relay).await;
    original.shutdown().await;
    let copy = copied(apps.path());
    let service = hosting(copy.path()).await;
    assert_eq!(refused(&service, ENABLE, host.clone()).await, APP_HOME);
    service.shutdown().await;

    let hosts = tempfile::tempdir().unwrap();
    let original = hosting(hosts.path()).await;
    turn_on_host(&original, &relay).await;
    let code = draw(&original).await;
    Phone::redeeming(&code, "Pixel").await.unwrap();
    original.shutdown().await;
    let copy = copied(hosts.path());
    let service = hosting(copy.path()).await;
    assert_eq!(status_of(&service).await["home"], "copied");
    // Off there already. Its phones are the original's, which still has them.
    let give_up = json!({ "schemaVersion": 1, "host": true });
    let off = operation(&service, DISABLE, give_up).await;
    assert_eq!(off["devices"], 1);
    assert_eq!(off["untoldPhones"], json!([]));
    assert_eq!(
        refused(
            &service,
            PAIR,
            json!({ "schemaVersion": 1, "label": "phone" })
        )
        .await,
        CODES_ONLY
    );
    assert_eq!(refused(&service, ENABLE, app).await, HOST_HOME);
    let status = operation(&service, ENABLE, host).await;
    assert_eq!(
        (status["home"].clone(), status["hostHub"].clone()),
        (json!("hosted"), json!(true))
    );
    service.shutdown().await;
}
