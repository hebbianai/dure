//! How a member's device says who it is when it connects: `dk1`.
//!
//! The credential holds no secret. It is a signature over this one TLS
//! session, so a captured one opens nothing else, and the host keeps public
//! keys only.

use std::fmt;

use super::{IdentityKeys, KeyUnavailable, Malformed, PublicKey, Signature, SigningInput};
use crate::id::{DeviceId, InvalidToken, OrgId};

const PURPOSE: &str = "dure.team.device-hello/v1";
/// What the text of a device credential begins with: the form's name and
/// its version.
const SCHEME: &str = "dk1.";

/// The certificate a host is pinned by, as its fingerprint is written
/// everywhere: `SHA256:` and 43 characters of unpadded base64.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostFingerprint(String);

impl HostFingerprint {
    const PREFIX: &'static str = "SHA256:";
    const DIGEST_CHARACTERS: usize = 43;

    pub fn new(value: impl Into<String>) -> Result<Self, InvalidToken> {
        let value = value.into();
        let invalid = |reason| InvalidToken {
            what: "hostFingerprint",
            reason,
        };
        let digest = value
            .strip_prefix(Self::PREFIX)
            .ok_or_else(|| invalid("not_sha256"))?;
        if digest.len() != Self::DIGEST_CHARACTERS {
            return Err(invalid("wrong_length"));
        }
        let base64 = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/');
        if !digest.bytes().all(base64) {
            return Err(invalid("invalid_character"));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The value both ends of one TLS session derive from it, and nobody else
/// can: the session's exported keying material.
#[derive(Clone, Eq, PartialEq)]
pub struct SessionBinding([u8; 32]);

impl SessionBinding {
    pub const fn new(exported: [u8; 32]) -> Self {
        Self(exported)
    }
}

/// It is never printed: it belongs to one live session.
impl fmt::Debug for SessionBinding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SessionBinding(..)")
    }
}

/// What a device's key signs to open one connection: this device, in this
/// organization, at this host, in this TLS session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceHello {
    pub organization: OrgId,
    pub device: DeviceId,
    pub host: HostFingerprint,
    pub session: SessionBinding,
}

impl DeviceHello {
    pub fn signing_input(&self) -> SigningInput {
        SigningInput::new(PURPOSE)
            .text(self.device.as_str())
            .text(self.organization.as_str())
            .text(self.host.as_str())
            .bytes(&self.session.0)
    }

    /// Signs it with the device's key.
    pub fn sign(
        &self,
        keys: &dyn IdentityKeys,
        key: &PublicKey,
    ) -> Result<DeviceCredential, KeyUnavailable> {
        Ok(DeviceCredential {
            device: self.device.clone(),
            signature: keys.sign(key, &self.signing_input())?,
        })
    }
}

/// A device credential as it travels: `dk1.<device id>.<signature>`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceCredential {
    pub device: DeviceId,
    pub signature: Signature,
}

impl DeviceCredential {
    /// Whether a text claims to be a device credential, so that a transport
    /// sends it here and treats it as nothing else.
    pub fn claims(text: &str) -> bool {
        text.starts_with(SCHEME)
    }

    /// An id may hold a dot and a signature never does, so the last dot
    /// divides them.
    pub fn parse(text: &str) -> Result<Self, Malformed> {
        let (device, signature) = text
            .strip_prefix(SCHEME)
            .and_then(|rest| rest.rsplit_once('.'))
            .ok_or(Malformed::Scheme)?;
        Ok(Self {
            device: DeviceId::new(device).map_err(|_| Malformed::Device)?,
            signature: Signature::parse(signature)?,
        })
    }

    /// Whether the holder of `key`, the key the host has for this device,
    /// signed exactly `hello`. The host builds `hello` from its own
    /// organization, fingerprint and session, and takes none of them from
    /// the caller.
    pub fn opens(&self, hello: &DeviceHello, keys: &dyn IdentityKeys, key: &PublicKey) -> bool {
        self.device == hello.device && keys.verify(key, &hello.signing_input(), &self.signature)
    }
}

impl fmt::Display for DeviceCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{SCHEME}{}.{}", self.device, self.signature)
    }
}
