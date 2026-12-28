//! What a window reads of an organization (contract D0 8.3): the
//! conversations the person may read, and the messages of a conversation or
//! of a thread, each checked before anything of it is shown.
//!
//! What a conversation is, its kind, visibility and parties, is the host's
//! word, kept from what the host listed. A message's signature binds where
//! its author wrote it, so that word cannot make a message show in another
//! place: a host that misstates it only keeps messages from showing.

use std::collections::HashMap;

use dure_team::conversation::{check_called, Conversation, ConversationKind, Message, Range};
use dure_team::host::{
    AgentDelivery, Answer, ChannelMember, ChannelMembersPage, Event, Listed, MessagePage, Query,
    MAX_PAGE_ITEMS,
};
use dure_team::id::{Action, PrincipalId, ResourceId};
use dure_team::resource::ResourceRef;

use dure_team::identity::Use;

use super::client::{Answered, ClientError, DeviceClient, Failed};
use super::held::{Asked, Page, Span};
use super::lock;
use super::messages::{is_for, numbers, Checked, Shown};
use super::pending::{bearing, Refused};
use super::record::Kept;
use super::watch::WatchStop;

/// The most conversations the app keeps the host's word on, for each
/// organization. Past it, one it kept goes for each it learns.
const MAX_CONVERSATIONS: usize = 4096;

/// How many pages of a direct conversation, the newest and those before it,
/// the app reads for a message that verifies before it gives up: at most
/// 150 messages.
pub(super) const GROUND_PAGES: usize = 3;

/// How many direct conversations without a ground one listing reads: the
/// rest wait for a later listing.
pub(super) const GROUND_ASKS: usize = 8;

/// What the host lists the conversations with, and the features asked.
const READ: &str = "conversations.read.v1";
const THREADS: &str = "threads.v1";
const SIGNATURES: &str = "signatures.v1";
/// What the host reads a conversation's messages with, replies among them.
const MESSAGES: &str = "messages.read.v1";
/// What the host says who is in a conversation with.
const MEMBERS: &str = "conversations.members.v1";

/// The conversations the app knows, for each organization by record id.
pub(super) type Conversations = HashMap<String, Known>;

/// The conversations of one organization, each with when it was last used:
/// past the bound, the one used longest ago goes.
#[derive(Debug, Default)]
pub(super) struct Known {
    places: HashMap<ResourceId, (Conversation, u64)>,
    clock: u64,
    /// What reading back a direct conversation without a ground found, for
    /// this run: asked again only once the host lists a newer message there.
    looked: HashMap<ResourceId, Looked>,
}

/// What reading back a direct conversation found: no message that verified.
#[derive(Clone, Copy, Debug)]
struct Looked {
    /// Its newest message's number as listed when it was read.
    last_seq: u64,
    /// Whether it held any message at all.
    any: bool,
}

impl Known {
    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn get(&mut self, id: &ResourceId) -> Option<Conversation> {
        let now = self.tick();
        let (conversation, used) = self.places.get_mut(id)?;
        *used = now;
        Some(conversation.clone())
    }

    fn len(&self) -> usize {
        self.places.len()
    }
}

/// A page of the conversations the person may read.
#[derive(Debug, PartialEq)]
pub struct ConversationsRead {
    pub items: Vec<Listed>,
    pub next: Option<ResourceId>,
    /// Items past what the page may hold, not kept.
    pub dropped: usize,
    /// The conversations the host lists as another place than this app holds:
    /// their kind, visibility or parties changed. What the app holds wins. An
    /// item says what the conversation is as the app holds it, and one the app
    /// can't say that of is not among the items.
    pub conflicting: Vec<Conflicting>,
    /// Direct conversations this app has no ground for, which hold messages
    /// of which none verified: not among the items, and nothing can be
    /// written there (D0 8.3). One with no messages is in neither.
    pub unchecked: Vec<ResourceId>,
    /// Direct conversations without a ground this listing did not read, past
    /// [`GROUND_ASKS`]: not among the items until a later listing reads them.
    pub unasked: usize,
}

/// A conversation that is another place to the host than to this app.
#[derive(Clone, Debug, PartialEq)]
pub struct Conflicting {
    pub id: ResourceId,
    /// As the host tells of it now. Nothing where the host told nothing of
    /// it, and this app's own memory holds it as another place than this
    /// process does.
    pub told: Option<Conversation>,
}

/// Messages of a watch page that were not shown, at one place.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Missing {
    pub conversation: ResourceId,
    pub thread: Option<u64>,
    /// The newest one's number.
    pub seq: u64,
}

/// A watch page's events, as the person may see them, in their order.
#[derive(Debug, PartialEq)]
pub struct EventsShown {
    pub events: Vec<ShownEvent>,
    /// How many message events were not shown.
    pub dropped: usize,
    /// The host shows another membership than the log this app follows.
    pub membership_conflict: bool,
    /// The conversations the host told of as another place than the app
    /// holds: their kind, visibility or parties changed. The event was
    /// dropped, and the app keeps what it held.
    pub conflicting: Vec<Conflicting>,
    /// Where messages were not shown since the check let nothing of them
    /// show: each place once. None while this app's own memory does not
    /// hold, which is told on its own.
    pub missing: Vec<Missing>,
    /// This app's own memory of what it verified does not hold.
    pub memory_broken: bool,
    /// Not every message could be checked: the window reads again.
    pub incomplete: bool,
    /// The most telling of what the host's counts said, when the app asked
    /// the host anything to check them.
    pub key_use: Option<Use>,
}

/// One event a watch page may show.
#[derive(Debug, PartialEq)]
pub enum ShownEvent {
    /// A message posted, edited or deleted, as checked, in the place it was
    /// checked in. A reply comes with the message its thread was checked
    /// under, as that is checked: the window draws it there.
    Message {
        change: Change,
        shown: Shown,
        place: Conversation,
        root: Option<Box<RootShown>>,
    },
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

/// The message a verdict shows.
fn shown_message(shown: &Shown) -> &Message {
    match shown {
        Shown::Signed { message, .. } | Shown::Agent { message } | Shown::Removed { message } => {
            message
        }
    }
}

/// The host may report delivery only for the reader's own checked messages.
/// Keep at most one row per message, including when the host overfills a page.
fn shown_deliveries(
    kept: &Kept,
    checked: &Checked,
    rows: Vec<AgentDelivery>,
) -> Vec<AgentDelivery> {
    let mut by_seq: HashMap<_, _> = rows.into_iter().map(|row| (row.seq, row)).collect();
    checked
        .shown
        .iter()
        .filter_map(|shown| match shown {
            Shown::Signed { message, .. } if message.author == kept.joined().principal => {
                by_seq.remove(&message.seq)
            }
            _ => None,
        })
        .collect()
}

/// A page of messages, as the person may see it.
#[derive(Debug, PartialEq)]
pub struct MessagesRead {
    /// The conversation as this app checked the page in it: its place.
    pub place: Conversation,
    /// For a thread: the message its replies were checked under, as it is
    /// checked itself. A window draws the replies under this one.
    pub root: Option<RootShown>,
    pub checked: Checked,
    pub agent_deliveries: Vec<AgentDelivery>,
    /// More messages lie beyond the page, in the direction asked.
    pub more: bool,
    /// For a thread: whether the person follows it.
    pub following: Option<bool>,
}

/// The message a thread's replies were checked under.
#[derive(Clone, Debug, PartialEq)]
pub enum RootShown {
    /// Checked as a message of the timeline: a person's signed, an agent's,
    /// or one the host says was removed, which names no one.
    Checked(Box<Shown>),
    /// It does not verify, or the memory does not let it show: its replies
    /// are their authors', and it shows only as whose message it was, and
    /// where.
    Unverified { seq: u64, author: PrincipalId },
}

impl RootShown {
    /// `root` as its verdict as a timeline message lets it show: checked,
    /// or only as whose message it was, and where.
    pub(super) fn of(verdict: Option<Shown>, root: &Message) -> Self {
        match verdict {
            Some(shown) => Self::Checked(Box::new(shown)),
            None => Self::Unverified {
                seq: root.seq,
                author: root.author.clone(),
            },
        }
    }
}

impl DeviceClient {
    /// The conversations the person may read, after `after`, as the host
    /// lists them, at most `limit` and a page's worth. Each is kept, for the
    /// messages read there, unless the app holds it as another place: that one
    /// is listed as the app holds it, since it is where a post there goes.
    pub fn conversations(
        &self,
        kept: &Kept,
        after: Option<ResourceId>,
        limit: usize,
    ) -> Result<Answered<ConversationsRead>, Failed> {
        let query = Query::Conversations {
            after,
            limit: most(limit),
        };
        let answered = self.query::<Answer>(kept, &[READ], &query)?;
        match answered.document {
            Answer::Conversations {
                mut items, next, ..
            } => {
                let dropped = cut(&mut items, limit, Keep::Oldest);
                // The host's next is its last one: after a cut, the next page
                // starts after the last one kept.
                let next = match dropped {
                    0 => next,
                    _ => items.last().map(|listed| listed.conversation.id.clone()),
                };
                let conversations = || items.iter().map(|listed| &listed.conversation);
                let conflicting = conflicting_as_told(
                    &self.keep_conversations(kept, conversations())?,
                    conversations(),
                );
                let items = self.as_held(kept, items, &conflicting)?;
                let (grounded, also) = self
                    .grounded(kept, items)
                    .map_err(|failed| told_too(failed, answered.key_use))?;
                let key_use = most_telling(answered.key_use, also);
                Ok(Answered {
                    document: ConversationsRead {
                        items: grounded.items,
                        next,
                        dropped,
                        conflicting,
                        unchecked: grounded.unchecked,
                        unasked: grounded.unasked,
                    },
                    key_use,
                })
            }
            _ => Err(not_an_answer(answered.key_use)),
        }
    }

    /// `items` with each of `conflicting` as this app holds it, and how far
    /// its messages go, which is the host's to say of any. One it holds only
    /// in the memory beside the record is left out: that tells another place
    /// apart, and not which one it was.
    fn as_held(
        &self,
        kept: &Kept,
        items: Vec<Listed>,
        conflicting: &[Conflicting],
    ) -> Result<Vec<Listed>, Failed> {
        let mut listed = Vec::with_capacity(items.len());
        for mut item in items {
            if conflicting
                .iter()
                .any(|each| each.id == item.conversation.id)
            {
                let Some(held) = self.kept_conversation(kept, &item.conversation.id) else {
                    continue;
                };
                // What this process holds may be older than the memory, which
                // another program of the person's can have written since.
                if self.place_differs(kept, &held)? {
                    continue;
                }
                item.conversation = Conversation {
                    last_seq: item.conversation.last_seq,
                    ..held
                };
            }
            listed.push(item);
        }
        Ok(listed)
    }

    /// Of `items`, those this app has a ground for, or that are no direct
    /// conversation (D0 8.3). Another two people's direct conversation is
    /// left out and nothing is said of it. One of the person's without a
    /// ground is read back for a message that verifies: at most
    /// [`GROUND_ASKS`] in one listing, each once a run until the host lists a
    /// newer message there, and none while the memory does not hold, since
    /// it could learn nothing. With the most telling of what the host's
    /// counts said, when it was asked.
    fn grounded(&self, kept: &Kept, items: Vec<Listed>) -> Result<(Grounded, Option<Use>), Failed> {
        let mut grounded = Grounded {
            items: Vec::with_capacity(items.len()),
            unchecked: Vec::new(),
            unasked: 0,
        };
        let person = &kept.joined().principal;
        let holds = self.memory_holds(kept)?;
        let mut said = None;
        let mut asks = GROUND_ASKS;
        for item in items {
            let conversation = &item.conversation;
            if conversation.kind != ConversationKind::Dm {
                grounded.items.push(item);
                continue;
            }
            if !is_for(conversation, person) || !holds {
                continue;
            }
            if self
                .has_ground(kept, conversation)
                .map_err(|failed| told_after(failed, said))?
            {
                grounded.items.push(item);
                continue;
            }
            let any = match self.looked(kept, conversation) {
                Some(looked) => looked.any,
                // The host lists no message there: nothing to read, nor to
                // tell of.
                None if conversation.last_seq == 0 => false,
                None if asks == 0 => {
                    grounded.unasked += 1;
                    continue;
                }
                None => {
                    asks -= 1;
                    let any = match self.look_for_ground(kept, conversation) {
                        Ok(looked) => {
                            said = heard(said, Some(looked.key_use));
                            looked.document
                        }
                        Err(failed) => match says_nothing_of_it(&failed.error) {
                            // The host did not answer, or says only that it
                            // can't now: a later listing reads this one and
                            // the rest.
                            Some(true) => {
                                said = heard(said, failed.key_use);
                                asks = 0;
                                grounded.unasked += 1;
                                continue;
                            }
                            // What it answered of it can't be read, or it
                            // refused it: it holds something this app can't
                            // check.
                            Some(false) => {
                                said = heard(said, failed.key_use);
                                true
                            }
                            // Anything else is the listing's, as from any
                            // other call: the person's removal too.
                            None => return Err(told_after(failed, said)),
                        },
                    };
                    if self
                        .has_ground(kept, conversation)
                        .map_err(|failed| told_after(failed, said))?
                    {
                        grounded.items.push(item);
                        continue;
                    }
                    self.note_looked(kept, conversation, any);
                    any
                }
            };
            if any {
                grounded.unchecked.push(conversation.id.clone());
            }
        }
        Ok((grounded, said))
    }

    /// Reads `conversation` back from its newest message, at most
    /// [`GROUND_PAGES`] pages of [`MAX_PAGE_ITEMS`], until a message there
    /// verifies: the memory then holds its place. Says whether the host
    /// served any message.
    fn look_for_ground(
        &self,
        kept: &Kept,
        conversation: &Conversation,
    ) -> Result<Answered<bool>, Failed> {
        let mut range = Range::Latest;
        let mut any = false;
        let mut said = None;
        for _ in 0..GROUND_PAGES {
            let query = Query::Timeline {
                conversation: conversation.id.clone(),
                range,
                limit: MAX_PAGE_ITEMS,
            };
            let page = self
                .messages(kept, &[READ, SIGNATURES], &query)
                .map_err(|failed| told_after(failed, said))?;
            said = heard(said, Some(page.key_use));
            let MessagePage {
                mut messages, more, ..
            } = page.document;
            any |= !messages.is_empty();
            // No more is checked than was asked for: what is past it is
            // what the next page would read.
            cut(&mut messages, MAX_PAGE_ITEMS, Keep::Newest);
            let lowest = messages.iter().map(|message| message.seq).min();
            let checked = self
                .check_messages(kept, conversation, messages, None)
                .map_err(|failed| told_after(failed, said))?;
            said = heard(said, checked.key_use);
            if !more
                || self
                    .has_ground(kept, conversation)
                    .map_err(|failed| told_after(failed, said))?
            {
                break;
            }
            match lowest {
                Some(lowest) => range = Range::Before(lowest),
                None => break,
            }
        }
        Ok(Answered {
            document: any,
            key_use: said.unwrap_or(Use::Own),
        })
    }

    /// What reading `conversation` back found this run, while the host lists
    /// the same newest message there.
    fn looked(&self, kept: &Kept, conversation: &Conversation) -> Option<Looked> {
        let all = lock(&self.home.conversations);
        let looked = *all.get(kept.id())?.looked.get(&conversation.id)?;
        (looked.last_seq == conversation.last_seq).then_some(looked)
    }

    /// Lets go of what reading back found, for every conversation of
    /// `kept`: a memory begun again reads them again.
    pub(super) fn forget_looked(&self, kept: &Kept) {
        if let Some(known) = lock(&self.home.conversations).get_mut(kept.id()) {
            known.looked.clear();
        }
    }

    /// Keeps what reading `conversation` back found, beside the host's word on
    /// it: the two go together.
    fn note_looked(&self, kept: &Kept, conversation: &Conversation, any: bool) {
        let mut all = lock(&self.home.conversations);
        let Some(known) = all.get_mut(kept.id()) else {
            return;
        };
        if known.places.contains_key(&conversation.id) {
            let looked = Looked {
                last_seq: conversation.last_seq,
                any,
            };
            known.looked.insert(conversation.id.clone(), looked);
        }
    }

    /// Who is in `conversation`, after `after`, as the host says: at most
    /// `limit` and a page's worth, each with the roles of their own rows
    /// there. That is the host's word, which nothing signs (D0 12). One the
    /// app was not listed is not asked about.
    pub fn channel_members(
        &self,
        kept: &Kept,
        conversation: &ResourceId,
        after: Option<PrincipalId>,
        limit: usize,
    ) -> Result<Answered<ChannelMembersPage>, Failed> {
        self.conversation(kept, conversation)?;
        let query = Query::ChannelMembers {
            conversation: conversation.clone(),
            after: after.clone(),
            limit: most(limit),
        };
        let answered = self.query::<Answer>(kept, &[MEMBERS], &query)?;
        match answered.document {
            // A page that does not go on from where it was asked is no
            // answer: a window that pages while `next` is set would ask for
            // ever, or list someone twice.
            Answer::ChannelMembers(page) if !goes_on(after.as_ref(), &page) => {
                Err(not_an_answer(answered.key_use))
            }
            Answer::ChannelMembers(ChannelMembersPage { mut members, next }) => {
                // After a cut, the next page starts after the last one kept.
                let next = match cut(&mut members, limit, Keep::Oldest) {
                    0 => next,
                    _ => members.last().map(|member| member.principal.clone()),
                };
                Ok(Answered {
                    document: ChannelMembersPage { members, next },
                    key_use: answered.key_use,
                })
            }
            _ => Err(not_an_answer(answered.key_use)),
        }
    }

    /// The top-level messages of `conversation`, checked. One the app was
    /// not listed is not read: the window lists the conversations first.
    pub fn timeline(
        &self,
        kept: &Kept,
        conversation: &ResourceId,
        range: Range,
        limit: usize,
    ) -> Result<Answered<MessagesRead>, Failed> {
        let place = self.conversation(kept, conversation)?;
        // How far it had verified, before the host is asked.
        let asked = Asked {
            range,
            recorded: self.verified_highest(kept, conversation.as_str())?,
        };
        let query = Query::Timeline {
            conversation: conversation.clone(),
            range,
            limit: most(limit),
        };
        let page = self.messages(kept, &[READ, SIGNATURES], &query)?;
        let said = page.key_use;
        self.checked(kept, place, page, limit, Under::Top, asked)
            .map_err(|failed| told_too(failed, said))
    }

    /// The replies to message `root` of `conversation`, each checked under
    /// that message's name, and the message itself as it is checked: the
    /// window draws the replies under it. Without a message there, no reply
    /// is shown.
    pub fn thread(
        &self,
        kept: &Kept,
        conversation: &ResourceId,
        root: u64,
        range: Range,
        limit: usize,
    ) -> Result<Answered<MessagesRead>, Failed> {
        let place = self.conversation(kept, conversation)?;
        let asked = Asked {
            range,
            recorded: self.verified_highest(kept, conversation.as_str())?,
        };
        let query = Query::Thread {
            conversation: conversation.clone(),
            root,
            range,
            limit: most(limit),
        };
        let page = self.messages(kept, &[READ, THREADS, SIGNATURES], &query)?;
        let said = page.key_use;
        let (root, fetched) = self
            .root(kept, &place, root)
            .map_err(|failed| told_too(failed, said))?;
        let said = most_telling(said, fetched);
        let mut read = self
            .checked(
                kept,
                place,
                page,
                limit,
                Under::Thread(root.as_ref()),
                asked,
            )
            .map_err(|failed| told_too(failed, said))?;
        read.key_use = most_telling(read.key_use, Some(said));
        Ok(read)
    }

    /// The messages of `conversation`, top-level ones and replies alike, in
    /// their order, checked: each reply under the message at its root's
    /// number, as a thread's are, and the rest as the timeline's. No root
    /// comes with the page: a window draws replies under the root it was
    /// given only from a thread read. A host that does not offer the read
    /// refuses it by its feature.
    pub fn all_messages(
        &self,
        kept: &Kept,
        conversation: &ResourceId,
        range: Range,
        limit: usize,
    ) -> Result<Answered<MessagesRead>, Failed> {
        let place = self.conversation(kept, conversation)?;
        let query = Query::Messages {
            conversation: conversation.clone(),
            range,
            limit: most(limit),
        };
        let page = self.messages(kept, &[MESSAGES, SIGNATURES], &query)?;
        let said = page.key_use;
        let MessagePage {
            mut messages,
            more,
            agent_deliveries,
            ..
        } = page.document;
        let past = cut(&mut messages, limit, Keep::from(range));
        let mut checked = self
            .check_anywhere(kept, &place, messages)
            .map_err(|failed| told_too(failed, said))?;
        checked.dropped += past;
        Ok(Answered {
            key_use: most_telling(said, checked.key_use),
            document: MessagesRead {
                agent_deliveries: shown_deliveries(kept, &checked, agent_deliveries),
                place,
                root: None,
                checked,
                // What was let go of is still there to read.
                more: more || past > 0,
                following: None,
            },
        })
    }

    /// The conversation `id`, as the host listed it to this app, to be read
    /// or written in. The app does not search the host's list for one it was
    /// not shown: a window lists the conversations, page by page, first. A
    /// direct conversation it has no ground for is not one it was shown
    /// (D0 8.3), another two people's neither.
    pub(super) fn conversation(
        &self,
        kept: &Kept,
        id: &ResourceId,
    ) -> Result<Conversation, Failed> {
        let conversation = self
            .kept_conversation(kept, id)
            .ok_or(ClientError::UnknownConversation)?;
        if conversation.kind == ConversationKind::Dm && !self.has_ground(kept, &conversation)? {
            return Err(ClientError::UnknownConversation.into());
        }
        Ok(conversation)
    }

    /// Message `seq` of `conversation`, when it begins a thread there. With
    /// what the host's count said, when it was asked.
    ///
    /// The replies are checked by its name, which no host can make another
    /// message's for a reply's signature. Its number is the host's: so it is
    /// returned to the window as checked, and the window draws the replies
    /// under it, not under what it holds at that number.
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
    /// - What the page says a conversation is, it is from then on, unless the
    ///   app holds it as another place: that is a conflict.
    /// - A message in a conversation the app was not listed is not shown, and
    ///   the page is incomplete: the app looks for no conversation.
    /// - A reply is checked under the message at its root's number, by that
    ///   message's name.
    /// - The log is read on at most once for the page.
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
        self.check_watched(kept, events, stop, true)
    }

    /// As [`Self::check_events`], with whether events may have been missed
    /// before this page (`gap`). With none missed, the watch delivered every
    /// number since the last it delivered: the memory counts them as read.
    pub fn check_watched(
        &self,
        kept: &Kept,
        events: Vec<Event>,
        stop: &WatchStop,
        gap: bool,
    ) -> Result<EventsShown, Failed> {
        let person = &kept.joined().principal;
        let told_of = || {
            events.iter().filter_map(|event| match event {
                Event::Conversation(conversation) => Some(conversation),
                _ => None,
            })
        };
        let conflicting =
            conflicting_as_told(&self.keep_conversations(kept, told_of())?, told_of());
        // Which conversation events tell of another place than the app holds,
        // in this process or in its memory: those reach no window.
        let mut otherwise = Vec::new();
        for event in &events {
            if let Event::Conversation(conversation) = event {
                let here = self
                    .kept_conversation(kept, &conversation.id)
                    .is_some_and(|held| !same_place(&held, conversation));
                otherwise.push(here || self.place_differs(kept, conversation)?);
            }
        }
        let mut otherwise = otherwise.into_iter();
        let mut slots: Vec<Option<ShownEvent>> = Vec::with_capacity(events.len());
        // Direct conversations told of that this app has no ground for yet:
        // a window is told of one once a message of this page gives it one.
        let mut awaiting: Vec<(usize, Conversation)> = Vec::new();
        // The messages, by conversation and thread, each with its place.
        let mut groups: Vec<Group> = Vec::new();
        for (at, event) in events.into_iter().enumerate() {
            // Only a new post tells a number the watch delivered.
            let posted = matches!(event, Event::Posted(_));
            let message = match event {
                Event::Posted(message) | Event::Edited(message) | Event::Deleted(message) => {
                    message
                }
                // A conversation told as another place than the app holds
                // reaches no window.
                Event::Conversation(conversation) => {
                    if otherwise.next().unwrap_or(true) {
                        slots.push(None);
                    } else if conversation.kind == ConversationKind::Dm
                        && !self.has_ground(kept, &conversation)?
                    {
                        slots.push(None);
                        awaiting.push((at, conversation));
                    } else {
                        slots.push(Some(ShownEvent::Other(Event::Conversation(conversation))));
                    }
                    continue;
                }
                other => {
                    // Of another two people's conversation, nothing reaches a
                    // window.
                    let theirs = told_in(&other)
                        .and_then(|id| self.kept_conversation(kept, id))
                        .is_some_and(|conversation| !is_for(&conversation, person));
                    slots.push((!theirs).then_some(ShownEvent::Other(other)));
                    continue;
                }
            };
            slots.push(None);
            let place = (message.conversation.clone(), message.thread_root);
            let delivered = posted.then_some(message.seq);
            match groups.iter_mut().find(|group| group.place == place) {
                Some(group) => {
                    group.delivered.extend(delivered);
                    group.messages.push((at, message));
                }
                None => groups.push(Group {
                    place,
                    messages: vec![(at, message)],
                    delivered: delivered.into_iter().collect(),
                }),
            }
        }
        let mut shown = EventsShown {
            events: Vec::new(),
            dropped: 0,
            membership_conflict: false,
            conflicting,
            missing: Vec::new(),
            memory_broken: false,
            incomplete: false,
            key_use: None,
        };
        let told = |failed: Failed, said: Option<Use>| match said {
            Some(said) => told_too(failed, said),
            None => failed,
        };
        let all: Vec<Message> = groups
            .iter()
            .flat_map(|group| group.messages.iter().map(|(_, message)| message.clone()))
            .collect();
        if !all.is_empty() && !stop.stopped() {
            let (conflict, key_use) = self.read_on_for(kept, &all)?;
            shown.membership_conflict |= conflict;
            shown.key_use = heard(shown.key_use, key_use);
        }
        // What each conversation and thread's messages may show, before the
        // memory has its say.
        let mut judged: Vec<Judged> = Vec::new();
        for Group {
            place: (id, thread),
            messages,
            delivered,
        } in groups
        {
            let (places, messages): (Vec<usize>, Vec<Message>) = messages.into_iter().unzip();
            let seqs = numbers(&messages);
            // Not one the app was listed: it gives up on it, and the window
            // reads again.
            let conversation = self.kept_conversation(kept, &id);
            if conversation.is_none() {
                shown.incomplete = true;
            }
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
            // The root checked as a timeline message: the window is shown it
            // as that, and draws the replies under it. The memory has its say
            // on it with the rest of the page.
            let root_verdicts = match (&conversation, &root) {
                (Some(conversation), Some(root)) => {
                    let (verdicts, conflict, key_use) = self
                        .verdicts(kept, conversation, vec![root.clone()], None)
                        .map_err(|failed| told(failed, shown.key_use))?;
                    shown.membership_conflict |= conflict;
                    shown.key_use = heard(shown.key_use, key_use);
                    Some(verdicts)
                }
                _ => None,
            };
            // A reply with nothing at its root's number is out of place there,
            // and not shown.
            let verdicts = match &conversation {
                Some(conversation) => self
                    .judge(kept, conversation, messages, root.as_ref())
                    .map_err(|failed| told(failed, shown.key_use))?,
                None => messages.iter().map(|_| None).collect(),
            };
            judged.push(Judged {
                conversation,
                thread,
                places: places.into_iter().zip(seqs).collect(),
                verdicts,
                root: root.zip(root_verdicts),
                delivered,
            });
        }
        // What the memory lets show, kept before anything of it is shown:
        // one save for the page, roots and all.
        let (known, unknown): (Vec<Judged>, Vec<Judged>) = judged
            .into_iter()
            .partition(|group| group.conversation.is_some());
        let mut held_in = Vec::with_capacity(known.len());
        let mut pages = Vec::with_capacity(known.len() * 2);
        for Judged {
            conversation,
            thread,
            places,
            verdicts,
            root,
            delivered,
        } in known
        {
            if let Some(conversation) = conversation {
                let (root, root_verdicts) = root.unzip();
                held_in.push((conversation, thread, places, root, root_verdicts.is_some()));
                pages.push((root_verdicts, verdicts, delivered));
            }
        }
        // The direct conversations among them this app has no ground for
        // before this page.
        let mut ungrounded = Vec::new();
        for (conversation, ..) in &held_in {
            if conversation.kind == ConversationKind::Dm
                && !self
                    .has_ground(kept, conversation)
                    .map_err(|failed| told(failed, shown.key_use))?
            {
                ungrounded.push(conversation.id.clone());
            }
        }
        // A root is fetched, not delivered: it reads nothing on. Messages
        // left unchecked are a gap in what the watch delivered.
        let gap = gap || shown.incomplete;
        let remembered = self
            .remembered_watched(
                kept,
                held_in
                    .iter()
                    .zip(pages)
                    .flat_map(
                        |((conversation, ..), (root_verdicts, verdicts, delivered))| {
                            let root = root_verdicts.map(|verdicts| Page {
                                conversation,
                                verdicts,
                                span: None,
                                delivered: Vec::new(),
                            });
                            root.into_iter().chain([Page {
                                conversation,
                                verdicts,
                                span: None,
                                delivered,
                            }])
                        },
                    )
                    .collect(),
                Some(gap),
            )
            .map_err(|failed| told(failed, shown.key_use))?;
        shown.memory_broken |= remembered.broken;
        if remembered.place_conflict {
            for (conversation, ..) in &held_in {
                let named = |each: &Conflicting| each.id == conversation.id;
                if !shown.conflicting.iter().any(named) && self.place_differs(kept, conversation)? {
                    shown.conflicting.push(Conflicting {
                        id: conversation.id.clone(),
                        told: None,
                    });
                }
            }
        }
        // A conversation event awaiting a ground goes to the window once this
        // page gave one.
        let mut announced: Vec<ResourceId> = Vec::new();
        // Events told before the one at each index: a direct conversation
        // this page gave a ground, ahead of its first message.
        let mut before: Vec<(usize, ShownEvent)> = Vec::new();
        for (at, conversation) in awaiting {
            if self
                .has_ground(kept, &conversation)
                .map_err(|failed| told(failed, shown.key_use))?
            {
                announced.push(conversation.id.clone());
                let first = held_in
                    .iter()
                    .filter(|(held, ..)| held.id == conversation.id)
                    .flat_map(|(_, _, places, ..)| places.iter().map(|(at, _)| *at))
                    .min();
                let event = ShownEvent::Other(Event::Conversation(conversation));
                match first {
                    Some(first) if first < at => before.push((first, event)),
                    _ => slots[at] = Some(event),
                }
            }
        }
        let mut remembered = remembered.pages.into_iter();
        for (conversation, thread, places, root, checked_root) in held_in {
            let root_verdict = if checked_root {
                remembered
                    .next()
                    .unwrap_or_default()
                    .into_iter()
                    .next()
                    .flatten()
            } else {
                None
            };
            let root = root.map(|root| Box::new(RootShown::of(root_verdict, &root)));
            let verdicts = remembered.next().unwrap_or_default();
            if ungrounded.contains(&conversation.id) {
                // Still none: nothing of it reaches a window, an agent's post
                // neither, nor is it a gap to read again.
                if !self
                    .has_ground(kept, &conversation)
                    .map_err(|failed| told(failed, shown.key_use))?
                {
                    if is_for(&conversation, person) {
                        shown.dropped += places.len();
                    }
                    continue;
                }
                let first = places.iter().map(|(at, _)| *at).min();
                if let Some(first) = first.filter(|_| !announced.contains(&conversation.id)) {
                    announced.push(conversation.id.clone());
                    let event = Event::Conversation(conversation.clone());
                    before.push((first, ShownEvent::Other(event)));
                }
            }
            let mut missing = None;
            for ((at, seq), verdict) in places.into_iter().zip(verdicts) {
                match verdict {
                    Some(message) => {
                        slots[at] = Some(ShownEvent::Message {
                            change: Change::of(shown_message(&message)),
                            shown: message,
                            place: conversation.clone(),
                            root: root.clone(),
                        })
                    }
                    None => {
                        shown.dropped += 1;
                        // Below it is only the mark retention left.
                        if seq > conversation.purged_through {
                            missing = missing.max(Some(seq));
                        }
                    }
                }
            }
            if let Some(seq) = missing.filter(|_| !shown.memory_broken) {
                shown.missing.push(Missing {
                    conversation: conversation.id.clone(),
                    thread,
                    seq,
                });
            }
        }
        for group in unknown {
            shown.dropped += group.places.len();
        }
        before.sort_by_key(|(at, _)| *at);
        let mut before = before.into_iter().peekable();
        let mut events = Vec::with_capacity(slots.len());
        for (at, slot) in slots.into_iter().enumerate() {
            while let Some((_, event)) = before.next_if(|(first, _)| *first == at) {
                events.push(event);
            }
            events.extend(slot);
        }
        shown.events = events;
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

    /// `page` as the person may see it in `conversation`, at most `limit`
    /// messages and a page's worth: the rest are dropped.
    fn checked(
        &self,
        kept: &Kept,
        conversation: Conversation,
        page: Answered<MessagePage>,
        limit: usize,
        under: Under<'_>,
        asked: Asked,
    ) -> Result<Answered<MessagesRead>, Failed> {
        let MessagePage {
            mut messages,
            more,
            agent_deliveries,
            following,
            ..
        } = page.document;
        let past = cut(&mut messages, limit, Keep::from(asked.range));
        // What was let go of is still there to read.
        let more = more || past > 0;
        let span = |root| Span::read(&messages, root, asked, more, past > 0);
        let (mut checked, root) = match under {
            Under::Top => {
                let span = span(None);
                (
                    self.check_timeline(kept, &conversation, messages, span)?,
                    None,
                )
            }
            Under::Thread(Some(root)) => {
                let span = span(Some(root.seq));
                let (checked, root) =
                    self.check_with_root(kept, &conversation, messages, root, span)?;
                (checked, Some(root))
            }
            // Nothing to check the replies under: none is shown.
            Under::Thread(None) => (
                Checked {
                    dropped: messages.len(),
                    missing: numbers(&messages).into_iter().max(),
                    ..Checked::default()
                },
                None,
            ),
        };
        checked.dropped += past;
        let key_use = most_telling(page.key_use, checked.key_use);
        Ok(Answered {
            document: MessagesRead {
                agent_deliveries: shown_deliveries(kept, &checked, agent_deliveries),
                place: conversation,
                root,
                checked,
                more,
                following,
            },
            key_use,
        })
    }

    pub(super) fn kept_conversation(&self, kept: &Kept, id: &ResourceId) -> Option<Conversation> {
        lock(&self.home.conversations).get_mut(kept.id())?.get(id)
    }

    /// Keeps what makes the place of each of `listed`, and the name the host
    /// lists it by now. One this app holds as another place is a fault: it
    /// keeps what it held. Says which ids those were.
    pub(super) fn keep_conversations<'c>(
        &self,
        kept: &Kept,
        listed: impl IntoIterator<Item = &'c Conversation>,
    ) -> Result<Vec<ResourceId>, Failed> {
        // What the memory beside the record holds stays, after a restart too.
        let mut fresh = Vec::new();
        let mut conflicting = Vec::new();
        for conversation in listed {
            if self.place_differs(kept, conversation)? {
                conflicting.push(conversation.id.clone());
            } else {
                fresh.push(conversation);
            }
        }
        let mut all = lock(&self.home.conversations);
        let known = all.entry(kept.id().to_string()).or_default();
        for conversation in fresh {
            let now = known.tick();
            if let Some((held, used)) = known.places.get_mut(&conversation.id) {
                *used = now;
                if same_place(held, conversation) {
                    held.name = listed_name(conversation);
                    // What retention took only grows: below it, a thread's
                    // first message left empty is its mark, not a take-down.
                    held.purged_through = held.purged_through.max(conversation.purged_through);
                } else {
                    conflicting.push(conversation.id.clone());
                }
                continue;
            }
            let conversation = Conversation {
                name: listed_name(conversation),
                ..conversation.clone()
            };
            if known.len() >= MAX_CONVERSATIONS {
                let oldest = known
                    .places
                    .iter()
                    .min_by_key(|(_, (_, used))| *used)
                    .map(|(id, _)| id.clone());
                if let Some(oldest) = oldest {
                    known.places.remove(&oldest);
                    known.looked.remove(&oldest);
                }
            }
            known
                .places
                .insert(conversation.id.clone(), (conversation, now));
        }
        Ok(conflicting)
    }
}

/// The name the host lists `conversation` by, when it is one a person can
/// read: what an owner's take-down quotes, as the host's word. A host can
/// make one as long as a page, or one that hides what it holds; the app
/// keeps neither, and the prompt gives the channel's id instead.
fn listed_name(conversation: &Conversation) -> Option<String> {
    conversation
        .name
        .clone()
        .filter(|name| check_called(name).is_ok())
}

/// Each of `conflicting` once, as the host told of it last among `told`.
fn conflicting_as_told<'c>(
    conflicting: &[ResourceId],
    told: impl Iterator<Item = &'c Conversation>,
) -> Vec<Conflicting> {
    let mut each: Vec<Conflicting> = Vec::new();
    for conversation in told.filter(|conversation| conflicting.contains(&conversation.id)) {
        let told = Some(conversation.clone());
        match each.iter_mut().find(|known| known.id == conversation.id) {
            Some(known) => known.told = told,
            None => each.push(Conflicting {
                id: conversation.id.clone(),
                told,
            }),
        }
    }
    each
}

/// Whether two are the same place: kind, visibility and parties.
fn same_place(held: &Conversation, listed: &Conversation) -> bool {
    held.kind == listed.kind
        && held.visibility == listed.visibility
        && held.parties == listed.parties
}

/// What a page's messages are: the conversation's top, or the replies under
/// a thread's root, when there is one.
#[derive(Clone, Copy)]
enum Under<'a> {
    Top,
    Thread(Option<&'a Message>),
}

/// The most a page is asked for, and kept of: `limit`, at least one, and no
/// more than an answer holds (D0 9.5: fifty). A page may also end sooner, on
/// its bytes: a window pages on while `more` is true, whatever it holds.
fn most(limit: usize) -> usize {
    limit.clamp(1, MAX_PAGE_ITEMS)
}

/// Which end of a page, oldest first, a cut keeps: the end its range reads
/// from, so what it lets go of is what the next page would read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Keep {
    Oldest,
    Newest,
}

impl From<Range> for Keep {
    fn from(range: Range) -> Self {
        match range {
            // The newest, or those before a point from the newest back.
            Range::Latest | Range::Before(_) => Self::Newest,
            Range::After(_) | Range::Unknown => Self::Oldest,
        }
    }
}

/// Keeps at most [`most`] of `items` at the `keep` end. Says how many it let
/// go: only a host that answered with more than was asked has any.
fn cut<T>(items: &mut Vec<T>, limit: usize, keep: Keep) -> usize {
    let past = items.len().saturating_sub(most(limit));
    match keep {
        Keep::Oldest => items.truncate(items.len() - past),
        Keep::Newest => drop(items.drain(..past)),
    }
    past
}

/// A conversation and thread's messages of a watch page, as judged before
/// the memory has its say.
/// What a listing keeps of its items by the app's own ground.
struct Grounded {
    items: Vec<Listed>,
    unchecked: Vec<ResourceId>,
    unasked: usize,
}

struct Judged {
    conversation: Option<Conversation>,
    thread: Option<u64>,
    /// Where each message is in the page, and its number.
    places: Vec<(usize, u64)>,
    verdicts: Vec<Option<Shown>>,
    /// The thread's root, and its verdict as a timeline message.
    root: Option<(Message, Vec<Option<Shown>>)>,
    /// The numbers the watch delivered in the group.
    delivered: Vec<u64>,
}

/// The messages of a watch page at one place: a conversation's top, or one
/// of its threads.
struct Group {
    place: (ResourceId, Option<u64>),
    messages: Vec<(usize, Message)>,
    /// The numbers of the new posts among them.
    delivered: Vec<u64>,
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

/// A call that failed after an earlier one of the same read said `said`.
pub(super) fn told_too(failed: Failed, said: Use) -> Failed {
    Failed {
        key_use: Some(most_telling(said, failed.key_use)),
        ..failed
    }
}

/// The conversation an event other than a message's or a conversation's
/// tells of.
fn told_in(event: &Event) -> Option<&ResourceId> {
    match event {
        Event::Reacted { conversation, .. }
        | Event::Purged { conversation, .. }
        | Event::Entered { conversation, .. }
        | Event::Left { conversation, .. } => Some(conversation),
        _ => None,
    }
}

/// How a read back's failure bears on its conversation: `Some(true)` when
/// it says nothing of it (no answer, or a host busy, limited, frozen or low
/// on disk), `Some(false)` when the host answered of it what can't be read or
/// refused it, and `None` for what is not the conversation's: this app's own
/// faults, and the person's being gone.
fn says_nothing_of_it(error: &ClientError) -> Option<bool> {
    match error {
        ClientError::Hub(_) => Some(true),
        ClientError::Refused(document) => match bearing(document) {
            Refused::Unjudged => Some(true),
            Refused::Judged => Some(false),
            Refused::Revoked => None,
        },
        ClientError::Frame => Some(false),
        _ => None,
    }
}

/// A call that failed after the earlier ones of the same read said `said`,
/// if any did.
fn told_after(failed: Failed, said: Option<Use>) -> Failed {
    match said {
        Some(said) => told_too(failed, said),
        None => failed,
    }
}

/// Whether a page of who is in a conversation goes on from `after`: each
/// member after the one before and after `after`, and its `next`, when it has
/// one, past `after` and not before its last member.
fn goes_on(after: Option<&PrincipalId>, page: &ChannelMembersPage) -> bool {
    let mut last = after;
    for ChannelMember { principal, .. } in &page.members {
        if last.is_some_and(|last| principal <= last) {
            return false;
        }
        last = Some(principal);
    }
    page.next.as_ref().is_none_or(|next| {
        let past = |earlier: Option<&PrincipalId>| earlier.is_none_or(|earlier| next > earlier);
        let last = page.members.last().map(|member| &member.principal);
        past(after) && last.is_none_or(|last| next >= last)
    })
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

#[cfg(test)]
#[path = "ground_tests.rs"]
mod ground_tests;
