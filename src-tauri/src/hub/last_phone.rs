//! The hub in this app ends with its last phone (#2485): its port closes and its
//! relay link ends, and neither begins again at the next launch. Pairing a phone
//! turns both on again.
//!
//! Only a removal, a code that ends and a pairing that fails leave it without a
//! phone, so each of them has this looked at once ([`look_after`]), in the task
//! that a pairing runs in too: a pairing under way is never cut off.

use super::commands::end_without_a_phone;
use dure_phone_hub::app_host::Route;
use dure_phone_hub::devices::DeviceRegistry;
use dure_phone_hub::pairing_codes::PairingCodes;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long the hub outlives a phone's removal, for that phone to come back and
/// hear of it. The backend's hub waits as long (`phone_hub.rs`).
pub(super) const LAST_WORDS: Duration = Duration::from_secs(45);

/// What a code that ran out at this moment may still take to read as gone.
const MARGIN: Duration = Duration::from_secs(1);

/// Until when a removed phone may still hear so.
#[derive(Default)]
pub(super) struct LastPhone(Mutex<Option<Instant>>);

impl LastPhone {
    pub(super) fn wait_for_last_words(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now() + LAST_WORDS);
    }

    pub(super) fn may_still_speak(&self, now: Instant) -> bool {
        let until = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        until.is_some_and(|until| now < until)
    }
}

/// Whether a phone may come to the hub in this app: one is paired, or may still
/// redeem a code drawn here. A list that can't be read counts as one with a
/// phone, so a read error never cuts anybody off.
pub(super) fn phone_may_come(registry: &DeviceRegistry, codes: &PairingCodes) -> bool {
    codes.any_open() || registry.load().map_or(true, |devices| !devices.is_empty())
}

/// Look after `wait` whether a phone may still come, and turn the hub in this
/// app off when none may.
pub(super) fn look_after(app: &tauri::AppHandle, wait: Duration) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(wait + MARGIN).await;
        let Ok(task) = super::host::task(&app) else {
            return;
        };
        let of = app.clone();
        let looked = task
            .inside(move |route| async move {
                if route != Route::InApp {
                    return Ok(());
                }
                tauri::async_runtime::spawn_blocking(move || end_without_a_phone(&of))
                    .await
                    .map_err(|error| error.to_string())?
            })
            .await;
        if let Err(error) = looked {
            eprintln!("[hub] Could not see whether a phone is left: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_or_a_code_keeps_the_hub_and_nothing_else_does() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let codes = PairingCodes::default();
        assert!(!phone_may_come(&registry, &codes), "nothing was ever paired");

        let code = codes.draw("My phone".into()).unwrap();
        assert!(phone_may_come(&registry, &codes));
        codes.withdraw(&registry, &code.device_id).unwrap();
        assert!(!phone_may_come(&registry, &codes));

        let phone = registry.register("My phone".into()).unwrap();
        assert!(phone_may_come(&registry, &codes));
        codes.revoke(&registry, &phone.device_id).unwrap();
        assert!(!phone_may_come(&registry, &codes));
    }

    #[test]
    fn a_list_that_cannot_be_read_counts_as_one_with_a_phone() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        registry.register("My phone".into()).unwrap();
        std::fs::write(root.path().join("hub-devices.json"), "{").unwrap();
        assert!(phone_may_come(&registry, &PairingCodes::default()));
    }

    #[test]
    fn a_removed_phone_has_its_moment() {
        let last = LastPhone::default();
        let now = Instant::now();
        assert!(!last.may_still_speak(now), "no phone was removed");
        last.wait_for_last_words();
        assert!(last.may_still_speak(now + LAST_WORDS / 2));
        assert!(!last.may_still_speak(now + LAST_WORDS + MARGIN));
    }
}
