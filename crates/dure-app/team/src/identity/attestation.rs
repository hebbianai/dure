//! A device's word that it sent a command, and whether its person was there.

use serde::{Deserialize, Serialize};

use super::input::{Purpose, sha256};
use super::{IdentityKeys, KeyUnavailable, PublicKey, Signature, SigningInput};
use crate::id::{ClientId, DeviceId, OrgId};

/// The command an attestation is about, as each end knows it for itself.
#[derive(Clone, Copy, Debug)]
pub struct SentCommand<'a> {
    pub organization: &'a OrgId,
    pub client_id: &'a ClientId,
    /// The exact bytes that were sent. The host hashes what it received
    /// before it decodes any of it, so there is no second way to read them.
    pub bytes: &'a [u8],
}

/// What a device signs beside every command.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attestation {
    pub device: DeviceId,
    /// Whether the operating system confirmed, for this command, that the
    /// person was there. What it counts for depends on what guards the
    /// device's keys, and that is the policy's to say.
    pub presence: bool,
    pub signature: Signature,
}

impl Attestation {
    /// Signs `command` with the private half of the device's `key`.
    pub fn sign(
        command: &SentCommand<'_>,
        device: DeviceId,
        presence: bool,
        keys: &dyn IdentityKeys,
        key: &PublicKey,
    ) -> Result<Self, KeyUnavailable> {
        let signature = keys.sign(key, &signing_input(command, &device, presence))?;
        Ok(Self {
            device,
            presence,
            signature,
        })
    }

    /// Whether the holder of `key`, the key the host has for this device,
    /// signed exactly this command with this presence. One that does not
    /// hold refuses the command. It is never read as "not attested".
    pub fn holds(
        &self,
        command: &SentCommand<'_>,
        key: &PublicKey,
        keys: &dyn IdentityKeys,
    ) -> bool {
        let input = signing_input(command, &self.device, self.presence);
        keys.verify(key, &input, &self.signature)
    }
}

fn signing_input(command: &SentCommand<'_>, device: &DeviceId, presence: bool) -> SigningInput {
    SigningInput::new(Purpose::Attestation)
        .text(device.as_str())
        .text(command.organization.as_str())
        .text(command.client_id.as_str())
        .bytes(&sha256(command.bytes))
        .flag(presence)
}
