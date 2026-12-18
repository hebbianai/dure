//! What this computer keeps of how a phone registers its alerts (#660 S3).
//!
//! A phone that has spoken V2 to this computer is sent alerts over `/v2`
//! only, with the grant it handed over: v1 has no epoch, so a phone that
//! later forgot this computer could not take a v1 registration back. The
//! device's own `registered` keeps its v1 meaning (#1605) and stays false for
//! such a phone, so a backend from before V2 sends it nothing. An app-hosted
//! hub from before V2 sends v1 to every phone that takes alerts, which only
//! a computer on the service's v1 allowlist gets through.
//!
//! The record decides, not the last answer a host remembers: a host that
//! starts again reads the same file, and never registers a V2 phone on its
//! own (only the phone's sync does, in the foreground, where it answers the
//! service's challenge without a banner).

use dure_hub_protocol::push::{
    PushGrant, PushGrantClaims, PushGrantClaimsRead, PushKind, PushPreference, PushSubscription,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// How a phone registers its alerts with this computer, once it spoke V2.
#[derive(Clone, PartialEq, Eq)]
pub enum PushApi {
    /// Alerts go over `/v2` with `grant`, once the service registered it.
    V2 {
        /// The grant as the phone handed it over. None when it was refused
        /// or alerts are off.
        grant: Option<PushGrant>,
        /// Whether the service registered this grant, or one of the same key
        /// and no older epoch it renews.
        registered: bool,
    },
    /// A V2 phone the computer registered over `/v1` with the custom service
    /// at `origin`, which serves no `/v2`. The device's `registered` says
    /// whether it took it. Alerts go over `/v1` to that service alone.
    V1Fallback { origin: String },
    /// A record this build cannot read, as a later build may keep: nothing
    /// is sent, nothing is asked, and it is written back as it was.
    Unknown(serde_json::Value),
}

/// A record in a log shows the grant by its key id alone (`PushGrant`'s own
/// `Debug`), and nothing of one this build cannot read, which may hold a
/// token or a grant.
impl std::fmt::Debug for PushApi {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::V2 { grant, registered } => formatter
                .debug_struct("V2")
                .field("grant", grant)
                .field("registered", registered)
                .finish(),
            Self::V1Fallback { origin } => formatter
                .debug_struct("V1Fallback")
                .field("origin", origin)
                .finish(),
            Self::Unknown(_) => formatter.write_str("Unknown(<unread record>)"),
        }
    }
}

/// The records this build reads and writes.
#[derive(Serialize, Deserialize)]
#[serde(tag = "api", rename_all = "snake_case")]
enum Known {
    V2 {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grant: Option<PushGrant>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        registered: bool,
    },
    V1Fallback {
        origin: String,
    },
}

impl Serialize for PushApi {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::V2 { grant, registered } => Known::V2 {
                grant: grant.clone(),
                registered: *registered,
            }
            .serialize(serializer),
            Self::V1Fallback { origin } => Known::V1Fallback {
                origin: origin.clone(),
            }
            .serialize(serializer),
            Self::Unknown(raw) => raw.serialize(serializer),
        }
    }
}

/// One record that cannot be read never takes the device list with it.
impl<'de> Deserialize<'de> for PushApi {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = serde_json::Value::deserialize(deserializer)?;
        Ok(match serde_json::from_value::<Known>(raw.clone()) {
            Ok(Known::V2 { grant, registered }) => Self::V2 { grant, registered },
            Ok(Known::V1Fallback { origin }) => Self::V1Fallback { origin },
            Err(_) => Self::Unknown(raw),
        })
    }
}

/// What Settings says of one phone's alerts. Never a token or grant: only
/// whether alerts reach it, and until when.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AlertState {
    /// Alerts reach the phone, of every kind or approvals only. A V2 phone's
    /// until `renews_by` (Unix seconds), unless Dure opens on it before.
    On {
        preference: PushPreference,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        renews_by: Option<u64>,
    },
    /// A phone that spoke V2 the service does not take now, or whose grant
    /// has ended. Its own sync, when Dure opens on it, mends that.
    Paused,
    /// A phone from before V2 the service does not take: a newer Dure on the
    /// phone would.
    UpdatePhone,
    /// The phone takes no alerts from this computer.
    Off,
    /// A state a later computer names.
    #[serde(other)]
    Unknown,
}

impl AlertState {
    /// Whether this computer would send the phone an alert of `kind`, as far
    /// as the state says: only a phone that asked for none of that kind is
    /// ruled out.
    #[must_use]
    pub fn may_take(self, kind: PushKind) -> bool {
        match self {
            Self::On { preference, .. } => preference.accepts(kind),
            Self::Off => false,
            Self::Paused | Self::UpdatePhone | Self::Unknown => true,
        }
    }

    /// Read a device's `alerts` from a computer that may be newer: a value
    /// this app cannot read is unknown, and never fails the device list.
    pub fn read_lenient<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Self>, D::Error> {
        Ok(Option::<serde_json::Value>::deserialize(deserializer)?
            .map(|value| serde_json::from_value(value).unwrap_or(Self::Unknown)))
    }
}

/// How an alert reaches a phone now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertRoute<'a> {
    V1,
    V2(&'a PushGrant),
}

impl PushApi {
    /// The record once the phone hands over `grant` for a subscription.
    ///
    /// The phone signs a new grant at every sync. One of the same key and no
    /// older epoch renews what the service registered, and alerts go on with
    /// it while the service is asked: the service sends for the bound key at
    /// that epoch, so a register it does not answer now stops nothing.
    #[must_use]
    pub fn handed(&self, grant: Option<PushGrant>) -> Self {
        let registered = matches!(
            (self, &grant),
            (Self::V2 { grant: Some(held), registered: true }, Some(new)) if renews(held, new)
        );
        Self::V2 { grant, registered }
    }

    /// The record once the phone sends `subscription` without a grant (V1):
    /// the grant is kept only while it still names that subscription.
    #[must_use]
    pub fn kept_for(&self, subscription: Option<&PushSubscription>) -> Self {
        match self {
            Self::V2 { grant, registered } => {
                let grant = grant
                    .clone()
                    .filter(|grant| subscription.is_some_and(|s| names(grant, s)));
                let registered = *registered && grant.is_some();
                Self::V2 { grant, registered }
            }
            other => other.clone(),
        }
    }
}

/// Whether `new` renews `held`: the same grant, or one of the same key whose
/// epoch is no lower. A later claims version is read as no renewal.
fn renews(held: &PushGrant, new: &PushGrant) -> bool {
    if held == new {
        return true;
    }
    let epoch = |grant: &PushGrant| match grant.read_claims() {
        Ok(PushGrantClaimsRead::Known(claims)) => Some(claims.epoch),
        _ => None,
    };
    held.key() == new.key()
        && matches!((epoch(held), epoch(new)), (Some(old), Some(now)) if now >= old)
}

/// Whether a grant a phone hands over may be kept: it names this computer
/// (`hub`, the fingerprint the phone pinned) and the subscription. These are
/// cheap checks only. Whether the phone's key signed it is the service's to
/// verify, and a later claims version is the phone's and the service's to
/// agree on.
#[must_use]
pub fn fits(grant: &PushGrant, subscription: &PushSubscription, hub: &str) -> bool {
    match grant.read_claims() {
        Ok(PushGrantClaimsRead::Known(claims)) => {
            claims.hub == hub && claims_name(&claims, subscription)
        }
        Ok(PushGrantClaimsRead::Unknown { .. }) => true,
        Err(_) => false,
    }
}

/// Whether the grant names this subscription: its token, environment and
/// preference. A later claims version this build cannot read is the phone's
/// and the service's to agree on, so it is taken as naming it.
#[must_use]
pub fn names(grant: &PushGrant, subscription: &PushSubscription) -> bool {
    match grant.read_claims() {
        Ok(PushGrantClaimsRead::Known(claims)) => claims_name(&claims, subscription),
        Ok(PushGrantClaimsRead::Unknown { .. }) => true,
        Err(_) => false,
    }
}

fn claims_name(claims: &PushGrantClaims, subscription: &PushSubscription) -> bool {
    claims.token == subscription.token
        && claims.environment == subscription.environment
        && claims.preference == subscription.preference
}

/// When the grant ends, in Unix seconds. None for a claims version this build
/// cannot read: the service decides.
#[must_use]
pub fn expires_at(grant: &PushGrant) -> Option<u64> {
    match grant.read_claims() {
        Ok(PushGrantClaimsRead::Known(claims)) => Some(claims.expires_at),
        _ => None,
    }
}

#[cfg(test)]
#[path = "record_tests.rs"]
mod tests;
