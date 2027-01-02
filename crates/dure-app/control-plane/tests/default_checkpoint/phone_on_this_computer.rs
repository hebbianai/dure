//! A phone with this computer, through a real relay and the backend as the CLI
//! starts it (#1954). The app's hub needs no open port: the backend only dials
//! out. A code is good for one phone, and a phone that was removed stays out
//! after the backend was started again.

use super::*;

use dure_hub_protocol::hello::{self, HubRequest};
use dure_hub_protocol::redemption;
use dure_phone_hub::test_phone;

fn field<'a>(code: &'a Value, name: &str) -> &'a str {
    code[name].as_str().unwrap()
}

/// The phone that redeems `code` through the relay: its token, or why it got none.
fn redeem(code: &Value, phone: &str) -> Result<String, String> {
    let relayed = test_phone::through_relay(field(code, "relayEndpoint"), field(code, "serverId"))?;
    let mut tls = test_phone::pinned(relayed, field(code, "fingerprint"));
    let request = HubRequest::RedeemOfferV1 {
        redemption_id: format!("{phone}-redemption").into(),
        device_label: phone.into(),
        known_as: None,
        public_key: None,
    };
    let greeting = hello::encode_hello_for(field(code, "secret"), request).unwrap();
    tls.write_all(&greeting)
        .and_then(|()| tls.flush())
        .map_err(|error| error.to_string())?;
    hello::read_ack(&mut tls).map_err(|error| error.to_string())?;
    redemption::read(&mut tls).map_err(|error| error.to_string())
}

/// Whether the phone with `token` is let in and reads its list.
fn lists(code: &Value, token: &str) -> Result<(), String> {
    let (_, mut stream) = test_phone::ask(
        field(code, "relayEndpoint"),
        field(code, "serverId"),
        field(code, "fingerprint"),
        token,
        HubRequest::Catalog,
    )?;
    dure_hub_protocol::catalog::read(&mut stream)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// The local addresses at which the process `id` waits for connections.
#[cfg(windows)]
fn listening(id: u32) -> Vec<String> {
    let said = Command::new("netstat").args(["-ano"]).output().unwrap();
    assert!(said.status.success());
    String::from_utf8_lossy(&said.stdout)
        .lines()
        .filter_map(|line| {
            let row: Vec<_> = line.split_whitespace().collect();
            // A connection names its other end, and a listener names port 0.
            let listens = match *row.first()? {
                "TCP" => row.get(2)?.ends_with(":0"),
                "UDP" => true,
                _ => false,
            };
            (listens && row.last() == Some(&id.to_string().as_str())).then(|| row[1].to_owned())
        })
        .collect()
}

/// The firewall's rules that name a program in the folder `root`.
#[cfg(windows)]
fn firewall_rules(root: &Path) -> Vec<String> {
    let rules = r"HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules";
    let said = Command::new("reg").args(["query", rules]).output().unwrap();
    assert!(said.status.success());
    let all = String::from_utf8_lossy(&said.stdout).to_lowercase();
    assert!(all.contains("|app="), "the rules name their programs");
    // Its own name is only this test's. The way there may be written shorter.
    let own = root.file_name().unwrap().to_str().unwrap().to_lowercase();
    all.lines()
        .filter(|rule| rule.contains(&own))
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_phone_pairs_without_an_open_port_and_stays_out_once_removed() {
    let _fixture = process_fixture_lock();
    let temporary = crate::fixture_files::private_tempdir("dure-phone-here-");
    let root = temporary.path();
    write_provider_runtime_integration_fixture(root);
    let hmux = write_session_query_fixture(root);
    let start = || {
        let mut listed = cli_command(root, &hmux, &["profiles", "list", "--json"]);
        let started = output_with_recovery(&mut listed);
        assert!(started.status.success(), "{started:?}");
        read_descriptor(root)
    };
    let ask = |backend: &Descriptor, operation: &str, mut body: Value| {
        body["schemaVersion"] = json!(1);
        let answer = backend_request(root, backend, operation, &["phone_hub.v1"], body);
        assert_eq!(answer["kind"], "dure.backend.response", "{answer}");
        answer["result"].clone()
    };
    let registered = |backend: &Descriptor| {
        until(Duration::from_secs(30), "the relay knows the hub", || {
            let status = ask(backend, "phone_hub.status", json!({}));
            (status["relay"]["registered"] == true).then_some(())
        });
    };
    let relay = dure_relay::OnLoopback::serve(dure_relay::Relay::new()).unwrap();
    let relay = relay.endpoint();

    let backend = start();
    until(Duration::from_secs(30), "the backend hosts", || {
        let asked = json!({ "schemaVersion": 1 });
        let answer = backend_request(root, &backend, "phone_hub.status", &["phone_hub.v1"], asked);
        (answer["kind"] == "dure.backend.response").then_some(())
    });
    let on = json!({ "relayEndpoint": relay, "ownerChannel": "stable" });
    ask(&backend, "phone_hub.enable", on);
    registered(&backend);
    let draw = || {
        let label = json!({ "label": "My phone" });
        ask(&backend, "phone_hub.draw_code", label)
    };
    let (first, second) = (draw(), draw());
    #[cfg(windows)]
    {
        assert!(
            listening(std::process::id()).contains(&relay.to_owned()),
            "the relay of this test is found"
        );
        let backend = backend.process_id.try_into().unwrap();
        assert_eq!(listening(backend), [""; 0], "a code is shown");
        assert_eq!(firewall_rules(root), [""; 0]);
    }

    let pixel = redeem(&first, "Pixel").unwrap();
    redeem(&first, "Another phone").expect_err("a code is good for one phone");
    let iphone = redeem(&second, "iPhone").unwrap();
    lists(&first, &pixel).unwrap();
    lists(&second, &iphone).unwrap();

    let gone = json!({ "deviceId": first["deviceId"] });
    ask(&backend, "phone_hub.revoke", gone);
    lists(&first, &pixel).expect_err("the phone was removed");
    lists(&second, &iphone).expect("the hub serves the other one");

    stop_owned_service(root, &backend);
    let next = start();
    assert_ne!(next.process_id, backend.process_id);
    registered(&next);
    lists(&second, &iphone).expect("the other phone stays");
    lists(&first, &pixel).expect_err("a new backend lets it in no more");
    redeem(&first, "Pixel").expect_err("nor does its code");
    #[cfg(windows)]
    {
        let next = next.process_id.try_into().unwrap();
        assert_eq!(listening(next), [""; 0]);
        assert_eq!(firewall_rules(root), [""; 0]);
    }
    stop_owned_service(root, &next);
}
