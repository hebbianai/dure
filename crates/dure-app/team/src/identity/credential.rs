//! How a connection says who opens it: a member's device with `dk1`, an
//! invited person with `inv1`.
//!
//! A credential holds no secret. It is a signature over this one TLS
//! session, so a captured one opens nothing else, and the host keeps public
//! keys only.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::input::Purpose;
use super::{IdentityKeys, KeyUnavailable, Malformed, PublicKey, Signature, SigningInput};
use crate::id::{DeviceId, InviteId, OrgId};

/// What every member device's id begins with. A paired phone's begins with
/// something else, so neither is ever looked up as the other.
const MEMBER_DEVICE: &str = "mdev-";

/// The SHA-256 of the certificate a host is pinned by.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HostFingerprint([u8; 32]);

impl HostFingerprint {
    pub const fn new(digest: [u8; 32]) -> Self {
        Self(digest)
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// One TLS session with one organization's host, as each end knows it for
/// itself. Neither takes any of it from the other.
#[derive(Clone, Eq, PartialEq)]
pub struct Session {
    pub organization: OrgId,
    pub host: HostFingerprint,
    /// What both ends derive from the session and nobody else can: 32 bytes
    /// of its exported keying material.
    pub exported: [u8; 32],
}

/// What was exported is never printed: it belongs to one live session.
impl fmt::Debug for Session {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Session")
            .field("organization", &self.organization)
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

/// Who opens a connection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Opener {
    /// A member's device, with the key its host has for it.
    Device(DeviceId),
    /// Whoever holds an invite's key. They may join, and nothing else.
    Invite(InviteId),
}

impl Opener {
    const DEVICE: &'static str = "dk1.";
    const INVITE: &'static str = "inv1.";

    fn scheme(&self) -> &'static str {
        match self {
            Self::Device(_) => Self::DEVICE,
            Self::Invite(_) => Self::INVITE,
        }
    }

    fn id(&self) -> &str {
        match self {
            Self::Device(id) => id.as_str(),
            Self::Invite(id) => id.as_str(),
        }
    }

    fn purpose(&self) -> Purpose {
        match self {
            Self::Device(_) => Purpose::DeviceHello,
            Self::Invite(_) => Purpose::InviteHello,
        }
    }

    pub fn signing_input(&self, session: &Session) -> SigningInput {
        SigningInput::new(self.purpose())
            .text(self.id())
            .text(session.organization.as_str())
            .bytes(session.host.as_bytes())
            .bytes(&session.exported)
    }
}

/// A credential as it travels: its scheme, who it is for and a signature,
/// such as `dk1.mdev-7f3a.<128 hexadecimal digits>`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Credential {
    pub opener: Opener,
    pub signature: Signature,
}

impl Credential {
    /// Opens `session` with the private half of `key`.
    pub fn sign(
        opener: Opener,
        session: &Session,
        keys: &dyn IdentityKeys,
        key: &PublicKey,
    ) -> Result<Self, KeyUnavailable> {
        let signature = keys.sign(key, &opener.signing_input(session))?;
        Ok(Self { opener, signature })
    }

    /// Whether a text claims to be one of these, well formed or not. A
    /// transport that sees one treats it as nothing else.
    pub fn claims(text: &str) -> bool {
        text.starts_with(Opener::DEVICE) || text.starts_with(Opener::INVITE)
    }

    /// Reads one. An id may hold a dot and a signature never does, so the
    /// last dot divides them.
    pub fn parse(text: &str) -> Result<Self, Malformed> {
        let (scheme, rest) = [Opener::DEVICE, Opener::INVITE]
            .into_iter()
            .find_map(|scheme| Some((scheme, text.strip_prefix(scheme)?)))
            .ok_or(Malformed::Scheme)?;
        let (id, signature) = rest.rsplit_once('.').ok_or(Malformed::Length)?;
        let opener = if scheme == Opener::DEVICE {
            if !id.starts_with(MEMBER_DEVICE) {
                return Err(Malformed::Id);
            }
            DeviceId::new(id).map(Opener::Device)
        } else {
            InviteId::new(id).map(Opener::Invite)
        };
        Ok(Self {
            opener: opener.map_err(|_| Malformed::Id)?,
            signature: Signature::parse(signature)?,
        })
    }

    /// Whether the holder of `key` signed this for exactly this session.
    /// `key` is the one the host has for the opener, never one it was sent.
    pub fn opens(&self, session: &Session, key: &PublicKey, keys: &dyn IdentityKeys) -> bool {
        keys.verify(key, &self.opener.signing_input(session), &self.signature)
    }
}

impl fmt::Display for Credential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { opener, signature } = self;
        write!(formatter, "{}{}.{signature}", opener.scheme(), opener.id())
    }
}

/// What an app knows of how often its device's key has opened a session. The
/// host counts every time the key proved itself and says the number when it
/// opens one.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyUses {
    /// The host's number when it last opened a session.
    counted: u64,
    /// How often the app has asked since, answered or not.
    asked: u64,
}

impl KeyUses {
    /// The app is about to ask.
    pub fn ask(&mut self) {
        self.asked = self.asked.saturating_add(1);
    }

    /// The host opened a session and says its number. Whether the key was
    /// also used somewhere else: it says so and does not prevent it. The
    /// count starts again from the host's number, so an attempt that never
    /// arrived hides a foreign one only until now.
    pub fn opened(&mut self, uses: u64) -> bool {
        let elsewhere = uses > self.counted.saturating_add(self.asked);
        *self = Self {
            counted: uses,
            asked: 0,
        };
        elsewhere
    }
}
