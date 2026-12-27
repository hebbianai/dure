//! Newer versions of a message (#4573): an agent sends its person a file
//! again, and the message says which earlier one it replaces. Both stay as
//! they were written. The versions of one message are one chain, so there is
//! one newest, whichever of them the agent names.

use super::decide::Draft;
use super::post::Posting;
use super::{Change, Refusal};
use crate::conversation::{Conversation, Message, Replaces};
use crate::file::Attachment;
use crate::id::ResourceId;
use crate::policy::Actor;

impl Draft<'_> {
    /// Which message a post carrying `files` replaces, as it is kept: the
    /// newest version of the one it names. Only an agent replaces what it
    /// sent its person itself, and never a question, which is settled or
    /// withdrawn.
    pub(super) fn replaces(
        &self,
        actor: &Actor,
        found: &Conversation,
        posting: &Posting<'_>,
        files: &[Attachment],
    ) -> Result<Option<Replaces>, Refusal> {
        let Some(named) = posting.replaces else {
            return Ok(None);
        };
        let refused = |why: &'static str| Refusal::InvalidReplacement(why.into());
        if posting.thread.is_some() || self.host.asker(found) != Some(&actor.principal) {
            return Err(refused("not_here"));
        }
        if posting.ask.is_some() || posting.answers.is_some() {
            return Err(refused("asks_or_answers"));
        }
        if files.is_empty() {
            return Err(refused("no_file"));
        }
        let named = self.message(&found.id, named)?;
        if named.author != actor.principal {
            return Err(refused("not_own"));
        }
        if named.ask.is_some() {
            return Err(refused("a_question"));
        }
        if named.attachments.is_empty() {
            return Err(refused("carries_no_file"));
        }
        let first = named.replaces.map_or(named.seq, |it| it.first);
        let newest = match self.host.facts.newest_version(&found.id, first) {
            Some(newest) => self.message(&found.id, newest)?,
            None => named,
        };
        Ok(Some(Replaces {
            seq: newest.seq,
            first,
            earlier: newest.replaces.map_or(0, |it| it.earlier).saturating_add(1),
        }))
    }

    /// Makes the version before `gone` the newest again, when `gone` was the
    /// newest and is taken away: a person is never left with only versions
    /// that say a newer one exists.
    pub(super) fn uncover(&mut self, conversation: &ResourceId, gone: &Message) {
        if gone.replaced_by.is_some() {
            return;
        }
        let mut before = gone.replaces;
        while let Some(version) = before {
            let Some(message) = self.host.facts.message(conversation, version.seq) else {
                return;
            };
            if message.deleted_at_ms.is_none() {
                self.changes.push(Change::SetReplacedBy {
                    conversation: conversation.clone(),
                    seq: message.seq,
                    by: None,
                });
                return;
            }
            before = message.replaces;
        }
    }
}
