//! The transition that answers a command.

use super::post::Posting;
use super::staged::Staged;
use super::{Caller, Change, Command, Host, IdSource, Outcome, Refusal, Reply, Settlement};
use crate::conversation::{Conversation, DeliveryState};
use crate::id::{DeliveryId, PrincipalId, ResourceId, RoleName};
use crate::names::{action, role};
use crate::policy::{Actor, Condition, Context, PolicyFacts, RelationRow, Subject, check_row};
use crate::resource::ResourceRef;

/// Decides one command: the changes to store and the reply, or why not.
pub fn decide(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    caller: &Caller,
    command: &Command,
) -> Result<Outcome, Refusal> {
    let mut draft = Draft {
        host,
        ids,
        context: &caller.context,
        rows: Vec::new(),
        changes: Vec::new(),
    };
    let reply = match command {
        // What a backend says became of a delivery is its person's word,
        // not something the agent does.
        Command::Settle {
            delivery,
            settlement,
        } => draft.settle(caller, delivery, *settlement)?,
        done_by_an_actor => {
            let actor = draft.actor(caller)?;
            draft.carry_out(&actor, done_by_an_actor)?
        }
    };
    Ok(Outcome {
        changes: draft.changes,
        reply,
    })
}

/// One transition in the making: what it has decided to write so far.
pub(super) struct Draft<'a> {
    pub(super) host: &'a Host<'a>,
    pub(super) ids: &'a mut dyn IdSource,
    pub(super) context: &'a Context,
    /// The relation rows drafted so far, read beside the stored ones.
    rows: Vec<RelationRow>,
    pub(super) changes: Vec<Change>,
}

impl Draft<'_> {
    /// Who the command is asked as: the caller, or the agent its backend
    /// speaks for.
    fn actor(&self, caller: &Caller) -> Result<Actor, Refusal> {
        let person = caller.person();
        let Some(acting) = &caller.acting else {
            return Ok(person);
        };
        self.allow(
            &person,
            action::AGENT_REPRESENT,
            &self.host.agent_ref(&acting.agent),
        )?;
        Ok(Actor {
            principal: acting.agent.clone(),
            device: None,
            on_behalf_of: acting.on_behalf_of.clone(),
            managers: acting.managers.clone(),
        })
    }

    fn carry_out(&mut self, actor: &Actor, command: &Command) -> Result<Reply, Refusal> {
        match command {
            Command::CreateChannel {
                id,
                name,
                visibility,
            } => self.create_channel(actor, id, name, *visibility),
            Command::OpenDm { id, with, via } => self.open_dm(actor, id, with, via),
            Command::Join { conversation } => self.join(actor, conversation),
            Command::Leave { conversation } => self.leave(actor, conversation),
            Command::RegisterAgent { home, agent } => self.register_agent(actor, home, agent),
            Command::SeatAgent {
                conversation,
                agent,
                managers,
                with_managers,
            } => self.seat_agent(actor, conversation, agent, managers, *with_managers),
            Command::UnseatAgent {
                conversation,
                agent,
            } => self.unseat_agent(actor, conversation, agent),
            Command::Post {
                conversation,
                thread,
                body,
                mentions,
                client_id,
            } => {
                let posting = Posting {
                    conversation,
                    thread: *thread,
                    body,
                    mentions,
                    client_id,
                };
                self.post(actor, &posting)
            }
            Command::Edit {
                conversation,
                seq,
                body,
            } => self.edit(actor, conversation, *seq, body),
            Command::Delete { conversation, seq } => {
                self.remove(actor, conversation, *seq, action::MESSAGE_DELETE_OWN)
            }
            Command::Moderate { conversation, seq } => {
                self.remove(actor, conversation, *seq, action::MESSAGE_MODERATE)
            }
            // A settlement is decided before an actor is resolved, so what
            // arrives here is a command this build does not know.
            Command::Settle { .. } | Command::Unsupported => Err(Refusal::Unsupported),
        }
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

    /// Drafts a relation row, checked beside the stored rows and the ones
    /// drafted before it.
    pub(super) fn grant(
        &mut self,
        subject: Subject,
        name: &'static str,
        on: &ResourceRef,
    ) -> Result<(), Refusal> {
        let row = RelationRow {
            id: self.ids.relation(),
            subject,
            role: role::of(name),
            object: on.clone(),
            condition: Condition::default(),
        };
        let staged = Staged {
            facts: self.host.facts,
            rows: &self.rows,
        };
        check_row(self.host.policy, &staged, &row).map_err(Refusal::Row)?;
        self.rows.push(row.clone());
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
            name,
            on,
        )
    }

    /// Whether `principal` holds `name` on `on` by a row of its own, stored
    /// or drafted so far.
    pub(super) fn holds(
        &self,
        principal: &PrincipalId,
        name: &'static str,
        on: &ResourceRef,
    ) -> bool {
        let role = role::of(name);
        let staged = Staged {
            facts: self.host.facts,
            rows: &self.rows,
        };
        staged
            .own_rows(principal, on)
            .iter()
            .any(|row| row.role == role)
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
                self.changes.push(Change::RevokeRelation(row.id));
            }
        }
    }

    pub(super) fn conversation(&self, id: &ResourceId) -> Result<Conversation, Refusal> {
        self.host
            .facts
            .conversation(id)
            .ok_or(Refusal::UnknownConversation)
    }

    pub(super) fn settle(
        &mut self,
        caller: &Caller,
        delivery: &DeliveryId,
        settlement: Settlement,
    ) -> Result<Reply, Refusal> {
        let found = self
            .host
            .facts
            .delivery(delivery)
            .ok_or(Refusal::UnknownDelivery)?;
        let person = caller.person();
        self.allow(
            &person,
            action::AGENT_REPRESENT,
            &self.host.agent_ref(&found.principal),
        )?;
        // Settled once. Saying it again changes nothing.
        if found.state == DeliveryState::Pending {
            let state = match settlement {
                Settlement::Taken => DeliveryState::Taken,
                Settlement::Refused => DeliveryState::Refused,
            };
            self.changes.push(Change::SettleDelivery {
                id: delivery.clone(),
                state,
            });
        }
        Ok(Reply::Done)
    }
}
