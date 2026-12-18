//! The machine a saved Host means now, and the keys it must offer.
//!
//! [`OpenSsh::locate`] says where a Host goes and where its key is trusted.
//! An SSH config alias can lead somewhere else than the Host was saved with.
//! It is followed there only where the keys on file say it is the same
//! machine, and then only to those keys. It is one lookup for every process
//! that logs in to a Host the app saved, so they all trust the same keys.
//!
//! Nothing here dials, and nothing here writes. A caller that keeps keys of
//! its own, or a record of them, does that around these calls.

use super::trusted::keys_of_one_machine;
use super::{Destination, KnownHost, OpenSsh, SavedHost, Untrusted, trusted_fingerprints};
use crate::error::SshTransportError;
use std::time::Duration;

/// Where a Host goes now, which is the machine it was saved with.
#[derive(Debug)]
pub struct Located {
    pub destination: Destination,
    pub known_host: KnownHost,
    /// The keys that tell the machine the Host was saved with, where its alias
    /// leads to another address of that.
    pub same_machine: Option<Vec<String>>,
}

impl Located {
    /// The pins of the keys the endpoint must offer, or why there are none.
    pub fn pins(&self) -> Result<Vec<String>, Untrusted> {
        match &self.same_machine {
            Some(keys) => Ok(keys.clone()),
            None => trusted_fingerprints(&self.known_host),
        }
    }
}

/// Why a Host is not taken to be anywhere.
#[derive(Debug)]
pub enum NotLocated {
    /// OpenSSH could not say where it goes, or its alias leads to a place the
    /// person has not accepted for it.
    Route(SshTransportError),
    /// Its alias leads elsewhere, to a machine no key is trusted for, so
    /// nothing tells whether it is the saved one.
    Untrusted {
        known_host: Box<KnownHost>,
        why: Untrusted,
    },
}

impl From<SshTransportError> for NotLocated {
    fn from(error: SshTransportError) -> Self {
        Self::Route(error)
    }
}

impl OpenSsh {
    /// [`Self::locate`], refusing an alias that leads to another machine than
    /// the Host was saved with until the person has seen that: agents run on
    /// the saved one, and login files are copied to the one that is reached.
    pub fn locate_saved_machine(
        &self,
        saved: SavedHost<'_>,
        alias: Option<&str>,
        limit: Duration,
    ) -> Result<Located, NotLocated> {
        let (destination, known_host) = self.locate(saved, alias, limit)?;
        let mut same_machine = None;
        if let Some(alias) = alias.filter(|_| !destination.is_where_saved(saved)) {
            let keys =
                keys_of_saved_machine(saved, alias, &destination, &known_host).map_err(|why| {
                    NotLocated::Untrusted {
                        known_host: Box::new(known_host.clone()),
                        why,
                    }
                })?;
            if keys.is_empty() {
                return Err(destination.moved(alias, saved).into());
            }
            same_machine = Some(keys);
        }
        Ok(Located {
            destination,
            known_host,
            same_machine,
        })
    }
}

/// The keys trusted for `now` that tell the machine the Host was saved with:
/// the one it presented there, or, before it did, those filed under the name it
/// was saved with, in the known_hosts files it was saved with. What the
/// configuration says is not enough, also not a `HostKeyAlias`. Fails for a
/// machine whose key is not trusted at all.
fn keys_of_saved_machine(
    saved: SavedHost<'_>,
    alias: &str,
    destination: &Destination,
    now: &KnownHost,
) -> Result<Vec<String>, Untrusted> {
    let mut keys = trusted_fingerprints(now)?;
    let saved_keys = match saved.place(alias).presented() {
        Some(key) => vec![key],
        None if destination.reads_saved_known_hosts(saved) => {
            keys_of_one_machine(&saved.name(), now)
        }
        // Keys in other files say nothing about the saved machine.
        None => Vec::new(),
    };
    keys.retain(|key| saved_keys.contains(key));
    Ok(keys)
}

#[cfg(all(test, unix))]
mod tests;
