//! What was derived from a provider-owned file, kept while the file's stamp
//! (modified time and size) is unchanged.
//!
//! Provider transcripts are large and only ever appended to, and the desktop
//! reads them often: listings refresh on a 30 s staleness, an open agent's
//! details re-read its conversation after each prompt, and conversation panes
//! re-ask for subagent details. Reading and parsing every unchanged file each
//! time cost about 5 MB/s of steady disk reads (Codex, 2026-08-24) and 7% of
//! the app's CPU (Claude and SSH listings, #1250). A scan asks here first and
//! reads only the files whose stamp moved.
//!
//! Entries are shared in place: scans run concurrently, so a scan never drops
//! entries it did not visit. A file without a stamp, or whose read failed, is
//! not kept, so a transient failure is retried by the next scan.

use crate::usage_cache::FileStamp;
use std::{collections::HashMap, hash::Hash, sync::Mutex};

/// Far above any real provider tree (about a thousand files today). Reaching
/// it clears the map: a one-off re-read, never a stale answer.
const CAPACITY: usize = 16_384;

pub(super) struct StampedCache<K, V> {
    entries: Mutex<HashMap<K, (FileStamp, V)>>,
}

impl<K, V> Default for StampedCache<K, V> {
    fn default() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }
}

impl<K: Eq + Hash, V: Clone> StampedCache<K, V> {
    /// What `derive` gives for the file at `key` while its stamp is `stamp`.
    /// `derive` runs, outside the lock, only when nothing is kept for that
    /// stamp; a `None` from it is returned and not kept.
    pub(super) fn get_or_derive(
        &self,
        key: K,
        stamp: Option<FileStamp>,
        derive: impl FnOnce() -> Option<V>,
    ) -> Option<V> {
        if let Some(kept) = stamp.and_then(|stamp| self.kept(&key, stamp)) {
            return Some(kept);
        }
        let value = derive()?;
        if let Some(stamp) = stamp {
            if let Ok(mut entries) = self.entries.lock() {
                if entries.len() >= CAPACITY && !entries.contains_key(&key) {
                    entries.clear();
                }
                entries.insert(key, (stamp, value.clone()));
            }
        }
        Some(value)
    }

    fn kept(&self, key: &K, stamp: FileStamp) -> Option<V> {
        let entries = self.entries.lock().ok()?;
        let (kept_stamp, value) = entries.get(key)?;
        (*kept_stamp == stamp).then(|| value.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn stamp(mtime: u64, size: u64) -> Option<FileStamp> {
        Some(FileStamp { mtime, size })
    }

    #[test]
    fn an_unchanged_stamp_answers_without_deriving_again() {
        let cache = StampedCache::default();
        let derived = Cell::new(0);
        let derive = |value: &'static str| {
            derived.set(derived.get() + 1);
            Some(value)
        };
        assert_eq!(
            cache.get_or_derive("a", stamp(1, 10), || derive("first")),
            Some("first")
        );
        assert_eq!(
            cache.get_or_derive("a", stamp(1, 10), || derive("second")),
            Some("first")
        );
        assert_eq!(derived.get(), 1);
        // A moved time or size is a changed file.
        assert_eq!(
            cache.get_or_derive("a", stamp(2, 10), || derive("third")),
            Some("third")
        );
        assert_eq!(
            cache.get_or_derive("a", stamp(2, 11), || derive("fourth")),
            Some("fourth")
        );
        assert_eq!(derived.get(), 3);
    }

    #[test]
    fn failed_reads_and_unstamped_files_are_derived_every_time() {
        let cache = StampedCache::default();
        let derived = Cell::new(0);
        let derive = |value: Option<u8>| {
            derived.set(derived.get() + 1);
            value
        };
        assert_eq!(cache.get_or_derive("a", stamp(1, 1), || derive(None)), None);
        assert_eq!(
            cache.get_or_derive("a", stamp(1, 1), || derive(Some(7))),
            Some(7)
        );
        assert_eq!(cache.get_or_derive("b", None, || derive(Some(8))), Some(8));
        assert_eq!(cache.get_or_derive("b", None, || derive(Some(9))), Some(9));
        assert_eq!(derived.get(), 4);
    }

    #[test]
    fn keys_keep_their_own_answers() {
        let cache = StampedCache::default();
        cache.get_or_derive("a", stamp(1, 1), || Some(1));
        cache.get_or_derive("b", stamp(1, 1), || Some(2));
        assert_eq!(cache.get_or_derive("a", stamp(1, 1), || Some(0)), Some(1));
        assert_eq!(cache.get_or_derive("b", stamp(1, 1), || Some(0)), Some(2));
    }

    #[test]
    fn reaching_capacity_starts_over_rather_than_growing() {
        let cache = StampedCache::default();
        for key in 0..CAPACITY {
            cache.get_or_derive(key, stamp(1, 1), || Some(key));
        }
        // Refreshing a kept key does not clear the others.
        cache.get_or_derive(0, stamp(2, 1), || Some(0));
        assert_eq!(cache.entries.lock().unwrap().len(), CAPACITY);
        cache.get_or_derive(CAPACITY, stamp(1, 1), || Some(CAPACITY));
        assert_eq!(cache.entries.lock().unwrap().len(), 1);
        assert_eq!(cache.get_or_derive(1, stamp(1, 1), || Some(99)), Some(99));
    }
}
