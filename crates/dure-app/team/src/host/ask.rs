//! Questions on the host (#2651, #2843): an agent asks its person in their
//! direct conversation, the person answers, and the agent says what became
//! of a question of its own. The rules of what may be asked and what answers
//! it are [`crate::ask`]'s.

use serde::{Deserialize, Serialize};

use super::decide::Draft;
use super::post::Posting;
use super::{Change, Host, Refusal, Reply};
use crate::ask::{Answers, Ask, AskAnswer, AskResponse, AskState, MAX_BY_AHEAD_MS};
use crate::conversation::Conversation;
use crate::id::{ClientId, PrincipalId, ResourceId};
use crate::names::action;
use crate::policy::Actor;

/// The most questions one conversation has open at a time. Each waits for
/// the person; an agent withdraws one before it asks more.
pub const MAX_OPEN_ASKS: usize = 20;

/// Client ID prefix used by Work when forwarding a teammate's question into
/// the owner's direct conversation with their agent (#5686).
pub(super) const FORWARDED_QUESTION_PREFIX: &str = "question-org-";

/// Whether `client_id` marks a teammate's question forwarded by Work into the
/// owner's conversation (#5686): those words are the teammate's, not the
/// owner's own answer or quotable words.
pub(super) fn is_forwarded_question(client_id: &ClientId) -> bool {
    client_id.as_str().starts_with(FORWARDED_QUESTION_PREFIX)
}

/// What an agent says became of a question it asked.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AskTo {
    /// It needs no answer any more.
    Withdrawn,
    /// The person's message `by` answered it in their own words: one of
    /// several they wrote while more than one question was open.
    Answered { by: u64 },
    /// The person's words that settled it did not answer it, such as a
    /// question back: it waits for them again. Never one they answered with
    /// a choice or the fields that still stand.
    Open,
    /// Its time came with no answer, and the agent goes on with what it
    /// said it would. Only once its time has come.
    Passed,
    /// One this build does not know. It is refused.
    #[serde(other)]
    Unknown,
}

/// What a post answers, as it is kept.
#[derive(Default)]
pub(super) struct Answered {
    pub(super) answers: Option<Answers>,
    /// What its value says, in the place of a text of its own.
    pub(super) words: Option<String>,
    /// The question it settles, as that stands then.
    pub(super) settles: Option<Change>,
}

impl Host<'_> {
    /// The agent of a direct conversation between a person and an agent of
    /// theirs: the one who asks there, and only the person answers it.
    pub(super) fn asker<'c>(&self, found: &'c Conversation) -> Option<&'c PrincipalId> {
        let [one, other] = found.parties.as_ref()?;
        [(one, other), (other, one)]
            .into_iter()
            .find(|(agent, person)| self.owner_of(agent).as_ref() == Some(*person))
            .map(|(agent, _)| agent)
    }

    /// The questions that wait in `conversation`, oldest first.
    fn open_asks(&self, conversation: &ResourceId) -> Vec<(u64, Ask)> {
        let open = self.facts.open_asks(conversation, MAX_OPEN_ASKS);
        open.into_iter()
            .filter_map(|seq| Some((seq, self.facts.message(conversation, seq)?.ask?)))
            .collect()
    }
}

impl Draft<'_> {
    /// What a post asks, as it is kept: from the agent of a direct
    /// conversation with its person, at its top level.
    pub(super) fn asks(
        &self,
        actor: &Actor,
        found: &Conversation,
        posting: &Posting<'_>,
    ) -> Result<Option<Ask>, Refusal> {
        let Some(question) = posting.ask else {
            return Ok(None);
        };
        let refused = |why: &'static str| Refusal::InvalidAsk(why.into());
        if posting.thread.is_some() || self.host.asker(found) != Some(&actor.principal) {
            return Err(refused("not_here"));
        }
        // Measured before anything reads through it, and again as it is
        // kept: taking a secret out can make a line longer.
        question.check().map_err(refused)?;
        let question = question.redacted();
        question.check().map_err(refused)?;
        // Its time is ahead, and not too far.
        let now_ms = self.context.now_ms;
        let ahead = |by: i64| by > now_ms && by - now_ms <= MAX_BY_AHEAD_MS;
        if question.by_ms.is_some_and(|by| !ahead(by)) {
            return Err(refused("otherwise_by"));
        }
        // A secret's card comes from `dure secret run` alone, through the
        // backend that will hold the value (#2843). Asked any other way, a
        // client that can't draw it would show it as words, and the person
        // could type the value back as words, which go to the agent.
        let secret = matches!(question.response, Some(AskResponse::Secret { .. }));
        if secret != self.held {
            return Err(refused(if secret {
                "by_dure_secret_run"
            } else {
                "not_held"
            }));
        }
        let open = self.host.facts.open_asks(&found.id, MAX_OPEN_ASKS);
        if open.len() >= MAX_OPEN_ASKS {
            return Err(refused("too_many_open"));
        }
        Ok(Some(Ask::open(question)))
    }

    /// What the post numbered `seq` answers, and the question it settles.
    ///
    /// - A value answers a question that is open, or one that passed: the
    ///   person may still choose. Only the person gives one, and its words
    ///   are the post's.
    /// - Words that name an open question settle it, unless it is a secret:
    ///   what they typed would be kept and sent to the agent.
    /// - Words of the person's that name nothing settle the one question
    ///   open, when only one is. With several, nothing is guessed.
    /// - Anything else only says what the words refer to.
    pub(super) fn answered(
        &self,
        actor: &Actor,
        found: &Conversation,
        posting: &Posting<'_>,
        seq: u64,
    ) -> Result<Answered, Refusal> {
        let person = self.is_person(&actor.principal);
        let Some(answers) = posting.answers else {
            let only = match self.host.asker(found) {
                // A password offered by the holder is not the person's reply.
                Some(_) if person && !self.held && posting.thread.is_none() => {
                    self.host.open_asks(&found.id)
                }
                _ => Vec::new(),
            };
            // Work's forwarded questions are new topics. An agent can ask
            // for a decision between the owner's press and this transaction.
            // Never let quoted words settle it as a free-form owner reply.
            if !only.is_empty() && is_forwarded_question(posting.client_id) {
                return Err(Refusal::InvalidAnswer("open_question".into()));
            }
            return Ok(match <[_; 1]>::try_from(only) {
                Ok([(at, ask)]) if ask.takes_words() => Answered {
                    answers: Some(Answers {
                        seq: at,
                        value: None,
                    }),
                    words: None,
                    settles: Some(self.answer_to(found, at, ask, seq)),
                },
                _ => Answered::default(),
            });
        };
        let refused = |why: &'static str| Refusal::InvalidAnswer(why.into());
        let party = found
            .parties
            .as_ref()
            .is_some_and(|parties| parties.contains(&actor.principal));
        if posting.thread.is_some() || self.host.asker(found).is_none() || !party {
            return Err(refused("not_here"));
        }
        let asked = self.message(&found.id, answers.seq)?;
        let Some(value) = &answers.value else {
            let open = asked.ask.filter(|ask| person && ask.takes_words());
            return Ok(Answered {
                answers: Some(answers.clone()),
                words: None,
                settles: open.map(|ask| self.answer_to(found, answers.seq, ask, seq)),
            });
        };
        if !person {
            return Err(Refusal::PersonOnly);
        }
        if !posting.body.is_empty() || !posting.attachments.is_empty() {
            return Err(refused("words_and_value"));
        }
        // That a secret was given is said by the backend that holds it, and
        // by nothing else (#2843). The person declines from any client.
        if (*value == (AskAnswer::Secret { given: true })) != self.held {
            return Err(refused(if self.held {
                "not_held"
            } else {
                "by_dure_secret_run"
            }));
        }
        let ask = asked.ask.ok_or_else(|| refused("not_a_question"))?;
        if !matches!(ask.state, AskState::Open | AskState::Passed) {
            return Err(refused("settled"));
        }
        let words = ask.question.words(value).map_err(refused)?;
        Ok(Answered {
            answers: Some(answers.clone()),
            words: Some(words),
            settles: Some(self.answer_to(found, answers.seq, ask, seq)),
        })
    }

    /// The question at `at`, answered by the message at `by`.
    fn answer_to(&self, found: &Conversation, at: u64, ask: Ask, by: u64) -> Change {
        let now_ms = self.context.now_ms;
        Change::SetAsk {
            conversation: found.id.clone(),
            seq: at,
            ask: Box::new(ask.settled(AskState::Answered, Some(by), now_ms)),
        }
    }

    /// Says what became of a question of the actor's own. What is so
    /// already is done.
    pub(super) fn set_ask(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
        seq: u64,
        to: AskTo,
    ) -> Result<Reply, Refusal> {
        let (_, message) = self.readable(actor, conversation, seq)?;
        if message.deleted_at_ms.is_some() {
            return Err(Refusal::UnknownMessage);
        }
        let own = self.host.message_ref(&message.id);
        self.allow(actor, action::MESSAGE_EDIT_OWN, &own)?;
        let refused = |why: &'static str| Refusal::InvalidAsk(why.into());
        let ask = message.ask.ok_or_else(|| refused("not_a_question"))?;
        // One a newer Dure asked is kept as it wrote it: what this build
        // would write back has lost what it did not read.
        if ask.state == AskState::Unknown || ask.question.response == Some(AskResponse::Unknown) {
            return Err(Refusal::Unsupported);
        }
        let now_ms = self.context.now_ms;
        let ask = match (to, ask.state) {
            (AskTo::Unknown, _) => return Err(Refusal::Unsupported),
            (AskTo::Withdrawn, AskState::Withdrawn)
            | (AskTo::Open, AskState::Open)
            | (AskTo::Passed, AskState::Passed) => {
                return Ok(Reply::Done);
            }
            (AskTo::Answered { by }, AskState::Answered) if ask.settled_by == Some(by) => {
                return Ok(Reply::Done);
            }
            // One that passed still waits for the person on its card: its
            // agent may withdraw it, or settle it with their words (#2843).
            (AskTo::Withdrawn, AskState::Open | AskState::Passed) => {
                ask.settled(AskState::Withdrawn, None, now_ms)
            }
            (AskTo::Passed, AskState::Open) => {
                if !ask.question.by_ms.is_some_and(|by| by <= now_ms) {
                    return Err(refused("not_due"));
                }
                ask.settled(AskState::Passed, None, now_ms)
            }
            (AskTo::Answered { by }, AskState::Open | AskState::Passed) => {
                if !ask.takes_words() {
                    return Err(refused("not_in_words"));
                }
                let answer = self.message(conversation, by)?;
                if by <= seq || !self.is_person(&answer.author) {
                    return Err(refused("not_an_answer"));
                }
                ask.settled(AskState::Answered, Some(by), now_ms)
            }
            (AskTo::Open, AskState::Answered) => {
                if !ask.question.in_words() || self.chosen(conversation, seq, &ask) {
                    return Err(refused("not_in_words"));
                }
                let open = self.host.facts.open_asks(conversation, MAX_OPEN_ASKS);
                if open.len() >= MAX_OPEN_ASKS {
                    return Err(refused("too_many_open"));
                }
                Ask::open(ask.question)
            }
            _ => return Err(refused("settled")),
        };
        self.changes.push(Change::SetAsk {
            conversation: conversation.clone(),
            seq,
            ask: Box::new(ask),
        });
        Ok(Reply::Done)
    }

    /// Whether the question at `seq` was answered with a value of the
    /// person's that still stands: what they chose is theirs to change.
    pub(super) fn chosen(&self, conversation: &ResourceId, seq: u64, ask: &Ask) -> bool {
        let by = ask
            .settled_by
            .and_then(|by| self.message(conversation, by).ok());
        let answers = by.and_then(|message| message.answers);
        answers.is_some_and(|answers| answers.seq == seq && answers.value.is_some())
    }
}
