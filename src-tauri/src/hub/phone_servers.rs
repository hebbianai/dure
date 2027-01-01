//! Reconcile the local phone registry with Hmux. The only durable work is
//! in OpenCodes and RemovedPhones. Choices never survive this process.
use super::open_codes::OpenCodes;
use super::removed_phones::{RemovedPhone, RemovedPhones};
use crate::mobile_pairing::AccessOutcome;
use dure_hub_protocol::catalog::DirectHost;
use dure_phone_hub::devices::PairedDevice;
use dure_phone_hub::identity::ServerKeySource;
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

trait Hub: Sync {
    fn phones(&self) -> Result<Vec<PairedDevice>, ()>;
    fn ask(&self, id: &str, ask: bool) -> Result<(), ()>;
    fn publish(&self, id: &str, hosts: &[DirectHost]) -> Result<(), ()>;
    fn remove(&self, id: &str);
}

trait Hmux: Sync {
    fn inventory(&self) -> Result<Vec<Destination>, ()>;
    fn list(&self) -> Result<Vec<Pairing>, ()>;
    fn inviting(&self, id: &str) -> bool;
    fn end(&self, id: &str);
    fn record(&self, phone: &PairedDevice, aside: Option<&str>) -> Result<Recorded, ()>;
    fn grant(&self, id: &str, host: &str, digest: &str) -> Result<AccessOutcome, ()>;
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Destination {
    id: String,
    name: String,
    host: String,
    port: u16,
    user: String,
    destination_sha256: String,
}

#[derive(Clone, Deserialize)]
struct Pairing {
    device_id: String,
    fingerprint: String,
    hosts: Vec<Row>,
}

#[derive(Clone, Deserialize)]
struct Row {
    #[serde(flatten)]
    host: DirectHost,
    this_laptop: bool,
    failed: bool,
    pending: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recorded {
    outcome: Outcome,
    set_aside: bool,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Outcome {
    Recorded,
    Known,
    Conflict,
}

struct Choice {
    id: String,
    until: Instant,
    servers: BTreeMap<String, String>,
}

#[derive(Default)]
struct Results {
    // A later key may conflict with a key the invitation already registered.
    conflicts: HashSet<String>,
    confirmed: BTreeMap<String, String>,
    // An SSH failure before sending anything leaves no Hmux row.
    failures: BTreeMap<(String, String), DirectHost>,
}

pub(super) struct Work {
    enabled: bool,
    choice: Mutex<Option<Choice>>,
    results: Mutex<Results>,
    wake: tokio::sync::Notify,
    recovering: Mutex<HashSet<String>>,
}

impl Work {
    fn new(enabled: bool) -> Self {
        Self {
            enabled,
            choice: Mutex::default(),
            results: Mutex::default(),
            recovering: Mutex::default(),
            wake: tokio::sync::Notify::new(),
        }
    }

    fn results(&self) -> std::sync::MutexGuard<'_, Results> {
        self.results
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn conflict(&self, id: &str) -> bool {
        self.results().conflicts.contains(id)
    }

    fn choice(&self) -> std::sync::MutexGuard<'_, Option<Choice>> {
        self.choice
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn cancel(&self, id: Option<&str>) {
        let mut current = self.choice();
        if id.is_none() || current.as_ref().is_some_and(|c| Some(c.id.as_str()) == id) {
            *current = None;
        }
    }

    fn reserve(&self, hmux: &impl Hmux, id: &str, ids: &[String], until: Instant) -> bool {
        self.cancel(None);
        if !self.enabled {
            return false;
        }
        let Ok(inventory) = hmux.inventory() else {
            return false;
        };
        let mut servers = BTreeMap::new();
        for id in ids {
            let mut found = inventory.iter().filter(|h| &h.id == id);
            let Some(host) = found.next() else {
                return false;
            };
            if found.next().is_some() {
                return false;
            }
            servers.insert(id.clone(), host.destination_sha256.clone());
        }
        *self.choice() = Some(Choice {
            id: id.into(),
            until,
            servers,
        });
        self.wake.notify_one();
        true
    }

    fn take(&self, id: &str) -> BTreeMap<String, String> {
        let mut current = self.choice();
        if current.as_ref().is_some_and(|c| c.id == id) {
            return current
                .take()
                .filter(|c| c.until > Instant::now())
                .map(|c| c.servers)
                .unwrap_or_default();
        }
        BTreeMap::new()
    }

    /// One blocking turn, under one_removal_at_a_time. Cutting a token never
    /// waits for the network, so even in this turn membership can change.
    fn run(
        &self,
        hub: &impl Hub,
        hmux: &impl Hmux,
        codes: &OpenCodes,
        removed: &RemovedPhones<'_>,
    ) -> Result<(), ()> {
        if !self.enabled {
            return Ok(());
        }
        let phones = hub.phones()?;
        let inventory = hmux.inventory()?;
        // Check the invitation before reading. If it finishes between the
        // two looks the watcher will wake us with a fresh, complete record.
        let inviting: HashSet<_> = phones
            .iter()
            .filter(|p| p.server_key.is_none() && hmux.inviting(&p.device_id))
            .map(|p| p.device_id.as_str())
            .collect();
        let mut list = hmux.list()?;
        let mut results = self.results();
        results
            .confirmed
            .retain(|id, _| phones.iter().any(|p| &p.device_id == id));
        results
            .conflicts
            .retain(|id| phones.iter().any(|p| &p.device_id == id));
        results
            .failures
            .retain(|(id, _), _| phones.iter().any(|p| &p.device_id == id));
        drop(results);
        for id in codes.recordings().map_err(|_| ())? {
            if !phones.iter().any(|p| p.device_id == id) {
                // Only the exact orphan this app could have created. Never
                // sweep other records just because the hub doesn't know them.
                if list.iter().any(|r| r.device_id == id && r.hosts.is_empty()) {
                    removed.begin(RemovedPhone::code(&id));
                    hub.remove(&id);
                    if removed.is_written(&id) {
                        codes.recording(&id, false).map_err(|_| ())?;
                    }
                }
                // Absence is not a receipt. The child can still be waiting
                // for the lease even after a restart.
            }
        }
        let turn = Turn {
            hub,
            hmux,
            removed,
            codes,
            work: self,
        };
        let mut published = Ok(());
        for phone in &phones {
            let id = &phone.device_id;
            if !turn.live(phone) {
                self.cancel(Some(id));
                continue;
            }
            let existing = list.iter().find(|r| &r.device_id == id);
            let redemption = phone.servers.source == Some(ServerKeySource::Redemption);
            if !redemption {
                self.cancel(Some(id));
            }
            if phone.server_key.is_none() {
                if inviting.contains(id.as_str()) {
                    continue;
                }
                if phone.redeemed.is_some() && codes.has_invite(id).map_err(|_| ())?.is_some() {
                    codes.remove(id).map_err(|_| ())?;
                }
                let ask = phone.redeemed.is_some()
                    && phone.servers.sends_server_key == Some(true)
                    && existing.is_none();
                if ask != phone.servers.needs_server_key && turn.live(phone) {
                    hub.ask(id, ask)?;
                }
            } else {
                let confirmed = existing
                    .is_some_and(|r| self.results().confirmed.get(id) == Some(&r.fingerprint))
                    && removed.waiting(id).is_empty();
                if !confirmed {
                    if !turn.record(phone, redemption)? {
                        continue;
                    }
                    list = hmux.list()?;
                    let row = list.iter().find(|r| &r.device_id == id).ok_or(())?;
                    self.results()
                        .confirmed
                        .insert(id.clone(), row.fingerprint.clone());
                }
                if !turn.live(phone) {
                    self.cancel(Some(id));
                    continue;
                }
                if redemption {
                    let servers = self.take(id);
                    if !servers.is_empty() {
                        turn.grant(phone, servers, &inventory)?;
                        list = hmux.list()?;
                    }
                }
            }
            // An incomplete invitation must not delay a different phone.
            published = published.and(turn.publish(phone, &list, &HashSet::new()));
        }
        published
    }
}

struct Turn<'a, H, M> {
    hub: &'a H,
    hmux: &'a M,
    removed: &'a RemovedPhones<'a>,
    codes: &'a OpenCodes,
    work: &'a Work,
}

impl<H: Hub, M: Hmux> Turn<'_, H, M> {
    fn live(&self, phone: &PairedDevice) -> bool {
        self.hub.phones().is_ok_and(|phones| {
            phones.iter().any(|p| {
                p.device_id == phone.device_id
                    && p.server_key == phone.server_key
                    && p.servers.source == phone.servers.source
            })
        }) && self.removed.available(&phone.device_id)
    }

    fn record(&self, phone: &PairedDevice, redemption: bool) -> Result<bool, ()> {
        let id = &phone.device_id;
        self.codes.recording(id, true).map_err(|_| ())?;
        let aside = if redemption {
            // A distinct namespace from the hub's device_ IDs.
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(|_| ())?;
            let new = format!("aside_{:032x}", u128::from_le_bytes(bytes));
            self.removed.wait_for_record(id, &new).map_err(|_| ())?;
            Some(new)
        } else {
            None
        };
        if !self.live(phone) {
            return Ok(false);
        }
        let answer = match self.hmux.record(phone, aside.as_deref()) {
            Ok(answer) => answer,
            Err(()) => {
                // Even a positive list is not the acknowledgement that frees
                // waiting IDs. A fresh record with a fresh ID must answer.
                let _ = self.hmux.list()?;
                return Err(());
            }
        };
        if answer.outcome == Outcome::Conflict {
            if self.live(phone) {
                self.work.results().conflicts.insert(id.clone());
            }
            self.codes.recording(id, false).map_err(|_| ())?;
            return Ok(false);
        }
        self.work.results().conflicts.remove(id);
        let unused = aside.as_deref().filter(|_| !answer.set_aside);
        for ready in self.removed.answered(id, unused).map_err(|_| ())? {
            self.hub.remove(&ready);
        }
        if !self.live(phone) {
            return Ok(false);
        }
        if redemption {
            self.hmux.end(id);
            self.codes.remove(id).map_err(|_| ())?;
        }
        self.codes.recording(id, false).map_err(|_| ())?;
        Ok(true)
    }

    fn grant(
        &self,
        phone: &PairedDevice,
        servers: BTreeMap<String, String>,
        inventory: &[Destination],
    ) -> Result<(), ()> {
        let id = &phone.device_id;
        let mut pending = servers.keys().cloned().collect::<HashSet<_>>();
        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            for (host, digest) in servers {
                let tx = tx.clone();
                scope.spawn(move || {
                    if self.live(phone) {
                        let result = self.hmux.grant(id, &host, &digest);
                        let _ = tx.send((host, digest, result));
                    }
                });
            }
            drop(tx);
            for (host, digest, result) in rx {
                if !self.live(phone) {
                    return Ok(());
                }
                pending.remove(&host);
                if matches!(
                    result,
                    Ok(AccessOutcome::NotSent
                        | AccessOutcome::IdentityChanged
                        | AccessOutcome::UpdateRequired
                        | AccessOutcome::Unreachable)
                ) {
                    if let Some(h) = inventory
                        .iter()
                        .find(|h| h.id == host && h.destination_sha256 == digest)
                    {
                        self.work.results().failures.insert(
                            (id.clone(), host),
                            DirectHost {
                                id: h.id.clone(),
                                name: h.name.clone(),
                                host: h.host.clone(),
                                port: h.port,
                                user: h.user.clone(),
                                installed: false,
                                host_key_fingerprint: None,
                            },
                        );
                    }
                }
                self.publish(phone, &self.hmux.list()?, &pending)?;
            }
            Ok(())
        })
    }

    fn refresh(&self, id: &str) -> Result<(), ()> {
        let list = self.hmux.list()?;
        let key = &list
            .iter()
            .find(|p| p.device_id == id)
            .ok_or(())?
            .fingerprint;
        for phone in self.hub.phones()? {
            let device = &phone.device_id;
            if list
                .iter()
                .any(|p| &p.device_id == device && &p.fingerprint == key)
                && !self.hmux.inviting(device)
                && (phone.server_key.is_none()
                    || self.work.results().confirmed.get(device) == Some(key))
            {
                self.publish(&phone, &list, &HashSet::new())?;
            }
        }
        Ok(())
    }

    fn publish(
        &self,
        phone: &PairedDevice,
        list: &[Pairing],
        pending: &HashSet<String>,
    ) -> Result<(), ()> {
        let id = &phone.device_id;
        let Some(own) = list.iter().find(|d| &d.device_id == id) else {
            // A successful read with no row also settles a removal of a
            // sibling pairing. Never invent an initial list for a phone
            // still waiting for its invitation.
            if phone
                .direct_hosts
                .as_ref()
                .is_some_and(|hosts| !hosts.is_empty())
                && self.live(phone)
            {
                self.hub.publish(id, &[])?;
            }
            return Ok(());
        };
        if own.fingerprint.is_empty() {
            return Err(());
        }
        let mut hosts = BTreeMap::<String, DirectHost>::new();
        for device in list.iter().filter(|d| d.fingerprint == own.fingerprint) {
            let rows = device.hosts.iter().filter(|r| !r.this_laptop);
            for row in rows {
                // A first replacement can withdraw the invitation's answer.
                // With no final receipt it is safer to keep that answer.
                if row.pending && phone.direct_hosts.is_none() {
                    return Err(());
                }
                let mut host = row.host.clone();
                if !host.is_well_formed()
                    || host.id.trim().is_empty()
                    || host.host.trim().is_empty()
                    || host.user.trim().is_empty()
                    || (host.installed && host.host_key_fingerprint.is_none())
                {
                    return Err(());
                }
                if row.pending || (!host.installed && (!row.failed || pending.contains(&host.id))) {
                    continue;
                }
                if !host.installed {
                    host.host_key_fingerprint = None;
                }
                if let Some(before) = hosts.get(&host.id) {
                    if before.installed
                        && host.installed
                        && (before.host != host.host
                            || before.port != host.port
                            || before.user != host.user
                            || before.host_key_fingerprint != host.host_key_fingerprint)
                    {
                        return Err(());
                    }
                    if before.installed {
                        continue;
                    }
                }
                hosts.insert(host.id.clone(), host);
            }
        }
        for ((owner, host), failure) in &self.work.results().failures {
            if owner == id {
                hosts.entry(host.clone()).or_insert_with(|| failure.clone());
            }
        }
        let hosts = hosts.into_values().collect::<Vec<_>>();
        if hosts.len() > dure_hub_protocol::catalog::MAX_DIRECT_HOSTS
            || !hosts.iter().all(DirectHost::is_well_formed)
        {
            return Err(());
        }
        if self
            .hub
            .phones()?
            .iter()
            .any(|p| &p.device_id == id && p.direct_hosts.as_ref() != Some(&hosts))
            && self.live(phone)
        {
            self.hub.publish(id, &hosts)?;
        }
        Ok(())
    }
}

// The activation change belongs here. Tests inject the same decision into Work.
fn gives_server_keys() -> bool {
    false
}

impl Default for Work {
    fn default() -> Self {
        Self::new(gives_server_keys())
    }
}

use super::commands::{self, HubState};
use crate::mobile_pairing::{self, PairingProcess};
use dure_phone_hub::devices::{DeviceRegistry, HOME_DIRECTORY};
use tauri::{Emitter as _, Manager as _};

fn registry() -> Result<DeviceRegistry, ()> {
    let (root, _) = crate::app_home::app_root_resolution().map_err(|_| ())?;
    Ok(DeviceRegistry::new(&root.join(HOME_DIRECTORY)))
}

struct Local<'a> {
    app: &'a tauri::AppHandle,
    registry: DeviceRegistry,
}

impl Hub for Local<'_> {
    fn phones(&self) -> Result<Vec<PairedDevice>, ()> {
        self.registry.list(None).map_err(|_| ())
    }
    fn ask(&self, id: &str, ask: bool) -> Result<(), ()> {
        self.registry
            .ask_server_key(id, ask)
            .map_err(|_| ())?
            .then_some(())
            .ok_or(())
    }
    fn publish(&self, id: &str, hosts: &[DirectHost]) -> Result<(), ()> {
        self.registry
            .save_direct_hosts(id, hosts)
            .map_err(|_| ())?
            .then_some(())
            .ok_or(())
    }
    fn remove(&self, id: &str) {
        tauri::async_runtime::spawn(commands::go_on_removing(self.app.clone(), id.to_owned()));
    }
}

struct Cli<'a> {
    app: &'a tauri::AppHandle,
    binary: std::path::PathBuf,
    inventory: std::path::PathBuf,
}
impl<'a> Cli<'a> {
    fn new(app: &'a tauri::AppHandle) -> Result<Self, ()> {
        let (binary, capabilities) = mobile_pairing::pairing_cli(app).map_err(|_| ())?;
        if !capabilities.record || !capabilities.access {
            return Err(());
        }
        Ok(Self {
            app,
            binary,
            inventory: mobile_pairing::channel_inventory().map_err(|_| ())?,
        })
    }
    fn changed(&self) {
        let _ = self.app.emit(mobile_pairing::ACCESS_CHANGED, ());
    }
}

impl Hmux for Cli<'_> {
    fn inventory(&self) -> Result<Vec<Destination>, ()> {
        #[derive(Deserialize)]
        struct Report {
            inventory: Vec<Destination>,
        }
        let mut command = std::process::Command::new(&self.binary);
        command
            .args(["pair", "access", "--json", "--inventory"])
            .arg(&self.inventory);
        let report: Report = mobile_pairing::access_report(&mut command).map_err(|_| ())?;
        if report.inventory.iter().any(|h| {
            h.destination_sha256.len() != 64
                || !h
                    .destination_sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }) {
            return Err(());
        }
        Ok(report.inventory)
    }
    fn list(&self) -> Result<Vec<Pairing>, ()> {
        #[derive(Deserialize)]
        struct Report {
            devices: Vec<Pairing>,
        }
        let listing = mobile_pairing::listed_pairings(&self.binary).map_err(|_| ())?;
        let report: Report = serde_json::from_str(&listing).map_err(|_| ())?;
        let mut seen = HashSet::new();
        if report.devices.iter().any(|d| {
            d.device_id.is_empty() || d.fingerprint.is_empty() || !seen.insert(&d.device_id)
        }) {
            return Err(());
        }
        Ok(report.devices)
    }
    fn inviting(&self, id: &str) -> bool {
        self.app.state::<PairingProcess>().runs_for(id)
            || self
                .app
                .state::<HubState>()
                .servers
                .recovering
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains(id)
    }
    fn end(&self, id: &str) {
        self.app.state::<PairingProcess>().stop_for(id);
        self.changed();
    }
    fn record(&self, phone: &PairedDevice, aside: Option<&str>) -> Result<Recorded, ()> {
        let mut command = hebbian_bounded_process::CommandSpec::new(&self.binary);
        command
            .args(["pair", "record", "--json", "--writable"])
            .arg(format!("--device-id={}", phone.device_id))
            .arg(format!("--device-name={}", phone.label))
            .input(phone.server_key.as_ref().ok_or(())?.as_str().as_bytes());
        if let Some(id) = aside {
            command.arg(format!("--set-aside={id}"));
        }
        let output = hebbian_bounded_process::run(&command, Duration::from_secs(15), 4096)
            .map_err(|_| ())?;
        if !output.status.success() || output.exceeded_limit {
            return Err(());
        }
        serde_json::from_slice(&output.stdout).map_err(|_| ())
    }
    fn grant(&self, id: &str, host: &str, digest: &str) -> Result<AccessOutcome, ()> {
        let mut command = std::process::Command::new(&self.binary);
        command
            .args(["pair", "set-access", "--json", "--inventory"])
            .arg(&self.inventory)
            .arg(format!("--destination-sha256={digest}"));
        let outcome = mobile_pairing::set_access(command, id, host, true).map_err(|_| ());
        self.changed();
        outcome
    }
}

pub(super) async fn reserve(
    app: tauri::AppHandle,
    id: String,
    ids: Vec<String>,
    until: Instant,
) -> bool {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<HubState>();
        Cli::new(&app).is_ok_and(|cli| state.servers.reserve(&cli, &id, &ids, until))
    })
    .await
    .unwrap_or(false)
}

pub(crate) fn changed(app: &tauri::AppHandle) {
    let state = app.state::<HubState>();
    if state.servers.enabled {
        state.servers.wake.notify_one();
    }
}

/// The target itself is taken back separately. An unrelated terminal
/// invitation, or an ID waiting for record, is not a sibling phone.
pub(super) fn only_hub_pairings(
    app: &tauri::AppHandle,
    ids: &mut Vec<String>,
) -> Result<(), String> {
    if !ids.is_empty() && app.state::<HubState>().servers.enabled {
        let phones = registry()
            .and_then(|r| r.list(None).map_err(|_| ()))
            .map_err(|_| "Could not identify the phone's pairings".to_owned())?;
        ids.retain(|id| phones.iter().any(|p| &p.device_id == id));
    }
    Ok(())
}

pub(crate) fn may_switch(app: &tauri::AppHandle, id: &str, on: bool) -> bool {
    let state = app.state::<HubState>();
    if !state.servers.enabled {
        return !on || !commands::phone_removal_pending(app, id);
    }
    commands::removed_phones(app, &state).available(id)
        && registry()
            .and_then(|r| r.list(None).map_err(|_| ()))
            .is_ok_and(|phones| {
                phones.iter().any(|p| {
                    p.device_id == id
                        && (!on
                            || p.server_key.is_none()
                            || state.servers.results().confirmed.contains_key(id))
                })
            })
}

/// Still under the switch's turn. Two successive Off and On presses must
/// publish two lists even if the background task has not run in between.
pub(crate) fn switched(app: &tauri::AppHandle, id: &str, host: &str) {
    let state = app.state::<HubState>();
    if !state.servers.enabled {
        return;
    }
    if let Some(choice) = state.servers.choice().as_mut().filter(|c| c.id == id) {
        choice.servers.remove(host);
    }
    state
        .servers
        .results()
        .failures
        .remove(&(id.into(), host.into()));
    if refresh(app, id).is_err() {
        eprintln!("[hub] Could not confirm the server list after switching access");
        state.servers.wake.notify_one();
    }
}

fn refresh(app: &tauri::AppHandle, id: &str) -> Result<(), ()> {
    let state = app.state::<HubState>();
    if state.host.current().route != dure_phone_hub::app_host::Route::Backend {
        return Err(());
    }
    let backend = super::backend_hub::BackendHub::local(app).map_err(|_| ())?;
    if !tauri::async_runtime::block_on(backend.status()).is_ok_and(|s| s.takes_server_keys()) {
        return Err(());
    }
    let hub = Local {
        app,
        registry: registry()?,
    };
    let hmux = Cli::new(app)?;
    hmux.inventory()?;
    let removed = commands::removed_phones(app, &state);
    let codes = super::phones::open_codes(app).map_err(|_| ())?;
    let turn = Turn {
        hub: &hub,
        hmux: &hmux,
        work: &state.servers,
        removed: &removed,
        codes: &codes,
    };
    turn.refresh(id)
}

impl Work {
    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }
    pub(super) fn recovering(&self, id: &str, waiting: bool) {
        let mut invitations = self
            .recovering
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if waiting {
            invitations.insert(id.to_owned());
        } else {
            invitations.remove(id);
        }
    }
}

/// The backend may accept a key with no Settings window open. Watch the local
/// registry too, coalescing wakeups while SSH or a removal holds the turn.
pub(super) async fn watch(app: tauri::AppHandle) {
    let state = app.state::<HubState>();
    let work = &state.servers;
    if !work.enabled {
        return;
    }
    let mut previous = None;
    let mut forced = true;
    loop {
        if state.host.current().route == dure_phone_hub::app_host::Route::Backend {
            let snapshot =
                tauri::async_runtime::spawn_blocking(|| registry()?.list(None).map_err(|_| ()))
                    .await;
            if let Ok(Ok(phones)) = snapshot {
                if forced || previous.as_ref() != Some(&phones) {
                    previous = None;
                    if let Ok(backend) = super::backend_hub::BackendHub::local(&app) {
                        if backend.status().await.is_ok_and(|s| s.takes_server_keys()) {
                            let handle = app.clone();
                            let result =
                                tauri::async_runtime::spawn_blocking(move || sync(&handle)).await;
                            if matches!(result, Ok(Ok(()))) {
                                previous = Some(phones);
                            } else {
                                eprintln!("[hub] Could not confirm the complete phone server list");
                            }
                        }
                    }
                }
            }
        }
        let open = {
            let mut choice = work.choice();
            if choice.as_ref().is_some_and(|c| c.until <= Instant::now()) {
                *choice = None
            }
            choice.is_some()
        };
        let wait = Duration::from_secs(if open { 1 } else { 15 });
        forced = tokio::time::timeout(wait, work.wake.notified())
            .await
            .is_ok();
    }
}

fn sync(app: &tauri::AppHandle) -> Result<(), ()> {
    let state = app.state::<HubState>();
    let _guard = mobile_pairing::one_removal_at_a_time();
    if state.host.current().route != dure_phone_hub::app_host::Route::Backend {
        return Err(());
    }
    let codes = super::phones::open_codes(app).map_err(|_| ())?;
    let removed = commands::removed_phones(app, &state);
    let hub = Local {
        app,
        registry: registry()?,
    };
    state.servers.run(&hub, &Cli::new(app)?, &codes, &removed)
}

#[cfg(test)]
#[path = "phone_servers_tests.rs"]
mod tests;
