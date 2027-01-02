//! Joining an organization: an owner invites, three frames bring someone to
//! the host, the two apps answer each other through it, and the owner
//! confirms them.
//!
//! The host carries both apps' words and is believed by neither: what it
//! could change on the way is covered by a signature it cannot make, and the
//! code both people compare has no value of the host's in it.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::decide::Draft;
use super::directory::Newcomer;
use super::page::page_limit;
use super::{Caller, Change, Host, IdSource, Refusal, Reply};
use crate::admission::ORGANIZATION_INVITES;
use crate::conversation::ConversationKind;
use crate::id::{DeviceId, Handle, InviteId, PrincipalId, ResourceId};
use crate::identity::{
    self, Commitment, CommittedJoin, DeviceCertificate, Introduction, Invitation, InviteStatement,
    JoinAnswer, JoinRequest, Joiner, JoinerKeys, LogEntry, Member, PublicKey, Random, Signature,
    Signed,
};
use crate::member::{Attempt, Invite, Join, MAX_INVITE_HELLOS, Person};
use crate::names::{action, role};
use crate::policy::{Actor, Attested, Context, DenyReason};

/// The longest an invite lasts: a day.
pub const INVITE_LASTS_MS: i64 = 24 * 60 * 60 * 1_000;
/// How far the clock of whoever made an invite may be ahead of the host's.
const CLOCKS_DIFFER_MS: i64 = 60 * 1_000;
/// The most conversations one invite brings someone into.
pub const MAX_INVITE_CONVERSATIONS: usize = 20;
/// What someone is let in as.
pub(super) const GIVEN_ROLES: [&str; 3] = [
    role::ORGANIZATION_OWNER,
    role::ORGANIZATION_MEMBER,
    role::ORGANIZATION_VIEWER,
];

/// What a joiner sends, on the one connection their invite opens.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "frame",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum JoinerFrame {
    /// First: the joiner fixes their keys and a random value without
    /// showing them.
    Commit { commitment: Commitment },
    /// Third: they show their keys, and who they are.
    Request(Box<RequestFrame>),
    #[serde(other)]
    Unsupported,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestFrame {
    #[serde(flatten)]
    pub joiner: Newcomer,
    /// Their person key's signature that the device is theirs.
    pub device_certificate: Signature,
    /// The invite's key's signature on who asks to join.
    pub join_request: Signature,
}

/// What the host answers a joiner.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "frame",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum HostFrame {
    /// Second: what the joiner's app checks, and the ids it signs over.
    Challenge(Box<Challenge>),
    /// Last: they wait for the owner, under this handle.
    Joined { handle: Handle },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Challenge {
    /// The ids the joiner and their device will have.
    pub principal: PrincipalId,
    pub device: DeviceId,
    /// The certificates that make the inviter an owner, the root's first and
    /// the inviter's last.
    pub owners: Vec<LogEntry>,
    pub invite: InviteStatement,
}

impl Challenge {
    /// What the joiner's app checks before it shows the host anything.
    pub fn introduction(&self) -> Introduction<'_> {
        Introduction {
            owners: &self.owners,
            invite: &self.invite,
        }
    }
}

/// A frame that was decided on: what to write, and what to answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Joining {
    pub changes: Vec<Change>,
    pub frame: HostFrame,
}

/// Counts a connection that was opened with the key of `invite`, as the
/// transport proved, or says why it goes no further. An invite is spent by
/// its tenth.
pub fn opened(host: &Host<'_>, invite: &InviteId, now_ms: i64) -> Result<Vec<Change>, Refusal> {
    let invite = host.good_invite(invite, now_ms)?;
    if invite.attempt.is_some() || invite.hellos >= MAX_INVITE_HELLOS {
        return Err(Refusal::InviteUsed);
    }
    // Nobody joins a frozen organization, and an invite is not spent there.
    host.unfrozen()?;
    host.taken(vec![Change::PutInvite(Invite {
        hellos: invite.hellos + 1,
        ..invite
    })])
}

/// Decides one frame of whoever holds the key of `invite`, as the transport
/// proved. The first frame spends the invite, whatever happens next.
pub(super) fn join(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    invite: &InviteId,
    now_ms: i64,
    frame: &JoinerFrame,
) -> Result<Joining, Refusal> {
    let caller = Caller {
        principal: PrincipalId::of_invite(invite),
        device: None,
        home: None,
        acting: None,
        context: Context {
            now_ms,
            attested: Attested::No,
        },
    };
    let invite = host.good_invite(invite, now_ms)?;
    host.unfrozen()?;
    let mut draft = Draft::new(host, ids, &caller);
    let organization = host.organization_ref();
    draft.allow(&caller.person(), action::ORGANIZATION_JOIN, &organization)?;
    let frame = match frame {
        JoinerFrame::Commit { commitment } => draft.commit(invite, commitment)?,
        JoinerFrame::Request(shown) => draft.request(&invite, shown)?,
        JoinerFrame::Unsupported => return Err(Refusal::Unsupported),
    };
    Ok(Joining {
        changes: draft.finish()?,
        frame,
    })
}

impl Host<'_> {
    /// The grant also lets an owner withdraw a link. It stays available
    /// until the guest joins, including while a link is outstanding.
    pub(super) fn can_invite(&self, actor: &Actor) -> bool {
        self.questions_owner()
            .is_none_or(|owner| actor.principal == owner && self.facts.head().seq == 1)
    }

    /// In a Work workspace at most one invitation holds the join grant.
    /// It keeps that place even between the first and last frames of a join.
    fn questions_invite(&self) -> Result<Option<Invite>, Refusal> {
        if self.questions_owner().is_none() {
            return Ok(None);
        }
        let role = role::of(role::INVITE_JOIN);
        let held = self
            .facts
            .holders(&self.organization_ref(), Some(&role), None, 2);
        let principal = match held.as_slice() {
            [] => return Ok(None),
            [one] => one,
            _ => return Err(DenyReason::NoGrant.into()),
        };
        let id = InviteId::new(principal.as_str()).map_err(|_| Refusal::UnknownInvite)?;
        self.facts
            .invite(&id)
            .map(Some)
            .ok_or(Refusal::UnknownInvite)
    }
}

impl Draft<'_> {
    pub(super) fn invite(
        &mut self,
        actor: &Actor,
        statement: &InviteStatement,
    ) -> Result<Reply, Refusal> {
        let host = self.host;
        let organization = host.organization_ref();
        self.allow(actor, action::MEMBER_INVITE, &organization)?;
        let invitation = &statement.statement;
        // Sending the same invite twice makes one. The key names it.
        if let Some(made) = host.facts.invite_by_key(&invitation.key) {
            return if &made.statement == statement {
                Ok(Reply::Invited { invite: made.id })
            } else {
                Err(Refusal::KeyInUse)
            };
        }
        if host.key_used(&invitation.key) {
            return Err(Refusal::KeyInUse);
        }
        // What an owner signed is theirs to send.
        let theirs =
            invitation.by == actor.principal && host.trust(&host.root_key()?).invite(statement);
        if !theirs {
            return Err(Refusal::InvalidSignature("invite".into()));
        }
        self.check_invitation(actor, invitation)?;
        if !host.can_invite(actor) {
            return Err(DenyReason::NoGrant.into());
        }
        if let Some(prior) = host.questions_invite()? {
            if !prior.cancelled && prior.expires_at_ms() > self.context.now_ms {
                return Err(DenyReason::NoGrant.into());
            }
            // Retire the old grant and any waiting guest atomically, even
            // if the clock later moves back before the old expiry.
            self.end_attempt(actor, &prior);
            let principal = PrincipalId::of_invite(&prior.id);
            self.revoke(&principal, &[role::INVITE_JOIN], &organization);
        }
        self.admitted(&self.invite_gate(&ORGANIZATION_INVITES), 1)?;

        let invite = Invite {
            id: self.ids.invite(),
            statement: statement.clone(),
            hellos: 0,
            cancelled: false,
            attempt: None,
        };
        let id = invite.id.clone();
        self.changes.push(Change::AddInvite {
            facts: invite.facts(host.scope()),
            invite,
        });
        self.grant_to(
            &PrincipalId::of_invite(&id),
            role::INVITE_JOIN,
            &organization,
        )?;
        Ok(Reply::Invited { invite: id })
    }

    /// Whether an invitation gives no more than one may.
    fn check_invitation(&self, actor: &Actor, invitation: &Invitation) -> Result<(), Refusal> {
        let invalid = |why: &'static str| Err(Refusal::InvalidInvite(why.into()));
        if !GIVEN_ROLES.contains(&invitation.role.as_str()) {
            return invalid("role");
        }
        let now_ms = self.context.now_ms;
        let latest = now_ms.saturating_add(INVITE_LASTS_MS + CLOCKS_DIFFER_MS);
        let ends = i64::try_from(invitation.expires_at_ms);
        if !ends.is_ok_and(|ends| ends > now_ms && ends <= latest) {
            return invalid("expiry");
        }
        // One answer for every conversation that does not qualify, whether
        // it exists or not.
        let to = &invitation.conversations;
        if self.host.questions_owner().is_some() {
            if invitation.role.as_str() != role::ORGANIZATION_MEMBER {
                return invalid("role");
            }
            if to.len() != 1 {
                return invalid("conversations");
            }
        }
        if to.len() > MAX_INVITE_CONVERSATIONS || !to.iter().all(|id| self.may_bring(actor, id)) {
            return invalid("conversations");
        }
        Ok(())
    }

    /// Whether `actor` could bring someone into a conversation: an open
    /// channel, or a private one they are in. Never a direct conversation,
    /// whose two parties are fixed.
    fn may_bring(&self, actor: &Actor, id: &ResourceId) -> bool {
        let place = self.host.conversation_ref(id);
        let adds = self.allows(actor, action::CONVERSATION_MEMBER_ADD, &place)
            || self.allows(actor, action::CONVERSATION_JOIN, &place);
        let found = self.host.facts.conversation(id);
        adds && found.is_some_and(|found| found.kind == ConversationKind::Channel)
    }

    fn end_attempt(&mut self, actor: &Actor, invite: &Invite) {
        if let Some(attempt) = &invite.attempt
            && let Ok((person, join, _)) = self.their_join(actor, &attempt.principal)
            && join.invite == invite.id
            && !self.host.was_turned_away(&person.id)
        {
            self.turn_away(&person.id);
        }
    }

    /// Spends an invite of the caller's own. In a Work workspace an
    /// outstanding handshake also has to release the sole guest place.
    pub(super) fn cancel_invite(
        &mut self,
        actor: &Actor,
        key: &PublicKey,
    ) -> Result<Reply, Refusal> {
        self.allow(actor, action::MEMBER_INVITE, &self.host.organization_ref())?;
        let invite = self
            .host
            .facts
            .invite_by_key(key)
            .filter(|invite| invite.statement.statement.by == actor.principal)
            .ok_or(Refusal::UnknownInvite)?;
        if invite.cancelled {
            return Ok(Reply::Done);
        }
        if invite.attempt.is_some() {
            if self.host.questions_owner().is_none() || self.host.facts.head().seq != 1 {
                return Ok(Reply::Done);
            }
            self.end_attempt(actor, &invite);
        }
        self.changes.push(Change::PutInvite(Invite {
            cancelled: true,
            ..invite
        }));
        Ok(Reply::Done)
    }

    fn commit(&mut self, invite: Invite, commitment: &Commitment) -> Result<HostFrame, Refusal> {
        if invite.attempt.is_some() {
            return Err(Refusal::InviteUsed);
        }
        // This spends the invite. Where there is no room for whoever comes
        // with it, it stays good until there is.
        self.host.has_room()?;
        let attempt = Attempt {
            commitment: *commitment,
            principal: self.ids.principal(),
            device: self.ids.device(),
        };
        let challenge = Challenge {
            principal: attempt.principal.clone(),
            device: attempt.device.clone(),
            owners: self.host.introduced(&invite.statement.statement.by),
            invite: invite.statement.clone(),
        };
        self.changes.push(Change::PutInvite(Invite {
            attempt: Some(attempt),
            ..invite
        }));
        Ok(HostFrame::Challenge(Box::new(challenge)))
    }

    fn request(&mut self, invite: &Invite, shown: &RequestFrame) -> Result<HostFrame, Refusal> {
        let host = self.host;
        // Nothing was committed to that this could belong to.
        let attempt = invite.attempt.as_ref().ok_or(Refusal::CommitmentMismatch)?;
        // The ids are someone's: theirs from an earlier try, or whose the log
        // says they are.
        if host.facts.person_record(&attempt.principal).is_some()
            || host.facts.device_record(&attempt.device).is_some()
        {
            return Err(Refusal::InviteUsed);
        }
        let newcomer = &shown.joiner;
        newcomer.check_keys(host)?;
        let joiner = Joiner {
            principal: attempt.principal.clone(),
            device: attempt.device.clone(),
            person_key: newcomer.person_key,
            device_key: newcomer.device_key,
            display_name: newcomer.display_name.clone(),
            device_kind: newcomer.device_kind.clone(),
            keystore_class: newcomer.keystore_class.clone(),
        };
        let device = joiner.device();
        let certificate: DeviceCertificate = Signed {
            statement: device.clone(),
            signature: shown.device_certificate,
        };
        if !certificate.holds(host.organization, &newcomer.person_key, host.keys) {
            return Err(Refusal::InvalidSignature("device_certificate".into()));
        }
        let request: JoinRequest = Signed {
            statement: joiner,
            signature: shown.join_request,
        };
        let invitation = &invite.statement.statement;
        if !request.holds(host.organization, &invitation.key, host.keys) {
            return Err(Refusal::InvalidSignature("join_request".into()));
        }
        newcomer.check_said()?;

        let handle = self.free_handle(&newcomer.display_name);
        let member = Member {
            principal: attempt.principal.clone(),
            person_key: newcomer.person_key,
            role: invitation.role.clone(),
            handle: handle.clone(),
            display_name: newcomer.display_name.clone(),
        };
        let join = Join {
            invite: invite.id.clone(),
            commitment: attempt.commitment,
            request,
            answer: None,
            random: None,
            left_out: Vec::new(),
        };
        self.put_on_record(&member, invite.expires_at_ms(), Some(join));
        self.add_device(device, Some(certificate));
        Ok(HostFrame::Joined { handle })
    }

    /// Someone who asked to join with an invite of the actor's own, and the
    /// invite. To any other owner there is no such join.
    fn their_join(
        &self,
        actor: &Actor,
        principal: &PrincipalId,
    ) -> Result<(Person, Join, Invite), Refusal> {
        let facts = self.host.facts;
        let person = facts
            .person_record(principal)
            .ok_or(Refusal::UnknownPrincipal)?;
        if person.came.is_some() {
            return Err(Refusal::AlreadyMember);
        }
        let join = person.join.clone().ok_or(Refusal::UnknownPrincipal)?;
        let invite = facts
            .invite(&join.invite)
            .filter(|invite| invite.statement.statement.by == actor.principal)
            .ok_or(Refusal::UnknownPrincipal)?;
        Ok((person, join, invite))
    }

    /// Whether someone who asked to join still waits for an answer.
    fn still_waits(&self, person: &PrincipalId) -> Result<(), Refusal> {
        if self.host.ran_out(person, self.context.now_ms) {
            return Err(Refusal::InviteExpired);
        }
        if self.host.was_turned_away(person) {
            return Err(Refusal::NotInOrganization);
        }
        Ok(())
    }

    /// Keeps what the owner who invited someone answers them. It admits
    /// nobody: it has the value that settles the code, and the joiner's app
    /// takes it only from a device of that owner.
    pub(super) fn answer_join(
        &mut self,
        actor: &Actor,
        principal: &PrincipalId,
        answer: &JoinAnswer,
    ) -> Result<Reply, Refusal> {
        let host = self.host;
        self.allow(actor, action::MEMBER_ANSWER, &host.organization_ref())?;
        let (person, join, invite) = self.their_join(actor, principal)?;
        self.still_waits(&person.id)?;
        // There is one answer. A second random value would be a second try
        // at the code.
        match &join.answer {
            Some(given) if given == answer => return Ok(Reply::Done),
            Some(_) => return Err(Refusal::AlreadyAnswered),
            None => {}
        }
        let device = host.own_device(self.caller)?;
        let inviter = host
            .facts
            .person_record(&actor.principal)
            .ok_or(Refusal::UnknownPrincipal)?;
        let committed = CommittedJoin {
            invite_key: &invite.statement.statement.key,
            commitment: &join.commitment,
            joiner: &join.request.statement,
        };
        let theirs = device.certificate.as_ref() == Some(&answer.device)
            && answer.holds(&committed, &inviter.member(), host.organization, host.keys);
        if !theirs {
            return Err(Refusal::InvalidSignature("join_answer".into()));
        }
        self.changes.push(Change::SetJoin {
            principal: person.id,
            join: Box::new(Join {
                answer: Some(answer.clone()),
                ..join
            }),
        });
        Ok(Reply::Done)
    }

    /// Keeps what a joiner committed to, for the owner's app to open. The
    /// policy knows no one who waits, so who sends it is asked here.
    pub(super) fn reveal_join(&mut self, random: &Random) -> Result<Reply, Refusal> {
        let host = self.host;
        let person = host
            .facts
            .person_record(&self.caller.principal)
            .ok_or(Refusal::UnknownPrincipal)?;
        if person.came.is_some() {
            return Err(Refusal::AlreadyMember);
        }
        host.own_device(self.caller)?;
        let join = person
            .join
            .filter(|join| join.answer.is_some())
            .ok_or(Refusal::NotAnswered)?;
        let invite = host
            .facts
            .invite(&join.invite)
            .ok_or(Refusal::UnknownInvite)?;
        let joiner = &join.request.statement;
        let shown = JoinerKeys {
            invite_key: invite.statement.statement.key,
            person_key: joiner.person_key,
            device_key: joiner.device_key,
            random: *random,
        };
        if shown.commitment() != join.commitment {
            return Err(Refusal::CommitmentMismatch);
        }
        if join.random.is_none() {
            self.changes.push(Change::SetJoin {
                principal: person.id,
                join: Box::new(Join {
                    random: Some(*random),
                    ..join
                }),
            });
        }
        Ok(Reply::Done)
    }

    /// Makes someone who waits a member, as what they were invited to be,
    /// where they were invited to.
    pub(super) fn confirm_member(
        &mut self,
        actor: &Actor,
        certificate: &LogEntry,
    ) -> Result<Reply, Refusal> {
        let host = self.host;
        self.allow(actor, action::MEMBER_CONFIRM, &host.organization_ref())?;
        let unsigned = || Refusal::InvalidSignature("member_certificate".into());
        let identity::Change::Member { by, member } = &certificate.statement.change else {
            return Err(unsigned());
        };
        // What an owner signed is theirs to send.
        if by != &actor.principal {
            return Err(unsigned());
        }
        // Sent again, it is answered as it was: nothing a channel saw since
        // is in it. Of someone the host knows only from the log it has no
        // such answer, and says that they are in.
        let known = host.facts.person_record(&member.principal);
        if let Some(person) = known
            && host.certificate_of(&person).as_ref() == Some(certificate)
            && let Some(join) = person.join
        {
            return Ok(Reply::Confirmed {
                left_out: join.left_out,
            });
        }
        let (person, join, invite) = self.their_join(actor, &member.principal)?;
        self.still_waits(&person.id)?;
        if member != &person.member() {
            return Err(unsigned());
        }
        // An owner who could not pass the presence check could do nothing.
        let manages = host
            .devices_of(&person.id, self.context.now_ms)
            .iter()
            .all(|device| {
                let there = Attested::Present;
                host.policy.proved(Some(&device.keystore), there) == there
            });
        if member.is_owner() && !manages {
            return Err(Refusal::InvalidInvite("role".into()));
        }
        self.let_in(&person.id, &person.role, certificate)?;

        let place = self.place_as(&person.role);
        let mut left_out = Vec::new();
        for id in channels(&invite) {
            // What was promised is given by whoever confirms, and only as
            // far as they can give it now. A channel they left meanwhile is
            // not theirs to bring anyone into.
            if self.may_bring(actor, &id) {
                self.grant_to(&person.id, place, &host.conversation_ref(&id))?;
            } else {
                left_out.push(id);
            }
        }
        if !left_out.is_empty() {
            self.changes.push(Change::SetJoin {
                principal: person.id,
                join: Box::new(Join {
                    left_out: left_out.clone(),
                    ..join
                }),
            });
        }
        Ok(Reply::Confirmed { left_out })
    }

    /// Turns away someone who waits. Nothing is signed about them. Their
    /// handle is free at once, and they are told until their time would have
    /// run out.
    pub(super) fn refuse_join(
        &mut self,
        actor: &Actor,
        principal: &PrincipalId,
    ) -> Result<Reply, Refusal> {
        self.allow(actor, action::MEMBER_CONFIRM, &self.host.organization_ref())?;
        let (person, _, invite) = self.their_join(actor, principal)?;
        if self.still_waits(&person.id).is_ok() {
            self.turn_away(&person.id);
            if self.host.questions_owner().is_some() {
                self.changes.push(Change::PutInvite(Invite {
                    cancelled: true,
                    ..invite
                }));
            }
        }
        Ok(Reply::Done)
    }
}

/// The conversations an invite is for, each once.
pub(super) fn channels(invite: &Invite) -> BTreeSet<ResourceId> {
    let to = &invite.statement.statement.conversations;
    to.iter().cloned().collect()
}

/// Someone who waits to be confirmed, as the app that invited them checks
/// them against its own record of the invite.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingJoin {
    /// The invite they came with.
    pub invite: InviteId,
    pub handle: Handle,
    pub commitment: Commitment,
    /// Who asks, signed with the invite's key.
    pub request: JoinRequest,
    pub device_certificate: DeviceCertificate,
    /// What they committed to, once they showed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub random: Option<Random>,
}

/// A page of who waits to be confirmed, in id order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PendingJoinsPage {
    pub joins: Vec<PendingJoin>,
    /// For the founder to withdraw a Work link whose reply was lost.
    /// Only the signed public statement, never the link or its seed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawable: Option<Box<InviteStatement>>,
    /// The `after` of the next page, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<PrincipalId>,
}

impl Host<'_> {
    /// An invite with which someone may still come, as far as its maker and
    /// the time go. It goes with the owner who made it.
    fn good_invite(&self, id: &InviteId, now_ms: i64) -> Result<Invite, Refusal> {
        let invite = self.facts.invite(id).ok_or(DenyReason::UnknownPrincipal)?;
        if invite.expires_at_ms() <= now_ms {
            return Err(Refusal::InviteExpired);
        }
        if invite.cancelled || !self.trust(&self.root_key()?).invite(&invite.statement) {
            return Err(Refusal::InviteUsed);
        }
        Ok(invite)
    }

    /// A page of who waits under invites of the asker's own.
    pub(super) fn pending_joins_page(
        &self,
        actor: &Actor,
        context: &Context,
        after: Option<&PrincipalId>,
        limit: usize,
    ) -> Result<PendingJoinsPage, Refusal> {
        self.allow(
            actor,
            action::of(action::MEMBER_CONFIRM),
            &self.organization_ref(),
            context,
        )?;
        let limit = page_limit(limit);
        // Of anyone else's joins not even the page says anything.
        let theirs = self
            .uncertified(after)
            .filter(|person| {
                !self.ran_out(&person.id, context.now_ms) && !self.was_turned_away(&person.id)
            })
            .filter_map(|person| self.pending_join(actor, person, context.now_ms));
        let mut joins: Vec<PendingJoin> = theirs.take(limit + 1).collect();
        let more = joins.len() > limit;
        joins.truncate(limit);
        let last = joins.last().filter(|_| more);
        let next = last.map(|join| join.request.statement.principal.clone());
        let withdrawable = if after.is_none() && joins.is_empty() && self.can_invite(actor) {
            self.questions_invite()?
                .filter(|invite| !invite.cancelled && invite.expires_at_ms() > context.now_ms)
                .filter(|invite| invite.statement.statement.by == actor.principal)
                .map(|invite| Box::new(invite.statement))
        } else {
            None
        };
        Ok(PendingJoinsPage {
            joins,
            next,
            withdrawable,
        })
    }

    fn pending_join(&self, actor: &Actor, person: Person, now_ms: i64) -> Option<PendingJoin> {
        let device = self.devices_of(&person.id, now_ms).into_iter().next()?;
        let join = person.join?;
        let invite = self.facts.invite(&join.invite)?;
        (invite.statement.statement.by == actor.principal).then_some(PendingJoin {
            invite: join.invite,
            handle: person.handle,
            commitment: join.commitment,
            request: join.request,
            device_certificate: device.certificate?,
            random: join.random,
        })
    }
}
