//! Channels and direct conversations: creating, joining and leaving them.

use super::decide::Draft;
use super::{Change, Refusal, Reply};
use crate::conversation::{Conversation, ConversationKind, Visibility, check_name, dm_parties};
use crate::id::{PrincipalId, PrincipalKind, ResourceId};
use crate::names::{action, role};
use crate::policy::{Actor, SetRef, Subject};
use crate::resource::ResourceRef;

impl Draft<'_> {
    /// Makes `member` a member, and a moderator when the organization lets
    /// them moderate the conversations they are in.
    fn admit_member(&mut self, member: &Actor, on: &ResourceRef) -> Result<(), Refusal> {
        self.grant_to(&member.principal, role::CONVERSATION_MEMBER, on)?;
        if self.allows(
            member,
            action::CONVERSATION_MODERATE,
            &self.host.organization_ref(),
        ) {
            self.grant_to(&member.principal, role::CONVERSATION_MODERATOR, on)?;
        }
        Ok(())
    }

    pub(super) fn create_channel(
        &mut self,
        actor: &Actor,
        id: &ResourceId,
        name: &str,
        visibility: Visibility,
    ) -> Result<Reply, Refusal> {
        let organization = self.host.organization_ref();
        self.allow(actor, action::CONVERSATION_CREATE, &organization)?;
        check_name(name).map_err(Refusal::InvalidName)?;
        if self.host.facts.conversation(id).is_some() {
            return Err(Refusal::IdTaken);
        }
        if self.host.facts.channel_named(name).is_some() {
            return Err(Refusal::NameTaken);
        }
        self.changes.push(Change::PutConversation(Conversation {
            id: id.clone(),
            kind: ConversationKind::Channel,
            visibility,
            name: Some(name.to_string()),
            parties: None,
            last_seq: 0,
            purged_through: 0,
        }));
        let channel = self.host.conversation_ref(id);
        self.admit_member(actor, &channel)?;
        if visibility == Visibility::Open {
            // What an open channel gives the organization: its own rows, on
            // itself, for the organization's members and viewers.
            for (members, gives) in [
                (role::ORGANIZATION_MEMBER, role::CONVERSATION_OPEN),
                (role::ORGANIZATION_VIEWER, role::CONVERSATION_OPEN_READ),
            ] {
                let set = SetRef {
                    object: organization.clone(),
                    role: role::of(members),
                };
                self.grant(Subject::Set(set), gives, &channel)?;
            }
        }
        Ok(Reply::Conversation { id: id.clone() })
    }

    pub(super) fn open_dm(
        &mut self,
        actor: &Actor,
        id: &ResourceId,
        with: &PrincipalId,
        via: &ResourceId,
    ) -> Result<Reply, Refusal> {
        self.allow(actor, action::DM_OPEN, &self.host.organization_ref())?;
        if with == &actor.principal {
            return Err(Refusal::NotAddressable);
        }
        let parties = dm_parties(&actor.principal, with);
        if let Some(existing) = self.host.facts.dm_between(&parties) {
            // The agents above an agent may have changed since: opening its
            // conversation again seats those that manage it now.
            if self.is_agent(with) {
                let dm = self.host.conversation_ref(&existing);
                self.seat_under_managers(actor, with, &dm, true)?;
            }
            return Ok(Reply::Conversation { id: existing });
        }
        let peer = self
            .host
            .facts
            .principal(with)
            .ok_or(Refusal::UnknownPrincipal)?;
        let shared = self.host.conversation_ref(via);
        if !self.allows(actor, action::CONVERSATION_READ, &shared)
            || !self.allows(
                &self.host.standing(with),
                action::CONVERSATION_READ,
                &shared,
            )
        {
            return Err(Refusal::NotShared);
        }
        if self.host.facts.conversation(id).is_some() {
            return Err(Refusal::IdTaken);
        }
        self.changes.push(Change::PutConversation(Conversation {
            id: id.clone(),
            kind: ConversationKind::Dm,
            visibility: Visibility::Private,
            name: None,
            parties: Some(parties),
            last_seq: 0,
            purged_through: 0,
        }));
        let dm = self.host.conversation_ref(id);
        self.grant_to(&actor.principal, role::CONVERSATION_MEMBER, &dm)?;
        if peer.kind.is(PrincipalKind::PERSON) {
            self.grant_to(with, role::CONVERSATION_MEMBER, &dm)?;
        } else if peer.kind.is(PrincipalKind::AGENT) {
            // Only its owner writes to an agent directly: seating asks
            // that of each agent it seats. The agents that manage it are
            // seated beside it, since it reads nothing they cannot. They
            // are seated, and are no party to the conversation.
            self.seat_under_managers(actor, with, &dm, true)?;
        } else {
            return Err(Refusal::NotAddressable);
        }
        Ok(Reply::Conversation { id: id.clone() })
    }

    pub(super) fn join(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
    ) -> Result<Reply, Refusal> {
        let found = self.conversation_for(actor, action::CONVERSATION_JOIN, conversation)?;
        if found.kind != ConversationKind::Channel {
            return Err(Refusal::NotAChannel);
        }
        let channel = self.host.conversation_ref(conversation);
        if !self.holds(&actor.principal, role::CONVERSATION_MEMBER, &channel) {
            self.admit_member(actor, &channel)?;
        }
        Ok(Reply::Done)
    }

    /// Puts `person` in a channel its actor is a member of. Whoever takes
    /// part in the organization's conversations comes in as a member;
    /// whoever only views the organization comes in reading only.
    pub(super) fn add_member(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
        person: &PrincipalId,
    ) -> Result<Reply, Refusal> {
        let found = self.conversation_for(actor, action::CONVERSATION_MEMBER_ADD, conversation)?;
        if found.kind != ConversationKind::Channel {
            return Err(Refusal::NotAChannel);
        }
        let channel = self.host.conversation_ref(conversation);
        let added = self
            .host
            .facts
            .principal(person)
            .ok_or(Refusal::UnknownPrincipal)?;
        if !added.kind.is(PrincipalKind::PERSON) {
            return Err(Refusal::NotAPerson);
        }
        let organization = self.host.organization_ref();
        let standing = self.host.standing(person);
        if !self.allows(&standing, action::ORGANIZATION_READ, &organization) {
            return Err(Refusal::NotInOrganization);
        }
        if self.takes_part(person) {
            if !self.holds(person, role::CONVERSATION_MEMBER, &channel) {
                self.admit_member(&standing, &channel)?;
            }
        } else if !self.holds(person, role::CONVERSATION_VIEWER, &channel) {
            self.grant_to(person, role::CONVERSATION_VIEWER, &channel)?;
        }
        Ok(Reply::Done)
    }

    /// Whether `person` takes part in the organization's conversations,
    /// rather than only viewing it: they hold a row of their own on the
    /// organization that lets them create one. What a role gives is asked
    /// of the vocabulary.
    fn takes_part(&self, person: &PrincipalId) -> bool {
        let creates = action::of(action::CONVERSATION_CREATE);
        self.host
            .facts
            .own_rows(person, &self.host.organization_ref())
            .iter()
            .any(|row| {
                self.host
                    .policy
                    .role(&row.role)
                    .is_some_and(|role| role.actions.contains(&creates))
            })
    }

    pub(super) fn leave(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
    ) -> Result<Reply, Refusal> {
        let found = self.conversation_for(actor, action::CONVERSATION_LEAVE, conversation)?;
        if found.kind != ConversationKind::Channel {
            return Err(Refusal::NotAChannel);
        }
        let channel = self.host.conversation_ref(conversation);
        // Every row that put them there: whoever leaves reads no more.
        self.revoke(
            &actor.principal,
            &[
                role::CONVERSATION_MEMBER,
                role::CONVERSATION_VIEWER,
                role::CONVERSATION_MODERATOR,
            ],
            &channel,
        );
        Ok(Reply::Done)
    }
}
