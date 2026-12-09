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
//!
//! Names, forms and places are kept as tags of the memory's own key, so the
//! files say neither what a message said nor whom a direct message is
//! between. The memory is kept beside the record as a chain the record
//! holds the end of (`held_files.rs`): an older copy brought back is not
//! this app's memory, and nothing that depends on it is shown as signed.
//! What a page teaches is saved, once, before anything of it is shown.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use dure_team::conversation::{Conversation, ConversationKind, Message, Visibility};
use serde::{Deserialize, Serialize};

use super::client::{ClientError, DeviceClient, Failed};
use super::lock;
use super::messages::Shown;
use super::record::{HeldAt, HeldKey, HeldRead, Kept, RecordError};

/// The most messages that are not deleted the memory keeps for one
/// organization. Past it, the one learned first goes.
pub const MAX_HELD_MESSAGES: usize = if cfg!(test) { 6 } else { 30_000 };

/// The most verified deletions it keeps, in a room of their own: past it,
/// the deletion learned first goes. Deletions never push out a message that
/// is not deleted, nor such messages a deletion.
pub const MAX_HELD_DELETED: usize = if cfg!(test) { 12 } else { 100_000 };

/// The most conversations whose place it keeps.
pub const MAX_HELD_PLACES: usize = if cfg!(test) { 4 } else { 4_096 };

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
}

/// The names and places changed since the last save.
#[derive(Clone, Debug, Default, PartialEq)]
struct Changed {
    messages: BTreeSet<String>,
    deleted: BTreeSet<String>,
    places: BTreeSet<String>,
}

/// What one save changed, as the journal keeps it: each name or place as
/// it is now, or nothing once it went.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Lesson {
    messages: BTreeMap<String, Option<HeldMessage>>,
    deleted: BTreeMap<String, Option<HeldMessage>>,
    places: BTreeMap<String, Option<HeldPlace>>,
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

/// Each field after its length, so that no two inputs read alike.
fn framed<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> Vec<u8> {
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
    let device = message.device.as_ref()?;
    let input = framed([
        message.author.as_str().as_bytes(),
        device.as_str().as_bytes(),
        message.client_id.as_str().as_bytes(),
    ]);
    Some(key.name("name", &input))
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
        self.next = lesson.next;
    }

    /// What changed since the last save, as the journal keeps it.
    fn lesson(&self) -> Option<Lesson> {
        let Changed {
            messages,
            deleted,
            places,
        } = &self.changed;
        if messages.is_empty() && deleted.is_empty() && places.is_empty() {
            return None;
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
            places: places
                .iter()
                .map(|id| (id.clone(), self.places.get(id).cloned()))
                .collect(),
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

    /// Holds `conversation`'s place, once a signed message there was
    /// admitted: a host cannot fill the memory with places of its own.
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
    /// new. An agent's message is nobody's signed word, and passes.
    fn admit(&mut self, key: &HeldKey, shown: Shown) -> Option<Shown> {
        let Shown::Signed { message, .. } = &shown else {
            return Some(shown);
        };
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
            self.messages.remove(&name);
            self.changed.messages.insert(name);
        }
        Some(shown)
    }

    /// Holds a verified deletion, in the deletions' own room.
    fn hold_deleted(&mut self, name: String, spot: Spot, revision: u64, form: String) {
        let at = self.learned();
        self.order.deleted.insert(at, name.clone());
        self.changed.deleted.insert(name.clone());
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
            self.deleted.remove(&name);
            self.changed.deleted.insert(name);
        }
    }

    fn learned(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
}

/// One organization's memory, as this process holds it.
#[derive(Debug, Default)]
pub(super) struct Memory {
    loaded: bool,
    held: Held,
    key: Option<HeldKey>,
    /// Where its chain stands, and its files as this process last read or
    /// wrote them.
    at: HeldAt,
    /// The memory beside the record is not this app's: nothing that depends
    /// on it shows as signed.
    tampered: bool,
}

/// The memories, by record id.
pub(super) type Memories = std::collections::HashMap<String, Arc<Mutex<Memory>>>;

/// One page of a conversation, as judged: each message's verdict.
pub(super) struct Page<'a> {
    pub(super) conversation: &'a Conversation,
    pub(super) verdicts: Vec<Option<Shown>>,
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

/// Only what is nobody's signed word: an agent's message.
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
        let memory = self.memory(kept)?;
        let mut memory = lock(&memory);
        self.load(kept, &mut memory)?;
        let Memory {
            held,
            key: Some(key),
            tampered: false,
            ..
        } = &mut *memory
        else {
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
        let mut remembered = Remembered::default();
        for Page {
            conversation,
            verdicts,
        } in pages
        {
            if !held.place_holds(key, conversation) {
                remembered.place_conflict = true;
                remembered.pages.push(agents_only(verdicts));
                continue;
            }
            let mut signed_here = false;
            let shown: Vec<Option<Shown>> = verdicts
                .into_iter()
                .map(|verdict| {
                    let shown = verdict.and_then(|shown| held.admit(key, shown))?;
                    signed_here |= matches!(shown, Shown::Signed { .. });
                    Some(shown)
                })
                .collect();
            if signed_here {
                held.learn_place(key, conversation);
            }
            remembered.pages.push(shown);
        }
        if let Err(failed) = self.save(kept, &mut memory) {
            // What was learned is not kept: read again next time, and
            // nothing of these pages shows.
            memory.loaded = false;
            return Err(failed);
        }
        Ok(remembered)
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
        self.load(kept, &mut memory)?;
        Ok(match (&memory.key, memory.tampered) {
            (Some(key), false) => !memory.held.place_holds(key, conversation),
            _ => true,
        })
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
        self.load(kept, &mut memory)?;
        Ok(match (&memory.key, memory.tampered) {
            (Some(key), false) => !memory.held.place_holds(key, conversation),
            _ => false,
        })
    }

    /// Reads the memory beside the record, when this process has not, or
    /// its files changed since it read or wrote them: another program saved.
    /// An error reading it is read again at the next call.
    fn load(&self, kept: &Kept, memory: &mut Memory) -> Result<(), Failed> {
        let organizations = &self.organizations;
        if memory.loaded
            && !organizations
                .held_changed(kept, &memory.at)
                .map_err(ClientError::from)?
        {
            return Ok(());
        }
        *memory = Memory::default();
        match organizations.held(kept).map_err(ClientError::from)? {
            HeldRead::Held {
                key,
                base,
                lessons,
                at,
            } => {
                match Held::read(base.as_deref(), &lessons) {
                    Ok(held) => memory.held = held,
                    Err(_) => memory.tampered = true,
                }
                memory.key = Some(key);
                memory.at = at;
            }
            HeldRead::Tampered(at) => {
                memory.tampered = true;
                memory.at = at;
            }
        }
        memory.loaded = true;
        Ok(())
    }

    /// Saves what changed as the next link. When another program saved
    /// since, nothing is saved over its memory: the call fails, and the next
    /// one reads it.
    fn save(&self, kept: &Kept, memory: &mut Memory) -> Result<(), Failed> {
        let Some(lesson) = memory.held.lesson() else {
            return Ok(());
        };
        let Some(key) = &memory.key else {
            return Err(ClientError::Record(RecordError::Invalid("held")).into());
        };
        let invalid = |_| RecordError::Invalid("held");
        let lesson =
            serde_json::to_string(&lesson).map_err(|error| ClientError::from(invalid(error)))?;
        let held = &memory.held;
        let at = self
            .organizations
            .save_held(kept, key, &memory.at, &lesson, || {
                serde_json::to_string(held).map_err(invalid)
            })
            .map_err(ClientError::from)?;
        memory.at = at;
        memory.held.changed = Changed::default();
        Ok(())
    }

    /// This organization's memory in this process, read on first use.
    fn memory(&self, kept: &Kept) -> Result<Arc<Mutex<Memory>>, Failed> {
        let mut all = lock(&self.home.held);
        Ok(Arc::clone(all.entry(kept.id().to_owned()).or_default()))
    }
}

#[cfg(test)]
#[path = "held_tests.rs"]
mod tests;
