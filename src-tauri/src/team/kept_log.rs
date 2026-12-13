//! The membership log this app verified, kept beside its record (contract
//! D0 4.1 rule 1), with the certificates of members' devices that came with
//! it. A reading starts from it and adds what the host served after it, so
//! after a restart the app still knows what a host that went back lost.
//!
//! What it keeps is where a reading starts, not proof of who is in now. The
//! app reads it again with the core's rules, from the root key and with what
//! it has seen, and goes by a reading in this process that reached the host's
//! end (`membership.rs`).

use std::collections::HashSet;

use dure_team::id::{DeviceId, PrincipalId};
use dure_team::identity::{DeviceCertificate, LogEntry, PublicKey, Signature};
use serde::de::Error as _;
use serde::{Deserialize, Serialize};

use super::chained::Body;
use super::record::Chain;

/// The log as its chain keeps it.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(super) struct KeptLog {
    /// Its entries, in order from entry 1.
    pub(super) entries: Vec<LogEntry>,
    /// The certificates of members' devices that came with them.
    pub(super) devices: Vec<DeviceCertificate>,
    /// The app's own entries that a host it followed has another history in
    /// place of, in their order: kept beside the log, and saved with the cut
    /// that leaves them (D0 4.1 rule 4), so that what the host lost can still
    /// be told.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) beside: Vec<LogEntry>,
    /// How many entries, certificates and entries beside the chain holds:
    /// what follows is saved next.
    #[serde(skip)]
    saved: (usize, usize, usize),
    /// From this entry on, what the chain holds is no longer the log: it was
    /// read again and ended sooner.
    #[serde(skip)]
    cut: Option<usize>,
}

/// What one save adds: the entries after the first `after`, which take the
/// place of any the chain held from there, and more certificates.
#[derive(Deserialize, Serialize)]
struct Lesson {
    after: usize,
    entries: Vec<LogEntry>,
    devices: Vec<DeviceCertificate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    beside: Vec<LogEntry>,
}

impl Body for KeptLog {
    const CHAIN: Chain = Chain::Log;

    fn read(base: Option<&str>, lessons: &[String]) -> Result<Self, serde_json::Error> {
        let mut log = match base {
            Some(base) => serde_json::from_str(base)?,
            None => Self::default(),
        };
        for lesson in lessons {
            let lesson: Lesson = serde_json::from_str(lesson)?;
            if lesson.after > log.entries.len() {
                return Err(serde_json::Error::custom("a lesson past the log"));
            }
            log.entries.truncate(lesson.after);
            log.entries.extend(lesson.entries);
            log.devices.extend(lesson.devices);
            log.beside.extend(lesson.beside);
        }
        log.saved = log.lengths();
        Ok(log)
    }

    fn changes(&self) -> Option<Result<String, serde_json::Error>> {
        if !self.has_changes() {
            return None;
        }
        let (entries, devices, beside) = self.saved;
        let after = self.cut.map_or(entries, |cut| cut.min(entries));
        // The cut and what it leaves beside the log go in this one lesson.
        Some(serde_json::to_string(&Lesson {
            after,
            entries: self.entries.get(after..).unwrap_or_default().to_vec(),
            devices: self.devices.get(devices..).unwrap_or_default().to_vec(),
            beside: self.beside.get(beside..).unwrap_or_default().to_vec(),
        }))
    }

    fn saved(&mut self) {
        self.saved = self.lengths();
        self.cut = None;
    }
}

impl KeptLog {
    fn lengths(&self) -> (usize, usize, usize) {
        (self.entries.len(), self.devices.len(), self.beside.len())
    }

    /// Whether anything is to be saved, without writing it out.
    pub(super) fn has_changes(&self) -> bool {
        self.cut.is_some() || self.lengths() != self.saved
    }

    /// The app's own history it left last, when entries are kept beside the
    /// log: the log's entries before the first of them, then them. Each time
    /// the app left one, its entries went beside the log in a run of numbers.
    pub(super) fn own_history(&self) -> Option<KeptLog> {
        let start = (1..self.beside.len())
            .rev()
            .find(|&at| self.beside[at].statement.seq != self.beside[at - 1].statement.seq + 1)
            .unwrap_or(0);
        let last = &self.beside[start..];
        let first = last.first()?;
        let before = usize::try_from(first.statement.seq).ok()?.checked_sub(1)?;
        let mut entries = self.entries.get(..before)?.to_vec();
        entries.extend(last.iter().cloned());
        Some(KeptLog {
            entries,
            devices: self.devices.clone(),
            ..KeptLog::default()
        })
    }

    /// Keeps `entries` beside the log, each once: the next lesson saves them
    /// with whatever cut leaves them.
    pub(super) fn set_aside(&mut self, entries: impl IntoIterator<Item = LogEntry>) {
        for entry in entries {
            if !self.beside.contains(&entry) {
                self.beside.push(entry);
            }
        }
    }

    /// Takes on what this process held past what the chain holds: entries
    /// that go on from its own, and certificates it lacks. They are saved
    /// next. Says whether the entries are then the very ones this process
    /// held.
    pub(super) fn take_on(&mut self, held: KeptLog) -> bool {
        let ours = self.entries.len();
        let goes_on = held.entries.len() >= ours && held.entries[..ours] == self.entries[..];
        let as_held = goes_on && !held.entries.is_empty();
        if goes_on {
            self.entries.extend(held.entries.into_iter().skip(ours));
        }
        self.add_devices(held.devices);
        as_held
    }

    /// Takes the entries of `read`, a reading of the log from its first
    /// entry, for these, and the certificates it has that these lack.
    pub(super) fn replace_with(&mut self, read: KeptLog) {
        self.keep_through(0);
        self.entries = read.entries;
        self.add_devices(read.devices);
    }

    /// Adds the certificates of devices these lack, each once.
    fn add_devices(&mut self, devices: Vec<DeviceCertificate>) {
        let mut have: HashSet<_> = self.devices.iter().map(device_of).collect();
        for device in devices {
            if have.insert(device_of(&device)) {
                self.devices.push(device);
            }
        }
    }

    /// Keeps the entries up to entry `seq`: the log was read again and ended
    /// there.
    pub(super) fn keep_through(&mut self, seq: u64) {
        let keep = usize::try_from(seq).unwrap_or(usize::MAX);
        if keep < self.entries.len() {
            self.entries.truncate(keep);
            self.cut = Some(self.cut.map_or(keep, |cut| cut.min(keep)));
        }
    }
}

/// Whose device a certificate is, which with what key, and who signed it:
/// what tells two certificates apart.
pub(super) type DeviceKey = (PrincipalId, DeviceId, PublicKey, Signature);

/// The [`DeviceKey`] of `device`.
pub(super) fn device_of(device: &DeviceCertificate) -> DeviceKey {
    let statement = &device.statement;
    (
        statement.principal.clone(),
        statement.device.clone(),
        statement.device_key,
        device.signature,
    )
}

#[cfg(test)]
#[path = "kept_log_tests.rs"]
mod tests;
