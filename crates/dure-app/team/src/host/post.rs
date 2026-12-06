//! Posting, editing and removing messages, and who each one reaches.

use super::decide::Draft;
use super::{Change, Refusal, Reply};
use crate::conversation::{
    Conversation, ConversationKind, Delivery, DeliveryState, MAX_BODY_BYTES, MAX_MENTIONS, Message,
    Sender, check_text,
};
use crate::id::{ClientId, PrincipalId, PrincipalKind, ResourceId};
use crate::names::{action, role};
use crate::policy::Actor;
use crate::principal::PrincipalFacts;
use crate::resource::ResourceRef;

/// A message about to be posted.
pub(super) struct Posting<'a> {
    pub(super) conversation: &'a ResourceId,
    pub(super) thread: Option<u64>,
    pub(super) body: &'a str,
    pub(super) mentions: &'a [PrincipalId],
    pub(super) client_id: &'a ClientId,
}

/// The principals a message names, each once, and which of them are agents.
struct Mentions {
    all: Vec<PrincipalId>,
    agents: Vec<PrincipalId>,
}

impl Draft<'_> {
    pub(super) fn post(&mut self, actor: &Actor, posting: &Posting<'_>) -> Result<Reply, Refusal> {
        let found = self.conversation(posting.conversation)?;
        let place = self.host.conversation_ref(posting.conversation);
        let root = self.thread_root(posting)?;
        let posts = if root.is_some() {
            action::THREAD_REPLY
        } else {
            action::MESSAGE_POST
        };
        self.allow(actor, posts, &place)?;

        // Sending the same message twice posts it once.
        let sent = self
            .host
            .facts
            .message_by_client(&actor.principal, posting.client_id);
        if let Some(sent) = sent {
            return if &sent.conversation == posting.conversation {
                Ok(Reply::Posted { seq: sent.seq })
            } else {
                Err(Refusal::ClientIdReused)
            };
        }
        check_text(posting.body, MAX_BODY_BYTES).map_err(Refusal::InvalidBody)?;

        let mentions = self.mentions(actor, posting.mentions, &place)?;
        let reached = self.reached(actor, &found, &place, root.as_ref(), mentions.agents);
        let author = self
            .host
            .facts
            .principal(&actor.principal)
            .ok_or(Refusal::UnknownPrincipal)?;
        let sender = Sender {
            author: actor.principal.clone(),
            requester: requester(actor, &author)?,
            kind: author.kind,
        };
        let seq = found.last_seq + 1;
        let thread_root = root.map(|root| root.seq);
        self.changes.push(Change::AppendMessage(Message {
            id: self.ids.message(),
            conversation: posting.conversation.clone(),
            seq,
            thread_root,
            author: actor.principal.clone(),
            on_behalf_of: actor.on_behalf_of.clone(),
            body: posting.body.to_string(),
            mentions: mentions.all,
            client_id: posting.client_id.clone(),
            created_at_ms: self.context.now_ms,
            edited_at_ms: None,
            deleted_at_ms: None,
            replies: 0,
        }));
        for agent in reached {
            let (home, agent_ref) = self
                .host
                .facts
                .agent_home(&agent)
                .ok_or(Refusal::NotAnAgent)?;
            self.changes.push(Change::AddDelivery(Delivery {
                id: self.ids.delivery(),
                home,
                agent: agent_ref,
                principal: agent,
                conversation: posting.conversation.clone(),
                seq,
                thread: thread_root.unwrap_or(seq),
                sender: sender.clone(),
                body: posting.body.to_string(),
                state: DeliveryState::Pending,
                created_at_ms: self.context.now_ms,
            }));
        }
        Ok(Reply::Posted { seq })
    }

    /// The top-level message a reply belongs to. A reply to a reply belongs
    /// to the same one: threads are one level deep.
    fn thread_root(&self, posting: &Posting<'_>) -> Result<Option<Message>, Refusal> {
        let Some(seq) = posting.thread else {
            return Ok(None);
        };
        let message = |seq| {
            self.host
                .facts
                .message(posting.conversation, seq)
                .ok_or(Refusal::UnknownMessage)
        };
        let replied = message(seq)?;
        match replied.thread_root {
            None => Ok(Some(replied)),
            Some(root) => message(root).map(Some),
        }
    }

    /// Checks what a message names: each a person or an agent the author
    /// may mention here, and one that can read the conversation.
    fn mentions(
        &self,
        actor: &Actor,
        named: &[PrincipalId],
        place: &ResourceRef,
    ) -> Result<Mentions, Refusal> {
        let mut mentions = Mentions {
            all: Vec::new(),
            agents: Vec::new(),
        };
        for mention in named {
            if !mentions.all.contains(mention) {
                mentions.all.push(mention.clone());
            }
        }
        if mentions.all.len() > MAX_MENTIONS {
            return Err(Refusal::TooManyMentions);
        }
        for mention in &mentions.all {
            let target = self
                .host
                .facts
                .principal(mention)
                .ok_or(Refusal::UnknownPrincipal)?;
            let mentioning = if target.kind.is(PrincipalKind::PERSON) {
                action::MENTION_PERSON
            } else if target.kind.is(PrincipalKind::AGENT) {
                mentions.agents.push(mention.clone());
                action::MENTION_AGENT
            } else {
                return Err(Refusal::NotAddressable);
            };
            self.allow(actor, mentioning, place)?;
            if !self.allows(
                &Actor::of(mention.clone()),
                action::CONVERSATION_READ,
                place,
            ) {
                return Err(Refusal::MentionOutside);
            }
        }
        Ok(mentions)
    }

    /// The agents a message is delivered to: those it names, and those it
    /// reaches unnamed, by a reply in a thread an agent started and by
    /// anything said to an agent directly. Whoever may not mention agents
    /// here reaches none unnamed, and nothing an agent writes is delivered
    /// back to it.
    fn reached(
        &self,
        actor: &Actor,
        found: &Conversation,
        place: &ResourceRef,
        root: Option<&Message>,
        mut agents: Vec<PrincipalId>,
    ) -> Vec<PrincipalId> {
        if self.allows(actor, action::MENTION_AGENT, place) {
            let starter = root.map(|root| root.author.clone());
            let direct = if found.kind == ConversationKind::Dm {
                self.host
                    .facts
                    .holders(place, Some(&role::of(role::AGENT_SEAT)), None, 2)
            } else {
                Vec::new()
            };
            for unnamed in starter.into_iter().chain(direct) {
                if self.is_agent(&unnamed) && !agents.contains(&unnamed) {
                    agents.push(unnamed);
                }
            }
        }
        agents.retain(|agent| agent != &actor.principal);
        agents
    }

    fn is_agent(&self, principal: &PrincipalId) -> bool {
        self.host
            .facts
            .principal(principal)
            .is_some_and(|facts| facts.kind.is(PrincipalKind::AGENT))
    }

    /// A message that is still there to act on.
    fn message(&self, conversation: &ResourceId, seq: u64) -> Result<Message, Refusal> {
        self.host
            .facts
            .message(conversation, seq)
            .filter(|message| message.deleted_at_ms.is_none())
            .ok_or(Refusal::UnknownMessage)
    }

    pub(super) fn edit(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
        seq: u64,
        body: &str,
    ) -> Result<Reply, Refusal> {
        let message = self.message(conversation, seq)?;
        self.allow(
            actor,
            action::MESSAGE_EDIT_OWN,
            &self.host.message_ref(&message.id),
        )?;
        check_text(body, MAX_BODY_BYTES).map_err(Refusal::InvalidBody)?;
        self.changes.push(Change::EditMessage {
            conversation: conversation.clone(),
            seq,
            body: body.to_string(),
            edited_at_ms: self.context.now_ms,
        });
        Ok(Reply::Done)
    }

    /// Deletes a message: its author's own, or anyone's as a moderator.
    pub(super) fn remove(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
        seq: u64,
        removing: &'static str,
    ) -> Result<Reply, Refusal> {
        let message = self.message(conversation, seq)?;
        self.allow(actor, removing, &self.host.message_ref(&message.id))?;
        self.changes.push(Change::DeleteMessage {
            conversation: conversation.clone(),
            seq,
            deleted_at_ms: self.context.now_ms,
        });
        Ok(Reply::Done)
    }
}

/// The person a delivery goes back to: the author, or the person an
/// authoring agent was working for, or else that agent's owner.
fn requester(actor: &Actor, author: &PrincipalFacts) -> Result<PrincipalId, Refusal> {
    if !author.kind.is(PrincipalKind::AGENT) {
        return Ok(actor.principal.clone());
    }
    actor
        .on_behalf_of
        .clone()
        .or(author.owner.clone())
        .ok_or(Refusal::NotAddressable)
}
