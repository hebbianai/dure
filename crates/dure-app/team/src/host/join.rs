//! Joining an organization: an owner invites, three frames bring someone in,
//! and the owner confirms them.
//!
//! The host carries both sides' words and is believed by neither. What it
//! could change on the way is covered by a signature it cannot make, or by
//! the six digits the two people compare ([`PendingJoin::code`]).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::decide::Draft;
use super::directory::{Arrival, Newcomer};
use super::{Caller, Change, Host, IdSource, Refusal, Reply};
use crate::admission::ORGANIZATION_INVITES;
use crate::conversation::ConversationKind;
use crate::id::{DeviceId, Handle, InviteId, PrincipalId, RoleName};
use crate::identity::{
    Commitment, DeviceCertificate, HostFingerprint, Invitation, InviteStatement, JoinCode,
    JoinRequest, Joiner, JoinerKeys, Member, MemberCertificate, MemberDevice, PublicKey, Random,
    Signature, Signed, Trust,
};
use crate::member::{Attempt, Invite, Join, Person};
use crate::names::{action, role};
use crate::policy::{Actor, Attested, Context, DenyReason, MAX_PAGE};

/// The longest an invite lasts: a day.
pub const INVITE_LASTS_MS: i64 = 24 * 60 * 60 * 1_000;
/// How far the clock of whoever made an invite may be ahead of the host's.
const CLOCKS_DIFFER_MS: i64 = 60 * 1_000;
/// The most conversations one invite brings someone into.
pub const MAX_INVITE_CONVERSATIONS: usize = 20;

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
    /// Third: they show what they fixed, and who they are.
    Reveal(Box<Reveal>),
    #[serde(other)]
    Unsupported,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reveal {
    #[serde(flatten)]
    pub joiner: Newcomer,
    pub random: Random,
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
    /// Second: the host's random value, and what the joiner's app checks and
    /// signs.
    Challenge(Box<Challenge>),
    /// Last: they wait for the owner, under this handle.
    Joined { handle: Handle },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Challenge {
    pub random: Random,
    /// The ids the joiner and their device will have.
    pub principal: PrincipalId,
    pub device: DeviceId,
    pub owner: MemberCertificate,
    pub invite: InviteStatement,
}

impl Challenge {
    /// Whether the owner whose key came in the link certified themselves and
    /// made this invite, whose own key did too. A joiner's app asks this
    /// before it shows the host anything.
    pub fn holds(&self, trust: &Trust<'_>, invite_key: &PublicKey) -> bool {
        &self.owner.statement.person_key == trust.owner_key
            && trust.member(&self.owner).is_ok()
            && &self.invite.statement.key == invite_key
            && self
                .invite
                .holds(trust.organization, trust.owner_key, trust.keys)
    }
}

/// A frame that was decided on: what to write, and what to answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Joining {
    pub changes: Vec<Change>,
    pub frame: HostFrame,
}

/// Decides one frame of whoever holds the key of `invite`, as the transport
/// proved. The first frame uses the invite up, whatever happens next.
pub fn join(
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
    let invite = host
        .facts
        .invite(invite)
        .ok_or(DenyReason::UnknownPrincipal)?;
    if invite.expires_at_ms() <= now_ms {
        return Err(Refusal::InviteExpired);
    }
    let mut draft = Draft::new(host, ids, &caller);
    let organization = host.organization_ref();
    draft.allow(&caller.person(), action::ORGANIZATION_JOIN, &organization)?;
    let frame = match frame {
        JoinerFrame::Commit { commitment } => draft.commit(invite, commitment)?,
        JoinerFrame::Reveal(shown) => draft.reveal(invite, shown)?,
        JoinerFrame::Unsupported => return Err(Refusal::Unsupported),
    };
    Ok(Joining {
        changes: draft.finish(),
        frame,
    })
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
        if host.facts.key_used(&invitation.key) {
            return Err(Refusal::KeyInUse);
        }
        if !statement.holds(host.organization, &host.owner_key()?, host.keys) {
            return Err(Refusal::InvalidSignature("invite".into()));
        }
        self.check_invitation(actor, invitation)?;
        self.admitted(&self.invite_gate(&ORGANIZATION_INVITES), 1)?;

        let invite = Invite {
            id: self.ids.invite(),
            statement: statement.clone(),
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
        // There is one owner, whose key every certificate goes back to.
        let gives = [role::ORGANIZATION_MEMBER, role::ORGANIZATION_VIEWER];
        if !gives.contains(&invitation.role.as_str()) {
            return invalid("role");
        }
        let now_ms = self.context.now_ms;
        let latest = now_ms.saturating_add(INVITE_LASTS_MS + CLOCKS_DIFFER_MS);
        let ends = i64::try_from(invitation.expires_at_ms);
        if !ends.is_ok_and(|ends| ends > now_ms && ends <= latest) {
            return invalid("expiry");
        }
        if invitation.conversations.len() > MAX_INVITE_CONVERSATIONS {
            return invalid("conversations");
        }
        for id in &invitation.conversations {
            let found = self.conversation_for(actor, action::CONVERSATION_MEMBER_ADD, id)?;
            if found.kind != ConversationKind::Channel {
                return Err(Refusal::NotAChannel);
            }
        }
        Ok(())
    }

    fn commit(&mut self, invite: Invite, commitment: &Commitment) -> Result<HostFrame, Refusal> {
        if invite.attempt.is_some() {
            return Err(Refusal::InviteUsed);
        }
        let owner = self
            .host
            .owner()
            .and_then(|owner| owner.certificate)
            .ok_or(DenyReason::UnknownOrganization)?;
        let attempt = Attempt {
            commitment: *commitment,
            random: self.ids.random(),
            principal: self.ids.principal(),
            device: self.ids.device(),
        };
        self.changes.push(Change::UseInvite {
            invite: invite.id,
            attempt: attempt.clone(),
        });
        Ok(HostFrame::Challenge(Box::new(Challenge {
            random: attempt.random,
            principal: attempt.principal,
            device: attempt.device,
            owner,
            invite: invite.statement,
        })))
    }

    fn reveal(&mut self, invite: Invite, shown: &Reveal) -> Result<HostFrame, Refusal> {
        let host = self.host;
        // Without a first frame there is nothing the third one could match.
        let attempt = invite.attempt.as_ref().ok_or(Refusal::CommitmentMismatch)?;
        if host.facts.person(&attempt.principal).is_some() {
            return Err(Refusal::InviteUsed);
        }
        let newcomer = &shown.joiner;
        let fixed = JoinerKeys {
            invite: invite.id.clone(),
            person_key: newcomer.person_key,
            device_key: newcomer.device_key,
            random: shown.random,
        };
        if fixed.commitment() != attempt.commitment {
            return Err(Refusal::CommitmentMismatch);
        }
        newcomer.check_keys(host)?;

        let request: JoinRequest = Signed {
            statement: Joiner {
                principal: attempt.principal.clone(),
                device: attempt.device.clone(),
                person_key: newcomer.person_key,
                device_key: newcomer.device_key,
                display_name: newcomer.display_name.clone(),
                device_kind: newcomer.device_kind.clone(),
                keystore_class: newcomer.keystore_class.clone(),
            },
            signature: shown.join_request,
        };
        let certificate: DeviceCertificate = Signed {
            statement: certified_device(&request.statement),
            signature: shown.device_certificate,
        };
        if !certificate.holds(host.organization, &newcomer.person_key, host.keys) {
            return Err(Refusal::InvalidSignature("device_certificate".into()));
        }
        if !request.holds(
            host.organization,
            &invite.statement.statement.key,
            host.keys,
        ) {
            return Err(Refusal::InvalidSignature("join_request".into()));
        }
        newcomer.check_said()?;

        let handle = self.take_in(Arrival {
            principal: &attempt.principal,
            device: &attempt.device,
            newcomer,
            waits_until_ms: invite.expires_at_ms(),
            certificate: Some(certificate),
            join: Some(Join {
                invite: invite.id.clone(),
                request,
                joiner_random: shown.random,
                host_random: attempt.random,
            }),
        });
        Ok(HostFrame::Joined { handle })
    }

    /// Makes someone who waits a member, as what they were invited to be,
    /// where they were invited to.
    pub(super) fn confirm_member(
        &mut self,
        actor: &Actor,
        certificate: &MemberCertificate,
    ) -> Result<Reply, Refusal> {
        let host = self.host;
        self.allow(actor, action::MEMBER_CONFIRM, &host.organization_ref())?;
        let person = self.person(&certificate.statement.principal)?;
        if let Some(already) = &person.certificate {
            // Nothing renews a certificate yet.
            return if already == certificate {
                Ok(Reply::Done)
            } else {
                Err(Refusal::AlreadyMember)
            };
        }
        if host.ran_out(&person.id, self.context.now_ms) {
            return Err(Refusal::InviteExpired);
        }
        if !host.waits(&person.id, self.context.now_ms) {
            return Err(Refusal::NotInOrganization);
        }
        let invitation = host
            .invitation_of(&person)
            .ok_or(Refusal::NotInOrganization)?
            .statement
            .statement;
        let place = self.place_as(&invitation.role);
        self.certify(&person, invitation.role, certificate)?;
        self.grant_to(
            &person.id,
            role::ORGANIZATION_JOINED,
            &host.organization_ref(),
        )?;
        let channels: BTreeSet<_> = invitation.conversations.iter().collect();
        for id in channels {
            // What was promised is given by whoever confirms, and only as
            // far as they can give it now. A channel they left meanwhile is
            // not theirs to bring anyone into.
            let channel = host.conversation_ref(id);
            if self.allows(actor, action::CONVERSATION_MEMBER_ADD, &channel) {
                self.grant_to(&person.id, place, &channel)?;
            }
        }
        Ok(Reply::Done)
    }

    /// Turns away someone who waits. Their handle is free at once, and they
    /// are told until their time would have run out.
    pub(super) fn refuse_join(
        &mut self,
        actor: &Actor,
        principal: &PrincipalId,
    ) -> Result<Reply, Refusal> {
        self.allow(actor, action::MEMBER_CONFIRM, &self.host.organization_ref())?;
        let person = self.person(principal)?;
        if person.certificate.is_some() {
            return Err(Refusal::AlreadyMember);
        }
        if self.host.waits(principal, self.context.now_ms) {
            self.changes.push(Change::TurnAway(principal.clone()));
            self.disconnect(principal);
        }
        Ok(Reply::Done)
    }
}

/// What a joiner certifies of the device they ask with.
fn certified_device(joiner: &Joiner) -> MemberDevice {
    MemberDevice {
        principal: joiner.principal.clone(),
        device: joiner.device.clone(),
        device_key: joiner.device_key,
        device_kind: joiner.device_kind.clone(),
        keystore_class: joiner.keystore_class.clone(),
    }
}

/// Someone who waits to be confirmed, as the owner's app checks them.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingJoin {
    pub handle: Handle,
    /// Who asks, signed with the invite's key.
    pub request: JoinRequest,
    pub device_certificate: DeviceCertificate,
    pub joiner_random: Random,
    pub host_random: Random,
    /// The invite they came with.
    pub invite: InviteId,
}

impl PendingJoin {
    /// The six digits to compare with the joiner, if whoever holds the key
    /// of that invite made this join. `None` when the host put anything in it
    /// that they did not sign: then there is nothing to compare, and only to
    /// refuse.
    ///
    /// The owner's app takes nothing here from the host. It has the host's
    /// fingerprint and the owner's key from when it pinned them, and
    /// `invite_key` from its own record of the invites it made: of one that
    /// has not ended, and with which nobody was confirmed or refused yet.
    pub fn code(
        &self,
        trust: &Trust<'_>,
        host: &HostFingerprint,
        invite_key: &PublicKey,
    ) -> Option<JoinCode> {
        let joiner = &self.request.statement;
        let (organization, keys) = (trust.organization, trust.keys);
        let theirs = self.request.holds(organization, invite_key, keys)
            && self.device_certificate.statement == certified_device(joiner)
            && self
                .device_certificate
                .holds(organization, &joiner.person_key, keys);
        theirs.then(|| {
            let fixed = JoinerKeys {
                invite: self.invite.clone(),
                person_key: joiner.person_key,
                device_key: joiner.device_key,
                random: self.joiner_random,
            };
            JoinCode::of(
                host,
                organization,
                trust.owner_key,
                &fixed,
                &self.host_random,
            )
        })
    }

    /// What the owner certifies to confirm them, as the `role` their own
    /// record of the invite says. Only the handle is the host's choice.
    pub fn member(&self, role: RoleName) -> Member {
        let joiner = &self.request.statement;
        Member {
            principal: joiner.principal.clone(),
            person_key: joiner.person_key,
            role,
            handle: self.handle.clone(),
            display_name: joiner.display_name.clone(),
            serial: 1,
        }
    }
}

/// A page of who waits to be confirmed, in id order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingJoinsPage {
    pub joins: Vec<PendingJoin>,
    /// The `after` of the next page, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<PrincipalId>,
}

impl Host<'_> {
    /// The invite someone came with.
    fn invitation_of(&self, person: &Person) -> Option<Invite> {
        let join = person.join.as_ref()?;
        self.facts.invite(&join.invite)
    }

    /// A page of who waits, for whoever could confirm them.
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
        let limit = limit.clamp(1, MAX_PAGE);
        let mut found = self.facts.uncertified(after, limit + 1);
        let more = found.len() > limit;
        found.truncate(limit);
        let next = found.last().filter(|_| more).map(|last| last.id.clone());
        let joins = found
            .into_iter()
            .filter(|person| self.waits(&person.id, context.now_ms))
            .filter_map(|person| self.pending_join(person))
            .collect();
        Ok(PendingJoinsPage { joins, next })
    }

    fn pending_join(&self, person: Person) -> Option<PendingJoin> {
        let device = self.devices_of(&person.id).into_iter().next()?;
        let join = person.join?;
        Some(PendingJoin {
            handle: person.handle,
            request: join.request,
            device_certificate: device.certificate?,
            joiner_random: join.joiner_random,
            host_random: join.host_random,
            invite: join.invite,
        })
    }
}
