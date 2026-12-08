//! Watching an organization: the log's entries after a cursor, as the
//! events the watcher may see.
//!
//! Every event is decided when it is sent, from the record as it is then.
//! Nothing here remembers what a watcher was allowed before.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::log::{Happened, LogEntry};
use super::{Host, HostFacts};
use crate::conversation::{Conversation, Message, Reaction};
use crate::id::{PrincipalId, ResourceId};
use crate::names::action;
use crate::policy::{Actor, Context, MAX_PAGE};

/// How far behind the newest entry a watcher may be and still get every
/// entry. One further behind continues from this many entries before the
/// newest, and is told that it missed some.
pub const MAX_BEHIND: u64 = 1_000;

/// One thing a watcher is told.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "event",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Event {
    /// A conversation as it is now: new to the watcher, or changed.
    Conversation(Conversation),
    /// A message as it is now. One deleted since has no body.
    Posted(Message),
    Edited(Message),
    Deleted(Message),
    /// A message's reactions as they are now. One deleted since has none.
    Reacted {
        conversation: ResourceId,
        seq: u64,
        reactions: Vec<Reaction>,
    },
    /// Every message of the conversation up to `through` is gone: whoever
    /// kept any drops them. Of a thread that goes on, a mark of the first
    /// message is there to be read, with nothing in it.
    Purged {
        conversation: ResourceId,
        through: u64,
    },
    Entered {
        conversation: ResourceId,
        principal: PrincipalId,
    },
    Left {
        conversation: ResourceId,
        principal: PrincipalId,
    },
    /// Something a newer host told of that this build does not know. A
    /// watcher passes over it.
    #[serde(other)]
    Unknown,
}

/// An event, and the log entry it tells of.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    pub seq: u64,
    pub event: Event,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Watched {
    /// Whether entries after the watcher's cursor were passed over: it was
    /// too far behind, or ahead of a log that began again. Whatever it
    /// shows, it reads again.
    pub gap: bool,
    pub events: Vec<Sent>,
    /// The cursor to watch from next.
    pub next: u64,
    /// Whether more entries wait after `next`.
    pub more: bool,
}

/// The events after `after` that `actor` may see now, at most `limit`
/// entries of the log at a time.
pub(super) fn watch(
    host: &Host<'_>,
    actor: &Actor,
    context: &Context,
    after: u64,
    limit: usize,
) -> Watched {
    let head = host.facts.log_head();
    let whole_from = head.saturating_sub(MAX_BEHIND);
    let gap = after > head || after < whole_from;
    let from = if after > head {
        head
    } else {
        after.max(whole_from)
    };
    let limit = limit.clamp(1, MAX_PAGE);
    let mut entries = host.facts.log_after(from, limit + 1);
    let more = entries.len() > limit;
    entries.truncate(limit);
    let next = entries.last().map_or(from, |entry| entry.seq);

    let mut watcher = Watcher {
        host,
        actor,
        context,
        reads: BTreeMap::new(),
    };
    let events = entries
        .iter()
        .filter_map(|entry| watcher.event(entry))
        .collect();
    Watched {
        gap,
        events,
        next,
        more,
    }
}

struct Watcher<'a> {
    host: &'a Host<'a>,
    actor: &'a Actor,
    context: &'a Context,
    /// Whether the actor may read each conversation met so far: asked once
    /// for one answer, and never kept beyond it.
    reads: BTreeMap<ResourceId, bool>,
}

impl Watcher<'_> {
    fn reads(&mut self, conversation: &ResourceId) -> bool {
        if let Some(reads) = self.reads.get(conversation) {
            return *reads;
        }
        let reads = self.host.allows(
            self.actor,
            action::of(action::CONVERSATION_READ),
            &self.host.conversation_ref(conversation),
            self.context,
        );
        self.reads.insert(conversation.clone(), reads);
        reads
    }

    /// Whether an entry about `principal` is about the watcher: itself, or
    /// an agent it owns. A person learns that way that they, or their
    /// agent, lost a conversation they can no longer read.
    fn about(&self, principal: &PrincipalId) -> bool {
        principal == &self.actor.principal
            || self.host.owner_of(principal).as_ref() == Some(&self.actor.principal)
    }

    fn event(&mut self, entry: &LogEntry) -> Option<Sent> {
        let facts: &dyn HostFacts = self.host.facts;
        let event = match &entry.happened {
            Happened::Conversation { conversation } => self
                .reads(conversation)
                .then(|| facts.conversation(conversation))
                .flatten()
                .map(Event::Conversation),
            Happened::Posted { conversation, seq } => {
                self.message(conversation, *seq).map(Event::Posted)
            }
            Happened::Edited { conversation, seq } => {
                self.message(conversation, *seq).map(Event::Edited)
            }
            Happened::Deleted { conversation, seq } => {
                self.message(conversation, *seq).map(Event::Deleted)
            }
            Happened::Reacted { conversation, seq } => {
                self.message(conversation, *seq)
                    .map(|message| Event::Reacted {
                        conversation: message.conversation,
                        seq: message.seq,
                        reactions: message.reactions,
                    })
            }
            Happened::Purged {
                conversation,
                through,
            } => self.reads(conversation).then(|| Event::Purged {
                conversation: conversation.clone(),
                through: *through,
            }),
            Happened::Entered {
                conversation,
                principal,
            } => (self.about(principal) || self.reads(conversation)).then(|| Event::Entered {
                conversation: conversation.clone(),
                principal: principal.clone(),
            }),
            Happened::Left {
                conversation,
                principal,
            } => (self.about(principal) || self.reads(conversation)).then(|| Event::Left {
                conversation: conversation.clone(),
                principal: principal.clone(),
            }),
            Happened::Unknown => None,
        };
        event.map(|event| Sent {
            seq: entry.seq,
            event,
        })
    }

    fn message(&mut self, conversation: &ResourceId, seq: u64) -> Option<Message> {
        self.reads(conversation)
            .then(|| self.host.facts.message(conversation, seq))
            .flatten()
    }
}
