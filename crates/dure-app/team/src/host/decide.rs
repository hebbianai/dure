//! The transition that answers a command.

use std::collections::BTreeMap;

use super::audit::{Request, witnessed};
use super::directory::Place;
use super::frozen::goes_on_frozen;
use super::log::{entries_of, with_log};
use super::post::Posting;
use super::staged::Staged;
use super::{Caller, Change, Command, Effect, Host, IdSource, Outcome, Refusal, Reply, Settlement};
use crate::admission::{
    Counter, CounterKey, MEMBER_AGENT_WRITES, MEMBER_CHANGES, MEMBER_MANAGING, MEMBER_MARKS,
    MEMBER_WRITES, ORGANIZATION_EVENTS,
};
use crate::conversation::{Conversation, DeliveryState, PersonOrigin};
use crate::id::{DeliveryId, PrincipalId, PrincipalKind, ResourceId, RoleName};
use crate::names::{action, role};
use crate::policy::{Actor, Condition, Context, DenyReason, RelationRow, Subject, check_row};
use crate::principal::OrganizationKind;
use crate::resource::ResourceRef;

/// Decides one command: the changes to store and the reply, or why not.
pub fn decide(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    caller: &Caller,
    command: &Command,
) -> Result<Outcome, Refusal> {
    decide_framed(host, ids, caller, command, &[])
}

/// Decides one command a member's frame carried, which relies on `frame`
/// besides what the command is. That is asked where what the command relies
/// on is: once where the caller stands is settled.
pub(super) fn decide_framed(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    caller: &Caller,
    command: &Command,
    frame: &[String],
) -> Result<Outcome, Refusal> {
    decide_as(host, ids, caller, command, frame, false, None)
}

/// Decides a command of the backend that holds its agents' secrets (#2843):
/// it alone may ask for one and say one was given, since it holds the value.
/// No client names it: it has no form in any request.
pub(super) fn decide_held(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    caller: &Caller,
    command: &Command,
) -> Result<Outcome, Refusal> {
    decide_as(host, ids, caller, command, &[], true, None)
}

/// Decides a command whose connection the backend proved came from the
/// person's verified Dure app or paired phone (#5695). No client request body
/// names this origin.
pub(super) fn decide_from_person(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    caller: &Caller,
    command: &Command,
    origin: PersonOrigin,
) -> Result<Outcome, Refusal> {
    decide_as(host, ids, caller, command, &[], false, Some(origin))
}

fn decide_as(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    caller: &Caller,
    command: &Command,
    frame: &[String],
    held: bool,
    person_origin: Option<PersonOrigin>,
) -> Result<Outcome, Refusal> {
    // Whoever waits to be let in sends two commands, which ask for themselves
    // who sends them: sealing what they founded, and what a join still needs.
    match (host.place(caller)?, command) {
        (Place::Asked, _) | (_, Command::Seal { .. } | Command::RevealJoin { .. }) => {}
        (Place::Waits, _) => return Err(DenyReason::Standing.into()),
    }
    // A frozen organization is read-only, but for what its owners do about an
    // incident, anyone's leave, and the membership entries owners signed (D0 6).
    if !goes_on_frozen(command) {
        host.unfrozen()?;
    }
    host.offers(caller, command.requires())?;
    host.speaks(frame)?;
    let mut draft = Draft::new(host, ids, caller);
    draft.held = held;
    draft.person_origin = person_origin;
    let reply = draft.carry_out(command)?;
    draft.admit_change(command)?;
    draft.admit_write(command)?;
    let effects = std::mem::take(&mut draft.effects);
    let mut changes = draft.finish()?;
    // What a command changed is recorded with the change, or not at all.
    if !changes.is_empty() {
        changes.extend(witnessed(host, caller, Request::Command(command), None));
    }
    Ok(Outcome {
        changes,
        reply,
        effects,
    })
}

/// What may keep someone from a command for a while.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Ceiling {
    /// Nothing that counts writes. It is done once for what it is about, and
    /// whoever may do it must be able to: take someone out or an invite back, or
    /// say what became of a delivery.
    None,
    /// What they did to manage the organization ([`MEMBER_MANAGING`]). Neither
    /// what they write nor busy agents keep them from that, and what everyone
    /// writes does only at twice [`ORGANIZATION_EVENTS`].
    Managing,
    /// What they said of themselves ([`MEMBER_MARKS`]).
    Marks,
    /// What they wrote themselves ([`MEMBER_WRITES`]), or their agents
    /// ([`MEMBER_AGENT_WRITES`]), and what everyone wrote at twice
    /// [`ORGANIZATION_EVENTS`]. It takes something of their own away: whoever
    /// writes as much as everyone may keeps nobody from that.
    Own,
    /// What they wrote themselves, and what everyone wrote together
    /// ([`ORGANIZATION_EVENTS`]).
    Everyones,
}

impl Ceiling {
    pub(super) fn of(command: &Command) -> Self {
        match command {
            Command::Seal { .. }
            | Command::Unfreeze { .. }
            | Command::CancelInvite { .. }
            | Command::AnswerJoin { .. }
            | Command::RevealJoin { .. }
            | Command::ConfirmMember { .. }
            | Command::RefuseJoin { .. }
            | Command::RemoveMember { .. }
            | Command::LeaveOrganization { .. }
            | Command::ExtendLog { .. }
            | Command::Settle { .. }
            | Command::Unsupported => Self::None,
            Command::Moderate { .. } | Command::SetLimit { .. } | Command::SetRetention { .. } => {
                Self::Managing
            }
            Command::MarkRead { .. }
            | Command::SetNotifications { .. }
            | Command::MutePerson { .. }
            | Command::FollowThread { .. }
            | Command::KeepDecision { .. }
            | Command::Quote { .. } => Self::Marks,
            Command::Leave { .. }
            | Command::UnseatAgent { .. }
            | Command::Delete { .. }
            | Command::RemoveDecision { .. } => Self::Own,
            Command::CreateChannel { .. }
            | Command::OpenDm { .. }
            | Command::Join { .. }
            | Command::AddMember { .. }
            | Command::Invite { .. }
            | Command::KeepSuperseded { .. }
            | Command::RegisterAgent { .. }
            | Command::SetManagers { .. }
            | Command::SeatAgent { .. }
            | Command::Post { .. }
            | Command::SetAsk { .. }
            | Command::Upload { .. }
            | Command::Edit { .. }
            | Command::React { .. } => Self::Everyones,
        }
    }
}

/// One transition in the making: what it has decided to write so far.
pub(super) struct Draft<'a> {
    pub(super) host: &'a Host<'a>,
    pub(super) ids: &'a mut dyn IdSource,
    pub(super) caller: &'a Caller,
    pub(super) context: &'a Context,
    /// What this transition has counted so far, read before the stored
    /// counts: one message can count twice against one limit.
    pub(super) counts: BTreeMap<CounterKey, Counter>,
    pub(super) changes: Vec<Change>,
    pub(super) effects: Vec<Effect>,
    /// Whether the backend that holds its agents' secrets sent it
    /// ([`decide_held`]).
    pub(super) held: bool,
    /// Verified connection origin for a person's message, decided by the
    /// backend from the connection itself ([`decide_from_person`]).
    pub(super) person_origin: Option<PersonOrigin>,
}

impl<'a> Draft<'a> {
    pub(super) fn new(host: &'a Host<'a>, ids: &'a mut dyn IdSource, caller: &'a Caller) -> Self {
        Self {
            host,
            ids,
            caller,
            context: &caller.context,
            counts: BTreeMap::new(),
            changes: Vec::new(),
            effects: Vec::new(),
            held: false,
            person_origin: None,
        }
    }

    /// Holds a change that can be done and undone for ever to only so many
    /// in a while for the person whose device or backend asked
    /// ([`MEMBER_CHANGES`]). Each is recorded in the audit when it
    /// happens, so without this one person writes there as much as they
    /// like. A command that changed nothing is not counted, and one that
    /// is over the limit changes nothing.
    fn admit_change(&mut self, command: &Command) -> Result<(), Refusal> {
        let managing = Ceiling::of(command) == Ceiling::Managing;
        if self.changes.is_empty()
            || managing
            || !self.host.counts_as_change(command)
            || self.for_own_agent(command)
        {
            return Ok(());
        }
        let gate = self.gate(&MEMBER_CHANGES, Some(&self.caller.principal), None);
        self.admitted(&gate, 1)?;
        self.count(&gate);
        Ok(())
    }

    /// Holds whoever writes to what one person may write in a while, and
    /// everyone together to what the organization's log may take (contract 11).
    /// As with [`Draft::admit_change`], what changed nothing is not counted, and
    /// what is over a limit changes nothing.
    fn admit_write(&mut self, command: &Command) -> Result<(), Refusal> {
        if self.changes.is_empty() || self.for_own_agent(command) {
            return Ok(());
        }
        let ceiling = Ceiling::of(command);
        let own = match ceiling {
            Ceiling::None => None,
            _ if self.caller.acting.is_some() => Some(&MEMBER_AGENT_WRITES),
            Ceiling::Managing => Some(&MEMBER_MANAGING),
            Ceiling::Marks => Some(&MEMBER_MARKS),
            Ceiling::Own | Ceiling::Everyones => Some(&MEMBER_WRITES),
        };
        if let Some(own) = own {
            let gate = self.gate(own, Some(&self.caller.principal), None);
            self.admitted(&gate, 1)?;
            self.count(&gate);
        }
        let entries = entries_of(self.host.policy, &self.changes);
        if entries > 0 {
            let gate = self.gate(&ORGANIZATION_EVENTS, None, None);
            match ceiling {
                Ceiling::None => {}
                Ceiling::Everyones => self.admitted(&gate, entries)?,
                Ceiling::Managing | Ceiling::Marks | Ceiling::Own => {
                    self.admitted(&gate.doubled(), entries)?;
                }
            }
            self.count_more(&gate, entries);
        }
        Ok(())
    }

    /// Whether the command makes the caller's own agent known in a personal
    /// workspace, or opens their direct conversation with it. Its backend
    /// does that as the agent first speaks to its person or is first
    /// written to, so it uses up nobody's budget: however many agents a
    /// team starts, neither the person nor the next agent is stopped by it
    /// (#2651). Done again, it changes nothing. A direct conversation opened
    /// with no place both share is always with one's own agent, or one's
    /// owner.
    fn for_own_agent(&self, command: &Command) -> bool {
        let personal = self
            .host
            .facts
            .organization(self.host.organization)
            .is_some_and(|found| found.kind == OrganizationKind::Personal);
        personal
            && matches!(
                command,
                Command::RegisterAgent { .. } | Command::OpenDm { via: None, .. }
            )
    }

    /// Everything to write: what was decided, each count once, and then a
    /// log entry for each change that people may see. There is room for it,
    /// or it is refused ([`Host::taken`]).
    pub(super) fn finish(mut self) -> Result<Vec<Change>, Refusal> {
        let counts = std::mem::take(&mut self.counts);
        self.changes.extend(
            counts
                .into_iter()
                .map(|(key, counter)| Change::Count { key, counter }),
        );
        let changes = with_log(self.host.policy, self.changes, self.context.now_ms);
        self.host.taken(changes)
    }

    fn carry_out(&mut self, command: &Command) -> Result<Reply, Refusal> {
        match command {
            // What a backend says about one of its agents is its person's
            // word, on that backend. It is not something an agent does, so
            // it is not taken from one.
            Command::RegisterAgent { agent, managers } => {
                self.as_backend()?.register_agent(agent, managers)
            }
            Command::SetManagers { agent, managers } => {
                self.as_backend()?.set_managers(agent, managers)
            }
            Command::Settle {
                delivery,
                settlement,
            } => self.as_backend()?.settle(delivery, *settlement),
            Command::Unsupported => Err(Refusal::Unsupported),

            // Everything else is done by an actor: the person, or the agent
            // their backend speaks for.
            Command::CreateChannel {
                name,
                visibility,
                client_id,
            } => self.create_channel(&self.actor()?, name, *visibility, client_id),
            Command::OpenDm { with, via } => self.open_dm(&self.actor()?, with, via.as_ref()),
            Command::Join { conversation } => self.join(&self.actor()?, conversation),
            Command::Leave { conversation } => self.leave(&self.actor()?, conversation),
            Command::AddMember {
                conversation,
                person,
            } => self.add_member(&self.actor()?, conversation, person),
            Command::Seal {
                certificate,
                device_certificate,
            } => self.seal(certificate, device_certificate),
            Command::Unfreeze { freeze } => self.unfreeze(&self.themselves()?, *freeze),
            Command::Invite { statement } => self.invite(&self.actor()?, statement),
            Command::CancelInvite { key } => self.cancel_invite(&self.actor()?, key),
            Command::AnswerJoin { principal, answer } => {
                self.answer_join(&self.actor()?, principal, answer)
            }
            Command::RevealJoin { random } => {
                self.themselves()?;
                self.reveal_join(random)
            }
            Command::ConfirmMember { certificate } => {
                self.confirm_member(&self.actor()?, certificate)
            }
            Command::RefuseJoin { principal } => self.refuse_join(&self.actor()?, principal),
            Command::RemoveMember { statement } => self.remove_member(&self.actor()?, statement),
            Command::LeaveOrganization { statement } => {
                self.leave_organization(&self.themselves()?, statement)
            }
            Command::ExtendLog {
                entry,
                device_certificate,
            } => self.extend_log(&self.themselves()?, entry, device_certificate.as_deref()),
            Command::KeepSuperseded { entry } => self.keep_superseded(&self.themselves()?, entry),
            Command::SeatAgent {
                conversation,
                agent,
                with_managers,
            } => self.seat_agent(&self.actor()?, conversation, agent, *with_managers),
            Command::UnseatAgent {
                conversation,
                agent,
            } => self.unseat_agent(&self.actor()?, conversation, agent),
            Command::Post {
                conversation,
                thread,
                body,
                mentions,
                attachments,
                client_id,
                ask,
                answers,
                replaces,
                signed,
            } => {
                let posting = Posting {
                    conversation,
                    thread: *thread,
                    body,
                    mentions,
                    attachments,
                    client_id,
                    ask: ask.as_deref(),
                    answers: answers.as_deref(),
                    replaces: *replaces,
                    signed: signed.as_ref(),
                };
                self.post(&self.host.asked(self.caller)?, &posting)
            }
            Command::Edit {
                conversation,
                seq,
                body,
                signed,
            } => {
                let asked = self.host.asked(self.caller)?;
                self.edit(&asked, conversation, *seq, body, signed.as_ref())
            }
            Command::Delete {
                conversation,
                seq,
                signed,
            } => self.delete(&self.actor()?, conversation, *seq, signed.as_ref()),
            Command::Moderate {
                conversation,
                seq,
                name,
            } => self.moderate(&self.actor()?, conversation, *seq, name),
            Command::SetAsk {
                conversation,
                seq,
                to,
            } => self.set_ask(&self.actor()?, conversation, *seq, *to),
            Command::Upload {
                conversation,
                name,
                received,
                client_id,
            } => self.upload(
                &self.host.asked(self.caller)?,
                conversation,
                name,
                received,
                client_id,
            ),
            Command::React {
                conversation,
                seq,
                emoji,
                on,
            } => self.react(
                &self.host.asked(self.caller)?,
                conversation,
                *seq,
                emoji,
                *on,
            ),
            Command::MarkRead { conversation, seq } => {
                self.mark_read(&self.actor()?, conversation, *seq)
            }
            // What alerts a person is theirs alone to say.
            Command::SetNotifications { conversation, to } => {
                self.set_notifications(&self.themselves()?, conversation.as_ref(), to.as_ref())
            }
            Command::MutePerson { person, on } => {
                self.mute_person(&self.themselves()?, person, *on)
            }
            Command::FollowThread {
                conversation,
                seq,
                on,
            } => self.follow_thread(&self.themselves()?, conversation, *seq, *on),
            Command::SetRetention { conversation, to } => {
                self.set_retention(&self.actor()?, conversation.as_ref(), to.as_ref())
            }
            Command::SetLimit { limit, place, to } => {
                self.set_limit(&self.actor()?, limit, place, to.as_ref())
            }
            // What the person decided is their word: an agent reads it, and
            // never keeps or takes one away.
            Command::KeepDecision { conversation, seq } => {
                self.keep_decision(&self.themselves()?, conversation, *seq)
            }
            Command::RemoveDecision { number } => {
                self.remove_decision(&self.themselves()?, *number)
            }
            Command::Quote { conversation, seq } => {
                self.create_quote(&self.actor()?, conversation, *seq)
            }
        }
    }

    /// Refuses what only a backend says when an agent is the one saying
    /// it: an agent neither registers agents, nor says who manages it, nor
    /// settles its own deliveries.
    fn as_backend(&mut self) -> Result<&mut Self, Refusal> {
        if self.caller.acting.is_some() {
            return Err(Refusal::BackendOnly);
        }
        Ok(self)
    }

    /// The caller as themselves. What a person says about themselves is
    /// not taken from an agent: it has no such thing of its own, and does
    /// not speak for its owner.
    fn themselves(&self) -> Result<Actor, Refusal> {
        if self.caller.acting.is_some() {
            return Err(Refusal::PersonOnly);
        }
        Ok(self.caller.person())
    }

    fn actor(&self) -> Result<Actor, Refusal> {
        Ok(self.host.asked(self.caller)?.actor)
    }

    pub(super) fn allow(
        &self,
        actor: &Actor,
        name: &'static str,
        on: &ResourceRef,
    ) -> Result<(), Refusal> {
        self.host
            .allow(actor, action::of(name), on, self.context)
            .map(|_| ())
    }

    pub(super) fn allows(&self, actor: &Actor, name: &'static str, on: &ResourceRef) -> bool {
        self.host.allows(actor, action::of(name), on, self.context)
    }

    /// Drafts a relation row, checked beside what is stored and what was
    /// drafted before it.
    pub(super) fn grant(
        &mut self,
        subject: Subject,
        role: RoleName,
        on: &ResourceRef,
    ) -> Result<(), Refusal> {
        let row = RelationRow {
            id: self.ids.relation(),
            subject,
            role,
            object: on.clone(),
            condition: Condition::default(),
        };
        let staged = Staged {
            facts: self.host.facts,
            changes: &self.changes,
            scope: self.host.scope(),
        };
        check_row(self.host.policy, &staged, &row).map_err(Refusal::Row)?;
        self.changes.push(Change::AddRelation(row));
        Ok(())
    }

    pub(super) fn grant_to(
        &mut self,
        principal: &PrincipalId,
        name: &'static str,
        on: &ResourceRef,
    ) -> Result<(), Refusal> {
        self.grant(
            Subject::Principal {
                id: principal.clone(),
            },
            role::of(name),
            on,
        )
    }

    /// Whether `principal` holds `name` on `on` by a row of its own that has
    /// not run out.
    pub(super) fn holds(
        &self,
        principal: &PrincipalId,
        name: &'static str,
        on: &ResourceRef,
    ) -> bool {
        let role = role::of(name);
        self.host
            .facts
            .own_rows(principal, on)
            .iter()
            .filter(|row| row.role == role)
            .any(|row| {
                let until = row.condition.expires_at_ms;
                until.is_none_or(|until| until > self.context.now_ms)
            })
    }

    /// Revokes the rows of `principal` on `on` that give one of `names`.
    pub(super) fn revoke(
        &mut self,
        principal: &PrincipalId,
        names: &[&'static str],
        on: &ResourceRef,
    ) {
        let roles: Vec<RoleName> = names.iter().map(|name| role::of(name)).collect();
        for row in self.host.facts.own_rows(principal, on) {
            if roles.contains(&row.role) {
                self.changes.push(Change::RevokeRelation(row));
            }
        }
    }

    pub(super) fn is_person(&self, principal: &PrincipalId) -> bool {
        self.host
            .facts
            .principal(principal)
            .is_some_and(|facts| facts.kind.is(PrincipalKind::PERSON))
    }

    pub(super) fn is_agent(&self, principal: &PrincipalId) -> bool {
        self.host
            .facts
            .principal(principal)
            .is_some_and(|facts| facts.kind.is(PrincipalKind::AGENT))
    }

    /// The conversation `id`, for a caller who may do `name` there. Leave
    /// is asked before the conversation is looked for: whoever may not is
    /// told so, whether it exists or not.
    pub(super) fn conversation_for(
        &self,
        actor: &Actor,
        name: &'static str,
        id: &ResourceId,
    ) -> Result<Conversation, Refusal> {
        self.allow(actor, name, &self.host.conversation_ref(id))?;
        self.conversation(id)
    }

    pub(super) fn conversation(&self, id: &ResourceId) -> Result<Conversation, Refusal> {
        self.host
            .facts
            .conversation(id)
            .ok_or(Refusal::UnknownConversation)
    }

    /// Records what an agent's backend says became of a delivery.
    fn settle(&mut self, delivery: &DeliveryId, settlement: Settlement) -> Result<Reply, Refusal> {
        let found = self
            .host
            .delivery_of(Some(&self.caller.principal), delivery)?;
        self.host.represents(self.caller, &found.principal)?;
        if settlement == Settlement::Unknown {
            return Err(Refusal::Unsupported);
        }
        // A delivery that waits may be held first, and what is held is
        // taken or dropped later. Nothing else follows: saying again what
        // was said, or anything after the end, changes nothing. But one that
        // the host withdrew may have been taken before: its message was
        // deleted while the word that it was taken was lost on the way. The
        // agent has it, and works for who sent it.
        let state = match (found.state, settlement) {
            (
                DeliveryState::Pending | DeliveryState::Held | DeliveryState::Cancelled,
                Settlement::Taken,
            ) => Some(DeliveryState::Taken),
            (DeliveryState::Pending | DeliveryState::Held, Settlement::Dropped) => {
                Some(DeliveryState::Dropped)
            }
            (DeliveryState::Pending, Settlement::Refused) => Some(DeliveryState::Refused),
            (DeliveryState::Pending, Settlement::Held) => Some(DeliveryState::Held),
            _ => None,
        };
        if let Some(state) = state {
            self.changes.push(Change::SettleDelivery {
                id: delivery.clone(),
                state,
            });
            if found.state == DeliveryState::Cancelled && state == DeliveryState::Taken {
                self.late_take(&found);
            }
        }
        Ok(Reply::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::OrgId;
    use crate::memory::{Ids, MemoryHost};
    use crate::policy::{Attested, Policy, RowError};
    use crate::principal::{OrganizationFacts, OrganizationKind, PrincipalFacts, Standing};
    use crate::resource::Scope;

    /// A transition drafts no row that could not be written. No command
    /// asks for such a row today, so the check is asked directly: a member
    /// row for an agent.
    #[test]
    fn a_row_that_could_not_be_written_is_not_drafted() {
        let policy = Policy::v1();
        let organization = OrgId::new("org-harbor").expect("valid");
        let facts = OrganizationFacts {
            kind: OrganizationKind::Team,
            person: None,
        };
        let mut store = MemoryHost::new(organization.clone(), facts);
        let owner = PrincipalId::new("prn-mina").expect("valid");
        let agent = PrincipalId::new("prn-lead").expect("valid");
        let principals = [
            (&owner, PrincipalKind::PERSON, None),
            (&agent, PrincipalKind::AGENT, Some(owner.clone())),
        ];
        for (id, kind, owned_by) in principals {
            let facts = PrincipalFacts {
                scope: Scope::Organization(organization.clone()),
                kind: PrincipalKind::known(kind),
                standing: Standing::Active,
                owner: owned_by,
                expires_at_ms: None,
            };
            store.policy_facts().add_principal(id.clone(), facts);
        }
        let host = Host {
            policy: &policy,
            facts: &store,
            organization: &organization,
            keys: &crate::memory::NoKeys,
            cursors: &crate::memory::PlainCursors,
            route: store.route(),
            features: crate::host::feature::EVERY,
        };
        let caller = Caller {
            principal: owner,
            device: None,
            home: None,
            acting: None,
            context: Context {
                now_ms: 1_000,
                attested: Attested::Present,
            },
        };
        let mut ids = Ids::default();
        let mut draft = Draft::new(&host, &mut ids, &caller);
        let channel = host.conversation_ref(&ResourceId::new("general").expect("valid"));

        let refused = draft.grant_to(&agent, role::CONVERSATION_MEMBER, &channel);
        assert_eq!(refused, Err(Refusal::Row(RowError::HolderKind)));
        assert!(draft.changes.is_empty());
        // A row that may be written is drafted.
        assert_eq!(draft.grant_to(&agent, role::AGENT_SEAT, &channel), Ok(()));
        assert_eq!(draft.changes.len(), 1);
    }
}
