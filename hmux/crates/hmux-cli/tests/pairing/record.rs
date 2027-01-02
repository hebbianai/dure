use super::*;
use serde_json::{Value, json};

fn key(seed: u8) -> String {
    sample_public_key(seed)
        .rsplit_once(' ')
        .unwrap()
        .0
        .to_owned()
}

fn report(output: std::process::Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

impl Fixture {
    fn start_record(&self, id: &str, input: &str, args: &[&str]) -> Child {
        let mut child = self
            .command()
            .args(["pair", "record", "--json", "--device-id", id])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child
    }

    fn record(&self, input: &str, args: &[&str]) -> Value {
        report(
            self.start_record("phone", input, args)
                .wait_with_output()
                .unwrap(),
        )
    }

    fn devices_on_disk(&self) -> Value {
        serde_json::from_slice::<Value>(&read(&self.devices())).unwrap()["devices"].take()
    }
}

#[test]
fn record_needs_no_inventory_and_reserves_the_id_for_the_phone() {
    let f = Fixture::remote_only();
    let inventory = read(&f.inventory());
    std::fs::remove_file(f.inventory()).unwrap();
    let phone = key(255);
    assert_eq!(
        f.record(
            &format!("{phone}\n"),
            &["--device-name=My phone", "--writable", "--set-aside=unused"]
        ),
        json!({"schemaVersion":1,"outcome":"recorded","setAside":false})
    );
    let devices = f.devices_on_disk();
    assert_eq!(devices.as_array().unwrap().len(), 1);
    let device = &devices[0];
    assert_eq!(device["device_id"], "phone");
    assert_eq!(device["device_name"], "My phone");
    assert_eq!(device["fingerprint"], fingerprint_of(&phone));
    assert_eq!(device["hosts"], json!([]));
    let line = device["authorized_keys_entry"].as_str().unwrap();
    assert!(line.contains("--role controller") && line.contains("--allow-create"));
    assert!(line.ends_with(&format!(",restrict {phone} hmux-pairing:phone")));
    let before = read(&f.devices());
    std::fs::write(f.inventory(), inventory).unwrap();
    let start = f
        .command()
        .args(["pair", "start", "--device-id=phone", "--remote-only"])
        .output()
        .unwrap();
    assert!(!start.status.success());
    assert!(String::from_utf8_lossy(&start.stderr).contains("already paired"));
    assert_eq!(read(&f.devices()), before);
    assert!(!f.path("ssh.log").exists());
}

#[test]
fn record_requires_one_canonical_ed25519_key_and_valid_metadata() {
    let f = Fixture::remote_only();
    let phone = key(255);
    let mut blob = base64::engine::general_purpose::STANDARD
        .decode(&phone[12..])
        .unwrap();
    let encoded = |bytes: &[u8]| {
        format!(
            "ssh-ed25519 {}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    };
    let short = encoded(&blob[..50]);
    blob[18] = 31;
    let wrong_size = encoded(&blob);
    blob[4] = b'x';
    blob[18] = 32;
    for input in [
        String::new(),
        format!("restrict {phone}"),
        sample_public_key(1),
        format!("{phone}\n{phone}"),
        format!("{phone}\n\n"),
        format!("{phone}\r\n"),
        format!("{phone}\0"),
        format!("{phone} "),
        format!(" {phone}"),
        phone.replace(' ', "\t"),
        phone.replace('/', "_"),
        format!("{phone}="),
        phone.replace("ssh-ed25519", "ssh-rsa"),
        short,
        wrong_size,
        encoded(&blob),
        format!("{phone}\n{}", "x".repeat(1024)),
    ] {
        assert!(
            !f.start_record("phone", &input, &[])
                .wait()
                .unwrap()
                .success(),
            "{input:?}"
        );
        assert!(!f.devices().exists());
    }
    for (id, args) in [
        ("bad id", &[][..]),
        ("phone", &["--set-aside=bad id"]),
        ("phone", &["--device-name=My OpenSSH PRIVATE key"]),
        ("phone", &["--writable", "--forced-command=other"]),
    ] {
        assert!(!f.start_record(id, &phone, args).wait().unwrap().success());
        assert!(!f.devices().exists());
    }
    std::fs::write(f.devices(), b"{broken").unwrap();
    let result = f
        .start_record("phone", &phone, &[])
        .wait_with_output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("unreadable"));
    assert_eq!(read(&f.devices()), b"{broken");
}

#[test]
fn record_compares_the_entry_in_a_registry_from_before_host_pins() {
    let f = Fixture::remote_only();
    let legacy = json!({"version":1,"devices":[{
        "device_id":"phone", "device_name":"old phone",
        "fingerprint":fingerprint_of(&key(8)),
        "authorized_keys_entry":format!("command=\"hmux mobile-gateway\",restrict {} hmux-pairing:phone", key(9)),
        "paired_at_unix_ms":1,
        "hosts":[{"id":"build","name":"build","host":"build.example","port":22,
                  "user":"builder","auth":"auto","this_laptop":false,"installed":true}]
    }]}).to_string();
    std::fs::write(f.devices(), &legacy).unwrap();
    assert_eq!(f.record(&key(9), &[])["outcome"], "known");
    assert_eq!(f.record(&key(8), &[])["outcome"], "conflict");
    assert_eq!(read(&f.devices()), legacy.as_bytes());
}

#[test]
fn record_preserves_existing_pairings_until_a_distinct_id_is_available() {
    let f = Fixture::remote_only();
    f.pair_build("phone", &["--writable"]);
    f.pair_phone("taken", &[]);
    let before = read(&f.devices());
    assert_eq!(
        f.record(&key(9), &["--device-name=Changed", "--set-aside=unused"]),
        json!({"schemaVersion":1,"outcome":"known","setAside":false})
    );
    assert_eq!(read(&f.devices()), before);
    assert_eq!(
        f.record(&key(8), &[]),
        json!({"schemaVersion":1,"outcome":"conflict","setAside":false})
    );
    assert_eq!(read(&f.devices()), before);
    for id in ["phone", "taken"] {
        let mut child = f.start_record("phone", &key(8), &["--set-aside", id]);
        assert!(!child.wait().unwrap().success());
        assert_eq!(read(&f.devices()), before);
    }
}

#[test]
fn an_open_invitation_rechecks_the_id_after_record() {
    let f = Fixture::remote_only();
    let pairing = f.start_pairing_with(&["--device-id=phone", "--remote-only"]);
    assert_eq!(
        f.record(&key(8), &[]),
        json!({"schemaVersion":1,"outcome":"recorded","setAside":false})
    );
    let before = read(&f.devices());
    let answer = pairing.request(&pairing.signed_request("phone", &sample_public_key(9)));
    assert_eq!(answer["reason"], "pairing_identity_taken");
    assert!(!pairing.finish().0);
    assert_eq!(read(&f.devices()), before);
    assert!(!f.path("ssh.log").exists());
}

#[test]
fn setting_aside_keeps_the_invitation_removable_independently() {
    for retry in [false, true] {
        let f = Fixture::with_routes("jump-b");
        f.pair_build("phone", &["--writable"]);
        let second = f.path("remote-home-b/.ssh/authorized_keys");
        if retry {
            assert_eq!(f.switch("other", "on", "FAKE_DROP_REPLY"), "unreachable");
        }
        let mut old = f.devices_on_disk()[0].take();
        old["device_id"] = json!("old");
        assert_eq!(
            f.record(&key(8), &["--set-aside=old"]),
            json!({"schemaVersion":1,"outcome":"recorded","setAside":true})
        );
        let devices = f.devices_on_disk();
        assert_eq!(devices[0], old);
        assert_eq!(devices[1]["hosts"], json!([]));
        let list = report(
            f.command()
                .args(["pair", "list", "--json", "--no-key-check"])
                .output()
                .unwrap(),
        );
        assert_eq!(list["devices"][0]["device_id"], "old");
        assert_eq!(
            list["devices"][0]["authorized_keys_entry"],
            old["authorized_keys_entry"]
        );
        let access = f.access();
        assert_eq!(access["devices"][0]["deviceId"], "old");
        assert_eq!(access["devices"][0]["hosts"][0]["installed"], true);
        assert_eq!(access["devices"][1]["hosts"][0]["installed"], false);
        assert_eq!(f.switch("build", "on", "FAKE_ACCESS_V1"), "added");
        let request: Value =
            serde_json::from_slice(&read(&f.remote_home().join("request.json"))).unwrap();
        let new = devices[1]["authorized_keys_entry"].as_str().unwrap();
        assert!(new.contains(&key(8)));
        assert_eq!(request["entry"], new);
        assert!(request.get("recorded_options").is_none());
        let first = old["authorized_keys_entry"].as_str().unwrap();
        assert_eq!(
            read(&f.remote_authorized_keys()),
            format!("{first}\n{new}\n").as_bytes()
        );
        let revoke = |offline| {
            f.command()
                .args(["pair", "revoke", "old", "--json"])
                .env("FAKE_SECOND_OFFLINE", offline)
                .output()
                .unwrap()
        };
        if retry {
            let failed = revoke("yes");
            assert!(!failed.status.success());
            let report: Value = serde_json::from_slice(&failed.stdout).unwrap();
            assert!(
                report["hosts"][1]["failure"]
                    .as_str()
                    .unwrap()
                    .contains("timed out")
            );
            assert_eq!(
                read(&f.remote_authorized_keys()),
                format!("{new}\n").as_bytes()
            );
            assert_eq!(read(&second), format!("{first}\n").as_bytes());
            let remaining = f.devices_on_disk();
            let retry = remaining
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["device_id"] == "old")
                .unwrap();
            assert_eq!(retry["hosts"], json!([old["hosts"][1]]));
        }
        assert_eq!(report(revoke("no"))["deviceId"], "old");
        assert_eq!(
            read(&f.remote_authorized_keys()),
            format!("{new}\n").as_bytes()
        );
        assert!(read(&second).is_empty());
        let remaining = f.devices_on_disk();
        assert_eq!(remaining.as_array().unwrap().len(), 1);
        assert_eq!(remaining[0]["device_id"], "phone");
        assert_eq!(remaining[0]["hosts"][0]["installed"], true);
    }
}

#[test]
fn a_set_aside_id_can_be_revoked_even_if_it_prefixes_the_phone_id() {
    let f = Fixture::remote_only();
    f.pair_build("phone", &[]);
    assert_eq!(
        f.record(&key(8), &["--set-aside=ph"])["outcome"],
        "recorded"
    );
    let removed = report(
        f.command()
            .args(["pair", "revoke", "ph", "--json"])
            .output()
            .unwrap(),
    );
    assert_eq!(removed["deviceId"], "ph");
    assert_eq!(f.devices_on_disk()[0]["device_id"], "phone");
}

#[test]
fn setting_aside_keeps_the_order_of_shared_keys_paired_in_the_same_millisecond() {
    let f = Fixture::remote_only();
    f.pair_build("phone", &["--writable"]);
    f.pair_build("watch", &[]);
    f.pair_build("third", &["--writable"]);
    let mut registry: Value = serde_json::from_slice(&read(&f.devices())).unwrap();
    for device in registry["devices"].as_array_mut().unwrap() {
        device["paired_at_unix_ms"] = json!(42);
    }
    std::fs::write(f.devices(), registry.to_string()).unwrap();
    assert_eq!(
        f.record(&key(8), &["--set-aside=zzz"])["outcome"],
        "recorded"
    );
    f.withdraw("third");
    let watch = registry["devices"][1]["authorized_keys_entry"]
        .as_str()
        .unwrap();
    assert_eq!(
        read(&f.remote_authorized_keys()),
        format!("{watch}\n").as_bytes()
    );
}

#[test]
fn two_recorders_read_the_registry_only_after_taking_the_lease() {
    let f = Fixture::remote_only();
    let lock = std::fs::File::create(f.path("paired-devices.json.lock")).unwrap();
    fs2::FileExt::lock_exclusive(&lock).unwrap();
    let mut first = f.start_record("phone", &key(8), &[]);
    let mut second = f.start_record("tablet", &key(9), &[]);
    thread::sleep(Duration::from_millis(100));
    assert!(first.try_wait().unwrap().is_none() && second.try_wait().unwrap().is_none());
    assert!(!f.devices().exists());
    drop(lock);
    assert!(first.wait().unwrap().success());
    assert!(second.wait().unwrap().success());
    let devices = f.devices_on_disk();
    let rows = devices.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for (id, seed) in [("phone", 8), ("tablet", 9)] {
        assert!(
            rows.iter()
                .any(|d| d["device_id"] == id && d["fingerprint"] == fingerprint_of(&key(seed)))
        );
    }
}

#[test]
fn concurrent_keys_for_one_id_leave_the_winner_on_record() {
    let f = Fixture::remote_only();
    let first = f.start_record("phone", &key(8), &[]);
    let second = f.start_record("phone", &key(9), &[]);
    let a = report(first.wait_with_output().unwrap());
    let b = report(second.wait_with_output().unwrap());
    let winner = match (a["outcome"].as_str(), b["outcome"].as_str()) {
        (Some("recorded"), Some("conflict")) => key(8),
        (Some("conflict"), Some("recorded")) => key(9),
        _ => panic!("unexpected outcomes {a} and {b}"),
    };
    assert_eq!(f.devices_on_disk().as_array().unwrap().len(), 1);
    assert_eq!(f.record(&winner, &[])["outcome"], "known");
}

#[test]
fn set_access_checks_only_the_selected_destination_before_contacting_ssh() {
    let f = Fixture::remote_only();
    let inventory_before_pairing = f.access();
    f.pair_phone("phone", &[]);
    let before = read(&f.devices());
    let digest = format!(
        "{:x}",
        Sha256::digest(br#"["build.example",22,"kattpish",null,null]"#)
    );
    assert_eq!(
        inventory_before_pairing["inventory"][0]["destinationSha256"],
        digest
    );
    assert_eq!(
        f.access()["inventory"],
        inventory_before_pairing["inventory"]
    );
    let grant = |digest: &str| {
        f.command()
            .args([
                "pair",
                "set-access",
                "--json",
                "--device-id=phone",
                "--host-id=build",
                "--set=on",
                "--destination-sha256",
                digest,
            ])
            .output()
            .unwrap()
    };
    for invalid in ["abc", &digest.to_uppercase(), &"g".repeat(64)] {
        assert!(!grant(invalid).status.success());
    }
    let inventory: Value = serde_json::from_slice(&read(&f.inventory())).unwrap();
    for (field, value) in [
        ("user", json!("other")),
        ("port", json!(2222)),
        ("host", json!("other.example")),
        ("sshConfigAlias", json!("jump-a")),
        ("id", json!("gone")),
    ] {
        let mut edited = inventory.clone();
        edited["sshHosts"][0][field] = value;
        std::fs::write(f.inventory(), edited.to_string()).unwrap();
        assert_eq!(
            report(grant(&digest)),
            json!({"schemaVersion":1,"outcome":"destinationChanged"})
        );
        assert_eq!(read(&f.devices()), before);
        assert!(!f.path("ssh.log").exists());
    }
    let mut changed = inventory;
    changed["sshHosts"][0]["sshConfigAlias"] = json!("  jump-a  ");
    changed["sshHosts"][0]["knownHostsName"] = json!("new-trust");
    std::fs::write(f.inventory(), changed.to_string()).unwrap();
    let alias_digest = format!(
        "{:x}",
        Sha256::digest(br#"["build.example",22,"kattpish","jump-a","old-trust"]"#)
    );
    assert_eq!(
        report(grant(&alias_digest))["outcome"],
        "destinationChanged"
    );
    assert_eq!(read(&f.devices()), before);
    assert!(!f.path("ssh.log").exists());
    changed["sshHosts"][0]["sshConfigAlias"] = json!("  ");
    changed["updatedAt"] = json!(123);
    changed["agents"] = json!([{"name":"new"}]);
    changed["sshHosts"][1]["user"] = json!("other");
    changed["sshHosts"][0]["name"] = json!("renamed");
    std::fs::write(f.inventory(), changed.to_string()).unwrap();
    assert_eq!(report(grant(&digest))["outcome"], "added");
    assert_eq!(f.switch("build", "off", "FAKE_OK"), "removed");
}

// Called by the SSH stand-in while it is still connecting. It must be
// possible for another process to take the lease and remove this pairing.
#[test]
fn a_checked_grant_does_not_lock_other_servers_out_while_connecting() {
    if let Some(path) = std::env::var_os("PAIRING_TEST_RETIRE") {
        let path = PathBuf::from(path);
        let lock = std::fs::File::open(path.with_extension("json.lock")).unwrap();
        fs2::FileExt::try_lock_exclusive(&lock).unwrap();
        let mut list: Value = serde_json::from_slice(&read(&path)).unwrap();
        list["devices"] = json!([]);
        std::fs::write(path, list.to_string()).unwrap();
        return;
    }

    let f = Fixture::remote_only();
    f.pair_phone("phone", &[]);
    let digest = f.access()["inventory"][0]["destinationSha256"].clone();
    let ssh = f.path("ssh-stub.sh");
    let script = std::fs::read_to_string(&ssh).unwrap().replace(
        "if [ \"$1\" = \"-G\" ]; then",
        r#"if [ "$1" = "-G" ]; then
  "$PAIRING_TEST_BINARY" --exact record::a_checked_grant_does_not_lock_other_servers_out_while_connecting >/dev/null || exit 1"#,
    );
    write_fixture_executable(&ssh, &script);
    let grant = f
        .command()
        .env("PAIRING_TEST_BINARY", std::env::current_exe().unwrap())
        .env("PAIRING_TEST_RETIRE", f.devices())
        .args([
            "pair",
            "set-access",
            "--json",
            "--device-id=phone",
            "--host-id=build",
            "--set=on",
            "--destination-sha256",
            digest.as_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(report(grant)["outcome"], "notSent");
    assert_eq!(f.access()["devices"], json!([]));
    assert!(!f.remote_authorized_keys().exists());
}
