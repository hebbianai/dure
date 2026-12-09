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
//! The memory is kept beside the record, sealed, and the record counts its
//! saves: an older copy brought back is not this app's memory, and nothing
//! that depends on it is shown as signed. It is saved before anything learned
//! from a page is shown. It keeps no text.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use dure_team::conversation::{Conversation, ConversationKind, Message, Visibility};
use dure_team::id::PrincipalId;
use ring::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};

use super::client::{ClientError, DeviceClient, Failed};
use super::lock;
use super::messages::Shown;
use super::record::{HeldRead, Kept, RecordError};

/// The most messages the memory keeps for one organization. Past it, the
/// one learned first goes; a deleted one stays as where it was.
pub const MAX_HELD_MESSAGES: usize = if cfg!(test) { 6 } else { 30_000 };

/// The most deleted messages it keeps besides: they go only once no
/// message that is not deleted is left to let go of.
pub const MAX_HELD_DELETED: usize = if cfg!(test) { 12 } else { 100_000 };

/// The most conversations whose place it keeps.
pub const MAX_HELD_PLACES: usize = if cfg!(test) { 4 } else { 4_096 };

/// What the memory holds, as it is saved. A field a later version adds
/// reads as empty here.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Held {
    /// By the hash of each message's name.
    messages: BTreeMap<String, HeldMessage>,
    /// Messages whose verified deletion the memory let go of the entry of,
    /// by name: a deletion stays final, where it was.
    deleted: BTreeMap<String, Spot>,
    /// By conversation id.
    places: BTreeMap<String, HeldPlace>,
    /// The next thing learned is the `next`th: the oldest goes first.
    next: u64,
    /// The order things were learned in, rebuilt when read.
    #[serde(skip)]
    order: Order,
}

/// What was learned when, for letting go of the oldest without a scan.
#[derive(Clone, Debug, Default, PartialEq)]
struct Order {
    messages: BTreeMap<u64, String>,
    deleted: BTreeMap<u64, String>,
    places: BTreeMap<u64, String>,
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
    /// The hash of what the newest revision says.
    form: String,
    deleted: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct HeldPlace {
    kind: ConversationKind,
    visibility: Visibility,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parties: Option<[PrincipalId; 2]>,
    at: u64,
}

/// What a message's name is, hashed: its author, the device that posted it
/// and its client id, each with its length.
fn name_of(message: &Message) -> Option<String> {
    let device = message.device.as_ref()?;
    let mut input = Vec::new();
    for part in [
        message.author.as_str(),
        device.as_str(),
        message.client_id.as_str(),
    ] {
        input.extend_from_slice(&(part.len() as u32).to_be_bytes());
        input.extend_from_slice(part.as_bytes());
    }
    Some(hex(digest(&SHA256, &input).as_ref()))
}

/// What one revision of a message says: whether it is deleted, and its text
/// and mentions.
fn form_of(message: &Message, revision: u64) -> String {
    let mut input = Vec::new();
    input.extend_from_slice(&revision.to_be_bytes());
    input.push(u8::from(message.deleted_at_ms.is_some()));
    input.extend_from_slice(&(message.body.len() as u64).to_be_bytes());
    input.extend_from_slice(message.body.as_bytes());
    for mention in &message.mentions {
        input.extend_from_slice(&(mention.as_str().len() as u32).to_be_bytes());
        input.extend_from_slice(mention.as_str().as_bytes());
    }
    hex(digest(&SHA256, &input).as_ref())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether `conversation` is a place this build knows all of.
fn known_place(conversation: &Conversation) -> bool {
    !matches!(conversation.kind, ConversationKind::Unknown)
        && !matches!(conversation.visibility, Visibility::Unknown)
}

impl Held {
    /// Rebuilds the order things were learned in, after a read.
    fn ordered(mut self) -> Self {
        let mut order = Order::default();
        for (name, held) in &self.messages {
            order.messages.insert(held.spot.at, name.clone());
        }
        for (name, spot) in &self.deleted {
            order.deleted.insert(spot.at, name.clone());
        }
        for (id, place) in &self.places {
            order.places.insert(place.at, id.clone());
        }
        self.order = order;
        self
    }

    /// Whether `conversation` is not a place other than the one this app
    /// holds it as. One it does not hold yet is not a fault.
    pub(super) fn place_holds(&self, conversation: &Conversation) -> bool {
        self.places
            .get(conversation.id.as_str())
            .is_none_or(|held| {
                held.kind == conversation.kind
                    && held.visibility == conversation.visibility
                    && held.parties == conversation.parties
            })
    }

    /// Holds `conversation`'s place, once a signed message there was
    /// admitted: a host cannot fill the memory with places of its own.
    fn learn_place(&mut self, conversation: &Conversation) -> bool {
        if !known_place(conversation) || self.places.contains_key(conversation.id.as_str()) {
            return false;
        }
        let at = self.learned();
        let id = conversation.id.as_str().to_owned();
        self.order.places.insert(at, id.clone());
        self.places.insert(
            id,
            HeldPlace {
                kind: conversation.kind,
                visibility: conversation.visibility,
                parties: conversation.parties.clone(),
                at,
            },
        );
        while self.places.len() > MAX_HELD_PLACES {
            let Some((_, id)) = self.order.places.pop_first() else {
                break;
            };
            self.places.remove(&id);
        }
        true
    }

    /// What may be shown of `shown` by what this app holds, learning what is
    /// new. An agent's message is nobody's signed word, and passes.
    fn admit(&mut self, shown: Shown, learned: &mut bool) -> Option<Shown> {
        let Shown::Signed { message, .. } = &shown else {
            return Some(shown);
        };
        let name = name_of(message)?;
        let revision = message
            .signed
            .as_ref()
            .map_or(0, |signed| signed.signature.version.revision);
        let form = form_of(message, revision);
        let deleted = message.deleted_at_ms.is_some();
        let here = |spot: &Spot| {
            spot.conversation == message.conversation.as_str()
                && spot.seq == message.seq
                && spot.thread_root == message.thread_root
        };
        // A deletion whose entry went stays final, where it was: only the
        // deletion itself shows, and only there.
        if let Some(spot) = self.deleted.get(&name) {
            return (deleted && here(spot)).then_some(shown);
        }
        match self.messages.get_mut(&name) {
            Some(held) => {
                let older = revision < held.revision
                    || (revision == held.revision && form != held.form)
                    || (held.deleted && revision != held.revision);
                if !here(&held.spot) || older {
                    return None;
                }
                if revision > held.revision {
                    held.revision = revision;
                    held.form = form;
                    held.deleted = deleted;
                    *learned = true;
                }
                Some(shown)
            }
            None => {
                let at = self.learned();
                self.order.messages.insert(at, name.clone());
                self.messages.insert(
                    name,
                    HeldMessage {
                        spot: Spot {
                            conversation: message.conversation.as_str().to_owned(),
                            seq: message.seq,
                            thread_root: message.thread_root,
                            at,
                        },
                        revision,
                        form,
                        deleted,
                    },
                );
                self.let_go();
                *learned = true;
                Some(shown)
            }
        }
    }

    fn learned(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Keeps the memory within its bounds. The message learned first goes; a
    /// deleted one stays as where it was. Deleted ones go only once no
    /// message that is not deleted is left to let go of.
    fn let_go(&mut self) {
        while self.messages.len() > MAX_HELD_MESSAGES {
            let Some((_, name)) = self.order.messages.pop_first() else {
                break;
            };
            if let Some(held) = self.messages.remove(&name) {
                if held.deleted {
                    self.order.deleted.insert(held.spot.at, name.clone());
                    self.deleted.insert(name, held.spot);
                }
            }
        }
        while self.messages.len() + self.deleted.len() > MAX_HELD_MESSAGES + MAX_HELD_DELETED {
            let live = self
                .order
                .messages
                .iter()
                .find(|(_, name)| self.messages.get(*name).is_some_and(|held| !held.deleted))
                .map(|(at, name)| (*at, name.clone()));
            match live {
                Some((at, name)) => {
                    self.order.messages.remove(&at);
                    self.messages.remove(&name);
                }
                None => {
                    let Some((_, name)) = self.order.deleted.pop_first() else {
                        break;
                    };
                    self.deleted.remove(&name);
                }
            }
        }
    }
}

/// One organization's memory, as this process holds it.
#[derive(Debug, Default)]
pub(super) struct Memory {
    loaded: bool,
    held: Held,
    counter: u64,
    /// The memory beside the record is not this app's: nothing that depends
    /// on it shows as signed.
    tampered: bool,
}

/// The memories, by record id.
pub(super) type Memories = std::collections::HashMap<String, Arc<Mutex<Memory>>>;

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

impl DeviceClient {
    /// What may be shown of `pages`, each a conversation and its messages'
    /// verdicts, by what this app holds of messages it verified before. What
    /// they teach it is saved before this returns: nothing learned is shown
    /// before it is kept.
    pub(super) fn remembered(
        &self,
        kept: &Kept,
        pages: Vec<(&Conversation, Vec<Option<Shown>>)>,
    ) -> Result<Remembered, Failed> {
        let memory = self.memory(kept)?;
        let mut memory = lock(&memory);
        self.load(kept, &mut memory)?;
        if memory.tampered {
            // Agents' messages are nobody's signed word, and do not depend
            // on it.
            let pages = pages
                .into_iter()
                .map(|(_, verdicts)| {
                    verdicts
                        .into_iter()
                        .map(|verdict| verdict.filter(|shown| matches!(shown, Shown::Agent { .. })))
                        .collect()
                })
                .collect();
            return Ok(Remembered {
                pages,
                place_conflict: false,
                broken: true,
            });
        }
        let mut remembered = Remembered::default();
        let mut learned = false;
        for (conversation, verdicts) in pages {
            if !memory.held.place_holds(conversation) {
                remembered.place_conflict = true;
                remembered.pages.push(
                    verdicts
                        .into_iter()
                        .map(|verdict| verdict.filter(|shown| matches!(shown, Shown::Agent { .. })))
                        .collect(),
                );
                continue;
            }
            let mut signed_here = false;
            let shown: Vec<Option<Shown>> = verdicts
                .into_iter()
                .map(|verdict| {
                    let shown = verdict.and_then(|shown| memory.held.admit(shown, &mut learned))?;
                    signed_here |= matches!(shown, Shown::Signed { .. });
                    Some(shown)
                })
                .collect();
            if signed_here {
                learned |= memory.held.learn_place(conversation);
            }
            remembered.pages.push(shown);
        }
        if learned {
            if let Err(failed) = self.save(kept, &mut memory) {
                // What was learned is not kept: read again next time, and
                // nothing of this page shows.
                memory.loaded = false;
                return Err(failed);
            }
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
        Ok(memory.tampered || !memory.held.place_holds(conversation))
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
        Ok(!memory.tampered && !memory.held.place_holds(conversation))
    }

    /// Reads the memory beside the record, once. A save cut short between the
    /// memory and the record is finished first. An error reading it is read
    /// again at the next call.
    fn load(&self, kept: &Kept, memory: &mut Memory) -> Result<(), Failed> {
        if memory.loaded {
            return Ok(());
        }
        let read = self.organizations.held(kept).map_err(ClientError::from)?;
        *memory = Memory::default();
        match read {
            HeldRead::Empty => {}
            HeldRead::Held {
                counter,
                body,
                ahead,
            } => match serde_json::from_str::<Held>(&body) {
                Ok(held) => {
                    if ahead {
                        self.organizations
                            .catch_up_held(kept, counter)
                            .map_err(ClientError::from)?;
                    }
                    memory.held = held.ordered();
                    memory.counter = counter;
                }
                Err(_) => memory.tampered = true,
            },
            HeldRead::Tampered => memory.tampered = true,
        }
        memory.loaded = true;
        Ok(())
    }

    /// Saves the memory as the next save. When another program saved since,
    /// nothing is saved over its memory: the call fails, and the next one
    /// reads it.
    fn save(&self, kept: &Kept, memory: &mut Memory) -> Result<(), Failed> {
        let body = serde_json::to_string(&memory.held)
            .map_err(|_| ClientError::Record(RecordError::Invalid("held")))?;
        match self.organizations.save_held(kept, memory.counter, body) {
            Ok(counter) => {
                memory.counter = counter;
                Ok(())
            }
            Err(error) => Err(ClientError::from(error).into()),
        }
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
