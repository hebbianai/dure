//! The places config aliases lead to, and the host key each has presented.
//!
//! A known_hosts name can hold the keys of several machines, so a trusted key
//! alone does not say which of them a Host was saved with. The key that was
//! presented there does. It is kept while the process runs: after a restart
//! the Host's own connection presents it again, and until then known_hosts
//! decides, where it holds one key of each type for the name.

use crate::session::SshEndpoint;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

/// Where an alias leads: the account and address, and the known_hosts name of
/// the machine there.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Place {
    alias: String,
    user: String,
    host: String,
    port: u16,
    known_as: String,
}

impl Place {
    pub(super) fn new(alias: &str, user: &str, endpoint: &SshEndpoint, known_as: String) -> Self {
        Self {
            alias: alias.to_string(),
            user: user.to_string(),
            host: endpoint.host.to_ascii_lowercase(),
            port: endpoint.port,
            known_as,
        }
    }

    /// Records the key a machine proved to hold here, trusted or not.
    pub fn record_presented(&self, fingerprint: &str) {
        presented().insert(self.clone(), fingerprint.to_string());
    }

    /// The fingerprint of the key that was presented here last.
    #[must_use]
    pub fn presented(&self) -> Option<String> {
        presented().get(self).cloned()
    }
}

fn presented() -> MutexGuard<'static, HashMap<Place, String>> {
    static PRESENTED: LazyLock<Mutex<HashMap<Place, String>>> = LazyLock::new(Mutex::default);
    PRESENTED.lock().unwrap_or_else(PoisonError::into_inner)
}
