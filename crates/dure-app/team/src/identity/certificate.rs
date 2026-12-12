//! What a person signs about a device, and an owner about an invite.

use serde::{Deserialize, Serialize};

use super::input::Purpose;
use super::statement::{Signed, Statement};
use super::{PublicKey, SigningInput};
use crate::id::{DeviceId, DeviceKind, KeystoreClass, OrgId, PrincipalId, ResourceId, RoleName};

/// A person's word that a device is theirs, signed with their person key.
pub type DeviceCertificate = Signed<MemberDevice>;
/// An owner's word on what an invite gives, signed with their person key.
pub type InviteStatement = Signed<Invitation>;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberDevice {
    pub principal: PrincipalId,
    pub device: DeviceId,
    pub device_key: PublicKey,
    pub device_kind: DeviceKind,
    pub keystore_class: KeystoreClass,
}

impl Statement for MemberDevice {
    fn signing_input(&self, organization: &OrgId) -> Option<SigningInput> {
        Some(
            SigningInput::new(Purpose::Device)
                .text(organization.as_str())
                .text(self.principal.as_str())
                .text(self.device.as_str())
                .bytes(self.device_key.as_bytes())
                .text(self.device_kind.as_str())
                .text(self.keystore_class.as_str()),
        )
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invitation {
    /// The owner who makes it.
    pub by: PrincipalId,
    /// The public half of the invite's own key. Its private half is in the
    /// link and nowhere else.
    pub key: PublicKey,
    pub role: RoleName,
    pub conversations: Vec<ResourceId>,
    pub expires_at_ms: u64,
}

impl Statement for Invitation {
    fn signing_input(&self, organization: &OrgId) -> Option<SigningInput> {
        Some(
            SigningInput::new(Purpose::Invite)
                .text(organization.as_str())
                .text(self.by.as_str())
                .bytes(self.key.as_bytes())
                .text(self.role.as_str())
                .set(self.conversations.iter().map(ResourceId::as_str))
                .number(self.expires_at_ms),
        )
    }
}
