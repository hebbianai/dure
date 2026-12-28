//! A completed turn answers its person's stretch once. The guard and the
//! post share the store's transaction with ordinary agent messages.

use std::collections::BTreeSet;

use dure_team::ask::Question;
use dure_team::conversation::{Message, Range, dm_parties};
use dure_team::home::outgoing;
use dure_team::host::{Among, Change, Command, HostFacts, Reply, Served, serve_command};
use dure_team::id::{
    AgentRef, AttachmentId, ClientId, DeliveryId, HomeId, PrincipalId, ResourceId,
};

use super::{Decided, Opened, PersonalError, Who};

/// Only a notice issued by personal_direct after the next turn started
/// may be ignored. Other posts retain the usual conversation cutoff.
fn covers(message: &Message, next_start: Option<i64>) -> bool {
    let notice = message
        .client_id
        .as_str()
        .strip_prefix("n-")
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
    !notice || next_start.is_none_or(|at| message.created_at_ms <= at)
}

/// An automatic reply answers only through the last input its turn took
/// in. An ordinary agent post answers the messages preceding the post.
pub(crate) fn answered_through(message: &Message) -> u64 {
    automatic_reply_to(&message.client_id)
        .unwrap_or_else(|| message.seq.saturating_sub(1))
        .min(message.seq.saturating_sub(1))
}

pub(super) fn automatic_reply_to(client: &ClientId) -> Option<u64> {
    client
        .as_str()
        .strip_prefix("reply-")
        .and_then(|id| id.split_once('-'))
        .filter(|(digest, _)| {
            digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        .and_then(|(_, seq)| seq.parse::<u64>().ok())
}

pub(crate) struct ReplyStatus {
    pub agent: AgentRef,
    pub answered: u64,
    /// The agent's newest post, an answer or not. 0 when it wrote none.
    pub posted: u64,
    pub read: u64,
    // Keep each post together with the last input its turn actually covered.
    cutoffs: Vec<(u64, u64)>,
}

impl ReplyStatus {
    pub(crate) fn answers(
        &self,
        seq: u64,
        current: Option<&dure_team::conversation::Delivery>,
    ) -> bool {
        let Some(delivery) = current.filter(|d| d.update.is_some()) else {
            return seq <= self.answered;
        };
        delivery.state == dure_team::conversation::DeliveryState::Taken
            && delivery.update.as_ref().is_some_and(|update| {
                self.cutoffs
                    .iter()
                    .any(|&(posted, through)| posted > update.after && through >= seq)
            })
    }
}

impl Opened {
    #[cfg(test)]
    pub(crate) fn with_reply_time(mut self, now_ms: i64) -> Self {
        self.clock = std::sync::Arc::new(move || now_ms);
        self
    }

    /// A personal direct conversation's agent and its latest answer cutoff.
    pub(crate) async fn reply_status(
        &self,
        conversation: ResourceId,
    ) -> Result<Option<ReplyStatus>, PersonalError> {
        let person = self.person.clone();
        let place = conversation.clone();
        let agent = self
            .look(move |facts| {
                let parties = facts.conversation(&place)?.parties?;
                if !parties.contains(&person) {
                    return None;
                }
                let principal = parties.into_iter().find(|party| *party != person)?;
                let (_, agent) = facts.agent_home(&principal)?;
                let read = facts.last_read(&principal, &place);
                Some((principal, agent, read))
            })
            .await?;
        let Some((principal, agent, read)) = agent else {
            return Ok(None);
        };
        let last = self
            .store
            .last_message_by(conversation.clone(), principal.clone())
            .await
            .map_err(PersonalError::Store)?;
        let mut answered = last.as_ref().map_or(0, answered_through);
        let posted = last.as_ref().map_or(0, |message| message.seq);
        let mut cutoffs = vec![(posted, answered)];
        // An older answer appended after a notice must not move the
        // conversation's high water mark backwards.
        if let Some(last) = last
            && answered + 1 < last.seq
        {
            let earlier = self
                .look(move |facts| {
                    facts
                        .messages(&conversation, Among::All, Range::Before(last.seq), 200)
                        .iter()
                        .rev()
                        .take_while(|m| m.seq > answered)
                        .filter(|m| m.author == principal)
                        .map(|m| (m.seq, answered_through(m)))
                        .collect::<Vec<_>>()
                })
                .await?;
            answered = earlier
                .iter()
                .map(|&(_, through)| through)
                .fold(answered, u64::max);
            cutoffs.extend(earlier);
        }
        Ok(Some(ReplyStatus {
            agent,
            read,
            answered,
            posted,
            cutoffs,
        }))
    }

    /// A turn can end after an overnight wait for login or quota.
    /// Bound the age of its answer, leaving the input eligible.
    pub(crate) fn reply_cutoff(&self) -> i64 {
        (self.clock)().saturating_sub(6 * 60 * 60 * 1000)
    }

    /// A bounded recovery read, including inputs behind a later notice.
    /// Discovery looks behind recent notices. Both this read and the
    /// transaction check the next turn's start before posting.
    pub(crate) async fn reply_window(
        &self,
        home: HomeId,
        agent: AgentRef,
        next_start: Option<i64>,
    ) -> Result<Vec<Message>, PersonalError> {
        let person = self.person.clone();
        self.look(move |facts| {
            let Some(principal) = facts.agent_principal(&home, &agent) else {
                return Vec::new();
            };
            let Some(conversation) = facts.dm_between(&dm_parties(&person, &principal)) else {
                return Vec::new();
            };
            let page = facts.messages(&conversation, Among::All, Range::Latest, 200);
            let answered = page
                .iter()
                .filter(|m| m.author == principal && covers(m, next_start))
                .map(answered_through)
                .max()
                .unwrap_or(0);
            let mut waiting = Vec::new();
            for m in &page {
                if m.author != person {
                    continue;
                }
                if m.deleted_at_ms.is_some() {
                    // Include a pending acknowledgement in the same recovery
                    // window. A retraction never solicits a reply or a nudge.
                    if facts
                        .message_deliveries(&conversation, m.seq)
                        .iter()
                        .any(|d| {
                            d.principal == principal
                                && d.state == dure_team::conversation::DeliveryState::Taken
                                && d.update.as_ref().is_some_and(|u| u.retracted && !u.read)
                        })
                    {
                        waiting.push(m.clone());
                    }
                    continue;
                }
                if m.seq > answered
                    || (m.edited_at_ms.is_some()
                        && facts
                            .message_deliveries(&conversation, m.seq)
                            .iter()
                            .any(|delivery| {
                                delivery.principal == principal
                                    && delivery.update.as_ref().is_some_and(|update| {
                                        !page.iter().any(|reply| {
                                            reply.author == principal
                                                && reply.seq > update.after
                                                && covers(reply, next_start)
                                                && answered_through(reply) >= m.seq
                                        })
                                    })
                            }))
                {
                    waiting.push(m.clone());
                }
            }
            waiting
        })
        .await
    }

    /// Recent personal inputs for correlating exact provider input IDs with
    /// kept delivery IDs. The caller never treats an unbounded history as
    /// read merely because it was delivered.
    pub(crate) async fn reply_candidates(
        &self,
        home: HomeId,
        agent: AgentRef,
    ) -> Result<Vec<dure_team::conversation::Message>, PersonalError> {
        let mut waiting = self.reply_window(home, agent, None).await?;
        waiting.retain(|m| m.deleted_at_ms.is_none());
        Ok(waiting)
    }

    /// Whether the person's message `seq` is still there: they have not
    /// deleted it.
    pub(crate) async fn input_stands(
        &self,
        conversation: ResourceId,
        seq: u64,
    ) -> Result<bool, PersonalError> {
        let person = self.person.clone();
        self.look(move |facts| {
            facts
                .message(&conversation, seq)
                .is_some_and(|m| m.author == person && m.deleted_at_ms.is_none())
        })
        .await
    }

    /// The numbers of the person's messages after `answered` in one page:
    /// those that stand, then those they deleted. A list reads both, since
    /// a deleted one can still be on its way to the agent. A reply reads
    /// [`Self::reply_window`], to which a deleted message is nothing.
    pub(crate) async fn inputs_and_deleted(
        &self,
        conversation: ResourceId,
        answered: u64,
        range: Range,
        limit: usize,
    ) -> Result<(Vec<u64>, Vec<u64>), PersonalError> {
        let person = self.person.clone();
        self.look(move |facts| {
            let (mut standing, mut deleted) = (Vec::new(), Vec::new());
            for message in facts.messages(&conversation, Among::All, range, limit) {
                if message.author != person || message.seq <= answered {
                    continue;
                }
                match message.deleted_at_ms {
                    None => standing.push(message.seq),
                    Some(_) => deleted.push(message.seq),
                }
            }
            (standing, deleted)
        })
        .await
    }

    /// Whether the agent itself wrote to the person between two times, both
    /// included. An automatic reply is Dure's, not its own word. A page that
    /// may leave some of its messages out says it did.
    pub(crate) async fn agent_wrote_between(
        &self,
        home: HomeId,
        agent: AgentRef,
        from_ms: i64,
        until_ms: i64,
    ) -> Result<bool, PersonalError> {
        const PAGE: usize = 200;
        let person = self.person.clone();
        self.look(move |facts| {
            let Some(principal) = facts.agent_principal(&home, &agent) else {
                return false;
            };
            let Some(conversation) = facts.dm_between(&dm_parties(&person, &principal)) else {
                return false;
            };
            let page = facts.messages(&conversation, Among::All, Range::Latest, PAGE);
            let partial = page.len() >= PAGE
                && page
                    .first()
                    .is_some_and(|oldest| oldest.created_at_ms > from_ms);
            partial
                || page.iter().any(|message| {
                    message.author == principal
                        && (from_ms..=until_ms).contains(&message.created_at_ms)
                        && automatic_reply_to(&message.client_id).is_none()
                })
        })
        .await
    }

    /// Explicit MarkRead covers a whole page. A recovered turn can only
    /// vouch for the versions its inputs identify, even below its cursor.
    pub(crate) async fn read_turn(
        &self,
        home: &HomeId,
        agent: AgentRef,
        conversation: ResourceId,
        seq: u64,
        inputs: BTreeSet<DeliveryId>,
    ) -> Result<Decided<Reply>, PersonalError> {
        self.serve_as(
            home,
            &Who::Agent(agent),
            move |host, caller, ids| {
                let mut served =
                    serve_command(host, ids, caller, &Command::MarkRead { conversation, seq });
                served.changes.retain(|change| match change {
                    Change::ReviseDelivery(delivery) => inputs.contains(&delivery.id),
                    _ => true,
                });
                served
            },
            Vec::new(),
        )
        .await
    }

    /// Whether [`Self::answer_turn`] would keep an answer now: read before
    /// its files are, so that one already answered reads none again.
    pub(crate) async fn turn_waits(&self, turn: EndedTurn) -> Result<bool, PersonalError> {
        let person = self.person.clone();
        self.look(move |facts| turn.waits(facts, &person)).await
    }

    /// Keeps the answer only while the received message is unanswered by any
    /// agent post covering through `received_seq`. Re-reading a completed
    /// turn, including after a restart, changes nothing and raises no second
    /// alert.
    pub(crate) async fn answer_turn(
        &self,
        turn: EndedTurn,
        said: TurnSaid,
    ) -> Result<Decided<Option<u64>>, PersonalError> {
        let post = Command::Post {
            conversation: turn.conversation.clone(),
            thread: None,
            body: said.text,
            mentions: Vec::new(),
            attachments: said.attachments,
            client_id: turn.client_id.clone(),
            ask: said.ask.map(Box::new),
            answers: None,
            replaces: None,
            signed: None,
        };
        let post = match outgoing(&post) {
            Ok(post) => post,
            Err(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
        };
        let person = self.person.clone();
        let home = turn.home.clone();
        let who = Who::Agent(turn.agent.clone());
        self.serve_as(
            &home,
            &who,
            move |host, caller, ids| {
                if !turn.waits(host.facts, &person) {
                    return Served {
                        answer: Ok(None),
                        changes: Vec::new(),
                        effects: Vec::new(),
                    };
                }
                let mut served = serve_command(host, ids, caller, &post);
                if let Ok(Reply::Posted { seq, .. }) = &served.answer {
                    turn.exclude_unseen_edits(host.facts, &person, *seq, &mut served.changes);
                }
                Served {
                    answer: served.answer.map(|reply| match reply {
                        Reply::Posted { seq, .. } => Some(seq),
                        _ => None,
                    }),
                    changes: served.changes,
                    effects: served.effects,
                }
            },
            Vec::new(),
        )
        .await
    }
}

/// What a completed turn answers its person with.
#[derive(Clone, Default)]
pub(crate) struct TurnSaid {
    pub(crate) text: String,
    pub(crate) ask: Option<Question>,
    /// The files it carries, uploaded already.
    pub(crate) attachments: Vec<AttachmentId>,
}

/// A completed turn, and the person's message it took in last.
#[derive(Clone)]
pub(crate) struct EndedTurn {
    pub(crate) home: HomeId,
    pub(crate) agent: AgentRef,
    pub(crate) conversation: ResourceId,
    pub(crate) received_seq: u64,
    pub(crate) delivery: Option<DeliveryId>,
    pub(crate) inputs: BTreeSet<DeliveryId>,
    /// The ID its answer is kept under, the same whenever it is read.
    pub(crate) client_id: ClientId,
    pub(crate) next_start: Option<i64>,
}

impl EndedTurn {
    /// An answer through a newer sequence does not cover an older edit
    /// absent from this turn. Move that revision's cutoff past this post
    /// atomically, so every reader (including after restart) agrees.
    fn exclude_unseen_edits(
        &self,
        facts: &dyn HostFacts,
        person: &PrincipalId,
        posted: u64,
        changes: &mut Vec<Change>,
    ) {
        let Some(principal) = facts.agent_principal(&self.home, &self.agent) else {
            return;
        };
        let page = facts.messages(&self.conversation, Among::All, Range::Latest, 200);
        for input in page.iter().filter(|m| {
            m.author == *person
                && m.seq < self.received_seq
                && m.edited_at_ms.is_some()
                && m.deleted_at_ms.is_none()
        }) {
            for mut delivery in facts.message_deliveries(&self.conversation, input.seq) {
                if delivery.principal != principal || self.inputs.contains(&delivery.id) {
                    continue;
                }
                if let Some(update) = &mut delivery.update
                    && !page.iter().any(|reply| {
                        reply.author == principal
                            && reply.seq > update.after
                            && answered_through(reply) >= input.seq
                    })
                {
                    update.after = posted;
                    changes.push(Change::ReviseDelivery(delivery));
                }
            }
        }
    }

    /// Whether the message it received still waits for its answer.
    fn waits(&self, facts: &dyn HostFacts, person: &PrincipalId) -> bool {
        let Some(principal) = facts.agent_principal(&self.home, &self.agent) else {
            return false;
        };
        let direct = facts.dm_between(&dm_parties(person, &principal));
        if direct.as_ref() != Some(&self.conversation)
            || facts
                .message_by_client(&principal, &self.client_id)
                .is_some()
        {
            return false;
        }
        let Some(received) = facts.message(&self.conversation, self.received_seq) else {
            return false;
        };
        if received.author != *person || received.deleted_at_ms.is_some() {
            return false;
        }
        let current = facts
            .message_deliveries(&self.conversation, self.received_seq)
            .into_iter()
            .find(|d| d.principal == principal);
        if current.as_ref().map(|d| &d.id) != self.delivery.as_ref() {
            return false;
        }
        let after = current
            .and_then(|d| d.update)
            .map_or(self.received_seq, |u| u.after);
        let mut range = Range::Latest;
        for _ in 0..16 {
            let page = facts.messages(&self.conversation, Among::All, range, 200);
            for message in page.iter().rev() {
                if message.seq <= after {
                    return true;
                }
                if message.author == principal
                    && covers(message, self.next_start)
                    && answered_through(message) >= self.received_seq
                {
                    return false;
                }
            }
            if page.len() < 200 {
                return true;
            }
            range = Range::Before(page[0].seq);
        }
        // An incomplete bounded read cannot prove that no reply exists.
        false
    }
}
