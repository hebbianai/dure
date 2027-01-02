//! Posting, editing and removing messages, and who each one reaches.

use super::admit::Reach;
use super::ask::Answered;
use super::asked::Asked;
use super::decide::Draft;
use super::signed::{SignedDelete, SignedEdit, SignedPost, follows};
use super::{Change, Host, Refusal, Reply};
use crate::admission::AGENT_POSTS;
use crate::ask::{Answers, Question};
use crate::conversation::{
    Conversation, Delivery, DeliveryState, DeliveryUpdate, MAX_MENTIONS, Message, Sender, SignedAs,
    check_body,
};
use crate::id::{AttachmentId, ClientId, PrincipalId, PrincipalKind, ResourceId};
use crate::identity::RootName;
use crate::names::action;
use crate::policy::Actor;
use crate::redact::redact;
use crate::resource::ResourceRef;

/// A message about to be posted.
pub(super) struct Posting<'a> {
    pub(super) conversation: &'a ResourceId,
    pub(super) thread: Option<u64>,
    pub(super) body: &'a str,
    pub(super) mentions: &'a [PrincipalId],
    pub(super) attachments: &'a [AttachmentId],
    pub(super) client_id: &'a ClientId,
    pub(super) ask: Option<&'a Question>,
    pub(super) answers: Option<&'a Answers>,
    pub(super) replaces: Option<u64>,
    pub(super) signed: Option<&'a SignedPost>,
}

/// The principals a message names, each once, and which of them are agents.
struct Mentions {
    all: Vec<PrincipalId>,
    agents: Vec<PrincipalId>,
}

impl Host<'_> {
    /// The top-level message whose thread a message belongs to: itself, or
    /// the one it replies to. A reply to a reply belongs to the same one:
    /// threads are one level deep.
    pub(super) fn thread_of(
        &self,
        conversation: &ResourceId,
        seq: u64,
    ) -> Result<Message, Refusal> {
        let message = |seq| {
            self.facts
                .message(conversation, seq)
                .ok_or(Refusal::UnknownMessage)
        };
        let named = message(seq)?;
        match named.thread_root {
            None => Ok(named),
            Some(root) => message(root),
        }
    }
}

impl Draft<'_> {
    pub(super) fn post(&mut self, asked: &Asked, posting: &Posting<'_>) -> Result<Reply, Refusal> {
        let actor = &asked.actor;
        let posts = if posting.thread.is_some() {
            action::THREAD_REPLY
        } else {
            action::MESSAGE_POST
        };
        let found = self.conversation_for(actor, posts, posting.conversation)?;
        let place = self.host.conversation_ref(posting.conversation);

        // Sending the same message twice posts it once, also when the one it
        // replied to was swept away since.
        let sent = self
            .host
            .facts
            .message_by_client(&actor.principal, posting.client_id);
        if let Some(sent) = sent {
            return if &sent.conversation == posting.conversation {
                Ok(Reply::Posted {
                    seq: sent.seq,
                    not_delivered: sent.not_delivered,
                })
            } else {
                Err(Refusal::ClientIdReused)
            };
        }
        let root = self.thread_root(posting)?;
        let files = self.attached(actor, posting, &place)?;
        let seq = found.last_seq + 1;
        let replaces = self.replaces(actor, &found, posting, &files)?;
        let ask = self.asks(actor, &found, posting)?;
        let Answered {
            answers,
            words,
            settles,
        } = self.answered(actor, &found, posting, seq)?;
        let body = match words {
            Some(words) => words,
            None => self.wording(actor, posting.body, !files.is_empty())?,
        };

        let mentions = self.mentions(actor, posting.mentions, &found, &place)?;
        let signed = self.brought(&actor.principal, posting.signed)?;
        let sender = self.sender(asked)?;
        self.admit_own(&AGENT_POSTS, &sender, posting.conversation)?;
        let reached = self.reached(actor, &found, &place, root.as_ref(), mentions.agents);
        // The message is posted whatever becomes of its deliveries: it
        // says itself which agents it did not reach.
        let Reach {
            delivered,
            not_delivered,
        } = self.admit_reach(&sender, reached, posting.conversation);
        let thread_root = root.as_ref().map(|root| root.seq);
        let message = Message {
            id: self.ids.message(),
            conversation: posting.conversation.clone(),
            seq,
            thread_root,
            author: actor.principal.clone(),
            on_behalf_of: actor.on_behalf_of.clone(),
            body: body.clone(),
            mentions: mentions.all,
            client_id: posting.client_id.clone(),
            created_at_ms: self.context.now_ms,
            edited_at_ms: None,
            deleted_at_ms: None,
            replies: 0,
            not_delivered: not_delivered.clone(),
            reactions: Vec::new(),
            attachments: files,
            ask,
            answers,
            replaces,
            choices: Vec::new(),
            replaced_by: None,
            device: signed.as_ref().and(self.caller.device.clone()),
            sent_at_ms: signed.as_ref().and(posting.signed).map(|it| it.sent_at_ms),
            signed,
        };
        if message.signed.is_some() {
            self.check_signed::<SignedPost>(&found, &message)?;
        }
        let append = Change::AppendMessage(Box::new(message.clone()));
        self.changes.push(append);
        if self.is_person(&actor.principal)
            && self.caller.acting.is_none()
            && !super::ask::is_forwarded_question(posting.client_id)
            && let Some(origin) = self.person_origin.filter(|origin| origin.is_verified())
        {
            self.changes.push(Change::SetMessageOrigin {
                conversation: posting.conversation.clone(),
                seq,
                origin: Some(origin),
            });
        }
        self.changes.extend(settles);
        if let Some(replaced) = replaces {
            self.changes.push(Change::SetReplacedBy {
                conversation: posting.conversation.clone(),
                seq: replaced.seq,
                by: Some(seq),
            });
        }
        for agent in delivered {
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
                body: body.clone(),
                update: None,
                state: DeliveryState::Pending,
                created_at_ms: self.context.now_ms,
            }));
        }
        if let Some(root) = &root {
            self.follow_reply(&sender, root);
        }
        self.alert(&sender, &found, root.as_ref(), &message);
        self.keep_read(&actor.principal, &found, seq);
        Ok(Reply::Posted { seq, not_delivered })
    }

    /// The text as it is kept, once it is one a message may have. A
    /// person's own words are theirs and are not rewritten. From anything
    /// else, what looks like a secret is taken out: an agent's backend does
    /// that before the text leaves it, and the host does it again.
    ///
    /// A text is measured as it came before anything reads through it, so
    /// one that is too long costs nothing more to refuse. It is measured
    /// again as it is kept: taking a secret out can make a text longer.
    fn wording(&self, actor: &Actor, text: &str, has_files: bool) -> Result<String, Refusal> {
        let acceptable = |text: &str| {
            check_body(text, has_files).map_err(|why| Refusal::InvalidBody(why.into()))
        };
        acceptable(text)?;
        if self.is_person(&actor.principal) {
            return Ok(text.to_string());
        }
        let kept = redact(text).text;
        acceptable(&kept)?;
        Ok(kept)
    }

    /// Whether a short text of an agent's holds what looks like a secret.
    /// A message's text is rewritten ([`Draft::wording`]). A reaction or a
    /// file's name is one token with no rest to keep, and is refused.
    pub(super) fn holds_secret(&self, actor: &Actor, text: &str) -> bool {
        !self.is_person(&actor.principal) && !redact(text).found.is_empty()
    }

    /// Who the message comes from: a person as themselves, an agent for the
    /// request its turn was started by.
    pub(super) fn sender(&self, asked: &Asked) -> Result<Sender, Refusal> {
        let id = asked.actor.principal.clone();
        let author = self
            .host
            .facts
            .principal(&id)
            .ok_or(Refusal::UnknownPrincipal)?;
        if !author.kind.is(PrincipalKind::AGENT) {
            return Ok(Sender::person(id, author.kind));
        }
        let owner = author.owner.ok_or(Refusal::NotAddressable)?;
        Sender::agent(id, author.kind, owner, asked.started_by.as_ref()).ok_or(Refusal::TooManyHops)
    }

    /// The top-level message a reply belongs to.
    fn thread_root(&self, posting: &Posting<'_>) -> Result<Option<Message>, Refusal> {
        posting
            .thread
            .map(|seq| self.host.thread_of(posting.conversation, seq))
            .transpose()
    }

    /// Checks what a message names: each a person or an agent the author
    /// may mention here, and one that can read the conversation. A direct
    /// conversation names only its two parties: an agent seated there
    /// because it manages one of them is not reached through it.
    fn mentions(
        &self,
        actor: &Actor,
        named: &[PrincipalId],
        found: &Conversation,
        place: &ResourceRef,
    ) -> Result<Mentions, Refusal> {
        let mut mentions = Mentions {
            all: Vec::new(),
            agents: Vec::new(),
        };
        for mention in named {
            if mentions.all.contains(mention) {
                continue;
            }
            // Measured as it grows, so a list of any length costs no more
            // to refuse than one that is one too long.
            if mentions.all.len() == MAX_MENTIONS {
                return Err(Refusal::TooManyMentions);
            }
            mentions.all.push(mention.clone());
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
            if found
                .parties
                .as_ref()
                .is_some_and(|parties| !parties.contains(mention))
            {
                return Err(Refusal::MentionOutside);
            }
            let now_ms = self.context.now_ms;
            if !self
                .host
                .may(mention, action::CONVERSATION_READ, place, now_ms)
            {
                return Err(Refusal::MentionOutside);
            }
        }
        Ok(mentions)
    }

    /// The agents a message is delivered to: those it names, and those a
    /// person reaches unnamed, by a reply in a thread an agent started and
    /// by anything said in a direct conversation an agent is a party of. An
    /// agent reaches another only by its name (#2651): what agents answer
    /// each other unnamed wakes nobody. Whoever may not mention agents here
    /// reaches none unnamed, and nothing an agent writes is delivered back
    /// to it.
    fn reached(
        &self,
        actor: &Actor,
        found: &Conversation,
        place: &ResourceRef,
        root: Option<&Message>,
        mut agents: Vec<PrincipalId>,
    ) -> Vec<PrincipalId> {
        if !self.is_agent(&actor.principal) && self.allows(actor, action::MENTION_AGENT, place) {
            let starter = root.map(|root| root.author.clone());
            // A direct conversation reaches its own two parties, and nobody
            // else who came to hold a row there.
            let direct = found.parties.iter().flatten().cloned();
            for unnamed in starter.into_iter().chain(direct) {
                if self.is_agent(&unnamed) && !agents.contains(&unnamed) {
                    agents.push(unnamed);
                }
            }
        }
        agents.retain(|agent| agent != &actor.principal);
        agents
    }

    /// A message and where it stands, for a caller who may read there, also
    /// one that was deleted. Asked before the message is looked for: whoever
    /// may not read there does not learn which messages exist, or which are
    /// gone.
    pub(super) fn readable(
        &self,
        actor: &Actor,
        conversation: &ResourceId,
        seq: u64,
    ) -> Result<(Conversation, Message), Refusal> {
        let found = self.conversation_for(actor, action::CONVERSATION_READ, conversation)?;
        let message = self.host.facts.message(conversation, seq);
        Ok((found, message.ok_or(Refusal::UnknownMessage)?))
    }

    /// A message that is still there to act on.
    pub(super) fn message(&self, conversation: &ResourceId, seq: u64) -> Result<Message, Refusal> {
        self.host
            .facts
            .message(conversation, seq)
            .filter(|message| message.deleted_at_ms.is_none())
            .ok_or(Refusal::UnknownMessage)
    }

    pub(super) fn edit(
        &mut self,
        asked: &Asked,
        conversation: &ResourceId,
        seq: u64,
        body: &str,
        signed: Option<&SignedEdit>,
    ) -> Result<Reply, Refusal> {
        let actor = &asked.actor;
        let (found, mut message) = self.readable(actor, conversation, seq)?;
        if message.deleted_at_ms.is_some() {
            return Err(Refusal::UnknownMessage);
        }
        self.allow(
            actor,
            action::MESSAGE_EDIT_OWN,
            &self.host.message_ref(&message.id),
        )?;
        // A card shows what was asked and what was chosen: whoever changes
        // their mind writes another message.
        if message.ask.is_some() {
            return Err(Refusal::InvalidAsk("not_edited".into()));
        }
        if message
            .answers
            .as_ref()
            .is_some_and(|it| it.value.is_some())
        {
            return Err(Refusal::InvalidAnswer("not_edited".into()));
        }
        let signed = self.brought(&actor.principal, signed)?;
        if let Some(next) = &signed {
            // The same edit sent again is done.
            if message.signed == signed && message.body == body {
                return Ok(Reply::Done);
            }
            follows(&message, next)?;
        }
        let changed = !message.body.split_whitespace().eq(body.split_whitespace());
        let body = self.wording(actor, body, !message.attachments.is_empty())?;
        if signed.is_some() {
            message.body.clone_from(&body);
            message.signed.clone_from(&signed);
            self.check_signed::<SignedEdit>(&found, &message)?;
        }
        // What an agent writes into a conversation counts against its rate
        // there, a changed message as a new one: everyone watching is told
        // of both.
        let sender = self.sender(asked)?;
        self.admit_own(&AGENT_POSTS, &sender, conversation)?;
        if changed && actor.principal == message.author && self.is_person(&message.author) {
            self.revise_deliveries(&message, found.last_seq, Some(&body));
        }
        self.changes.push(Change::EditMessage {
            conversation: conversation.clone(),
            seq,
            body,
            edited_at_ms: self.context.now_ms,
            signed,
        });
        if self.is_person(&actor.principal) {
            // An edit can only preserve (never create) verified origin: both
            // the original message and this edit must come from a verified
            // person connection, so an unverified message with forged reply
            // links can never be promoted by a later edit (#5695).
            let had_verified = self
                .host
                .facts
                .message_origin(conversation, seq)
                .is_some_and(crate::conversation::PersonOrigin::is_verified);
            let origin = if had_verified
                && self.caller.acting.is_none()
                && !super::ask::is_forwarded_question(&message.client_id)
            {
                self.person_origin.filter(|origin| origin.is_verified())
            } else {
                None
            };
            self.changes.push(Change::SetMessageOrigin {
                conversation: conversation.clone(),
                seq,
                origin,
            });
        }
        Ok(Reply::Done)
    }

    /// Deletes a message of the actor's own, with their signature on it.
    pub(super) fn delete(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
        seq: u64,
        signed: Option<&SignedDelete>,
    ) -> Result<Reply, Refusal> {
        let (found, mut message) = self.readable(actor, conversation, seq)?;
        let own = self.host.message_ref(&message.id);
        self.allow(actor, action::MESSAGE_DELETE_OWN, &own)?;
        let signed = self.brought(&actor.principal, signed)?;
        // A deletion is a message's last version, and sent again it is done.
        if message.deleted_at_ms.is_some() {
            return match &signed {
                Some(_) if message.signed == signed => Ok(Reply::Done),
                _ => Err(Refusal::UnknownMessage),
            };
        }
        if let Some(next) = &signed {
            follows(&message, next)?;
            message.empty(self.context.now_ms, signed.clone());
            self.check_signed::<SignedDelete>(&found, &message)?;
        }
        self.take_away(&message, signed);
        if actor.principal == message.author && self.is_person(&message.author) {
            self.revise_deliveries(&message, found.last_seq, None);
        }
        Ok(Reply::Done)
    }

    /// Only the verified author's command gets here. Never infer recipients
    /// from the current channel seats or from names in the replacement text.
    fn revise_deliveries(&mut self, message: &Message, after: u64, body: Option<&str>) {
        for mut delivery in self
            .host
            .facts
            .message_deliveries(&message.conversation, message.seq)
        {
            if delivery.sender.author != message.author {
                continue;
            }
            let previous = match delivery.state {
                DeliveryState::Taken => Some(delivery.id.clone()),
                DeliveryState::Pending | DeliveryState::Held => {
                    self.cancel(&delivery);
                    delivery.update.and_then(|update| update.previous)
                }
                _ => continue,
            };
            delivery.update = Some(DeliveryUpdate {
                previous,
                after,
                retracted: body.is_none(),
                read: false,
            });
            delivery.body = body.unwrap_or_default().to_owned();
            if delivery.retracted()
                && delivery
                    .update
                    .as_ref()
                    .is_some_and(|u| u.previous.is_none())
            {
                // Remember the author's verified withdrawal in case the home
                // took this delivery before hearing of the cancellation.
                delivery.state = DeliveryState::Cancelled;
                self.changes.push(Change::ReviseDelivery(delivery));
            } else {
                self.replace_delivery(delivery);
            }
        }
    }

    fn cancel(&mut self, delivery: &Delivery) {
        self.changes.push(Change::SettleDelivery {
            id: delivery.id.clone(),
            state: DeliveryState::Cancelled,
        });
    }

    // Never let a settlement for the old words close the new delivery.
    fn replace_delivery(&mut self, mut delivery: Delivery) {
        delivery.id = self.ids.delivery();
        delivery.state = DeliveryState::Pending;
        delivery.created_at_ms = self.context.now_ms;
        self.changes.push(Change::AddDelivery(delivery));
    }

    /// An acknowledgement crossed an edit or deletion. Only an update
    /// recorded by the author above can become a correction or retraction.
    pub(super) fn late_take(&mut self, old: &Delivery) {
        let Some(mut latest) = self
            .host
            .facts
            .message_deliveries(&old.conversation, old.seq)
            .into_iter()
            .find(|d| d.principal == old.principal && d.sender.author == old.sender.author)
        else {
            return;
        };
        if !latest.valid_update() {
            return;
        }
        let Some(update) = &mut latest.update else {
            return;
        };
        if update.previous.is_some() {
            return;
        }
        update.previous = Some(old.id.clone());
        match latest.state {
            DeliveryState::Cancelled if latest.retracted() => {}
            DeliveryState::Held | DeliveryState::Pending => {
                let Some(message) = self
                    .host
                    .facts
                    .message(&old.conversation, old.seq)
                    .filter(|m| m.deleted_at_ms.is_none())
                else {
                    return;
                };
                self.cancel(&latest);
                latest.body = message.body;
            }
            _ => return,
        }
        self.replace_delivery(latest);
    }

    /// Removes someone's message, as a moderator. What its author signed goes
    /// with it. It is the message the moderator was shown, or none: another at
    /// that number is no message of this request's.
    pub(super) fn moderate(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
        seq: u64,
        name: &RootName,
    ) -> Result<Reply, Refusal> {
        let (_, message) = self.readable(actor, conversation, seq)?;
        if message.deleted_at_ms.is_some() {
            return Err(Refusal::UnknownMessage);
        }
        let theirs = self.host.message_ref(&message.id);
        self.allow(actor, action::MESSAGE_MODERATE, &theirs)?;
        if &RootName::of(&message) != name {
            return Err(Refusal::UnknownMessage);
        }
        self.take_away(&message, None);
        Ok(Reply::Done)
    }

    fn take_away(&mut self, message: &Message, signed: Option<SignedAs>) {
        self.changes.push(Change::DeleteMessage {
            conversation: message.conversation.clone(),
            seq: message.seq,
            deleted_at_ms: self.context.now_ms,
            signed,
        });
        self.uncover(&message.conversation, message);
    }
}
