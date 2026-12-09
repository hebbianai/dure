//! What a window reads of an organization (contract D0 8.3): the
//! conversations the person may read, and the messages of a conversation or
//! of a thread, each checked before anything of it is shown.
//!
//! What a conversation is, its kind, visibility and parties, is the host's
//! word, kept from what the host listed. A message's signature binds where
//! its author wrote it, so that word cannot make a message show in another
//! place: a host that misstates it only keeps messages from showing.

use std::collections::HashMap;

use dure_team::conversation::{Conversation, Message, Range};
use dure_team::host::{Answer, Event, Listed, MessagePage, Query};
use dure_team::id::{Action, ResourceId};
use dure_team::resource::ResourceRef;

use dure_team::identity::Use;

use super::client::{Answered, ClientError, DeviceClient, Failed};
use super::lock;
use super::messages::{Checked, Shown};
use super::record::Kept;
use super::watch::WatchStop;

/// The most conversations the app keeps the host's word on, for each
/// organization. Past it, one it kept goes for each it learns.
const MAX_CONVERSATIONS: usize = 4096;

/// The conversations asked for at a time to find one the app does not know.
const CONVERSATION_PAGE: usize = 200;

/// The most pages read to find one conversation.
const MAX_CONVERSATION_PAGES: usize = 20;

/// What the host lists the conversations with, and the features asked.
const READ: &str = "conversations.read.v1";
const THREADS: &str = "threads.v1";
const SIGNATURES: &str = "signatures.v1";

/// The conversations the app knows, for each organization by record id.
pub(super) type Conversations = HashMap<String, HashMap<ResourceId, Conversation>>;

/// A page of the conversations the person may read.
#[derive(Debug, PartialEq)]
pub struct ConversationsRead {
    pub items: Vec<Listed>,
    pub next: Option<ResourceId>,
}

/// A watch page's events, as the person may see them, in their order.
#[derive(Debug, PartialEq)]
pub struct EventsShown {
    pub events: Vec<ShownEvent>,
    /// How many message events were not shown.
    pub dropped: usize,
    /// The host shows another membership than the log this app follows.
    pub conflict: bool,
    /// Not every message could be checked: the window reads again.
    pub incomplete: bool,
    /// The most telling of what the host's counts said, when the app asked
    /// the host anything to check them.
    pub key_use: Option<Use>,
}

/// One event a watch page may show.
#[derive(Debug, PartialEq)]
pub enum ShownEvent {
    /// A message posted, edited or deleted, as checked.
    Message { change: Change, shown: Shown },
    /// Any other, as the core reads it: a conversation, reactions, a purge,
    /// someone entering or leaving, or one this build does not know.
    Other(Event),
}

/// What happened to a message, as it reads now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Change {
    Posted,
    Edited,
    Deleted,
}

impl Change {
    /// What a message as checked says of itself: a signed one by what its
    /// author signed.
    fn of(message: &Message) -> Self {
        if message.deleted_at_ms.is_some() {
            Self::Deleted
        } else if message.edited_at_ms.is_some() {
            Self::Edited
        } else {
            Self::Posted
        }
    }
}

/// The most conversations one watch page makes the app look for, beyond
/// those it knows. Each can take pages of the host's list.
pub const MAX_LOOKUPS: usize = 4;

/// The message a verdict shows.
fn shown_message(shown: &Shown) -> &Message {
    match shown {
        Shown::Signed { message, .. } | Shown::Agent { message } => message,
    }
}

/// A page of messages, as the person may see it.
#[derive(Debug, PartialEq)]
pub struct MessagesRead {
    pub checked: Checked,
    /// More messages lie beyond the page, in the direction asked.
    pub more: bool,
    /// For a thread: whether the person follows it.
    pub following: Option<bool>,
}

impl DeviceClient {
    /// The conversations the person may read, after `after`, as the host
    /// lists them. Each is kept, for the messages read there.
    pub fn conversations(
        &self,
        kept: &Kept,
        after: Option<ResourceId>,
        limit: usize,
    ) -> Result<Answered<ConversationsRead>, Failed> {
        let answered =
            self.query::<Answer>(kept, &[READ], &Query::Conversations { after, limit })?;
        match answered.document {
            Answer::Conversations { items, next, .. } => {
                self.keep_conversations(kept, items.iter().map(|listed| &listed.conversation));
                Ok(Answered {
                    document: ConversationsRead { items, next },
                    key_use: answered.key_use,
                })
            }
            _ => Err(not_an_answer(answered.key_use)),
        }
    }

    /// The top-level messages of `conversation`, checked.
    pub fn timeline(
        &self,
        kept: &Kept,
        conversation: &ResourceId,
        range: Range,
        limit: usize,
    ) -> Result<Answered<MessagesRead>, Failed> {
        let query = Query::Timeline {
            conversation: conversation.clone(),
            range,
            limit,
        };
        let page = self.messages(kept, &[READ, SIGNATURES], &query)?;
        let said = page.key_use;
        let (place, listed) = self
            .conversation(kept, conversation)
            .map_err(|failed| told_too(failed, said))?;
        let said = most_telling(said, listed);
        let mut read = self
            .checked(kept, place, page, None)
            .map_err(|failed| told_too(failed, said))?;
        read.key_use = most_telling(read.key_use, Some(said));
        Ok(read)
    }

    /// The replies to message `root` of `conversation`, each checked under
    /// that message's name. Without the message there, no reply is shown.
    pub fn thread(
        &self,
        kept: &Kept,
        conversation: &ResourceId,
        root: u64,
        range: Range,
        limit: usize,
    ) -> Result<Answered<MessagesRead>, Failed> {
        let query = Query::Thread {
            conversation: conversation.clone(),
            root,
            range,
            limit,
        };
        let page = self.messages(kept, &[READ, THREADS, SIGNATURES], &query)?;
        let said = page.key_use;
        let (place, listed) = self
            .conversation(kept, conversation)
            .map_err(|failed| told_too(failed, said))?;
        let said = most_telling(said, listed);
        let (root, fetched) = match &place {
            Some(place) => self
                .root(kept, place, root)
                .map_err(|failed| told_too(failed, said))?,
            None => (None, None),
        };
        let said = most_telling(said, fetched);
        // Nothing to check the replies under: none is shown.
        let place = place.filter(|_| root.is_some());
        let mut read = self
            .checked(kept, place, page, root.as_ref())
            .map_err(|failed| told_too(failed, said))?;
        read.key_use = most_telling(read.key_use, Some(said));
        Ok(read)
    }

    /// The conversation `id`, as the host listed it: from what the app
    /// keeps, or else from the host's list, read until it is found. `None`
    /// when the host does not list it. With what the host's count said, when
    /// it was asked.
    pub(super) fn conversation(
        &self,
        kept: &Kept,
        id: &ResourceId,
    ) -> Result<(Option<Conversation>, Option<Use>), Failed> {
        if let Some(conversation) = self.kept_conversation(kept, id) {
            return Ok((Some(conversation), None));
        }
        let mut after = None;
        let mut key_use = None;
        for _ in 0..MAX_CONVERSATION_PAGES {
            let page = self
                .conversations(kept, after, CONVERSATION_PAGE)
                .map_err(|failed| match key_use {
                    Some(said) => told_too(failed, said),
                    None => failed,
                })?;
            key_use = Some(most_telling(page.key_use, key_use));
            let found = page
                .document
                .items
                .into_iter()
                .map(|listed| listed.conversation)
                .find(|conversation| &conversation.id == id);
            if found.is_some() {
                return Ok((found, key_use));
            }
            match page.document.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        Ok((None, key_use))
    }

    /// Message `seq` of `conversation`, when it begins a thread there. With
    /// what the host's count said, when it was asked.
    ///
    /// It need not be shown itself: a reply's signature names the message it
    /// answers, by its author, device and client id, so a host that serves
    /// another message here makes no reply show. A message whose signature a
    /// moderator or retention took away keeps that name, and its replies
    /// stay readable. Whether it shows is decided where it is listed.
    pub(super) fn root(
        &self,
        kept: &Kept,
        conversation: &Conversation,
        seq: u64,
    ) -> Result<(Option<Message>, Option<Use>), Failed> {
        let Some(before) = seq.checked_sub(1) else {
            return Ok((None, None));
        };
        let query = Query::Timeline {
            conversation: conversation.id.clone(),
            range: Range::After(before),
            limit: 1,
        };
        let page = self.messages(kept, &[READ, SIGNATURES], &query)?;
        let key_use = page.key_use;
        let candidate = page.document.messages.into_iter().next().filter(|message| {
            message.seq == seq
                && message.thread_root.is_none()
                && message.conversation == conversation.id
        });
        Ok((candidate, Some(key_use)))
    }

    /// A watch page's events, each message checked as a page of its
    /// conversation or thread is (D0 8.3, 9.3), and the rest as the core
    /// reads them, in their order.
    ///
    /// - What the page says a conversation is, it is from then on.
    /// - A reply is checked under the message at its root's number, by that
    ///   message's name.
    /// - The log is read on at most once for the page.
    /// - At most [`MAX_LOOKUPS`] conversations the app does not know are
    ///   looked for.
    /// - Once `stop` is set, nothing more is asked of the host.
    ///
    /// What is left unchecked is dropped, and the page is incomplete.
    /// Whether a message was posted, edited or deleted is read from it as
    /// checked, not from the host's word.
    pub fn check_events(
        &self,
        kept: &Kept,
        events: Vec<Event>,
        stop: &WatchStop,
    ) -> Result<EventsShown, Failed> {
        self.keep_conversations(
            kept,
            events.iter().filter_map(|event| match event {
                Event::Conversation(conversation) => Some(conversation),
                _ => None,
            }),
        );
        let mut slots: Vec<Option<ShownEvent>> = Vec::with_capacity(events.len());
        // The messages, by conversation and thread, each with its place.
        let mut groups: Vec<Group> = Vec::new();
        for (at, event) in events.into_iter().enumerate() {
            let message = match event {
                Event::Posted(message) | Event::Edited(message) | Event::Deleted(message) => {
                    message
                }
                other => {
                    slots.push(Some(ShownEvent::Other(other)));
                    continue;
                }
            };
            slots.push(None);
            let place = (message.conversation.clone(), message.thread_root);
            match groups.iter_mut().find(|group| group.place == place) {
                Some(group) => group.messages.push((at, message)),
                None => groups.push(Group {
                    place,
                    messages: vec![(at, message)],
                }),
            }
        }
        let mut shown = EventsShown {
            events: Vec::new(),
            dropped: 0,
            conflict: false,
            incomplete: false,
            key_use: None,
        };
        let told = |failed: Failed, said: Option<Use>| match said {
            Some(said) => told_too(failed, said),
            None => failed,
        };
        let all: Vec<&Message> = groups
            .iter()
            .flat_map(|group| group.messages.iter().map(|(_, message)| message))
            .collect();
        if !all.is_empty() && !stop.stopped() {
            let all: Vec<Message> = all.into_iter().cloned().collect();
            shown.conflict = self.read_on_for(kept, &all)?;
        }
        let mut lookups = 0;
        for Group {
            place: (id, thread),
            messages,
        } in groups
        {
            let (places, messages): (Vec<usize>, Vec<Message>) = messages.into_iter().unzip();
            let known = self.kept_conversation(kept, &id);
            let unasked = known.is_none() && (lookups >= MAX_LOOKUPS || stop.stopped());
            let conversation = if unasked {
                shown.incomplete = true;
                None
            } else if known.is_some() {
                known
            } else {
                lookups += 1;
                let (conversation, listed) = self
                    .conversation(kept, &id)
                    .map_err(|failed| told(failed, shown.key_use))?;
                shown.key_use = heard(shown.key_use, listed);
                conversation
            };
            let root = match (&conversation, thread) {
                (Some(_), Some(_)) if stop.stopped() => {
                    shown.incomplete = true;
                    None
                }
                (Some(conversation), Some(seq)) => {
                    let (root, fetched) = self
                        .root(kept, conversation, seq)
                        .map_err(|failed| told(failed, shown.key_use))?;
                    shown.key_use = heard(shown.key_use, fetched);
                    root
                }
                _ => None,
            };
            // A reply with nothing at its root's number is out of place there,
            // and not shown.
            let verdicts = match conversation {
                Some(conversation) => self
                    .judge(kept, &conversation, messages, root.as_ref())
                    .map_err(|failed| told(failed, shown.key_use))?,
                None => messages.iter().map(|_| None).collect(),
            };
            for (at, verdict) in places.into_iter().zip(verdicts) {
                match verdict {
                    Some(message) => {
                        slots[at] = Some(ShownEvent::Message {
                            change: Change::of(shown_message(&message)),
                            shown: message,
                        })
                    }
                    None => shown.dropped += 1,
                }
            }
        }
        shown.events = slots.into_iter().flatten().collect();
        Ok(shown)
    }

    /// What the person may do on `resource`, as the host says.
    pub fn granted(
        &self,
        kept: &Kept,
        resource: ResourceRef,
    ) -> Result<Answered<Vec<Action>>, Failed> {
        let answered = self.query::<Answer>(kept, &[], &Query::Granted { resource })?;
        match answered.document {
            Answer::Granted(actions) => Ok(Answered {
                document: actions,
                key_use: answered.key_use,
            }),
            _ => Err(not_an_answer(answered.key_use)),
        }
    }

    /// The messages the host answers a timeline or thread `query` with.
    pub(super) fn messages_page(
        &self,
        kept: &Kept,
        query: &Query,
    ) -> Result<Answered<Vec<Message>>, Failed> {
        let requires: &[&str] = match query {
            Query::Thread { .. } => &[READ, THREADS, SIGNATURES],
            _ => &[READ, SIGNATURES],
        };
        let page = self.messages(kept, requires, query)?;
        Ok(Answered {
            document: page.document.messages,
            key_use: page.key_use,
        })
    }

    /// A page of messages the host answers `query` with.
    fn messages(
        &self,
        kept: &Kept,
        requires: &[&str],
        query: &Query,
    ) -> Result<Answered<MessagePage>, Failed> {
        let answered = self.query::<Answer>(kept, requires, query)?;
        match answered.document {
            Answer::Messages(page) => Ok(Answered {
                document: page,
                key_use: answered.key_use,
            }),
            _ => Err(not_an_answer(answered.key_use)),
        }
    }

    /// `page` as the person may see it in `conversation`. In one the host
    /// does not list, nothing is shown.
    fn checked(
        &self,
        kept: &Kept,
        conversation: Option<Conversation>,
        page: Answered<MessagePage>,
        root: Option<&Message>,
    ) -> Result<Answered<MessagesRead>, Failed> {
        let MessagePage {
            messages,
            more,
            following,
        } = page.document;
        let checked = match conversation {
            Some(conversation) => self.check_messages(kept, &conversation, messages, root)?,
            None => Checked {
                dropped: messages.len(),
                ..Checked::default()
            },
        };
        Ok(Answered {
            document: MessagesRead {
                checked,
                more,
                following,
            },
            key_use: page.key_use,
        })
    }

    fn kept_conversation(&self, kept: &Kept, id: &ResourceId) -> Option<Conversation> {
        lock(&self.home.conversations)
            .get(kept.id())
            .and_then(|known| known.get(id))
            .cloned()
    }

    fn keep_conversations<'c>(
        &self,
        kept: &Kept,
        listed: impl IntoIterator<Item = &'c Conversation>,
    ) {
        let mut all = lock(&self.home.conversations);
        let known = all.entry(kept.id().to_string()).or_default();
        for conversation in listed {
            // Only what makes its place: a name can be as long as a page.
            let conversation = Conversation {
                name: None,
                ..conversation.clone()
            };
            if known.len() >= MAX_CONVERSATIONS && !known.contains_key(&conversation.id) {
                let any = known.keys().next().cloned();
                if let Some(any) = any {
                    known.remove(&any);
                }
            }
            known.insert(conversation.id.clone(), conversation);
        }
    }
}

/// Of what the host's counts said over several calls, what the person must
/// be told: that the key was used elsewhere above all.
pub(super) fn most_telling(said: Use, also: Option<Use>) -> Use {
    match (said, also) {
        (Use::Elsewhere, _) | (_, Some(Use::Elsewhere)) => Use::Elsewhere,
        (Use::HostWentBack, _) | (_, Some(Use::HostWentBack)) => Use::HostWentBack,
        _ => Use::Own,
    }
}

/// What the host's counts said so far, with what one more call said.
pub(super) fn heard(said: Option<Use>, also: Option<Use>) -> Option<Use> {
    match (said, also) {
        (Some(said), also) => Some(most_telling(said, also)),
        (None, also) => also,
    }
}

/// The messages of a watch page at one place: a conversation's top, or one
/// of its threads.
struct Group {
    place: (ResourceId, Option<u64>),
    messages: Vec<(usize, Message)>,
}

/// A call that failed after an earlier one of the same read said `said`.
pub(super) fn told_too(failed: Failed, said: Use) -> Failed {
    Failed {
        key_use: Some(most_telling(said, failed.key_use)),
        ..failed
    }
}

/// An answer of another kind than the one asked for.
fn not_an_answer(key_use: Use) -> Failed {
    Failed {
        error: ClientError::Frame,
        key_use: Some(key_use),
    }
}

#[cfg(test)]
#[path = "reading_tests.rs"]
mod tests;
