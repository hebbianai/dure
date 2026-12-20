//! Where this computer's SSH profiles reach, and which of them reach one
//! account and one backend (#2498). A backend's messages are on or off
//! whichever of its profiles they come over, and this is the one place that
//! says which profiles those are.
//!
//! It goes by what SSH proves. A server proves it holds one of the host keys
//! its profile pins; a name, an address, a backend's ID and its generation
//! are only said. So:
//! - A link's server is another profile's account ([`Reached::proves`]) when
//!   both log in as the same user and every key the link's profile pins is
//!   pinned by the other too: whichever the server proved, the person trusts
//!   it there. One key in common isn't enough. A pinned key can be one a
//!   server only showed, as `ssh-keyscan` records them, so a server could
//!   have another's key pinned beside its own and prove its own.
//! - That server is also another profile's backend ([`Reached::serves`]) when
//!   both expect the same generation there, or reach the same place. It goes
//!   one way: what a server proves to one profile can be less than what the
//!   other asks for, and then its link never stands in for the other's.
//! - Only what grants nothing goes by what is said, too: refusing a second
//!   consent ([`Reached::is_the_backend_of`]) and turning messages off
//!   ([`backend_of`]). Both do rather too much than too little.
//!
//! Where a profile's keys can't all be named, it shares an account with no
//! other: nothing stands in for a key. A copy of a server that kept its host
//! keys is the same account, and the same backend until either is updated;
//! one with host keys of its own isn't.

use std::fmt::Write as _;
use std::path::Path;

use dure_app::{
    ClientLinkConsentV1, ClientLinkDestinationV1, ClientLinkRelayConsentV1, ClientLinkRelayEndV1,
};
use dure_backend_client::pinned_keys::PinnedKey;
use dure_backend_client::profile_removals::profile_removals;
use dure_backend_client::{
    BackendProfile, ProfileEndpoint, ProfileTransport, RuntimeConfig, SelectedProfile,
    every_pinned_key_of, read_catalog, selected_profile,
};

use super::removed;
use crate::{BackendDispatchError, ServiceState};

/// Where an SSH profile points now and what it pins, as this backend reads
/// them from its own profile catalog.
pub(super) struct Reached {
    pub(super) profile_id: String,
    /// The host, port and user, the backend's endpoint there and the backend
    /// it expects.
    pub(super) destination: ClientLinkDestinationV1,
    /// The digest of the host-key material it pins.
    pub(super) host_key_pin: String,
    /// The generation of the backend it expects: that, not the backend's
    /// name, which every backend shares, tells two backends apart.
    pub(super) generation: String,
    /// Every key its server could prove, or none where they can't all be
    /// named.
    host_keys: Vec<PinnedKey>,
}

impl Reached {
    /// Where `selected` points; `None` for a profile that isn't SSH.
    pub(super) fn of(selected: &SelectedProfile) -> Option<Self> {
        let (
            ProfileTransport::Ssh {
                host,
                port,
                user,
                endpoint,
                ..
            },
            Some(references),
        ) = (&selected.profile.transport, &selected.ssh_references)
        else {
            return None;
        };
        let endpoint = match endpoint {
            ProfileEndpoint::Tcp { host, port } => format!("tcp {host}:{port}"),
            ProfileEndpoint::UnixSocket { path } => format!("unix {}", path.display()),
            ProfileEndpoint::WindowsNamedPipe { name } => format!("pipe {name}"),
        };
        let mut host_key_pin = String::with_capacity(64);
        for byte in references.known_hosts_file.digest {
            let _ = write!(host_key_pin, "{byte:02x}");
        }
        Some(Self {
            profile_id: selected.profile.id.clone(),
            destination: ClientLinkDestinationV1 {
                host: host.clone(),
                port: *port,
                user: user.clone(),
                endpoint,
                backend_id: selected.profile.expected.backend_id.clone(),
            },
            host_key_pin,
            generation: selected.profile.expected.generation.clone(),
            host_keys: every_pinned_key_of(selected).unwrap_or_default(),
        })
    }

    /// Whether `consent` was given for where this profile points and what it
    /// pins.
    pub(super) fn has(&self, consent: &ClientLinkConsentV1) -> bool {
        consent.holds_for(&self.destination, &self.host_key_pin)
    }

    /// Whether a server that proves itself to this profile is `other`'s too,
    /// logged in to as the same user.
    fn proves(&self, other: &Self) -> bool {
        self.destination.user == other.destination.user
            && !self.host_keys.is_empty()
            && self
                .host_keys
                .iter()
                .all(|key| other.host_keys.contains(key))
    }

    /// Whether a link over this profile reads `other`'s backend.
    pub(super) fn serves(&self, other: &Self) -> bool {
        self.proves(other)
            && (self.generation == other.generation
                || self.destination.is_the_place_of(&other.destination))
    }

    /// How many host keys its server could prove.
    pub(super) fn pins(&self) -> usize {
        self.host_keys.len()
    }

    /// Whether this profile and `other` reach one backend by what they expect
    /// and dial: nothing is relayed between the two. Two servers that answer at
    /// one address stay two, and so do a server and its copy once either is
    /// updated.
    pub(super) fn is_one_backend_with(&self, other: &Self) -> bool {
        self.generation == other.generation || self.destination.place() == other.destination.place()
    }

    /// Whether messages are on or off for this profile and `other` together,
    /// and a relay to one may name the other: they expect the same generation,
    /// or either's server proves itself to the other and serves from the same
    /// Dure home, as while only one is pinned again after an update. A claim is
    /// enough here: it can only turn more off, or have a message that names
    /// `other` go to the server of this one, which the person let it go to.
    fn may_share_a_backend(&self, other: &Self) -> bool {
        self.generation == other.generation
            || ((self.proves(other) || other.proves(self))
                && self.destination.is_the_endpoint_of(&other.destination))
    }

    /// Where this profile points and what it pins, as a record keeps it.
    pub(super) fn end(&self) -> ClientLinkRelayEndV1 {
        ClientLinkRelayEndV1 {
            profile_id: self.profile_id.clone(),
            destination: self.destination.clone(),
            host_key_pin: self.host_key_pin.clone(),
        }
    }

    /// Whether the relay's end `end` was given for where this profile points
    /// and what it pins.
    pub(super) fn is_the_end(&self, end: &ClientLinkRelayEndV1) -> bool {
        end.holds_for(&self.destination, &self.host_key_pin)
    }

    /// Whether `kept` is a consent for this profile's backend, so that another
    /// isn't given beside it: one for what this profile reaches, or of another
    /// profile whose link serves it or that expects the same generation. One
    /// that lapsed is also for the place it was given for, whatever was pinned
    /// there: what the person decides now for that place must not be undone
    /// when that profile points there again.
    pub(super) fn is_the_backend_of(&self, home: &Path, kept: &ClientLinkConsentV1) -> bool {
        self.has(kept)
            || (lapsed(home, kept) && self.destination.is_the_place_of(&kept.destination))
            || profile_in(home, &kept.profile_id)
                .is_ok_and(|other| other.generation == self.generation || other.serves(self))
    }
}

/// Whether the profile `kept` was given for points elsewhere now, pins other
/// keys or can't be read.
fn lapsed(home: &Path, kept: &ClientLinkConsentV1) -> bool {
    !profile_in(home, &kept.profile_id).is_ok_and(|now| now.has(kept))
}

/// Where the SSH profile `profile_id` points now and what it pins.
pub(super) fn profile_now(
    state: &ServiceState,
    profile_id: &str,
) -> Result<Reached, BackendDispatchError> {
    profile_in(&state.home, profile_id)
}

/// [`profile_now`], by the profile catalog in `home`.
pub(super) fn profile_in(home: &Path, profile_id: &str) -> Result<Reached, BackendDispatchError> {
    let selected =
        selected_profile(home, &RuntimeConfig::default(), Some(profile_id)).map_err(|_| {
            BackendDispatchError::terminal("client_link_profile_unavailable")
                .with_message("this computer has no usable backend profile with that ID")
        })?;
    Reached::of(&selected).ok_or_else(|| {
        BackendDispatchError::terminal("client_link_profile_not_remote")
            .with_message("consent is for a remote backend reached over SSH")
    })
}

/// Every profile this computer has, or `Err` while the catalog can't be read.
pub(super) fn profile_ids(home: &Path) -> Result<Vec<String>, ()> {
    let catalog = read_catalog(home).map_err(|_| ())?;
    Ok(catalog
        .profiles
        .into_iter()
        .map(|profile| profile.id)
        .collect())
}

/// Every SSH profile but `but` that can be read. One that the record of
/// removed profiles names is left out, also once added again: what was kept
/// for it is for where it pointed before. `Err` while the catalog or that
/// record can't be read.
pub(super) fn others(home: &Path, but: &str) -> Result<Vec<Reached>, ()> {
    let removals = profile_removals(home).map_err(|_| ())?;
    Ok(profile_ids(home)?
        .iter()
        .filter(|profile_id| *profile_id != but && !removed(&removals, profile_id))
        .filter_map(|profile_id| profile_in(home, profile_id).ok())
        .collect())
}

/// Where the link under `consent` reads. `Err` while that can't be read, or
/// once its profile points elsewhere than the consent was given for: the
/// server it reads proved nothing to the profile as it is now.
fn linked(home: &Path, consent: &ClientLinkConsentV1) -> Result<Reached, ()> {
    profile_in(home, &consent.profile_id)
        .ok()
        .filter(|own| own.has(consent))
        .ok_or(())
}

/// The profiles whose introductions and Runs a link under `consent` goes by:
/// its own, and every other of the account its server proved it is. `Err`
/// while they can't be read, or where the consent holds no more: nobody is
/// told then that there is no such agent or Run.
pub(super) fn account_of(home: &Path, consent: &ClientLinkConsentV1) -> Result<Vec<Reached>, ()> {
    let own = linked(home, consent)?;
    let mut account = others(home, &own.profile_id)?;
    account.retain(|other| own.proves(other));
    account.insert(0, own);
    Ok(account)
}

/// Which of `relays`, each of which holds, a message goes by that the link
/// under `consent` read and that names the profile `named`: the one between
/// these two, or one between others of the same two backends. The server it
/// came from must have proved, to the link, that it is the one the relay lets
/// in. The message goes to the server the relay names, and to no other.
/// `Err` while the profiles can't be read, or where the consent holds no more.
pub(super) fn relay_for<'a>(
    home: &Path,
    consent: &ClientLinkConsentV1,
    relays: &'a [ClientLinkRelayConsentV1],
    named: &str,
) -> Result<Option<&'a ClientLinkRelayConsentV1>, ()> {
    profile_ids(home)?;
    let link = linked(home, consent)?;
    let other = profile_in(home, named).ok();
    let lets_in = |from: &str| {
        from == link.profile_id || profile_in(home, from).is_ok_and(|from| link.serves(&from))
    };
    let goes_to = |to: &str| {
        to == named
            || profile_in(home, to)
                .ok()
                .zip(other.as_ref())
                .is_some_and(|(to, other)| to.may_share_a_backend(other))
    };
    Ok(relays
        .iter()
        .find(|relay| relay.is_pair(&link.profile_id, named))
        .or_else(|| {
            relays
                .iter()
                .find(|relay| lets_in(&relay.from.profile_id) && goes_to(&relay.to.profile_id))
        }))
}

/// The other profiles that messages are on or off for together with
/// `profile_id`, as [`backend_of`] says it of the catalog now.
pub(super) fn also_for(home: &Path, profile_id: &str) -> Vec<String> {
    let mut backend = backend_of(home, profile_id, &[]);
    backend.retain(|other| other != profile_id);
    backend
}

/// `profile_id` and every other profile that may reach its backend, for
/// turning messages off there: what is turned off on one is off on all.
/// - Every profile that expects the same generation, whatever it pins, and
///   also while its keys can't be read: the catalog says which it expects.
/// - Each of the same account, whichever of the two pins more, with the same
///   Dure home there under any host name: after an update, two Hosts aren't
///   pinned to the new generation at the same moment.
/// - Any with a consent in `kept` that was given for what this one reaches,
///   or that lapsed and was given for the same place, so that it doesn't hold
///   again later.
pub(super) fn backend_of(
    home: &Path,
    profile_id: &str,
    kept: &[ClientLinkConsentV1],
) -> Vec<String> {
    let mut backend = vec![profile_id.to_owned()];
    if let Ok(catalog) = read_catalog(home) {
        let expects = |profile: &BackendProfile| profile.expected.generation.clone();
        let own = catalog
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .map(expects);
        backend.extend(
            catalog
                .profiles
                .iter()
                .filter(|profile| Some(expects(profile)) == own)
                .map(|profile| profile.id.clone()),
        );
    }
    if let Ok(own) = profile_in(home, profile_id) {
        backend.extend(
            others(home, profile_id)
                .unwrap_or_default()
                .into_iter()
                .filter(|other| own.may_share_a_backend(other))
                .map(|other| other.profile_id),
        );
        backend.extend(
            kept.iter()
                .filter(|kept| {
                    own.has(kept)
                        || (lapsed(home, kept)
                            && own.destination.is_the_place_of(&kept.destination))
                })
                .map(|kept| kept.profile_id.clone()),
        );
    }
    backend.sort_unstable();
    backend.dedup();
    backend
}
