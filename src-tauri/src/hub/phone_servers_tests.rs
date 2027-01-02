use super::super::removed_phones::Unwritten;
use super::*;
use dure_phone_hub::identity::ServerKeyFacts;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};

const PHONE: &str = "phone";
const KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";

fn phone(id: &str, source: serde_json::Value) -> PairedDevice {
    let mut p: PairedDevice = serde_json::from_value(json!({
        "device_id":id,"label":"--phone","connected":true,
        "redeemed":{"at_ms":1,"connected":true}
    }))
    .unwrap();
    p.server_key = Some(KEY.parse().unwrap());
    p.servers = serde_json::from_value(source).unwrap();
    p
}

fn server(id: &str, installed: bool) -> DirectHost {
    DirectHost {
        id: id.into(),
        name: id.into(),
        host: "example.invalid".into(),
        port: 22,
        user: "user".into(),
        installed,
        host_key_fingerprint: installed.then(|| format!("SHA256:{}", "A".repeat(43))),
    }
}

fn pairing(id: &str, key: &str, hosts: &[&str]) -> Pairing {
    Pairing {
        device_id: id.into(),
        fingerprint: key.into(),
        paired_at_unix_ms: 1,
        original_id: None,
        hosts: hosts
            .iter()
            .map(|id| Row {
                host: server(id, true),
                this_laptop: false,
                failed: false,
                pending: false,
            })
            .collect(),
    }
}

#[derive(Default)]
struct State {
    phones: Vec<PairedDevice>,
    rows: Vec<Pairing>,
    attempts: Vec<Option<String>>,
    grants: Vec<String>,
    invitations: Vec<String>,
    removals: Vec<String>,
    published: Vec<(String, Vec<DirectHost>)>,
    asks: Vec<bool>,
    changed: bool,
    incomplete: bool,
    /// Every pending row gets its receipt right after the next read.
    receipt: bool,
    /// The app starts to recover the phone's invitation once the list was read.
    recovering_after_look: bool,
    unread: bool,
    fail_at: Option<&'static str>,
    no_answer: bool,
    remove_at: Option<&'static str>,
    reads: usize,
    inventories: usize,
    release: bool,
    active: usize,
    peak: usize,
    workers: HashSet<std::thread::ThreadId>,
}

struct Fake {
    home: tempfile::TempDir,
    memory: Unwritten,
    state: Mutex<State>,
    old: AtomicBool,
    progress: std::sync::Condvar,
}

impl Fake {
    fn new() -> Self {
        let phone = phone(PHONE, json!({"source":"redemption"}));
        Self {
            home: tempfile::tempdir().unwrap(),
            memory: Unwritten::default(),
            old: AtomicBool::new(false),
            progress: std::sync::Condvar::new(),
            state: Mutex::new(State {
                phones: vec![phone],
                ..State::default()
            }),
        }
    }
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }
    fn codes(&self) -> OpenCodes {
        OpenCodes::new(self.home.path())
    }
    fn removed(&self) -> RemovedPhones<'_> {
        RemovedPhones::new(Ok(self.home.path().to_owned()), &self.memory)
    }
    fn turn(&self, work: &Work) {
        work.changed();
        let _ = work.run(self, self, &self.codes(), &self.removed(), Instant::now);
    }
    fn code(&self, work: &Work) {
        assert!(work.reserve(
            self,
            PHONE,
            &["build".into()],
            Instant::now() + Duration::from_secs(300)
        ));
    }
    fn cleanup(&self, reachable: bool) {
        let mut s = self.state();
        for id in self.removed().ids() {
            s.phones.retain(|phone| phone.device_id != id);
            if reachable {
                s.rows.retain(|r| r.device_id != id);
                self.removed().drop(&id).unwrap();
            }
        }
    }

    fn wrong_key(&self) {
        let mut s = self.state();
        s.invitations.push(PHONE.into());
        s.rows.push(pairing(PHONE, "invitation", &["old"]));
    }
    fn late(&self, id: &str) {
        let mut s = self.state();
        if let Some(row) = s.rows.iter_mut().find(|r| r.device_id == PHONE) {
            if row.fingerprint == "phone-key" {
                return;
            }
            row.device_id = id.into();
        }
        s.rows.push(pairing(PHONE, "phone-key", &[]));
    }
}

impl Hub for Fake {
    fn phones(&self) -> Result<Vec<PairedDevice>, ()> {
        let s = self.state();
        if s.unread {
            return Err(());
        }
        Ok(s.phones.clone())
    }
    fn ask(&self, id: &str, ask: bool) -> Result<(), ()> {
        let mut s = self.state();
        if s.fail_at == Some("ask") && id == PHONE {
            return Err(());
        }
        s.phones
            .iter_mut()
            .find(|p| p.device_id == id)
            .unwrap()
            .servers
            .needs_server_key = ask;
        s.asks.push(ask);
        Ok(())
    }
    fn publish(&self, id: &str, hosts: &[DirectHost]) -> Result<(), ()> {
        let mut s = self.state();
        if s.fail_at == Some("publish") && id == PHONE {
            return Err(());
        }
        s.phones
            .iter_mut()
            .find(|p| p.device_id == id)
            .unwrap()
            .direct_hosts = Some(hosts.to_owned());
        s.published.push((id.into(), hosts.to_owned()));
        Ok(())
    }
    fn remove(&self, id: &str) {
        assert!(self.removed().ids().contains(&id.to_owned()));
        self.state().removals.push(id.into());
    }
}

impl Hmux for Fake {
    fn inventory(&self) -> Result<Option<Vec<Destination>>, ()> {
        self.state().inventories += 1;
        if self.old.load(Ordering::Relaxed) {
            return Ok(None);
        }
        Ok(Some(
            ["build", "down"]
                .iter()
                .map(|id| Destination {
                    id: (*id).into(),
                    name: (*id).into(),
                    host: "example.invalid".into(),
                    port: 22,
                    user: "user".into(),
                    destination_sha256: if self.state().changed { "b" } else { "a" }.repeat(64),
                })
                .collect(),
        ))
    }
    fn list(&self) -> Result<Vec<Pairing>, ()> {
        let mut s = self.state();
        s.reads += 1;
        if s.incomplete || (s.fail_at == Some("list") && s.reads == 2) {
            Err(())
        } else {
            let rows = s.rows.clone();
            if s.recovering_after_look {
                s.invitations.push(PHONE.into());
            }
            if s.receipt {
                s.rows
                    .iter_mut()
                    .flat_map(|r| &mut r.hosts)
                    .for_each(|row| {
                        row.host = server(&row.host.id, true);
                        (row.pending, row.failed) = (false, false);
                    });
            }
            Ok(rows)
        }
    }
    fn inviting(&self, id: &str) -> bool {
        self.state().invitations.iter().any(|i| i == id)
    }
    fn server(&self, host: &str) -> Option<Route> {
        let host = server(host, true);
        Some(Route {
            host: host.host,
            port: host.port,
            user: host.user,
            ssh_config_alias: None,
        })
    }
    fn end(&self, id: &str) {
        let mut s = self.state();
        assert!(s
            .rows
            .iter()
            .any(|r| r.device_id == id && r.fingerprint == "phone-key"));
        assert!(self.removed().waiting(id).is_empty());
        s.invitations.retain(|i| i != id);
    }
    fn record(&self, phone: &PairedDevice, aside: Option<&str>) -> Result<Recorded, ()> {
        let id = &phone.device_id;
        assert!(self.codes().recordings().unwrap().contains(id));
        if let Some(new) = aside {
            assert!(self.removed().waiting(id).contains(&new.to_owned()));
            assert!(!self.removed().ids().contains(&new.to_owned()));
        }
        assert!(phone.server_key.as_ref().unwrap().as_str() == KEY);
        let mut s = self.state();
        s.attempts.push(aside.map(str::to_string));
        if s.no_answer && id == PHONE {
            return Err(());
        }
        if s.remove_at == Some("record") {
            self.removed().begin(RemovedPhone::code(id));
        }
        let mut moved = false;
        if let Some(existing) = s.rows.iter_mut().find(|r| &r.device_id == id) {
            if existing.fingerprint == "phone-key" {
                return Ok(Recorded {
                    outcome: Outcome::Known,
                    set_aside: false,
                });
            }
            let Some(new) = aside else {
                return Ok(Recorded {
                    outcome: Outcome::Conflict,
                    set_aside: false,
                });
            };
            existing.device_id = new.into();
            moved = true;
        }
        s.rows.push(pairing(id, "phone-key", &[]));
        Ok(Recorded {
            outcome: Outcome::Recorded,
            set_aside: moved,
        })
    }
    fn grant(&self, id: &str, host: &str, digest: &str) -> Result<AccessOutcome, ()> {
        let mut s = self.state();
        assert!(!s.invitations.contains(&id.to_owned()));
        s.grants.push(host.into());
        if host == "paused" {
            self.progress.notify_all();
            while !s.release {
                s = self.progress.wait(s).unwrap();
            }
        }
        if host.starts_with("batch-") {
            s.workers.insert(std::thread::current().id());
            s.active += 1;
            s.peak = s.peak.max(s.active);
            self.progress.notify_all();
            // Make the first wave overlap. One connection stays open until
            // even the last server has had a turn.
            let needed = if host == "batch-00" { 20 } else { 8 };
            while s.grants.len() < needed {
                s = self.progress.wait(s).unwrap();
            }
            s.active -= 1;
        }
        if s.fail_at == Some("grant") && id == PHONE {
            return Err(());
        }
        if s.remove_at == Some("grant") {
            s.phones.clear()
        }
        if s.changed && digest == "a".repeat(64) {
            return Ok(AccessOutcome::DestinationChanged);
        }
        if host == "down" {
            return Ok(AccessOutcome::NotSent);
        }
        let r = s.rows.iter_mut().find(|r| r.device_id == id).unwrap();
        assert_eq!(r.fingerprint, "phone-key");
        r.hosts
            .push(pairing(id, "phone-key", &[host]).hosts.remove(0));
        Ok(AccessOutcome::Added)
    }
}

#[test]
fn old_hmux_does_no_work() {
    let f = Fake::new();
    f.old.store(true, Ordering::Relaxed);
    let work = Work::default();
    assert!(!work.reserve(&f, PHONE, &[], Instant::now() + Duration::from_secs(1)));
    assert!(work
        .run(&f, &f, &f.codes(), &f.removed(), Instant::now)
        .is_ok());
    let s = f.state();
    assert!(s.attempts.is_empty() && s.asks.is_empty() && s.published.is_empty());
}

#[test]
fn a_redemption_uses_the_choice_once_with_or_without_an_invitation() {
    for invited in [true, false] {
        let f = Fake::new();
        let work = Work::default();
        if invited {
            f.state().invitations.push(PHONE.into())
        }
        f.code(&work);
        f.turn(&work);
        f.turn(&work);
        let s = f.state();
        assert_eq!(s.grants, ["build"]);
        assert_eq!(s.published.last().unwrap().1, [server("build", true)]);
        assert!(s.invitations.is_empty() && f.removed().ids().is_empty());
    }
}

#[test]
fn another_invitations_key_waits_for_its_server_without_cutting_the_phone() {
    let f = Fake::new();
    let work = Work::default();
    f.wrong_key();
    f.code(&work);
    f.turn(&work);
    f.cleanup(false);
    let s = f.state();
    let moved = s.attempts[0].clone().unwrap();
    assert_eq!(s.removals, std::slice::from_ref(&moved));
    assert!(s
        .rows
        .iter()
        .any(|row| row.device_id == moved && row.fingerprint == "invitation"));
    assert_eq!(s.published.last().unwrap().1, [server("build", true)]);
    drop(s);
    f.cleanup(true);
    let s = f.state();
    assert_eq!(s.rows.len(), 1);
    assert_eq!(s.phones[0].connected, Some(true));
    assert_eq!(s.rows[0].device_id, PHONE);
    assert_eq!(s.rows[0].fingerprint, "phone-key");
}

#[test]
fn restart_after_each_record_step_retires_only_the_displaced_key() {
    for step in 1..=4 {
        let f = Fake::new();
        f.wrong_key();
        f.codes().recording(PHONE, true).unwrap();
        f.removed().wait_for_record(PHONE, "aside").unwrap();
        if step >= 2 {
            f.late("aside")
        }
        if step >= 3 {
            f.removed().answered(PHONE, None).unwrap();
        }
        if step >= 4 {
            f.end(PHONE);
            f.codes().recording(PHONE, false).unwrap();
        }
        f.turn(&Work::default());
        let s = f.state();
        assert!(s.invitations.is_empty());
        assert!(s
            .rows
            .iter()
            .any(|r| r.device_id == PHONE && r.fingerprint == "phone-key"));
        assert!(f.removed().waiting(PHONE).is_empty());
        assert!(f.removed().ids().contains(&"aside".to_string()));
        assert!(s
            .rows
            .iter()
            .filter(|r| r.fingerprint == "invitation")
            .all(|r| f.removed().ids().contains(&r.device_id)));
        assert!(s.grants.is_empty());
        drop(s);
        f.cleanup(true);
        assert_eq!(f.state().rows.len(), 1);
        assert_eq!(f.state().rows[0].device_id, PHONE);
    }
}

#[test]
fn losing_the_answer_fences_removal_even_after_restart_and_a_late_move() {
    let f = Fake::new();
    f.wrong_key();
    f.state().no_answer = true;
    f.turn(&Work::default());
    let first = f.removed().waiting(PHONE)[0].clone();
    assert!(f.state().reads >= 2);
    assert!(f.removed().ids().is_empty());
    assert!(f.inviting(PHONE));
    let restarted = Work::default();
    f.turn(&restarted);
    assert_eq!(f.removed().waiting(PHONE).len(), 2);
    assert!(f.removed().ids().is_empty() && f.state().removals.is_empty());
    f.late(&first);
    f.state().no_answer = false;
    f.turn(&restarted);
    let s = f.state();
    assert_eq!(s.attempts.len(), 3);
    assert_ne!(s.attempts[0], s.attempts[1]);
    assert!(s.removals.contains(&first));
    assert_eq!(s.removals.len(), 2);
    assert!(!s.removals.contains(s.attempts[2].as_ref().unwrap()));
}

#[test]
fn a_phone_removed_before_the_next_try_leaves_no_displaced_key_behind() {
    for moved in [true, false] {
        let f = Fake::new();
        f.wrong_key();
        f.state().no_answer = true;
        f.turn(&Work::default());
        let aside = f.removed().waiting(PHONE)[0].clone();
        if moved {
            f.late(&aside);
        }
        // The person removes the phone, which takes the row under its own ID.
        {
            let mut s = f.state();
            s.phones.clear();
            s.rows.retain(|r| r.device_id != PHONE);
            assert_eq!(s.rows.len(), usize::from(moved));
        }
        f.turn(&Work::default());
        assert!(f.removed().waiting(PHONE).is_empty());
        assert_eq!(f.removed().ids(), std::slice::from_ref(&aside));
        assert_eq!(f.state().removals, [aside]);
        f.cleanup(true);
        assert!(f.state().rows.is_empty() && f.removed().ids().is_empty());
    }
}

#[test]
fn only_explicit_redemption_can_displace_a_key_or_use_a_choice() {
    for source in [
        json!({"source":"later"}),
        json!({}),
        json!({"source":"future"}),
        json!({"source":42}),
    ] {
        for conflict in [false, true] {
            let f = Fake::new();
            let work = Work::default();
            f.state().phones[0].servers =
                serde_json::from_value::<ServerKeyFacts>(source.clone()).unwrap();
            if conflict {
                f.wrong_key()
            }
            f.code(&work);
            f.turn(&work);
            let s = f.state();
            assert_eq!(s.attempts, [None]);
            assert!(s.grants.is_empty() && s.removals.is_empty());
            assert_eq!(work.conflict(PHONE), conflict);
            if conflict {
                assert_eq!(s.rows[0].fingerprint, "invitation");
                assert!(s.published.is_empty())
            }
        }
    }
}

#[test]
fn changed_destinations_expiration_and_withdrawal_are_final() {
    for cancel in ["changed", "expired", "withdrawn", "replaced"] {
        let f = Fake::new();
        let work = Work::default();
        f.code(&work);
        match cancel {
            "changed" => f.state().changed = true,
            "expired" => {
                work.reserve(&f, PHONE, &["build".into()], Instant::now());
            }
            "withdrawn" => work.cancel(Some(PHONE)),
            _ => {
                work.reserve(&f, "next", &[], Instant::now() + Duration::from_secs(1));
            }
        }
        f.turn(&work);
        f.turn(&work);
        let s = f.state();
        assert_eq!(s.grants.len(), usize::from(cancel == "changed"));
        assert!(s.rows[0].hosts.is_empty());
        assert!(s.published.iter().all(|(_, rows)| rows.is_empty()));
    }
}

#[test]
fn both_pairings_see_the_whole_key_then_the_survivor_is_rebuilt() {
    let f = Fake::new();
    let work = Work::default();
    f.code(&work);
    f.turn(&work);
    f.state()
        .phones
        .push(phone("second", json!({"source":"redemption"})));
    f.turn(&work);
    {
        let mut s = f.state();
        assert_eq!(
            s.published.iter().find(|(id, _)| id == "second").unwrap().1,
            [server("build", true)]
        );
        s.rows.retain(|r| r.device_id != "phone");
        s.phones.remove(0);
    }
    f.turn(&work);
    assert_eq!(
        f.state().published.last().unwrap(),
        &("second".into(), vec![])
    );
}

#[test]
fn off_then_on_publishes_both_changes() {
    let f = Fake::new();
    let work = Work::default();
    f.code(&work);
    f.turn(&work);
    let switch = || {
        Turn {
            hub: &f,
            hmux: &f,
            work: &work,
            codes: &f.codes(),
            removed: &f.removed(),
        }
        .refresh(PHONE)
        .unwrap()
    };
    f.state().rows[0].hosts.clear();
    switch();
    f.state().rows[0].hosts = pairing(PHONE, "phone-key", &["build"]).hosts;
    switch();
    let s = f.state();
    let lists = s
        .published
        .iter()
        .map(|(_, hosts)| hosts.len())
        .collect::<Vec<_>>();
    assert_eq!(lists, [1, 0, 1]);
}

#[test]
fn an_incomplete_invitation_bad_row_or_failed_read_never_replaces_a_list() {
    let f = Fake::new();
    let work = Work::default();
    f.state().phones[0].server_key = None;
    f.state().rows.push(pairing(PHONE, "other", &["build"]));
    f.state().invitations.push(PHONE.into());
    f.turn(&work);
    assert!(f.state().published.is_empty());
    f.state().invitations.clear();
    // A recovery read can see the write-ahead row before installation ends.
    f.state().rows[0].hosts[0].host = server("build", false);
    f.state().rows[0].hosts[0].pending = true;
    f.state().recovering_after_look = true;
    f.turn(&work);
    assert!(f.state().published.is_empty());
    f.state().recovering_after_look = false;
    f.state().invitations.clear();
    f.state().rows[0].hosts[0].host = server("build", true);
    f.state().rows[0].hosts[0].pending = false;
    f.turn(&work);
    assert_eq!(f.state().published[0].1, [server("build", true)]);
    f.state().incomplete = true;
    f.state().rows[0].hosts.clear();
    f.turn(&work);
    f.state().incomplete = false;
    let mut row = pairing("x", "other", &["broken"]).hosts.remove(0);
    row.host.port = 0;
    f.state().rows[0].hosts.push(row);
    f.turn(&work);
    f.state().rows[0].hosts = (0..129)
        .map(|i| pairing("x", "y", &[&i.to_string()]).hosts.remove(0))
        .collect();
    f.turn(&work);
    assert_eq!(f.state().published.len(), 1);
}

/// Two pairings of one phone. The older one has a server whose installation was
/// never confirmed.
fn with_an_unfinished_older_pairing() -> Fake {
    let f = Fake::new();
    let mut older = pairing("older", "phone-key", &["build", "waiting"]);
    older.hosts[1].host = server("waiting", false);
    older.hosts[1].failed = true;
    older.hosts[1].pending = true;
    f.state().rows = vec![older, pairing(PHONE, "phone-key", &["down"])];
    f.state().phones[0].server_key = None;
    f
}

#[test]
fn an_unfinished_row_of_an_older_pairing_does_not_hold_back_the_list() {
    let f = with_an_unfinished_older_pairing();
    f.turn(&Work::default());
    assert_eq!(f.state().published.len(), 1);
    let sent = [server("build", true), server("down", true)];
    assert_eq!(f.state().published[0].1, sent);
}

#[test]
fn an_unfinished_row_holds_back_the_list_while_its_own_invitation_may_answer() {
    // `inviting` is one answer for an invitation that runs and one that is being
    // recovered.
    let f = with_an_unfinished_older_pairing();
    let work = Work::default();
    f.state().invitations.push("older".into());
    f.turn(&work);
    assert!(f.state().published.is_empty());
    f.state().invitations.clear();
    f.turn(&work);
    assert_eq!(f.state().published.len(), 1);
}

#[test]
fn an_invitation_that_ends_after_the_look_is_read_again() {
    let f = with_an_unfinished_older_pairing();
    let work = Work::default();
    f.state().receipt = true;
    f.turn(&work);
    assert!(f.state().published.is_empty());
    f.turn(&work);
    let sent = ["build", "down", "waiting"].map(|id| server(id, true));
    assert_eq!(f.state().published[0].1, sent);
}

/// A grant from a code runs in this turn, and not through the switch in
/// Settings. A removal that is under way has to know of it as well.
#[test]
fn a_server_granted_with_a_code_is_noted_for_a_removal_before_it_is_sent() {
    for (host, noted) in [("build", json!(true)), ("down", json!(null))] {
        let f = Fake::new();
        let work = Work::default();
        f.removed().begin(RemovedPhone::code("gone"));
        assert!(work.reserve(
            &f,
            PHONE,
            &[host.into()],
            Instant::now() + Duration::from_secs(300)
        ));
        f.turn(&work);
        assert_eq!(f.state().grants, [host]);
        let phone = serde_json::to_value(f.removed().get("gone")).unwrap();
        // Nothing was sent to `down`.
        assert_eq!(phone["later"][0]["certain"], noted);
        if host == "build" {
            assert_eq!(phone["later"][0]["deviceId"], PHONE);
        }
    }
}

#[test]
fn a_finished_failure_is_listed_and_a_pending_server_is_not() {
    let f = Fake::new();
    let work = Work::default();
    assert!(work.reserve(
        &f,
        PHONE,
        &["build".into(), "down".into()],
        Instant::now() + Duration::from_secs(5)
    ));
    f.turn(&work);
    let s = f.state();
    let last = &s.published.last().unwrap().1;
    assert!(last.contains(&server("build", true)) && last.contains(&server("down", false)));
    assert!(s
        .published
        .iter()
        .all(|(_, hosts)| hosts.iter().all(|h| h.id != "build" || h.installed)));
    drop(s);
    let mut row = pairing("x", "other", &["waiting"]).hosts.remove(0);
    row.pending = true;
    row.failed = true;
    row.host = server("waiting", false);
    f.state().rows[0].hosts.push(row);
    f.turn(&work);
    assert!(!f
        .state()
        .published
        .last()
        .unwrap()
        .1
        .iter()
        .any(|h| h.id == "waiting"));
}

#[test]
fn a_removed_phone_rejects_late_record_and_grant_results() {
    for at in ["record", "grant"] {
        let f = Fake::new();
        let work = Work::default();
        f.code(&work);
        f.state().remove_at = Some(at);
        f.turn(&work);
        let s = f.state();
        assert_eq!(s.grants.len(), usize::from(at == "grant"));
        assert!(s.published.is_empty());
    }
}

#[test]
fn a_late_empty_row_is_cleaned_up_but_a_terminal_pairing_is_left_alone() {
    let f = Fake::new();
    f.state().phones.clear();
    f.codes().recording(PHONE, true).unwrap();
    // The late process may still be queued when the first restart reads.
    f.turn(&Work::default());
    assert!(f.state().removals.is_empty());
    f.state().rows = vec![
        pairing(PHONE, "phone-key", &[]),
        pairing("terminal", "other", &[]),
    ];
    f.turn(&Work::default());
    assert_eq!(f.state().removals, [PHONE]);
    assert_eq!(f.removed().ids(), [PHONE]);
}

#[test]
fn asking_requires_a_redeemed_capable_phone_and_a_complete_negative_answer() {
    for why in [
        "eligible",
        "legacy",
        "old",
        "waiting",
        "record",
        "unreadable",
    ] {
        let f = Fake::new();
        {
            let mut s = f.state();
            let p = &mut s.phones[0];
            p.server_key = None;
            p.servers = ServerKeyFacts {
                sends_server_key: (why != "old").then_some(true),
                ..Default::default()
            };
            if why == "legacy" {
                p.redeemed = None
            }
            if why == "waiting" {
                s.invitations.push(PHONE.into())
            }
            if why == "record" {
                s.rows.push(pairing(PHONE, "invitation", &[]))
            }
            s.incomplete = why == "unreadable";
        }
        f.turn(&Work::default());
        assert_eq!(!f.state().asks.is_empty(), why == "eligible", "{why}");
    }
}

#[test]
fn one_incomplete_invitation_does_not_consume_another_phones_code() {
    let f = Fake::new();
    let work = Work::default();
    let mut other = phone("other", json!({}));
    other.server_key = None;
    f.state().phones.insert(0, other);
    let mut pending = pairing("other", "other-key", &["down"]);
    pending.hosts[0].host = server("down", false);
    pending.hosts[0].pending = true;
    f.state().rows.push(pending);
    f.state().invitations.push("other".into());
    f.code(&work);
    f.turn(&work);
    let s = f.state();
    assert_eq!(s.grants, ["build"]);
    assert_eq!(s.published, [(PHONE.into(), vec![server("build", true)])]);
}

#[test]
fn a_failed_record_does_not_block_the_next_phone() {
    let f = Fake::new();
    let work = Work::default();
    f.state().no_answer = true;
    f.state()
        .phones
        .push(phone("second", json!({"source":"redemption"})));
    assert!(work.reserve(
        &f,
        "second",
        &["build".into()],
        Instant::now() + Duration::from_secs(300)
    ));

    assert!(work
        .run(&f, &f, &f.codes(), &f.removed(), Instant::now)
        .is_err());
    let s = f.state();
    assert_eq!(s.attempts.len(), 2);
    assert_eq!(s.rows.len(), 1);
    assert_eq!(s.rows[0].device_id, "second");
    assert_eq!(
        s.published,
        [("second".into(), vec![server("build", true)])]
    );
}

#[test]
fn repeated_looks_after_a_failed_record_keep_just_one_waiting_id() {
    let f = Fake::new();
    let work = Work::default();
    f.code(&work);
    f.state().no_answer = true;
    let start = Instant::now();
    let look = |millis| {
        let now = start + Duration::from_millis(millis);
        assert!(work.run(&f, &f, &f.codes(), &f.removed(), || now).is_err());
    };
    for i in 0..12 {
        work.look_again();
        look(i * 80);
    }
    assert_eq!(f.removed().waiting(PHONE).len(), 1);
    assert_eq!(f.state().attempts.len(), 1);
    for (i, at) in [1_000, 6_000, 21_000, 81_000, 381_000, 681_000]
        .into_iter()
        .enumerate()
    {
        look(at - 1);
        assert_eq!(f.state().attempts.len(), i + 1);
        look(at);
        assert_eq!(f.state().attempts.len(), i + 2);
    }

    work.changed();
    look(681_001);
    assert_eq!(f.state().attempts.len(), 8);

    let ids = f
        .removed()
        .waiting(PHONE)
        .into_iter()
        .collect::<HashSet<_>>();
    assert_eq!(ids.len(), 8);
}

#[test]
fn a_new_key_ends_the_wait_after_a_failed_ask() {
    let f = Fake::new();
    let work = Work::default();
    let now = Instant::now();
    {
        let mut state = f.state();
        state.fail_at = Some("ask");
        state.phones[0].server_key = None;
        state.phones[0].servers = ServerKeyFacts {
            sends_server_key: Some(true),
            ..Default::default()
        };
    }
    let look = || work.run(&f, &f, &f.codes(), &f.removed(), || now);
    assert!(look().is_err());
    f.state().phones[0] = phone(PHONE, json!({"source":"later"}));
    assert!(look().is_ok());
    assert_eq!(f.state().attempts, [None]);
}

#[test]
fn a_lasting_failure_is_reported_once_until_recovery() {
    let mut watch = Watch::default();
    assert!(watch.report(Err(())));
    assert!(!watch.report(Err(())));
    assert!(!watch.report(Ok(())));
    assert!(watch.report(Err(())));
}

#[test]
fn older_access_reports_are_silent_but_bad_digests_are_errors() {
    for inventory in [
        json!({}),
        json!({"inventory":[{"id":"a","name":"one","host":"host","port":22,"user":"test"}]}),
    ] {
        let report: InventoryReport = serde_json::from_value(inventory).unwrap();
        assert!(report.supported().unwrap().is_none());
    }
    let report: InventoryReport = serde_json::from_value(json!({"inventory":[
        {"id":"a","name":"one","host":"host","port":22,"user":"test","destinationSha256":"bad"}
    ]}))
    .unwrap();
    assert!(report.supported().is_err());
}

#[test]
fn a_failed_ask_grant_reread_or_publish_leaves_other_phones_a_turn() {
    for failure in ["ask", "grant", "list", "publish"] {
        let f = Fake::new();
        let work = Work::default();
        if failure == "grant" {
            f.code(&work);
        }
        {
            let mut s = f.state();
            s.fail_at = Some(failure);
            if failure == "ask" {
                s.phones[0].server_key = None;
                s.phones[0].servers = ServerKeyFacts {
                    sends_server_key: Some(true),
                    ..Default::default()
                };
            }
            s.phones.push(phone("second", json!({"source":"later"})));
        }

        assert!(
            work.run(&f, &f, &f.codes(), &f.removed(), Instant::now)
                .is_err(),
            "{failure}"
        );
        let s = f.state();
        assert!(s.rows.iter().any(|r| r.device_id == "second"), "{failure}");
        assert!(
            s.published.iter().any(|(id, _)| id == "second"),
            "{failure}"
        );
    }
}

#[test]
fn switches_only_guard_grants_and_undo_one_overtaken_by_removal() {
    let f = Fake::new();
    let work = Work::default();
    let removed = f.removed();
    let switch = |id: &str, on| {
        work.switch(
            id,
            on,
            &removed,
            || f.phones(),
            |enabled| {
                Ok(if enabled {
                    AccessOutcome::Added
                } else {
                    AccessOutcome::Removed
                })
            },
        )
        .unwrap()
    };
    for id in ["host", "terminal"] {
        assert!(matches!(switch(id, false), AccessOutcome::Removed));
        assert!(matches!(switch(id, true), AccessOutcome::Added));
    }
    assert!(matches!(switch(PHONE, true), AccessOutcome::KeyPending));
    f.turn(&work);
    assert!(matches!(switch(PHONE, true), AccessOutcome::Added));
    f.state().phones[0].servers.refused = true;
    assert!(matches!(switch(PHONE, true), AccessOutcome::KeyConflict));
    assert!(matches!(switch(PHONE, false), AccessOutcome::Removed));
    f.state().phones[0].servers.refused = false;
    work.results().conflicts.insert(PHONE.into());
    assert!(matches!(switch(PHONE, true), AccessOutcome::KeyConflict));
    work.results().conflicts.clear();
    f.state().phones[0].server_key = None; // Recorded by invitation.
    assert!(matches!(switch(PHONE, true), AccessOutcome::Added));

    assert!(work
        .switch(
            "unknown",
            true,
            &removed,
            || Err(()),
            |_| panic!("must not grant")
        )
        .is_err());
    assert!(matches!(
        work.switch(
            "unknown",
            false,
            &removed,
            || panic!("must not read"),
            |_| Ok(AccessOutcome::Removed)
        ),
        Ok(AccessOutcome::Removed)
    ));

    let mut installed = false;
    let result = work.switch(
        PHONE,
        true,
        &removed,
        || f.phones(),
        |on| {
            installed = on;
            if on {
                removed.begin(RemovedPhone::code(PHONE));
            }
            Ok(if on {
                AccessOutcome::Added
            } else {
                AccessOutcome::Removed
            })
        },
    );
    assert!(matches!(result, Ok(AccessOutcome::Removing)));
    assert!(!installed);
    assert!(matches!(switch(PHONE, true), AccessOutcome::Removing));
    assert!(matches!(switch(PHONE, false), AccessOutcome::Removed));
    assert!(matches!(
        work.switch(
            PHONE,
            false,
            &removed,
            || Err(()),
            |on| {
                assert!(!on);
                Ok(AccessOutcome::Removed)
            }
        ),
        Ok(AccessOutcome::Removed)
    ));
}

#[test]
fn a_refused_on_brings_the_waiting_record_forward() {
    let f = Fake::new();
    let work = Work::default();
    f.state().no_answer = true;
    f.turn(&work);
    f.state().no_answer = false;
    let now = Instant::now();
    let look = || work.run(&f, &f, &f.codes(), &f.removed(), || now);
    assert!(look().is_err());
    assert_eq!(f.state().attempts.len(), 1);
    let removed = f.removed();
    let on = || {
        work.switch(
            PHONE,
            true,
            &removed,
            || f.phones(),
            |_| Ok(AccessOutcome::Added),
        )
    };
    let pending = || work.results().key_pending(&f.phones().unwrap()[0]);
    assert!(matches!(on(), Ok(AccessOutcome::KeyPending)));
    assert!(pending());
    look().unwrap();
    assert_eq!(f.state().attempts.len(), 2);
    assert!(!pending());
    assert!(matches!(on(), Ok(AccessOutcome::Added)));
}

#[test]
fn removal_also_undoes_a_grant_whose_receipt_was_lost() {
    let f = Fake::new();
    let work = Work::default();
    f.turn(&work);
    let removed = f.removed();
    let mut installed = false;
    let answer = work.switch(
        PHONE,
        true,
        &removed,
        || f.phones(),
        |on| {
            installed = on;
            if on {
                removed.begin(RemovedPhone::code(PHONE));
                Ok(AccessOutcome::Unreachable)
            } else {
                Ok(AccessOutcome::Removed)
            }
        },
    );
    assert!(matches!(answer, Ok(AccessOutcome::Removing)));
    assert!(!installed);
}

#[test]
fn done_after_redemption_or_a_lost_reply_keeps_the_choice_once() {
    use dure_phone_hub::pairing_codes::Withdrawal::*;
    for answer in [Ok(Redeemed), Err(String::new()), Ok(Withdrawn), Ok(Gone)] {
        let f = Fake::new();
        let work = Work::default();
        f.code(&work);
        work.withdrawal(PHONE, &answer);
        f.turn(&work);
        f.turn(&work);
        if matches!(answer, Ok(Redeemed) | Err(_)) {
            assert_eq!(f.state().grants, ["build"]);
        } else {
            assert!(f.state().grants.is_empty());
        }
    }
    let f = Fake::new();
    let work = Work::default();
    f.code(&work);
    f.removed().begin(RemovedPhone::code(PHONE));
    f.turn(&work);
    assert!(work.choice().is_none());
    assert!(f.state().grants.is_empty());
}

#[test]
fn legacy_unpinned_rows_do_not_hide_the_newest_installed_address() {
    for reverse in [false, true] {
        let f = Fake::new();
        let mut first = pairing(PHONE, "phone-key", &["legacy", "build", "other"]);
        first.hosts[0].host.host_key_fingerprint = None;
        let mut latest = pairing("earlier-id", "phone-key", &["build"]);
        latest.paired_at_unix_ms = 2;
        latest.hosts[0].host.host = "new.example.com".into();
        let mut off = pairing("last", "phone-key", &["build"]);
        off.paired_at_unix_ms = 3;
        off.hosts[0].host = server("build", false);
        off.hosts[0].failed = true;
        let mut rows = vec![first, latest.clone(), off];
        if reverse {
            rows.reverse();
        }
        f.state().rows = rows;
        f.turn(&Work::default());
        assert_eq!(
            f.state().published[0].1,
            [latest.hosts[0].host.clone(), server("other", true)]
        );
    }
}

#[test]
fn waiting_does_not_start_hmux_but_a_new_phone_or_change_does() {
    let f = Fake::new();
    let work = Work::default();
    f.state().no_answer = true;
    let start = Instant::now();
    let look = |seconds| {
        let now = start + Duration::from_secs(seconds);
        assert!(work.run(&f, &f, &f.codes(), &f.removed(), || now).is_err());
    };
    for at in [0, 1, 6, 21, 81] {
        look(at);
    }
    let counts = || {
        let s = f.state();
        (s.inventories, s.reads, s.attempts.len())
    };
    let before = counts();
    for at in 82..280 {
        work.look_again();
        look(at);
    }
    assert_eq!(counts(), before);
    f.state()
        .phones
        .push(phone("second", json!({"source":"later"})));
    look(280);
    assert_eq!(f.state().rows[0].device_id, "second");
    assert_eq!(counts().2, before.2 + 1);
    look(281); // The second phone's own list has changed.
    let after = counts();
    for at in 282..380 {
        look(at);
    }
    assert_eq!(counts(), after);
    work.changed();
    look(380);
    assert_eq!(counts().2, after.2 + 1);
}

#[test]
fn twenty_grants_share_eight_slots_without_waiting_for_the_slowest() {
    let f = Fake::new();
    let work = Work::default();
    f.turn(&work);
    let phone = f.phones().unwrap().remove(0);
    let servers = (0..20)
        .map(|i| (format!("batch-{i:02}"), "a".repeat(64)))
        .collect();
    Turn {
        hub: &f,
        hmux: &f,
        work: &work,
        codes: &f.codes(),
        removed: &f.removed(),
    }
    .grant(&phone, servers, &[])
    .unwrap();
    let s = f.state();
    assert_eq!(s.grants.len(), 20);
    assert_eq!(s.grants.iter().collect::<HashSet<_>>().len(), 20);
    assert_eq!(s.peak, 8);
    assert_eq!(s.workers.len(), 8);
}

#[test]
fn an_unreadable_phone_list_leaves_no_switch_busy() {
    let f = Fake::new();
    let work = Work::default();
    f.turn(&work);
    let phone = f.phones().unwrap().remove(0);
    let digest = "a".repeat(64);
    f.state().unread = true;
    let turn = Turn {
        hub: &f,
        hmux: &f,
        work: &work,
        codes: &f.codes(),
        removed: &f.removed(),
    };
    let servers = BTreeMap::from([("build".into(), digest.clone())]);
    assert!(turn.grant(&phone, servers, &[]).is_err());
    assert!(f.state().grants.is_empty());
    let status = serde_json::to_value(work.grant_status(PHONE, "build", &digest)).unwrap();
    assert_eq!(status, "notSent");
}

#[test]
fn timestamp_ties_follow_the_original_pairing_even_after_a_move() {
    let mut first = pairing(PHONE, "phone-key", &["build"]);
    first.hosts[0].host.host = "first.example.com".into();
    let moved: Pairing = serde_json::from_value(json!({
        "device_id":"aside_1", "fingerprint":"phone-key", "paired_at_unix_ms":1,
        "authorized_keys_entry":"entry hmux-pairing:z",
        "hosts":[{"this_laptop":false,"pending":false,"failed":false,
            "id":"build","name":"build","host":"second.example.com","port":22,"user":"user",
            "installed":true,"host_key_fingerprint":format!("SHA256:{}", "A".repeat(43))}]
    }))
    .unwrap();
    let f = Fake::new();
    f.state().rows = vec![moved, first];
    f.turn(&Work::default());
    assert_eq!(f.state().published[0].1[0].host, "second.example.com");
}

#[test]
fn settings_sees_a_grant_while_ssh_waits_and_clears_it_on_success() {
    let f = Fake::new();
    let work = Work::default();
    f.turn(&work);
    let phone = f.phones().unwrap().remove(0);
    let digest = "a".repeat(64);
    let status = || serde_json::to_value(work.grant_status(PHONE, "paused", &digest)).unwrap();
    let during = std::thread::scope(|scope| {
        scope.spawn(|| {
            Turn {
                hub: &f,
                hmux: &f,
                work: &work,
                codes: &f.codes(),
                removed: &f.removed(),
            }
            .grant(
                &phone,
                BTreeMap::from([("paused".into(), digest.clone())]),
                &[],
            )
            .unwrap();
        });
        let mut state = f.state();
        while state.grants.is_empty() {
            state = f.progress.wait(state).unwrap();
        }
        let during = status();
        state.release = true;
        f.progress.notify_all();
        during
    });
    assert_eq!(during, "adding");
    assert!(status().is_null());
}

#[test]
fn a_failed_grant_reaches_only_its_own_switch_and_destination() {
    let f = Fake::new();
    let work = Work::default();
    assert!(work.reserve(
        &f,
        PHONE,
        &["build".into(), "down".into()],
        Instant::now() + Duration::from_secs(300)
    ));
    f.turn(&work);
    let status =
        |phone, host, digest| serde_json::to_value(work.grant_status(phone, host, digest)).unwrap();
    let digest = "a".repeat(64);
    assert_eq!(status(PHONE, "down", &digest), "notSent");
    assert!(status(PHONE, "build", &digest).is_null());
    assert!(status("other", "down", &digest).is_null());
    assert!(status(PHONE, "down", &"b".repeat(64)).is_null());
}

#[test]
fn the_device_list_for_settings_omits_even_the_public_key_and_direct_hosts() {
    let f = Fake::new();
    let mut phones = f.phones().unwrap();
    phones[0].direct_hosts = Some(vec![server("build", true)]);
    let listed = super::super::phone_answers::DrawnPhones::new(f.home.path()).listed(phones);
    let value = serde_json::to_value(listed).unwrap();
    assert_eq!(value[0]["servers"]["source"], "redemption");
    assert!(value[0].get("server_key").is_none());
    assert!(value[0].get("direct_hosts").is_none());
    let text = value.to_string();
    assert!(!text.contains(KEY) && !text.contains("example.invalid") && !text.contains("SHA256:"));
}
