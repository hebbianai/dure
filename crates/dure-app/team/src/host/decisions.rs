//! What the person decided for a project, on the host (#2846): they keep
//! the answer they gave on a question's card, or take a decision away, and
//! every agent of the project reads the list before it asks. The rules of
//! what a decision is are [`crate::decision`]'s.

use super::decide::Draft;
use super::{Change, Refusal, Reply};
use crate::ask::{AskState, quoted};
use crate::decision::{Decision, MAX_DECISIONS, answer_line};
use crate::id::ResourceId;
use crate::names::action;
use crate::policy::Actor;

impl Draft<'_> {
    /// Keeps what the person answered on the card of the question at `seq`
    /// as decided for the question's project. A project that has
    /// [`MAX_DECISIONS`] lets its oldest go, and the reply names it.
    pub(super) fn keep_decision(
        &mut self,
        person: &Actor,
        conversation: &ResourceId,
        seq: u64,
    ) -> Result<Reply, Refusal> {
        let (found, message) = self.readable(person, conversation, seq)?;
        let refused = |why: &'static str| Refusal::InvalidDecision(why.into());
        let ask = message
            .ask
            .as_ref()
            .ok_or_else(|| refused("not_a_question"))?;
        if self.host.asker(&found) != Some(&message.author) {
            return Err(refused("not_a_question"));
        }
        // Leave is given each time: nothing decided answers it.
        if ask.question.permission {
            return Err(refused("permission"));
        }
        let project = ask
            .question
            .project
            .clone()
            .ok_or_else(|| refused("no_project"))?;
        // Only an answer the person gave on its card, which still stands:
        // their own words may say more than the question asked.
        if ask.state != AskState::Answered || !self.chosen(conversation, seq, ask) {
            return Err(refused("not_answered_on_its_card"));
        }
        if let Some(kept) = self.host.facts.decision_from(conversation, seq) {
            return Ok(Reply::Decided {
                number: kept.number,
                left: None,
            });
        }
        let answer = ask.settled_by.map(|by| self.message(conversation, by));
        let answer = answer.ok_or_else(|| refused("not_answered_on_its_card"))??;
        let (Some(question), Some(said)) = (quoted(&message.body), answer_line(&answer.body))
        else {
            return Err(refused("empty"));
        };
        let mut kept = self.host.facts.decisions(&project, MAX_DECISIONS);
        let left = (kept.len() >= MAX_DECISIONS).then(|| kept.remove(0));
        if let Some(left) = &left {
            self.changes.push(Change::DropDecision {
                number: left.number,
            });
        }
        let number = self.host.facts.last_decision() + 1;
        self.changes.push(Change::PutDecision(Box::new(Decision {
            number,
            project,
            question,
            answer: said,
            asked_by: message.author.clone(),
            decided_at_ms: ask.settled_at_ms.unwrap_or(answer.created_at_ms),
            conversation: conversation.clone(),
            seq,
        })));
        Ok(Reply::Decided {
            number,
            left: left.map(Box::new),
        })
    }

    /// Takes the decision numbered `number` away. One that is gone already
    /// is done.
    pub(super) fn remove_decision(
        &mut self,
        person: &Actor,
        number: u64,
    ) -> Result<Reply, Refusal> {
        self.allow(
            person,
            action::ORGANIZATION_READ,
            &self.host.organization_ref(),
        )?;
        if self.host.facts.decision(number).is_some() {
            self.changes.push(Change::DropDecision { number });
        }
        Ok(Reply::Done)
    }
}
