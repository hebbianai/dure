//! What an owner's app keeps of the invites it made, and of the one join it
//! answered for each (contract D0 4.7). It is sealed with the organization's
//! record (`record.rs`): an answer is built only from what is kept here, and
//! what it answers with is written here before the answer goes out.

use dure_hub_client::invite_link;
use dure_team::host::feature::JOIN;
use dure_team::host::{Command, PendingJoin, Reply};
use dure_team::id::{DeviceKind, InviteId, OrgId, PrincipalId, ResourceId, RoleName};
use dure_team::identity::{
    Commitment, CommittedJoin, IdentityKeys, JoinAnswer, Joiner, MemberDevice, Membership,
    MembershipLog, PublicKey, Random, Signed,
};
use dure_team::invite_link::{InviteLink, InviteSeed};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::client::{ClientError, DeviceClient, Failed};
use super::management::{AnsweredJoin, Management, SealedState};
use super::pending::fresh_client_id;
use super::presence::holds_a_number;
use super::record::Kept;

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
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum InviteState {
    /// Nobody was answered for it yet.
    Open,
    /// The join it answered, and the random this app drew for it: kept here
    /// before the answer went out, and never drawn again.
    Answered(Box<AnsweredInvite>),
    /// Confirmed, refused or cancelled: nothing more is answered for it.
    Decided,
}

/// The join an invite answered.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnsweredInvite {
    pub commitment: Commitment,
    pub joiner: Joiner,
    pub random: Random,
}

/// Why an invite is not kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotKept {
    /// As many as a record keeps are there.
    Full,
    /// The host named an invite this record has already.
    Exists,
}

impl NotKept {
    /// As a window is told it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "invites_full",
            Self::Exists => "invite_exists",
        }
    }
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

impl NotAnswered {
    /// As a window is told it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotOpen => "not_open",
            Self::Request => "request",
            Self::Device => "device",
            Self::Known => "known",
            Self::Number => "number",
        }
    }
}

impl Invites {
    pub fn iter(&self) -> impl Iterator<Item = &OwnInvite> {
        self.0.iter()
    }

    /// Keeps an invite the host just made, open. Invites that ran out a while
    /// ago are dropped first; past [`MAX_INVITES`] none is kept.
    pub fn add(&mut self, invite: OwnInvite, now_ms: u64) -> Result<(), NotKept> {
        self.drop_old(now_ms);
        if self
            .0
            .iter()
            .any(|kept| kept.id == invite.id || kept.key == invite.key)
        {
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
        invite.state = InviteState::Answered(Box::new(AnsweredInvite {
            commitment: join.commitment,
            joiner: join.request.statement.clone(),
            random,
        }));
        Ok(())
    }

    /// The join answered for `invite`, with the random kept for it, when that
    /// is `principal`'s.
    pub fn answered(&self, invite: &InviteId, principal: &PrincipalId) -> Option<Answered<'_>> {
        let kept = self.find(invite)?;
        match &kept.state {
            InviteState::Answered(answered) if answered.joiner.principal == *principal => {
                Some(Answered {
                    invite: kept,
                    commitment: &answered.commitment,
                    joiner: &answered.joiner,
                    random: answered.random,
                })
            }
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

/// What an owner draws an invite up with.
#[derive(Clone, Debug)]
pub struct InviteDraft {
    pub role: RoleName,
    pub conversations: Vec<ResourceId>,
    pub expires_at_ms: u64,
}

/// An invite the host made: the link that is the invite, shown once and kept
/// nowhere, and when it runs out.
pub struct InviteMade {
    pub link: String,
    pub expires_at_ms: u64,
}

/// What the joins of an invite came to.
#[derive(Debug)]
pub enum JoinFailed {
    /// The call, the person's approval or the record failed.
    Client(Failed),
    /// What this app keeps does not allow it (4.7).
    NotAllowed(NotAnswered),
    /// The record of invites is full.
    NotKept(NotKept),
    /// The host answered something else than such a change brings.
    Unexpected,
}

impl From<Failed> for JoinFailed {
    fn from(failed: Failed) -> Self {
        Self::Client(failed)
    }
}

impl From<ClientError> for JoinFailed {
    fn from(error: ClientError) -> Self {
        Self::Client(Failed {
            error,
            key_use: None,
        })
    }
}

/// Makes an invite at the person's prompt and keeps it, then gives its link.
/// The invite's key is made here and its seed goes only into the link: once
/// the host took the invite and this app kept it, the link is the invite.
pub(super) fn invite(
    client: &DeviceClient,
    kept: &Kept,
    state: SealedState<'_>,
    inviter: &str,
    draft: InviteDraft,
    now_ms: u64,
) -> Result<InviteMade, JoinFailed> {
    let (seed, key) = invite_key()?;
    let management = Management::Invite {
        key,
        role: draft.role.clone(),
        conversations: draft.conversations.clone(),
        expires_at_ms: draft.expires_at_ms,
    };
    let client_id = fresh_client_id()?;
    let attested = client.approve(kept, state, management, &[JOIN], &client_id)?;
    let Reply::Invited { invite } = client.send_attested(kept, &attested)?.document else {
        return Err(JoinFailed::Unexpected);
    };
    let own = OwnInvite {
        id: invite.clone(),
        key,
        role: draft.role,
        conversations: draft.conversations,
        expires_at_ms: draft.expires_at_ms,
        state: InviteState::Open,
    };
    let (_, kept_it) = client
        .organizations
        .update_invites(kept, |invites| invites.add(own, now_ms))
        .map_err(ClientError::from)?;
    kept_it.map_err(JoinFailed::NotKept)?;
    let joined = kept.joined();
    let link = InviteLink {
        relay: joined.host.relay_endpoint.clone(),
        server_id: joined.host.server_id.clone(),
        host_fingerprint: joined.host.fingerprint.clone(),
        organization_id: joined.organization.clone(),
        invite_id: invite,
        invite_key: InviteSeed::new(*seed),
        root_key: joined.root_key,
        expires_at_ms: draft.expires_at_ms,
        organization_name: state.name.to_owned(),
        inviter_name: inviter.to_owned(),
    };
    Ok(InviteMade {
        link: invite_link::wrap(&link.written()),
        expires_at_ms: draft.expires_at_ms,
    })
}

/// A new invite key: its seed, which only the link holds, and its public
/// half.
fn invite_key() -> Result<(Zeroizing<[u8; 32]>, PublicKey), ClientError> {
    let mut seed = Zeroizing::new([0_u8; 32]);
    SystemRandom::new()
        .fill(seed.as_mut())
        .map_err(|_| ClientError::NotSigned)?;
    let pair =
        Ed25519KeyPair::from_seed_unchecked(seed.as_ref()).map_err(|_| ClientError::NotSigned)?;
    let public: [u8; 32] = pair
        .public_key()
        .as_ref()
        .try_into()
        .map_err(|_| ClientError::NotSigned)?;
    let key = PublicKey::from_bytes(public).map_err(|_| ClientError::NotSigned)?;
    Ok((seed, key))
}

/// Answers `join`, the first this app reads for one of its open invites, as
/// 4.7 rule 1 allows: the random is drawn and kept in the sealed record before
/// the answer goes out. A join this app answered already is answered again
/// with the random it kept, and never with another.
pub(super) fn answer(
    client: &DeviceClient,
    kept: &Kept,
    log: &MembershipLog,
    join: &PendingJoin,
    now_ms: u64,
) -> Result<(), JoinFailed> {
    let joined = kept.joined();
    let principal = &join.request.statement.principal;
    let invites = &joined.invites;
    let keys = client.organizations.keys(kept).map_err(ClientError::from)?;
    let random = match invites.answered(&join.invite, principal) {
        Some(answered) => answered.random,
        None => {
            invites
                .may_answer(join, &joined.organization, log, &keys, now_ms)
                .map_err(JoinFailed::NotAllowed)?;
            let random = draw()?;
            let (_, answered) = client
                .organizations
                .update_invites(kept, |invites| invites.answer(join, random))
                .map_err(ClientError::from)?;
            answered.map_err(JoinFailed::NotAllowed)?;
            random
        }
    };
    let committed = CommittedJoin {
        invite_key: &invite_key_of(invites, &join.invite)?,
        commitment: &join.commitment,
        joiner: &join.request.statement,
    };
    let device = own_device(kept, &keys)?;
    let answer = JoinAnswer::sign(&committed, random, device, &joined.organization, &keys)
        .map_err(|_| ClientError::NotSigned)?;
    let command = Command::AnswerJoin {
        principal: principal.clone(),
        answer: Box::new(answer),
    };
    match client
        .command(kept, &[JOIN], &command, &fresh_client_id()?)?
        .document
    {
        Reply::Done => Ok(()),
        _ => Err(JoinFailed::Unexpected),
    }
}

/// The key of an invite this app made, as it kept it: never what a host says.
fn invite_key_of(invites: &Invites, invite: &InviteId) -> Result<PublicKey, JoinFailed> {
    let kept = invites
        .find(invite)
        .ok_or(JoinFailed::NotAllowed(NotAnswered::NotOpen))?;
    Ok(kept.key)
}

/// This device's certificate, as its person's key signs it.
fn own_device(kept: &Kept, keys: &dyn IdentityKeys) -> Result<Signed<MemberDevice>, ClientError> {
    let joined = kept.joined();
    let device = MemberDevice {
        principal: joined.principal.clone(),
        device: joined.device.clone(),
        device_key: joined.device_key,
        device_kind: DeviceKind::new("desktop").map_err(|_| ClientError::NotSigned)?,
        keystore_class: joined.keystore_class.clone(),
    };
    Signed::sign(device, &joined.organization, keys, &joined.person_key)
        .map_err(|_| ClientError::NotSigned)
}

fn draw() -> Result<Random, ClientError> {
    let mut random = [0_u8; 32];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| ClientError::NotSigned)?;
    Ok(Random::new(random))
}

/// Lets in whoever this app answered for an invite, once they showed the
/// random that opens what they committed to: at the person's prompt, which
/// begins with the code (K3). The join is the one this record kept, never
/// what a host lists; the invite is decided once the host took it.
pub(super) fn admit(
    client: &DeviceClient,
    kept: &Kept,
    state: SealedState<'_>,
    join: &PendingJoin,
) -> Result<Reply, JoinFailed> {
    let principal = &join.request.statement.principal;
    let invites = &kept.joined().invites;
    let answered = invites
        .answered(&join.invite, principal)
        .ok_or(JoinFailed::NotAllowed(NotAnswered::NotOpen))?;
    let revealed = join
        .random
        .ok_or(JoinFailed::NotAllowed(NotAnswered::NotOpen))?;
    let admitted = answered
        .admitted(revealed)
        .ok_or(JoinFailed::NotAllowed(NotAnswered::Request))?;
    let management = Management::Admit {
        join: admitted,
        revealed,
        handle: join.handle.clone(),
    };
    decided(client, kept, state, management, &join.invite)
}

/// Turns away whoever waits under an invite of this app's: at the person's
/// prompt, and the invite is decided.
pub(super) fn refuse(
    client: &DeviceClient,
    kept: &Kept,
    state: SealedState<'_>,
    join: &PendingJoin,
) -> Result<Reply, JoinFailed> {
    let joiner = join.request.statement.clone();
    decided(
        client,
        kept,
        state,
        Management::Refuse { joiner },
        &join.invite,
    )
}

/// Takes an invite of this app's back, at the person's prompt.
pub(super) fn cancel(
    client: &DeviceClient,
    kept: &Kept,
    state: SealedState<'_>,
    key: &PublicKey,
) -> Result<Reply, JoinFailed> {
    let invites = &kept.joined().invites;
    let invite = invites
        .with_key(key)
        .ok_or(JoinFailed::NotAllowed(NotAnswered::NotOpen))?
        .id
        .clone();
    decided(
        client,
        kept,
        state,
        Management::CancelInvite { key: *key },
        &invite,
    )
}

/// Asks the person, sends, and decides the invite once the host took it.
fn decided(
    client: &DeviceClient,
    kept: &Kept,
    state: SealedState<'_>,
    management: Management,
    invite: &InviteId,
) -> Result<Reply, JoinFailed> {
    let attested = client.approve(kept, state, management, &[JOIN], &fresh_client_id()?)?;
    let reply = client.send_attested(kept, &attested)?.document;
    client
        .organizations
        .update_invites(kept, |invites| invites.decide(invite))
        .map_err(ClientError::from)?;
    Ok(reply)
}

#[cfg(test)]
#[path = "join_record_tests.rs"]
mod tests;
