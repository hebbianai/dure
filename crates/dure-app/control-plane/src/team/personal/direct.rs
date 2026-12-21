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

use dure_team::ask::Question;
use dure_team::conversation::{Message, Range};
use dure_team::home::HomeChange;
use dure_team::host::{Among, Caller, Command, Host, IdSource, Reply, Served, serve_held_command};
use dure_team::id::{AgentRef, AttachmentId, ClientId, HomeId, PrincipalId, ResourceId};

use super::{Decided, Opened, PersonalError, Who, refused_as_unavailable};

/// How many of an agent's messages after the person last wrote to it answer
/// them: a line on what it checks, the answer, and one more (#3151).
const ANSWERING: usize = 3;

/// What an agent says to its person: its words, the files it uploaded for
/// them, and what it asks (#2843).
pub(crate) struct Said {
    pub(crate) text: String,
    pub(crate) attachments: Vec<AttachmentId>,
    pub(crate) ask: Option<Question>,
    /// Asked by `dure secret run` through this backend, which will hold the
    /// value: only that way may a message ask for a secret.
    pub(crate) held: bool,
}

impl Opened {
    /// The person's own words at this exact place, while the message is
    /// still present. An agent speaking on their behalf is not the person.
    pub(crate) async fn person_message(
        &self,
        conversation: ResourceId,
        seq: u64,
    ) -> Result<Option<Message>, PersonalError> {
        let person = self.person.clone();
        let place = conversation.clone();
        let message = self
            .look(move |facts| {
                facts
                    .message(&place, seq)
                    .filter(|message| message.author == person && message.deleted_at_ms.is_none())
            })
            .await?;
        if let Some(status) = self.reply_status(conversation).await?
            && seq <= status.answered
        {
            return Ok(None);
        }
        Ok(message)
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
    /// before it is written, as of every agent's post. Its files are ones
    /// the agent uploaded for its person: the rules let a message carry
    /// only its author's own. What it asks, the host's rules check.
    pub(crate) async fn say(
        &self,
        home: &HomeId,
        agent: AgentRef,
        name: String,
        said: Said,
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
            body: said.text,
            mentions: Vec::new(),
            attachments: said.attachments,
            client_id,
            ask: said.ask.map(Box::new),
            answers: None,
            signed: None,
        };
        let who = Who::Agent(agent);
        let ran = if said.held {
            let serve = move |host: &Host<'_>, caller: &Caller, ids: &mut dyn IdSource| {
                serve_held_command(host, ids, caller, &post)
            };
            self.serve_as(home, &who, serve, Vec::new()).await?
        } else {
            self.run(home, who, post).await?
        };
        Ok(match ran {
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

    /// Records the first note with its delivery held by the existing spawn
    /// journal. Both commit together: the ordinary personal route cannot
    /// send a second copy after a crash between this write and Run apply.
    pub(crate) async fn keep_start_note(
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
            Decided::Refused(why) => return Ok(Decided::Refused(why)),
            Decided::RefusedAtHome(why) => return Ok(Decided::RefusedAtHome(why)),
        };
        let post = Command::Post {
            conversation: conversation.clone(),
            thread: None,
            body: text,
            mentions: Vec::new(),
            attachments,
            client_id: client_id.clone(),
            ask: None,
            answers: None,
            signed: None,
        };
        let delivery_id = dure_team::id::DeliveryId::new(client_id.as_str())
            .map_err(|_| PersonalError::Unavailable("invalid first-note identity".into()))?;
        let who = Who::Person {
            present: BTreeSet::from([agent]),
        };
        let ran = self
            .serve_as(
                home,
                &who,
                move |host, caller, ids| {
                    let mut served = dure_team::host::serve_command(host, ids, caller, &post);
                    for change in &mut served.changes {
                        if let dure_team::host::Change::AddDelivery(delivery) = change {
                            delivery.id = delivery_id.clone();
                            delivery.state = dure_team::conversation::DeliveryState::Held;
                        }
                    }
                    served
                },
                Vec::new(),
            )
            .await?;
        Ok(match ran {
            Decided::Done(Reply::Posted { seq, .. }) => Decided::Done((conversation, seq)),
            Decided::Done(other) => return Err(unexpected(&other)),
            Decided::Refused(why) => Decided::Refused(why),
            Decided::RefusedAtHome(why) => Decided::RefusedAtHome(why),
        })
    }

    /// Finds the note by its existing message idempotency identity, also
    /// after the backend has reopened its stores.
    pub(crate) async fn start_note(
        &self,
        client: ClientId,
    ) -> Result<Option<(ResourceId, u64)>, PersonalError> {
        let person = self.person.clone();
        self.look(move |facts| {
            facts
                .message_by_client(&person, &client)
                .map(|message| (message.conversation, message.seq))
        })
        .await
    }

    /// Only the spawn journal's successful delivery settles this held note.
    /// An old Run has no such delivery and needs no new record.
    pub(crate) async fn finish_start_note(
        &self,
        home: &HomeId,
        client: ClientId,
    ) -> Result<(), PersonalError> {
        let delivery = dure_team::id::DeliveryId::new(client.as_str())
            .map_err(|_| PersonalError::Unavailable("invalid first-note identity".into()))?;
        let who = Who::Person {
            present: BTreeSet::new(),
        };
        let done = self
            .serve_as(
                home,
                &who,
                move |host, caller, ids| {
                    if host.facts.delivery(&delivery).is_none() {
                        return dure_team::host::Served {
                            answer: Ok(Reply::Done),
                            changes: Vec::new(),
                            effects: Vec::new(),
                        };
                    }
                    dure_team::host::serve_command(
                        host,
                        ids,
                        caller,
                        &Command::Settle {
                            delivery,
                            settlement: dure_team::host::Settlement::Taken,
                        },
                    )
                },
                Vec::new(),
            )
            .await?;
        match done {
            Decided::Done(_) => Ok(()),
            why => Err(PersonalError::Unavailable(format!(
                "first note settlement refused: {why:?}"
            ))),
        }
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

pub(super) fn unexpected(reply: &Reply) -> PersonalError {
    PersonalError::Unavailable(format!("the workspace answered {reply:?}"))
}
