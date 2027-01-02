//! A removal against records that are kept, printed and changed as Hmux does.

use super::super::phone_servers::{is_recorded, switched_off, Pairing};
use super::super::removed_phones::tests::{certificate, cut, known, Keys, Servers};
use super::super::removed_phones::{attempt, remove, stop, Asks, Removal, Tried, Unwritten};
use super::*;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::Mutex;

/// The removed device, and the pairing of the same phone that stays in use.
const REMOVED: &str = "removed";
const IN_USE: &str = "in-use";
const KEY: &str = "SHA256:phone";
const FILE: &str = "hub-removed-phones.json";

/// Hmux, its records, and the servers, all of which know the phone by one key.
pub(crate) struct Hmux {
    home: tempfile::TempDir,
    unwritten: Unwritten,
    /// What `hmux pair list --json` prints as `devices`.
    records: Mutex<Vec<Value>>,
    /// The servers that let the phone in.
    keys: Mutex<BTreeSet<String>>,
    unreachable: Mutex<BTreeSet<&'static str>>,
    /// This Hmux can't switch a single server.
    no_switch: bool,
    asked: Mutex<Vec<String>>,
    /// Turned on once the removed device's own keys were asked for.
    meanwhile: Mutex<Option<&'static str>>,
    /// How many more steps of a try can't read what is being removed.
    unreadable: Mutex<u8>,
    /// It can't be read from when Hmux names the pairings until the next step.
    unreadable_once_listed: Mutex<bool>,
}

fn route(server: &str) -> Route {
    Route {
        host: format!("{server}.example.invalid"),
        port: 22,
        user: "user".into(),
        ssh_config_alias: None,
    }
}

fn row(server: &str, installed: bool, failure: Option<&str>) -> Value {
    json!({
        "id": server, "name": server, "host": route(server).host, "port": 22, "user": "user",
        "auth": "auto", "key_path": null, "host_key_fingerprint": format!("SHA256:{server}"),
        "this_laptop": false, "installed": installed, "failure": failure,
        "failed": failure.is_some(), "pending": false
    })
}

/// As Hmux's `may_hold_key`.
fn may_hold(row: &Value) -> bool {
    row["installed"] == true || !row["failure"].is_null()
}

impl Hmux {
    /// The phone has the pairings of `records` with these servers, from long
    /// before, of which `unreachable` can't be reached.
    fn with(records: &[(&str, &[&str])], unreachable: &[&'static str]) -> Self {
        let hosts = |servers: &[&str]| -> Vec<_> {
            servers.iter().map(|one| row(one, true, None)).collect()
        };
        let keys = records.iter().flat_map(|(_, servers)| *servers);
        Self {
            home: tempfile::tempdir().unwrap(),
            unwritten: Unwritten::default(),
            keys: Mutex::new(keys.map(|name| name.to_string()).collect()),
            records: Mutex::new(
                (1..)
                    .zip(records)
                    .map(|(at, (id, servers))| {
                        json!({
                            "device_id": id, "fingerprint": KEY, "paired_at_unix_ms": at,
                            "authorized_keys_entry": format!("ssh-ed25519 KEY hmux-pairing:{id}"),
                            "hosts": hosts(servers),
                        })
                    })
                    .collect(),
            ),
            unreachable: Mutex::new(unreachable.iter().copied().collect()),
            no_switch: false,
            asked: Mutex::default(),
            meanwhile: Mutex::default(),
            unreadable: Mutex::default(),
            unreadable_once_listed: Mutex::default(),
        }
    }

    fn removed(&self) -> RemovedPhones<'_> {
        RemovedPhones::new(Ok(self.home.path().to_owned()), &self.unwritten)
    }

    pub(crate) fn take(&self, id: &str, whose: Whose, forget: bool) -> Result<Taken, String> {
        let mut unreadable = self.unreadable.lock().unwrap();
        self.can_read(*unreadable == 0);
        let taken = take(self, &self.removed(), id, whose, forget);
        self.can_read(true);
        *unreadable = unreadable.saturating_sub(1);
        if let Some(server) = self.meanwhile.lock().unwrap().take() {
            self.turn_on(IN_USE, server);
        }
        taken.map_err(KeyRemovalError::message)
    }

    pub(crate) fn pairings(&self, id: &str, until: u64) -> Result<Vec<String>, String> {
        if std::mem::take(&mut *self.unreadable_once_listed.lock().unwrap()) {
            self.can_read(false);
        }
        crate::mobile_pairing::phone_pairings_from(&self.print(), id, until)
    }

    /// Whether the app can read what is being removed.
    fn can_read(&self, can: bool) {
        let (file, aside) = (self.home.path().join(FILE), self.home.path().join("aside"));
        match (can, file.is_dir()) {
            (true, true) if aside.exists() => {
                std::fs::remove_dir(&file).unwrap();
                std::fs::rename(&aside, &file).unwrap();
            }
            (false, false) => {
                std::fs::rename(&file, &aside).unwrap();
                std::fs::create_dir(&file).unwrap();
            }
            _ => {}
        }
    }

    fn print(&self) -> String {
        json!({ "devices": *self.records.lock().unwrap() }).to_string()
    }

    fn note(&self, asked: String) {
        self.asked.lock().unwrap().push(asked);
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }

    fn lets_in(&self) -> Vec<String> {
        self.keys.lock().unwrap().iter().cloned().collect()
    }

    fn reaches(&self, server: &str) -> bool {
        !self.unreachable.lock().unwrap().contains(server)
    }

    fn is_back(&self, server: &str) {
        self.unreachable.lock().unwrap().remove(server);
    }

    /// The servers of a pairing that may have the key. None without a record.
    fn on_record(&self, id: &str) -> Option<Vec<String>> {
        let records = self.records.lock().unwrap();
        let record = records.iter().find(|one| one["device_id"] == id)?;
        let hosts = record["hosts"].as_array().unwrap().iter();
        let names = hosts.filter(|row| may_hold(row));
        Some(
            names
                .map(|row| row["name"].as_str().unwrap().into())
                .collect(),
        )
    }

    /// As `hmux pair record`, now: an ID it has is known already.
    fn record(&self, id: &str) {
        let mut records = self.records.lock().unwrap();
        if records.iter().all(|one| one["device_id"] != id) {
            let now = crate::dure_backend_transport::now_ms().unwrap() as u64;
            records.push(json!({
                "device_id": id, "fingerprint": KEY, "paired_at_unix_ms": now + 1000,
                "authorized_keys_entry": format!("ssh-ed25519 KEY hmux-pairing:{id}"),
                "hosts": [],
            }));
        }
    }

    /// As `set_access`: in every record of the key.
    fn write(&self, server: &str, installed: bool, failure: Option<&str>) {
        for record in self.records.lock().unwrap().iter_mut() {
            let hosts = record["hosts"].as_array_mut().unwrap();
            hosts.retain(|row| row["name"] != server);
            hosts.push(row(server, installed, failure));
        }
    }

    /// As `hmux pair set-access --set on`, also from a terminal.
    fn on(&self, server: &str) -> AccessOutcome {
        if !self.reaches(server) {
            return AccessOutcome::NotSent;
        }
        self.write(server, true, None);
        self.keys.lock().unwrap().insert(server.into());
        AccessOutcome::Added
    }

    /// The same where the answer got lost after the key was sent.
    fn on_unanswered(&self, server: &str) -> AccessOutcome {
        self.write(server, false, Some("Installation has not been confirmed"));
        self.keys.lock().unwrap().insert(server.into());
        AccessOutcome::Unreachable
    }

    fn listed(&self) -> Result<Vec<Pairing>, ()> {
        #[derive(Deserialize)]
        struct Report {
            devices: Vec<Pairing>,
        }
        let list: Report = serde_json::from_str(&self.print()).unwrap();
        Ok(list.devices)
    }

    fn is_recorded(&self, id: &str, server: &Route) -> bool {
        is_recorded(&self.listed(), id, server)
    }

    /// The switch in the app.
    fn turn_on_as(&self, id: &str, server: &str, send: impl FnOnce() -> AccessOutcome) {
        let answer: Result<_, ()> = turn_on(
            &self.removed(),
            id,
            || Some(route(server)),
            |route| self.is_recorded(id, route),
            || Ok(send()),
        );
        answer.unwrap();
    }

    fn turn_on(&self, id: &str, server: &str) {
        self.turn_on_as(id, server, || self.on(server));
    }

    /// The switch in the app, which has the server at `now`.
    fn turn_off(&self, id: &str, server: &str, now: Option<Route>) {
        let list = self.listed();
        let row = serde_json::from_value(row(server, true, None)).unwrap();
        let is_it = || switched_off(&list, id, server, now);
        turn_off(&self.removed(), is_it, || self.off(id, &row)).unwrap();
    }

    /// The app ends after the switch wrote its note, and `sent` says whether the
    /// key went out.
    fn turn_on_and_crash(&self, id: &str, server: &str, sent: bool) {
        let note = TurnedOn {
            certain: !self.is_recorded(id, &route(server)),
            device_id: id.into(),
            server: route(server),
        };
        self.removed().note(&note, &[REMOVED.to_string()]);
        if sent {
            self.on_unanswered(server);
        }
    }
}

impl Records for Hmux {
    fn list(&self) -> Result<String, String> {
        self.note("list".into());
        Ok(self.print())
    }

    fn revoke(&self, id: &str, forget: bool) -> Result<Vec<PairingRevokeFailure>, KeyRemovalError> {
        self.note(format!("revoke {id} forget={forget}"));
        let mut records = self.records.lock().unwrap();
        let at = records.iter().position(|one| one["device_id"] == id);
        let mut record = records.remove(at.ok_or_else(|| "No such paired device".to_string())?);
        let hosts = record["hosts"].as_array_mut().unwrap();
        let mut left = Vec::new();
        hosts.retain_mut(|row| {
            let name = row["name"].as_str().unwrap().to_string();
            let mut others = records
                .iter()
                .flat_map(|one| one["hosts"].as_array().unwrap());
            if !may_hold(row) {
                return false;
            }
            if self.reaches(&name) {
                // Another record keeps the key there. Hmux only asks the server to
                // go on without this one.
                let shared =
                    others.any(|other| other["name"] == row["name"] && other["installed"] == true);
                if !shared {
                    self.keys.lock().unwrap().remove(&name);
                }
                return false;
            }
            left.push(PairingRevokeFailure {
                name,
                failure: "No route to host".into(),
                connection_only: false,
            });
            true
        });
        if !hosts.is_empty() && !forget {
            records.insert(at.unwrap(), record);
        }
        Ok(left)
    }

    fn off(&self, id: &str, row: &Row) -> Result<AccessOutcome, String> {
        self.note(format!("off {} for {id}", row.name));
        if self.no_switch {
            return Ok(AccessOutcome::UpdateRequired);
        }
        if !self.reaches(&row.name) {
            return Ok(AccessOutcome::Unreachable);
        }
        self.write(&row.name, false, None);
        self.keys.lock().unwrap().remove(&row.name);
        Ok(AccessOutcome::Removed)
    }
}

fn keys(hmux: Hmux) -> Keys {
    let mut keys = Keys::default();
    keys.hmux = Some(hmux);
    keys
}

fn hmux(keys: &Keys) -> &Hmux {
    keys.hmux.as_ref().unwrap()
}

/// The person removes the phone's entry `id`, and nothing was asked for it yet.
async fn begin(keys: &Keys, id: &str) {
    let phone = RemovedPhone::new(id, Some("Phone".into()), Vec::new());
    remove(&hmux(keys).removed(), phone, cut()).await.unwrap();
}

async fn ask_for(keys: &Keys, id: &str, asks: Asks) -> Tried {
    let removed = hmux(keys).removed();
    attempt(
        &Servers::with(keys),
        &removed,
        id,
        asks,
        cut(),
        certificate(),
    )
    .await
}

async fn ask(keys: &Keys) -> Tried {
    ask_for(keys, REMOVED, Asks::TheApp).await
}

async fn press_stop(keys: &Keys) {
    stop(&keys, &hmux(keys).removed(), REMOVED).await.unwrap();
}

/// The next start of the app: only what is on the disk is left.
fn restart(mut keys: Keys) -> Keys {
    keys.hmux.as_mut().unwrap().unwritten = Unwritten::default();
    keys
}

/// What Settings says: the servers left, and those whose key was taken though
/// they may have been turned on since.
fn says(keys: &Keys) -> (Vec<String>, Vec<String>) {
    let listed: Vec<Removal> = hmux(keys).removed().listed(known);
    let listed = serde_json::to_value(listed).unwrap();
    let names = |value: &Value| -> Vec<String> {
        let all = value.as_array().into_iter().flatten();
        all.map(|one| one.as_str().or(one["name"].as_str()).unwrap().into())
            .collect()
    };
    (names(&listed[0]["left"]), names(&listed[0]["taken"]))
}

/// Both pairings have `far`, which can't be reached when the phone is removed.
async fn removed_with_one_unreachable() -> Keys {
    let keys = keys(Hmux::with(
        &[(REMOVED, &["far", "near"]), (IN_USE, &["far", "near"])],
        &["far"],
    ));
    begin(&keys, REMOVED).await;
    assert_eq!(ask(&keys).await, Tried::Later);
    hmux(&keys).record(IN_USE);
    assert_eq!(hmux(&keys).lets_in(), ["far"]);
    assert_eq!(says(&keys).0, ["far"]);
    hmux(&keys).asked();
    keys
}

#[tokio::test]
async fn a_server_turned_on_since_stays_and_the_unreachable_one_is_asked_until_its_key_is_gone() {
    for (restarts, asks) in [
        (false, Asks::TheApp),
        (true, Asks::TheApp),
        (false, Asks::ThePerson),
    ] {
        let mut keys = removed_with_one_unreachable().await;
        hmux(&keys).turn_on(IN_USE, "later");
        if restarts {
            keys = restart(keys);
        }
        for _ in 0..2 {
            assert_eq!(ask_for(&keys, REMOVED, asks).await, Tried::Later);
            assert_eq!(hmux(&keys).lets_in(), ["far", "later"]);
            assert_eq!(says(&keys), (vec!["far".to_string()], vec![]));
            let asked = hmux(&keys).asked();
            assert!(
                asked.contains(&format!("off far for {IN_USE}")),
                "{asked:?}"
            );
        }
        hmux(&keys).is_back("far");
        assert_eq!(ask_for(&keys, REMOVED, asks).await, Tried::Done);
        assert_eq!(hmux(&keys).lets_in(), ["later"]);
        let on_record = hmux(&keys).on_record(IN_USE);
        assert_eq!(on_record, Some(vec!["later".to_string()]));
        assert!(hmux(&keys).removed().read().unwrap().is_empty());
    }
}

#[tokio::test]
async fn stop_asks_once_more_and_keeps_the_pairing_with_its_later_server() {
    for back in [false, true] {
        let keys = removed_with_one_unreachable().await;
        hmux(&keys).turn_on(IN_USE, "later");
        if back {
            hmux(&keys).is_back("far");
        }
        press_stop(&keys).await;
        assert!(hmux(&keys)
            .asked()
            .contains(&format!("off far for {IN_USE}")));
        assert!(hmux(&keys).removed().read().unwrap().is_empty());
        let left = if back {
            vec!["later"]
        } else {
            vec!["far", "later"]
        };
        assert_eq!(hmux(&keys).lets_in(), left);
        assert_eq!(hmux(&keys).on_record(IN_USE).unwrap(), left);
    }
}

#[tokio::test]
async fn a_pairing_recorded_again_after_the_removal_is_left_alone() {
    let keys = keys(Hmux::with(
        &[(REMOVED, &["near"]), (IN_USE, &["near"])],
        &[],
    ));
    begin(&keys, REMOVED).await;
    // The app runs for less than a code lives, so it looks once more.
    let early = || {
        let removed = hmux(&keys).removed();
        removed.in_run_of(std::time::Duration::ZERO)
    };
    let servers = Servers::with(&keys);
    let look = || async {
        let removed = early();
        attempt(
            &servers,
            &removed,
            REMOVED,
            Asks::TheApp,
            cut(),
            certificate(),
        )
        .await
    };
    assert_eq!(look().await, Tried::Later);
    assert!(hmux(&keys).lets_in().is_empty());
    assert_eq!(hmux(&keys).on_record(IN_USE), None);

    hmux(&keys).record(IN_USE);
    // Without a note: the record itself says that it is from after the removal.
    hmux(&keys).on("later");
    assert_eq!(look().await, Tried::Later);
    let keys = restart(keys);
    assert_eq!(ask(&keys).await, Tried::Done);
    assert_eq!(hmux(&keys).lets_in(), ["later"]);
    assert!(hmux(&keys).removed().read().unwrap().is_empty());
}

#[tokio::test]
async fn the_unreachable_server_itself_stays_once_it_was_turned_on() {
    let keys = removed_with_one_unreachable().await;
    // It is still off, so the key that is there is the one from before.
    hmux(&keys).turn_on(IN_USE, "far");
    assert_eq!(ask(&keys).await, Tried::Later);
    assert_eq!(says(&keys), (vec!["far".to_string()], vec![]));

    hmux(&keys).is_back("far");
    hmux(&keys).turn_on(IN_USE, "far");
    let keys = restart(keys);
    assert_eq!(ask(&keys).await, Tried::Done);
    assert_eq!(hmux(&keys).lets_in(), ["far"]);
}

#[tokio::test]
async fn a_server_that_may_have_been_turned_on_before_is_taken_and_named() {
    type TurnOn = fn(&Hmux);
    let ways: [(&str, TurnOn); 2] = [
        // From a terminal, which leaves no note.
        ("later", |hmux| _ = hmux.on("later")),
        // The app ended before the answer, and the key may be the older one.
        ("far", |hmux| hmux.turn_on_and_crash(IN_USE, "far", true)),
    ];
    for (server, turn_on) in ways {
        for stops in [false, true] {
            let keys = removed_with_one_unreachable().await;
            hmux(&keys).is_back("far");
            turn_on(hmux(&keys));
            let keys = restart(keys);
            if stops {
                press_stop(&keys).await;
            } else {
                assert_eq!(ask(&keys).await, Tried::Done);
            }
            assert!(hmux(&keys).lets_in().is_empty());
            // Until the person has read it, also after another try.
            assert_eq!(ask(&keys).await, Tried::Done);
            assert_eq!(says(&keys), (vec![], vec![server.to_string()]));
            press_stop(&keys).await;
            assert_eq!(ask(&keys).await, Tried::Done);
            assert!(hmux(&keys).removed().read().unwrap().is_empty());
        }
    }
}

#[tokio::test]
async fn a_server_that_keeps_its_key_is_not_said_to_have_lost_it() {
    let keys = removed_with_one_unreachable().await;
    hmux(&keys).turn_on_and_crash(IN_USE, "far", false);
    // Also where the app ended between naming it and asking for it.
    let removed = hmux(&keys).removed();
    removed.update(REMOVED, |phone| phone.taken = vec!["far".into()]);
    assert_eq!(ask(&keys).await, Tried::Later);
    assert_eq!(says(&keys), (vec!["far".to_string()], vec![]));
    // Stop forgets it, which takes no key either.
    press_stop(&keys).await;
    assert_eq!(hmux(&keys).lets_in(), ["far"]);
    assert!(hmux(&keys).removed().read().unwrap().is_empty());
}

#[tokio::test]
async fn the_removal_wins_where_hmux_has_no_switch() {
    let mut keys = removed_with_one_unreachable().await;
    hmux(&keys).turn_on(IN_USE, "later");
    hmux(&keys).is_back("far");
    keys.hmux.as_mut().unwrap().no_switch = true;
    assert_eq!(ask(&keys).await, Tried::Done);
    assert!(hmux(&keys).lets_in().is_empty());
    assert_eq!(says(&keys), (vec![], vec!["later".to_string()]));
}

/// As the app wrote it before this change, next to records in which one server
/// could not be reached.
#[tokio::test]
async fn a_removal_from_before_this_change_goes_on_as_it_did() {
    let far = ["far"];
    let keys = keys(Hmux::with(&[(IN_USE, &far)], &["far"]));
    let file = json!({ "phones": [{
        "deviceId": REMOVED, "label": "Phone", "removedAtMs": 1000, "cut": "saved",
        "asked": true, "servers": [], "pairings": [IN_USE], "connections": [],
        "left": [{ "name": "far", "failure": "No route to host", "holdsKey": true }]
    }]});
    let path = hmux(&keys).home.path().join(FILE);
    std::fs::write(&path, file.to_string()).unwrap();
    let as_before = ["list", "list", "revoke in-use forget=false"];
    assert_eq!(ask(&keys).await, Tried::Later);
    assert_eq!(hmux(&keys).asked(), as_before);
    assert_eq!(says(&keys), (far.map(String::from).to_vec(), vec![]));
    assert!(!std::fs::read_to_string(&path).unwrap().contains("later"));

    // Turned on with the app from before, which noted nothing: the key goes with
    // the same command, and Settings says so.
    hmux(&keys).on("later");
    hmux(&keys).is_back("far");
    assert_eq!(ask(&keys).await, Tried::Done);
    assert_eq!(hmux(&keys).asked()[..3], as_before);
    assert!(hmux(&keys).lets_in().is_empty());
    assert_eq!(says(&keys).1, ["later"]);
}

#[tokio::test]
async fn without_a_later_server_the_commands_are_those_of_before() {
    let keys = keys(Hmux::with(
        &[
            (REMOVED, &["far"]),
            (IN_USE, &["far", "near"]),
            ("older", &["near"]),
        ],
        &["far"],
    ));
    begin(&keys, REMOVED).await;
    let commands = [
        "list",
        "revoke removed forget=false",
        "list",
        "revoke in-use forget=false",
        "revoke older forget=false",
    ];
    assert_eq!(ask(&keys).await, Tried::Later);
    assert_eq!(hmux(&keys).asked(), commands);
    // Nothing of `older` is left.
    assert_eq!(ask(&keys).await, Tried::Later);
    assert_eq!(hmux(&keys).asked(), commands[..4]);
    press_stop(&keys).await;
    let forgets = commands[..4].iter().map(|one| one.replace("false", "true"));
    assert_eq!(hmux(&keys).asked(), forgets.collect::<Vec<_>>());
}

/// Hmux asks a server that keeps the key as well. One that can't be reached then
/// has nothing to give up, so Settings does not name it.
#[tokio::test]
async fn a_later_server_that_is_off_is_not_said_to_keep_a_key_of_the_removed_one() {
    let keys = removed_with_one_unreachable().await;
    hmux(&keys).turn_on(IN_USE, "later");
    hmux(&keys).is_back("far");
    hmux(&keys).unreachable.lock().unwrap().insert("later");
    assert_eq!(ask(&keys).await, Tried::Later);
    assert!(hmux(&keys).removed().listed(known).is_empty());
    assert_eq!(hmux(&keys).lets_in(), ["later"]);
    hmux(&keys).is_back("later");
    assert_eq!(ask(&keys).await, Tried::Done);
    assert_eq!(hmux(&keys).lets_in(), ["later"]);
}

#[tokio::test]
async fn a_server_turned_on_before_the_first_try_looked_stays() {
    for restarts in [false, true] {
        let mut keys = keys(Hmux::with(
            &[(REMOVED, &["far"]), (IN_USE, &["far"])],
            &["far"],
        ));
        begin(&keys, REMOVED).await;
        hmux(&keys).turn_on(IN_USE, "later");
        if restarts {
            keys = restart(keys);
        }
        assert_eq!(ask(&keys).await, Tried::Later);
        assert_eq!(hmux(&keys).lets_in(), ["far", "later"]);
        hmux(&keys).is_back("far");
        ask(&keys).await;
        assert_eq!(hmux(&keys).lets_in(), ["later"]);
    }
}

/// A switch takes its turn between two steps of one try.
#[tokio::test]
async fn a_server_turned_on_during_a_try_stays_in_that_one_and_the_next() {
    let keys = removed_with_one_unreachable().await;
    *hmux(&keys).meanwhile.lock().unwrap() = Some("later");
    assert_eq!(ask(&keys).await, Tried::Later);
    assert_eq!(hmux(&keys).lets_in(), ["far", "later"]);
    hmux(&keys).is_back("far");
    let keys = restart(keys);
    assert_eq!(ask(&keys).await, Tried::Done);
    assert_eq!(hmux(&keys).lets_in(), ["later"]);
}

/// Nothing was on record for the server when the note was written, so whatever
/// is there came after the removal, with or without an answer.
#[tokio::test]
async fn a_restart_during_a_switch_keeps_a_server_that_is_new_to_the_phone() {
    for sent in [false, true] {
        let keys = removed_with_one_unreachable().await;
        hmux(&keys).turn_on_and_crash(IN_USE, "later", sent);
        hmux(&keys).is_back("far");
        let keys = restart(keys);
        ask(&keys).await;
        let left: &[&str] = if sent { &["later"] } else { &[] };
        assert_eq!(hmux(&keys).lets_in(), left);
        let taken = hmux(&keys).removed().get(REMOVED).unwrap_or_default().taken;
        assert!(taken.is_empty());
    }
}

/// A removal that begins while the key is on its way came after the switch.
#[tokio::test]
async fn a_removal_that_begins_during_a_switch_takes_that_server_too() {
    let keys = keys(Hmux::with(
        &[(REMOVED, &["far"]), (IN_USE, &["far"])],
        &["far"],
    ));
    // Another one is under way already, so a note is written.
    hmux(&keys).removed().begin(RemovedPhone::code("code"));
    let hmux = hmux(&keys);
    hmux.turn_on_as(IN_USE, "later", || {
        let phone = RemovedPhone::new(REMOVED, Some("Phone".into()), Vec::new());
        hmux.removed().begin(phone);
        hmux.on("later")
    });
    assert_eq!(hmux.removed().get("code").unwrap().later.len(), 1);
    assert!(hmux.removed().get(REMOVED).unwrap().later.is_empty());
    ask(&keys).await;
    assert_eq!(hmux.lets_in(), ["far"]);
}

/// So did one that the person starts while the switch still asks Hmux what it has
/// on record.
#[tokio::test]
async fn a_removal_that_begins_before_the_note_is_not_noted() {
    let keys = keys(Hmux::with(
        &[(REMOVED, &["far"]), (IN_USE, &["far"])],
        &["far"],
    ));
    hmux(&keys).removed().begin(RemovedPhone::code("code"));
    let hmux = hmux(&keys);
    let answer: Result<_, ()> = turn_on(
        &hmux.removed(),
        IN_USE,
        || Some(route("later")),
        |route| {
            let phone = RemovedPhone::new(REMOVED, Some("Phone".into()), Vec::new());
            hmux.removed().begin(phone);
            hmux.is_recorded(IN_USE, route)
        },
        || Ok(hmux.on("later")),
    );
    answer.unwrap();
    assert_eq!(hmux.removed().get("code").unwrap().later.len(), 1);
    assert!(hmux.removed().get(REMOVED).unwrap().later.is_empty());
    ask(&keys).await;
    assert_eq!(hmux.lets_in(), ["far"]);
}

/// The server may be out of reach just then. Its key is the removal's again.
#[tokio::test]
async fn a_server_turned_off_without_an_answer_loses_its_key_in_a_later_try() {
    let moved = Some(Route {
        host: "moved.example.invalid".into(),
        ..route("later")
    });
    // As it was, at another address in the app's list, and gone from there.
    for now in [Some(route("later")), moved, None] {
        let keys = removed_with_one_unreachable().await;
        hmux(&keys).turn_on(IN_USE, "later");
        hmux(&keys).turn_on(IN_USE, "other");
        hmux(&keys).unreachable.lock().unwrap().insert("later");
        hmux(&keys).turn_off(IN_USE, "later", now);
        assert_eq!(hmux(&keys).lets_in(), ["far", "later", "other"]);
        assert_eq!(ask(&keys).await, Tried::Later);
        assert_eq!(hmux(&keys).lets_in(), ["far", "later", "other"]);
        hmux(&keys).is_back("later");
        assert_eq!(ask(&keys).await, Tried::Later);
        assert_eq!(hmux(&keys).lets_in(), ["far", "other"]);
        hmux(&keys).is_back("far");
        assert_eq!(ask(&keys).await, Tried::Done);
        assert_eq!(hmux(&keys).lets_in(), ["other"]);
    }
}

/// Another phone's server at the same address stays noted.
#[test]
fn a_switch_is_that_of_its_own_phone() {
    let hmux = Hmux::with(
        &[(REMOVED, &["far"]), (IN_USE, &["far"]), ("other", &["far"])],
        &[],
    );
    hmux.records.lock().unwrap()[2]["fingerprint"] = "SHA256:other".into();
    let list = hmux.listed();
    let is_it = switched_off(&list, REMOVED, "far", Some(route("far")));
    assert!(is_it(IN_USE, &route("far")));
    assert!(!is_it("other", &route("far")));
    assert!(!is_it(IN_USE, &route("near")));
    // Nothing tells them apart, and then the removal wins.
    assert!(switched_off(&Err(()), REMOVED, "far", None)(
        "other",
        &route("near")
    ));
}

/// A try that can't read what is being removed has not found that it is over.
#[tokio::test]
async fn a_failed_read_in_a_try_takes_nothing_for_gone() {
    for steps in [1, 2] {
        let keys = keys(Hmux::with(
            &[(REMOVED, &["near"]), (IN_USE, &["near"])],
            &[],
        ));
        begin(&keys, REMOVED).await;
        *hmux(&keys).unreadable.lock().unwrap() = steps;
        assert_eq!(ask(&keys).await, Tried::Later);
        assert_eq!(ask(&keys).await, Tried::Done);
        assert!(hmux(&keys).lets_in().is_empty());
        assert_eq!(hmux(&keys).on_record(REMOVED), None);
    }
}

/// The app remembers a removal that it can't write down.
#[tokio::test]
async fn a_removal_takes_the_keys_also_while_its_file_cannot_be_read_at_all() {
    let keys = keys(Hmux::with(
        &[(REMOVED, &["near"]), (IN_USE, &["near", "second"])],
        &[],
    ));
    std::fs::create_dir(hmux(&keys).home.path().join(FILE)).unwrap();
    begin(&keys, REMOVED).await;
    let removed = hmux(&keys).removed();
    let (servers, asks) = (Servers::with(&keys), Asks::TheApp);
    // Nothing is saved, so it goes on. Its own steps leave the file as it is.
    let tried = attempt(&servers, &removed, REMOVED, asks, cut(), certificate()).await;
    assert_eq!(tried, Tried::Soon);
    assert!(hmux(&keys).lets_in().is_empty());
}

/// Nor has one that can't read it before its first question, or before its turn.
#[tokio::test]
async fn a_removal_goes_on_after_its_record_could_not_be_read_for_a_moment() {
    for (before_the_cut, tried) in [(true, Tried::Soon), (false, Tried::Later)] {
        let keys = keys(Hmux::with(
            &[(REMOVED, &["near"]), (IN_USE, &["near"])],
            &[],
        ));
        begin(&keys, REMOVED).await;
        hmux(&keys).can_read(!before_the_cut);
        let removed = hmux(&keys).removed();
        let cut = async {
            hmux(&keys).can_read(false);
            cut().await
        };
        let servers = Servers::with(&keys);
        let asks = Asks::TheApp;
        let answer = attempt(&servers, &removed, REMOVED, asks, cut, certificate()).await;
        assert_eq!(answer, tried);
        hmux(&keys).can_read(true);
        assert_eq!(hmux(&keys).lets_in(), ["near"]);
        assert_eq!(ask(&keys).await, Tried::Done);
        assert!(hmux(&keys).lets_in().is_empty());
    }
}

/// The removed record says which other pairings the phone had, so it stays until
/// those are written down.
#[tokio::test]
async fn a_failed_read_before_the_other_pairings_are_saved_takes_nothing_yet() {
    let keys = keys(Hmux::with(
        &[(REMOVED, &["near"]), (IN_USE, &["near", "second"])],
        &[],
    ));
    begin(&keys, REMOVED).await;
    *hmux(&keys).unreadable_once_listed.lock().unwrap() = true;
    assert_eq!(ask(&keys).await, Tried::Later);
    hmux(&keys).can_read(true);
    assert_eq!(hmux(&keys).lets_in(), ["near", "second"]);
    assert!(hmux(&keys).on_record(REMOVED).is_some());
    assert_eq!(ask(&keys).await, Tried::Done);
    assert!(hmux(&keys).lets_in().is_empty());
}

#[tokio::test]
async fn two_removals_of_one_key_take_what_was_there_and_leave_what_came_after_both() {
    let keys = keys(Hmux::with(
        &[
            (REMOVED, &["far"]),
            ("second", &["far"]),
            (IN_USE, &["far"]),
        ],
        &["far"],
    ));
    begin(&keys, REMOVED).await;
    begin(&keys, "second").await;
    ask(&keys).await;
    ask_for(&keys, "second", Asks::TheApp).await;
    hmux(&keys).turn_on(IN_USE, "later");
    ask(&keys).await;
    ask_for(&keys, "second", Asks::TheApp).await;
    assert_eq!(hmux(&keys).lets_in(), ["far", "later"]);
    hmux(&keys).is_back("far");
    ask_for(&keys, "second", Asks::TheApp).await;
    ask(&keys).await;
    assert_eq!(hmux(&keys).lets_in(), ["later"]);
    assert!(hmux(&keys).removed().read().unwrap().is_empty());
}

#[tokio::test]
async fn removing_the_pairing_in_use_later_takes_its_later_servers_too() {
    for first in [REMOVED, IN_USE] {
        let keys = removed_with_one_unreachable().await;
        hmux(&keys).turn_on(IN_USE, "later");
        begin(&keys, IN_USE).await;
        let second = if first == REMOVED { IN_USE } else { REMOVED };
        ask_for(&keys, first, Asks::TheApp).await;
        ask_for(&keys, second, Asks::TheApp).await;
        assert_eq!(hmux(&keys).lets_in(), ["far"]);
        hmux(&keys).is_back("far");
        ask_for(&keys, first, Asks::TheApp).await;
        ask_for(&keys, second, Asks::TheApp).await;
        assert!(hmux(&keys).lets_in().is_empty());
        assert!(hmux(&keys).removed().read().unwrap().is_empty());
    }
}

/// The removed device's own record also names what was turned on since. It goes
/// only once another record keeps that key.
#[tokio::test]
async fn the_removed_record_waits_until_another_one_keeps_the_later_server() {
    let keys = keys(Hmux::with(&[(REMOVED, &["far"]), (IN_USE, &[])], &["far"]));
    begin(&keys, REMOVED).await;
    ask(&keys).await;
    let hmux = hmux(&keys);
    hmux.record(IN_USE);
    hmux.turn_on_as(IN_USE, "later", || hmux.on_unanswered("later"));
    hmux.is_back("far");
    assert_eq!(ask(&keys).await, Tried::Later);
    assert_eq!(hmux.lets_in(), ["later"]);
    assert!(hmux.on_record(REMOVED).is_some());

    hmux.turn_on(IN_USE, "later");
    assert_eq!(ask(&keys).await, Tried::Done);
    assert_eq!(hmux.lets_in(), ["later"]);
    assert_eq!(hmux.on_record(REMOVED), None);
}

/// Another route to the same address may end at another machine.
#[tokio::test]
async fn a_note_counts_for_its_own_route_only() {
    let keys = removed_with_one_unreachable().await;
    hmux(&keys).is_back("far");
    let removed = hmux(&keys).removed();
    let note = TurnedOn {
        device_id: IN_USE.into(),
        server: Route {
            ssh_config_alias: Some("through-a-bastion".into()),
            ..route("far")
        },
        certain: true,
    };
    removed.note(&note, &[REMOVED.to_string()]);
    assert_eq!(ask(&keys).await, Tried::Done);
    assert!(hmux(&keys).lets_in().is_empty());
}
