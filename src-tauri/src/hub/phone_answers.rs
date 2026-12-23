//! Whether a paired phone may answer for the person, as they choose on the main
//! window's card.
//!
//! The backend that hosts the phones takes no such request, and neither do the
//! CLI's control server and the phones themselves: only this command writes it, to
//! the phone's own entry of the device list, where the hub reads it for each
//! connection (`dure_phone_hub::devices`).

use super::kept::Kept;
use dure_phone_hub::devices::{DeviceRegistry, PairedDevice, HOME_DIRECTORY};
use serde::{Deserialize, Serialize};
use std::path::Path;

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
#[derive(Debug, Serialize)]
pub(crate) struct ListedPhone {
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
