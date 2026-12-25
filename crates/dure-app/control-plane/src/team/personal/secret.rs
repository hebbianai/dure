//! A secret's card in the person's direct conversation with one of this
//! backend's agents (#2843): what `dure secret run` asks there, and the
//! person's answer that this backend, which holds the value, says was given.
//! The value never comes here: the core keeps what it gets.

use std::collections::BTreeSet;

use dure_team::ask::{Answers, AskAnswer, AskResponse, AskState};
use dure_team::conversation::{Message, dm_parties};
use dure_team::host::{
    Command, HostFacts, MAX_OPEN_ASKS, Refusal, Reply, Served, serve_held_command,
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
    pub(crate) name: String,
    pub(crate) command: String,
    pub(crate) folder: String,
    /// Waiting for the person: neither given, declined nor withdrawn.
    pub(crate) open: bool,
}

impl Opened {
    pub(crate) async fn use_secret(
        &self,
        message: ResourceId,
        at_ms: i64,
    ) -> Result<(), PersonalError> {
        self.store
            .use_secret(message, at_ms)
            .await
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
            let Some(principal) = facts.agent_principal(&home, &agent) else {
                return Vec::new();
            };
            let Some(conversation) = facts.dm_between(&dm_parties(&person, &principal)) else {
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
            client_id,
            ask: None,
            answers: Some(Box::new(given)),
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
                    if !open {
                        return Served {
                            answer: Err(Refusal::InvalidAnswer("settled".into())),
                            changes: Vec::new(),
                            effects: Vec::new(),
                        };
                    }
                    serve_held_command(host, ids, caller, &post)
                },
                Vec::new(),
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
        ..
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
        name,
        command,
        folder,
        open: ask.state == AskState::Open,
    })
}
