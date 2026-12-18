//! The number of the newest write to each store the app's windows share in
//! their WebView storage.
//!
//! The windows take turns writing under one Web Lock, but WebKit can give a
//! window its turn before it shows that window the previous one's write (#2561).
//! The numbers live here, in the one process every window talks to, so a window
//! can tell whether it sees the newest write. They start again with the app:
//! each turn also says the number its own storage shows, and the larger counts.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

/// Far above the stores the app has; a page cannot grow the table without end.
const MAX_STORES: usize = 256;

#[derive(Default)]
struct StoreWrites {
    newest: u64,
    /// Turns that went ahead without seeing the newest write.
    unseen: u64,
}

#[derive(Default)]
pub(crate) struct DurableWrites(Mutex<HashMap<String, StoreWrites>>);

impl DurableWrites {
    fn stores(&self) -> MutexGuard<'_, HashMap<String, StoreWrites>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn with<R>(&self, store: String, act: impl FnOnce(&mut StoreWrites) -> R) -> Result<R, String> {
        let mut stores = self.stores();
        if !stores.contains_key(&store) && stores.len() >= MAX_STORES {
            return Err("durable_write_stores_full".to_string());
        }
        Ok(act(stores.entry(store).or_default()))
    }

    /// Reserves the number of one turn's write. Reserved before the write, so a
    /// window that stops halfway never leaves a write nobody knows of.
    fn take(&self, store: String, shown: u64) -> Result<u64, String> {
        self.with(store, |writes| {
            writes.newest = writes.newest.max(shown).saturating_add(1);
            writes.newest
        })
    }

    /// The newest write's number, for a turn that only reads.
    fn newest(&self, store: String, shown: u64) -> Result<u64, String> {
        self.with(store, |writes| {
            writes.newest = writes.newest.max(shown);
            writes.newest
        })
    }

    /// Counts a turn that went ahead without seeing the newest write.
    fn unseen(&self, store: String) -> Result<u64, String> {
        self.with(store, |writes| {
            writes.unseen += 1;
            writes.unseen
        })
    }
}

#[tauri::command]
pub(crate) fn durable_write_take(
    store: String,
    shown: u64,
    writes: tauri::State<'_, DurableWrites>,
) -> Result<u64, String> {
    writes.take(store, shown)
}

#[tauri::command]
pub(crate) fn durable_write_newest(
    store: String,
    shown: u64,
    writes: tauri::State<'_, DurableWrites>,
) -> Result<u64, String> {
    writes.newest(store, shown)
}

#[tauri::command]
pub(crate) fn durable_write_unseen(
    store: String,
    writes: tauri::State<'_, DurableWrites>,
) -> Result<u64, String> {
    writes.unseen(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(store: &str) -> String {
        store.to_string()
    }

    #[test]
    fn each_turn_gets_the_next_number_of_its_store() {
        let writes = DurableWrites::default();
        assert_eq!(writes.take(name("state"), 0), Ok(1));
        assert_eq!(writes.take(name("state"), 1), Ok(2));
        assert_eq!(writes.take(name("titles"), 0), Ok(1));
        assert_eq!(writes.newest(name("state"), 1), Ok(2));
        assert_eq!(writes.newest(name("state"), 2), Ok(2));
    }

    #[test]
    fn a_write_the_app_never_heard_of_still_counts_once_a_window_shows_it() {
        let writes = DurableWrites::default();
        // The first turn after an app start: the stored number goes on.
        assert_eq!(writes.take(name("state"), 41), Ok(42));
        // A window that stored a number by itself, as one does when the app
        // did not answer it. The next turn must not fall back behind it.
        assert_eq!(writes.take(name("state"), 50), Ok(51));
        assert_eq!(writes.take(name("state"), 42), Ok(52));
        // A turn that only reads takes no number, but passes on what it shows.
        assert_eq!(writes.newest(name("state"), 60), Ok(60));
        assert_eq!(writes.take(name("state"), 52), Ok(61));
    }

    #[test]
    fn counts_the_turns_that_could_not_wait_by_store() {
        let writes = DurableWrites::default();
        assert_eq!(writes.unseen(name("state")), Ok(1));
        assert_eq!(writes.unseen(name("state")), Ok(2));
        assert_eq!(writes.unseen(name("titles")), Ok(1));
    }

    #[test]
    fn the_table_has_an_end_and_a_number_never_wraps() {
        let writes = DurableWrites::default();
        for store in 0..MAX_STORES {
            assert_eq!(writes.take(format!("store-{store}"), 0), Ok(1));
        }
        assert!(writes.take(name("one more"), 0).is_err());
        assert_eq!(writes.take(name("store-0"), u64::MAX), Ok(u64::MAX));
    }
}
