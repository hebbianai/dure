//! Reactions: one principal's short answer to one message.

use super::asked::Asked;
use super::decide::Draft;
use super::{Change, Refusal, Reply};
use crate::admission::AGENT_REACTIONS;
use crate::conversation::{
    MAX_REACTION_KINDS, MAX_REACTION_KINDS_BY_ONE, MAX_REACTIONS, Reaction, check_reaction,
};
use crate::id::{PrincipalId, ResourceId};
use crate::names::action;

impl Draft<'_> {
    /// Gives the message the actor's reaction, or takes it back. Whoever
    /// may react in the conversation does both; what is already so is left
    /// as it is and writes nothing.
    pub(super) fn react(
        &mut self,
        asked: &Asked,
        conversation: &ResourceId,
        seq: u64,
        emoji: &str,
        on: bool,
    ) -> Result<Reply, Refusal> {
        let actor = &asked.actor;
        // Asked before the message is looked for: whoever may not react
        // here does not learn which messages exist.
        self.allow(
            actor,
            action::REACTION_ADD,
            &self.host.conversation_ref(conversation),
        )?;
        let message = self.message(conversation, seq)?;
        check_reaction(emoji).map_err(|why| Refusal::InvalidReaction(why.into()))?;
        if self.holds_secret(actor, emoji) {
            return Err(Refusal::InvalidReaction("secret".into()));
        }

        let kind = message
            .reactions
            .iter()
            .find(|reaction| reaction.emoji == emoji);
        let given = kind.is_some_and(|reaction| reaction.by.contains(&actor.principal));
        if given == on {
            return Ok(Reply::Done);
        }
        if on {
            let all: usize = message
                .reactions
                .iter()
                .map(|reaction| reaction.by.len())
                .sum();
            let kinds = message.reactions.len();
            // The kinds one person gives, with their agents: as with
            // files, what an agent does here counts with its owner. So
            // nobody uses up the kinds a message carries, however many
            // agents they seat.
            let member = |principal: &PrincipalId| {
                self.host
                    .owner_of(principal)
                    .unwrap_or_else(|| principal.clone())
            };
            let theirs = member(&actor.principal);
            let is_theirs =
                |reaction: &Reaction| reaction.by.iter().any(|giver| member(giver) == theirs);
            let own = message
                .reactions
                .iter()
                .filter(|reaction| is_theirs(reaction))
                .count();
            let one_more_of_theirs = !kind.is_some_and(is_theirs);
            if all >= MAX_REACTIONS
                || (kind.is_none() && kinds >= MAX_REACTION_KINDS)
                || (one_more_of_theirs && own >= MAX_REACTION_KINDS_BY_ONE)
            {
                return Err(Refusal::TooManyReactions);
            }
        }
        // Giving one and taking it back are each a change everyone watching
        // is told of, so an agent does both at its own rate.
        let sender = self.sender(asked)?;
        self.admit_own(&AGENT_REACTIONS, &sender, conversation)?;
        self.changes.push(Change::SetReaction {
            conversation: conversation.clone(),
            seq,
            principal: actor.principal.clone(),
            emoji: emoji.to_string(),
            on,
        });
        Ok(Reply::Done)
    }
}
