//! Channels and direct conversations: creating, joining and leaving them.

use super::decide::Draft;
use super::feature::FILES;
use super::{Change, Host, Refusal, Reply};
use crate::admission::MEMBER_CHANNELS;
use crate::conversation::{Conversation, ConversationKind, Visibility, check_name, dm_parties};
use crate::id::{ClientId, PrincipalId, PrincipalKind, ResourceId, RoleName};
use crate::names::{action, role};
use crate::policy::{Actor, DenyReason, MAX_LIST_PASSED, SetRef, Subject, set_roles};
use crate::resource::ResourceRef;

/// The role of someone in a conversation, by whether they take part in the
/// organization's conversations or only view it.
fn place(takes_part: bool) -> &'static str {
    if takes_part {
        role::CONVERSATION_MEMBER
    } else {
        role::CONVERSATION_VIEWER
    }
}

impl Host<'_> {
    pub(super) fn channel_available(&self, actor: &Actor, visibility: Visibility) -> bool {
        self.questions_owner().is_none_or(|owner| {
            actor.principal == owner
                && visibility == Visibility::Private
                && self.facts.channels_made(&owner, 1) == 0
        })
    }
}

impl Draft<'_> {
    /// Whether `actor` may read a channel whose name looks like `name`. A name
    /// is one channel's among what someone sees, and only that counts: a
    /// refusal tells nobody of a channel kept from them (D0 11). So the
    /// channels looked at are found as a list finds them, by rows that may
    /// give `actor` the reading, and none that has nothing of theirs is ever
    /// counted. Each is then asked of the rules.
    fn sees_like(&self, actor: &Actor, name: &str) -> bool {
        let read = action::of(action::CONVERSATION_READ);
        let set_roles = set_roles(self.host.policy, &read);
        let like =
            self.host
                .facts
                .channels_like(name, &actor.principal, &set_roles, MAX_LIST_PASSED);
        like.iter().any(|id| {
            let channel = self.host.conversation_ref(id);
            self.allows(actor, action::CONVERSATION_READ, &channel)
        })
    }

    /// The role a person holds in a conversation someone else puts them
    /// in: a member's when they take part in the organization's
    /// conversations, and a viewer's when they only view the organization.
    /// So nobody gains by being added, or written to, what the
    /// organization did not give them.
    fn place_of(&self, person: &PrincipalId) -> &'static str {
        place(self.takes_part(person))
    }

    /// The role someone who becomes `role` in the organization holds in a
    /// conversation they are put in.
    pub(super) fn place_as(&self, role: &RoleName) -> &'static str {
        let person = PrincipalKind::known(PrincipalKind::PERSON);
        let creates = action::of(action::CONVERSATION_CREATE);
        place(self.host.policy.role_grants(role, &person, &creates))
    }

    /// Gives `person` the place in a direct conversation that the
    /// organization gives them now, in place of the one they had when it
    /// was opened. So someone written to while they only viewed the
    /// organization writes there once they take part in it, and someone
    /// who no longer does reads only. Someone who has no place in the
    /// organization any more is given none.
    fn place_again(&mut self, person: &PrincipalId, dm: &ResourceRef) -> Result<(), Refusal> {
        if !self.may(person, action::ORGANIZATION_READ) {
            return Ok(());
        }
        let place = self.place_of(person);
        if self.holds(person, place, dm) {
            return Ok(());
        }
        self.revoke(
            person,
            &[role::CONVERSATION_MEMBER, role::CONVERSATION_VIEWER],
            dm,
        );
        self.grant_to(person, place, dm)
    }

    pub(super) fn create_channel(
        &mut self,
        actor: &Actor,
        name: &str,
        visibility: Visibility,
        client_id: &ClientId,
    ) -> Result<Reply, Refusal> {
        let organization = self.host.organization_ref();
        self.allow(actor, action::CONVERSATION_CREATE, &organization)?;
        if visibility == Visibility::Unknown {
            return Err(Refusal::Unsupported);
        }
        // Sending the same request twice makes one channel. Under the same
        // name for the request, anything else is a mistake.
        let made = self
            .host
            .facts
            .conversation_by_client(&actor.principal, client_id);
        if let Some(made) = made {
            let same = self.host.facts.conversation(&made).is_some_and(|found| {
                found.name.as_deref() == Some(name) && found.visibility == visibility
            });
            return if same {
                Ok(Reply::Conversation { id: made })
            } else {
                Err(Refusal::ClientIdReused)
            };
        }
        if !self.host.channel_available(actor, visibility) {
            return Err(DenyReason::NoGrant.into());
        }
        check_name(name).map_err(|why| Refusal::InvalidName(why.into()))?;
        if self.sees_like(actor, name) {
            return Err(Refusal::NameTaken);
        }
        let made = self.channel_gate(&MEMBER_CHANNELS, &actor.principal);
        self.admitted(&made, 1)?;
        let id = &self.ids.conversation();
        self.changes.push(Change::Requested {
            by: actor.principal.clone(),
            client_id: client_id.clone(),
            conversation: id.clone(),
        });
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
        self.grant_to(&actor.principal, role::CONVERSATION_MEMBER, &channel)?;
        // Whoever the organization lets moderate does so in every
        // conversation they are a member of. That is one row here for each
        // role that lets them, read when it is asked: nothing is copied
        // when someone joins, and nothing is left when their standing in
        // the organization changes.
        let moderates = action::of(action::CONVERSATION_MODERATE);
        let moderating: Vec<RoleName> = self
            .host
            .policy
            .roles()
            .filter(|(_, role)| role.actions.contains(&moderates))
            .map(|(name, _)| name.clone())
            .collect();
        for role in moderating {
            let set = SetRef {
                object: organization.clone(),
                role,
            };
            self.grant(
                Subject::Set(set),
                role::of(role::CONVERSATION_MODERATOR),
                &channel,
            )?;
        }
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
                self.grant(Subject::Set(set), role::of(gives), &channel)?;
            }
        }
        Ok(Reply::Conversation { id: id.clone() })
    }

    pub(super) fn open_dm(
        &mut self,
        actor: &Actor,
        with: &PrincipalId,
        via: Option<&ResourceId>,
    ) -> Result<Reply, Refusal> {
        self.allow(actor, action::DM_OPEN, &self.host.organization_ref())?;
        if with == &actor.principal {
            return Err(Refusal::NotAddressable);
        }
        let parties = dm_parties(&actor.principal, with);
        if let Some(existing) = self.host.facts.dm_between(&parties) {
            // What put its parties there may have changed since. Opening
            // it again seats the agents that manage an agent now, and
            // gives each person the place the organization gives them now.
            let dm = self.host.conversation_ref(&existing);
            if self.is_agent(with) {
                self.seat_under_managers(actor, with, &dm, true)?;
            }
            for party in &parties {
                if self.is_person(party) {
                    self.place_again(party, &dm)?;
                }
            }
            self.let_own_agent_upload(&parties, &dm)?;
            return Ok(Reply::Conversation { id: existing });
        }
        let peer = self
            .host
            .facts
            .principal(with)
            .ok_or(Refusal::UnknownPrincipal)?;
        // An agent and its owner reach each other without a place they
        // share. Anyone else is reached only through one.
        let owned = |owner: &PrincipalId, agent: &PrincipalId| {
            self.host.owner_of(agent).as_ref() == Some(owner)
        };
        let own = owned(&actor.principal, with) || owned(with, &actor.principal);
        match via {
            None if own => {}
            None => return Err(Refusal::NotShared),
            Some(via) => {
                let shared = self.host.conversation_ref(via);
                let now_ms = self.context.now_ms;
                if !self.allows(actor, action::CONVERSATION_READ, &shared)
                    || !self
                        .host
                        .may(with, action::CONVERSATION_READ, &shared, now_ms)
                {
                    return Err(Refusal::NotShared);
                }
            }
        }
        let id = &self.ids.conversation();
        self.changes.push(Change::PutConversation(Conversation {
            id: id.clone(),
            kind: ConversationKind::Dm,
            visibility: Visibility::Private,
            name: None,
            parties: Some(parties.clone()),
            last_seq: 0,
            purged_through: 0,
        }));
        let dm = self.host.conversation_ref(id);
        self.grant_to(&actor.principal, role::CONVERSATION_MEMBER, &dm)?;
        if peer.kind.is(PrincipalKind::PERSON) {
            // Someone who only views the organization reads what is
            // written to them, and gains nothing a member has.
            self.grant_to(with, self.place_of(with), &dm)?;
        } else if peer.kind.is(PrincipalKind::AGENT) {
            // Only its owner writes to an agent directly: seating asks
            // that of each agent it seats. The agents that manage it are
            // seated beside it, since it reads nothing they cannot. They
            // are seated, and are no party to the conversation.
            self.seat_under_managers(actor, with, &dm, true)?;
        } else {
            return Err(Refusal::NotAddressable);
        }
        self.let_own_agent_upload(&parties, &dm)?;
        Ok(Reply::Conversation { id: id.clone() })
    }

    /// Lets an agent add files to its direct conversation with its own
    /// person, where the host keeps files (#2651): what it sends them is
    /// theirs as much as what it says. Anywhere else an agent adds files
    /// only where its owner gives it that role.
    fn let_own_agent_upload(
        &mut self,
        parties: &[PrincipalId; 2],
        dm: &ResourceRef,
    ) -> Result<(), Refusal> {
        if !self.host.features.contains(&FILES) {
            return Ok(());
        }
        for (agent, person) in [(&parties[0], &parties[1]), (&parties[1], &parties[0])] {
            let own = self.host.owner_of(agent).as_ref() == Some(person);
            if own && !self.holds(agent, role::AGENT_UPLOADER, dm) {
                self.grant_to(agent, role::AGENT_UPLOADER, dm)?;
            }
        }
        Ok(())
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
            self.grant_to(&actor.principal, role::CONVERSATION_MEMBER, &channel)?;
        }
        Ok(Reply::Done)
    }

    /// Puts `person` in a channel its actor is a member of, as what they
    /// are in the organization ([`Draft::place_of`]).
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
        if !self.may(person, action::ORGANIZATION_READ) {
            return Err(Refusal::NotInOrganization);
        }
        let place = self.place_of(person);
        if !self.holds(person, place, &channel) {
            self.grant_to(person, place, &channel)?;
        }
        Ok(Reply::Done)
    }

    /// Whether `person` takes part in the organization's conversations,
    /// rather than only viewing it: they may create one.
    fn takes_part(&self, person: &PrincipalId) -> bool {
        self.may(person, action::CONVERSATION_CREATE)
    }

    /// Whether `person` may do `name` in the organization now, whoever is
    /// asking about them ([`Host::may`]).
    fn may(&self, person: &PrincipalId, name: &'static str) -> bool {
        let organization = self.host.organization_ref();
        self.host
            .may(person, name, &organization, self.context.now_ms)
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
            &[role::CONVERSATION_MEMBER, role::CONVERSATION_VIEWER],
            &channel,
        );
        Ok(Reply::Done)
    }
}
