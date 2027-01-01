use super::*;
use crate::identity::ServerKeySource;
use crate::test_hub::PhoneStream;
use dure_hub_protocol::{catalog, frame, server_key};
use serde_json::{Value, json};
use std::sync::Arc;

const KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";

fn send(hub: &TestHub, token: &str, request: Value, capable: bool) -> PhoneStream {
    let mut greeting = json!({"hub_hello_version": 2, "token":token, "request":request});
    if capable {
        greeting["sends_server_key"] = true.into();
    }
    hub.send(&frame::encode(&greeting, frame::MAX_HELLO_BYTES).unwrap())
}

fn redeem_key(hub: &TestHub, secret: &str, name: &str, key: Value) -> Answer {
    let request = json!({"kind":"redeem_offer_v1", "redemption_id":name, "device_label":"Phone", "public_key":key});
    let mut tls = send(hub, secret, request, true);
    Ok((
        hello::read_ack(&mut tls)?.device_id,
        redemption::read(&mut tls)?,
    ))
}

fn submit(hub: &TestHub, token: &str, key: Value) -> bool {
    let mut tls = send(
        hub,
        token,
        json!({"kind":"server_key_v1","public_key":key}),
        true,
    );
    hello::read_ack(&mut tls).unwrap();
    server_key::read(&mut tls).unwrap().saved
}

fn list(hub: &TestHub, token: &str, capable: bool) -> catalog::HubCatalog {
    let mut tls = send(hub, token, json!({"kind":"catalog"}), capable);
    hello::read_ack(&mut tls).unwrap();
    catalog::read(&mut tls).unwrap()
}

#[test]
fn redemption_keeps_the_first_server_key_across_retries() {
    let hub = hub();
    let code = hub.codes.draw("Phone".into()).unwrap();
    let paired = redeem_key(&hub, &code.secret, "first", json!(KEY)).unwrap();
    let other = KEY.replace("eZJ", "eZK");
    assert_eq!(
        redeem_key(&hub, &code.secret, "first", json!(KEY)).unwrap(),
        paired
    );
    assert_eq!(
        redeem_key(&hub, &code.secret, "first", json!(other)).unwrap(),
        paired
    );
    assert!(is_clean_close(&redeem_key(
        &hub,
        &code.secret,
        "second",
        json!(other)
    )));
    let stored = hub.registry().list(None).unwrap().pop().unwrap();
    assert!(stored.server_key.unwrap().as_str() == KEY);
    assert_eq!(stored.servers.source, Some(ServerKeySource::Redemption));
    assert!(!stored.servers.refused);
    assert_eq!(stored.servers.sends_server_key, Some(true));
}

#[test]
fn malformed_keys_cost_no_pairing_and_are_never_saved_later() {
    let hub = hub();
    for bad in [
        json!(null),
        json!(42),
        json!(false),
        json!([KEY]),
        json!({"key":KEY}),
        json!(""),
        json!(format!("restrict {KEY}")),
        json!(format!("{KEY} comment")),
        json!(format!("{KEY}\n")),
        json!(format!("{KEY}=")),
        json!(format!("{KEY}AAAA")),
        json!(&KEY[..76]),
        json!(KEY.replace(" ", "  ")),
        json!(KEY.replace('/', "_")),
        json!(KEY.replace("ssh-ed25519", "ssh-rsa")),
        json!(KEY.replace("C3Nz", "C3Ny")),
        json!(KEY.replace("AAAAIJd", "AAAAH5d")),
        json!(KEY.replace("eZJ", "eZ!")),
    ] {
        let code = hub.codes.draw("Phone".into()).unwrap();
        let (id, token) = redeem_key(&hub, &code.secret, "r", bad.clone()).unwrap();
        assert!(hub.registry().ask_server_key(&id, true).unwrap());
        assert!(!submit(&hub, &token, bad));
        let phone = hub.registry().list(None).unwrap().pop().unwrap();
        assert!(phone.server_key.is_none() && phone.servers.needs_server_key);
        assert!(!phone.servers.refused);
    }
}

#[test]
fn only_an_asked_redeemed_phone_can_add_a_server_key() {
    let hub = hub();
    let registry = hub.registry();
    assert!(!registry.ask_server_key(hub.phone_id(), true).unwrap());
    assert!(!submit(&hub, hub.token(), json!(KEY)));
    let code = hub.codes.draw("Phone".into()).unwrap();
    let (id, token) = redeem(&hub, &code.secret, "r", "Phone").unwrap();
    let phone = || registry.list(None).unwrap().pop().unwrap();
    assert!(!submit(&hub, &token, json!(KEY)));
    assert!(registry.ask_server_key(&id, true).unwrap());
    assert!(registry.ask_server_key(&id, false).unwrap());
    assert!(!submit(&hub, &token, json!(KEY)));
    assert!(registry.ask_server_key(&id, true).unwrap());
    assert!(submit(&hub, &token, json!(KEY)));
    assert_eq!(phone().servers.source, Some(ServerKeySource::Later));
    assert!(!phone().servers.needs_server_key);
    assert!(!registry.ask_server_key(&id, true).unwrap());
    let file = registry.root().join("hub-devices.json");
    let unchanged = |key: &str, accepted| {
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(submit(&hub, &token, json!(key)), accepted);
        assert_eq!(file.metadata().unwrap().modified().unwrap(), old);
    };
    unchanged(KEY, true);
    let other = KEY.replace("eZJ", "eZK");
    assert!(!submit(&hub, &token, json!(other)));
    assert!(phone().servers.refused);
    unchanged(&other, false);
    assert!(phone().server_key.unwrap().as_str() == KEY);
    assert!(!json!(phone()).to_string().contains(KEY));
    registry.revoke(&id).unwrap();
    assert!(!registry.ask_server_key(&id, true).unwrap());
    assert!(
        !registry
            .save_server_key(&token, KEY.parse().unwrap())
            .unwrap()
    );
}

#[test]
fn removal_and_submission_agree_on_which_won_the_writer() {
    let root = tempfile::tempdir().unwrap();
    let registry = DeviceRegistry::new(root.path());
    let desktop = DeviceRegistry::new(root.path());
    for _ in 0..10 {
        let phone = registry
            .register_redeemed(
                "phone".into(),
                "Phone".into(),
                1,
                "digest".into(),
                &Phone::named("Phone"),
            )
            .unwrap();
        assert!(desktop.ask_server_key(&phone.device_id, true).unwrap());
        let start = Barrier::new(2);
        std::thread::scope(|scope| {
            let save = scope.spawn(|| {
                start.wait();
                registry
                    .save_server_key(&phone.token, KEY.parse().unwrap())
                    .unwrap()
            });
            start.wait();
            let removed = desktop.revoke(&phone.device_id).unwrap().unwrap();
            assert_eq!(save.join().unwrap(), removed.server_key.is_some());
        });
        assert!(registry.load().unwrap().is_empty());
    }
}

#[test]
fn only_the_right_phone_with_the_flag_receives_its_servers() {
    let root = Arc::new(tempfile::tempdir().unwrap());
    let start = || TestHub::start_in(root.clone(), |services| services);
    let hub = start();
    let code = hub.codes.draw("Phone".into()).unwrap();
    let (id, token) = redeem(&hub, &code.secret, "r", "Phone").unwrap();
    let desktop = DeviceRegistry::new(root.path());
    let flag = || {
        desktop
            .list(None)
            .unwrap()
            .pop()
            .unwrap()
            .servers
            .sends_server_key
    };
    assert_eq!(flag(), None);
    assert!(desktop.ask_server_key(&id, true).unwrap());
    let row = catalog::DirectHost {
        id: "dev".into(),
        name: "Dev".into(),
        host: "dev.example".into(),
        port: 22,
        user: "me".into(),
        installed: true,
        host_key_fingerprint: None,
    };
    assert_eq!(list(&hub, &token, true).direct_hosts, None);
    assert_eq!(flag(), Some(true));
    assert!(
        desktop
            .save_direct_hosts(&id, std::slice::from_ref(&row))
            .unwrap()
    );
    let paired = desktop.list(None).unwrap().pop().unwrap();
    assert_eq!(
        paired.direct_hosts.as_deref(),
        Some(std::slice::from_ref(&row))
    );
    assert!(json!(paired).get("direct_hosts").is_none());
    let older = list(&hub, &token, false);
    assert_eq!(flag(), Some(false));
    let another = list(&hub, hub.token(), true);
    for omitted in [older, another] {
        assert!(!omitted.needs_server_key);
        assert_eq!(omitted.direct_hosts, None);
    }
    assert!(
        !desktop
            .save_direct_hosts(&id, &vec![row.clone(); 129])
            .unwrap()
    );
    let escaped = "\0".repeat(256);
    let large = catalog::DirectHost {
        name: escaped.clone(),
        host: escaped,
        ..row.clone()
    };
    assert!(!desktop.save_direct_hosts(&id, &vec![large; 128]).unwrap());
    let mut bad = row.clone();
    bad.port = 0;
    assert!(!desktop.save_direct_hosts(&id, &[row.clone(), bad]).unwrap());
    drop(hub);
    let hub = start();
    let heard = list(&hub, &token, true);
    assert_eq!(flag(), Some(true));
    assert!(heard.needs_server_key);
    assert_eq!(heard.direct_hosts, Some(vec![row]));
    assert!(desktop.save_direct_hosts(&id, &[]).unwrap());
    assert_eq!(list(&hub, &token, true).direct_hosts, Some(vec![]));
    let removed = desktop.revoke(&id).unwrap().unwrap();
    assert!(!desktop.save_direct_hosts(&id, &[]).unwrap());
    assert!(desktop.direct_hosts(&removed).is_none());
}

#[test]
fn a_full_catalog_omits_the_server_update_instead_of_withdrawing_access() {
    let mut catalog = catalog::HubCatalog {
        hub_catalog_version: catalog::HUB_CATALOG_VERSION,
        unreachable: vec![dure_hub_protocol::UnreachableBox {
            box_id: "dev".into(),
            box_label: "Dev".into(),
            detail: String::new(),
        }],
        ..Default::default()
    };
    let free = frame::MAX_CATALOG_BYTES - serde_json::to_vec(&catalog).unwrap().len();
    catalog.unreachable[0].detail = "a".repeat(free);
    catalog.direct_hosts = Some(Vec::new());
    assert!(catalog::encode(&catalog).is_err());
    let bytes = crate::dispatch::whole_catalog(catalog).unwrap();
    let read = catalog::read(&mut bytes.as_slice()).unwrap();
    assert!(read.direct_hosts.is_none());
    assert_eq!(read.unreachable[0].detail.len(), free);
}
