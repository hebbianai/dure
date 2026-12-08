//! What people sign about each other: who is in an organization, which
//! devices are theirs, whom an owner invited, and who is gone.
//!
//! No document names its organization. It is always read in one, and the
//! reader supplies that organization's id, so a document of another one
//! does not hold.

use serde::{Deserialize, Serialize};

use super::input::Purpose;
use super::{IdentityKeys, KeyUnavailable, PublicKey, Signature, SigningInput};
use crate::id::{
    DeviceId, DeviceKind, Handle, KeystoreClass, OrgId, PrincipalId, ResourceId, RoleName,
};

/// Something a key can sign in one organization.
pub trait Statement {
    fn signing_input(&self, organization: &OrgId) -> SigningInput;
}

/// A statement and the signature on it, as one document.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Signed<T> {
    #[serde(flatten)]
    pub statement: T,
    pub signature: Signature,
}

impl<T: Statement> Signed<T> {
    /// Signs `statement` with the private half of `key`.
    pub fn sign(
        statement: T,
        organization: &OrgId,
        keys: &dyn IdentityKeys,
        key: &PublicKey,
    ) -> Result<Self, KeyUnavailable> {
        let signature = keys.sign(key, &statement.signing_input(organization))?;
        Ok(Self {
            statement,
            signature,
        })
    }

    /// Whether the holder of `key` signed exactly this in `organization`.
    /// The reader knows whose key it must be from what the document is, and
    /// never takes the key from the document itself.
    pub fn holds(&self, organization: &OrgId, key: &PublicKey, keys: &dyn IdentityKeys) -> bool {
        let input = self.statement.signing_input(organization);
        keys.verify(key, &input, &self.signature)
    }
}

/// The owner's word that a person is in the organization, and as what.
pub type MemberCertificate = Signed<Member>;
/// A person's word that a device is theirs, signed with their person key.
pub type DeviceCertificate = Signed<MemberDevice>;
/// The owner's word on what an invite gives.
pub type InviteStatement = Signed<Invitation>;
/// What a joiner shows the owner, signed with the invite's key. The host
/// has only that key's public half, so it cannot make one.
pub type JoinRequest = Signed<Joiner>;
/// The proof that a person is gone.
pub type Departure = Signed<Departed>;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub principal: PrincipalId,
    pub person_key: PublicKey,
    pub role: RoleName,
    pub handle: Handle,
    pub display_name: String,
    /// From one, and higher than that of any certificate this one replaces.
    pub serial: u64,
}

impl Statement for Member {
    fn signing_input(&self, organization: &OrgId) -> SigningInput {
        SigningInput::new(Purpose::Member)
            .text(organization.as_str())
            .text(self.principal.as_str())
            .bytes(self.person_key.as_bytes())
            .text(self.role.as_str())
            .text(self.handle.as_str())
            .text(&self.display_name)
            .number(self.serial)
    }
}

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
    fn signing_input(&self, organization: &OrgId) -> SigningInput {
        SigningInput::new(Purpose::Device)
            .text(organization.as_str())
            .text(self.principal.as_str())
            .text(self.device.as_str())
            .bytes(self.device_key.as_bytes())
            .text(self.device_kind.as_str())
            .text(self.keystore_class.as_str())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invitation {
    /// The public half of the invite's own key. Its private half is in the
    /// link and nowhere else.
    pub key: PublicKey,
    pub role: RoleName,
    pub conversations: Vec<ResourceId>,
    pub expires_at_ms: u64,
}

impl Statement for Invitation {
    fn signing_input(&self, organization: &OrgId) -> SigningInput {
        SigningInput::new(Purpose::Invite)
            .text(organization.as_str())
            .bytes(self.key.as_bytes())
            .text(self.role.as_str())
            .set(self.conversations.iter().map(ResourceId::as_str))
            .number(self.expires_at_ms)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Joiner {
    pub principal: PrincipalId,
    pub device: DeviceId,
    pub person_key: PublicKey,
    pub device_key: PublicKey,
    pub display_name: String,
    pub device_kind: DeviceKind,
    pub keystore_class: KeystoreClass,
}

impl Statement for Joiner {
    fn signing_input(&self, organization: &OrgId) -> SigningInput {
        SigningInput::new(Purpose::Join)
            .text(organization.as_str())
            .text(self.principal.as_str())
            .text(self.device.as_str())
            .bytes(self.person_key.as_bytes())
            .bytes(self.device_key.as_bytes())
            .text(&self.display_name)
            .text(self.device_kind.as_str())
            .text(self.keystore_class.as_str())
    }
}

/// How a person came to be gone, which also says whose key proves it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DepartureKind {
    /// An owner took them out: the owner key signs.
    Removal,
    /// They left: their own person key signs.
    Leave,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Departed {
    #[serde(rename = "statement")]
    pub kind: DepartureKind,
    pub principal: PrincipalId,
    pub person_key: PublicKey,
    pub at_ms: u64,
}

impl Statement for Departed {
    fn signing_input(&self, organization: &OrgId) -> SigningInput {
        let purpose = match self.kind {
            DepartureKind::Removal => Purpose::Removal,
            DepartureKind::Leave => Purpose::Leave,
        };
        SigningInput::new(purpose)
            .text(organization.as_str())
            .text(self.principal.as_str())
            .bytes(self.person_key.as_bytes())
            .number(self.at_ms)
    }
}
