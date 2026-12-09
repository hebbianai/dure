//! What an owner's app keeps of the invites it made, and of the one join it
//! answered for each (contract D0 4.7). It is sealed with the organization's
//! record (`record.rs`): an answer is built only from what is kept here, and
//! what it answers with is written here before the answer goes out.

use dure_team::host::PendingJoin;
use dure_team::id::{InviteId, OrgId, PrincipalId, ResourceId, RoleName};
use dure_team::identity::{
    Commitment, CommittedJoin, IdentityKeys, Joiner, Membership, MembershipLog, PublicKey, Random,
};
use serde::{Deserialize, Serialize};

use super::management::AnsweredJoin;
use super::presence::holds_a_number;

/// The most invites one record keeps. The host keeps fewer open at once (D0
/// 11), so only invites that ended and are not yet dropped come near it.
pub(super) const MAX_INVITES: usize = 64;

/// How long an invite is kept after it ran out: long enough that a host that
/// still shows a join for it is answered by nothing here.
const KEPT_AFTER_MS: u64 = 24 * 60 * 60 * 1_000;

/// The invites this app made for one organization, oldest first.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Invites(Vec<OwnInvite>);

/// One invite this app made, as the host named it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnInvite {
    pub id: InviteId,
    /// The public half of the invite's own key. Its seed went into the link,
    /// and nowhere else.
    pub key: PublicKey,
    pub role: RoleName,
    pub conversations: Vec<ResourceId>,
    pub expires_at_ms: u64,
    pub state: InviteState,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum InviteState {
    /// Nobody was answered for it yet.
    Open,
    /// The join it answered, and the random this app drew for it: kept here
    /// before the answer went out, and never drawn again.
    Answered {
        commitment: Commitment,
        joiner: Joiner,
        random: Random,
    },
    /// Confirmed, refused or cancelled: nothing more is answered for it.
    Decided,
}

/// Why an invite is not kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotKept {
    /// As many as a record keeps are there.
    Full,
    /// The host named an invite this record has already.
    Exists,
}

/// Why a waiting join is not one this app answers (4.7 rule 1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotAnswered {
    /// Not an invite of this app's, or one it answered, decided or that ran out.
    NotOpen,
    /// The request is not signed with the invite's key.
    Request,
    /// The device certificate is not the joiner's, or says another device.
    Device,
    /// An id or a key the log gave someone already.
    Known,
    /// A name that could be read as a code.
    Number,
}

impl Invites {
    pub fn iter(&self) -> impl Iterator<Item = &OwnInvite> {
        self.0.iter()
    }

    /// Keeps an invite the host just made, open. Invites that ran out a while
    /// ago are dropped first; past [`MAX_INVITES`] none is kept.
    pub fn add(&mut self, invite: OwnInvite, now_ms: u64) -> Result<(), NotKept> {
        self.drop_old(now_ms);
        if self.0.iter().any(|kept| kept.id == invite.id || kept.key == invite.key) {
            return Err(NotKept::Exists);
        }
        if self.0.len() >= MAX_INVITES {
            return Err(NotKept::Full);
        }
        self.0.push(invite);
        Ok(())
    }

    /// Drops what ran out a while ago. A join for an invite that is not here
    /// is answered by nothing.
    pub fn drop_old(&mut self, now_ms: u64) {
        self.0
            .retain(|invite| invite.expires_at_ms.saturating_add(KEPT_AFTER_MS) > now_ms);
    }

    fn find(&self, id: &InviteId) -> Option<&OwnInvite> {
        self.0.iter().find(|invite| &invite.id == id)
    }

    fn find_mut(&mut self, id: &InviteId) -> Option<&mut OwnInvite> {
        self.0.iter_mut().find(|invite| &invite.id == id)
    }

    /// Whether this app answers `join`, the first it reads for one of its
    /// invites (4.7 rule 1): the invite is open and has not run out, the
    /// request is signed with its key, the device certificate is the
    /// joiner's own for the device the request names, no id or key of theirs
    /// is in the log, and their name holds no number.
    pub fn may_answer(
        &self,
        join: &PendingJoin,
        organization: &OrgId,
        log: &MembershipLog,
        keys: &dyn IdentityKeys,
        now_ms: u64,
    ) -> Result<(), NotAnswered> {
        let invite = self.find(&join.invite).ok_or(NotAnswered::NotOpen)?;
        if invite.state != InviteState::Open || invite.expires_at_ms <= now_ms {
            return Err(NotAnswered::NotOpen);
        }
        if !join.request.holds(organization, &invite.key, keys) {
            return Err(NotAnswered::Request);
        }
        let joiner = &join.request.statement;
        let certificate = &join.device_certificate;
        if certificate.statement != joiner.device()
            || !certificate.holds(organization, &joiner.person_key, keys)
        {
            return Err(NotAnswered::Device);
        }
        let known = log.person(&joiner.principal).is_some()
            || log.key_was_given(&joiner.person_key)
            || log.key_was_given(&joiner.device_key)
            || joiner.person_key == joiner.device_key;
        if known {
            return Err(NotAnswered::Known);
        }
        if holds_a_number(&joiner.display_name) {
            return Err(NotAnswered::Number);
        }
        Ok(())
    }

    /// Keeps `join` as the one answered for its invite, with `random`. Only
    /// an open invite takes one: an invite answered once is never answered
    /// again, and never with another random.
    pub fn answer(&mut self, join: &PendingJoin, random: Random) -> Result<(), NotAnswered> {
        let invite = self.find_mut(&join.invite).ok_or(NotAnswered::NotOpen)?;
        if invite.state != InviteState::Open {
            return Err(NotAnswered::NotOpen);
        }
        invite.state = InviteState::Answered {
            commitment: join.commitment,
            joiner: join.request.statement.clone(),
            random,
        };
        Ok(())
    }

    /// The join answered for `invite`, with the random kept for it, when that
    /// is `principal`'s.
    pub fn answered(&self, invite: &InviteId, principal: &PrincipalId) -> Option<Answered<'_>> {
        let kept = self.find(invite)?;
        match &kept.state {
            InviteState::Answered {
                commitment,
                joiner,
                random,
            } if &joiner.principal == principal => Some(Answered {
                invite: kept,
                commitment,
                joiner,
                random: *random,
            }),
            _ => None,
        }
    }

    /// Decides the invite: nothing more is answered or admitted under it.
    pub fn decide(&mut self, invite: &InviteId) {
        if let Some(invite) = self.find_mut(invite) {
            invite.state = InviteState::Decided;
        }
    }

    /// The invite with `key`, if this app made it.
    pub fn with_key(&self, key: &PublicKey) -> Option<&OwnInvite> {
        self.0.iter().find(|invite| &invite.key == key)
    }
}

/// A join this app answered, as its record keeps it.
#[derive(Clone, Copy, Debug)]
pub struct Answered<'a> {
    pub invite: &'a OwnInvite,
    pub commitment: &'a Commitment,
    pub joiner: &'a Joiner,
    pub random: Random,
}

impl Answered<'_> {
    pub fn committed(&self) -> CommittedJoin<'_> {
        CommittedJoin {
            invite_key: &self.invite.key,
            commitment: self.commitment,
            joiner: self.joiner,
        }
    }

    /// What K3's admission is made from, when `revealed` opens the commitment
    /// kept here. This record is the only maker of one.
    pub fn admitted(&self, revealed: Random) -> Option<AnsweredJoin> {
        self.committed().open(revealed)?;
        Some(AnsweredJoin {
            invite_key: self.invite.key,
            role: self.invite.role.clone(),
            commitment: *self.commitment,
            joiner: self.joiner.clone(),
            random: self.random,
        })
    }
}
