//! The hub in this app ends with its last phone (#2485): its port closes and its
//! relay link ends, and neither begins again at the next launch. Pairing a phone
//! turns both on again.
//!
//! Only a removal, a code that ends and a pairing that fails leave it without a
//! phone, so each of them has this looked at once ([`look_after`]), in the task
//! that a pairing runs in too: a pairing under way is never cut off.

use super::autostart;
use super::commands::end_without_a_phone;
use dure_phone_hub::app_host::Route;
use dure_phone_hub::devices::DeviceRegistry;
use dure_phone_hub::pairing_codes::PairingCodes;
use std::path::Path;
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

/// When it is looked at again after the device list could not be read.
const AGAIN: Duration = Duration::from_secs(60);

/// Whether a phone may come to the hub in this app.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Phones {
    /// One is paired, or may still redeem a code drawn here.
    MayCome,
    /// The device list can't be read now. That never cuts anybody off, and turns
    /// nothing on that was off ([`Phones::of`]).
    Unknown,
    None,
}

impl Phones {
    /// Whether one may come to the hub that keeps its data in `root`. That none may
    /// is remembered there, for when the device list can't say so.
    pub(super) fn seen(root: &Path, registry: &DeviceRegistry, codes: &PairingCodes) -> Self {
        let turned_off = autostart::load(root).is_some_and(|record| record.turned_off);
        let phones = Self::of(registry, codes, turned_off);
        if phones == Self::None {
            remember_turned_off(root, true);
        }
        phones
    }

    /// `turned_off`: the hub turned itself off with its last phone, and since then
    /// none was paired and no code drawn.
    fn of(registry: &DeviceRegistry, codes: &PairingCodes, turned_off: bool) -> Self {
        if codes.any_open() {
            return Self::MayCome;
        }
        match registry.load() {
            Ok(devices) if devices.is_empty() => Self::None,
            Ok(_) => Self::MayCome,
            Err(_) if turned_off => Self::None,
            Err(_) => Self::Unknown,
        }
    }
}

pub(super) fn remember_turned_off(root: &Path, turned_off: bool) {
    if let Err(error) = autostart::remember_turned_off(root, turned_off) {
        eprintln!("[hub] Could not remember whether a phone is paired: {error}");
    }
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
                    return Ok(Phones::None);
                }
                tauri::async_runtime::spawn_blocking(move || end_without_a_phone(&of))
                    .await
                    .map_err(|error| error.to_string())?
            })
            .await;
        match looked {
            Ok(Phones::Unknown) => look_after(&app, AGAIN),
            Ok(Phones::MayCome | Phones::None) => {}
            Err(error) => {
                eprintln!("[hub] Could not see whether a phone is left: {error}");
                look_after(&app, AGAIN);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_phone_hub::pairing_codes::Whom;

    #[test]
    fn a_phone_or_a_code_keeps_the_hub_and_nothing_else_does() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        let codes = PairingCodes::default();
        assert_eq!(Phones::of(&registry, &codes, false), Phones::None, "nothing was ever paired");

        let code = codes.draw("My phone".into()).unwrap();
        assert_eq!(Phones::of(&registry, &codes, false), Phones::MayCome);
        codes.withdraw(&registry, &code.device_id).unwrap();
        assert_eq!(Phones::of(&registry, &codes, false), Phones::None);

        let phone = registry.register("My phone".into()).unwrap();
        assert_eq!(Phones::of(&registry, &codes, false), Phones::MayCome);
        codes.revoke(&registry, Whom::One(&phone.device_id)).unwrap();
        assert_eq!(Phones::of(&registry, &codes, false), Phones::None);
    }

    #[test]
    fn a_hub_without_a_phone_stays_off_when_its_list_is_damaged() {
        let root = tempfile::tempdir().unwrap();
        let (registry, codes) = (DeviceRegistry::new(root.path()), PairingCodes::default());
        let seen = || Phones::seen(root.path(), &registry, &codes);
        let damage = || std::fs::write(root.path().join("hub-devices.json"), "{").unwrap();
        autostart::remember_hub(root.path(), "192.168.0.2").unwrap();
        let phone = registry.register("My phone".into()).unwrap();
        assert_eq!(seen(), Phones::MayCome);
        let paired = std::fs::read(root.path().join("hub-devices.json")).unwrap();
        damage();
        assert_eq!(seen(), Phones::Unknown, "the phone is not cut off");

        std::fs::write(root.path().join("hub-devices.json"), paired).unwrap();
        codes.revoke(&registry, Whom::One(&phone.device_id)).unwrap();
        assert_eq!(seen(), Phones::None);
        damage();
        assert_eq!(seen(), Phones::None);
        remember_turned_off(root.path(), false);
        assert_eq!(seen(), Phones::Unknown, "a phone paired since");
    }

    #[test]
    fn a_list_that_cannot_be_read_says_nothing() {
        let root = tempfile::tempdir().unwrap();
        let registry = DeviceRegistry::new(root.path());
        registry.register("My phone".into()).unwrap();
        std::fs::write(root.path().join("hub-devices.json"), "{").unwrap();
        let codes = PairingCodes::default();
        assert_eq!(Phones::of(&registry, &codes, false), Phones::Unknown);
        assert_eq!(Phones::of(&registry, &codes, true), Phones::None, "it was off");
        codes.draw("My phone".into()).unwrap();
        assert_eq!(Phones::of(&registry, &codes, true), Phones::MayCome);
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
