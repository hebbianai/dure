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
//! (`host_key.rs`).

use super::backend_hub::BackendHubError;
use super::host_hub::{HostHub, HostHubFailure};
use super::host_key;
use super::kept::Kept;
use crate::dure_backend_transport::{DureBackendTransportState, OneMachine};
use crate::team::AppKey;
use dure_phone_hub::devices::{DeviceRegistry, PairedDevice, HOME_DIRECTORY};
use dure_phone_hub::signed_answers::signed_bytes;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
}

pub(super) struct SignedAnswer {
    pub(super) at_ms: u64,
    pub(super) key: String,
    pub(super) signature: String,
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
        let key = app_key(&app_data).map_err(unprepared)?;
        host_key::put(&machine(app, profile_id).await?, &key.public(), false).await
    };
    if let Err(failure) = put.await {
        eprintln!(
            "[hub] this app's key was not put on a server: {}",
            failure.message
        );
    }
}

fn unprepared(why: String) -> HostHubFailure {
    HostHubFailure::new("host_hub_computer_not_ready", why)
}

async fn machine<R: tauri::Runtime>(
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

/// Sign, for the hub `server_id` alone, what the person answered at `now_ms`.
fn sign(
    app_data: &Path,
    server_id: &str,
    device_id: &str,
    allow: bool,
    now_ms: u64,
) -> Result<SignedAnswer, String> {
    let key = app_key(app_data)?;
    let mut at_ms = now_ms;
    signer(app_data).change(|signer| {
        at_ms = now_ms.max(signer.last_at_ms + 1);
        signer.last_at_ms = at_ms;
    })?;
    let signature = key
        .sign(&signed_bytes(server_id, device_id, allow, at_ms))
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
            sign(&app_data, server_id, &device_id, allow, now_ms())
        })
    };
    let put = async || {
        let key = app_key(&app_data).map_err(unprepared)?;
        host_key::put(&machine, &key.public(), replace).await
    };
    if replace {
        put().await?;
        return answer().await;
    }
    match answer().await {
        // Its backend was set up before an app put its key there.
        Err(failure) if failure.code == NO_KEY => {
            put().await?;
            answer().await
        }
        answered => answered,
    }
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

    #[test]
    fn the_first_answers_at_once_are_signed_by_one_key() {
        let app_data = tempfile::tempdir().unwrap();
        let first = || sign(app_data.path(), "server-1", "device_1", true, 1).unwrap();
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
            let answer = sign(app_data.path(), "server-1", "device_1", true, now_ms).unwrap();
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
