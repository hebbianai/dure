//! What an agent says to its person, and the person to it (#2651): their
//! direct conversation, opened with no setup and kept until it is read.
//!
//! This backend makes one of its agents known with no managers, and opens
//! its conversation with the person, the first time the agent speaks to
//! them (`dure notify`) or they write to it. Neither costs anyone's budget
//! (the core's rule for one's own agent), and both may be asked again. Each
//! time, the name the agent is known by now is kept with it, so that its
//! conversation still says whose it is once the agent is gone.

use std::collections::{BTreeMap, BTreeSet};

use dure_team::conversation::{Message, Range};
use dure_team::home::HomeChange;
use dure_team::host::{Among, Command, Reply, Served};
use dure_team::id::{AgentRef, AttachmentId, ClientId, HomeId, PrincipalId, ResourceId};

use super::{Decided, Opened, PersonalError, Who, refused_as_unavailable};

/// How many of an agent's messages after the person last wrote to it answer
/// them: a line on what it checks, the answer, and one more (#3151).
const ANSWERING: usize = 3;

impl Opened {
    /// The person's own words at this exact place, while the message is
    /// still present. An agent speaking on their behalf is not the person.
    pub(crate) async fn person_message(
        &self,
        conversation: ResourceId,
        seq: u64,
    ) -> Result<Option<Message>, PersonalError> {
        let person = self.person.clone();
        self.look(move |facts| {
            let message = facts
                .message(&conversation, seq)
                .filter(|message| message.author == person && message.deleted_at_ms.is_none())?;
            if let Some(parties) = facts
                .conversation(&conversation)
                .and_then(|row| row.parties)
                && let Some(agent) = parties.iter().find(|party| *party != &person)
                && facts.agent_home(agent).is_some()
                && facts
                    .messages(&conversation, Among::All, Range::Latest, 200)
                    .iter()
                    .any(|reply| {
                        reply.author == *agent && super::replies::answered_through(reply) >= seq
                    })
            {
                return None;
            }
            Some(message)
        })
        .await
    }

    /// Makes `agent`, one of this backend's agents here now, known with no
    /// managers, and opens the person's direct conversation with it: the
    /// conversation and the agent's principal. Keeps `name` as the one it
    /// is known by.
    pub(crate) async fn open_with(
        &self,
        home: &HomeId,
        agent: AgentRef,
        name: String,
    ) -> Result<Decided<(ResourceId, PrincipalId)>, PersonalError> {
        let who = Who::Person {
            present: BTreeSet::from([agent.clone()]),
        };
        let register = Command::RegisterAgent {
            agent: agent.clone(),
            managers: Vec::new(),
        };
        let principal = match self.run(home, who.clone(), register).await? {
            Decided::Done(Reply::Agent { principal }) => principal,
            Decided::Done(other) => return Err(unexpected(&other)),
            Decided::Refused(refusal) => return Ok(Decided::Refused(refusal)),
            Decided::RefusedAtHome(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
        };
        let open = Command::OpenDm {
            with: principal.clone(),
            via: None,
        };
        let named = vec![HomeChange::Named { agent, name }];
        Ok(match self.run_keeping(home, who, open, named).await? {
            Decided::Done(Reply::Conversation { id }) => Decided::Done((id, principal)),
            Decided::Done(other) => return Err(unexpected(&other)),
            Decided::Refused(refusal) => Decided::Refused(refusal),
            Decided::RefusedAtHome(refusal) => Decided::RefusedAtHome(refusal),
        })
    }

    /// Keeps what `agent` says to the person, as a message of the agent's in
    /// their direct conversation, opened first if it must be: where it
    /// stands, the conversation and its number. Sent again under the same
    /// `client_id`, it is kept once. What looks like a secret is taken out
    /// before it is written, as of every agent's post. It carries
    /// `attachments`, files the agent uploaded for its person: the rules
    /// let a message carry only its author's own.
    pub(crate) async fn say(
        &self,
        home: &HomeId,
        agent: AgentRef,
        name: String,
        text: String,
        attachments: Vec<AttachmentId>,
        client_id: ClientId,
    ) -> Result<Decided<(ResourceId, u64)>, PersonalError> {
        let conversation = match self.open_with(home, agent.clone(), name).await? {
            Decided::Done((conversation, _)) => conversation,
            Decided::Refused(refusal) => return Ok(Decided::Refused(refusal)),
            Decided::RefusedAtHome(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
        };
        let post = Command::Post {
            conversation: conversation.clone(),
            thread: None,
            body: text,
            mentions: Vec::new(),
            attachments,
            client_id,
            signed: None,
        };
        Ok(match self.run(home, Who::Agent(agent), post).await? {
            Decided::Done(Reply::Posted { seq, .. }) => Decided::Done((conversation, seq)),
            Decided::Done(other) => return Err(unexpected(&other)),
            Decided::Refused(refusal) => Decided::Refused(refusal),
            Decided::RefusedAtHome(refusal) => Decided::RefusedAtHome(refusal),
        })
    }

    /// Whether message `seq` of `conversation`, an agent's, answers the
    /// person: the person wrote one of the [`ANSWERING`] messages before it.
    /// They asked and wait for it, so this computer's limits do not hold its
    /// alert back.
    pub(crate) async fn answers_the_person(
        &self,
        conversation: &ResourceId,
        seq: u64,
    ) -> Result<bool, PersonalError> {
        let (person, conversation) = (self.person.clone(), conversation.clone());
        self.look(move |facts| {
            let before = facts.messages(&conversation, Among::All, Range::Before(seq), ANSWERING);
            before.iter().any(|message| message.author == person)
        })
        .await
    }

    /// The names this backend last knew `agents` by, of those it kept one
    /// for: what a list shows for an agent that is gone.
    pub(crate) async fn last_names(
        &self,
        agents: Vec<AgentRef>,
    ) -> Result<BTreeMap<AgentRef, String>, PersonalError> {
        let read = self.store.serve_home(move |_, records, _| {
            let names = agents
                .into_iter()
                .filter_map(|agent| records.name(&agent).map(|name| (agent, name)))
                .collect();
            (
                Served {
                    answer: Ok(names),
                    changes: Vec::new(),
                    effects: Vec::new(),
                },
                Vec::new(),
            )
        });
        refused_as_unavailable(read.await.map_err(PersonalError::Store)?)
    }
}

fn unexpected(reply: &Reply) -> PersonalError {
    PersonalError::Unavailable(format!("the workspace answered {reply:?}"))
}
