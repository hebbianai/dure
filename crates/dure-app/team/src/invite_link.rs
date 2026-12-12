//! What an invite link says (contract D0 5.1). `dure-hub-client` wraps the
//! document in `dure-team:1?i=…`; the document is the team contract's.
//!
//! The link holds the invite key's seed, so it is a secret until it is used:
//! nothing here writes the seed anywhere but into the document itself.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::conversation::check_called;
use crate::id::{InviteId, OrgId};
use crate::identity::{Malformed, PublicKey, hex};

/// The longest route or fingerprint a link names.
const MAX_ROUTE_BYTES: usize = 256;

/// The document of one invite link.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteLink {
    /// The relay's `host:port`, for the join's dials only: once joined, the app
    /// follows the route the host itself states.
    pub relay: String,
    /// The hub's relay id for team traffic, for the join's dials only.
    pub server_id: String,
    /// The host's fingerprint, as the hub writes it. Trusted from the link, and
    /// covered by the code both people compare.
    pub host_fingerprint: String,
    /// Trusted from the link, and covered by the code.
    pub organization_id: OrgId,
    pub invite_id: InviteId,
    /// The seed of the invite's key: who holds the link holds the invite.
    pub invite_key: InviteSeed,
    /// The organization's root key. Trusted from the link, and covered by the
    /// code.
    pub root_key: PublicKey,
    /// A hint: the expiry that counts is the invite statement's.
    pub expires_at_ms: u64,
    /// A hint, shown before joining.
    pub organization_name: String,
    /// A hint, shown before joining.
    pub inviter_name: String,
}

/// Why a document is no invite link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BadLink {
    /// It does not read as one.
    Unreadable,
    /// A route or the fingerprint is empty, too long or holds a control
    /// character, or a name is not one a person could be called by.
    Field(&'static str),
}

impl fmt::Display for BadLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable => formatter.write_str("this invite link cannot be read"),
            Self::Field(field) => write!(formatter, "this invite link's {field} is not usable"),
        }
    }
}

impl std::error::Error for BadLink {}

impl InviteLink {
    /// The link a document says, checked. What it holds besides is passed
    /// over, as a newer build may add to it.
    ///
    /// # Errors
    /// See [`BadLink`].
    pub fn read(document: &[u8]) -> Result<Self, BadLink> {
        let link: Self = serde_json::from_slice(document).map_err(|_| BadLink::Unreadable)?;
        link.check()?;
        Ok(link)
    }

    /// The document of this link.
    pub fn written(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    fn check(&self) -> Result<(), BadLink> {
        let routes = [
            ("relay", &self.relay),
            ("server", &self.server_id),
            ("fingerprint", &self.host_fingerprint),
        ];
        for (field, text) in routes {
            let dialed = !text.trim().is_empty() && text.len() <= MAX_ROUTE_BYTES;
            if !dialed || text.chars().any(char::is_control) {
                return Err(BadLink::Field(field));
            }
        }
        // Shown to a person before joining, as the crate's own rule for what
        // someone is called allows: no character that is not drawn, that turns
        // a line around, or a blank at either end.
        let names = [
            ("organization name", &self.organization_name),
            ("inviter name", &self.inviter_name),
        ];
        for (field, name) in names {
            check_called(name).map_err(|_| BadLink::Field(field))?;
        }
        Ok(())
    }
}

/// The 32 bytes an invite key is made from, as 64 lowercase hex digits in a
/// document. It is a secret: it is never shown, and its `{:?}` says only what
/// it is.
#[derive(Clone, Eq, PartialEq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct InviteSeed([u8; 32]);

impl InviteSeed {
    pub const fn new(seed: [u8; 32]) -> Self {
        Self(seed)
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for InviteSeed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("InviteSeed(..)")
    }
}

impl TryFrom<String> for InviteSeed {
    type Error = Malformed;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        hex::from_hex(&text).map(Self)
    }
}

impl From<InviteSeed> for String {
    fn from(seed: InviteSeed) -> Self {
        seed.0.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}
