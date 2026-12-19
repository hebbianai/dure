//! What each phone last said of the Hosts it holds, and whether its app says it
//! at all (#2247), for as long as this hub runs.
//!
//! It tells "it says it isn't paired there" from "it hasn't said" and from "its
//! app can't say it", and chooses a sentence by that. Nothing is let in, left out
//! or kept from a phone because of it. After a restart a phone has said nothing
//! yet, until it greets this hub again.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

#[derive(Clone, Debug, Default)]
pub(super) struct Phone {
    /// Whether its app says which Hosts it holds, as it last greeted this hub
    /// (`HubHello::tells_held_hosts`).
    pub(super) tells: Option<bool>,
    /// When it last said so, in Unix milliseconds.
    pub(super) said_at_ms: Option<u64>,
    /// The boxes that are none of its Hosts, as it said then.
    pub(super) not_held: Vec<String>,
}

/// By the phones' device ids.
#[derive(Debug, Default)]
pub(super) struct HostsSaid(Mutex<HashMap<String, Phone>>);

impl HostsSaid {
    pub(super) fn by(&self, device_id: &str) -> Phone {
        self.phones().get(device_id).cloned().unwrap_or_default()
    }

    /// `device_id` greeted this hub.
    pub(super) fn greeted(&self, device_id: &str, tells: bool) {
        self.phones().entry(device_id.to_owned()).or_default().tells = Some(tells);
    }

    /// `device_id` said at `at_ms` which Hosts it holds, and that `not_held` are
    /// none of them.
    pub(super) fn said(&self, device_id: &str, not_held: Vec<String>, at_ms: u64) {
        let mut phones = self.phones();
        let phone = phones.entry(device_id.to_owned()).or_default();
        phone.said_at_ms = Some(at_ms);
        phone.not_held = not_held;
    }

    fn phones(&self) -> MutexGuard<'_, HashMap<String, Phone>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
