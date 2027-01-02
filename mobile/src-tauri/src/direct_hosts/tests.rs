use super::*;
use crate::credential_store::{memory::MemoryStore, testing};
use crate::identity_store::KeyRole;
use crate::server_store::ServerEntry;
use std::fs;
use std::time::{Duration, SystemTime};

fn build() -> DirectHost {
    DirectHost {
        id: "build".into(),
        name: "Build".into(),
        host: "build.example".into(),
        port: 22,
        user: "dev".into(),
        installed: true,
        host_key_fingerprint: Some(dure_hub_protocol::fingerprint::of_der(b"build")),
    }
}

struct Phone(tempfile::TempDir);

impl Phone {
    fn new() -> Self {
        let phone = Self(tempfile::tempdir().unwrap());
        let mut document = hub_store::HubDocument::default();
        for id in ["one", "two", "three", "host"] {
            let mut entry: hub_store::HubEntry = serde_json::from_value(serde_json::json!({
                "id":id,"fingerprint":id,"box_label":"Computer","endpoint":"computer.invalid:0",
                "token":"paired-token"
            }))
            .unwrap();
            if id == "host" {
                entry.account = Some(dure_hub_protocol::offer::HostMachine {
                    user: "dev".into(),
                    host_key_fingerprints: vec![],
                });
            }
            hub_store::upsert(&mut document, entry).unwrap();
        }
        hub_store::save(&phone.hubs(), &document).unwrap();
        phone
    }

    fn hubs(&self) -> std::path::PathBuf {
        self.0.path().join("hubs.json")
    }
    fn servers(&self) -> std::path::PathBuf {
        self.0.path().join("servers.json")
    }
    fn keys(&self) -> std::path::PathBuf {
        self.0.path().join("keys")
    }

    fn list(&self, id: &str, rows: &[DirectHost]) -> Vec<FailedServer> {
        self.read(id, "paired-token", Some(rows))
    }
    fn read(&self, id: &str, token: &str, rows: Option<&[DirectHost]>) -> Vec<FailedServer> {
        let mut failed = vec![];
        hub_store::change_locked(&self.hubs(), |document| {
            rows.is_some_and(|rows| {
                receive(
                    document,
                    &self.servers(),
                    &self.keys(),
                    id,
                    token,
                    rows,
                    &mut failed,
                )
            })
        });
        failed
    }
    fn saved(&self) -> Vec<ServerEntry> {
        server_store::load(&self.servers()).unwrap().servers
    }
    fn applied(&self) -> Option<Vec<DirectHost>> {
        hub_store::load(&self.hubs())
            .unwrap()
            .hubs
            .remove(0)
            .direct_hosts
    }
}

#[test]
fn only_the_same_computer_and_token_can_grant_or_withdraw() {
    let phone = Phone::new();
    phone.list("host", &[build()]);
    phone.list("forgotten", &[build()]);
    assert!(phone.saved().is_empty());
    phone.list("one", &[build()]);
    let stored = phone.saved().remove(0);
    assert_eq!(stored.granted_by, ["one"]);
    assert!(identity_store::has_key(
        &phone.keys(),
        "build",
        KeyRole::Attach
    ));
    for (token, rows) in [("paired-token", None), ("old", Some(&[][..]))] {
        phone.read("one", token, rows);
        assert_eq!(phone.saved(), std::slice::from_ref(&stored));
        assert_eq!(phone.applied(), Some(vec![build()]));
    }
    phone.list("one", &[]);
    assert!(phone.saved().is_empty());
    assert!(!identity_store::has_key(
        &phone.keys(),
        "build",
        KeyRole::Attach
    ));
    assert_eq!(phone.applied(), Some(vec![]));
}

#[test]
fn edits_and_deletions_last_until_that_row_changes() {
    let phone = Phone::new();
    let mut row = build();
    phone.list("one", &[row.clone()]);
    let mut edited = phone.saved().remove(0);
    edited.host = "edited".into();
    edited.label = "My name".into();
    edited.label_given = true;
    server_store::upsert(&phone.servers(), edited.clone()).unwrap();
    let other = DirectHost {
        id: "other".into(),
        ..build()
    };
    phone.list("one", &[row.clone()]);
    phone.list("one", &[row.clone(), other.clone()]);
    assert_eq!(phone.saved()[0], edited);
    row.port += 1;
    phone.list("one", &[row.clone()]);
    let moved = phone.saved();
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0].port, row.port);
    assert_eq!(moved[0].label, "My name");
    server_store::remove(&phone.servers(), "build").unwrap();
    phone.list("one", &[row.clone()]);
    assert!(phone.saved().is_empty());
    phone.list("one", &[other, row.clone()]);
    assert_eq!(phone.saved()[0].id, "other");
    assert_eq!(phone.saved().len(), 1);
    phone.list("one", &[]);
    phone.list("one", &[row]);
    assert_eq!(phone.saved()[0].id, "build");
}

#[test]
fn an_invitation_or_a_manual_entry_survives_the_first_list() {
    for paired in [true, false] {
        let phone = Phone::new();
        let mut stored = pairing::to_entry(&PairedHost::from(build()), paired.then_some("one"));
        stored.paired = paired;
        stored.host = "edited".into();
        server_store::upsert(&phone.servers(), stored.clone()).unwrap();
        phone.list("one", &[build()]);
        assert_eq!(phone.saved(), [stored.clone()]);
        assert!(!phone.keys().exists());
        phone.list("one", &[]);
        if paired {
            assert!(phone.saved().is_empty());
        } else {
            phone.list("one", &[build()]);
            assert_eq!(phone.saved(), [stored]);
            assert!(!phone.keys().exists());
        }
    }
}

/// Another server than [`build`]'s under the same ID.
fn theirs() -> DirectHost {
    DirectHost {
        user: "other".into(),
        host_key_fingerprint: Some(dure_hub_protocol::fingerprint::of_der(b"other")),
        ..build()
    }
}

#[test]
fn a_previously_skipped_server_arrives_on_the_next_list_and_can_be_shared() {
    let phone = Phone::new();
    phone.list("one", &[build()]);
    let first = phone.saved().remove(0);
    // The previous app saved the list minus the conflicting server.
    phone.list("two", &[]);
    phone.list("two", &[theirs()]);
    let rows = phone.saved();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], first);
    assert_ne!(rows[1].id, first.id);
    for row in &rows {
        assert!(identity_store::has_key(
            &phone.keys(),
            &row.id,
            KeyRole::Attach
        ));
    }
    phone.list("three", &[theirs()]);
    let shared = phone.saved();
    assert_eq!(shared.len(), 2);
    assert_eq!(shared[0], first);
    assert_eq!(shared[1].id, rows[1].id);
    assert_eq!(shared[1].granted_by, ["three", "two"]);
}

#[test]
fn joining_the_second_account_retires_only_the_old_row_and_its_key() {
    let phone = Phone::new();
    phone.list("one", &[build()]);
    phone.list("two", &[theirs()]);
    let rows = phone.saved();
    assert_eq!(rows.len(), 2);
    phone.list("one", &[theirs()]);
    let shared = phone.saved();
    assert_eq!(shared.len(), 1);
    assert_eq!(shared[0].id, rows[1].id);
    assert_eq!(shared[0].granted_by, ["one", "two"]);
    assert!(!identity_store::has_key(
        &phone.keys(),
        &rows[0].id,
        KeyRole::Attach
    ));
    assert!(identity_store::has_key(
        &phone.keys(),
        &rows[1].id,
        KeyRole::Attach
    ));
}

#[test]
fn either_list_withdraws_only_its_row_and_key() {
    for (index, computer) in ["one", "two"].iter().enumerate() {
        let phone = Phone::new();
        phone.list("one", &[build()]);
        phone.list("two", &[theirs()]);
        let mut rows = phone.saved();
        assert_eq!(rows.len(), 2);
        let gone = rows.remove(index);
        phone.list(computer, &[]);
        assert_eq!(phone.saved(), rows);
        assert!(identity_store::has_key(
            &phone.keys(),
            &rows[0].id,
            KeyRole::Attach
        ));
        assert!(!identity_store::has_key(
            &phone.keys(),
            &gone.id,
            KeyRole::Attach
        ));
    }
}

#[test]
fn an_older_save_after_an_account_change_keeps_both_rows_and_keys() {
    let phone = Phone::new();
    phone.list("one", &[build()]);
    phone.list("two", &[theirs()]);
    let before = phone.saved();
    assert_eq!(before.len(), 2);
    let mut changed = theirs();
    changed.user = "next".into();
    phone.list("two", std::slice::from_ref(&changed));
    let mut old = serde_json::to_value(server_store::load(&phone.servers()).unwrap()).unwrap();
    assert!(old["servers"][0].get("computer_id").is_none());
    assert_eq!(
        old["servers"][1]
            .as_object_mut()
            .unwrap()
            .remove("computer_id")
            .unwrap(),
        "build"
    );
    fs::write(phone.servers(), serde_json::to_vec(&old).unwrap()).unwrap();
    phone.list("two", std::slice::from_ref(&changed));
    changed.port += 1;
    phone.list("two", std::slice::from_ref(&changed));
    let after = phone.saved();
    assert_eq!(after.len(), 2);
    assert_eq!(after[0], before[0]);
    assert_eq!(after[1].id, before[1].id);
    assert_eq!(after[1].username, changed.user);
    assert_eq!(after[1].port, changed.port);
    for row in after {
        assert!(identity_store::has_key(
            &phone.keys(),
            &row.id,
            KeyRole::Attach
        ));
    }
    phone.list("two", &[]);
    assert_eq!(phone.saved(), before[..1]);
}

#[test]
fn an_unchanged_second_server_respects_phone_edits_and_deletion() {
    let phone = Phone::new();
    phone.list("one", &[build()]);
    phone.list("two", &[theirs()]);
    let mut edited = phone.saved().remove(1);
    edited.host = "edited".into();
    edited.label = "Custom".into();
    server_store::save_edit(
        &phone.servers(),
        edited.clone(),
        server_store::LabelEdit::Given,
        &[],
    )
    .unwrap();
    let another = DirectHost {
        id: "extra".into(),
        ..build()
    };
    phone.list("two", &[theirs(), another]);
    assert_eq!(phone.saved()[1].host, "edited");
    assert_eq!(phone.saved()[1].label, "Custom");
    server_store::remove(&phone.servers(), &edited.id).unwrap();
    phone.list("two", &[theirs()]);
    assert_eq!(
        phone.saved(),
        [pairing::to_entry(&build().into(), Some("one"))]
    );
}

#[test]
fn a_computers_own_server_keeps_its_id_until_it_is_gone() {
    for removed_on_the_phone in [false, true] {
        let phone = Phone::new();
        phone.list("one", &[build()]);
        let mut named = phone.saved().remove(0);
        named.label = "My name".into();
        named.label_given = true;
        server_store::upsert(&phone.servers(), named.clone()).unwrap();
        let mut other = theirs();
        let mut second: Option<String> = None;
        for port in [22, 23] {
            other.port = port;
            phone.list("two", &[other.clone()]);
            let rows = phone.saved();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0], named);
            assert_eq!(rows[1].port, port);
            if let Some(previous) = &second {
                assert_eq!(&rows[1].id, previous);
            }
            second = Some(rows[1].id.clone());
            assert!(identity_store::has_key(
                &phone.keys(),
                "build",
                KeyRole::Attach
            ));
        }
        if removed_on_the_phone {
            server_store::remove(&phone.servers(), "build").unwrap();
        } else {
            phone.list("one", &[]);
            assert_eq!(phone.saved().len(), 1);
        }
        phone.list("two", &[other.clone()]);
        let mut expected = pairing::to_entry(&other.into(), Some("two"));
        expected.computer_id = Some(expected.id);
        expected.id = second.unwrap();
        assert_eq!(phone.saved(), [expected]);
    }
}

#[test]
fn a_computer_that_names_another_account_leaves_a_shared_server_to_the_others() {
    for invited in [false, true] {
        let phone = Phone::new();
        if invited {
            let mut stored = pairing::to_entry(&build().into(), Some("one"));
            stored.granted_by.push("two".into());
            server_store::upsert(&phone.servers(), stored).unwrap();
        } else {
            phone.list("one", &[build()]);
            phone.list("two", &[build()]);
        }
        assert_eq!(phone.saved()[0].granted_by.len(), 2);
        phone.list("two", &[theirs()]);
        let rows = phone.saved();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], pairing::to_entry(&build().into(), Some("one")));
        assert_eq!(rows[1].username, theirs().user);
        assert_eq!(rows[1].granted_by, ["two"]);
    }
}

#[test]
fn a_server_set_up_again_takes_its_new_host_key_once_both_computers_list_it() {
    let phone = Phone::new();
    phone.list("one", &[build()]);
    phone.list("two", &[build()]);
    let mut renewed = build();
    renewed.host_key_fingerprint = Some(dure_hub_protocol::fingerprint::of_der(b"renewed"));
    for computer in ["one", "two", "one"] {
        phone.list(computer, &[renewed.clone()]);
    }
    let mut saved = phone.saved().remove(0);
    assert_eq!(
        Some(saved.host_key_fingerprint),
        renewed.host_key_fingerprint
    );
    saved.granted_by.sort();
    assert_eq!(saved.granted_by, ["one", "two"]);
}

#[test]
fn a_list_claims_an_unattributed_pairing_for_the_same_account() {
    let phone = Phone::new();
    let mut stored = pairing::to_entry(&build().into(), None);
    stored.label = "Mine".into();
    stored.label_given = true;
    server_store::upsert(&phone.servers(), stored.clone()).unwrap();
    phone.list("one", &[build()]);
    stored.granted_by.push("one".into());
    assert!(identity_store::has_key(
        &phone.keys(),
        &stored.id,
        KeyRole::Attach
    ));
    assert_eq!(phone.saved(), [stored]);
}

#[test]
fn a_list_claims_the_matching_unattributed_second_row_and_its_key() {
    let phone = Phone::new();
    phone.list("one", &[build()]);
    let mut rows = server_store::adopt(
        &phone.servers(),
        vec![pairing::to_entry(&theirs().into(), None)],
    )
    .unwrap()
    .servers;
    assert_eq!(rows.len(), 2);
    assert!(rows[1].granted_by.is_empty());
    assert!(!identity_store::has_key(
        &phone.keys(),
        &rows[1].id,
        KeyRole::Attach
    ));
    phone.list("two", &[theirs()]);
    rows[1].granted_by.push("two".into());
    assert_eq!(phone.saved(), rows);
    for row in rows {
        assert!(identity_store::has_key(
            &phone.keys(),
            &row.id,
            KeyRole::Attach
        ));
    }
}

#[test]
fn a_paired_server_with_no_computer_on_record_keeps_its_account() {
    let phone = Phone::new();
    let stored = pairing::to_entry(&build().into(), None);
    server_store::upsert(&phone.servers(), stored.clone()).unwrap();
    phone.list("one", &[theirs()]);
    let rows = phone.saved();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], stored);
    assert_eq!(rows[1].granted_by, ["one"]);
    assert_eq!(rows[1].username, theirs().user);

    // An account match comes before the row this computer alone granted.
    phone.list("one", &[build()]);
    assert_eq!(
        phone.saved(),
        [pairing::to_entry(&build().into(), Some("one"))]
    );
    assert!(identity_store::has_key(
        &phone.keys(),
        &stored.id,
        KeyRole::Attach
    ));
    assert!(!identity_store::has_key(
        &phone.keys(),
        &rows[1].id,
        KeyRole::Attach
    ));
}

#[test]
fn a_first_list_adds_its_computer_to_the_same_account() {
    let phone = Phone::new();
    let stored = pairing::to_entry(&PairedHost::from(build()), Some("two"));
    server_store::upsert(&phone.servers(), stored).unwrap();
    phone.list("one", &[build()]);
    let mut computers = phone.saved().remove(0).granted_by;
    computers.sort();
    assert_eq!(computers, ["one", "two"]);
}

#[test]
fn pairing_again_with_the_key_brings_a_server_up_to_date() {
    let phone = Phone::new();
    let mut stored = pairing::to_entry(&PairedHost::from(build()), Some("one"));
    stored.host_key_fingerprint = dure_hub_protocol::fingerprint::of_der(b"before");
    server_store::upsert(&phone.servers(), stored.clone()).unwrap();
    hub_store::change_locked(&phone.hubs(), |document| {
        document.hubs[0].direct_hosts = Some(vec![]);
        true
    });
    // The computer is still setting its servers up.
    phone.list("one", &[]);
    assert_eq!(phone.saved(), [stored]);
    phone.list("one", &[build()]);
    let pinned = phone.saved().remove(0).host_key_fingerprint;
    assert_eq!(Some(pinned), build().host_key_fingerprint);
}

#[test]
fn pairing_again_keeps_a_server_until_a_list_has_shown_it() {
    let phone = Phone::new();
    let other = DirectHost {
        id: "other".into(),
        ..build()
    };
    phone.list("one", &[build(), other.clone()]);
    let mut named = phone.saved().remove(1);
    named.label = "My name".into();
    named.label_given = true;
    server_store::upsert(&phone.servers(), named).unwrap();
    hub_store::change_locked(&phone.hubs(), |document| {
        document.hubs[0].direct_hosts = Some(vec![]);
        true
    });
    let kept = || {
        let saved = phone.saved();
        let other = saved.iter().find(|server| server.id == "other")?;
        assert!(identity_store::has_key(
            &phone.keys(),
            "other",
            KeyRole::Attach
        ));
        Some(other.label.clone())
    };
    // The computer sets its servers up one by one.
    for rows in [vec![], vec![build()]] {
        phone.list("one", &rows);
        assert_eq!(kept().as_deref(), Some("My name"));
    }
    phone.list("one", &[build(), other]);
    assert_eq!(kept().as_deref(), Some("My name"));
    phone.list("one", &[build()]);
    assert_eq!(kept(), None);
    assert!(!identity_store::has_key(
        &phone.keys(),
        "other",
        KeyRole::Attach
    ));
}

#[test]
fn loopbacks_never_count_as_failed_or_added() {
    let phone = Phone::new();
    for (host, installed, pinned) in [
        ("localhost", false, true),
        ("[::1]", true, false),
        ("127.0.0.1", true, true),
    ] {
        let mut row = build();
        row.host = host.into();
        row.installed = installed;
        if !pinned {
            row.host_key_fingerprint = None;
        }
        assert!(phone.list("one", &[row]).is_empty());
        assert!(phone.saved().is_empty());
        assert!(!phone.keys().exists());
    }
}

#[test]
fn one_unreadable_server_leaves_the_whole_list_untouched() {
    let phone = Phone::new();
    phone.list("one", &[build()]);
    let mut other = build();
    other.id = "other".into();
    let mut wire = serde_json::json!(dure_hub_protocol::HubCatalog::default());
    wire["direct_hosts"] = serde_json::json!([other, null]);
    let catalog: dure_hub_protocol::HubCatalog = serde_json::from_value(wire).unwrap();
    assert!(catalog.direct_hosts.is_none());
    assert!(phone
        .read("one", "paired-token", catalog.direct_hosts.as_deref())
        .is_empty());
    assert_eq!(phone.applied(), Some(vec![build()]));
    assert_eq!(phone.saved().len(), 1);
    assert_eq!(phone.saved()[0].id, "build");
    assert!(identity_store::has_key(
        &phone.keys(),
        "build",
        KeyRole::Attach
    ));
    assert!(!identity_store::has_key(
        &phone.keys(),
        "other",
        KeyRole::Attach
    ));
}

#[test]
fn failed_or_unpinned_servers_lose_only_this_grant_and_loopbacks_stay_out() {
    let phone = Phone::new();
    phone.list("one", &[build()]);
    phone.list("two", &[build()]);
    assert_eq!(phone.saved()[0].granted_by.len(), 2);
    let failed = DirectHost {
        installed: false,
        ..build()
    };
    let local = DirectHost {
        id: "local".into(),
        host: "[::1]".into(),
        ..build()
    };
    let errors = phone.list("one", &[failed, local]);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].label, "Build");
    assert_eq!(phone.saved().len(), 1);
    assert_eq!(phone.saved()[0].granted_by, ["two"]);
    assert!(identity_store::has_key(
        &phone.keys(),
        "build",
        KeyRole::Attach
    ));
    let unpinned = DirectHost {
        host_key_fingerprint: None,
        ..build()
    };
    assert_eq!(phone.list("two", &[unpinned]).len(), 1);
    assert!(phone.saved().is_empty());
    assert!(!identity_store::has_key(
        &phone.keys(),
        "build",
        KeyRole::Attach
    ));
}

#[test]
fn a_store_failure_retries_and_an_equal_list_writes_nothing() {
    let store = Box::leak(Box::new(MemoryStore::default()));
    let _guard = testing::use_store(store);
    let phone = Phone::new();
    crate::pairing_identity(&phone.keys()).unwrap();
    *store.refuse_writes.lock().unwrap() = true;
    phone.list("one", &[build()]);
    assert!(phone.saved().is_empty());
    assert_eq!(phone.applied(), None);
    *store.refuse_writes.lock().unwrap() = false;
    phone.list("one", &[build()]);
    assert_eq!(phone.saved().len(), 1);
    assert_eq!(phone.applied(), Some(vec![build()]));
    // Both grants have been applied even though their IDs match.
    phone.list("two", &[theirs()]);
    let past = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    let files = [phone.hubs(), phone.servers()];
    for file in &files {
        fs::File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_modified(past)
            .unwrap();
    }
    let writes = *store.writes.lock().unwrap();
    phone.list("one", &[build()]);
    phone.list("two", &[theirs()]);
    assert_eq!(*store.writes.lock().unwrap(), writes);
    for file in files {
        assert_eq!(file.metadata().unwrap().modified().unwrap(), past);
    }
}
