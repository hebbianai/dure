//! The person allows a paired phone to answer for them, on the main window's card.
//!
//! The backend that hosts the phones takes no such request, and neither do the
//! CLI's control server and the phones themselves: only this command writes it, to
//! the phone's own entry of the device list, where the hub reads it for each
//! connection (`dure_phone_hub::devices`).

use dure_phone_hub::devices::{DeviceRegistry, HOME_DIRECTORY};

/// The person pressed Allow for the phone `device_id`.
#[tauri::command]
pub(crate) async fn hub_phone_allow<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    device_id: String,
) -> Result<(), String> {
    crate::folder_trust::main_window_only(&window, "hub_phone_allow")?;
    tauri::async_runtime::spawn_blocking(move || {
        let (dure_home, _) = crate::app_home::app_root_resolution()?;
        allow(
            &DeviceRegistry::new(&dure_home.join(HOME_DIRECTORY)),
            &device_id,
        )
    })
    .await
    .map_err(|error| format!("hub_phone_allow_failed: {error}"))?
}

fn allow(phones: &DeviceRegistry, device_id: &str) -> Result<(), String> {
    let failed = |error| format!("hub_phone_allow_failed: {error}");
    // Looked at first: a home without phones gets no lock file from here.
    let paired = phones.load().map_err(failed)?;
    let paired = paired.iter().any(|phone| phone.device_id == device_id);
    if paired && phones.allow_answers(device_id).map_err(failed)? {
        return Ok(());
    }
    Err("hub_phone_allow_refused: this phone is no longer paired".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_phone_that_is_still_paired_is_allowed() {
        let home = tempfile::tempdir().unwrap();
        let phones = DeviceRegistry::new(home.path());
        assert!(allow(&phones, "device_none").is_err());
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);

        let phone = phones.register("Phone".into()).unwrap();
        // Nobody has read its code yet.
        assert!(allow(&phones, &phone.device_id).is_err());
        phones.record_connection(&phone.device_id).unwrap();
        allow(&phones, &phone.device_id).unwrap();
        assert_eq!(phones.list(None).unwrap()[0].answers_allowed, Some(true));
        phones.revoke(&phone.device_id).unwrap();
        assert!(allow(&phones, &phone.device_id).is_err());
    }
}
