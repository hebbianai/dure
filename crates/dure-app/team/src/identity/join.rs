//! The join: what the joiner's app and the inviting owner's app sign for
//! each other through a host that neither has to trust, and the six digits
//! both people compare.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::certificate::{DeviceCertificate, InviteStatement, MemberDevice};
use super::credential::HostFingerprint;
use super::hex::hex_bytes;
use super::input::Purpose;
use super::log::{Change, LogEntry, Member, MembershipLog};
use super::statement::{NotSigned, Signed, Statement, sign};
use super::verify::Trust;
use super::{IdentityKeys, PublicKey, Signature, SigningInput};
use crate::id::{DeviceId, DeviceKind, KeystoreClass, OrgId, PrincipalId};

hex_bytes!(
    /// A value one side of a join chose at random.
    Random,
    32
);
hex_bytes!(
    /// What a joiner fixes before anyone else has put in a value.
    Commitment,
    32
);

/// What a joiner asks with, signed with the invite's key. The host has only
/// that key's public half, so without the link it cannot make one.
pub type JoinRequest = Signed<Joiner>;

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

impl Joiner {
    /// What the joiner's device certificate must say: what the request does.
    pub fn device(&self) -> MemberDevice {
        MemberDevice {
            principal: self.principal.clone(),
            device: self.device.clone(),
            device_key: self.device_key,
            device_kind: self.device_kind.clone(),
            keystore_class: self.keystore_class.clone(),
        }
    }
}

impl Statement for Joiner {
    fn signing_input(&self, organization: &OrgId) -> Option<SigningInput> {
        Some(
            SigningInput::new(Purpose::Join)
                .text(organization.as_str())
                .text(self.principal.as_str())
                .text(self.device.as_str())
                .bytes(self.person_key.as_bytes())
                .bytes(self.device_key.as_bytes())
                .text(&self.display_name)
                .text(self.device_kind.as_str())
                .text(self.keystore_class.as_str()),
        )
    }
}

impl JoinRequest {
    /// Whether the holder of the invite's key asked this, and the joiner
    /// certified exactly the device it names.
    pub fn holds_with(
        &self,
        device: &DeviceCertificate,
        organization: &OrgId,
        invite_key: &PublicKey,
        keys: &dyn IdentityKeys,
    ) -> bool {
        let joiner = &self.statement;
        self.holds(organization, invite_key, keys)
            && device.statement == joiner.device()
            && device.holds(organization, &joiner.person_key, keys)
    }
}

/// What a host shows a joiner before it asks: the certificates that make the
/// inviter an owner, the root's first and the inviter's last, and the
/// invite.
#[derive(Clone, Copy, Debug)]
pub struct Introduction<'a> {
    pub owners: &'a [LogEntry],
    pub invite: &'a InviteStatement,
}

impl<'a> Introduction<'a> {
    /// The inviter, when the owners lead from the root key to them and they
    /// made the invite whose key the link has. Whether someone in between
    /// has gone since shows when the app reads the whole log.
    pub fn inviter(
        &self,
        organization: &OrgId,
        root_key: &PublicKey,
        invite_key: &PublicKey,
        keys: &dyn IdentityKeys,
    ) -> Option<&'a Member> {
        let mut owners: Vec<&Member> = Vec::new();
        for entry in self.owners {
            let Change::Member { by, member } = &entry.statement.change else {
                return None;
            };
            let signed = if owners.is_empty() {
                let trust = Trust {
                    organization,
                    root_key,
                    log: &MembershipLog::default(),
                    keys,
                };
                trust.next_entry(entry).is_ok()
            } else {
                let signer = owners.iter().find(|owner| &owner.principal == by)?;
                entry.holds(organization, &signer.person_key, keys)
            };
            if !signed || !member.is_owner() {
                return None;
            }
            owners.push(member);
        }
        let inviter = owners.pop()?;
        let invite = self.invite;
        let theirs = invite.statement.by == inviter.principal
            && &invite.statement.key == invite_key
            && invite.holds(organization, &inviter.person_key, keys);
        theirs.then_some(inviter)
    }
}

/// One join as each of the two apps knows it for itself: what the joiner
/// committed to and asked with, under which invite.
#[derive(Clone, Copy, Debug)]
pub struct CommittedJoin<'a> {
    pub invite_key: &'a PublicKey,
    pub commitment: &'a Commitment,
    pub joiner: &'a Joiner,
}

impl CommittedJoin<'_> {
    /// What the joiner committed to, when `random` is the value that opens
    /// the commitment. This is where the owner's app gets what the code is
    /// made of: with another random, whoever chose it could have searched for
    /// one that gives the right digits.
    pub fn open(&self, random: Random) -> Option<JoinerKeys> {
        let opened = JoinerKeys {
            invite_key: *self.invite_key,
            person_key: self.joiner.person_key,
            device_key: self.joiner.device_key,
            random,
        };
        (&opened.commitment() == self.commitment).then_some(opened)
    }

    fn answer_input(&self, organization: &OrgId, random: &Random) -> SigningInput {
        let Joiner {
            principal,
            device,
            person_key,
            device_key,
            display_name,
            device_kind,
            keystore_class,
        } = self.joiner;
        SigningInput::new(Purpose::JoinAnswer)
            .text(organization.as_str())
            .bytes(self.invite_key.as_bytes())
            .bytes(self.commitment.as_bytes())
            .text(principal.as_str())
            .text(device.as_str())
            .bytes(person_key.as_bytes())
            .bytes(device_key.as_bytes())
            .text(display_name)
            .text(device_kind.as_str())
            .text(keystore_class.as_str())
            .bytes(random.as_bytes())
    }
}

/// The inviting owner's answer to one join, signed by their device. It has
/// the random value that settles the code, and covers everything the joiner
/// asked with, so a host changes none of it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct JoinAnswer {
    pub by: PrincipalId,
    /// The certificate of the device that signs.
    pub device: DeviceCertificate,
    pub random: Random,
    pub signature: Signature,
}

impl JoinAnswer {
    /// Answers `join` with `random`, from the device that `device` is about.
    pub fn sign(
        join: &CommittedJoin<'_>,
        random: Random,
        device: DeviceCertificate,
        organization: &OrgId,
        keys: &dyn IdentityKeys,
    ) -> Result<Self, NotSigned> {
        let input = join.answer_input(organization, &random);
        let signature = sign(Some(input), keys, &device.statement.device_key)?;
        Ok(Self {
            by: device.statement.principal.clone(),
            device,
            random,
            signature,
        })
    }

    /// Whether a device of `inviter` answered exactly this join. `join` is
    /// the joiner's own, and never what a host says it was.
    pub fn holds(
        &self,
        join: &CommittedJoin<'_>,
        inviter: &Member,
        organization: &OrgId,
        keys: &dyn IdentityKeys,
    ) -> bool {
        let device = &self.device.statement;
        self.by == inviter.principal
            && device.principal == inviter.principal
            && self.device.holds(organization, &inviter.person_key, keys)
            && keys.verify(
                &device.device_key,
                &join.answer_input(organization, &self.random),
                &self.signature,
            )
    }
}

/// What a joiner commits to first and shows once it holds an answer. The
/// joiner's app makes it, and the owner's gets it from
/// [`CommittedJoin::open`].
#[derive(Clone, Eq, PartialEq)]
pub struct JoinerKeys {
    pub invite_key: PublicKey,
    pub person_key: PublicKey,
    pub device_key: PublicKey,
    pub random: Random,
}

/// The random value is never printed: it is the joiner's own until then.
impl fmt::Debug for JoinerKeys {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JoinerKeys")
            .field("invite_key", &self.invite_key)
            .field("person_key", &self.person_key)
            .field("device_key", &self.device_key)
            .finish_non_exhaustive()
    }
}

impl JoinerKeys {
    pub fn commitment(&self) -> Commitment {
        let input = SigningInput::new(Purpose::JoinCommitment)
            .bytes(self.invite_key.as_bytes())
            .bytes(self.person_key.as_bytes())
            .bytes(self.device_key.as_bytes())
            .bytes(self.random.as_bytes());
        Commitment::new(input.digest())
    }
}

/// The six digits. Each app computes them from what it pinned, chose or
/// checked itself, and neither sends them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JoinCode(u32);

impl JoinCode {
    const CODES: u64 = 1_000_000;

    /// `host` and `root_key` are the caller's own: the joiner's come from its
    /// link, the owner's are the ones their app pinned.
    pub fn of(
        host: &HostFingerprint,
        organization: &OrgId,
        root_key: &PublicKey,
        joiner: &JoinerKeys,
        owner_random: &Random,
    ) -> Self {
        let digest = SigningInput::new(Purpose::JoinCode)
            .bytes(host.as_bytes())
            .text(organization.as_str())
            .bytes(root_key.as_bytes())
            .bytes(joiner.invite_key.as_bytes())
            .bytes(joiner.person_key.as_bytes())
            .bytes(joiner.device_key.as_bytes())
            .bytes(joiner.random.as_bytes())
            .bytes(owner_random.as_bytes())
            .digest();
        let [a, b, c, d, e, f, g, h, ..] = digest;
        let code = u64::from_be_bytes([a, b, c, d, e, f, g, h]) % Self::CODES;
        Self(code as u32)
    }
}

impl fmt::Display for JoinCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:06}", self.0)
    }
}
