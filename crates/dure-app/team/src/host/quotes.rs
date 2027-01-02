//! Minting and resolving verifiable single-message quotes on the host (#5695).

use super::decide::Draft;
use super::{Change, Host, Refusal, Reply};
use crate::ask::{AskAnswer, AskResponse, AskState};
use crate::conversation::{ConversationKind, Visibility};
use crate::id::{PrincipalKind, QuoteId, ResourceId};
use crate::policy::Actor;
use crate::principal::{OrganizationKind, Standing};
use crate::quote::{Quote, QuotedAuthor, QuotedPlace, QuotedQuestion, ResolvedQuote};

fn refused(why: &'static str) -> Refusal {
    Refusal::InvalidQuote(why.into())
}

impl Draft<'_> {
    /// Mints (or returns an existing) verifiable quote reference for one
    /// person-authored message or answered non-secret question in a
    /// conversation the actor may read.
    pub(super) fn create_quote(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
        seq: u64,
    ) -> Result<Reply, Refusal> {
        let (_found, target) = self.readable(actor, conversation, seq)?;
        if target.deleted_at_ms.is_some() {
            return Err(refused("deleted"));
        }
        let canonical_seq = if self.is_person(&target.author) {
            if target.body.trim().is_empty() {
                return Err(refused("empty"));
            }
            if let Some(answers) = &target.answers {
                if matches!(answers.value, Some(AskAnswer::Secret { .. })) {
                    return Err(refused("secret"));
                }
                match self.host.facts.message(conversation, answers.seq) {
                    Some(question)
                        if question.deleted_at_ms.is_none()
                            && question
                                .ask
                                .as_ref()
                                .is_some_and(|ask| ask.settled_by == Some(target.seq)) =>
                    {
                        if matches!(
                            question
                                .ask
                                .as_ref()
                                .and_then(|ask| ask.question.response.as_ref()),
                            Some(AskResponse::Secret { .. })
                        ) {
                            return Err(refused("secret"));
                        }
                    }
                    _ if answers.value.is_some() => {
                        return Err(refused("question_deleted"));
                    }
                    _ => {}
                }
            }
            target.seq
        } else if let Some(ask) = &target.ask {
            if matches!(ask.question.response, Some(AskResponse::Secret { .. })) {
                return Err(refused("secret"));
            }
            if ask.state != AskState::Answered {
                return Err(refused("not_answered"));
            }
            let answer_seq = ask.settled_by.ok_or_else(|| refused("not_answered"))?;
            let answer = self.message(conversation, answer_seq)?;
            if answer.deleted_at_ms.is_some() {
                return Err(refused("deleted"));
            }
            if !self.is_person(&answer.author) {
                return Err(refused("not_a_person"));
            }
            // Only an answer the person directly gave to this question counts,
            // never an unrelated message retroactively linked via `SetAsk`.
            if !answer
                .answers
                .as_ref()
                .is_some_and(|answers| answers.seq == target.seq)
            {
                return Err(refused("not_answered_directly"));
            }
            if matches!(
                answer
                    .answers
                    .as_ref()
                    .and_then(|answers| answers.value.as_ref()),
                Some(AskAnswer::Secret { .. })
            ) {
                return Err(refused("secret"));
            }
            if answer.body.trim().is_empty() {
                return Err(refused("empty"));
            }
            answer.seq
        } else {
            return Err(refused("not_a_person"));
        };

        if let Some(existing) = self.host.facts.quote_for(conversation, canonical_seq) {
            return Ok(Reply::Quoted { id: existing.id });
        }

        let id = self.ids.quote();
        self.changes.push(Change::PutQuote(Box::new(Quote {
            id: id.clone(),
            conversation: conversation.clone(),
            seq: canonical_seq,
            created_by: actor.principal.clone(),
            created_at_ms: self.context.now_ms,
        })));
        Ok(Reply::Quoted { id })
    }
}

impl Host<'_> {
    /// Resolves a quote reference to the live person-authored message it names
    /// (and any question that message directly settled), without granting
    /// access to the rest of its conversation.
    pub(super) fn resolve_quote(&self, id: &QuoteId) -> Result<ResolvedQuote, Refusal> {
        let quote = self.facts.quote(id).ok_or(Refusal::UnknownQuote)?;
        let message = self
            .facts
            .message(&quote.conversation, quote.seq)
            .ok_or(Refusal::UnknownQuote)?;
        if message.deleted_at_ms.is_some() {
            return Err(refused("deleted"));
        }
        let author_facts = self
            .facts
            .principal(&message.author)
            .ok_or(Refusal::UnknownPrincipal)?;
        if !author_facts.kind.is(PrincipalKind::PERSON) {
            return Err(refused("not_a_person"));
        }
        if message.body.trim().is_empty() {
            return Err(refused("empty"));
        }
        let conversation = self
            .facts
            .conversation(&quote.conversation)
            .ok_or(Refusal::UnknownQuote)?;

        let question = if let Some(answers) = &message.answers {
            if matches!(answers.value, Some(AskAnswer::Secret { .. })) {
                return Err(refused("secret"));
            }
            match self.facts.message(&quote.conversation, answers.seq) {
                Some(asked)
                    if asked.deleted_at_ms.is_none()
                        && asked.ask.as_ref().is_some_and(|ask| {
                            ask.state == AskState::Answered && ask.settled_by == Some(message.seq)
                        }) =>
                {
                    let ask = asked.ask.as_ref().expect("checked above");
                    if matches!(ask.question.response, Some(AskResponse::Secret { .. })) {
                        return Err(refused("secret"));
                    }
                    Some(QuotedQuestion {
                        body: asked.body,
                        permission: ask.question.permission,
                        asked_by_agent: self
                            .facts
                            .agent_home(&asked.author)
                            .map(|(_, agent)| agent),
                        asked_by_agent_name: None,
                        asked_by: asked.author,
                        asked_at_ms: asked.created_at_ms,
                        settled_at_ms: ask.settled_at_ms,
                        response: ask.question.response.clone(),
                        answer: answers.value.clone(),
                    })
                }
                _ if answers.value.is_some() => {
                    return Err(refused("question_deleted"));
                }
                _ => None,
            }
        } else {
            None
        };

        let org_kind = self
            .facts
            .organization(self.organization)
            .map_or(OrganizationKind::Personal, |org| org.kind);
        let person = (org_kind == OrganizationKind::Team)
            .then(|| self.facts.person_record(&message.author))
            .flatten();

        let author = QuotedAuthor {
            principal: message.author.clone(),
            kind: author_facts.kind,
            handle: person.as_ref().map(|record| record.handle.clone()),
            display_name: person.as_ref().map(|record| record.display_name.clone()),
            role: person.as_ref().map(|record| record.role.clone()),
            standing: person.as_ref().map(|record| {
                if record.gone.is_some() {
                    Standing::Removed
                } else {
                    Standing::Active
                }
            }),
            signed: message.signed.is_some(),
            device: message.device,
            sent_at_ms: message.sent_at_ms,
        };

        let channel_name = (conversation.kind == ConversationKind::Channel
            && conversation.visibility == Visibility::Open)
            .then_some(conversation.name)
            .flatten();
        let with_agent = (conversation.kind == ConversationKind::Dm)
            .then(|| {
                conversation.parties.as_ref().and_then(|parties| {
                    parties
                        .iter()
                        .find(|party| *party != &message.author)
                        .and_then(|other| self.facts.agent_home(other).map(|(_, agent)| agent))
                })
            })
            .flatten();

        let place = QuotedPlace {
            organization_kind: org_kind,
            conversation_kind: conversation.kind,
            channel_name,
            with_agent,
            with_agent_name: None,
        };

        Ok(ResolvedQuote {
            id: quote.id,
            author,
            body: message.body,
            created_at_ms: message.created_at_ms,
            edited_at_ms: message.edited_at_ms,
            quoted_at_ms: quote.created_at_ms,
            place,
            question,
        })
    }
}
