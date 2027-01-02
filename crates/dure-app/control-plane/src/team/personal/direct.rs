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
use dure_team::conversation::{Message, PersonOrigin, Range, dm_parties};
use dure_team::decision::{Decision, MAX_DECISIONS};
use dure_team::home::{HomeChange, act, outgoing};
use dure_team::host::{
    Among, AskTo, Caller, Change, Command, Host, HostFacts, IdSource, MAX_OPEN_ASKS, Refusal,
    Reply, Served, serve_command, serve_held_command, serve_person_command,
};
use dure_team::id::{AgentRef, AttachmentId, ClientId, HomeId, PrincipalId, ResourceId};

use super::replies::automatic_reply_to;
use super::{Decided, Home, Opened, PersonalError, Who, local_caller, refused_as_unavailable};

/// How many of an agent's messages after the person last wrote to it answer
/// them: a line on what it checks, the answer, and one more (#3151).
const ANSWERING: usize = 3;

/// A question whose time came with no answer (#2843): where it is, the
/// agent that asked it, and what that agent said it goes on with.
pub(crate) struct Due {
    pub(crate) conversation: ResourceId,
    pub(crate) seq: u64,
    pub(crate) agent: AgentRef,
    pub(crate) otherwise: String,
}

/// What an agent says to its person: its words, the files it uploaded for
/// them, and what it asks (#2843).
#[derive(Clone)]
pub(crate) struct Said {
    pub(crate) text: String,
    pub(crate) attachments: Vec<AttachmentId>,
    pub(crate) ask: Option<Question>,
    /// The agent's own message whose files these replace (#4573).
    pub(crate) replaces: Option<u64>,
    /// Asked by `dure secret run` through this backend, which will hold the
    /// value: only that way may a message ask for a secret.
    pub(crate) held: bool,
}

/// Where what an agent said to its person stands.
#[derive(Clone, Debug)]
pub(crate) struct Placed {
    pub(crate) conversation: ResourceId,
    pub(crate) seq: u64,
    pub(crate) answers_the_person: bool,
    pub(crate) versions: Versions,
}

/// What a message is to the files the agent sent its person before (#4573).
#[derive(Clone, Debug, Default)]
pub(crate) struct Versions {
    /// The message it replaces: the newest version of the one the agent named.
    pub(crate) replaced: Option<u64>,
    /// Without one: a file it sent there before under the name of one of
    /// these.
    pub(crate) same_name: Option<SameName>,
}

#[derive(Clone, Debug)]
pub(crate) struct SameName {
    pub(crate) seq: u64,
    pub(crate) name: String,
}

impl Placed {
    /// Of `message`, which its agent posts now. It answers the person when
    /// they wrote shortly before it. A newer version does when they wrote
    /// after the version it replaces: they have not heard of theirs yet.
    fn of(facts: &dyn HostFacts, person: &PrincipalId, message: &Message) -> Self {
        let conversation = &message.conversation;
        let replaced = message.replaces.map(|it| it.seq);
        let answers_the_person = match replaced {
            Some(replaced) => facts
                .last_by(conversation, person)
                .is_some_and(|wrote| wrote > replaced),
            None => facts
                .messages(
                    conversation,
                    Among::All,
                    Range::Before(message.seq),
                    ANSWERING,
                )
                .iter()
                .any(|message| message.author == *person),
        };
        let same_name = if replaced.is_none() && message.ask.is_none() {
            message
                .attachments
                .iter()
                .find_map(|file| same_name(facts, message, &file.name))
        } else {
            None
        };
        Self {
            conversation: conversation.clone(),
            seq: message.seq,
            answers_the_person,
            versions: Versions {
                replaced,
                same_name,
            },
        }
    }
}

/// The newest message before `message` with a file of its author's called
/// `name`, where a newer version may replace it.
fn same_name(facts: &dyn HostFacts, message: &Message, name: &str) -> Option<SameName> {
    let place = &message.conversation;
    let mut before = message.seq;
    loop {
        before = facts.file_sent_before(place, &message.author, name, before)?;
        let sent = facts.message(place, before)?;
        if sent.ask.is_none() && !is_response(&sent) {
            return Some(SameName {
                seq: before,
                name: name.to_string(),
            });
        }
    }
}

/// Whether `message` is an agent's final response, which this backend sent.
/// A file sent again never replaces one: its words are the answer.
fn is_response(message: &Message) -> bool {
    automatic_reply_to(&message.client_id).is_some()
}

/// The message of a post that was served, from its changes or, sent again,
/// from what is kept.
fn posted(
    facts: &dyn HostFacts,
    changes: &[Change],
    conversation: &ResourceId,
    seq: u64,
) -> Option<Message> {
    let appended = changes.iter().find_map(|change| match change {
        Change::AppendMessage(message) if message.seq == seq => Some((**message).clone()),
        _ => None,
    });
    appended.or_else(|| facts.message(conversation, seq))
}

impl Opened {
    /// The person's own words at this exact place, while the message is
    /// still present. An agent speaking on their behalf is not the person.
    pub(crate) async fn authored_message(
        &self,
        conversation: ResourceId,
        seq: u64,
    ) -> Result<Option<Message>, PersonalError> {
        let person = self.person.clone();
        self.look(move |facts| {
            facts
                .message(&conversation, seq)
                .filter(|message| message.author == person && message.deleted_at_ms.is_none())
        })
        .await
    }

    /// Whether the person's message of this client ID is kept, also after the
    /// backend has reopened its stores.
    pub(crate) async fn posted_by_person(&self, client: ClientId) -> Result<bool, PersonalError> {
        let person = self.person.clone();
        self.look(move |facts| facts.message_by_client(&person, &client).is_some())
            .await
    }

    /// The person's message if it still awaits an answer.
    pub(crate) async fn person_message(
        &self,
        conversation: ResourceId,
        seq: u64,
    ) -> Result<Option<Message>, PersonalError> {
        let message = self.authored_message(conversation.clone(), seq).await?;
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
        Ok(
            match self.run_keeping(home, who, open, named, None, None).await? {
                Decided::Done(Reply::Conversation { id }) => Decided::Done((id, principal)),
                Decided::Done(other) => return Err(unexpected(&other)),
                Decided::Refused(refusal) => Decided::Refused(refusal),
                Decided::RefusedAtHome(refusal) => Decided::RefusedAtHome(refusal),
            },
        )
    }

    /// Keeps what `agent` says to the person, as a message of the agent's in
    /// their direct conversation, opened first if it must be: where it
    /// stands, whether it answers the person, and what it is to the files
    /// sent before ([`Placed`]). Sent again under the same `client_id`, it is
    /// kept once. What looks like a secret is taken out before it is
    /// written, as of every agent's post. Its files are ones the agent uploaded for its person:
    /// the rules let a message carry only its author's own. What it asks,
    /// the host's rules check.
    ///
    /// Once the agent is registered and its direct conversation with the
    /// person is open, posting and checking whether it answers the person
    /// run in one store transaction, writing the agent's name only when it
    /// changed (#3042).
    pub(crate) async fn say(
        &self,
        home: &HomeId,
        agent: AgentRef,
        name: String,
        said: Said,
        client_id: ClientId,
    ) -> Result<Decided<Placed>, PersonalError> {
        match self
            .try_say_existing(home, &agent, &name, &said, &client_id)
            .await?
        {
            Decided::Done(Some(posted)) => return Ok(Decided::Done(posted)),
            Decided::Done(None) => {}
            Decided::Refused(refusal) => return Ok(Decided::Refused(refusal)),
            Decided::RefusedAtHome(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
        }
        let conversation = match self.open_with(home, agent.clone(), name).await? {
            Decided::Done((conversation, _)) => conversation,
            Decided::Refused(refusal) => return Ok(Decided::Refused(refusal)),
            Decided::RefusedAtHome(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
        };
        self.post_in_conversation(home, agent, conversation, said, client_id)
            .await
    }

    /// Single-transaction fast path for [`Self::say`] when `agent` is
    /// already registered and its direct conversation with the person is
    /// already open. Returns `Done(None)` when `open_with` must run first.
    async fn try_say_existing(
        &self,
        home: &HomeId,
        agent: &AgentRef,
        name: &str,
        said: &Said,
        client_id: &ClientId,
    ) -> Result<Decided<Option<Placed>>, PersonalError> {
        let (organization, person, home, agent, name, said, client_id) = (
            self.organization.clone(),
            self.person.clone(),
            home.clone(),
            agent.clone(),
            name.to_owned(),
            said.clone(),
            client_id.clone(),
        );
        let now_ms = (self.clock)();
        let held = said.held;
        let served = self
            .store
            .serve_home(move |host, records, ids| {
                let empty = |answer| {
                    (
                        Served {
                            answer,
                            changes: Vec::new(),
                            effects: Vec::new(),
                        },
                        Vec::new(),
                    )
                };
                let Some(principal) = host.facts.agent_principal(&home, &agent) else {
                    return empty(Ok(Ok(None)));
                };
                let Some(conversation) = host.facts.dm_between(&dm_parties(&person, &principal))
                else {
                    return empty(Ok(Ok(None)));
                };
                let present = BTreeSet::from([agent.clone()]);
                let at_home = Home {
                    facts: host.facts,
                    records,
                    organization: &organization,
                    person: &person,
                    home: &home,
                    present: &present,
                    moved: Vec::new(),
                };
                let Ok(acting) = act(&at_home, &agent, &organization) else {
                    return empty(Ok(Ok(None)));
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
                    replaces: said.replaces,
                    signed: None,
                };
                let post = match outgoing(&post) {
                    Ok(post) => post,
                    Err(refusal) => return empty(Ok(Err(refusal))),
                };
                let caller = local_caller(&person, &home, Some(acting), now_ms);
                let Served {
                    answer,
                    changes,
                    effects,
                } = serve_sent(host, ids, &caller, &post, held, None);
                match answer {
                    Ok(Reply::Posted { seq, .. }) => {
                        let placed = posted(host.facts, &changes, &conversation, seq)
                            .map(|message| Placed::of(host.facts, &person, &message))
                            .ok_or(Reply::Done);
                        let keep = if records.name(&agent).as_deref() != Some(name.as_str()) {
                            vec![HomeChange::Named { agent, name }]
                        } else {
                            Vec::new()
                        };
                        (
                            Served {
                                answer: Ok(Ok(Some(placed))),
                                changes,
                                effects,
                            },
                            keep,
                        )
                    }
                    // An older DM or unseated agent falls back to `open_with`.
                    Err(Refusal::Denied(_)) => empty(Ok(Ok(None))),
                    Err(refusal) => empty(Err(refusal)),
                    Ok(other) => empty(Ok(Ok(Some(Err(other))))),
                }
            })
            .await;
        match served.map_err(PersonalError::Store)? {
            Ok(Ok(None)) => Ok(Decided::Done(None)),
            Ok(Ok(Some(Ok(placed)))) => Ok(Decided::Done(Some(placed))),
            Ok(Ok(Some(Err(other)))) => Err(unexpected(&other)),
            Ok(Err(refusal)) => Ok(Decided::RefusedAtHome(refusal)),
            Err(refusal) => Ok(Decided::Refused(refusal)),
        }
    }

    async fn post_in_conversation(
        &self,
        home: &HomeId,
        agent: AgentRef,
        conversation: ResourceId,
        said: Said,
        client_id: ClientId,
    ) -> Result<Decided<Placed>, PersonalError> {
        let held = said.held;
        let post = Command::Post {
            conversation: conversation.clone(),
            thread: None,
            body: said.text,
            mentions: Vec::new(),
            attachments: said.attachments,
            client_id,
            ask: said.ask.map(Box::new),
            answers: None,
            replaces: said.replaces,
            signed: None,
        };
        let post = match outgoing(&post) {
            Ok(post) => post,
            Err(refusal) => return Ok(Decided::RefusedAtHome(refusal)),
        };
        let person = self.person.clone();
        let target = conversation.clone();
        let ran = self
            .serve_as(
                home,
                &Who::Agent(agent),
                move |host, caller, ids| {
                    let Served {
                        answer,
                        changes,
                        effects,
                    } = serve_sent(host, ids, caller, &post, held, None);
                    let answer = answer.map(|reply| match reply {
                        Reply::Posted { seq, .. } => posted(host.facts, &changes, &target, seq)
                            .map(|message| Placed::of(host.facts, &person, &message))
                            .ok_or(Reply::Done),
                        other => Err(other),
                    });
                    Served {
                        answer,
                        changes,
                        effects,
                    }
                },
                Vec::new(),
            )
            .await?;
        match ran {
            Decided::Done(Ok(posted)) => Ok(Decided::Done(posted)),
            Decided::Done(Err(other)) => Err(unexpected(&other)),
            Decided::Refused(refusal) => Ok(Decided::Refused(refusal)),
            Decided::RefusedAtHome(refusal) => Ok(Decided::RefusedAtHome(refusal)),
        }
    }

    /// What the person decided for `project`, oldest first (#2846): this
    /// backend reads it before an agent's question goes out, also for an
    /// agent the workspace does not know yet.
    pub(crate) async fn decisions(&self, project: &str) -> Result<Vec<Decision>, PersonalError> {
        let project = project.to_string();
        self.look(move |facts| facts.decisions(&project, MAX_DECISIONS))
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
            replaces: None,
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

    /// Only the spawn journal's outcome settles this held note: its agent has
    /// it, or never will. An old Run has no such delivery and needs no new
    /// record.
    pub(crate) async fn finish_start_note(
        &self,
        home: &HomeId,
        client: ClientId,
        settlement: dure_team::host::Settlement,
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
                            settlement,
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

    pub(crate) async fn open_questions(
        &self,
        home: &HomeId,
        agent: &AgentRef,
    ) -> Result<Option<(ResourceId, Vec<u64>)>, PersonalError> {
        let (at, person, of) = (home.clone(), self.person.clone(), agent.clone());
        self.look(move |facts| {
            let principal = facts.agent_principal(&at, &of)?;
            let conversation = facts.dm_between(&dm_parties(&person, &principal))?;
            let open = facts.open_asks(&conversation, MAX_OPEN_ASKS);
            Some((conversation, open))
        })
        .await
    }

    /// Withdraws the open questions of `agent`, which this backend removed:
    /// it never reads an answer, and no command of it fetches a value any
    /// more (#2843). Each is withdrawn as the agent would withdraw it, and
    /// says so as any question; one the host keeps as it is stays so.
    pub(crate) async fn withdraw_questions(
        &self,
        home: &HomeId,
        agent: AgentRef,
    ) -> Result<(), PersonalError> {
        let Some((conversation, open)) = self.open_questions(home, &agent).await? else {
            return Ok(());
        };
        for seq in open {
            let command = Command::SetAsk {
                conversation: conversation.clone(),
                seq,
                to: AskTo::Withdrawn,
            };
            self.run(home, Who::Agent(agent.clone()), command).await?;
        }
        Ok(())
    }

    /// The questions whose time has come by this workspace's clock, at
    /// most `limit`, soonest first, and when the next one comes (#2843).
    /// Only one an agent of this home asked: nothing here acts as another.
    pub(crate) async fn due_questions(
        &self,
        home: &HomeId,
        limit: usize,
    ) -> Result<(Vec<Due>, Option<i64>), PersonalError> {
        let (now_ms, at) = ((self.clock)(), home.clone());
        self.look(move |facts| {
            let due =
                facts
                    .due_asks(now_ms, limit)
                    .into_iter()
                    .filter_map(|(conversation, seq)| {
                        let message = facts.message(&conversation, seq)?;
                        let otherwise = message.ask?.question.otherwise?;
                        let (kept, agent) = facts.agent_home(&message.author)?;
                        (kept == at).then_some(Due {
                            conversation,
                            seq,
                            agent,
                            otherwise,
                        })
                    });
            (due.collect(), facts.next_due(now_ms))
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

/// A command as the host serves it, whichever way it was sent here: a post
/// that asks for a secret only from this backend, which holds the value
/// ([`Said::held`]), and none that replaces a final response
/// ([`is_response`]), which only this backend tells from another message.
pub(super) fn serve_sent(
    host: &Host<'_>,
    ids: &mut dyn IdSource,
    caller: &Caller,
    command: &Command,
    held: bool,
    origin: Option<PersonOrigin>,
) -> Served<Reply> {
    let served = if held {
        serve_held_command(host, ids, caller, command)
    } else if let Some(origin) = origin {
        serve_person_command(host, ids, caller, command, origin)
    } else {
        serve_command(host, ids, caller, command)
    };
    // Asked last: whoever may not read the message is told nothing of it.
    if served.answer.is_ok()
        && let Command::Post {
            conversation,
            replaces: Some(replaced),
            ..
        } = command
        && host
            .facts
            .message(conversation, *replaced)
            .is_some_and(|message| is_response(&message))
    {
        return Served {
            answer: Err(Refusal::InvalidReplacement("a_response".into())),
            changes: Vec::new(),
            effects: Vec::new(),
        };
    }
    served
}

pub(super) fn unexpected(reply: &Reply) -> PersonalError {
    PersonalError::Unavailable(format!("the workspace answered {reply:?}"))
}

/// The immutable first prompt has already gone to the launched runtime.
/// Only apply that evidence when this decision actually supersedes its ID.
/// A deletion of an apparently unsent note kept a cancelled retraction in
/// case of a late take. Make it pending now, with its own delivery ID.
pub(super) fn include_launch(
    changes: &mut [Change],
    launched: dure_team::conversation::Delivery,
    ids: &mut dyn IdSource,
) {
    use dure_team::conversation::DeliveryState;
    let Some(Change::SettleDelivery { state, .. }) = changes.iter_mut().find(|c| {
        matches!(c, Change::SettleDelivery { id, state: DeliveryState::Cancelled } if id == &launched.id)
    }) else {
        return;
    };
    *state = DeliveryState::Taken;
    for change in changes {
        match change {
            Change::AddDelivery(delivery) if delivery.principal == launched.principal => {
                if let Some(update) = &mut delivery.update {
                    update.previous = Some(launched.id.clone());
                }
            }
            Change::ReviseDelivery(delivery)
                if delivery.id == launched.id && delivery.retracted() =>
            {
                delivery.id = ids.delivery();
                delivery.state = DeliveryState::Pending;
                if let Some(update) = &mut delivery.update {
                    update.previous = Some(launched.id.clone());
                }
                *change = Change::AddDelivery(delivery.clone());
            }
            _ => {}
        }
    }
}
