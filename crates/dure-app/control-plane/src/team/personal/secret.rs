//! A secret's card in the person's direct conversation with one of this
//! backend's agents (#2843): what `dure secret run` asks there, and the
//! person's answer that this backend, which holds the value, says was given.
//! The value never comes here: the core keeps what it gets.

use std::collections::BTreeSet;

use dure_hub_protocol::secret::Refusal as SecretRefusal;
use dure_team::ask::{Answers, AskAnswer, AskResponse, AskState};
use dure_team::conversation::{Message, dm_parties};
use dure_team::home::HomeChange;
use dure_team::host::{
    Change, Command, HostFacts, MAX_OPEN_ASKS, Refusal, Reply, Served, serve_held_command,
};
use dure_team::id::{AgentRef, ClientId, HomeId, ResourceId};

use super::direct::unexpected;
use super::{Decided, Opened, PersonalError, Who};

/// What a secret's card asks for, as its agent's message keeps it, and
/// whose card it is.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Card {
    pub(crate) message: ResourceId,
    pub(crate) given_by: Option<ClientId>,
    pub(crate) conversation: ResourceId,
    pub(crate) agent: AgentRef,
    pub(crate) label: String,
    pub(crate) name: String,
    pub(crate) command: String,
    pub(crate) folder: String,
    /// Waiting for the person: neither given, declined nor withdrawn.
    pub(crate) open: bool,
}

pub(crate) enum Offered<T> {
    New(T),
    Known(u64),
    Refused(SecretRefusal),
}

pub(crate) enum SecretState {
    Held,
    Ended(dure_team_sqlite::SecretEnd, i64),
    Unknown,
}

impl super::PersonalWorkspace {
    /// Recovery is per card. A failed read or write leaves that record
    /// pending for the next opening without blocking the workspace.
    pub(super) async fn finish_waits(&self, opened: &Opened) {
        use crate::backend_log::{self, event};
        use dure_team_sqlite::SecretEnd;
        let store = &opened.store;
        let mut remaining = Vec::new();
        let mut failed = 0;
        let Ok(waits) = store.waiting_secrets().await else {
            backend_log::record(event::secret_wait_recovery_failed(event::Count(1)));
            return;
        };
        for wait in waits {
            let Some((message, deadline)) = wait else {
                failed += 1;
                continue;
            };
            let now = (self.clock)();
            let (how, at) = match (self.waiting)(&message, opened) {
                SecretState::Held => continue,
                SecretState::Ended(reason, at) => (reason, at),
                SecretState::Unknown if deadline <= now => (SecretEnd::TimeUp, deadline),
                SecretState::Unknown => (SecretEnd::Stopped, now),
            };
            match store.end_wait(message, how, at).await {
                Err(_) => failed += 1,
                Ok(true) if how == SecretEnd::Stopped => {
                    remaining.push(std::time::Duration::from_millis(
                        deadline.saturating_sub(now).unsigned_abs(),
                    ));
                }
                Ok(_) => {}
            }
        }
        if failed > 0 {
            backend_log::record(event::secret_wait_recovery_failed(event::Count::of(failed)));
        }
        if !remaining.is_empty() {
            backend_log::record(event::secret_wait_interrupted(
                event::Count::of(remaining.len()),
                event::WaitTimes(remaining),
            ));
        }
    }
}

impl Opened {
    pub(crate) async fn end_wait(
        &self,
        message: ResourceId,
        how: dure_team_sqlite::SecretEnd,
        at_ms: i64,
    ) -> Result<(), PersonalError> {
        self.store
            .end_wait(message, how, at_ms)
            .await
            .map(drop)
            .map_err(PersonalError::Store)
    }

    pub(crate) async fn secret_wait(
        &self,
        conversation: ResourceId,
        seq: u64,
    ) -> Result<Option<(dure_team_sqlite::SecretWait, i64)>, PersonalError> {
        self.store
            .secret_wait(conversation, seq)
            .await
            .map_err(PersonalError::Store)
    }

    pub(crate) async fn secret_notices(
        &self,
        since: i64,
        limit: usize,
    ) -> Result<Vec<dure_team_sqlite::SecretNotice>, PersonalError> {
        self.store
            .secret_notices(since, limit)
            .await
            .map_err(PersonalError::Store)
    }

    pub(crate) async fn told_secret_end(
        &self,
        conversation: ResourceId,
        seq: u64,
    ) -> Result<(), PersonalError> {
        self.store
            .told_secret_end(conversation, seq)
            .await
            .map_err(PersonalError::Store)
    }

    pub(crate) async fn use_secret(
        &self,
        message: ResourceId,
        at_ms: i64,
        offered_command: Option<String>,
    ) -> Result<(), PersonalError> {
        match offered_command {
            Some(command) => self.store.release_offer(message, at_ms, command).await,
            None => self.store.use_secret(message, at_ms).await,
        }
        .map_err(PersonalError::Store)
    }

    pub(crate) async fn used_secrets(
        &self,
        conversation: ResourceId,
        seq: Option<u64>,
        limit: usize,
    ) -> Result<Vec<dure_team_sqlite::UsedSecret>, PersonalError> {
        self.store
            .used_secrets(conversation, seq, limit)
            .await
            .map_err(PersonalError::Store)
    }

    pub(crate) async fn secret_offer(
        &self,
        message: ResourceId,
    ) -> Result<Option<dure_team_sqlite::SecretOffer>, PersonalError> {
        self.store
            .secret_offer(message)
            .await
            .map_err(PersonalError::Store)
    }

    pub(crate) async fn direct_with(
        &self,
        home: HomeId,
        agent: AgentRef,
        conversation: ResourceId,
    ) -> Result<bool, PersonalError> {
        let person = self.person.clone();
        self.look(move |facts| {
            direct(facts, &home, &person, &agent).as_ref() == Some(&conversation)
        })
        .await
    }

    /// Look up the person's committed offer after a lost receipt, even
    /// when the holder has already released the value or the agent exited.
    pub(crate) async fn offered_seq(
        &self,
        home: HomeId,
        agent: AgentRef,
        conversation: ResourceId,
        client: ClientId,
    ) -> Result<Option<u64>, PersonalError> {
        let person = self.person.clone();
        let message = self
            .look(move |facts| {
                let prior = facts.message_by_client(&person, &client)?;
                (prior.conversation == conversation
                    && direct(facts, &home, &person, &agent)? == conversation)
                    .then_some((prior.id, prior.seq))
            })
            .await?;
        let Some((id, seq)) = message else {
            return Ok(None);
        };
        Ok(self.secret_offer(id).await?.map(|_| seq))
    }

    /// Reserve only for a new post in this exact direct conversation. The
    /// transaction carries the label and the slot, never the value.
    pub(crate) async fn offer_secret<T: Send + 'static>(
        &self,
        home: HomeId,
        agent: Option<AgentRef>,
        conversation: ResourceId,
        client_id: ClientId,
        (label, deadline_ms): (String, Option<i64>),
        reserve: impl FnOnce(&Message, AgentRef, &str) -> Result<(T, Option<String>), SecretRefusal>
        + Send
        + 'static,
    ) -> Result<Offered<T>, PersonalError> {
        let caller = super::local_caller(&self.person, &home, None, (self.clock)());
        let served = self
            .store
            .serve_home(move |host, _, ids| {
                let unchanged = |outcome| {
                    (
                        Served {
                            answer: Ok(outcome),
                            changes: Vec::new(),
                            effects: Vec::new(),
                        },
                        Vec::new(),
                    )
                };
                let refuse = |reason| unchanged(Offered::Refused(reason));
                let facts = host.facts;
                // This lookup includes deleted messages. Only a new submission
                // can reserve a slot, even if the backend has since restarted.
                if let Some(prior) = facts.message_by_client(&caller.principal, &client_id) {
                    // An earlier offer could also be a reply in words.
                    return if prior.conversation == conversation
                        && prior
                            .answers
                            .as_ref()
                            .is_none_or(|answer| answer.value.is_none())
                    {
                        unchanged(Offered::Known(prior.seq))
                    } else {
                        refuse(SecretRefusal::SettledCard)
                    };
                }
                let Some(agent) = agent else {
                    return refuse(SecretRefusal::TargetUnavailable);
                };
                if direct(facts, &home, &caller.principal, &agent).as_ref() != Some(&conversation) {
                    return refuse(SecretRefusal::TargetUnavailable);
                }
                if facts
                    .open_asks(&conversation, MAX_OPEN_ASKS)
                    .into_iter()
                    .any(|seq| {
                        facts
                            .message(&conversation, seq)
                            .and_then(|m| card_of(facts, &home, &conversation, m))
                            .is_some_and(|card| card.label == label)
                    })
                {
                    return refuse(SecretRefusal::LabelUnavailable);
                }
                let use_for = if deadline_ms.is_some() {
                    "for repeated use until the time I chose"
                } else {
                    "for one command within an hour"
                };
                let post = Command::Post {
                    conversation,
                    thread: None,
                    body: format!(
                        "I sent a password labelled {label:?} {use_for}. \
                     Use dure secret run NAME=LABEL -- COMMAND with that label."
                    ),
                    mentions: Vec::new(),
                    attachments: Vec::new(),
                    client_id,
                    ask: None,
                    answers: None,
                    replaces: None,
                    signed: None,
                };
                let Served {
                    changes,
                    effects,
                    answer,
                } = serve_held_command(host, ids, &caller, &post);
                let Some(message) = changes.iter().find_map(|change| match change {
                    Change::AppendMessage(message) => Some(message),
                    _ => None,
                }) else {
                    return refuse(SecretRefusal::TargetUnavailable);
                };
                if answer.is_err() || !message.not_delivered.is_empty() {
                    return refuse(SecretRefusal::TargetUnavailable);
                }
                let (slot, phone_name) = match reserve(message, agent, &label) {
                    Ok(slot) => slot,
                    Err(reason) => return refuse(reason),
                };
                let mut keep = vec![HomeChange::SecretOffer {
                    message: message.id.clone(),
                    label,
                    phone_name,
                }];
                if let Some(deadline_ms) = deadline_ms {
                    keep.push(HomeChange::SecretDeadline {
                        message: message.id.clone(),
                        deadline_ms,
                    });
                }
                (
                    Served {
                        answer: Ok(Offered::New(slot)),
                        changes,
                        effects,
                    },
                    keep,
                )
            })
            .await
            .map_err(PersonalError::Store)?;
        Ok(served.unwrap_or(Offered::Refused(SecretRefusal::TargetUnavailable)))
    }

    /// The secret's card at `seq` of `conversation`, asked there by an agent
    /// of `home`. None for any other message.
    pub(crate) async fn secret_card(
        &self,
        home: &HomeId,
        conversation: ResourceId,
        seq: u64,
    ) -> Result<Option<Card>, PersonalError> {
        let home = home.clone();
        self.look(move |facts| {
            let message = facts.message(&conversation, seq)?;
            card_of(facts, &home, &conversation, message)
        })
        .await
    }

    /// The secret's cards `agent` has open in its direct conversation with
    /// the person, by their number there.
    pub(crate) async fn open_secret_cards(
        &self,
        home: &HomeId,
        agent: AgentRef,
    ) -> Result<Vec<(u64, Card)>, PersonalError> {
        let (home, person) = (home.clone(), self.person.clone());
        self.look(move |facts| {
            let Some(conversation) = direct(facts, &home, &person, &agent) else {
                return Vec::new();
            };
            let open = facts.open_asks(&conversation, MAX_OPEN_ASKS).into_iter();
            open.filter_map(|seq| {
                let message = facts.message(&conversation, seq)?;
                let card = card_of(facts, &home, &conversation, message)?;
                (card.agent == agent && card.open).then_some((seq, card))
            })
            .collect()
        })
        .await
    }

    /// The person's answer to the open card at `seq`: given once. Only this
    /// backend says it, through the host's way for what holds the value.
    pub(crate) async fn say_given(
        &self,
        home: &HomeId,
        conversation: ResourceId,
        seq: u64,
        agent: AgentRef,
        client_id: ClientId,
        wait: Option<(ResourceId, i64)>,
    ) -> Result<Decided<u64>, PersonalError> {
        let given = Answers {
            seq,
            value: Some(AskAnswer::Secret { given: true }),
        };
        let post = Command::Post {
            conversation: conversation.clone(),
            thread: None,
            body: String::new(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: client_id.clone(),
            ask: None,
            answers: Some(Box::new(given)),
            replaces: None,
            signed: None,
        };
        let who = Who::Person {
            present: BTreeSet::from([agent]),
        };
        let ran = self
            .serve_as(
                home,
                &who,
                move |host, caller, ids| {
                    // Check the card in the same transaction as the answer.
                    let open = host
                        .facts
                        .message(&conversation, seq)
                        .and_then(|message| message.ask)
                        .is_some_and(|ask| ask.state == AskState::Open);
                    if !open
                        || host
                            .facts
                            .message_by_client(&caller.principal, &client_id)
                            .is_some()
                    {
                        return Served {
                            answer: Err(Refusal::InvalidAnswer("settled".into())),
                            changes: Vec::new(),
                            effects: Vec::new(),
                        };
                    }
                    serve_held_command(host, ids, caller, &post)
                },
                wait.map(|(message, deadline_ms)| HomeChange::SecretDeadline {
                    message,
                    deadline_ms,
                })
                .into_iter()
                .collect(),
            )
            .await?;
        Ok(match ran {
            Decided::Done(Reply::Posted { seq, .. }) => Decided::Done(seq),
            Decided::Done(other) => return Err(unexpected(&other)),
            Decided::Refused(refusal) => Decided::Refused(refusal),
            Decided::RefusedAtHome(refusal) => Decided::RefusedAtHome(refusal),
        })
    }
}

fn direct(
    facts: &dyn HostFacts,
    home: &HomeId,
    person: &dure_team::id::PrincipalId,
    agent: &AgentRef,
) -> Option<ResourceId> {
    let principal = facts.agent_principal(home, agent)?;
    facts.dm_between(&dm_parties(person, &principal))
}

/// The secret's card `message` holds, asked by an agent of `home`.
fn card_of(
    facts: &dyn HostFacts,
    home: &HomeId,
    conversation: &ResourceId,
    message: Message,
) -> Option<Card> {
    if message.deleted_at_ms.is_some() {
        return None;
    }
    let ask = message.ask?;
    let Some(AskResponse::Secret {
        name,
        command,
        folder,
        label,
    }) = ask.question.response
    else {
        return None;
    };
    let (at, agent) = facts.agent_home(&message.author)?;
    (&at == home).then_some(Card {
        message: message.id,
        given_by: ask
            .settled_by
            .and_then(|seq| facts.message(conversation, seq))
            .filter(|answer| {
                answer.answers.as_ref().is_some_and(|reply| {
                    reply.seq == message.seq
                        && reply.value == Some(AskAnswer::Secret { given: true })
                })
            })
            .map(|answer| answer.client_id),
        conversation: conversation.clone(),
        agent,
        label,
        name,
        command,
        folder,
        open: ask.state == AskState::Open,
    })
}
