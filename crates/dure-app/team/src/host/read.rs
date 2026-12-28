//! What a principal has read: one mark per conversation, kept on the host
//! so it follows a person across their devices.

use serde::{Deserialize, Serialize};

use super::decide::Draft;
use super::{Change, Host, Refusal, Reply};
use crate::conversation::Conversation;
use crate::id::{PrincipalId, ResourceId};
use crate::names::action;
use crate::notify::NotificationPref;
use crate::policy::Actor;
use crate::retention::Retention;

/// The most mentions counted for one conversation. A client shows more as
/// "that many or more".
pub const MAX_MENTIONS_COUNTED: usize = 100;

/// One conversation in a list, with what its reader has not read yet.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub conversation: Conversation,
    /// The last message the reader has read, or zero.
    pub last_read_seq: u64,
    /// How many messages came after it. One with a newer version is not
    /// counted: that version is what is left to read.
    pub unread: u64,
    /// How many of those name the reader, up to [`MAX_MENTIONS_COUNTED`].
    pub mentions: usize,
    /// What the reader chose to be alerted by here, if they chose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifications: Option<NotificationPref>,
    /// How long messages are kept here, when anything says: the
    /// conversation's own retention, or else the organization's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<Retention>,
}

impl Host<'_> {
    /// A conversation as `reader` lists it.
    pub(super) fn listed(&self, reader: &PrincipalId, conversation: Conversation) -> Listed {
        let last_read_seq = self.facts.last_read(reader, &conversation.id);
        let mentions = self.facts.mentions_after(
            reader,
            &conversation.id,
            last_read_seq,
            MAX_MENTIONS_COUNTED,
        );
        // What retention removed unread is no longer there to read.
        let read_or_gone = last_read_seq.max(conversation.purged_through);
        Listed {
            unread: conversation
                .last_seq
                .saturating_sub(read_or_gone)
                .saturating_sub(self.facts.replaced_after(&conversation.id, read_or_gone)),
            last_read_seq,
            mentions,
            notifications: self.facts.notification_pref(reader, Some(&conversation.id)),
            retention: self.retention(&conversation.id),
            conversation,
        }
    }
}

impl Draft<'_> {
    /// Moves the actor's read mark forward to `seq`, or to the newest
    /// message when `seq` is past it. Whoever may read may say what they
    /// have read.
    pub(super) fn mark_read(
        &mut self,
        actor: &Actor,
        conversation: &ResourceId,
        seq: u64,
    ) -> Result<Reply, Refusal> {
        let found = self.conversation_for(actor, action::CONVERSATION_READ, conversation)?;
        let seq = seq.min(found.last_seq);
        if !self.is_person(&actor.principal) {
            for mut delivery in self.host.facts.message_deliveries(conversation, seq) {
                if delivery.principal == actor.principal
                    && delivery.state == crate::conversation::DeliveryState::Taken
                    && let Some(update) = &mut delivery.update
                    && !update.read
                {
                    update.read = true;
                    self.changes.push(Change::ReviseDelivery(delivery));
                }
            }
        }
        if seq > self.host.facts.last_read(&actor.principal, conversation) {
            self.changes.push(Change::MarkRead {
                principal: actor.principal.clone(),
                conversation: conversation.clone(),
                seq,
            });
        }
        Ok(Reply::Done)
    }

    /// Keeps an author read: whoever had read everything before their own
    /// message has read that too. What was removed unread is not there to
    /// read any more.
    pub(super) fn keep_read(&mut self, author: &PrincipalId, found: &Conversation, seq: u64) {
        let read = self.host.facts.last_read(author, &found.id);
        if read.max(found.purged_through) == found.last_seq {
            self.changes.push(Change::MarkRead {
                principal: author.clone(),
                conversation: found.id.clone(),
                seq,
            });
        }
    }
}
