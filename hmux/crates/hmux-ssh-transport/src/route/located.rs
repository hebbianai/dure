//! The machine a saved Host means now, and the keys it must offer.
//!
//! [`OpenSsh::locate`] says where a Host goes and where its key is trusted.
//! An SSH config alias can lead somewhere else than the Host was saved with.
//! It is followed there only where the keys on file say it is the same
//! machine, and then only to those keys. It is one rule for every process that
//! logs in to a Host the app saved.
//!
//! What a machine presented is kept by each process for itself
//! ([`super::Place::presented`]), so one that has not seen the saved machine
//! yet decides by the files alone. It can refuse a Host another process
//! follows. A caller that shakes hands itself notes the key it was shown
//! ([`Destination::presentation`]), as the SSH client of this crate does.
//!
//! Nothing here dials or changes a file that says what is trusted. Around it,
//! a caller:
//! - asks [`OpenSsh::untrusted_jump_host`] before it dials, so a hop `ssh`
//!   would refuse is named. The endpoint's pins hold without that;
//! - takes a key a person accepted in Dure out of its file once their own
//!   files hold one for the name ([`super::AcceptedKeys::retire_superseded`]),
//!   if it trusts that file. Left there, the key would count again once theirs
//!   goes.

use super::trusted::{keys_of_one_machine, trusted_keys};
use super::{Destination, HostKey, KnownHost, OpenSsh, SavedHost, Untrusted, trusted_fingerprints};
use crate::error::SshTransportError;
use std::time::Duration;

/// Where a Host goes now: to the place it was saved with, or to another one of
/// the same machine. Whether a key is trusted there is for [`Self::pins`] to
/// say. Good for one connection: a key revoked since may still be among the
/// pins, so the next one locates the Host again.
#[derive(Debug)]
#[non_exhaustive]
pub struct Located {
    pub destination: Destination,
    /// Where its key is looked up. The keys on file there can be more than the
    /// saved machine's: [`Self::pins`] and [`Self::trusted_keys`] leave the
    /// others out.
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

    /// The same keys whole, as the files hold them now, or why there are none.
    pub fn trusted_keys(&self) -> Result<Vec<HostKey>, Untrusted> {
        let mut keys = trusted_keys(&self.known_host)?;
        if let Some(same_machine) = &self.same_machine {
            keys.retain(|key| same_machine.contains(&key.fingerprint));
        }
        Ok(keys)
    }
}

/// Why a Host is not taken to be anywhere.
#[derive(Debug)]
pub enum NotLocated {
    /// OpenSSH could not say where it goes, or its alias leads to a place the
    /// person has not accepted for it.
    Route(SshTransportError),
    /// Its alias leads elsewhere, and no key is trusted there: none is on
    /// file, every one is revoked, or a file could not be read. So nothing
    /// tells whether it is the saved machine.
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
    /// `limit` is for `ssh -G`. Reading the keys afterwards has its own.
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
