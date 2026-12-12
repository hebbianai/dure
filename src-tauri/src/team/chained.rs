//! One organization's chain (`held_files.rs`) as this process holds it:
//! read on first use, and again whenever its files changed since this
//! process read or wrote them (another program saved); saved a lesson at a
//! time. The memory (`held.rs`) and the changes not yet answered
//! (`pending.rs`) are each one.

use serde::Serialize;

use super::record::{Chain, HeldAt, HeldKey, HeldRead, Kept, Organizations, RecordError};

/// What a chain holds.
pub(super) trait Body: Default + Serialize {
    /// The chain it is kept in.
    const CHAIN: Chain;

    /// What a base and the lessons after it make.
    fn read(base: Option<&str>, lessons: &[String]) -> Result<Self, serde_json::Error>;

    /// What changed since the last save, as one journal line keeps it; or
    /// nothing, when nothing did.
    fn changes(&self) -> Option<Result<String, serde_json::Error>>;

    /// What changed is saved.
    fn saved(&mut self);
}

/// A chain as this process holds it.
#[derive(Debug, Default)]
pub(super) struct Chained<T> {
    loaded: bool,
    pub(super) body: T,
    pub(super) key: Option<HeldKey>,
    /// Where its chain stands, and its files as this process last read or
    /// wrote them.
    at: HeldAt,
    /// The chain beside the record is not this app's: nothing that depends
    /// on it holds.
    pub(super) tampered: bool,
}

impl<T: Body> Chained<T> {
    /// Reads the chain, when this process has not, or its files changed.
    /// An error reading it is read again at the next call.
    pub(super) fn load(
        &mut self,
        organizations: &Organizations,
        kept: &Kept,
    ) -> Result<(), RecordError> {
        if self.loaded && !organizations.chain_changed(kept, T::CHAIN, &self.at)? {
            return Ok(());
        }
        *self = Self::default();
        match organizations.read_chain(kept, T::CHAIN)? {
            HeldRead::Held {
                key,
                base,
                lessons,
                at,
            } => {
                match T::read(base.as_deref(), &lessons) {
                    Ok(body) => self.body = body,
                    Err(_) => self.tampered = true,
                }
                self.key = Some(key);
                self.at = at;
            }
            HeldRead::Tampered(at) => {
                self.tampered = true;
                self.at = at;
            }
        }
        self.loaded = true;
        Ok(())
    }

    /// Saves what changed as the next link. When another program saved
    /// since, nothing is saved over its chain: the call fails, and the next
    /// one reads it. On any failure what changed is not kept: it is read
    /// again next time.
    pub(super) fn save(
        &mut self,
        organizations: &Organizations,
        kept: &Kept,
    ) -> Result<(), RecordError> {
        let saved = self.save_changes(organizations, kept);
        if saved.is_err() {
            self.loaded = false;
        }
        saved
    }

    fn save_changes(
        &mut self,
        organizations: &Organizations,
        kept: &Kept,
    ) -> Result<(), RecordError> {
        let invalid = |_| RecordError::Invalid("chain");
        let Some(lesson) = self.body.changes() else {
            return Ok(());
        };
        let lesson = lesson.map_err(invalid)?;
        let Some(key) = &self.key else {
            return Err(RecordError::Invalid("chain"));
        };
        let body = &self.body;
        self.at = organizations.save_chain(kept, T::CHAIN, key, &self.at, &lesson, || {
            serde_json::to_string(body).map_err(invalid)
        })?;
        self.body.saved();
        Ok(())
    }

    /// The body and key, when the chain holds.
    pub(super) fn holding(&mut self) -> Option<(&mut T, &HeldKey)> {
        match (&mut self.body, &self.key, self.tampered) {
            (body, Some(key), false) => Some((body, key)),
            _ => None,
        }
    }
}
