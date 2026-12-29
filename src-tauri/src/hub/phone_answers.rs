//! Whether a paired phone may answer for the person, as they choose on the main
//! window's card.
//!
//! For a phone of this computer only this app writes it, to the phone's own entry
//! of the device list, where the hub reads it for each connection
//! (`dure_phone_hub::devices`). The backend takes no such request, and neither do
//! the CLI's control server and the phones themselves.
//!
//! A full Host's own hub has no app beside it. It takes the answer from its
//! backend's `phone_hub.phone_answers`, signed by this app with a key it made for
//! that ([`AppKey`]). It goes by the key that this app put there over SSH
//! (`host_key.rs`). The answers about folders on a server are signed the same way
//! (`crate::folder_trust::server`).

use super::backend_hub::BackendHubError;
use super::host_hub::{HostHub, HostHubFailure};
use super::host_key;
use super::kept::Kept;
use super::server_ids::{self, PinnedId};
use crate::dure_backend_transport::{DureBackendTransportState, OneMachine};
use crate::team::AppKey;
use dure_phone_hub::devices::{DeviceRegistry, PairedDevice, HOME_DIRECTORY};
use dure_phone_hub::signed_answers::signed_bytes;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::future::Future;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use tauri::Manager as _;

/// The phones whose codes this app drew, so the card can say where a phone came
/// from. The list of the backend can't say so: others may have asked it for one.
const DRAWN_FILE: &str = "hub-drawn-phones.json";
/// A code is drawn each time the pairing page opens. The oldest go first, and the
/// card then warns about a phone it could have named.
const DRAWN_KEPT: usize = 256;

pub(super) struct DrawnPhones(Kept<Drawn>);

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Drawn {
    device_ids: Vec<String>,
}

/// A paired phone as the windows list it.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ListedPhone {
    #[serde(flatten)]
    phone: PairedDevice,
    /// Whether this app drew its code.
    drawn_here: bool,
}

impl DrawnPhones {
    pub(super) fn new(directory: &Path) -> Self {
        Self(Kept::new(directory, DRAWN_FILE, "the phones paired here"))
    }

    pub(super) fn add(&self, device_id: &str) -> Result<(), String> {
        self.0.change(|Drawn { device_ids }| {
            device_ids.push(device_id.to_string());
            let old = device_ids.len().saturating_sub(DRAWN_KEPT);
            device_ids.drain(..old);
        })
    }

    /// A list that can't be read names no phone.
    pub(super) fn listed(&self, phones: Vec<PairedDevice>) -> Vec<ListedPhone> {
        let drawn = self.0.read().unwrap_or_default().device_ids;
        let phones = phones.into_iter();
        phones
            .map(|phone| ListedPhone {
                drawn_here: drawn.contains(&phone.device_id),
                phone,
            })
            .collect()
    }
}

/// The person pressed Allow, or Don't allow, for the phone `device_id`.
#[tauri::command]
pub(crate) async fn hub_phone_answers<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    device_id: String,
    allow: bool,
) -> Result<(), String> {
    crate::folder_trust::main_window_only(&window, "hub_phone_answers")?;
    tauri::async_runtime::spawn_blocking(move || {
        let (dure_home, _) = crate::app_home::app_root_resolution()?;
        decide(
            &DeviceRegistry::new(&dure_home.join(HOME_DIRECTORY)),
            &device_id,
            allow,
        )
    })
    .await
    .map_err(|error| format!("hub_phone_answers_failed: {error}"))?
}

/// The key this app signs its answers for Hosts with.
const SIGNER_FILE: &str = "hub-answers-signer.json";

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct Signer {
    /// Its public half, by the class of the store that keeps the other: a
    /// development build never asks for a release's key.
    keys: BTreeMap<String, String>,
    /// When the last answer was signed. A Host takes only a newer one, also where
    /// this computer's clock was set back.
    last_at_ms: u64,
    /// The same for the answers about folders, which a server takes only near the
    /// time on its own clock.
    last_folder_at_ms: u64,
}

/// Also as the requests that carry one name it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignedAnswer {
    pub(crate) at_ms: u64,
    pub(crate) key: String,
    pub(crate) signature: String,
}

/// What a Host's backend refuses with while no app's key is there.
const NO_KEY: &str = "phone_answers_no_key";

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| u64::try_from(since.as_millis()).unwrap_or(0))
}

static MAKING: Mutex<()> = Mutex::new(());

fn signer(app_data: &Path) -> Kept<Signer> {
    Kept::new(app_data, SIGNER_FILE, "the key for servers' phones")
}

/// This app's key, made and written down where it has none.
fn app_key(app_data: &Path) -> Result<AppKey, String> {
    // Of two that find none at once, both go by the one that is made.
    let _one_at_a_time = MAKING.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = signer(app_data);
    let known = kept.read()?.keys;
    let key = AppKey::open_or_make(app_data, |class| known.get(class).cloned())
        .map_err(|error| error.to_string())?;
    kept.change(|signer| {
        signer.keys.insert(key.kept_as(), key.public());
    })?;
    Ok(key)
}

/// This app has just set up or updated the backend `profile_id` reaches: put its
/// key there, unless another app's is there. Where that fails, the first answer
/// about a phone there does it.
pub(crate) async fn put_key_on_host(app: &tauri::AppHandle, profile_id: &str) {
    let put = async {
        let app_data = super::commands::hub_root(app).map_err(unprepared)?;
        let machine = machine(app, profile_id).await?;
        let pinned = pin_ids(app, (profile_id, &machine)).await;
        put_key(&app_data, &machine, false, &|| Ok(()))
            .await
            .and(pinned)
    };
    if let Err(failure) = put.await {
        eprintln!(
            "[hub] a server is not ready for this app's answers: {}",
            failure.message
        );
    }
}

/// Pin the IDs that the server this app has just set up goes by.
async fn pin_ids(
    app: &tauri::AppHandle,
    (profile_id, machine): (&str, &OneMachine),
) -> Result<(), HostHubFailure> {
    let app_data = super::commands::hub_root(app).map_err(unprepared)?;
    let pin = |id| server_ids::pin_at_set_up(&app_data, (profile_id, machine), &[id]);
    HostHub::through(machine).each_id(pin).await
}

/// Run `work`, which the system's keychain may hold up, off the async runtime.
async fn in_the_keystore<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
}

fn unprepared(why: String) -> HostHubFailure {
    HostHubFailure::new("host_hub_computer_not_ready", why)
}

pub(crate) async fn machine<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    profile_id: &str,
) -> Result<OneMachine, HostHubFailure> {
    let backends = app
        .try_state::<DureBackendTransportState>()
        .ok_or_else(|| {
            HostHubFailure::new("backend_transport_unavailable", "this app has no backend")
        })?;
    let machine = backends.one_machine(profile_id).await;
    machine.map_err(|error| BackendHubError::from_transport(&error).into())
}

/// How far a server lets the time of an answer about a folder be from its own.
const FOLDER_ANSWER_MS: u64 = 5 * 60 * 1000;

impl Signer {
    /// When an answer about a phone that is given `now_ms` counts as given.
    fn phone_answer_at(&mut self, now_ms: u64) -> u64 {
        self.last_at_ms = now_ms.max(self.last_at_ms + 1);
        self.last_at_ms
    }

    /// The same for one about a folder. No server took one from further ahead, so
    /// that one doesn't count: this computer's clock was wrong then.
    fn folder_answer_at(&mut self, now_ms: u64) -> u64 {
        let last = self.last_folder_at_ms;
        self.last_folder_at_ms = if last > now_ms + FOLDER_ANSWER_MS {
            now_ms
        } else {
            now_ms.max(last + 1)
        };
        self.last_folder_at_ms
    }
}

/// Sign what the person answered: `bytes`, by when it counts as given (`at`).
fn sign(
    app_data: &Path,
    server: &PinnedId,
    at: impl FnOnce(&mut Signer) -> u64,
    bytes: impl FnOnce(&str, u64) -> Vec<u8>,
) -> Result<SignedAnswer, String> {
    let key = app_key(app_data)?;
    let mut at_ms = 0;
    signer(app_data).change(|signer| at_ms = at(signer))?;
    let signature = key
        .sign(&bytes(server.as_str(), at_ms))
        .map_err(|error| error.to_string())?;
    Ok(SignedAnswer {
        at_ms,
        key: key.public(),
        signature,
    })
}

/// The person pressed Allow, or Don't allow, for a phone of the full Host that
/// the backend profile `profile_id` reaches. With `replace`, the card said that the
/// Host goes by another app, and they chose this one instead.
#[tauri::command]
pub(crate) async fn hub_host_phone_answers<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    profile_id: String,
    device_id: String,
    allow: bool,
    replace: bool,
) -> Result<(), HostHubFailure> {
    crate::folder_trust::main_window_only(&window, "hub_host_phone_answers")
        .map_err(|why| HostHubFailure::new("full_window_required", why))?;
    let app = window.app_handle();
    let app_data = super::commands::hub_root(app).map_err(unprepared)?;
    let machine = machine(app, &profile_id).await?;
    let hub = HostHub::through(&machine);
    let answer = || {
        hub.decide_answers(&device_id, allow, |server_id| {
            let (app_data, device_id) = (app_data.clone(), device_id.clone());
            let server = (profile_id.as_str(), &machine);
            let pinned = server_ids::may_sign_for(&app_data, server, server_ids::PHONES, server_id);
            async move {
                let server = pinned?;
                let sign = move || {
                    let at = |signer: &mut Signer| signer.phone_answer_at(now_ms());
                    sign(&app_data, &server, at, |server, at_ms| {
                        signed_bytes(server, &device_id, allow, at_ms)
                    })
                };
                in_the_keystore(sign).await.map_err(unprepared)
            }
        })
    };
    let put = || put_key(&app_data, &machine, replace, &|| Ok(()));
    answer_with_key((replace, NO_KEY), &|| Ok(()), answer, put).await
}

/// [`in_the_keystore`], and then only while `may` still allows what comes next: the
/// keychain can hold this up for long.
async fn in_the_keystore_while<T: Send + 'static>(
    may: &impl Fn() -> Result<(), HostHubFailure>,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, HostHubFailure> {
    let done = in_the_keystore(work).await.map_err(unprepared)?;
    may().map(|()| done)
}

async fn put_key(
    app_data: &Path,
    machine: &OneMachine,
    replace: bool,
    may: &impl Fn() -> Result<(), HostHubFailure>,
) -> Result<(), HostHubFailure> {
    let app_data = app_data.to_owned();
    let key = move || app_key(&app_data).map(|key| key.public());
    let key = in_the_keystore_while(may, key).await?;
    host_key::put(machine, &key, replace).await
}

/// Sign the person's answer about a folder for the server `machine` (`bytes`, by its
/// ID and when it counts as given), and `send` it. The server refuses with `no_key` while no
/// app's key is there. The caller has checked that the person gave it, and `may`
/// says so again right before anything is written there or signed.
pub(crate) async fn answer_server<R, S>(
    app: &tauri::AppHandle<R>,
    (profile_id, machine): (&str, &OneMachine),
    (replace, no_key): (bool, &str),
    may: impl Fn() -> Result<(), HostHubFailure>,
    bytes: impl Fn(&str, u64) -> Vec<u8> + Clone + Send + 'static,
    send: impl Fn(SignedAnswer) -> S,
) -> Result<(), HostHubFailure>
where
    R: tauri::Runtime,
    S: Future<Output = Result<(), HostHubFailure>>,
{
    let app_data = super::commands::hub_root(app).map_err(unprepared)?;
    let id = HostHub::through(machine).backend_id().await?;
    let server = (profile_id, machine);
    let server = server_ids::may_sign_for(&app_data, server, server_ids::BACKEND, id)?;
    let answer = || async {
        let (app_data, server, bytes) = (app_data.clone(), server.clone(), bytes.clone());
        let at = |signer: &mut Signer| signer.folder_answer_at(now_ms());
        let sign = move || sign(&app_data, &server, at, bytes);
        send(in_the_keystore_while(&may, sign).await?).await
    };
    let put = || put_key(&app_data, machine, replace, &may);
    answer_with_key((replace, no_key), &may, answer, put).await
}

/// Signs `bytes` for `machine` with this app's key, installing or replacing
/// the key on the server first when requested.
pub(crate) async fn sign_server_bytes<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    (profile_id, machine): (&str, &OneMachine),
    install_key: bool,
    replace: bool,
    bytes: impl Fn(&str, u64) -> Vec<u8> + Send + 'static,
) -> Result<SignedAnswer, HostHubFailure> {
    let app_data = super::commands::hub_root(app).map_err(unprepared)?;
    let id = HostHub::through(machine).backend_id().await?;
    let server = (profile_id, machine);
    let server = server_ids::may_sign_for(&app_data, server, server_ids::BACKEND, id)?;
    if install_key || replace {
        put_key(&app_data, machine, replace, &|| Ok(())).await?;
    }
    let at = |signer: &mut Signer| signer.folder_answer_at(now_ms());
    let work = move || sign(&app_data, &server, at, bytes);
    in_the_keystore(work).await.map_err(unprepared)
}

/// Give `answer`, after `put` put this app's key there where the person replaces
/// another's, or where the Host has none, which it refuses with `no_key`: its
/// backend was set up before an app did. Each of them only while `may` allows it.
async fn answer_with_key<A, P>(
    (replace, no_key): (bool, &str),
    may: &impl Fn() -> Result<(), HostHubFailure>,
    answer: impl Fn() -> A,
    put: impl FnOnce() -> P,
) -> Result<(), HostHubFailure>
where
    A: Future<Output = Result<(), HostHubFailure>>,
    P: Future<Output = Result<(), HostHubFailure>>,
{
    may()?;
    if !replace {
        match answer().await {
            Err(failure) if failure.code == no_key => {}
            answered => return answered,
        }
    }
    may()?;
    put().await?;
    may()?;
    answer().await
}

fn decide(phones: &DeviceRegistry, device_id: &str, allow: bool) -> Result<(), String> {
    let failed = |error| format!("hub_phone_answers_failed: {error}");
    // Looked at first: a home without phones gets no lock file from here.
    let paired = phones.load().map_err(failed)?;
    let paired = paired.iter().any(|phone| phone.device_id == device_id);
    if paired && phones.decide_answers(device_id, allow).map_err(failed)? {
        return Ok(());
    }
    Err("hub_phone_answers_refused: this phone is no longer paired".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_is_named_as_drawn_here_only_when_this_app_drew_its_code() {
        let home = tempfile::tempdir().unwrap();
        let phones = DeviceRegistry::new(home.path());
        let (here, elsewhere) = (
            phones.register("Phone".into()).unwrap().device_id,
            phones.register("Phone".into()).unwrap().device_id,
        );
        let listed = || {
            let listed = DrawnPhones::new(home.path()).listed(phones.list(None).unwrap());
            serde_json::to_value(listed).unwrap()
        };
        assert_eq!(listed()[0]["drawn_here"], false);
        DrawnPhones::new(home.path()).add(&here).unwrap();
        assert_eq!(listed()[0]["device_id"], here);
        assert_eq!(listed()[0]["drawn_here"], true);
        assert_eq!(listed()[1]["device_id"], elsewhere);
        assert_eq!(listed()[1]["drawn_here"], false);
        for drawn in 0..DRAWN_KEPT {
            DrawnPhones::new(home.path())
                .add(&format!("device_{drawn}"))
                .unwrap();
        }
        assert_eq!(listed()[0]["drawn_here"], false, "the oldest went");
    }

    /// What was done, in order, where the Host answers with `codes` ("" for yes).
    async fn done(replace: bool, codes: &[&'static str], put: &'static str) -> (String, String) {
        done_while(usize::MAX, replace, codes, put).await
    }

    /// The same where the answer counts for as many steps as `allowed`.
    async fn done_while(
        allowed: usize,
        replace: bool,
        codes: &[&'static str],
        put: &'static str,
    ) -> (String, String) {
        let done = std::sync::Mutex::new((String::new(), codes.iter()));
        let said = |code: &str| match code {
            "" => Ok(()),
            code => Err(HostHubFailure::new(code, "")),
        };
        let answer = || async {
            let mut done = done.lock().unwrap();
            done.0.push_str("answer ");
            said(done.1.next().unwrap())
        };
        let place = || async {
            done.lock().unwrap().0.push_str("put ");
            said(put)
        };
        let left = std::sync::Mutex::new(allowed);
        let may = || {
            let mut left = left.lock().unwrap();
            *left = left
                .checked_sub(1)
                .ok_or_else(|| said("ended").unwrap_err())?;
            Ok(())
        };
        let ended = answer_with_key((replace, NO_KEY), &may, answer, place).await;
        let did = done.lock().unwrap().0.trim().to_owned();
        (
            did,
            ended.err().map_or(String::new(), |failure| failure.code),
        )
    }

    /// A phone that the person took their word back from meanwhile neither puts the
    /// key there nor has another answer signed.
    #[tokio::test]
    async fn nothing_more_is_done_once_the_answer_no_longer_counts() {
        for (allowed, did) in [
            (0, ""),
            (1, "answer"),
            (2, "answer put"),
            (3, "answer put answer"),
        ] {
            let codes = [NO_KEY, ""];
            let ended = if allowed < 3 { "ended" } else { "" };
            assert_eq!(
                done_while(allowed, false, &codes, "").await,
                (did.to_owned(), ended.to_owned())
            );
        }
    }

    #[tokio::test]
    async fn a_permission_that_ends_while_the_keychain_asks_stops_what_comes_next() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let ended = Arc::new(AtomicBool::new(false));
        let may = || match ended.load(Ordering::Relaxed) {
            true => Err(HostHubFailure::new("ended", "ended")),
            false => Ok(()),
        };
        assert_eq!(in_the_keystore_while(&may, || Ok(1)).await.ok(), Some(1));
        let ends = Arc::clone(&ended);
        let signed = in_the_keystore_while(&may, move || {
            ends.store(true, Ordering::Relaxed);
            Ok(1)
        });
        assert_eq!(signed.await.unwrap_err().code, "ended");
    }

    #[tokio::test]
    async fn the_key_goes_to_a_host_only_where_it_has_none_or_the_person_replaces_it() {
        let other = "phone_answers_other_app";
        for (replace, codes, put, did, ended) in [
            (false, &[""][..], "", "answer", ""),
            (false, &[other], "", "answer", other),
            (false, &[NO_KEY, ""], "", "answer put answer", ""),
            (false, &[NO_KEY, other], "", "answer put answer", other),
            (false, &[NO_KEY], "unreachable", "answer put", "unreachable"),
            (true, &[""], "", "put answer", ""),
            (true, &[], "unreachable", "put", "unreachable"),
        ] {
            let was = done(replace, codes, put).await;
            assert_eq!(was, (did.to_owned(), ended.to_owned()));
        }
    }

    #[test]
    fn the_first_answers_at_once_are_signed_by_one_key() {
        let app_data = tempfile::tempdir().unwrap();
        let server = PinnedId::of("server-1");
        let first = || {
            sign(
                app_data.path(),
                &server,
                |signer| signer.phone_answer_at(1),
                |_, at_ms| at_ms.to_be_bytes().to_vec(),
            )
            .unwrap()
        };
        let (one, other) = std::thread::scope(|scope| {
            let one = scope.spawn(first);
            let other = scope.spawn(first);
            (one.join().unwrap(), other.join().unwrap())
        });
        assert_eq!(one.key, other.key);
        assert_ne!(one.at_ms, other.at_ms);
    }

    #[test]
    fn an_answer_for_a_host_is_signed_by_one_key_and_newer_than_the_last() {
        use dure_team::identity::{PublicKey, Signature};
        let app_data = tempfile::tempdir().unwrap();
        let signed = |now_ms| {
            let server = PinnedId::of("server-1");
            let at = |signer: &mut Signer| signer.phone_answer_at(now_ms);
            let answer = sign(app_data.path(), &server, at, |server, at_ms| {
                signed_bytes(server, "device_1", true, at_ms)
            })
            .unwrap();
            assert!(crate::team::verify(
                &PublicKey::parse(&answer.key).unwrap(),
                &signed_bytes("server-1", "device_1", true, answer.at_ms),
                &Signature::parse(&answer.signature).unwrap(),
            ));
            (answer.key, answer.at_ms)
        };
        let (key, first) = signed(100);
        assert_eq!(first, 100);
        // The clock was set back.
        assert_eq!(signed(40), (key.clone(), 101));
        // The key is gone, and Hosts that went by it don't go by the next.
        std::fs::remove_dir_all(app_data.path().join("app-keys")).unwrap();
        assert_ne!(signed(200).0, key);
    }

    #[test]
    fn a_clock_that_was_ahead_keeps_no_later_answer_about_a_folder_from_counting() {
        let mut signer = Signer::default();
        let hour = 60 * 60 * 1000;
        assert_eq!(signer.folder_answer_at(2 * hour), 2 * hour);
        // It was an hour ahead, so no server took that one.
        assert_eq!(signer.folder_answer_at(hour), hour);
        // A little ahead: a server may have, and takes only a newer one.
        assert_eq!(signer.folder_answer_at(hour - 1000), hour + 1);
        assert_eq!(signer.phone_answer_at(5), 5);
    }

    #[test]
    fn only_a_phone_that_is_still_paired_is_decided_about() {
        let home = tempfile::tempdir().unwrap();
        let phones = DeviceRegistry::new(home.path());
        assert!(decide(&phones, "device_none", true).is_err());
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);

        let phone = phones.register("Phone".into()).unwrap();
        // Nobody has read its code yet.
        assert!(decide(&phones, &phone.device_id, true).is_err());
        phones.record_connection(&phone.device_id).unwrap();
        decide(&phones, &phone.device_id, true).unwrap();
        assert_eq!(phones.list(None).unwrap()[0].answers_allowed, Some(true));
        decide(&phones, &phone.device_id, false).unwrap();
        let listed = &phones.list(None).unwrap()[0];
        assert_eq!(listed.answers_allowed, Some(false));
        assert!(listed.answers_declined, "and it stays paired");
        phones.revoke(&phone.device_id).unwrap();
        assert!(decide(&phones, &phone.device_id, true).is_err());
    }
}
