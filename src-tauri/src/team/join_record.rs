//! What an owner's app keeps of the invites it made, and of the one join it
//! answered for each (contract D0 4.7). It is sealed with the organization's
//! record (`record.rs`): an answer is built only from what is kept here, and
//! what it answers with is written here before the answer goes out.

use std::collections::HashSet;
use std::sync::Mutex;

use dure_hub_client::invite_link;
use dure_team::conversation::check_called;
use dure_team::host::feature::JOIN;
use dure_team::host::{
    Answer, Command, PendingJoin, Query, Reply, MAX_INVITE_CONVERSATIONS, MAX_PAGE_ITEMS,
};
use dure_team::id::{
    DeviceKind, InviteId, KeystoreClass, OrgId, PrincipalId, ResourceId, RoleName,
};
use dure_team::identity::{
    Commitment, CommittedJoin, DeviceCertificate, HostFingerprint, IdentityKeys, Invitation,
    JoinAnswer, JoinCode, Joiner, MemberDevice, Membership, MembershipLog, PersonRef, PublicKey,
    Random, Signed,
};
use dure_team::invite_link::{InviteLink, InviteSeed};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::client::{host_fingerprint, ClientError, DeviceClient, Failed};
use super::keystore::Class;
use super::lock;
use super::management::{Management, SealedState};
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

impl OwnInvite {
    /// Ran out long enough ago to be dropped.
    fn is_old(&self, now_ms: u64) -> bool {
        self.expires_at_ms.saturating_add(KEPT_AFTER_MS) <= now_ms
    }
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
    /// Only an open invite is added.
    NotOpen,
}

impl NotKept {
    /// As a window is told it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "invites_full",
            Self::Exists => "invite_exists",
            Self::NotOpen => "invite_not_open",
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
    /// A name no person could be called by, which the admit prompt would not
    /// show.
    Name,
    /// Not the join this app answered for the invite: another commitment,
    /// request or invite under the same id, or a random that does not open
    /// what was committed to.
    Another,
    /// The joiner has not shown their random yet.
    Unrevealed,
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
            Self::Name => "name",
            Self::Another => "another_join",
            Self::Unrevealed => "unrevealed",
        }
    }
}

impl Invites {
    pub fn iter(&self) -> impl Iterator<Item = &OwnInvite> {
        self.0.iter()
    }

    /// Keeps an invite the host just made, open. Invites that ran out a while
    /// ago are dropped first; past [`MAX_INVITES`] none is kept. Only an open
    /// one is kept so: an answered invite is made by [`Self::answer`] alone.
    pub fn add(&mut self, invite: OwnInvite, now_ms: u64) -> Result<(), NotKept> {
        if invite.state != InviteState::Open {
            return Err(NotKept::NotOpen);
        }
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

    /// Whether one more invite would be kept once what ran out a while ago
    /// is dropped: asked before the person is.
    pub fn has_room(&self, now_ms: u64) -> bool {
        let kept = self.0.iter().filter(|invite| !invite.is_old(now_ms));
        kept.count() < MAX_INVITES
    }

    /// Drops what ran out a while ago. A join for an invite that is not here
    /// is answered by nothing.
    pub fn drop_old(&mut self, now_ms: u64) {
        self.0.retain(|invite| !invite.is_old(now_ms));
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
    fn may_answer(
        &self,
        join: &PendingJoin,
        organization: &OrgId,
        log: &MembershipLog,
        devices: &[DeviceCertificate],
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
        if joiner.person_key == joiner.device_key || known(joiner, log, devices) {
            return Err(NotAnswered::Known);
        }
        if holds_a_number(&joiner.display_name) {
            return Err(NotAnswered::Number);
        }
        // Sealed with the answer and shown in the admit prompt: one it could
        // not show, or larger than a name, uses up no invite.
        if check_called(&joiner.display_name).is_err() {
            return Err(NotAnswered::Name);
        }
        Ok(())
    }

    /// Keeps `join` as the one answered for its invite, with `random`. Only
    /// an open invite takes one: an invite answered once is never answered
    /// again, and never with another random.
    fn answer(&mut self, join: &PendingJoin, random: Random) -> Result<(), NotAnswered> {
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
    /// is `principal`'s and the invite has not run out (4.7 rule 4).
    fn answered(
        &self,
        invite: &InviteId,
        principal: &PrincipalId,
        now_ms: u64,
    ) -> Option<Answered<'_>> {
        self.answered_by(principal, now_ms)
            .filter(|answered| &answered.invite.id == invite)
    }

    /// The join this app answered for `principal`, under whichever of its
    /// invites, while that invite has not run out. The record names it, and
    /// never what a host lists.
    fn answered_by(&self, principal: &PrincipalId, now_ms: u64) -> Option<Answered<'_>> {
        self.0.iter().find_map(|kept| match &kept.state {
            InviteState::Answered(answered)
                if answered.joiner.principal == *principal && kept.expires_at_ms > now_ms =>
            {
                Some(Answered {
                    invite: kept,
                    commitment: &answered.commitment,
                    joiner: &answered.joiner,
                    random: answered.random,
                })
            }
            _ => None,
        })
    }

    /// Decides the invite: nothing more is answered or admitted under it.
    fn decide(&mut self, invite: &InviteId) {
        if let Some(invite) = self.find_mut(invite) {
            invite.state = InviteState::Decided;
        }
    }

    /// The invite with `key`, if this app made it.
    pub fn with_key(&self, key: &PublicKey) -> Option<&OwnInvite> {
        self.0.iter().find(|invite| &invite.key == key)
    }
}

/// The join this app answered for `invite`, with the random kept for it, when
/// that is `principal`'s and the invite has not run out (4.7 rule 4): read
/// from the sealed record only. `Invites` can be made or read from anywhere;
/// an answered join can't.
pub fn answered<'a>(
    kept: &'a Kept,
    invite: &InviteId,
    principal: &PrincipalId,
    now_ms: u64,
) -> Option<Answered<'a>> {
    kept.joined().invites.answered(invite, principal, now_ms)
}

/// The join this app answered for `principal`, under whichever of its
/// invites, while that invite has not run out: read from the sealed record
/// only.
pub fn answered_by<'a>(
    kept: &'a Kept,
    principal: &PrincipalId,
    now_ms: u64,
) -> Option<Answered<'a>> {
    kept.joined().invites.answered_by(principal, now_ms)
}

/// Whether any id or key of `joiner` is one this app knows as someone
/// else's: anyone a certificate in any log it read named, by id or person key,
/// anyone it saw go, and the devices whose certificates came with the log.
/// The host checks the keys it holds too (`key_in_use`).
fn known(joiner: &Joiner, log: &MembershipLog, devices: &[DeviceCertificate]) -> bool {
    let seen = log.seen();
    let keys = [joiner.person_key, joiner.device_key];
    let named = keys.iter().any(|key| {
        let person = PersonRef {
            principal: joiner.principal.clone(),
            person_key: *key,
        };
        log.key_was_given(key) || seen.named(&person)
    });
    let gone = seen.gone().any(|key| keys.contains(key));
    let device = devices.iter().any(|certificate| {
        let device = &certificate.statement;
        device.device == joiner.device || keys.contains(&device.device_key)
    });
    log.person(&joiner.principal).is_some() || named || gone || device
}

/// A join this app answered, as its record keeps it. Only the record makes
/// one, and only its invite and joiner are open to the rest of the app.
#[derive(Clone, Copy, Debug)]
pub struct Answered<'a> {
    invite: &'a OwnInvite,
    commitment: &'a Commitment,
    joiner: &'a Joiner,
    random: Random,
}

/// A join this app answered, as its sealed record has it (contract D0, 4.7).
///
/// Whoever chose `random` after the joiner showed theirs could search for one
/// that gives the six digits the joiner reads out, and let other keys in. So
/// only the record makes this, from what it saved before the answer went out,
/// and none of its fields is open to the rest of the app: K3's admission gets
/// the code and the person to certify from it, and nothing else.
#[derive(Clone, Debug)]
pub struct AnsweredJoin {
    invite_key: PublicKey,
    /// What the invite gives.
    role: RoleName,
    commitment: Commitment,
    /// What they asked with.
    joiner: Joiner,
    /// What this app drew for its answer.
    random: Random,
}

impl AnsweredJoin {
    /// The code both people compare (5.4), when `revealed` is what the
    /// joiner committed to: from the host and root key this app pinned, the
    /// keys of the join it kept, and the random it drew.
    pub fn code(
        &self,
        revealed: Random,
        host: &HostFingerprint,
        organization: &OrgId,
        root_key: &PublicKey,
    ) -> Option<JoinCode> {
        let committed = CommittedJoin {
            invite_key: &self.invite_key,
            commitment: &self.commitment,
            joiner: &self.joiner,
        };
        let keys = committed.open(revealed)?;
        Some(JoinCode::of(
            host,
            organization,
            root_key,
            &keys,
            &self.random,
        ))
    }

    /// Who is let in, and as what the invite gives.
    pub fn into_joiner(self) -> (Joiner, RoleName) {
        (self.joiner, self.role)
    }

    /// One made outside a record, for the tests of K3's admission.
    #[cfg(test)]
    pub(super) fn answered(
        invite_key: PublicKey,
        role: RoleName,
        commitment: Commitment,
        joiner: Joiner,
        random: Random,
    ) -> Self {
        Self {
            invite_key,
            role,
            commitment,
            joiner,
            random,
        }
    }
}

impl<'a> Answered<'a> {
    pub fn invite(&self) -> &'a OwnInvite {
        self.invite
    }

    pub fn joiner(&self) -> &'a Joiner {
        self.joiner
    }
}

impl Answered<'_> {
    fn committed(&self) -> CommittedJoin<'_> {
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
    /// The invite can't be made as drawn up: refused before the person is
    /// asked.
    Draft(&'static str),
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
    let joined = kept.joined();
    // Everything that could keep the link from being made or used is asked
    // before the person is: once they approved, the host makes the invite.
    if !joined.invites.has_room(now_ms) {
        return Err(JoinFailed::NotKept(NotKept::Full));
    }
    if draft.conversations.len() > MAX_INVITE_CONVERSATIONS {
        return Err(JoinFailed::Draft("invite.conversations"));
    }
    // A record kept before the name was has none: the link names the
    // workspace by its id, as the system's prompts do.
    let name = if state.name.is_empty() {
        joined.organization.as_str()
    } else {
        state.name
    };
    let probe = InviteId::new("inv-probe").map_err(|_| ClientError::NotSigned)?;
    let probe = link_of(kept, probe, [0; 32], draft.expires_at_ms, name, inviter);
    InviteLink::read(&probe.written()).map_err(|_| JoinFailed::Draft("invite.link"))?;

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
    let expires_at_ms = draft.expires_at_ms;
    let link = link_of(kept, invite, *seed, expires_at_ms, name, inviter);
    Ok(InviteMade {
        link: invite_link::wrap(&link.written()),
        expires_at_ms,
    })
}

/// The link of an invite: where the host is and what the joiner trusts from
/// the record, the seed, and the names it is shown.
fn link_of(
    kept: &Kept,
    invite: InviteId,
    seed: [u8; 32],
    expires_at_ms: u64,
    name: &str,
    inviter: &str,
) -> InviteLink {
    let joined = kept.joined();
    InviteLink {
        relay: joined.host.relay_endpoint.clone(),
        server_id: joined.host.server_id.clone(),
        host_fingerprint: joined.host.fingerprint.clone(),
        organization_id: joined.organization.clone(),
        invite_id: invite,
        invite_key: InviteSeed::new(seed),
        root_key: joined.root_key,
        expires_at_ms,
        organization_name: name.to_owned(),
        inviter_name: inviter.to_owned(),
    }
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
    devices: &[DeviceCertificate],
    join: &PendingJoin,
    now_ms: u64,
) -> Result<(), JoinFailed> {
    let principal = &join.request.statement.principal;
    let keys = client.organizations.keys(kept).map_err(ClientError::from)?;
    let invites = &kept.joined().invites;
    let kept = match answered(kept, &join.invite, principal, now_ms) {
        // Only ever the join it answered, as it kept it.
        Some(answered) if is_the_join(&answered, join) => kept.clone(),
        Some(_) => return Err(JoinFailed::NotAllowed(NotAnswered::Another)),
        // Someone answered under another invite joins with that one.
        None if answered_by(kept, principal, now_ms).is_some() => {
            return Err(JoinFailed::NotAllowed(NotAnswered::Another));
        }
        None => {
            let organization = &kept.joined().organization;
            invites
                .may_answer(join, organization, log, devices, &keys, now_ms)
                .map_err(JoinFailed::NotAllowed)?;
            let random = draw()?;
            // Asked again of the record as it is under the write: another
            // window may have answered meanwhile, or an invite of that id be
            // another one now.
            let (kept, answered) = client
                .organizations
                .update_invites(kept, |invites| {
                    invites.may_answer(join, organization, log, devices, &keys, now_ms)?;
                    invites.answer(join, random)
                })
                .map_err(ClientError::from)?;
            answered.map_err(JoinFailed::NotAllowed)?;
            kept
        }
    };
    let joined = kept.joined();
    // Signed over what the record keeps, never over what a host lists.
    let answered = answered(&kept, &join.invite, principal, now_ms)
        .ok_or(JoinFailed::NotAllowed(NotAnswered::NotOpen))?;
    let device = own_device(&kept, &keys)?;
    let organization = &joined.organization;
    let answer = JoinAnswer::sign(
        &answered.committed(),
        answered.random,
        device,
        organization,
        &keys,
    )
    .map_err(|_| ClientError::NotSigned)?;
    let command = Command::AnswerJoin {
        principal: principal.clone(),
        answer: Box::new(answer),
    };
    match client
        .command(&kept, &[JOIN], &command, &fresh_client_id()?)?
        .document
    {
        Reply::Done => Ok(()),
        _ => Err(JoinFailed::Unexpected),
    }
}

/// The answers the host took in this process, by record, joiner and
/// commitment: a window's reads send each once, and again after the app
/// starts anew, when it can't know what the host kept.
#[derive(Debug, Default)]
pub struct Sent(Mutex<HashSet<(String, PrincipalId, Commitment)>>);

impl Sent {
    fn key(kept: &Kept, join: &PendingJoin) -> (String, PrincipalId, Commitment) {
        let principal = join.request.statement.principal.clone();
        (kept.id().to_owned(), principal, join.commitment)
    }

    pub fn has(&self, kept: &Kept, join: &PendingJoin) -> bool {
        lock(&self.0).contains(&Self::key(kept, join))
    }

    pub fn add(&self, kept: &Kept, join: &PendingJoin) {
        lock(&self.0).insert(Self::key(kept, join));
    }
}

/// The most pages of waiting joins read at once. An owner's app answers at
/// most one join per invite it keeps, so a host that lists more than this
/// lists joins it answers nothing for.
pub(super) const MAX_PENDING_PAGES: usize = MAX_INVITES.div_ceil(MAX_PAGE_ITEMS) + 1;

/// What the host lists as waiting under this person's invites, page by page,
/// each joiner once.
pub(super) fn pending(client: &DeviceClient, kept: &Kept) -> Result<Vec<PendingJoin>, Failed> {
    let mut joins: Vec<PendingJoin> = Vec::new();
    let mut after = None;
    for _ in 0..MAX_PENDING_PAGES {
        let query = Query::PendingJoins {
            after: after.clone(),
            limit: MAX_PAGE_ITEMS,
        };
        let Answer::PendingJoins(page) = client.query::<Answer>(kept, &[JOIN], &query)?.document
        else {
            return Err(ClientError::Frame.into());
        };
        for join in page.joins {
            let principal = &join.request.statement.principal;
            if !joins
                .iter()
                .any(|seen| &seen.request.statement.principal == principal)
            {
                joins.push(join);
            }
        }
        // Asked again only from further on: a host cannot keep it here.
        match page.next {
            Some(next) if after.as_ref().is_none_or(|after| &next > after) => after = Some(next),
            _ => break,
        }
    }
    Ok(joins)
}

/// Answers each of `joins` this app may (4.7 rule 1), once in this process
/// for each the host took. What this app keeps that can't be read or
/// written stops it, and is told; a join it may not answer, or an answer the
/// host did not take, is left for the next read.
pub(super) fn answer_all(
    client: &DeviceClient,
    kept: &Kept,
    log: &MembershipLog,
    devices: &[DeviceCertificate],
    joins: &[PendingJoin],
    sent: &Sent,
    now_ms: u64,
) -> Result<(), Failed> {
    for join in joins {
        if sent.has(kept, join) {
            continue;
        }
        match answer(client, kept, log, devices, join, now_ms) {
            Ok(()) => sent.add(kept, join),
            Err(JoinFailed::Client(failed))
                if matches!(failed.error, ClientError::Record(_) | ClientError::Keys(_)) =>
            {
                return Err(failed);
            }
            Err(_) => {}
        }
    }
    Ok(())
}

/// The number this device would show only in the system's prompt (5.4), for
/// the window to show instead: on a test device alone, which keeps its keys
/// in a plain file and has no prompt to show it in (D0 section 7: "a QA
/// build under the `file` class has no OS prompt and shows both in the
/// app"). Only once the joiner's random opened what they committed to.
pub(super) fn test_code(
    kept: &Kept,
    answered: &Answered<'_>,
    join: &PendingJoin,
) -> Option<JoinCode> {
    let joined = kept.joined();
    // Only for the join the record answered, exactly as it kept it.
    if !shows_numbers(&joined.keystore_class) || !is_the_join(answered, join) {
        return None;
    }
    let revealed = join.random?;
    let admitted = answered.admitted(revealed)?;
    let host = host_fingerprint(&joined.host.fingerprint).ok()?;
    admitted.code(revealed, &host, &joined.organization, &joined.root_key)
}

/// Whether a device that keeps its keys under `class` may show a join's
/// number in a window: only a test device, whose keys are a plain file, and
/// only in a development build, the one build that can keep keys so.
pub(super) fn shows_numbers(class: &KeystoreClass) -> bool {
    cfg!(debug_assertions) && Class::named(class) == Some(Class::File)
}

/// Whether the host lists exactly the join this record answered: its
/// invite, commitment and request.
pub(super) fn is_the_join(answered: &Answered<'_>, join: &PendingJoin) -> bool {
    answered.invite.id == join.invite
        && *answered.commitment == join.commitment
        && *answered.joiner == join.request.statement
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
    now_ms: u64,
) -> Result<Reply, JoinFailed> {
    let principal = &join.request.statement.principal;
    let answered =
        answered_by(kept, principal, now_ms).ok_or(JoinFailed::NotAllowed(NotAnswered::NotOpen))?;
    if !is_the_join(&answered, join) {
        return Err(JoinFailed::NotAllowed(NotAnswered::Another));
    }
    let revealed = join
        .random
        .ok_or(JoinFailed::NotAllowed(NotAnswered::Unrevealed))?;
    let admitted = answered
        .admitted(revealed)
        .ok_or(JoinFailed::NotAllowed(NotAnswered::Another))?;
    let invite = answered.invite.id.clone();
    let management = Management::Admit {
        join: admitted,
        revealed,
        handle: join.handle.clone(),
    };
    decided(client, kept, state, management, Some(&invite), |reply| {
        matches!(reply, Reply::Confirmed { .. })
    })
}

/// Turns away whoever this app answered for `principal`: at the person's
/// prompt, which names them as the record keeps them, and the record's
/// invite is decided once the host took it.
pub(super) fn refuse(
    client: &DeviceClient,
    kept: &Kept,
    state: SealedState<'_>,
    principal: &PrincipalId,
    now_ms: u64,
) -> Result<Reply, JoinFailed> {
    let answered =
        answered_by(kept, principal, now_ms).ok_or(JoinFailed::NotAllowed(NotAnswered::NotOpen))?;
    let joiner = answered.joiner.clone();
    let invite = answered.invite.id.clone();
    let management = Management::Refuse { joiner };
    decided(client, kept, state, management, Some(&invite), |reply| {
        matches!(reply, Reply::Done)
    })
}

/// A Work invitation whose reply never reached the sealed record. Only
/// the founder's own signature allows withdrawal. This grants no authority
/// to answer or admit anyone, which still requires the sealed record.
pub(super) fn withdrawable(
    client: &DeviceClient,
    kept: &Kept,
    now_ms: u64,
) -> Result<Option<Invitation>, Failed> {
    let joined = kept.joined();
    if !joined.founded_here() {
        return Ok(None);
    }
    let query = Query::PendingJoins {
        after: None,
        limit: 1,
    };
    let Answer::PendingJoins(page) = client.query::<Answer>(kept, &[JOIN], &query)?.document else {
        return Err(ClientError::Frame.into());
    };
    let Some(signed) = page.withdrawable else {
        return Ok(None);
    };
    let invite = &signed.statement;
    if !page.joins.is_empty()
        || invite.by != joined.principal
        || invite.role.as_str() != dure_team::names::role::ORGANIZATION_MEMBER
        || invite.conversations.len() != 1
        || invite.expires_at_ms <= now_ms
        || joined.invites.with_key(&invite.key).is_some()
    {
        return Ok(None);
    }
    let keys = client.organizations.keys(kept).map_err(ClientError::from)?;
    Ok(signed
        .holds(&joined.organization, &joined.root_key, &keys)
        .then_some(signed.statement))
}

/// Takes an invite of this app's back, at the person's prompt.
pub(super) fn cancel(
    client: &DeviceClient,
    kept: &Kept,
    state: SealedState<'_>,
    key: &PublicKey,
    now_ms: u64,
) -> Result<Reply, JoinFailed> {
    let local = kept.joined().invites.with_key(key);
    if local.is_none()
        && withdrawable(client, kept, now_ms)?.is_none_or(|invite| invite.key != *key)
    {
        return Err(JoinFailed::NotAllowed(NotAnswered::NotOpen));
    }
    let management = Management::CancelInvite { key: *key };
    let invite = local.map(|invite| &invite.id);
    decided(client, kept, state, management, invite, |reply| {
        matches!(reply, Reply::Done)
    })
}

/// Asks the person, sends, and decides the invite once the host took it:
/// only when it answered what such a change brings.
fn decided(
    client: &DeviceClient,
    kept: &Kept,
    state: SealedState<'_>,
    management: Management,
    invite: Option<&InviteId>,
    taken: fn(&Reply) -> bool,
) -> Result<Reply, JoinFailed> {
    let attested = client.approve(kept, state, management, &[JOIN], &fresh_client_id()?)?;
    let reply = client.send_attested(kept, &attested)?.document;
    if !taken(&reply) {
        return Err(JoinFailed::Unexpected);
    }
    if let Some(invite) = invite {
        client
            .organizations
            .update_invites(kept, |invites| invites.decide(invite))
            .map_err(ClientError::from)?;
    }
    Ok(reply)
}

#[cfg(test)]
#[path = "join_record_tests.rs"]
mod tests;
