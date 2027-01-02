//! Minting and resolving verifiable single-message quotes on the host (#5695).

use super::decide::Draft;
use super::{Caller, Change, Host, Refusal, Reply};
use crate::ask::{AskAnswer, AskResponse, AskState};
use crate::conversation::{ConversationKind, Message, PersonOrigin, Visibility};
use crate::id::{PrincipalId, PrincipalKind, QuoteId, ResourceId};
use crate::names::action;
use crate::policy::{Actor, DenyReason, MAX_MANAGERS, MAX_REQUESTERS};
use crate::principal::{OrganizationKind, Standing};
use crate::quote::{Quote, QuotedAuthor, QuotedPlace, QuotedQuestion, ResolvedQuote};

fn refused(why: &'static str) -> Refusal {
    Refusal::InvalidQuote(why.into())
}

enum AnswerContext {
    None,
    PlainReply,
    Question(Box<QuotedQuestion>),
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
            let _ = self.host.inspect_answer_context(conversation, &target)?;
            let _ = self.host.check_person_origin(conversation, &target)?;
            target.seq
        } else if let Some(ask) = &target.ask {
            match ask.question.response {
                Some(AskResponse::Secret { .. }) => return Err(refused("secret")),
                Some(AskResponse::Unknown) => return Err(Refusal::Unsupported),
                _ => {}
            }
            if ask.state == AskState::Unknown {
                return Err(Refusal::Unsupported);
            }
            if ask.state != AskState::Answered {
                return Err(refused("not_answered"));
            }
            let answer_seq = ask.settled_by.ok_or_else(|| refused("not_answered"))?;
            let answer = self
                .host
                .facts
                .message(conversation, answer_seq)
                .ok_or(Refusal::UnknownMessage)?;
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
            if answer.body.trim().is_empty() {
                return Err(refused("empty"));
            }
            let _ = self.host.inspect_answer_context(conversation, &answer)?;
            let _ = self.host.check_person_origin(conversation, &answer)?;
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
    /// Authorizes who may resolve a quote reference:
    /// - A person must hold `organization.read` on this organization (enforcing
    ///   membership, active standing, expiry, scope, org admission, and an
    ///   in-use device when present).
    /// - An agent (already verified by `represents` to belong to `caller` on
    ///   its home) must additionally be active and unexpired in this
    ///   organization, have active managers of the same owner, and have every
    ///   requester in `actor.on_behalf_of` hold `organization.read`.
    fn authorize_quote_reader(&self, actor: &Actor, caller: &Caller) -> Result<(), Refusal> {
        let organization = self.organization_ref();
        self.allow(
            &caller.person(),
            action::of(action::ORGANIZATION_READ),
            &organization,
            &caller.context,
        )?;
        if caller.acting.is_none() {
            return Ok(());
        }
        let now_ms = caller.context.now_ms;
        let expired =
            |expires_at_ms: Option<i64>| expires_at_ms.is_some_and(|expires| expires <= now_ms);
        let org_facts = self
            .facts
            .organization(self.organization)
            .ok_or(Refusal::Denied(DenyReason::UnknownOrganization))?;
        if org_facts.kind == OrganizationKind::Unknown {
            return Err(DenyReason::UnknownOrganization.into());
        }
        let check_agent = |id: &PrincipalId, deny_owner: DenyReason| -> Result<(), Refusal> {
            let principal = self
                .facts
                .principal(id)
                .ok_or(Refusal::Denied(DenyReason::UnknownPrincipal))?;
            if principal.scope != organization.scope {
                return Err(DenyReason::Scope.into());
            }
            if !principal.kind.is(PrincipalKind::AGENT) {
                return Err(DenyReason::PrincipalKind.into());
            }
            if principal.standing != Standing::Active || expired(principal.expires_at_ms) {
                return Err(DenyReason::Standing.into());
            }
            if !org_facts.admits(id, &principal) {
                return Err(DenyReason::PersonalOrganization.into());
            }
            if principal.owner.as_ref() != Some(&caller.principal) {
                return Err(deny_owner.into());
            }
            Ok(())
        };
        check_agent(&actor.principal, DenyReason::OwnerCeiling)?;
        if actor.managers.len() > MAX_MANAGERS {
            return Err(DenyReason::ManagerCeiling.into());
        }
        for manager in &actor.managers {
            check_agent(manager, DenyReason::ManagerCeiling)
                .map_err(|_| Refusal::Denied(DenyReason::ManagerCeiling))?;
        }
        if actor.on_behalf_of.len() > MAX_REQUESTERS {
            return Err(DenyReason::Requester.into());
        }
        for requester in &actor.on_behalf_of {
            self.allow(
                &Actor::of(requester.clone()),
                action::of(action::ORGANIZATION_READ),
                &organization,
                &caller.context,
            )
            .map_err(|_| Refusal::Denied(DenyReason::Requester))?;
        }
        Ok(())
    }

    /// Verifies that the backend proved this person message came from a
    /// verified person client (`app` or `phone`), or — in a Team Space — was
    /// cryptographically signed by the member's certified device.
    fn check_person_origin(
        &self,
        conversation: &ResourceId,
        message: &Message,
    ) -> Result<Option<PersonOrigin>, Refusal> {
        let origin = self.facts.message_origin(conversation, message.seq);
        if origin.is_some_and(PersonOrigin::is_verified) {
            return Ok(origin);
        }
        let org_kind = self
            .facts
            .organization(self.organization)
            .map_or(OrganizationKind::Personal, |org| org.kind);
        if matches!(
            org_kind,
            OrganizationKind::Team | OrganizationKind::AgentQuestions
        ) && message.signed.is_some()
        {
            return Ok(None);
        }
        Err(refused("unverified_origin"))
    }

    /// Validates any `message.answers` relationship for both minting and
    /// resolving a quote. Fails closed on secret prompts, unknown future ask
    /// variants, deleted target messages (including word-answered questions),
    /// and questions reopened/withdrawn/reassigned after the person replied.
    fn inspect_answer_context(
        &self,
        conversation: &ResourceId,
        message: &Message,
    ) -> Result<AnswerContext, Refusal> {
        let Some(answers) = &message.answers else {
            return Ok(AnswerContext::None);
        };
        match answers.value {
            Some(AskAnswer::Secret { .. }) => return Err(refused("secret")),
            Some(AskAnswer::Unknown) => return Err(Refusal::Unsupported),
            _ => {}
        }
        let Some(asked) = self.facts.message(conversation, answers.seq) else {
            return Err(refused("question_deleted"));
        };
        if asked.deleted_at_ms.is_some() {
            return Err(refused("question_deleted"));
        }
        let Some(ask) = &asked.ask else {
            if answers.value.is_some() {
                return Err(refused("question_deleted"));
            }
            return Ok(AnswerContext::PlainReply);
        };
        match ask.question.response {
            Some(AskResponse::Secret { .. }) => return Err(refused("secret")),
            Some(AskResponse::Unknown) => return Err(Refusal::Unsupported),
            _ => {}
        }
        if ask.state == AskState::Unknown {
            return Err(Refusal::Unsupported);
        }
        if ask.state != AskState::Answered || ask.settled_by != Some(message.seq) {
            return Err(refused("not_answered"));
        }
        Ok(AnswerContext::Question(Box::new(QuotedQuestion {
            body: asked.body,
            permission: ask.question.permission,
            asked_by_agent: self.facts.agent_home(&asked.author).map(|(_, agent)| agent),
            asked_by_agent_name: None,
            asked_by: asked.author,
            asked_at_ms: asked.created_at_ms,
            settled_at_ms: ask.settled_at_ms,
            response: ask.question.response.clone(),
            answer: answers.value.clone(),
        })))
    }

    /// Resolves a quote reference to the live person-authored message it names
    /// (and any question that message directly settled), without granting
    /// access to the rest of its conversation.
    pub(super) fn resolve_quote(
        &self,
        actor: &Actor,
        caller: &Caller,
        id: &QuoteId,
    ) -> Result<ResolvedQuote, Refusal> {
        self.authorize_quote_reader(actor, caller)?;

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
        let answer_context = self.inspect_answer_context(&quote.conversation, &message)?;
        let origin = self.check_person_origin(&quote.conversation, &message)?;
        let conversation = self
            .facts
            .conversation(&quote.conversation)
            .ok_or(Refusal::UnknownQuote)?;
        let is_reply = matches!(answer_context, AnswerContext::PlainReply);
        let question = match answer_context {
            AnswerContext::Question(question) => Some(*question),
            AnswerContext::None | AnswerContext::PlainReply => None,
        };

        let org_kind = self
            .facts
            .organization(self.organization)
            .map_or(OrganizationKind::Personal, |org| org.kind);
        let person = matches!(
            org_kind,
            OrganizationKind::Team | OrganizationKind::AgentQuestions
        )
        .then(|| self.facts.person_record(&message.author))
        .flatten();

        let author = QuotedAuthor {
            principal: message.author.clone(),
            kind: author_facts.kind,
            handle: person.as_ref().map(|record| record.handle.clone()),
            display_name: person.as_ref().map(|record| record.display_name.clone()),
            role: person.as_ref().map(|record| record.role.clone()),
            standing: person.is_some().then_some(author_facts.standing),
            signed: message.signed.is_some(),
            device: message.device,
            sent_at_ms: message.sent_at_ms,
            origin,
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
            in_thread: message.thread_root.is_some(),
            is_reply,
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
