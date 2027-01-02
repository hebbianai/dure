//! Removing a phone: at a hub with its own device list, which a phone reaches
//! through a relay and over TLS, with scripted servers.

use super::super::backend_hub::script::{status, ScriptedBackend};
use super::super::backend_hub::{BackendHub, BackendHubError, PhoneHubRequests};
use super::super::host_hub::HostHub;
use super::super::phones::PhoneHost;
use super::super::removed_keys::{Taken, Whose};
use super::*;
use dure_hub_protocol::catalog::{HubCatalog, HUB_CATALOG_VERSION};
use dure_hub_protocol::hello::{self, HubRequest};
use dure_phone_hub::devices::DeviceRegistry;
use dure_phone_hub::identity::{self, DeviceToken};
use dure_phone_hub::listener::server_config;
use dure_phone_hub::relay_dial::{self, RelayLink};
use dure_phone_hub::server::CatalogSource;
use dure_phone_hub::test_phone;
use serde_json::{json, Value};
use std::io::Write as _;
use std::sync::Arc;

struct NoSessions;

impl CatalogSource for NoSessions {
    fn catalog(&self) -> HubCatalog {
        HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            chat_sessions: Vec::new(),
            changes: None,
            hub_catalog_version: HUB_CATALOG_VERSION,
            now_unix_ms: None,
            layout: None,
            push_registration: None,
            sessions: Vec::new(),
            unreachable: Vec::new(),
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
        }
    }
}

/// A hub registered at a relay on loopback.
struct RelayedHub {
    link: Arc<RelayLink>,
    relay: dure_relay::OnLoopback,
    server_id: String,
    registry: Arc<DeviceRegistry>,
    fingerprint: String,
    home: tempfile::TempDir,
}

impl RelayedHub {
    fn start() -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let home = tempfile::tempdir().unwrap();
        let certificate = Arc::new(identity::load_or_create_certificate(home.path()).unwrap());
        let server_id = identity::load_or_create_server_id(home.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(home.path()));
        let relay = dure_relay::OnLoopback::serve(dure_relay::Relay::new()).unwrap();
        let link = Arc::new(RelayLink::default());
        relay_dial::start(
            &link,
            relay.endpoint().to_string(),
            server_id.clone(),
            Arc::clone(&certificate),
            server_config(&certificate).unwrap(),
            Arc::clone(&registry),
            Arc::new(NoSessions),
        );
        test_phone::wait_registered(&link);
        Self {
            link,
            relay,
            server_id,
            registry,
            fingerprint: certificate.fingerprint(),
            home,
        }
    }

    fn pair(&self, label: &str) -> DeviceToken {
        self.registry.register(label.into()).unwrap()
    }

    /// Whether the hub lets in whoever holds `phone`'s token.
    fn lets_in(&self, phone: &DeviceToken) -> bool {
        let transport = test_phone::through_relay(self.relay.endpoint(), &self.server_id).unwrap();
        let mut tls = test_phone::pinned(transport, &self.fingerprint);
        let greeting = hello::encode_phone_hello_for(&phone.token, HubRequest::Catalog).unwrap();
        tls.write_all(&greeting).and_then(|()| tls.flush()).unwrap();
        hello::read_ack(&mut tls).is_ok_and(|ack| ack.device_id == phone.device_id)
    }

    /// Removes the phone as a hub does: its token first, then its connections.
    async fn cut(&self, device_id: &str) -> Result<Cut, String> {
        self.registry.revoke(device_id).unwrap();
        self.link.disconnect_device(device_id);
        Ok(if self.registry.is_saved() {
            Cut::Saved
        } else {
            Cut::Unsaved
        })
    }

    /// Keeps the hub from writing its list, or lets it again.
    fn can_write(&self, can: bool) {
        let lock = self.home.path().join("hub-devices.lock");
        if can {
            std::fs::remove_dir(&lock).unwrap();
        } else {
            std::fs::remove_file(&lock).unwrap();
            std::fs::create_dir(&lock).unwrap();
        }
    }
}

impl Drop for RelayedHub {
    fn drop(&mut self) {
        self.link.stop();
        // A test that failed fails rather than wait for what it left serving.
        if !std::thread::panicking() {
            self.link.join();
        }
    }
}

/// The phone's keys on servers, and what was asked for them.
#[derive(Default)]
pub(crate) struct Keys {
    /// Records that are kept as Hmux keeps them. Without them each question is
    /// only noted.
    pub(crate) hmux: Option<super::super::removed_keys::tests::Hmux>,
    /// The pairings Hmux lists for the phone, each with when it was made.
    pairings: Vec<(&'static str, u64)>,
    listing: Option<Value>,
    /// Why Hmux can't list them.
    unlisted: Option<&'static str>,
    /// This computer has no SSH invitation, as on Windows.
    relay_only: bool,
    recording: bool,
    /// What each question is answered, the last first. All went where it is
    /// empty.
    left: Mutex<Vec<Result<Vec<PairingRevokeFailure>, String>>>,
    asked: Mutex<Vec<String>>,
}

impl Keys {
    /// On servers of which `left` don't answer the first question.
    fn held_by(left: &[&str]) -> Self {
        let left = left.iter().map(|name| PairingRevokeFailure {
            name: name.to_string(),
            failure: "No route to host".into(),
            connection_only: false,
        });
        Self {
            left: Mutex::new(vec![Ok(left.collect())]),
            ..Self::default()
        }
    }

    fn answer(&self, asked: String) -> Result<Taken, String> {
        self.asked.lock().unwrap().push(asked);
        let left = self.left.lock().unwrap().pop().unwrap_or(Ok(Vec::new()));
        left.map(|left| Taken { left, again: false })
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

impl SshInvites for &Keys {
    fn recording(&self) -> bool {
        self.recording
    }
    fn relay_only(&self) -> bool {
        self.relay_only
    }
    async fn start(&self, _: &str, _: &str, _: Vec<String>) -> Result<String, String> {
        unimplemented!("a removal starts no invite")
    }
    async fn pairings(&self, device: &str, removed_at_ms: u64) -> Result<Vec<String>, String> {
        if let Some(hmux) = &self.hmux {
            return hmux.pairings(device, removed_at_ms);
        }
        if let Some(listing) = &self.listing {
            return crate::mobile_pairing::phone_pairings_from(
                &listing.to_string(),
                device,
                removed_at_ms,
            );
        }
        if let Some(why) = self.unlisted {
            return Err(why.into());
        }
        let then = self.pairings.iter().filter(|(_, at)| *at <= removed_at_ms);
        Ok(then.map(|(id, _)| id.to_string()).collect())
    }
    async fn revoke(&self, phone: &RemovedPhone, forget: bool) -> Result<Taken, String> {
        if let Some(hmux) = &self.hmux {
            return hmux.take(&phone.device_id, Whose::Others, forget);
        }
        let pairings = phone.pairings.clone().unwrap_or_default();
        if pairings.is_empty() {
            return Ok(Taken::default());
        }
        self.answer(format!("{} forget={forget}", pairings.join(" ")))
    }
    async fn take_back(&self, device_id: &str, forget: bool) -> Result<Taken, String> {
        if let Some(hmux) = &self.hmux {
            return hmux.take(device_id, Whose::Own, forget);
        }
        self.answer(format!("invite {device_id} forget={forget}"))
    }
    fn open_code(&self, _: &str, _: bool) -> Result<(), String> {
        unimplemented!("a removal draws no code")
    }
    fn invite_started(&self, _: &str) -> Result<(), String> {
        unimplemented!("a removal draws no code")
    }
    fn close_code(&self, device_id: &str) -> Result<(), String> {
        self.asked
            .lock()
            .unwrap()
            .push(format!("close {device_id}"));
        Ok(())
    }
    fn giving_up(&self, _: &str) {
        unimplemented!("this is what follows")
    }
    fn gave_up(&self, _: &str, _: Option<Cut>) {
        unimplemented!("this is what follows")
    }
}

/// What a removal reaches: the keys, and a server with a hub of its own.
pub(crate) struct Servers<'a> {
    keys: &'a Keys,
    build_box: ScriptedBackend,
    /// Whether Dure still has that server's backend.
    known: bool,
}

impl<'a> Servers<'a> {
    pub(crate) fn with(keys: &'a Keys) -> Self {
        Self::and(keys, ScriptedBackend::default())
    }

    fn and(keys: &'a Keys, build_box: ScriptedBackend) -> Self {
        Self {
            keys,
            build_box,
            known: true,
        }
    }
}

impl Hubs for Servers<'_> {
    fn backend(&self) -> Result<impl PhoneHost + '_, String> {
        Ok(BackendHub::new(&self.build_box, "stable".to_string()))
    }
    fn host(&self, _: &str) -> HostHub<impl PhoneHubRequests + '_> {
        HostHub::through(&self.build_box)
    }
    fn knows_host(&self, _: &str) -> bool {
        self.known
    }
    fn invites(&self) -> impl SshInvites + '_ {
        self.keys
    }
}

fn in_home(home: &tempfile::TempDir) -> Result<PathBuf, String> {
    Ok(home.path().to_path_buf())
}

fn off() -> Result<Value, BackendHubError> {
    Err(BackendHubError::failed(
        "backend_transport_ssh_failed",
        "No route",
    ))
}

/// The server "Build box". Something says that it holds the phone, or nothing.
fn build_box(holds: bool) -> AskedServer {
    let server = json!({ "profileId": "build", "name": "Build box", "holds": holds });
    serde_json::from_value(server).unwrap()
}

fn this_computer() -> String {
    format!("SHA256:{}", "A".repeat(43))
}

pub(crate) async fn certificate() -> Result<Option<String>, String> {
    Ok(Some(this_computer()))
}

pub(crate) async fn cut() -> Result<Cut, String> {
    Ok(Cut::Saved)
}

async fn no_answer() -> Result<Cut, String> {
    Err("The hub did not answer".to_string())
}

/// Whether Dure has the backend a removal names: it has.
pub(crate) fn known(_: &str) -> bool {
    true
}

/// `phone-1`, on the list as "Lost".
fn lost(servers: Vec<AskedServer>) -> RemovedPhone {
    RemovedPhone::new("phone-1", Some("Lost".into()), servers)
}

/// The names the one removal is listed with.
fn named(removed: &RemovedPhones<'_>) -> Vec<String> {
    let listed = removed.listed(known);
    assert_eq!(listed.len(), 1, "{listed:?}");
    let left = listed[0].left.iter();
    left.map(|server| server.name.clone()).collect()
}

/// A phone removed here gets in no more, whatever its servers say. They are
/// named until they gave it up.
#[tokio::test(flavor = "multi_thread")]
async fn a_removed_phone_is_let_in_no_more_while_a_server_can_t_be_reached() {
    let hub = RelayedHub::start();
    let (lost, kept) = (hub.pair("Lost"), hub.pair("Kept"));
    assert!(hub.lets_in(&lost) && hub.lets_in(&kept));
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    let keys = Keys::held_by(&["Key box"]);
    let script = ScriptedBackend::default().then("phone_hub.status", off());
    let servers = Servers::and(&keys, script);
    let id = &lost.device_id;

    let phone = RemovedPhone::new(id, Some("Lost".into()), vec![build_box(true)]);
    let answer = remove(&removed, phone, hub.cut(id)).await;
    assert_eq!(answer, Ok(()));
    assert!(!hub.lets_in(&lost), "it is let in");
    assert!(hub.lets_in(&kept));
    assert!(keys.asked().is_empty(), "no server was waited for");
    assert!(named(&removed).is_empty() && removed.listed(known)[0].cut);

    let tried = attempt(
        &servers,
        &removed,
        id,
        Asks::TheApp,
        hub.cut(id),
        certificate(),
    )
    .await;
    assert_eq!(tried, Tried::Later);
    assert_eq!(named(&removed), ["Build box", "Key box"]);
    assert!(!hub.lets_in(&lost) && hub.lets_in(&kept));

    // Both servers are back.
    let gave_up = ScriptedBackend::default().then("phone_hub.status", {
        let mut off = status(json!({ "running": false, "registered": false }));
        off["home"] = json!("absent");
        Ok(off)
    });
    let servers = Servers::and(&keys, gave_up);
    let tried = attempt(
        &servers,
        &removed,
        id,
        Asks::TheApp,
        hub.cut(id),
        certificate(),
    )
    .await;
    assert_eq!(tried, Tried::Done);
    assert_eq!(removed.ids(), Vec::<String>::new());
}

/// What is left to do is on the disk when the phone is cut off, so nothing that
/// ends the app then loses it.
#[tokio::test]
async fn the_rest_is_written_down_before_the_cut() {
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    let phone = lost(vec![build_box(true)]);
    let cut = async {
        let next = Unwritten::default();
        let written = RemovedPhones::new(in_home(&home), &next);
        assert_eq!(written.get("phone-1"), Some(phone.clone()));
        Ok(Cut::Saved)
    };
    assert_eq!(remove(&removed, phone.clone(), cut).await, Ok(()));
}

/// A full disk, or a folder that can't be written to or isn't there: the phone is
/// cut off all the same, its servers are asked and named, and Settings can say
/// that this isn't saved.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_is_cut_off_also_when_the_rest_can_t_be_written_down() {
    let hub = RelayedHub::start();
    let home = tempfile::tempdir().unwrap();
    for folder in [Ok(home.path().join("gone")), Err("No folder".to_string())] {
        let lost = hub.pair("Lost");
        let id = &lost.device_id;
        let unwritten = Unwritten::default();
        let removed = RemovedPhones::new(folder, &unwritten);
        let keys = Keys::held_by(&["Key box"]);
        let script = ScriptedBackend::default().then("phone_hub.status", off());
        let servers = Servers::and(&keys, script);

        let phone = RemovedPhone::new(id, Some("Lost".into()), vec![build_box(true)]);
        assert_eq!(remove(&removed, phone, hub.cut(id)).await, Ok(()));
        assert!(!hub.lets_in(&lost), "it is let in");
        let tried = attempt(
            &servers,
            &removed,
            id,
            Asks::TheApp,
            hub.cut(id),
            certificate(),
        )
        .await;
        assert_eq!(tried, Tried::Soon);
        assert_eq!(named(&removed), ["Build box", "Key box"]);
        assert!(!removed.listed(known)[0].saved);
        removed.drop(id).unwrap();
        assert_eq!(removed.ids(), Vec::<String>::new());
    }
}

/// With nothing left at any server either, it stays listed until it is saved:
/// the hub may not have saved the cut either.
#[tokio::test]
async fn a_removal_is_not_done_before_it_is_saved() {
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(Ok(home.path().join("gone")), &unwritten);
    remove(&removed, lost(vec![]), cut()).await.unwrap();
    let keys = Keys::default();
    let servers = Servers::with(&keys);
    let tried = attempt(
        &servers,
        &removed,
        "phone-1",
        Asks::TheApp,
        cut(),
        certificate(),
    )
    .await;
    assert_eq!(tried, Tried::Soon);
    assert!(named(&removed).is_empty() && !removed.listed(known)[0].saved);

    let cuts = std::cell::Cell::new(0);
    let cut = async {
        cuts.set(cuts.get() + 1);
        Ok(Cut::Saved)
    };
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    let tried = attempt(
        &servers,
        &removed,
        "phone-1",
        Asks::TheApp,
        cut,
        certificate(),
    )
    .await;
    assert_eq!((tried, cuts.get()), (Tried::Done, 1));
    assert_eq!(removed.ids(), Vec::<String>::new());
}

/// The app's record and the hub's list are two files, maybe on two disks. The hub
/// refuses the phone from memory, and the next one would let it in again. So the
/// removal stays open, and can't be stopped, until the hub has saved it. The
/// servers that were asked are not asked again for that, unless the person does.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_is_not_done_before_the_hub_has_saved_it() {
    let hub = RelayedHub::start();
    let lost = hub.pair("Lost");
    let id = &lost.device_id;
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    let keys = Keys::held_by(&["Key box"]);
    let servers = Servers::with(&keys);
    hub.can_write(false);

    let phone = RemovedPhone::new(id, Some("Lost".into()), vec![]);
    assert_eq!(remove(&removed, phone, hub.cut(id)).await, Ok(()));
    assert!(!hub.lets_in(&lost), "it is let in");
    let next = || DeviceRegistry::new(hub.home.path()).load().unwrap().len();
    assert_eq!(next(), 1, "the next hub would let it in");
    let on_record = || {
        let written = std::fs::read_to_string(home.path().join(FILE)).unwrap();
        written.contains(id.as_str())
    };
    for (asks, asked) in [(Asks::TheApp, 1), (Asks::TheApp, 0), (Asks::ThePerson, 1)] {
        let tried = attempt(&servers, &removed, id, asks, hub.cut(id), certificate()).await;
        assert_eq!(tried, Tried::Soon);
        assert_eq!(keys.asked().len(), asked);
        let listed = removed.listed(known);
        assert!(listed[0].cut && !listed[0].saved && on_record());
        assert!(stop(&&keys, &removed, id).await.is_err());
    }

    hub.can_write(true);
    let tried = attempt(
        &servers,
        &removed,
        id,
        Asks::TheApp,
        hub.cut(id),
        certificate(),
    )
    .await;
    assert_eq!(tried, Tried::Done);
    assert!(removed.ids().is_empty() && !on_record());
    assert_eq!(next(), 0);
    assert!(!hub.lets_in(&lost));
}

/// The app stopped after it wrote the removal down and before the cut. The next
/// start cuts first, also if the hub is not ready at once, and asks no server
/// before that.
#[tokio::test(flavor = "multi_thread")]
async fn the_next_start_cuts_first() {
    let hub = RelayedHub::start();
    let lost = hub.pair("Lost");
    let home = tempfile::tempdir().unwrap();
    let id = &lost.device_id;
    RemovedPhones::new(in_home(&home), &Unwritten::default()).begin(RemovedPhone::code(id));

    let unwritten = Unwritten::default();
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    assert_eq!(removed.ids(), std::slice::from_ref(id));
    let keys = Keys::default();
    let servers = Servers::with(&keys);
    let tried = attempt(
        &servers,
        &removed,
        id,
        Asks::TheApp,
        no_answer(),
        certificate(),
    )
    .await;
    assert_eq!(tried, Tried::Soon);
    assert!(keys.asked().is_empty());
    assert!(!removed.listed(known)[0].cut);

    let cut = async {
        assert!(keys.asked().is_empty());
        hub.cut(id).await
    };
    let tried = attempt(&servers, &removed, id, Asks::TheApp, cut, certificate()).await;
    assert_eq!(tried, Tried::Done);
    assert!(!hub.lets_in(&lost));
    assert_eq!(keys.asked(), [format!("invite {id} forget=false")]);
}

/// The hub may have removed the phone all the same. So the rest stays on record,
/// and no row says that the phone is removed before a hub does.
#[tokio::test]
async fn an_answer_that_was_lost_loses_nothing_else() {
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    let answer = remove(&removed, lost(vec![]), no_answer()).await;
    assert!(answer.is_err());
    assert!(!removed.listed(known)[0].cut);
    let keys = Keys::held_by(&["Key box"]);
    let servers = Servers::with(&keys);
    // It is not on the list any more.
    attempt(
        &servers,
        &removed,
        "phone-1",
        Asks::TheApp,
        cut(),
        certificate(),
    )
    .await;
    assert_eq!(named(&removed), ["Key box"]);
    assert!(removed.listed(known)[0].cut);

    // From then on its servers need no hub here.
    let tried = attempt(
        &servers,
        &removed,
        "phone-1",
        Asks::TheApp,
        no_answer(),
        certificate(),
    )
    .await;
    assert_eq!(tried, Tried::Done);
}

/// The servers of another phone may take their time. The cut waits for none.
#[tokio::test]
async fn a_phone_is_cut_off_while_another_one_s_servers_are_asked() {
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    removed.begin(lost(vec![build_box(true)]));
    removed.begin(RemovedPhone::code("phone-2"));
    let keys = Keys::default();
    let servers = Servers::with(&keys);
    let cuts = std::cell::Cell::new(0);
    let slow = attempt(
        &servers,
        &removed,
        "phone-1",
        Asks::TheApp,
        cut(),
        std::future::pending(),
    );
    let second = async {
        cuts.set(1);
        Ok(Cut::Saved)
    };
    let other = attempt(
        &servers,
        &removed,
        "phone-2",
        Asks::TheApp,
        second,
        certificate(),
    );
    let both = async { tokio::join!(slow, other) };
    let waited = tokio::time::timeout(Duration::from_millis(50), both).await;
    assert!(waited.is_err(), "the first one waits for its servers");
    assert_eq!(cuts.get(), 1);
}

/// Pressed twice, as from another window: what is known of it stays.
#[tokio::test]
async fn a_second_removal_of_the_same_phone_changes_nothing() {
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    remove(&removed, lost(vec![build_box(true)]), cut())
        .await
        .unwrap();
    let keys = Keys::held_by(&["Key box"]);
    let script = ScriptedBackend::default().then("phone_hub.status", off());
    let servers = Servers::and(&keys, script);
    attempt(
        &servers,
        &removed,
        "phone-1",
        Asks::TheApp,
        cut(),
        certificate(),
    )
    .await;
    let before = removed.get("phone-1");
    remove(&removed, RemovedPhone::code("phone-1"), cut())
        .await
        .unwrap();
    assert_eq!(removed.get("phone-1"), before);
}

/// The same phone may be paired again before its servers are back. What it got
/// then stays: a try names the pairings there were at the removal, also when the
/// app stopped before it looked for them. A code's goes alone.
#[tokio::test]
async fn a_late_try_leaves_a_phone_that_was_paired_again_alone() {
    let older = ["invite phone-1 forget=false", "older forget=false"];
    for (phone, looked, asked) in [
        (lost(vec![]), true, &older[..]),
        (lost(vec![]), false, &older[..]),
        (RemovedPhone::code("phone-1"), false, &older[..1]),
    ] {
        let home = tempfile::tempdir().unwrap();
        let now = phone.removed_at_ms;
        assert!(now > 0);
        let before = Unwritten::default();
        let removed = RemovedPhones::new(in_home(&home), &before);
        remove(&removed, phone, cut()).await.unwrap();
        if looked {
            let keys = Keys {
                pairings: vec![("older", 1), ("phone-1", 2)],
                ..Keys::held_by(&["Key box"])
            };
            attempt(
                &Servers::with(&keys),
                &removed,
                "phone-1",
                Asks::TheApp,
                cut(),
                certificate(),
            )
            .await;
        }

        // Another start, and the phone is back under another device.
        let unwritten = Unwritten::default();
        let removed = RemovedPhones::new(in_home(&home), &unwritten);
        let keys = Keys {
            pairings: vec![("older", 1), ("phone-1", 2), ("again", now + 1)],
            ..Keys::default()
        };
        let servers = Servers::with(&keys);
        attempt(
            &servers,
            &removed,
            "phone-1",
            Asks::TheApp,
            cut(),
            certificate(),
        )
        .await;
        assert_eq!(keys.asked(), asked);
    }
}

/// Hmux that can't list the pairings leaves the removal open, and nothing goes
/// before they are known: the phone's own record is what tells them. Nor is an
/// error taken for a key that went.
#[tokio::test]
async fn keys_that_can_t_be_looked_for_are_not_taken_for_gone() {
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    remove(&removed, lost(vec![]), cut()).await.unwrap();
    let keys = Keys {
        unlisted: Some("Hmux did not start"),
        ..Keys::default()
    };
    let tried = attempt(
        &Servers::with(&keys),
        &removed,
        "phone-1",
        Asks::TheApp,
        cut(),
        certificate(),
    )
    .await;
    assert_eq!(tried, Tried::Later);
    assert!(keys.asked().is_empty());
    let unsure = |removed: &RemovedPhones<'_>| removed.listed(known)[0].unsure.clone();
    assert_eq!(unsure(&removed).as_deref(), Some("Hmux did not start"));

    let keys = Keys {
        pairings: vec![("older", 1), ("phone-1", 2)],
        ..Keys::default()
    };
    *keys.left.lock().unwrap() = vec![Err("Hmux ended".into())];
    let servers = Servers::with(&keys);
    let tried = attempt(
        &servers,
        &removed,
        "phone-1",
        Asks::TheApp,
        cut(),
        certificate(),
    )
    .await;
    assert_eq!(tried, Tried::Later);
    assert_eq!(keys.asked().len(), 2);
    assert_eq!(unsure(&removed).as_deref(), Some("Hmux ended"));
    let tried = attempt(
        &servers,
        &removed,
        "phone-1",
        Asks::TheApp,
        cut(),
        certificate(),
    )
    .await;
    assert_eq!(tried, Tried::Done);
}

#[tokio::test]
async fn removal_includes_a_terminal_pairing_missing_from_the_hub() {
    let keys = Keys {
        recording: true,
        relay_only: true,
        listing: Some(json!({"devices": [
            {"device_id":"phone-1","fingerprint":"same","paired_at_unix_ms":2},
            {"device_id":"terminal","fingerprint":"same","paired_at_unix_ms":1},
            {"device_id":"another","fingerprint":"different","paired_at_unix_ms":1}
        ]})),
        ..Keys::default()
    };
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    remove(&removed, lost(vec![]), cut()).await.unwrap();
    let tried = attempt(
        &Servers::with(&keys),
        &removed,
        "phone-1",
        Asks::TheApp,
        cut(),
        certificate(),
    )
    .await;

    assert_eq!(tried, Tried::Done);
    assert_eq!(
        keys.asked(),
        ["invite phone-1 forget=false", "terminal forget=false"]
    );
    assert!(removed.ids().is_empty());
}

#[tokio::test]
async fn a_sibling_removal_does_not_get_ahead_of_a_waiting_record() {
    let keys = Keys {
        recording: true,
        pairings: vec![("waiting", 1), ("ready", 1)],
        ..Keys::default()
    };
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    removed.wait_for_record("another", "waiting").unwrap();
    let mut phone = lost(vec![]);
    removed.begin(phone.clone());
    take_keys(&&keys, &removed, &mut phone).await;
    assert_eq!(
        keys.asked(),
        ["invite phone-1 forget=false", "ready forget=false"]
    );
    assert_eq!(removed.waiting("another"), ["waiting"]);
    assert_eq!(removed.answered("another", None).unwrap(), ["waiting"]);
}

#[tokio::test]
async fn relay_only_removal_and_unused_codes_still_take_recorded_keys() {
    let keys = Keys {
        relay_only: true,
        recording: true,
        ..Keys::default()
    };
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    remove(&removed, lost(vec![]), cut()).await.unwrap();
    attempt(
        &Servers::with(&keys),
        &removed,
        "phone-1",
        Asks::TheApp,
        cut(),
        certificate(),
    )
    .await;
    assert_eq!(keys.asked(), ["invite phone-1 forget=false"]);
    assert!(settle_code(
        &&keys,
        &removed,
        "unused",
        Withdrawal::Gone,
        Some(false)
    ));
    assert_eq!(removed.ids(), ["unused"]);
}

#[tokio::test]
async fn waiting_ids_cannot_be_cut_or_retried_until_record_answers() {
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    removed.wait_for_record("phone", "new").unwrap();
    let keys = Keys {
        recording: true,
        ..Keys::held_by(&["Unreachable"])
    };
    let restarted = Unwritten::default();
    let removed = RemovedPhones::new(in_home(&home), &restarted);
    let servers = Servers::with(&keys);
    assert!(removed.ids().is_empty() && removed.listed(known).is_empty());
    attempt(
        &servers,
        &removed,
        "new",
        Asks::ThePerson,
        async { panic!("cut before record") },
        certificate(),
    )
    .await;
    assert!(keys.asked().is_empty());
    assert_eq!(removed.answered("phone", None).unwrap(), ["new"]);
    attempt(
        &servers,
        &removed,
        "new",
        Asks::TheApp,
        cut(),
        certificate(),
    )
    .await;
    assert_eq!(keys.asked(), ["invite new forget=false"]);
    assert_eq!(removed.ids(), ["new"]);
    assert_eq!(
        attempt(
            &servers,
            &removed,
            "new",
            Asks::TheApp,
            cut(),
            certificate()
        )
        .await,
        Tried::Done
    );
    assert_eq!(keys.asked(), ["invite new forget=false"]);
    assert!(removed.ids().is_empty());
}

/// With recording off and only the relay, no server ever got a key: the
/// removal is done once the hub let the phone go, also without Hmux. A server
/// whose own hub holds the phone is asked as everywhere.
#[tokio::test]
async fn a_computer_without_an_ssh_side_waits_for_no_keys() {
    let keys = Keys {
        unlisted: Some("Hmux did not start"),
        relay_only: true,
        ..Keys::default()
    };
    let gone = || {
        let mut off = status(json!({ "running": false, "registered": false }));
        off["home"] = json!("absent");
        Ok(off)
    };
    for (held, answer, tried) in [
        (vec![], None, Tried::Done),
        (vec![build_box(true)], Some(off()), Tried::Later),
        (vec![build_box(true)], Some(gone()), Tried::Done),
    ] {
        let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
        // Nor does an app that has just started look once more.
        let removed = RemovedPhones::new(in_home(&home), &unwritten).in_run_of(Duration::ZERO);
        remove(&removed, lost(held), cut()).await.unwrap();
        let mut script = ScriptedBackend::default();
        if let Some(answer) = answer {
            script = script.then("phone_hub.status", answer);
        }
        let answered = attempt(
            &Servers::and(&keys, script),
            &removed,
            "phone-1",
            Asks::TheApp,
            cut(),
            certificate(),
        )
        .await;
        assert_eq!(answered, tried);
        assert_eq!(removed.ids().is_empty(), tried == Tried::Done);
        assert!(keys.asked().is_empty());
    }

    // What an earlier try left open is settled by the next one, and stopping
    // asks for no keys either.
    for stopped in [false, true] {
        let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
        let removed = RemovedPhones::new(in_home(&home), &unwritten);
        remove(&removed, lost(vec![]), cut()).await.unwrap();
        let before = Keys {
            unlisted: Some("Hmux did not start"),
            ..Keys::default()
        };
        for (keys, tried) in [(&before, Tried::Later), (&keys, Tried::Done)] {
            if stopped && tried == Tried::Done {
                stop(&keys, &removed, "phone-1").await.unwrap();
            } else {
                let servers = Servers::with(keys);
                let (app, sure) = (Asks::TheApp, certificate());
                let answered = attempt(&servers, &removed, "phone-1", app, cut(), sure).await;
                assert_eq!(answered, tried);
            }
        }
        assert!(removed.ids().is_empty());
        assert!(keys.asked().is_empty());
    }

    // Nor does a code nobody used leave anything, whatever its record says.
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    for invited in [None, Some(true), Some(false)] {
        let left = settle_code(&&keys, &removed, "phone-1", Withdrawal::Withdrawn, invited);
        assert!(!left);
        assert!(removed.ids().is_empty());
        assert_eq!(keys.asked(), ["close phone-1"]);
    }
}

/// The record is its owner's alone, holds no credential, stays small, and keeps
/// only the start of a long reason.
#[tokio::test(flavor = "multi_thread")]
async fn the_record_is_private_and_small() {
    let hub = RelayedHub::start();
    let lost = hub.pair("Lost");
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    let keys = Keys::default();
    let long = "é".repeat(100_000);
    *keys.left.lock().unwrap() = vec![Ok(vec![PairingRevokeFailure {
        name: "Key box".into(),
        failure: long.clone(),
        connection_only: false,
    }])];
    let id = &lost.device_id;
    let phone = RemovedPhone::new(id, Some("Lost".into()), vec![build_box(true)]);
    remove(&removed, phone, hub.cut(id)).await.unwrap();
    let nobody = async { Ok(None) };
    attempt(
        &Servers::with(&keys),
        &removed,
        id,
        Asks::TheApp,
        hub.cut(id),
        nobody,
    )
    .await;

    let file = home.path().join(FILE);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(
        !written.contains(&lost.token) && written.len() < 2_000,
        "{written}"
    );
    let reason = removed.listed(known)[0].left[0].failure.clone();
    assert_eq!(reason.chars().count(), LONGEST_REASON + 1);

    // One more than fits is not written, and what is there stays.
    removed.begin(RemovedPhone::new("phone-2", Some(long.repeat(2)), vec![]));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), written);
    let listed = removed.listed(known);
    let saved: Vec<_> = listed.iter().map(|one| one.saved).collect();
    assert_eq!(saved, [true, false]);
}

/// A server whose backend was removed from Dure can't be asked again, and is
/// named as such. One that also holds a key can: Hmux has its own record of it.
#[tokio::test]
async fn a_server_that_is_gone_from_dure_is_named_as_such() {
    for (key_box, expected) in [
        (&[][..], &[("Build box", true)][..]),
        (
            &["Key box"][..],
            &[("Build box", true), ("Key box", false)][..],
        ),
        (&["Build box"][..], &[("Build box", false)][..]),
    ] {
        let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
        let removed = RemovedPhones::new(in_home(&home), &unwritten);
        remove(&removed, lost(vec![build_box(true)]), cut())
            .await
            .unwrap();
        let keys = Keys::held_by(key_box);
        let script = ScriptedBackend::default().then("phone_hub.status", off());
        let servers = Servers {
            known: false,
            ..Servers::and(&keys, script)
        };
        // Set up again it has the same profile, so it is still asked.
        let tried = attempt(
            &servers,
            &removed,
            "phone-1",
            Asks::TheApp,
            cut(),
            certificate(),
        )
        .await;
        assert_eq!(tried, Tried::Later);
        let listed = removed.listed(|profile_id| profile_id != "build");
        let left = listed[0].left.iter();
        let gone: Vec<_> = left
            .map(|server| (server.name.as_str(), server.gone))
            .collect();
        assert_eq!(gone, expected);
    }
}

/// Nothing says that the server holds the phone, and it is off, maybe for weeks.
/// It is asked again all the same, and nobody is told.
#[tokio::test]
async fn a_server_nothing_is_known_of_is_asked_again_quietly() {
    for (known_to_dure, tried) in [(true, Tried::Later), (false, Tried::Done)] {
        let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
        let removed = RemovedPhones::new(in_home(&home), &unwritten);
        remove(&removed, lost(vec![build_box(false)]), cut())
            .await
            .unwrap();
        assert_eq!(
            removed.listed(known).len(),
            1,
            "its servers are being asked"
        );
        let keys = Keys::default();
        let script = ScriptedBackend::default()
            .then("phone_hub.status", off())
            .then("phone_hub.status", off());
        let servers = Servers {
            known: known_to_dure,
            ..Servers::and(&keys, script)
        };
        let answer = attempt(
            &servers,
            &removed,
            "phone-1",
            Asks::TheApp,
            cut(),
            certificate(),
        )
        .await;
        assert_eq!(answer, tried);
        assert_eq!(removed.listed(known), []);
        attempt(
            &servers,
            &removed,
            "phone-1",
            Asks::TheApp,
            cut(),
            certificate(),
        )
        .await;
        let asked = servers.build_box.operations().len();
        assert_eq!(asked, if known_to_dure { 2 } else { 1 });
    }
}

/// A computer that never drew a server's code asks no server. One that can't say
/// who it is names those that hold the phone.
#[tokio::test]
async fn the_servers_are_asked_as_this_computer_or_named() {
    for (computer, tried, left) in [
        (Ok(None), Tried::Done, 0),
        (Err("The hub did not answer".to_string()), Tried::Later, 1),
    ] {
        let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
        let removed = RemovedPhones::new(in_home(&home), &unwritten);
        remove(&removed, lost(vec![build_box(true)]), cut())
            .await
            .unwrap();
        let keys = Keys::default();
        let servers = Servers::with(&keys);
        let answer = attempt(&servers, &removed, "phone-1", Asks::TheApp, cut(), async {
            computer
        })
        .await;
        assert_eq!(answer, tried);
        assert!(servers.build_box.operations().is_empty());
        let listed = removed.listed(known);
        assert_eq!(listed.iter().map(|one| one.left.len()).sum::<usize>(), left);
    }
}

/// The person stops it: nothing is tried any more, and a try that was under way
/// does not bring it back.
#[tokio::test]
async fn a_removal_that_was_stopped_stays_stopped() {
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    let keys = Keys {
        pairings: vec![("older", 1), ("phone-1", 2)],
        ..Keys::held_by(&["Key box"])
    };
    let servers = Servers::with(&keys);
    let (none, removing) = (Keys::default(), lost(vec![build_box(true)]));
    remove(&removed, removing, cut()).await.unwrap();
    let stopped_meanwhile = async {
        stop(&&none, &removed, "phone-1").await.unwrap();
        certificate().await
    };
    let script = ScriptedBackend::default().then("phone_hub.status", off());
    let under_way = Servers::and(&none, script);
    attempt(
        &under_way,
        &removed,
        "phone-1",
        Asks::TheApp,
        cut(),
        stopped_meanwhile,
    )
    .await;
    assert_eq!(removed.ids(), Vec::<String>::new());

    remove(&removed, lost(vec![]), cut()).await.unwrap();
    attempt(
        &servers,
        &removed,
        "phone-1",
        Asks::TheApp,
        cut(),
        certificate(),
    )
    .await;
    keys.asked();
    stop(&&keys, &removed, "phone-1").await.unwrap();
    assert_eq!(
        keys.asked(),
        ["invite phone-1 forget=true", "older forget=true"]
    );
    let tried = attempt(
        &servers,
        &removed,
        "phone-1",
        Asks::TheApp,
        cut(),
        certificate(),
    )
    .await;
    assert_eq!(tried, Tried::Done);
    assert!(keys.asked().is_empty());
}

/// A code no phone redeemed, also one the hub has dropped since: whoever used only
/// its SSH invite has keys on servers and is on no list, so nothing else would
/// take them back. It is said of only where a server keeps one. The open code
/// stands for it until that is written down.
#[tokio::test]
async fn a_code_no_phone_redeemed_goes_on_as_a_removal() {
    let home = tempfile::tempdir().unwrap();
    for (outcome, folder, left, closed) in [
        (Withdrawal::Withdrawn, in_home(&home), true, true),
        (Withdrawal::Gone, in_home(&home), true, true),
        (Withdrawal::Gone, Err("No folder".into()), true, false),
        (Withdrawal::Redeemed, in_home(&home), false, true),
    ] {
        let unwritten = Unwritten::default();
        let removed = RemovedPhones::new(folder, &unwritten);
        let keys = Keys::held_by(&["Key box"]);
        assert_eq!(
            settle_code(&&keys, &removed, "phone-1", outcome, Some(true)),
            left
        );
        assert_eq!(
            keys.asked(),
            closed
                .then(|| "close phone-1".to_string())
                .into_iter()
                .collect::<Vec<_>>()
        );
        assert_eq!(removed.ids().len(), usize::from(left));
        if closed {
            assert_eq!(removed.listed(known), []);
        }
        if left {
            attempt(
                &Servers::with(&keys),
                &removed,
                "phone-1",
                Asks::TheApp,
                cut(),
                certificate(),
            )
            .await;
            assert_eq!(keys.asked(), ["invite phone-1 forget=false"]);
            assert_eq!(named(&removed), ["Key box"]);
            assert_eq!(removed.listed(known)[0].label, None);
            removed.drop("phone-1").unwrap();
        }
    }
}

/// A phone that may still get in here is tried again within seconds, and a
/// server that is off more and more rarely.
#[tokio::test]
async fn it_goes_on_until_nothing_is_left() {
    use Tried::{Done, Later, Soon};
    let seconds = Duration::from_secs;
    let mut tries = vec![Soon, Later, Later, Later, Soon, Done, Later].into_iter();
    let mut waited = Vec::new();
    until_done(
        Soon,
        (seconds(600), seconds(1_500)),
        || std::future::ready(tries.next().unwrap()),
        |wait| {
            waited.push(wait.as_secs());
            std::future::ready(())
        },
    )
    .await;
    assert_eq!(waited, [1, 2, 600, 1_200, 1_500, 4]);
    assert_eq!(tries.len(), 1);
}

#[tokio::test]
async fn an_unchecked_connection_stays_visible_until_acknowledged() {
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    let keys = Keys::default();
    *keys.left.lock().unwrap() = vec![Ok(vec![PairingRevokeFailure {
        name: "Build".into(),
        failure: "Check SSH".into(),
        connection_only: true,
    }])];
    let id = "phone";
    removed.begin(RemovedPhone::code(id));
    let tried = attempt(
        &Servers::with(&keys),
        &removed,
        id,
        Asks::TheApp,
        async { Ok(Cut::Saved) },
        async { Ok(None) },
    )
    .await;
    assert_eq!(tried, Tried::Done);
    let listed = removed.listed(known);
    assert_eq!(listed[0].connections, ["Build"]);
    assert!(listed[0].left.is_empty());
    let _ = keys.asked();
    stop(&&keys, &removed, id).await.unwrap();
    assert!(keys.asked().is_empty());
    assert!(removed.listed(known).is_empty());
}

#[tokio::test]
async fn acknowledging_a_connection_keeps_quiet_server_retries() {
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let removed = RemovedPhones::new(in_home(&home), &unwritten);
    let mut phone = lost(vec![build_box(false)]);
    phone.connections.push("Build".into());
    phone.asked = true;
    remove(&removed, phone, cut()).await.unwrap();
    let keys = Keys::default();
    stop(&&keys, &removed, "phone-1").await.unwrap();
    assert!(keys.asked().is_empty());
    assert!(removed.listed(known).is_empty());
    assert_eq!(removed.get("phone-1").unwrap().servers.len(), 1);
}

/// A removal looks once more after the pairing code has ended. What it finds
/// then goes too, and nothing of this is on the list meanwhile.
#[tokio::test]
async fn a_removal_in_the_first_minutes_looks_once_more() {
    let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
    let after = |age| RemovedPhones::new(in_home(&home), &unwritten).in_run_of(age);
    let keys = Keys::default();
    let servers = Servers::with(&keys);
    let go_on = async |removed: &RemovedPhones<'_>| {
        attempt(
            &servers,
            removed,
            "phone-1",
            Asks::TheApp,
            cut(),
            certificate(),
        )
        .await
    };
    let own = ["invite phone-1 forget=false"];

    let removed = after(Duration::from_secs(60));
    remove(&removed, lost(vec![]), cut()).await.unwrap();
    assert_eq!(go_on(&removed).await, Tried::Later);
    assert_eq!(keys.asked(), own);
    assert_eq!(removed.listed(known), []);

    // The app ended and began again in between: the record is still there.
    let removed = after(Duration::from_secs(5));
    assert_eq!(removed.ids(), ["phone-1"]);
    assert_eq!(go_on(&removed).await, Tried::Later);
    assert_eq!(keys.asked(), own);

    let removed = after(INVITED_FOR);
    assert_eq!(go_on(&removed).await, Tried::Done);
    assert_eq!(keys.asked(), own, "it looked no more");
    assert_eq!(removed.ids(), Vec::<String>::new());

    // From then on one look is enough.
    remove(&removed, lost(vec![]), cut()).await.unwrap();
    assert_eq!(go_on(&removed).await, Tried::Done);
    assert_eq!(removed.ids(), Vec::<String>::new());
}

/// The first wait is longer than a code can last, so the second look is the
/// last one.
#[test]
fn the_second_look_comes_after_every_code_has_ended() {
    assert!(super::super::commands::TAKE_BACK_AGAIN.0 > INVITED_FOR);
}

/// An acknowledged warning ends no look that is still to come, whenever the
/// person gives it.
#[tokio::test]
async fn acknowledging_a_connection_keeps_the_last_look() {
    for acknowledged_at in [Duration::from_secs(90), INVITED_FOR] {
        let (home, unwritten) = (tempfile::tempdir().unwrap(), Unwritten::default());
        let after = |age| RemovedPhones::new(in_home(&home), &unwritten).in_run_of(age);
        let keys = Keys::default();
        *keys.left.lock().unwrap() = vec![Ok(vec![PairingRevokeFailure {
            name: "Build".into(),
            failure: "Check SSH".into(),
            connection_only: true,
        }])];
        let servers = Servers::with(&keys);
        let go_on = async |removed: &RemovedPhones<'_>| {
            attempt(
                &servers,
                removed,
                "phone-1",
                Asks::TheApp,
                cut(),
                certificate(),
            )
            .await
        };

        let removed = after(Duration::from_secs(60));
        remove(&removed, lost(vec![]), cut()).await.unwrap();
        assert_eq!(go_on(&removed).await, Tried::Later);
        assert_eq!(removed.listed(known)[0].connections, ["Build"]);
        let _ = keys.asked();

        let removed = after(acknowledged_at);
        stop(&&keys, &removed, "phone-1").await.unwrap();
        assert!(keys.asked().is_empty());
        assert_eq!(removed.listed(known), []);
        assert_eq!(removed.ids(), ["phone-1"]);

        let removed = after(INVITED_FOR);
        assert_eq!(go_on(&removed).await, Tried::Done);
        assert_eq!(keys.asked(), ["invite phone-1 forget=false"]);
        assert_eq!(removed.ids(), Vec::<String>::new());
    }
}
