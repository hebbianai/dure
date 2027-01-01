//! Marks belong to the hub's live connection registry, including when it
//! serves a paired server. No row or device credential is retained here.

use crate::{identity, permission::PhonePermission};
use dure_hub_protocol::{
    HubCatalog, catalog,
    catalog_changes::{self, Mark, Snapshot},
};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

const PER_PHONE: usize = 4;
const HISTORY_BYTES: usize = 16 * 1024 * 1024;

struct Sent {
    device: String,
    snapshot: Arc<Snapshot>,
    bytes: usize,
}

#[derive(Default)]
pub(super) struct CatalogHistory(Mutex<VecDeque<Sent>>);

impl CatalogHistory {
    pub fn forget(&self, device: &str) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|sent| sent.device != device);
    }

    /// On ambiguity, entropy failure or a frame too large with hashes, the
    /// normal whole answer remains available without spending a mark.
    pub fn encode(
        &self,
        device: &str,
        mark: Option<&Mark>,
        list: &HubCatalog,
        permission: &PhonePermission,
    ) -> Option<Vec<u8>> {
        let base = mark.and_then(|mark| {
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .find(|sent| sent.device == device && &sent.snapshot.mark == mark)
                .map(|sent| Arc::clone(&sent.snapshot))
        });
        let mark = Mark(identity::random_token().ok()?);
        let (reply, snapshot) = catalog_changes::answer(list, mark, base.as_deref())?;
        let bytes = snapshot.retained_bytes() + device.len() + size_of::<Sent>();
        if bytes > HISTORY_BYTES {
            return None;
        }
        let framed = catalog::encode(&reply).ok()?;

        // Removal ends permission before forgetting under this same lock.
        let mut history = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !permission.holds() {
            return None;
        }
        let mut count = 0;
        if let Some(index) = history.iter().rposition(|sent| {
            if sent.device != device {
                return false;
            }
            count += 1;
            count == PER_PHONE
        }) {
            history.remove(index);
        }
        let mut used = history.iter().map(|s| s.bytes).sum::<usize>() + bytes;
        while used > HISTORY_BYTES {
            used -= history.pop_front()?.bytes;
        }
        history.push_back(Sent {
            device: device.to_owned(),
            snapshot: Arc::new(snapshot),
            bytes,
        });
        Some(framed)
    }
}
