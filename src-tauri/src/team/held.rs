//! What this app remembers of the messages it verified, for as long as it
//! keeps the workspace (contract D0 8.3): each message's name, where it was
//! (conversation, number and thread), the newest revision verified and its
//! form, and the place of every conversation it showed a signed message in.
//!
//! - A message held somewhere else is not shown: it was moved or repeated.
//! - A lower revision, another form at the same revision, or anything at all
//!   after a verified deletion is not shown. A window keeps what it has.
//! - A conversation whose kind, visibility or parties changed is a fault:
//!   nothing there is shown as signed, and the person is told.
//! - Someone this app saw go (D0 4.1): a message of theirs it does not hold
//!   where it is served, above the highest number it had verified in that
//!   conversation when they went, or at a number of a place it had read
//!   past, came after they left, and is not shown. A newer edit or deletion
//!   of what it held when they went is not taken.
//!
//! Names, forms and places are kept as tags of the memory's own key, so the
//! files say neither what a message said nor whom a direct message is
//! between. The memory is kept beside the record as a chain the record
//! holds the end of (`held_files.rs`): an older copy brought back is not
//! this app's memory, and nothing that depends on it is shown as signed.
//! What a page teaches is saved, once, before anything of it is shown.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use dure_team::conversation::{Conversation, ConversationKind, Message, Range, Visibility};
use dure_team::identity::PublicKey;
use serde::{Deserialize, Serialize};

use super::chained::{Body, Chained};
use super::client::{ClientError, DeviceClient, Failed};
use super::lock;
use super::messages::{is_for, Shown};
use super::pending::Own;
use super::record::{Chain, HeldKey, Kept};

/// The rooms as built; tests run them smaller.
const BUILT_MESSAGES: usize = 30_000;
const BUILT_DELETED: usize = 100_000;
const BUILT_PLACES: usize = 4_096;

/// The most messages that are not deleted the memory keeps for one
/// organization. Past it, the one learned first goes.
pub const MAX_HELD_MESSAGES: usize = if cfg!(test) { 6 } else { BUILT_MESSAGES };

/// The most verified deletions it keeps, in a room of their own: past it,
/// the deletion learned first goes. Deletions never push out a message that
/// is not deleted, nor such messages a deletion.
pub const MAX_HELD_DELETED: usize = if cfg!(test) { 12 } else { BUILT_DELETED };

/// The most conversations whose place it keeps, and the most whose highest
/// verified numbers it keeps: past it, the one changed longest ago goes,
/// and counts as a conversation it did not know.
pub const MAX_HELD_PLACES: usize = if cfg!(test) { 4 } else { BUILT_PLACES };

/// The most places (the top level of a conversation, or one thread) whose
/// read numbers it keeps: past it, the one whose numbers changed longest ago
/// goes, and a message there is judged by the mark only.
pub const MAX_HELD_READ: usize = if cfg!(test) { 4 } else { BUILT_PLACES };

/// The most ranges of read numbers kept for one place: past it, the two
/// nearest are joined, and the numbers between count as read.
pub const MAX_READ_RANGES: usize = 32;

/// The most steps of one conversation's highest verified number: past it,
/// a step goes, and the goings it held for take the lower one before it.
const MAX_STEPS: usize = 32;

/// The most people who went whose marks it keeps: past it, the marks of
/// the one who went first go, and their messages fall to the host's order.
pub const MAX_HELD_LEAVERS: usize = 1_024;

/// What the memory holds, as its base keeps it. A field a later version
/// adds reads as empty here.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Held {
    /// Messages that are not deleted, by the tag of each one's name.
    messages: BTreeMap<String, HeldMessage>,
    /// Messages whose deletion was verified, by the tag of each one's name.
    deleted: BTreeMap<String, HeldMessage>,
    /// By conversation id.
    places: BTreeMap<String, HeldPlace>,
    /// By conversation id: the highest number this app verified a message
    /// at there, at any place, as it stood at each going.
    highest: BTreeMap<String, Highest>,
    /// By place: the numbers this app read pages over there.
    read: BTreeMap<String, PlaceRead>,
    /// Who this app saw go, by the tag of their person key. Nothing for
    /// someone already gone at its first reading, or whose marks it let go.
    gone: BTreeMap<String, Noted>,
    /// Whether it took note of who was gone at its first reading.
    gone_known: bool,
    /// How many goings it took note of since.
    goings: u64,
    /// The watch's runs: one ends with each gap.
    watch_run: u64,
    /// The next thing learned is the `next`th: the oldest goes first.
    next: u64,
    /// The order things were learned in, rebuilt when read.
    #[serde(skip)]
    order: Order,
    /// What changed since the last save.
    #[serde(skip)]
    changed: Changed,
}

/// What was learned when, for letting go of the oldest without a scan.
#[derive(Clone, Debug, Default, PartialEq)]
struct Order {
    messages: BTreeMap<u64, String>,
    deleted: BTreeMap<u64, String>,
    places: BTreeMap<u64, String>,
    highest: BTreeMap<u64, String>,
    read: BTreeMap<u64, String>,
    /// Which message is held at each number of each conversation.
    spots: BTreeMap<(String, u64), String>,
    /// Whether anyone noted as gone has marks.
    marked: bool,
    /// The people the log gave as gone when they were last noted.
    noted_from: Option<Vec<PublicKey>>,
}

/// The names and places changed since the last save.
#[derive(Clone, Debug, Default, PartialEq)]
struct Changed {
    messages: BTreeSet<String>,
    deleted: BTreeSet<String>,
    places: BTreeSet<String>,
    highest: BTreeSet<String>,
    read: BTreeSet<String>,
    gone: BTreeSet<String>,
    /// Whom it knows as gone, or how many goings.
    goings: bool,
}

/// What one save changed, as the journal keeps it: each name or place as
/// it is now, or nothing once it went.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Lesson {
    messages: BTreeMap<String, Option<HeldMessage>>,
    deleted: BTreeMap<String, Option<HeldMessage>>,
    places: BTreeMap<String, Option<HeldPlace>>,
    highest: BTreeMap<String, Option<Highest>>,
    read: BTreeMap<String, Option<PlaceRead>>,
    gone: BTreeMap<String, Option<Noted>>,
    gone_known: bool,
    goings: u64,
    watch_run: u64,
    next: u64,
}

/// Where a message was: its conversation, number and thread.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Spot {
    conversation: String,
    seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread_root: Option<u64>,
    at: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct HeldMessage {
    #[serde(flatten)]
    spot: Spot,
    revision: u64,
    /// The tag of what the newest revision says.
    form: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct HeldPlace {
    /// The tag of its kind, visibility and parties.
    place: String,
    at: u64,
}

/// The highest number this app verified a message at in one conversation:
/// each step `[goings, highest]` holds from that count of goings on.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Highest {
    steps: Vec<[u64; 2]>,
    /// How far this app's contiguous reading of the conversation reached: a
    /// number above it is never the mark.
    reach: u64,
    /// The watch run, and the newest number the watch delivered in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    watched: Option<[u64; 2]>,
    at: u64,
}

impl Highest {
    fn now(&self) -> u64 {
        self.steps.last().map_or(0, |step| step[1])
    }

    /// The highest as it stood when the `going`th going was noted.
    fn at_going(&self, going: u64) -> u64 {
        let before = self.steps.partition_point(|step| step[0] < going);
        before.checked_sub(1).map_or(0, |at| self.steps[at][1])
    }

    fn raise(&mut self, goings: u64, number: u64) -> bool {
        if number <= self.now() {
            return false;
        }
        match self.steps.last_mut() {
            Some(last) if last[0] == goings => last[1] = number,
            _ => self.steps.push([goings, number]),
        }
        // Past the bound, the step nearest the one before it goes: the
        // goings it held for take that lower number, and flag more. The
        // newest stays.
        while self.steps.len() > MAX_STEPS {
            let nearest = (1..self.steps.len() - 1)
                .min_by_key(|&at| self.steps[at][1] - self.steps[at - 1][1])
                .unwrap_or(1);
            self.steps.remove(nearest);
        }
        true
    }
}

/// The numbers this app read pages over at one place.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct PlaceRead {
    read: Ranges,
    at: u64,
}

/// Someone this app noted as gone: with marks, or none.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Noted {
    going: Option<Going>,
}

/// Someone this app saw go: the count of goings then, and what the memory
/// had learned by then.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Going {
    going: u64,
    at: u64,
}

/// Sorted, disjoint ranges of numbers, each from and to inclusive.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
struct Ranges(Vec<[u64; 2]>);

impl Ranges {
    fn add(&mut self, from: u64, to: u64) {
        let (mut low, mut high) = (from.min(to), from.max(to));
        let mut kept = Vec::with_capacity(self.0.len() + 1);
        for &[start, end] in &self.0 {
            if end.saturating_add(1) < low || high.saturating_add(1) < start {
                kept.push([start, end]);
            } else {
                low = low.min(start);
                high = high.max(end);
            }
        }
        kept.push([low, high]);
        kept.sort_unstable();
        self.0 = kept;
        // Past the bound, the two nearest are joined: the numbers between
        // count as read, and flag more.
        while self.0.len() > MAX_READ_RANGES {
            let nearest = (0..self.0.len() - 1)
                .min_by_key(|&at| self.0[at + 1][0] - self.0[at][1])
                .unwrap_or(0);
            self.0[nearest][1] = self.0[nearest + 1][1];
            self.0.remove(nearest + 1);
        }
    }

    fn contains(&self, number: u64) -> bool {
        let at = self.0.partition_point(|&[start, _]| start <= number);
        at > 0 && self.0[at - 1][1] >= number
    }
}

/// The key of a place: the top level of a conversation, or one thread.
fn place_key(conversation: &str, root: Option<u64>) -> String {
    format!("{}:{conversation}", root.unwrap_or(0))
}

/// The key of the numbers a gapless watch delivered in a conversation,
/// which count as read at every place there.
fn watched_key(conversation: &str) -> String {
    format!("w:{conversation}")
}

/// Each field after its length, so that no two inputs read alike.
pub(super) fn framed<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> Vec<u8> {
    let mut input = Vec::new();
    for part in parts {
        input.extend_from_slice(&(part.len() as u64).to_be_bytes());
        input.extend_from_slice(part);
    }
    input
}

/// The tag of a message's name: its author, the device that posted it and
/// its client id.
fn name_of(key: &HeldKey, message: &Message) -> Option<String> {
    let own = Own {
        principal: &message.author,
        device: message.device.as_ref()?,
        client_id: &message.client_id,
    };
    Some(key.name("name", &own.input()))
}

/// The tag of what one revision of a message says: whether it is deleted,
/// its text, whom it mentions as the signature reads them (each once, in
/// order), and the signature itself, which covers its times, its device and
/// the head it names.
fn form_of(key: &HeldKey, message: &Message, revision: u64) -> String {
    let revision = revision.to_be_bytes();
    let deleted = [u8::from(message.deleted_at_ms.is_some())];
    let signature = message
        .signed
        .as_ref()
        .map(|signed| signed.signature.value.to_string())
        .unwrap_or_default();
    let mentions: BTreeSet<&str> = message
        .mentions
        .iter()
        .map(|mention| mention.as_str())
        .collect();
    let input = framed(
        [
            &revision[..],
            &deleted[..],
            signature.as_bytes(),
            message.body.as_bytes(),
        ]
        .into_iter()
        .chain(mentions.into_iter().map(str::as_bytes)),
    );
    key.name("form", &input)
}

/// The tag of a person's key.
fn person_of(key: &HeldKey, person: &PublicKey) -> String {
    key.name("person", person.as_bytes())
}

/// The tag of `conversation`'s place.
fn place_of(key: &HeldKey, conversation: &Conversation) -> String {
    let input = serde_json::to_vec(&(
        &conversation.kind,
        &conversation.visibility,
        &conversation.parties,
    ))
    .unwrap_or_default();
    key.name("place", &input)
}

/// Whether `conversation` is a place this build knows all of.
fn known_place(conversation: &Conversation) -> bool {
    !matches!(conversation.kind, ConversationKind::Unknown)
        && !matches!(conversation.visibility, Visibility::Unknown)
}

impl Body for Held {
    const CHAIN: Chain = Chain::Held;

    fn read(base: Option<&str>, lessons: &[String]) -> Result<Self, serde_json::Error> {
        Self::read(base, lessons)
    }

    fn changes(&self) -> Option<Result<String, serde_json::Error>> {
        self.lesson().map(|lesson| serde_json::to_string(&lesson))
    }

    fn saved(&mut self) {
        self.changed = Changed::default();
    }
}

impl Held {
    /// The memory a base and the lessons after it make.
    fn read(base: Option<&str>, lessons: &[String]) -> Result<Self, serde_json::Error> {
        let mut held: Self = match base {
            Some(base) => serde_json::from_str(base)?,
            None => Self::default(),
        };
        for lesson in lessons {
            held.apply(serde_json::from_str(lesson)?);
        }
        Ok(held.ordered())
    }

    fn apply(&mut self, lesson: Lesson) {
        fn set<T>(map: &mut BTreeMap<String, T>, changes: BTreeMap<String, Option<T>>) {
            for (key, value) in changes {
                match value {
                    Some(value) => map.insert(key, value),
                    None => map.remove(&key),
                };
            }
        }
        set(&mut self.messages, lesson.messages);
        set(&mut self.deleted, lesson.deleted);
        set(&mut self.places, lesson.places);
        set(&mut self.highest, lesson.highest);
        set(&mut self.read, lesson.read);
        set(&mut self.gone, lesson.gone);
        self.gone_known = lesson.gone_known;
        self.goings = lesson.goings;
        self.watch_run = lesson.watch_run;
        self.next = lesson.next;
    }

    /// What changed since the last save, as the journal keeps it.
    fn lesson(&self) -> Option<Lesson> {
        let Changed {
            messages,
            deleted,
            places,
            highest,
            read,
            gone,
            goings,
        } = &self.changed;
        if !goings
            && [messages, deleted, places, highest, read, gone]
                .iter()
                .all(|changed| changed.is_empty())
        {
            return None;
        }
        fn now_of<T: Clone>(
            map: &BTreeMap<String, T>,
            keys: &BTreeSet<String>,
        ) -> BTreeMap<String, Option<T>> {
            keys.iter()
                .map(|key| (key.clone(), map.get(key).cloned()))
                .collect()
        }
        let now = |map: &BTreeMap<String, HeldMessage>, names: &BTreeSet<String>| {
            names
                .iter()
                .map(|name| (name.clone(), map.get(name).cloned()))
                .collect()
        };
        Some(Lesson {
            messages: now(&self.messages, messages),
            deleted: now(&self.deleted, deleted),
            places: now_of(&self.places, places),
            highest: now_of(&self.highest, highest),
            read: now_of(&self.read, read),
            gone: now_of(&self.gone, gone),
            gone_known: self.gone_known,
            goings: self.goings,
            watch_run: self.watch_run,
            next: self.next,
        })
    }

    /// Rebuilds the order things were learned in, after a read.
    fn ordered(mut self) -> Self {
        let mut order = Order::default();
        for (name, held) in &self.messages {
            order.messages.insert(held.spot.at, name.clone());
        }
        for (name, held) in &self.deleted {
            order.deleted.insert(held.spot.at, name.clone());
        }
        for (id, place) in &self.places {
            order.places.insert(place.at, id.clone());
        }
        for (id, highest) in &self.highest {
            order.highest.insert(highest.at, id.clone());
        }
        for (key, place) in &self.read {
            order.read.insert(place.at, key.clone());
        }
        for (name, held) in self.messages.iter().chain(&self.deleted) {
            let spot = (held.spot.conversation.clone(), held.spot.seq);
            order.spots.insert(spot, name.clone());
        }
        order.marked = self.gone.values().any(|noted| noted.going.is_some());
        self.order = order;
        self
    }

    /// Whether `conversation` is not a place other than the one this app
    /// holds it as. One it does not hold yet is not a fault.
    fn place_holds(&self, key: &HeldKey, conversation: &Conversation) -> bool {
        self.places
            .get(conversation.id.as_str())
            .is_none_or(|held| held.place == place_of(key, conversation))
    }

    /// Whether the memory holds `conversation` as this very place.
    fn holds_place(&self, key: &HeldKey, conversation: &Conversation) -> bool {
        self.places
            .get(conversation.id.as_str())
            .is_some_and(|held| held.place == place_of(key, conversation))
    }

    /// Holds `conversation`'s place, once a signed message there was
    /// admitted, or its person opened, created or joined it: a host cannot
    /// fill the memory with places of its own.
    fn learn_place(&mut self, key: &HeldKey, conversation: &Conversation) {
        if !known_place(conversation) || self.places.contains_key(conversation.id.as_str()) {
            return;
        }
        let at = self.learned();
        let id = conversation.id.as_str().to_owned();
        self.order.places.insert(at, id.clone());
        self.changed.places.insert(id.clone());
        self.places.insert(
            id,
            HeldPlace {
                place: place_of(key, conversation),
                at,
            },
        );
        while self.places.len() > MAX_HELD_PLACES {
            let Some((_, id)) = self.order.places.pop_first() else {
                break;
            };
            self.places.remove(&id);
            self.changed.places.insert(id);
        }
    }

    /// What may be shown of `shown` by what this app holds, learning what is
    /// new. An agent's message is nobody's signed word, and passes. The
    /// host's word that a message was removed teaches nothing, and passes
    /// only where it is no word against what is held ([`Self::removal_holds`]).
    fn admit(&mut self, key: &HeldKey, shown: Shown) -> Option<Shown> {
        if let Shown::Removed { message } = &shown {
            return self.removal_holds(key, message).then_some(shown);
        }
        let Shown::Signed { message, author } = &shown else {
            return Some(shown);
        };
        // A number no host gives: none is 0, and a reply comes after its
        // root.
        if message.seq == 0 || message.thread_root.is_some_and(|root| message.seq <= root) {
            return None;
        }
        let name = name_of(key, message)?;
        let revision = message
            .signed
            .as_ref()
            .map_or(0, |signed| signed.signature.version.revision);
        let form = form_of(key, message, revision);
        let deleted = message.deleted_at_ms.is_some();
        let here = |spot: &Spot| {
            spot.conversation == message.conversation.as_str()
                && spot.seq == message.seq
                && spot.thread_root == message.thread_root
        };
        // Someone this app saw go.
        let going = self
            .order
            .marked
            .then(|| self.gone.get(&person_of(key, &author.person_key)))
            .flatten()
            .and_then(|noted| noted.going);
        if let Some(going) = going {
            let held = self.deleted.get(&name).or(self.messages.get(&name));
            match held.filter(|held| here(&held.spot)) {
                // What it does not hold there came after they left: when
                // another message is held at its number, when it is above the
                // mark, or where the app had read past.
                None if self.taken_by_another(message, &name)
                    || self.after_they_left(going, message) =>
                {
                    return None
                }
                // A newer edit or deletion of what it held when they went:
                // it keeps what it held.
                Some(held) if held.spot.at <= going.at && revision > held.revision => return None,
                _ => {}
            }
        }
        // A deletion is final, where it was: only the deletion itself shows.
        if let Some(held) = self.deleted.get(&name) {
            let same = here(&held.spot) && held.revision == revision && held.form == form;
            return same.then_some(shown);
        }
        let spot = Spot {
            conversation: message.conversation.as_str().to_owned(),
            seq: message.seq,
            thread_root: message.thread_root,
            at: 0,
        };
        if let Some(held) = self.messages.get(&name) {
            let older =
                revision < held.revision || (revision == held.revision && form != held.form);
            if !here(&held.spot) || older {
                return None;
            }
            if revision > held.revision {
                let at = held.spot.at;
                if deleted {
                    // From the messages' room to the deletions'.
                    self.messages.remove(&name);
                    self.order.messages.remove(&at);
                    self.changed.messages.insert(name.clone());
                    self.hold_deleted(name, spot, revision, form);
                } else if let Some(held) = self.messages.get_mut(&name) {
                    held.revision = revision;
                    held.form = form;
                    self.changed.messages.insert(name);
                }
            }
            return Some(shown);
        }
        if deleted {
            self.hold_deleted(name, spot, revision, form);
            return Some(shown);
        }
        let at = self.learned();
        self.order.messages.insert(at, name.clone());
        self.changed.messages.insert(name.clone());
        self.order
            .spots
            .insert((spot.conversation.clone(), spot.seq), name.clone());
        self.messages.insert(
            name,
            HeldMessage {
                spot: Spot { at, ..spot },
                revision,
                form,
            },
        );
        while self.messages.len() > MAX_HELD_MESSAGES {
            let Some((_, name)) = self.order.messages.pop_first() else {
                break;
            };
            if let Some(held) = self.messages.remove(&name) {
                self.unindex(&name, &held);
            }
            self.changed.messages.insert(name);
        }
        Some(shown)
    }

    /// Whether the host may say `message` was removed: at a number a host
    /// gives, and of the message held live there, or where none is held. Not
    /// of one held deleted, which its author signed and which is final; not
    /// of one held at another number or in another thread; and not at a
    /// number another message holds.
    fn removal_holds(&self, key: &HeldKey, message: &Message) -> bool {
        if message.seq == 0 || message.thread_root.is_some_and(|root| message.seq <= root) {
            return false;
        }
        let Some(name) = name_of(key, message) else {
            // Without a device it names none it holds: only where none is.
            let spot = (message.conversation.as_str().to_owned(), message.seq);
            return !self.order.spots.contains_key(&spot);
        };
        if self.deleted.contains_key(&name) {
            return false;
        }
        let elsewhere = self.messages.get(&name).is_some_and(|held| {
            held.spot.conversation != message.conversation.as_str()
                || held.spot.seq != message.seq
                || held.spot.thread_root != message.thread_root
        });
        !elsewhere && !self.taken_by_another(message, &name)
    }

    /// The message it let go of is no longer held at its number.
    fn unindex(&mut self, name: &str, held: &HeldMessage) {
        let spot = (held.spot.conversation.clone(), held.spot.seq);
        if self
            .order
            .spots
            .get(&spot)
            .is_some_and(|there| there == name)
        {
            self.order.spots.remove(&spot);
        }
    }

    /// Whether another message than `name` is held at `message`'s number in
    /// its conversation: numbers are one message's each.
    fn taken_by_another(&self, message: &Message, name: &str) -> bool {
        let spot = (message.conversation.as_str().to_owned(), message.seq);
        self.order
            .spots
            .get(&spot)
            .is_some_and(|there| there != name)
    }

    /// Whether `message`, by someone who went at `going`, came after they
    /// left: above the highest number this app had verified in its
    /// conversation then, or at a number of its place the app had read
    /// pages over. A conversation it did not know counts as zero; a thread
    /// it had not read is judged by the mark only.
    fn after_they_left(&self, going: Going, message: &Message) -> bool {
        let conversation = message.conversation.as_str();
        let mark = self
            .highest
            .get(conversation)
            .map_or(0, |highest| highest.at_going(going.going));
        let read = [
            place_key(conversation, message.thread_root),
            watched_key(conversation),
        ]
        .iter()
        .any(|key| {
            self.read
                .get(key)
                .is_some_and(|place| place.read.contains(message.seq))
        });
        message.seq > mark || read
    }

    /// Takes note of who has gone, by the tags of their person keys.
    /// Someone already gone at the memory's first reading gets no marks:
    /// for them the host's order and the signed head decide.
    fn note_gone(&mut self, gone: &[String]) {
        let first = !self.gone_known;
        if first {
            self.gone_known = true;
            self.changed.goings = true;
        }
        let new: Vec<&String> = gone
            .iter()
            .filter(|tag| !self.gone.contains_key(*tag))
            .collect();
        if new.is_empty() {
            return;
        }
        let going = (!first).then(|| {
            self.goings += 1;
            self.changed.goings = true;
            Going {
                going: self.goings,
                at: self.next,
            }
        });
        for tag in new {
            self.gone.insert(tag.clone(), Noted { going });
            self.changed.gone.insert(tag.clone());
        }
        // Past the bound, the marks of whoever went first go.
        let mut marked: Vec<(u64, String)> = self
            .gone
            .iter()
            .filter_map(|(tag, noted)| noted.going.map(|going| (going.going, tag.clone())))
            .collect();
        if marked.len() > MAX_HELD_LEAVERS {
            marked.sort_unstable();
            for (_, tag) in marked.drain(..marked.len() - MAX_HELD_LEAVERS) {
                self.gone.insert(tag.clone(), Noted::default());
                self.changed.gone.insert(tag);
            }
        }
        self.order.marked = self.gone.values().any(|noted| noted.going.is_some());
    }

    /// Takes note of a number this app verified a message at in
    /// `conversation`.
    fn note_verified(&mut self, conversation: &str, number: u64) {
        let goings = self.goings;
        let Some(highest) = self.highest.get_mut(conversation) else {
            return;
        };
        // Never past the conversation's contiguous reading: a number learned
        // from a root fetched alone, or a page that does not connect, does
        // not move the mark.
        let number = number.min(highest.reach);
        if highest.raise(goings, number) {
            self.touched(conversation);
        }
    }

    /// Holds `conversation` among those whose reading and highest verified
    /// number it keeps, as changed now. Past the bound, the one changed
    /// longest ago goes, and counts as a conversation it did not know.
    fn touched(&mut self, conversation: &str) {
        let before = self.highest.get(conversation).map(|highest| highest.at);
        let at = self.learned();
        self.highest.entry(conversation.to_owned()).or_default().at = at;
        if let Some(before) = before {
            self.order.highest.remove(&before);
        }
        self.order.highest.insert(at, conversation.to_owned());
        self.changed.highest.insert(conversation.to_owned());
        while self.highest.len() > MAX_HELD_PLACES {
            let Some((_, id)) = self.order.highest.pop_first() else {
                break;
            };
            self.highest.remove(&id);
            self.changed.highest.insert(id);
        }
    }

    /// The conversation's contiguous reading reaches `high` when what was
    /// read over `low` to `high` connects to it; `first` reading of it,
    /// with none yet, starts it.
    fn reach(&mut self, conversation: &str, low: u64, high: u64, first: bool) {
        let Some(highest) = self.highest.get_mut(conversation) else {
            return;
        };
        let connects = if highest.reach == 0 {
            first
        } else {
            low <= highest.reach.saturating_add(1)
        };
        if connects && high > highest.reach {
            highest.reach = high;
            self.touched(conversation);
        }
    }

    /// Takes note of the numbers a watch page delivered in `conversation`:
    /// with no gap before it, everything from the newest the watch delivered
    /// before in this run to the newest now, which counts as read at every
    /// place there, and extends the contiguous reading where it connects.
    fn note_watched(&mut self, conversation: &str, delivered: &[u64]) {
        let (Some(&lowest), Some(&newest)) = (delivered.iter().min(), delivered.iter().max())
        else {
            return;
        };
        let run = self.watch_run;
        let Some(highest) = self.highest.get_mut(conversation) else {
            return;
        };
        // In the same run, every number since the last it delivered.
        let low = match highest.watched {
            Some([watched_run, last]) if watched_run == run => last.saturating_add(1),
            _ => lowest,
        };
        if highest
            .watched
            .is_none_or(|[watched_run, last]| watched_run != run || newest > last)
        {
            highest.watched = Some([run, newest]);
            self.touched(conversation);
        }
        self.add_read(watched_key(conversation), low, newest);
        self.reach(conversation, low, newest, false);
    }

    /// Takes note of a page read over `span` at its place, in a conversation
    /// where something was verified: a host cannot take the places up with
    /// conversations of its own. A page of the top level reads the
    /// conversation on where it connects.
    fn note_read(&mut self, conversation: &str, span: &Span) {
        if !self.highest.contains_key(conversation) {
            return;
        }
        self.add_read(place_key(conversation, span.root), span.low, span.high);
        if span.root.is_none() {
            self.reach(conversation, span.low, span.high, true);
        }
    }

    fn add_read(&mut self, key: String, low: u64, high: u64) {
        let place = self.read.entry(key.clone()).or_default();
        let before = place.read.clone();
        place.read.add(low, high);
        if place.read == before {
            return;
        }
        let was = place.at;
        let at = self.learned();
        if let Some(place) = self.read.get_mut(&key) {
            place.at = at;
        }
        self.order.read.remove(&was);
        self.order.read.insert(at, key.clone());
        self.changed.read.insert(key);
        while self.read.len() > MAX_HELD_READ {
            let Some((_, key)) = self.order.read.pop_first() else {
                break;
            };
            self.read.remove(&key);
            // What the top level or the watch read of a conversation goes
            // with its highest number: it counts as one not known, and
            // flags more.
            let conversation = key.strip_prefix("0:").or_else(|| key.strip_prefix("w:"));
            if let Some(conversation) = conversation {
                if let Some(highest) = self.highest.remove(conversation) {
                    self.order.highest.remove(&highest.at);
                    self.changed.highest.insert(conversation.to_owned());
                }
            }
            self.changed.read.insert(key);
        }
    }

    /// What may be shown of one judged page, learning what it teaches; and
    /// whether its conversation is another place than the one held.
    #[cfg(test)]
    fn remember(&mut self, key: &HeldKey, page: Page<'_>) -> (Vec<Option<Shown>>, bool) {
        let (mut pages, conflict) = self.remember_all(key, vec![page], None);
        (pages.pop().unwrap_or_default(), conflict)
    }

    /// What may be shown of judged pages, learning what they teach, all
    /// judged before any of it counts; and whether a conversation is another
    /// place than the one held. `watch` is a watch page's, with whether a
    /// gap came before it.
    fn remember_all(
        &mut self,
        key: &HeldKey,
        pages: Vec<Page<'_>>,
        watch: Option<bool>,
    ) -> (Vec<Vec<Option<Shown>>>, bool) {
        let mut conflict = false;
        let mut judged = Vec::with_capacity(pages.len());
        for page in pages {
            let Page {
                conversation,
                verdicts,
                span,
                delivered,
            } = page;
            if !self.place_holds(key, conversation) {
                conflict = true;
                judged.push((conversation, agents_only(verdicts), None, Vec::new(), false));
                continue;
            }
            let shown: Vec<Option<Shown>> = verdicts
                .into_iter()
                .map(|verdict| verdict.and_then(|shown| self.admit(key, shown)))
                .collect();
            judged.push((conversation, shown, span, delivered, true));
        }
        // What the pages hold counts only once they are judged: a number one
        // fills in a place read past was judged as missing there.
        let verified = |shown: &[Option<Shown>]| {
            shown
                .iter()
                .flatten()
                .filter_map(|shown| match shown {
                    Shown::Signed { message, .. } => Some(message.seq),
                    Shown::Agent { .. } | Shown::Removed { .. } => None,
                })
                .max()
        };
        for (conversation, shown, _, _, held) in &judged {
            if *held && verified(shown).is_some() {
                let id = conversation.id.as_str();
                if !self.highest.contains_key(id) {
                    self.touched(id);
                }
                self.learn_place(key, conversation);
            }
        }
        if let Some(gap) = watch {
            if gap {
                self.watch_run += 1;
                self.changed.goings = true;
            }
            let mut delivered: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
            for (conversation, _, _, numbers, held) in &judged {
                if *held {
                    delivered
                        .entry(conversation.id.as_str())
                        .or_default()
                        .extend(numbers);
                }
            }
            for (conversation, numbers) in delivered {
                self.note_watched(conversation, &numbers);
            }
        }
        for (conversation, shown, span, _, held) in &judged {
            if !held {
                continue;
            }
            let id = conversation.id.as_str();
            if let Some(span) = span {
                self.note_read(id, span);
            }
            if let Some(highest) = verified(shown) {
                self.note_verified(id, highest);
            }
        }
        (
            judged.into_iter().map(|(_, shown, ..)| shown).collect(),
            conflict,
        )
    }

    /// [`Self::admit`], for tests in other modules.
    #[cfg(test)]
    pub(super) fn admit_for_tests(&mut self, key: &HeldKey, shown: Shown) -> bool {
        self.admit(key, shown).is_some()
    }

    /// Holds a verified deletion, in the deletions' own room.
    fn hold_deleted(&mut self, name: String, spot: Spot, revision: u64, form: String) {
        let at = self.learned();
        self.order.deleted.insert(at, name.clone());
        self.changed.deleted.insert(name.clone());
        self.order
            .spots
            .insert((spot.conversation.clone(), spot.seq), name.clone());
        self.deleted.insert(
            name,
            HeldMessage {
                spot: Spot { at, ..spot },
                revision,
                form,
            },
        );
        while self.deleted.len() > MAX_HELD_DELETED {
            let Some((_, name)) = self.order.deleted.pop_first() else {
                break;
            };
            if let Some(held) = self.deleted.remove(&name) {
                self.unindex(&name, &held);
            }
            self.changed.deleted.insert(name);
        }
    }

    fn learned(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
}

/// One organization's memory, as this process holds it.
pub(super) type Memory = Chained<Held>;

/// The memories, by record id.
pub(super) type Memories = std::collections::HashMap<String, Arc<Mutex<Memory>>>;

/// What the memory holds of one message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Remembering {
    /// It does not hold: it cannot say.
    Broken,
    Unknown,
    /// The revision it verified newest.
    At(u64),
}

/// One page of a conversation, as judged: each message's verdict, and the
/// numbers it was read over when it is a page of a place read in order.
pub(super) struct Page<'a> {
    pub(super) conversation: &'a Conversation,
    pub(super) verdicts: Vec<Option<Shown>>,
    pub(super) span: Option<Span>,
    /// The numbers a watch delivered in it, whatever they showed.
    pub(super) delivered: Vec<u64>,
}

/// The numbers a page of one place was read over: from its lowest message to
/// its highest, at the top level or in the thread of `root`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Span {
    pub(super) root: Option<u64>,
    pub(super) low: u64,
    pub(super) high: u64,
}

/// How a page of one place was asked for: its range, and the highest
/// number this app had verified in the conversation before it went out.
#[derive(Clone, Copy, Debug)]
pub(super) struct Asked {
    pub(super) range: Range,
    pub(super) recorded: u64,
}

impl Span {
    /// The numbers a page of one place, at the top level or under `root`,
    /// was read over: from where it was asked from, or its lowest message,
    /// to where it was asked to, or its highest. A page of the newest, or of
    /// those after a number with no more after, also covers up to the
    /// highest number verified before it was asked for: the host says there
    /// is nothing more there. A page the app had to cut covers no more than
    /// what it kept.
    pub(super) fn read(
        messages: &[Message],
        root: Option<u64>,
        asked: Asked,
        more: bool,
        cut: bool,
    ) -> Option<Self> {
        let lowest = messages.iter().map(|message| message.seq).min();
        let highest = messages.iter().map(|message| message.seq).max();
        let low = match asked.range {
            Range::After(after) => after.checked_add(1),
            _ => lowest,
        };
        let high = match asked.range {
            Range::Before(before) => before.checked_sub(1),
            _ => highest,
        };
        let to_newest = !cut
            && match asked.range {
                Range::Latest => true,
                Range::After(_) => !more,
                Range::Before(_) | Range::Unknown => false,
            };
        let (low, high) = if to_newest {
            // Nothing at all of the newest: none from the first number on.
            let low = low.or((asked.range == Range::Latest).then_some(1));
            (low, Some(high.unwrap_or(0).max(asked.recorded)))
        } else {
            (low, high)
        };
        let (low, high) = (low?, high?);
        (low <= high).then_some(Self { root, low, high })
    }
}

/// Pages of verdicts as the memory lets them show, and why some did not.
#[derive(Debug, Default)]
pub(super) struct Remembered {
    pub(super) pages: Vec<Vec<Option<Shown>>>,
    /// A conversation is another place than the app holds it as.
    pub(super) place_conflict: bool,
    /// This app's own memory beside the record does not hold: a fault here,
    /// not the host's.
    pub(super) broken: bool,
}

/// Only what is nobody's signed word and says nothing of a person's: an
/// agent's message. That one was removed is a word about a person's, which
/// a memory that does not hold there cannot weigh.
fn agents_only(verdicts: Vec<Option<Shown>>) -> Vec<Option<Shown>> {
    verdicts
        .into_iter()
        .map(|verdict| verdict.filter(|shown| matches!(shown, Shown::Agent { .. })))
        .collect()
}

impl DeviceClient {
    /// What may be shown of `pages`, each a conversation and its messages'
    /// verdicts, by what this app holds of messages it verified before. What
    /// they teach it is saved, once for them all, before this returns:
    /// nothing learned is shown before it is kept.
    pub(super) fn remembered(
        &self,
        kept: &Kept,
        pages: Vec<Page<'_>>,
    ) -> Result<Remembered, Failed> {
        self.remembered_watched(kept, pages, None)
    }

    /// As [`Self::remembered`], for a page the watch delivered when `watch`
    /// is given: with whether events may have been missed before it.
    pub(super) fn remembered_watched(
        &self,
        kept: &Kept,
        pages: Vec<Page<'_>>,
        watch: Option<bool>,
    ) -> Result<Remembered, Failed> {
        let memory = self.memory(kept)?;
        let mut memory = lock(&memory);
        memory
            .load(&self.organizations, kept)
            .map_err(ClientError::from)?;
        let first = !memory.body.gone_known;
        // Who has gone, read under the memory's lock, so that a going noted
        // while this call waited is not missed.
        let gone = self.gone_keys(kept, first)?;
        let Some((held, key)) = memory.holding() else {
            // Agents' messages are nobody's signed word, and do not depend
            // on it.
            return Ok(Remembered {
                pages: pages
                    .into_iter()
                    .map(|page| agents_only(page.verdicts))
                    .collect(),
                place_conflict: false,
                broken: true,
            });
        };
        // Who has gone is noted before anything of these pages counts: once
        // for each list, and only once this process read the log.
        if let Some(gone) = gone {
            if held.order.noted_from.as_ref() != Some(&gone) {
                let tags: Vec<String> = gone.iter().map(|person| person_of(key, person)).collect();
                held.note_gone(&tags);
                held.order.noted_from = Some(gone);
            }
        }
        let (pages, place_conflict) = held.remember_all(key, pages, watch);
        let remembered = Remembered {
            pages,
            place_conflict,
            broken: false,
        };
        // What was learned and not kept is read again next time, and nothing
        // of these pages shows.
        memory
            .save(&self.organizations, kept)
            .map_err(ClientError::from)?;
        drop(memory);
        // The person's own messages it now holds: the floors of what the host
        // answered for them go once the memory has as much. Not done now, it
        // is done when the floor is next looked at.
        let principal = &kept.joined().principal;
        let own: Vec<_> = remembered
            .pages
            .iter()
            .flatten()
            .flatten()
            .filter_map(|shown| match shown {
                Shown::Signed { message, .. } if &message.author == principal => {
                    let revision = message
                        .signed
                        .as_ref()
                        .map_or(0, |signed| signed.signature.version.revision);
                    Some((message.client_id.clone(), revision))
                }
                _ => None,
            })
            .collect();
        let _ = self.floors_learned(kept, principal, &own);
        Ok(remembered)
    }

    /// The highest number this app verified a message at in `conversation`,
    /// as its memory holds it now: what a page asked for next is read up to.
    /// Nothing when the memory does not hold.
    pub(super) fn verified_highest(&self, kept: &Kept, conversation: &str) -> Result<u64, Failed> {
        let memory = self.memory(kept)?;
        let mut memory = lock(&memory);
        memory
            .load(&self.organizations, kept)
            .map_err(ClientError::from)?;
        Ok(memory.holding().map_or(0, |(held, _)| {
            held.highest.get(conversation).map_or(0, Highest::now)
        }))
    }

    /// Whether this app's memory of `kept` holds.
    pub(super) fn memory_holds(&self, kept: &Kept) -> Result<bool, Failed> {
        let memory = self.memory(kept)?;
        let mut memory = lock(&memory);
        memory
            .load(&self.organizations, kept)
            .map_err(ClientError::from)?;
        Ok(memory.holding().is_some())
    }

    /// Resets this app's memory of `kept` while it does not hold: what it
    /// remembered of verified messages, leavers' marks and read ranges goes,
    /// and it is learned again from the log and the pages to come. The
    /// changes kept unsent, and the floors of those answered, stay. A memory
    /// that holds has nothing to reset: [`ClientError::MemoryHolds`].
    pub(super) fn reset_memory(&self, kept: &Kept) -> Result<(), Failed> {
        let memory = self.memory(kept)?;
        let mut memory = lock(&memory);
        memory
            .load(&self.organizations, kept)
            .map_err(ClientError::from)?;
        if memory.holding().is_some() {
            return Err(ClientError::MemoryHolds.into());
        }
        self.organizations
            .reset_chain(kept, Chain::Held)
            .map_err(ClientError::from)?;
        *memory = Memory::default();
        drop(memory);
        // What reading back found under the memory that went is read again.
        self.forget_looked(kept);
        Ok(())
    }

    /// What this app's memory holds of `message`: the revision it verified
    /// newest, deleted or not.
    pub(super) fn memory_of(&self, kept: &Kept, message: &Own<'_>) -> Result<Remembering, Failed> {
        let memory = self.memory(kept)?;
        let mut memory = lock(&memory);
        memory
            .load(&self.organizations, kept)
            .map_err(ClientError::from)?;
        Ok(match memory.holding() {
            Some((held, key)) => {
                let name = key.name("name", &message.input());
                match held.messages.get(&name).or(held.deleted.get(&name)) {
                    Some(message) => Remembering::At(message.revision),
                    None => Remembering::Unknown,
                }
            }
            None => Remembering::Broken,
        })
    }

    /// Whether this app holds `conversation` as another place, or its memory
    /// does not hold: either way nothing is signed there.
    pub(super) fn place_is_held_otherwise(
        &self,
        kept: &Kept,
        conversation: &Conversation,
    ) -> Result<bool, Failed> {
        let memory = self.memory(kept)?;
        let mut memory = lock(&memory);
        memory
            .load(&self.organizations, kept)
            .map_err(ClientError::from)?;
        Ok(match memory.holding() {
            Some((held, key)) => !held.place_holds(key, conversation),
            None => true,
        })
    }

    /// Whether this app has its own ground for `conversation` (D0 8.3): its
    /// memory holds it as this very place, learned from a message there it
    /// verified, or from its person's opening, creating or joining it. A
    /// memory that does not hold gives none.
    pub(super) fn has_ground(
        &self,
        kept: &Kept,
        conversation: &Conversation,
    ) -> Result<bool, Failed> {
        // Another two people's is none of this app's, whatever it holds.
        if !is_for(conversation, &kept.joined().principal) {
            return Ok(false);
        }
        let memory = self.memory(kept)?;
        let mut memory = lock(&memory);
        memory
            .load(&self.organizations, kept)
            .map_err(ClientError::from)?;
        Ok(memory
            .holding()
            .is_some_and(|(held, key)| held.holds_place(key, conversation)))
    }

    /// Holds `conversation` as its person made it: opened, created or joined
    /// it. The host gave only the id, or listed what was joined. Nothing is
    /// learned of an id the memory holds already, or by a memory that does
    /// not hold.
    pub(super) fn remember_own_place(
        &self,
        kept: &Kept,
        conversation: &Conversation,
    ) -> Result<(), Failed> {
        let memory = self.memory(kept)?;
        let mut memory = lock(&memory);
        memory
            .load(&self.organizations, kept)
            .map_err(ClientError::from)?;
        let Some((held, key)) = memory.holding() else {
            return Ok(());
        };
        held.learn_place(key, conversation);
        memory
            .save(&self.organizations, kept)
            .map_err(ClientError::from)?;
        Ok(())
    }

    /// Whether this app's memory holds `conversation` as another place. A
    /// memory that does not hold says nothing here: that is told apart.
    pub(super) fn place_differs(
        &self,
        kept: &Kept,
        conversation: &Conversation,
    ) -> Result<bool, Failed> {
        let memory = self.memory(kept)?;
        let mut memory = lock(&memory);
        memory
            .load(&self.organizations, kept)
            .map_err(ClientError::from)?;
        Ok(match memory.holding() {
            Some((held, key)) => !held.place_holds(key, conversation),
            None => false,
        })
    }

    /// This organization's memory in this process, read on first use.
    pub(super) fn memory(&self, kept: &Kept) -> Result<Arc<Mutex<Memory>>, Failed> {
        debug_assert!(!kept.is_joining(), "a join holds no messages");
        let mut all = lock(&self.home.held);
        Ok(Arc::clone(all.entry(kept.id().to_owned()).or_default()))
    }
}

#[cfg(test)]
#[path = "held_tests.rs"]
mod tests;
