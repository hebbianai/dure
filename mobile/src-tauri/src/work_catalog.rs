//! Work's in-memory list for each pairing. Begin and keep under the device
//! mutation guard, alongside loading the entry and saving its layout. A read
//! holds its own base and no locks during network I/O.

use crate::hub_client::HubClientError;
use dure_hub_protocol::catalog_changes::{assemble, HeldCatalog, Request};
use dure_hub_protocol::{offer::HostMachine, HubCatalog};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

pub(crate) static WORK: LazyLock<Catalogs> = LazyLock::new(Catalogs::default);

#[derive(Default)]
pub(crate) struct Catalogs(Mutex<State>);

#[derive(Default)]
struct State {
    serial: u64,
    // Survives re-pairing until restart. No token, rows or marks.
    disabled: HashSet<String>,
    paired: HashMap<String, Pairing>,
}

struct Pairing {
    token: String,
    account: Option<HostMachine>,
    first: u64,
    kept: u64,
    list: Option<Arc<HeldCatalog>>,
    retry_layout: bool,
}

pub(crate) struct Read<'a> {
    cache: &'a Catalogs,
    id: String,
    serial: u64,
    base: Option<Arc<HeldCatalog>>,
    disabled: bool,
}

impl Catalogs {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn forget(&self, id: &str) {
        self.lock().paired.remove(id);
    }

    pub fn reset(&self) {
        self.lock().paired.clear();
    }

    pub fn begin(&self, id: &str, token: &str, account: Option<&HostMachine>) -> Read<'_> {
        let mut state = self.lock();
        state.serial += 1;
        let serial = state.serial;
        let fresh = || Pairing {
            token: token.into(),
            account: account.cloned(),
            first: serial,
            kept: 0,
            list: None,
            retry_layout: false,
        };
        let entry = state.paired.entry(id.into()).or_insert_with(fresh);
        if entry.token != token || entry.account.as_ref() != account {
            *entry = fresh();
        }
        Read {
            cache: self,
            id: id.into(),
            serial,
            base: entry.list.clone(),
            disabled: state.disabled.contains(id),
        }
    }
}

impl Read<'_> {
    fn pairing<'a>(&self, state: &'a mut State) -> Option<&'a mut Pairing> {
        state
            .paired
            .get_mut(&self.id)
            .filter(|entry| self.serial >= entry.first)
    }

    pub fn fetch<T>(
        &self,
        mut ask: impl FnMut(Request<'_>) -> Result<(T, HubCatalog), HubClientError>,
    ) -> Result<(T, HeldCatalog), HubClientError> {
        if !self.disabled {
            let base = self.base.as_deref();
            let (ack, wire) = ask(Request::Changes(base.and_then(HeldCatalog::mark)))?;
            if let Some(held) = assemble(wire, base) {
                return Ok((ack, held));
            }
            // Disable before retrying, even if that connection also fails.
            let mut state = self.cache.lock();
            if let Some(pairing) = self.pairing(&mut state) {
                pairing.list = None;
                state.disabled.insert(self.id.clone());
            }
        }
        let (ack, wire) = ask(Request::Whole)?;
        let held = assemble(wire, None)
            .ok_or_else(|| HubClientError::Protocol("Expected a whole agent list".into()))?;
        Ok((ack, held))
    }

    /// Only the newest successful answer can update the pairing or its files.
    pub fn keep(&self, held: HeldCatalog, remember_layout: impl FnOnce() -> bool) -> bool {
        let mut state = self.cache.lock();
        let disabled = state.disabled.contains(&self.id);
        let Some(pairing) = self.pairing(&mut state) else {
            return false;
        };
        if pairing.kept >= self.serial {
            return false;
        }
        pairing.kept = self.serial;
        // Another read may have saved a different layout since this one began.
        let other_layout = pairing
            .list
            .as_ref()
            .is_none_or(|now| now.catalog.layout != held.catalog.layout);
        if held.layout_changed || other_layout || pairing.retry_layout {
            pairing.retry_layout = !remember_layout();
        }
        if !disabled {
            pairing.list = held.mark().is_some().then(|| Arc::new(held));
        }
        true
    }
}

#[cfg(test)]
mod tests;
