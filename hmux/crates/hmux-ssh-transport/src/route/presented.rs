//! The places config aliases lead to, and the host key each has presented.
//!
//! A known_hosts name can hold the keys of several machines, so a trusted key
//! alone does not say which of them a Host was saved with. The key that was
//! presented there does. It is kept while the process runs: after a restart
//! the Host's own connection presents it again, and until then known_hosts
//! decides, where it holds one key of each type for the name.
//!
//! A Host saved before Dure kept a [`RouteDigest`](super::RouteDigest) learns
//! the one its alias takes from a connection that reached it where it was
//! saved, at a key the connection pins ([`LearnedRoute`]). Whoever saves Hosts
//! is told, and records it with the Host.

use crate::session::SshEndpoint;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};

/// Where an alias leads: the account and address, the known_hosts name of the
/// machine there, and how the alias reaches it, where that is known.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Place {
    alias: String,
    user: String,
    host: String,
    port: u16,
    known_as: String,
    route_digest: Option<String>,
}

impl Place {
    pub(super) fn new(
        alias: &str,
        user: &str,
        endpoint: &SshEndpoint,
        known_as: String,
        route_digest: Option<String>,
    ) -> Self {
        Self {
            alias: alias.to_string(),
            user: user.to_string(),
            host: endpoint.host.to_ascii_lowercase(),
            port: endpoint.port,
            known_as,
            route_digest,
        }
    }

    /// Records the key a machine proved to hold here, trusted or not. Only
    /// [`Presentation::note`] decides which keys are recorded where.
    pub(crate) fn record_presented(&self, fingerprint: &str) {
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

/// What a connection notes about the key the machine at the end of an alias
/// presents, decided before it connects ([`super::Destination::presentation`]).
#[derive(Clone, Debug)]
pub struct Presentation {
    /// Where the key is recorded: where the Host was saved, if the alias still
    /// leads there, and otherwise where it leads now.
    pub(super) place: Place,
    pub(super) where_saved: bool,
    /// The route a Host saved without one learns from a key pinned there.
    pub(super) learns: Option<LearnedRoute>,
}

impl Presentation {
    /// Notes `fingerprint`, which the connection `pinned` or not. A stranger
    /// that answers where the Host was saved is not its machine, so only a
    /// pinned key is recorded there. Elsewhere any key is, so a stranger there
    /// is never taken for the saved machine.
    pub fn note(&self, fingerprint: &str, pinned: bool) {
        if self.where_saved && !pinned {
            return;
        }
        self.place.record_presented(fingerprint);
        // Only where saved, so the key is one the connection pins.
        if let (Some(learned), Some(tell)) = (&self.learns, ON_LEARNED.get()) {
            tell(learned);
        }
    }
}

/// The route a Host saved without one takes: its alias reached the machine it
/// was saved with, which presented a key the connection pins. The Host is
/// named by what it was saved with.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LearnedRoute {
    pub alias: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// The known_hosts name the Host was saved with, if it was.
    pub known_hosts_name: Option<String>,
    /// The [`RouteDigest`](super::RouteDigest) to save with it, as text.
    pub route_digest: String,
}

type Tell = Box<dyn Fn(&LearnedRoute) + Send + Sync>;

static ON_LEARNED: OnceLock<Tell> = OnceLock::new();

/// Calls `tell` with each route a connection learns for a Host saved without
/// one, from either SSH client. Only the first call sets it.
pub fn tell_learned_routes_to(tell: impl Fn(&LearnedRoute) + Send + Sync + 'static) {
    let _ = ON_LEARNED.set(Box::new(tell));
}
