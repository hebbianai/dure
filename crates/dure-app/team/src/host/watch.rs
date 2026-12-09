//! Watching an organization: what happened since a cursor, as the events
//! the watcher may see (contract 9.3).
//!
//! Every event is decided when it is sent, from the record as it is then.
//! Nothing here remembers what a watcher was allowed before.
//!
//! A page shows a watcher its own events and no trace of anyone else's. The
//! log counts what everyone does, so none of its numbers are in a page: where
//! to go on is in a cursor that only the host can read.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use super::log::{Happened, LogEntry};
use super::{Caller, Host, HostFacts, Refusal};
use crate::admission::CLOCK_SLACK_MS;
use crate::conversation::{Conversation, Message, Reaction};
use crate::frame::Cursor;
use crate::id::{DeviceId, OrgId, PrincipalId, ResourceId};
use crate::names::action;
use crate::policy::{Actor, Context, MAX_PAGE};
use crate::wire::written_bytes;

/// The most events of one page.
pub const MAX_EVENTS: usize = 50;

/// The most bytes the events of one page are written in. With the rest of the
/// page and the frame around it, that is less than a mebibyte.
pub const MAX_EVENTS_BYTES: usize = 1023 * 1024;

/// How old a cursor may be and still be gone on from.
pub const CURSOR_LASTS_MS: i64 = 10 * 60 * 1_000;

/// How long an event may wait for a watcher who reads on page by page. It is
/// time enough to read what ten minutes hold.
const EVENT_WAITS_MS: i64 = 2 * CURSOR_LASTS_MS;

/// Of what time the entries are that a host keeps when something happens at
/// `now_ms`. It drops the oldest, up to the first of these.
///
/// The log has everything after a cursor that is not too old, whoever wrote
/// meanwhile: otherwise a gap would tell a watcher of what they may not see.
/// An entry from later than now was written while the clock was ahead.
pub fn log_keeps(now_ms: i64) -> RangeInclusive<i64> {
    let oldest = now_ms.saturating_sub(EVENT_WAITS_MS + CLOCK_SLACK_MS);
    oldest..=now_ms.saturating_add(CLOCK_SLACK_MS)
}

/// Whose cursor one is. It goes on for nobody else, and nowhere else.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CursorFor<'a> {
    pub organization: &'a OrgId,
    pub principal: &'a PrincipalId,
    pub device: Option<&'a DeviceId>,
}

impl<'a> CursorFor<'a> {
    pub fn caller(organization: &'a OrgId, caller: &'a Caller) -> Self {
        Self {
            organization,
            principal: &caller.principal,
            device: caller.device.as_ref(),
        }
    }
}

/// What a cursor holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CursorAt {
    /// The last entry of the log that was told, or that the watcher may not
    /// see.
    pub seq: u64,
    /// When the cursor was made, or earlier when an event has waited long.
    pub at_ms: i64,
}

/// What makes a host's cursors and reads them again.
///
/// A cursor says nothing to anyone else. An adapter encrypts what it holds
/// under a key of the host, bound to whom it is for, with fresh randomness
/// every time and always at the same length: nobody can tell from two cursors
/// whether anything happened between them. The key lasts no longer than the host
/// runs. One that was put back to an older copy has another log, and opens no
/// cursor of the one before.
pub trait Cursors {
    fn seal(&self, watcher: &CursorFor<'_>, at: CursorAt) -> Cursor;

    /// What `cursor` holds, if this host made it for exactly this watcher. How
    /// old it may be is not decided here.
    fn open(&self, watcher: &CursorFor<'_>, cursor: &Cursor) -> Option<CursorAt>;
}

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
    /// The membership log, or what is kept beside it, has more: a watcher
    /// asks for it ([`Query::Members`]) and checks it, and only what holds
    /// there says who came, who went and who holds which role. It names
    /// nobody, and comes once in a page however much there is.
    ///
    /// [`Query::Members`]: super::Query::Members
    Members,
    /// Something a newer host told of that this build does not know. A
    /// watcher passes over it.
    #[serde(other)]
    Unknown,
}

/// One page of what a watcher is told.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Watched {
    /// Whether the watcher was away: it had no cursor of its own, or one too
    /// old. Whatever it shows, it reads again.
    pub gap: bool,
    pub events: Vec<Event>,
    /// Where to go on from.
    pub cursor: Cursor,
    /// Whether the watcher may see more than this page has.
    pub more: bool,
}

/// What `actor` may see now of what happened since `cursor`: at most `limit`
/// events, and no more than fit in a page.
///
/// Whatever the watcher may not see is passed over on the way to the next
/// event or the newest entry, so it changes nothing in the page.
pub(super) fn watch(
    host: &Host<'_>,
    actor: &Actor,
    caller: &Caller,
    cursor: Option<&Cursor>,
    limit: usize,
) -> Result<Watched, Refusal> {
    let now_ms = caller.context.now_ms;
    let whose = CursorFor::caller(host.organization, caller);
    let seal = |seq, at_ms| host.cursors.seal(&whose, CursorAt { seq, at_ms });
    let lasts = -CLOCK_SLACK_MS..=CURSOR_LASTS_MS;
    let newest = host.facts.log_head();
    let from = cursor
        .and_then(|cursor| host.cursors.open(&whose, cursor))
        .filter(|at| lasts.contains(&now_ms.saturating_sub(at.at_ms)))
        .map(|at| at.seq)
        .filter(|seq| host.keeps_after(*seq, newest));
    let Some(from) = from else {
        return Ok(Watched {
            gap: true,
            events: Vec::new(),
            cursor: seal(newest, now_ms),
            more: false,
        });
    };

    let mut watcher = Watcher {
        host,
        actor,
        context: &caller.context,
        reads: BTreeMap::new(),
        told_members: false,
    };
    let limit = limit.clamp(1, MAX_EVENTS);
    let (mut events, mut bytes) = (Vec::new(), 0_usize);
    let mut told = from;
    let mut waits = None;
    'log: loop {
        let entries = host.facts.log_after(told, MAX_PAGE);
        let to_the_end = entries.len() < MAX_PAGE;
        for entry in entries {
            if let Some(event) = watcher.event(&entry) {
                // One byte stands between two events.
                bytes = bytes.saturating_add(written_bytes(&event) + 1);
                if events.len() == limit || bytes > MAX_EVENTS_BYTES {
                    waits = Some(entry.at_ms);
                    break 'log;
                }
                events.push(event);
            }
            told = entry.seq;
        }
        if to_the_end {
            break;
        }
    }
    if waits.is_some() && events.is_empty() {
        return Err(Refusal::TooLarge);
    }
    // Past this the log may no longer have the event that waits. The watcher
    // may see it, so when the cursor ends tells them of nobody else.
    let until = |at_ms: i64| at_ms.saturating_add(EVENT_WAITS_MS - CURSOR_LASTS_MS);
    let at_ms = waits.map_or(now_ms, |at_ms| until(at_ms).min(now_ms));
    Ok(Watched {
        gap: false,
        events,
        cursor: seal(told, at_ms),
        more: waits.is_some(),
    })
}

impl Host<'_> {
    /// Whether the log has every entry after `seq`. It always does for a
    /// cursor that is not too old ([`log_keeps`]), unless the host's clock was
    /// set or its log began again.
    fn keeps_after(&self, seq: u64, newest: u64) -> bool {
        let next = self.facts.log_after(seq, 1);
        seq == newest || next.first().is_some_and(|entry| entry.seq == seq + 1)
    }
}

struct Watcher<'a> {
    host: &'a Host<'a>,
    actor: &'a Actor,
    context: &'a Context,
    /// Whether the actor may read each conversation met so far: asked once
    /// for one answer, and never kept beyond it.
    reads: BTreeMap<ResourceId, bool>,
    /// Whether this page told of the membership log already.
    told_members: bool,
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

    fn event(&mut self, entry: &LogEntry) -> Option<Event> {
        let facts: &dyn HostFacts = self.host.facts;
        match &entry.happened {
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
            // Who watches may read the organization, and so its log.
            Happened::Members => {
                let first = !std::mem::replace(&mut self.told_members, true);
                first.then_some(Event::Members)
            }
            Happened::Unknown => None,
        }
    }

    fn message(&mut self, conversation: &ResourceId, seq: u64) -> Option<Message> {
        self.reads(conversation)
            .then(|| self.host.facts.message(conversation, seq))
            .flatten()
    }
}
