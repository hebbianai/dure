//! What is left to do for a phone that was removed on this computer, and for a
//! code that was taken back (#2247).
//!
//! # Cut first, remember the rest
//!
//! Removing a phone ends its access to this computer at once. Its servers come
//! after that: one of them may be off for weeks. What they may still let in is
//! written down before the cut, so that a quit or a crash loses nothing of it,
//! and the next start cuts first as well ([`attempt`]). The cut never needs that
//! record: one that can't be written is kept for as long as the app runs, and
//! the person is told.
//!
//! A hub that fails to answer may have removed the phone all the same, and one
//! that can't write to its disk refuses the phone only while it runs. So the
//! record stays until a hub said that the phone is gone here for good, and
//! everything else is done.
//!
//! # A late try
//!
//! Nobody presses anything for it, and by then the person may have paired the
//! same phone again, or turned a server on for a pairing that is still in use. So
//! everything of a try names what was removed: the device ids of the pairings
//! there were then. A pairing may be recorded again under the ID it had, and its
//! record may name a server from before next to one turned on since, so
//! [`super::removed_keys`] says which keys are still the removal's (#5697).
//!
//! # Once more after the code
//!
//! A removal looks once more after the pairing code has ended. So none is done
//! while the app runs for less than [`INVITED_FOR`]
//! ([`RemovedPhones::in_run_of`]).
//!
//! The record names servers and devices. Nothing in it opens anything.

use super::kept::Kept;
use super::open_codes::INVITED_FOR;
use super::phones::{leave_servers, AskedServer, Cut, Hubs, SshInvites, SERVERS_LEFT_WITHIN};
use super::removed_keys::{Taken, TurnedOn};
use crate::mobile_pairing::PairingRevokeFailure;
use dure_phone_hub::pairing_codes::Withdrawal;
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const FILE: &str = "hub-removed-phones.json";

/// The most characters kept of why a server did not give a phone up.
const LONGEST_REASON: usize = 300;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct RemovedPhone {
    pub(super) device_id: String,
    /// Until record answers for this phone the ID could still receive a key.
    #[serde(skip_serializing_if = "Option::is_none")]
    waiting_for_record: Option<String>,
    /// Its name on the list. None for a code nobody paired with.
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    /// When the person removed it, in Unix milliseconds. A pairing from after
    /// that stays.
    pub(super) removed_at_ms: u64,
    /// A hub said that it gets in here no more. None before that.
    #[serde(skip_serializing_if = "Option::is_none")]
    cut: Option<Cut>,
    /// Its servers were asked once.
    pub(super) asked: bool,
    /// The servers still to ask whose own hub may hold it.
    servers: Vec<AskedServer>,
    /// This computer, by the certificate those servers know it by. None until
    /// they were first asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    computer: Option<String>,
    /// The other pairings the same phone had when it was removed, whose server
    /// keys go too. None until Hmux named them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) pairings: Option<Vec<String>>,
    /// The servers that may still let it in, as of the last try.
    left: Vec<LeftServer>,
    /// The key is gone. Only the server administrator can check these now.
    connections: Vec<String>,
    /// Why the last try can't say which servers hold its keys.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) unsure: Option<String>,
    /// The servers turned on for the phone since, by this app.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) later: Vec<TurnedOn>,
    /// The servers whose key was taken although the person may have turned them
    /// on since. Kept until the person has read it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) taken: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct LeftServer {
    name: String,
    failure: String,
    /// It holds a key of the phone, which Hmux takes back by its own record.
    holds_key: bool,
    /// The backend profile its own hub is asked through, where that holds the
    /// phone.
    #[serde(skip_serializing_if = "Option::is_none")]
    profile_id: Option<String>,
}

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
struct Listed {
    phones: Vec<RemovedPhone>,
}

/// Those whose record could not be written. They go with the app.
#[derive(Default)]
pub(super) struct Unwritten(Mutex<Vec<RemovedPhone>>);

/// When this run of the app began.
pub(super) struct Started(Instant);

impl Default for Started {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Started {
    pub(super) fn age(&self) -> Duration {
        self.0.elapsed()
    }
}

/// The phones and codes that are still being removed.
pub(super) struct RemovedPhones<'a> {
    /// The record, or why there is no folder for it.
    kept: Result<Kept<Listed>, String>,
    unwritten: &'a Unwritten,
    /// Whether a removal that has nothing left looks once more later.
    looks_again: bool,
}

/// One of them, as Settings lists it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Removal {
    device_id: String,
    /// None for a code nobody paired with.
    label: Option<String>,
    /// Whether it gets in here no more.
    cut: bool,
    /// Empty until the servers were first asked.
    left: Vec<LeftOn>,
    connections: Vec<String>,
    /// The servers whose key was taken although they may have been turned on
    /// after the removal.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    taken: Vec<String>,
    unsure: Option<String>,
    /// False while this or the cut could not be written down.
    saved: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct LeftOn {
    name: String,
    failure: String,
    /// Its backend was removed from Dure, so it can't be asked again.
    gone: bool,
}

impl RemovedPhone {
    /// `label` is its name on the list. None is a code nobody paired with, as far
    /// as anyone knows: whoever used its SSH invite may be paired under another
    /// device too, and stays so.
    pub(super) fn new(device_id: &str, label: Option<String>, servers: Vec<AskedServer>) -> Self {
        let now = crate::dure_backend_transport::now_ms();
        Self {
            device_id: device_id.to_string(),
            pairings: label.is_none().then(Vec::new),
            label,
            // Without a clock no other pairing is from before.
            removed_at_ms: now
                .ok()
                .and_then(|now| u64::try_from(now).ok())
                .unwrap_or_default(),
            servers,
            ..Self::default()
        }
    }

    pub(super) fn code(device_id: &str) -> Self {
        Self::new(device_id, None, Vec::new())
    }

    /// The servers that keep a key of it. One that holds the phone too is named
    /// once.
    fn leaves_keys(&mut self, failures: Vec<PairingRevokeFailure>) {
        for PairingRevokeFailure {
            name,
            failure,
            connection_only,
        } in failures
        {
            if connection_only {
                if !self.connections.contains(&name) {
                    self.connections.push(name);
                }
                continue;
            }
            match self.left.iter_mut().find(|server| server.name == name) {
                Some(server) => server.holds_key = true,
                None => self.left.push(LeftServer {
                    name,
                    failure: shortened(&failure),
                    holds_key: true,
                    profile_id: None,
                }),
            }
        }
    }

    /// Whether the last try left a key at the server `name`.
    pub(super) fn keeps_key(&self, name: &str) -> bool {
        self.left
            .iter()
            .any(|one| one.holds_key && one.name == name)
    }

    /// Something the person has not read yet, though nothing is left to do.
    fn has_news(&self) -> bool {
        !self.connections.is_empty() || !self.taken.is_empty()
    }

    fn is_done(&self) -> bool {
        self.cut == Some(Cut::Saved)
            && self.servers.is_empty()
            && self.left.is_empty()
            && self.unsure.is_none()
    }
}

impl<'a> RemovedPhones<'a> {
    pub(super) fn new(directory: Result<PathBuf, String>, unwritten: &'a Unwritten) -> Self {
        let kept =
            |directory: PathBuf| Kept::new(&directory, FILE, "the phones still being removed");
        Self {
            kept: directory.map(kept),
            unwritten,
            looks_again: false,
        }
    }

    /// In an app that runs for `age`.
    pub(super) fn in_run_of(mut self, age: Duration) -> Self {
        self.looks_again = age < INVITED_FOR;
        self
    }

    fn kept(&self) -> Result<&Kept<Listed>, String> {
        self.kept.as_ref().map_err(Clone::clone)
    }

    /// Their device ids, the oldest first.
    pub(super) fn ids(&self) -> Vec<String> {
        ids_of(self.all(&self.lock()))
    }

    pub(super) fn waiting(&self, id: &str) -> Vec<String> {
        self.all(&self.lock())
            .into_iter()
            .filter(|p| p.waiting_for_record.as_deref() == Some(id))
            .map(|p| p.device_id)
            .collect()
    }

    /// The phones whose `record` has not answered yet, each once.
    pub(super) fn waited_for(&self) -> std::collections::BTreeSet<String> {
        self.all(&self.lock())
            .into_iter()
            .filter_map(|p| p.waiting_for_record)
            .collect()
    }

    /// A failed write here must stop record, even if the app could remember
    /// the removal for this run.
    pub(super) fn wait_for_record(&self, id: &str, new: &str) -> Result<(), String> {
        let guard = self.lock();
        if self.all(&guard).iter().any(|p| p.device_id == new) {
            return Err("The removal ID is already in use".into());
        }
        let mut phone = RemovedPhone::code(new);
        phone.waiting_for_record = Some(id.into());
        self.kept()?.change(|listed| listed.phones.push(phone))
    }

    /// A positive answer fences every older try, and so does the phone leaving
    /// the list: nothing records for it any more. Only the ID explicitly
    /// returned unused can be forgotten without looking it up in Hmux.
    pub(super) fn answered(&self, id: &str, unused: Option<&str>) -> Result<Vec<String>, String> {
        let _guard = self.lock();
        let mut ready = Vec::new();
        self.kept()?.change(|listed| {
            listed.phones.retain_mut(|phone| {
                if phone.waiting_for_record.as_deref() != Some(id) {
                    return true;
                }
                if Some(phone.device_id.as_str()) == unused {
                    return false;
                }
                phone.waiting_for_record = None;
                phone.cut = Some(Cut::Saved);
                ready.push(phone.device_id.clone());
                true
            });
        })?;
        Ok(ready)
    }

    /// What Settings lists of them. `knows` says whether Dure still has a
    /// backend profile.
    ///
    /// One that only servers are left to ask for of which nothing says that they
    /// hold it goes on quietly, and so does a code until a server keeps
    /// something of it.
    pub(super) fn listed(&self, knows: impl Fn(&str) -> bool) -> Vec<Removal> {
        let unwritten = self.lock();
        let phones = self.all(&unwritten).into_iter();
        phones
            .filter(|phone| phone.waiting_for_record.is_none())
            .filter_map(|phone| {
                let saved = phone.cut != Some(Cut::Unsaved)
                    && !unwritten.iter().any(|one| one.device_id == phone.device_id);
                let first = !phone.asked && phone.label.is_some();
                let shown = phone.cut.is_none()
                    || first
                    || !phone.left.is_empty()
                    || phone.has_news()
                    || phone.unsure.is_some()
                    || !saved;
                let gone = |server: &LeftServer| {
                    let profile = server.profile_id.as_deref();
                    !server.holds_key && profile.is_some_and(|id| !knows(id))
                };
                shown.then(|| Removal {
                    left: phone
                        .left
                        .into_iter()
                        .map(|server| LeftOn {
                            gone: gone(&server),
                            name: server.name,
                            failure: server.failure,
                        })
                        .collect(),
                    saved,
                    connections: phone.connections,
                    taken: phone.taken,
                    device_id: phone.device_id,
                    label: phone.label,
                    cut: phone.cut.is_some(),
                    unsure: phone.unsure,
                })
            })
            .collect()
    }

    /// Nothing more is tried for it.
    pub(super) fn drop(&self, device_id: &str) -> Result<(), String> {
        let mut unwritten = self.lock();
        unwritten.retain(|phone| phone.device_id != device_id);
        // Without a folder none was ever written down.
        let Ok(kept) = &self.kept else {
            return Ok(());
        };
        kept.change(|listed| listed.phones.retain(|phone| phone.device_id != device_id))
    }

    pub(super) fn get(&self, device_id: &str) -> Option<RemovedPhone> {
        let phones = self.all(&self.lock());
        phones
            .into_iter()
            .find(|phone| phone.device_id == device_id)
    }

    /// Writes `phone` down before it is cut off. One that is being removed
    /// already keeps what is known of it.
    pub(super) fn begin(&self, phone: RemovedPhone) {
        let mut unwritten = self.lock();
        let phones = self.all(&unwritten);
        if !phones.iter().any(|one| one.device_id == phone.device_id) {
            self.write(&mut unwritten, phone);
        }
    }

    /// A hub said that the phone gets in here no more.
    pub(super) fn is_cut(&self, device_id: &str, cut: Cut) {
        self.update(device_id, |phone| phone.cut = Some(cut));
    }

    pub(super) fn available(&self, id: &str) -> bool {
        let guard = self.lock();
        !guard.iter().any(|p| p.device_id == id)
            && self
                .kept()
                .and_then(Kept::read)
                .is_ok_and(|listed| !listed.phones.iter().any(|p| p.device_id == id))
    }

    pub(super) fn is_written(&self, device_id: &str) -> bool {
        let unwritten = self.lock();
        !unwritten.iter().any(|phone| phone.device_id == device_id)
    }

    /// Changes it while it is still being removed: the person may have stopped
    /// that meanwhile. Returns whether it was there to change, which a failed
    /// read can't say.
    pub(super) fn update(&self, device_id: &str, change: impl FnOnce(&mut RemovedPhone)) -> bool {
        let mut unwritten = self.lock();
        let phones = self.all(&unwritten);
        let mut phones = phones.into_iter();
        let Some(mut phone) = phones.find(|phone| phone.device_id == device_id) else {
            return false;
        };
        change(&mut phone);
        self.write(&mut unwritten, phone);
        true
    }

    /// All of them, also what still waits for its record. Unlike the other
    /// reads, this one says when it failed.
    pub(super) fn read(&self) -> Result<Vec<RemovedPhone>, String> {
        self.try_all(&self.lock())
    }

    /// The removal `device_id`, and the device ids of all. None only where it is
    /// over: a try that took a failed read for that would end with the keys still
    /// there.
    pub(super) fn for_a_try(
        &self,
        device_id: &str,
    ) -> Result<Option<(RemovedPhone, Vec<String>)>, String> {
        let unwritten = self.lock();
        let phones = match self.try_all(&unwritten) {
            // This run of the app knows of it without the file.
            Err(error) if unwritten.iter().any(|one| one.device_id == device_id) => {
                eprintln!("[hub] {error}");
                unwritten.to_vec()
            }
            phones => phones?,
        };
        let phone = phones.iter().find(|one| one.device_id == device_id);
        Ok(phone.cloned().map(|phone| (phone, ids_of(phones))))
    }

    /// As [`Self::update`], for each of them. Returns whether they could be read.
    pub(super) fn update_all(&self, mut change: impl FnMut(&mut RemovedPhone)) -> bool {
        let mut unwritten = self.lock();
        let (phones, all) = match self.try_all(&unwritten) {
            Ok(phones) => (phones, true),
            Err(error) => {
                eprintln!("[hub] {error}");
                (unwritten.to_vec(), false)
            }
        };
        for before in phones {
            let mut phone = before.clone();
            change(&mut phone);
            if phone != before {
                self.write(&mut unwritten, phone);
            }
        }
        all
    }

    /// Held for each change, so the two places never tell two stories.
    fn lock(&self) -> std::sync::MutexGuard<'a, Vec<RemovedPhone>> {
        let Unwritten(phones) = self.unwritten;
        phones.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn all(&self, unwritten: &[RemovedPhone]) -> Vec<RemovedPhone> {
        self.try_all(unwritten).unwrap_or_else(|error| {
            eprintln!("[hub] {error}");
            unwritten.to_vec()
        })
    }

    fn try_all(&self, unwritten: &[RemovedPhone]) -> Result<Vec<RemovedPhone>, String> {
        let written = self.kept().and_then(Kept::read)?;
        let newer = |phone: &RemovedPhone| {
            !unwritten
                .iter()
                .any(|other| other.device_id == phone.device_id)
        };
        let mut phones: Vec<_> = written.phones.into_iter().filter(newer).collect();
        phones.extend_from_slice(unwritten);
        Ok(phones)
    }

    fn write(&self, unwritten: &mut Vec<RemovedPhone>, phone: RemovedPhone) {
        unwritten.retain(|other| other.device_id != phone.device_id);
        let written = self.kept().and_then(|kept| {
            kept.change(|Listed { phones }| {
                match phones
                    .iter_mut()
                    .find(|other| other.device_id == phone.device_id)
                {
                    Some(before) => *before = phone.clone(),
                    None => phones.push(phone.clone()),
                }
            })
        });
        if let Err(error) = written {
            eprintln!("[hub] {error}");
            unwritten.push(phone);
        }
    }
}

/// The device ids of those that no longer wait for their record.
fn ids_of(phones: Vec<RemovedPhone>) -> Vec<String> {
    let phones = phones.into_iter();
    phones
        .filter(|phone| phone.waiting_for_record.is_none())
        .map(|phone| phone.device_id)
        .collect()
}

/// Remove `phone` from this computer with `cut`, whose answer this returns.
/// What is left to do for it is written down before.
///
/// Without an answer it may still get in, or no more: it stays on record, and
/// [`attempt`] goes on.
pub(super) async fn remove<F>(
    removed: &RemovedPhones<'_>,
    phone: RemovedPhone,
    cut: F,
) -> Result<(), String>
where
    F: Future<Output = Result<Cut, String>>,
{
    let device_id = phone.device_id.clone();
    removed.begin(phone);
    let answer = cut.await;
    if let Ok(cut) = answer {
        removed.is_cut(&device_id, cut);
    }
    answer.map(drop)
}

/// Hand over a code the hub answered for with `outcome`, and return whether
/// something of it may be left.
///
/// The SSH invite in its QR works without the code. Whoever used only the
/// invite has keys on the person's servers and is on no list, so a code nobody
/// redeemed, also one the hub has dropped since, takes those keys back.
pub(super) fn settle_code(
    invites: &impl SshInvites,
    removed: &RemovedPhones<'_>,
    device_id: &str,
    outcome: Withdrawal,
    invited: Option<bool>,
) -> bool {
    // A missing record and Gone together mean a previous call settled it.
    // A live code with a lost record may still have given a key.
    let left = invites.takes_keys()
        && outcome != Withdrawal::Redeemed
        && invited.map_or(outcome == Withdrawal::Withdrawn, |invited| {
            invited || invites.recording()
        });
    if left {
        removed.begin(RemovedPhone::code(device_id));
        // A code is in no list, so there is nothing to save.
        removed.is_cut(device_id, Cut::Saved);
    }
    // Until this is written down, the open code stands for it at the next start.
    if removed.is_written(device_id) {
        if let Err(error) = invites.close_code(device_id) {
            eprintln!("[hub] {error}");
        }
    }
    left
}

/// Who wants a try.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asks {
    /// It goes on by itself.
    TheApp,
    ThePerson,
}

/// How a try went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tried {
    /// There is nothing left to do.
    Done,
    /// A server did not give it up, or it looks once more.
    Later,
    /// It may still get in here, at once or after the hub starts again, or none
    /// of this could be written down.
    Soon,
}

/// Go on removing the phone `device_id`: `cut` first, as the app may have
/// stopped before it, and then its servers. `computer` is this computer's
/// certificate, if it has one.
pub(super) async fn attempt(
    hubs: &impl Hubs,
    removed: &RemovedPhones<'_>,
    device_id: &str,
    asks: Asks,
    cut: impl Future<Output = Result<Cut, String>>,
    computer: impl Future<Output = Result<Option<String>, String>>,
) -> Tried {
    let phone = match removed.for_a_try(device_id) {
        Ok(Some((phone, _))) => phone,
        Ok(None) => return Tried::Done,
        // It was not cut off in this try, so this doesn't wait for long.
        Err(error) => {
            eprintln!("[hub] {error}");
            return Tried::Soon;
        }
    };
    if phone.waiting_for_record.is_some() {
        return Tried::Done;
    }
    // Before its turn: another one's servers may take their time.
    match cut.await {
        Ok(cut) => removed.is_cut(device_id, cut),
        Err(error) => {
            eprintln!("[hub] Could not ask the phone hub to remove a phone: {error}");
            // It let go of the phone before, and the servers need no hub here.
            if phone.cut.is_none() {
                return Tried::Soon;
            }
        }
    }
    let is_saved = || {
        let phone = removed.get(device_id);
        let cut = phone.is_none_or(|phone| phone.cut == Some(Cut::Saved));
        cut && removed.is_written(device_id)
    };
    // Tried within seconds, which no server that was asked already should hear.
    if phone.asked && asks == Asks::TheApp && !is_saved() {
        return Tried::Soon;
    }
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _turn = ONE_AT_A_TIME.lock().await;
    let mut phone = match removed.for_a_try(device_id) {
        Ok(Some((phone, _))) => phone,
        Ok(None) => return Tried::Done,
        Err(error) => {
            eprintln!("[hub] {error}");
            return Tried::Later;
        }
    };
    ask_servers(hubs, &mut phone, computer).await;
    let again = take_keys(&hubs.invites(), removed, &mut phone).await;
    phone.asked = true;
    let done = phone.is_done() && !again;
    let mut needs_acknowledgement = false;
    removed.update(device_id, |before| {
        // A server may have been turned on during this try.
        phone.later = std::mem::take(&mut before.later);
        phone.taken = std::mem::take(&mut before.taken);
        needs_acknowledgement = phone.has_news();
        *before = phone;
    });
    match (done, is_saved()) {
        (_, false) => Tried::Soon,
        (false, true) => Tried::Later,
        // Only where this computer has an SSH side.
        (true, true) if removed.looks_again && hubs.invites().takes_keys() => Tried::Later,
        (true, true) if needs_acknowledgement => Tried::Done,
        (true, true) => {
            if let Err(error) = removed.drop(device_id) {
                eprintln!("[hub] {error}");
            }
            Tried::Done
        }
    }
}

/// Have the servers whose own hub may hold `phone` give it up.
async fn ask_servers(
    hubs: &impl Hubs,
    phone: &mut RemovedPhone,
    computer: impl Future<Output = Result<Option<String>, String>>,
) {
    let mut unasked = None;
    if phone.computer.is_none() && !phone.servers.is_empty() {
        match computer.await {
            Ok(Some(certificate)) => phone.computer = Some(certificate),
            // It never drew a server's code.
            Ok(None) => phone.servers.clear(),
            Err(error) => unasked = Some(error),
        }
    }
    let servers = std::mem::take(&mut phone.servers);
    let left = match (&phone.computer, unasked) {
        (_, Some(error)) => servers
            .into_iter()
            .map(|server| (server, error.clone()))
            .collect(),
        (Some(computer), None) => {
            let device_id = &phone.device_id;
            leave_servers(hubs, computer, device_id, &servers, SERVERS_LEFT_WITHIN).await
        }
        (None, None) => Vec::new(),
    };
    phone.left.clear();
    for (server, failure) in left {
        if server.holds {
            phone.left.push(LeftServer {
                name: server.name.clone(),
                failure: shortened(&failure),
                holds_key: false,
                profile_id: Some(server.profile_id.clone()),
            });
        } else if !hubs.knows_host(&server.profile_id) {
            // Nothing said that it holds the phone, and it can't be asked again.
            continue;
        }
        phone.servers.push(server);
    }
}

/// Take back the keys `phone` has on servers. Returns whether its own record has
/// to go later, though no server is left that it names.
async fn take_keys(
    invites: &impl SshInvites,
    removed: &RemovedPhones<'_>,
    phone: &mut RemovedPhone,
) -> bool {
    phone.unsure = None;
    if !invites.takes_keys() {
        phone.pairings = Some(Vec::new());
        return false;
    }
    let device_id = phone.device_id.clone();
    if phone.pairings.is_none() {
        match invites.pairings(&device_id, phone.removed_at_ms).await {
            Ok(mut pairings) => {
                // Hmux knows all pairings of the key, including terminal
                // pairings. Only a pending set-aside must wait for its own
                // removal, which record releases when it answers.
                let removals = removed.all(&removed.lock());
                pairings.retain(|id| {
                    *id != device_id
                        && !removals
                            .iter()
                            .any(|p| p.device_id == *id && p.waiting_for_record.is_some())
                });
                // Before its own goes, whose record says which phone it is.
                let noted = removed.update(&device_id, |before| {
                    before.pairings = Some(pairings.clone());
                });
                if !noted {
                    phone.unsure = Some("Could not save which server keys are left".into());
                    return false;
                }
                phone.pairings = Some(pairings);
            }
            Err(error) => phone.unsure = Some(shortened(&error)),
        }
    }
    if phone.pairings.is_none() {
        return false;
    }
    // Its own with the invite, which may still wait.
    let answers = [
        invites.take_back(&device_id, false).await,
        invites.revoke(phone, false).await,
    ];
    let mut later = false;
    for answer in answers {
        match answer {
            Ok(Taken { left, again }) => {
                phone.leaves_keys(left);
                later |= again;
            }
            Err(error) => phone.unsure = Some(shortened(&error)),
        }
    }
    later
}

fn shortened(reason: &str) -> String {
    match reason.char_indices().nth(LONGEST_REASON) {
        Some((end, _)) => format!("{}…", &reason[..end]),
        None => reason.to_string(),
    }
}

/// Stop removing the phone `device_id`. It stays off this computer, and a server
/// that could not be reached may still let it in. Not before the hub saved the
/// cut: these tries are what saves it.
pub(super) async fn stop(
    invites: &impl SshInvites,
    removed: &RemovedPhones<'_>,
    device_id: &str,
) -> Result<(), String> {
    let Some(phone) = removed.get(device_id) else {
        return Ok(());
    };
    if phone.waiting_for_record.is_some() || phone.cut != Some(Cut::Saved) {
        return Err("The phone connection has not saved the removal yet".into());
    }
    // Acknowledging a warning only clears it. The next try ends the removal.
    if phone.has_news() && phone.left.is_empty() && phone.unsure.is_none() {
        removed.update(device_id, |phone| {
            phone.connections.clear();
            phone.taken.clear();
        });
        return Ok(());
    }
    if invites.takes_keys() && !(phone.asked && phone.is_done()) {
        // While it is on record, which says what was turned on since.
        for answer in [
            invites.take_back(device_id, true).await,
            invites.revoke(&phone, true).await,
        ] {
            if let Err(error) = answer {
                eprintln!("[hub] Could not forget a removed phone's keys: {error}");
            }
        }
        let now = removed.get(device_id).unwrap_or_default();
        if now.taken != phone.taken {
            // The person has not read this yet, and it is all that is left.
            removed.update(device_id, |phone| {
                phone.asked = true;
                phone.pairings = Some(Vec::new());
                phone.servers.clear();
                phone.left.clear();
                phone.connections.clear();
                phone.unsure = None;
            });
            return Ok(());
        }
    }
    removed.drop(device_id)
}

/// How long [`Tried::Soon`] waits for the next try, first and at most.
const SOON: (Duration, Duration) = (Duration::from_secs(1), Duration::from_secs(60));

/// Go on after `tried` with `attempt` until nothing is left to do. `later` is how
/// long [`Tried::Later`] waits, first and at most, and `pause` waits.
pub(super) async fn until_done<A, P>(
    mut tried: Tried,
    later: (Duration, Duration),
    mut attempt: impl FnMut() -> A,
    mut pause: impl FnMut(Duration) -> P,
) where
    A: Future<Output = Tried>,
    P: Future<Output = ()>,
{
    let (mut soon, mut later, most) = (SOON.0, later.0, later.1);
    loop {
        let wait = match tried {
            Tried::Done => return,
            Tried::Soon => {
                let wait = soon;
                soon = (soon * 2).min(SOON.1);
                wait
            }
            Tried::Later => {
                let wait = later;
                later = (later * 2).min(most);
                wait
            }
        };
        pause(wait).await;
        tried = attempt().await;
    }
}

#[cfg(test)]
#[path = "removed_phones_tests.rs"]
pub(super) mod tests;
