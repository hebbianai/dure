//! One server that the person added as two Hosts, over real SSH as in
//! `client_link_ssh`, whose lab these tests use. They are a module of their
//! own so that CI can run them in another part than that module's, which take
//! longest. Linux only.

use super::client_link_ssh::{
    Lab, OTHER, PROFILE, RECIPIENT, ask, repin_profile, send, settled, state_of, wake_read,
};
use super::*;

/// One server that the person added as two Hosts, at one address or under two
/// names, is one backend (#2498). Messages that are on through one arrive
/// once, a Run started through the other reports back, consent on the other
/// is refused, and turning messages off on either row turns them off.
#[test]
fn one_server_added_as_two_hosts_is_one_backend() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    let other_key = lab.machine.host_key.clone();
    for (n, host) in [(1, "127.0.0.1"), (2, "localhost")] {
        let other = format!("{OTHER}-{n}");
        lab.reach(&other, host, &lab.machine, &lab.remote, &[&other_key]);
        let operation = format!("operation-lab-child-{n}");
        lab.record_run(&other, &operation);
        lab.consent();
        lab.linked();
        assert_eq!(
            lab.consent_to(&other, host, "any").unwrap_err(),
            "client_link_consent_same_backend"
        );
        // It says which profiles its consent is for beside its own.
        let kept = ask(
            &lab.computer,
            "client_link.consents",
            &["client_link.v1"],
            json!({ "schemaVersion": 1 }),
        )
        .unwrap();
        let hosts: Vec<String> = (1..=n).map(|n| format!("{OTHER}-{n}")).collect();
        assert_eq!(kept["consents"][0]["alsoFor"], json!(hosts), "{kept}");

        let before = lab.delivered_messages().len();
        let message = send(&lab.remote, RECIPIENT, "the build is green");
        assert_eq!(
            settled(&lab.remote, &message, Duration::from_secs(40)).0,
            "delivered"
        );
        let result = lab.leave_result(n, &operation);
        wake_read(&lab.remote);
        assert_eq!(
            settled(&lab.remote, &result, Duration::from_secs(40)).0,
            "delivered",
            "{host}"
        );
        assert_eq!(lab.delivered_messages().len(), before + 2);

        lab.withdraw_on(&other);
        let during = send(&lab.remote, RECIPIENT, "while off");
        thread::sleep(Duration::from_secs(3));
        assert_eq!(state_of(&lab.remote, &during), "queued", "{host}");
        lab.consent();
        assert_eq!(
            settled(&lab.remote, &during, Duration::from_secs(40)).0,
            "delivered"
        );
        assert_eq!(lab.delivered_messages().len(), before + 3);
        lab.withdraw();
    }
    lab.stop();
}

/// Consent from before one backend had one: both of its Hosts have it, and
/// both links read it until the keeper looks again. Each message arrives once
/// all the same, and once one Host is removed the other's link goes on
/// without giving again what was given.
#[test]
fn two_consents_for_one_backend_give_each_message_once() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    let key = lab.machine.host_key.clone();
    lab.reach(OTHER, "localhost", &lab.machine, &lab.remote, &[&key]);
    // While this one is pinned to the generation from before an update, whose
    // socket is gone, nothing says the two are one backend.
    let now = read_descriptor(&lab.remote);
    let mut before = read_descriptor(&lab.remote);
    before.generation = "local-v1-before-the-update".into();
    before.socket_path = now
        .socket_path
        .with_file_name(dure_app::generation_socket_name(&before.generation));
    repin_profile(&lab.computer, OTHER, &before);
    lab.consent();
    lab.consent_to(OTHER, "localhost", "any").unwrap();
    until(Duration::from_secs(20), "the other Host's link", || {
        (lab.links("retrying") == [OTHER]).then_some(())
    });
    repin_profile(&lab.computer, OTHER, &now);
    until(Duration::from_secs(40), "both links", || {
        (lab.links("reading").len() == 2).then_some(())
    });

    let given: Vec<String> = (0..5)
        .map(|n| send(&lab.remote, RECIPIENT, &format!("message {n}")))
        .collect();
    for entry in &given {
        assert_eq!(
            settled(&lab.remote, entry, Duration::from_secs(40)).0,
            "delivered"
        );
    }
    let delivered = lab.delivered_messages();
    assert_eq!(delivered.len(), 5, "{delivered:?}");

    remove_profile(&lab.computer, PROFILE);
    until(Duration::from_secs(20), "the other Host's link", || {
        (lab.links("reading") == [OTHER]).then_some(())
    });
    let after = send(&lab.remote, RECIPIENT, "after");
    assert_eq!(
        settled(&lab.remote, &after, Duration::from_secs(40)).0,
        "delivered"
    );
    assert_eq!(lab.delivered_messages().len(), 6);
    lab.stop();
}

/// Takes `profile` out of the computer's catalog, as `dure profiles remove`
/// does: it records the removal first.
fn remove_profile(computer: &Path, profile: &str) {
    let directory = computer.join("backend-profile-removals.d");
    fs::create_dir_all(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let removal = directory.join(format!("{profile}-1.json"));
    fs::write(
        &removal,
        json!({ "profileId": profile, "removedAtMs": 1 }).to_string(),
    )
    .unwrap();
    fs::set_permissions(&removal, fs::Permissions::from_mode(0o600)).unwrap();
    let path = computer.join("backend-profiles.json");
    let mut catalog: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    catalog["profiles"]
        .as_array_mut()
        .unwrap()
        .retain(|kept| kept["id"] != profile);
    fs::write(&path, format!("{catalog}\n")).unwrap();
}
