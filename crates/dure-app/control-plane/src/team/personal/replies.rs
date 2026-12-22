//! A completed turn answers its person's stretch once. The guard and the
//! post share the store's transaction with ordinary agent messages.

use dure_team::conversation::{Message, Range, dm_parties};
use dure_team::home::outgoing;
use dure_team::host::{Among, Command, Reply, Served, serve_command};
use dure_team::id::{AgentRef, ClientId, HomeId, ResourceId};

use super::{Decided, Opened, PersonalError, Who};

/// An automatic reply answers only through the last input its turn took
/// in. An ordinary agent post answers the messages preceding the post.
pub(crate) fn answered_through(message: &Message) -> u64 {
    let automatic = message
        .client_id
        .as_str()
        .strip_prefix("reply-")
        .and_then(|id| id.split_once('-'))
        .filter(|(digest, _)| {
            digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        .and_then(|(_, seq)| seq.parse::<u64>().ok());
    automatic
        .unwrap_or_else(|| message.seq.saturating_sub(1))
        .min(message.seq.saturating_sub(1))
}

pub(crate) struct ReplyStatus {
    pub agent: AgentRef,
    pub answered: u64,
    pub read: u64,
}

impl Opened {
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
            .last_message_by(conversation, principal)
            .await
            .map_err(PersonalError::Store)?;
        Ok(Some(ReplyStatus {
            agent,
            read,
            answered: last.as_ref().map_or(0, answered_through),
        }))
    }

    /// Whether `agent` already wrote to the person in their direct
    /// conversation at or after `since_ms` (for example via `dure notify`).
    pub(crate) async fn agent_wrote_since(
        &self,
        home: HomeId,
        agent: AgentRef,
        since_ms: i64,
    ) -> Result<bool, PersonalError> {
        let person = self.person.clone();
        let found = self
            .look(move |facts| {
                let principal = facts.agent_principal(&home, &agent)?;
                let conversation = facts.dm_between(&dm_parties(&person, &principal))?;
                Some((conversation, principal))
            })
            .await?;
        let Some((conversation, principal)) = found else {
            return Ok(false);
        };
        let last = self
            .store
            .last_message_by(conversation, principal)
            .await
            .map_err(PersonalError::Store)?;
        Ok(last.is_some_and(|message| message.created_at_ms >= since_ms))
    }

    /// Recent personal inputs for correlating exact provider input IDs with
    /// kept delivery IDs. The caller never treats an unbounded history as
    /// read merely because it was delivered.
    pub(crate) async fn reply_candidates(
        &self,
        home: HomeId,
        agent: AgentRef,
    ) -> Result<Vec<dure_team::conversation::Message>, PersonalError> {
        let person = self.person.clone();
        let owner = person.clone();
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
        self.look(move |facts| {
            facts
                .messages(&conversation, Among::All, Range::Latest, 200)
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

    /// Keeps the answer only while the received message is unanswered and
    /// the agent has not already written to its person during this turn.
    /// Re-reading a completed turn, including after a restart, changes
    /// nothing and raises no second alert.
    pub(crate) async fn answer_turn(
        &self,
        home: &HomeId,
        agent: AgentRef,
        received: (ResourceId, u64),
        started_at_ms: i64,
        text: String,
        client_id: ClientId,
    ) -> Result<Decided<Option<u64>>, PersonalError> {
        let (conversation, received_seq) = received;
        let post = Command::Post {
            conversation: conversation.clone(),
            thread: None,
            body: text,
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: client_id.clone(),
            ask: None,
            answers: None,
            signed: None,
        };
        let post = match outgoing(&post) {
            Ok(post) => post,
            Err(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
        };
        let person = self.person.clone();
        let agent_home = home.clone();
        let author = agent.clone();
        self.serve_as(
            home,
            &Who::Agent(agent),
            move |host, caller, ids| {
                let unchanged = || Served {
                    answer: Ok(None),
                    changes: Vec::new(),
                    effects: Vec::new(),
                };
                let Some(principal) = host.facts.agent_principal(&agent_home, &author) else {
                    return unchanged();
                };
                if host
                    .facts
                    .dm_between(&dm_parties(&person, &principal))
                    .as_ref()
                    != Some(&conversation)
                    || host
                        .facts
                        .message_by_client(&principal, &client_id)
                        .is_some()
                {
                    return unchanged();
                }
                let Some(received) = host.facts.message(&conversation, received_seq) else {
                    return unchanged();
                };
                if received.author != person || received.deleted_at_ms.is_some() {
                    return unchanged();
                }
                let mut range = Range::Latest;
                let mut reached_start = false;
                for _ in 0..16 {
                    let page = host.facts.messages(&conversation, Among::All, range, 200);
                    for message in page.iter().rev() {
                        if message.author == principal
                            && (answered_through(message) >= received_seq
                                || message.created_at_ms >= started_at_ms)
                        {
                            return unchanged();
                        }
                        if message.seq <= received_seq && message.created_at_ms < started_at_ms {
                            reached_start = true;
                            break;
                        }
                    }
                    if reached_start || page.len() < 200 {
                        reached_start = true;
                        break;
                    }
                    range = Range::Before(page[0].seq);
                }
                // An incomplete bounded read cannot prove that no reply exists.
                if !reached_start {
                    return unchanged();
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
