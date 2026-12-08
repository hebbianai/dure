//! What an author signs: a message, and each edit of it.
//!
//! A message is named by what its author signed: who they are, the device
//! that posted it and its client id. The host assigns device ids, so one alone
//! names nobody. It assigns sequence numbers too, and no signature covers one.

use serde::{Deserialize, Serialize};

use super::input::{Purpose, sha256};
use super::{IdentityKeys, KeyUnavailable, PublicKey, Signature, SigningInput};
use crate::id::{ClientId, DeviceId, OrgId, PrincipalId, ResourceId};

/// A message, by the part of it that its author signed.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageName {
    /// The author.
    pub principal: PrincipalId,
    /// The device that posted it.
    pub device: DeviceId,
    pub client_id: ClientId,
}

/// A message as it reads now, with everything its author's signature
/// covers. Files and whom an agent wrote it for are not among them: a
/// message that has either is not one of these.
#[derive(Clone, Copy, Debug)]
pub struct Written<'a> {
    pub name: &'a MessageName,
    pub conversation: &'a ResourceId,
    /// The top-level message of the thread this one replies in, as that
    /// message's author signed it.
    pub thread_root: Option<&'a MessageName>,
    /// The author's clock when the message was first signed.
    pub sent_at_ms: u64,
    pub body: &'a str,
    pub mentions: &'a [PrincipalId],
}

/// Which version of a message a signature is on, and which device made it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub by: DeviceId,
    /// How often the message was edited. Zero is as it was posted.
    pub revision: u64,
    /// The author's clock at the edit. Only an edit has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at_ms: Option<u64>,
}

impl Version {
    /// A message as `device` posts it.
    pub fn posted(device: DeviceId) -> Self {
        Self {
            by: device,
            revision: 0,
            edited_at_ms: None,
        }
    }
}

/// The signature on a message as it now reads.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MessageSignature {
    #[serde(flatten)]
    pub version: Version,
    pub value: Signature,
}

impl Written<'_> {
    /// What the author signs for this version. `None` when the version
    /// contradicts itself: a message as it was posted is signed by the
    /// device that posted it and has no time of an edit, and an edit has
    /// one.
    pub fn signing_input(&self, organization: &OrgId, version: &Version) -> Option<SigningInput> {
        let start = |purpose| {
            SigningInput::new(purpose)
                .text(version.by.as_str())
                .text(organization.as_str())
                .text(self.name.principal.as_str())
                .text(self.conversation.as_str())
                .tuple(self.thread_root.map(|root| {
                    [
                        root.principal.as_str(),
                        root.device.as_str(),
                        root.client_id.as_str(),
                    ]
                }))
        };
        let client_id = self.name.client_id.as_str();
        let input = match (version.revision, version.edited_at_ms) {
            (0, None) if version.by == self.name.device => start(Purpose::Message)
                .text(client_id)
                .number(self.sent_at_ms),
            (1.., Some(edited_at_ms)) => start(Purpose::Edit)
                .text(self.name.device.as_str())
                .text(client_id)
                .number(version.revision)
                .number(self.sent_at_ms)
                .number(edited_at_ms),
            _ => return None,
        };
        Some(
            input
                .bytes(&sha256(self.body.as_bytes()))
                .set(self.mentions.iter().map(PrincipalId::as_str)),
        )
    }

    /// Signs this version with the private half of the device's `key`.
    pub fn sign(
        &self,
        organization: &OrgId,
        version: Version,
        keys: &dyn IdentityKeys,
        key: &PublicKey,
    ) -> Result<MessageSignature, NotSigned> {
        let input = self
            .signing_input(organization, &version)
            .ok_or(NotSigned::Version)?;
        let value = keys.sign(key, &input).map_err(NotSigned::Key)?;
        Ok(MessageSignature { version, value })
    }
}

/// Why a message was not signed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotSigned {
    /// The version contradicts itself ([`Written::signing_input`]).
    Version,
    Key(KeyUnavailable),
}
