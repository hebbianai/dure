//! A completed turn answers its person's stretch once. The guard and the
//! post share the store's transaction with ordinary agent messages.

use dure_team::ask::Question;
use dure_team::conversation::{Message, Range, dm_parties};
use dure_team::home::outgoing;
use dure_team::host::{Among, Command, HostFacts, Reply, Served, serve_command};
use dure_team::id::{AgentRef, AttachmentId, ClientId, HomeId, PrincipalId, ResourceId};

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
        // An older answer appended after a notice must not move the
        // conversation's high water mark backwards.
        if let Some(last) = last
            && answered + 1 < last.seq
        {
            answered = self
                .look(move |facts| {
                    facts
                        .messages(&conversation, Among::All, Range::Before(last.seq), 200)
                        .iter()
                        .rev()
                        .take_while(|m| m.seq > answered)
                        .filter(|m| m.author == principal)
                        .map(answered_through)
                        .fold(answered, u64::max)
                })
                .await?;
        }
        Ok(Some(ReplyStatus {
            agent,
            read,
            answered,
            posted,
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
                if m.author != person || m.deleted_at_ms.is_some() {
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
        let owner = self.person.clone();
        let conversation = self
            .look(move |facts| {
                let principal = facts.agent_principal(&home, &agent)?;
                facts.dm_between(&dm_parties(&owner, &principal))
            })
            .await?;
        let Some(conversation) = conversation else {
            return Ok(Vec::new());
        };
        let answered = self
            .reply_status(conversation.clone())
            .await?
            .map_or(0, |status| status.answered);
        self.reply_inputs(conversation, answered, Range::Latest, 200)
            .await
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
    /// [`Self::reply_inputs`], to which a deleted message is nothing.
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

    /// The person's unanswered messages in one page. A partial automatic
    /// reply can itself fall after the cutoff, so skip the agent's posts.
    pub(crate) async fn reply_inputs(
        &self,
        conversation: ResourceId,
        answered: u64,
        range: Range,
        limit: usize,
    ) -> Result<Vec<Message>, PersonalError> {
        let person = self.person.clone();
        self.look(move |facts| {
            facts
                .messages(&conversation, Among::All, range, limit)
                .into_iter()
                .filter(|message| {
                    message.author == person
                        && message.seq > answered
                        && message.deleted_at_ms.is_none()
                })
                .collect()
        })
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
                let served = serve_command(host, ids, caller, &post);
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
    pub(crate) delivery: Option<dure_team::id::DeliveryId>,
    /// The ID its answer is kept under, the same whenever it is read.
    pub(crate) client_id: ClientId,
    pub(crate) next_start: Option<i64>,
}

impl EndedTurn {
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
