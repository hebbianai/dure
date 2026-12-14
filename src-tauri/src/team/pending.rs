//! The changes this device signed and sent that the host has not answered
//! (contract D0 8.1, 9.4), and the floors of those it answered.
//!
//! An app never signs a second, different thing at a revision the host may
//! hold. So a change to a message (a post, an edit or a deletion) is kept
//! before it goes out, sealed whole under this chain's own key. A message is
//! the person's and its client id, which the host keeps for one message of
//! theirs: from whichever of their devices it was posted.
//!
//! - An answer clears it, and leaves a floor: the revision answered, with
//!   the device that posted the message. No change to that message is
//!   signed over a host that shows it at less, and an answered post's client
//!   id stays used. A floor goes as soon as the memory learns the message at
//!   that revision or more; past [`MAX_ANSWERED`], the oldest goes, so that
//!   nothing is ever locked out.
//! - A refusal that judged the change clears it: its revision is free
//!   again. A refusal that says nothing of it (busy, limited, frozen, low on
//!   disk) and a call with no answer keep it: the person is told it is not
//!   sent yet, and trying again sends the same bytes. A post sent again and
//!   then refused keeps its client id used, since the first may be held.
//! - The next change to that message sends it again first, as it went, and
//!   is signed only once the host answered or refused it. Posting other
//!   messages goes on.
//! - A post whose client id the memory already holds names another message,
//!   and is not signed.
//!
//! All of it is a chain of its own (`held_files.rs`): clearing the memory
//! never clears it. Past [`MAX_PENDING`] changes kept, a new change is
//! refused: one kept is never let go of.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use base64::Engine;
use dure_team::conversation::{dm_parties, Conversation, ConversationKind, Visibility};
use dure_team::frame::ToHost;
use dure_team::host::{Command, Reply};
use dure_team::id::{ClientId, DeviceId, PrincipalId, ResourceId};
use dure_team::identity::{Attestation, Use};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::chained::{Body, Chained};
use super::client::{Answered, ClientError, DeviceClient, Failed};
use super::command::Attested;
use super::held::{framed, Remembering};
use super::lock;
use super::messages::Target;
use super::reading::told_too;
use super::record::{Chain, HeldKey, Kept};

/// The most changes kept unsent for one organization.
pub const MAX_PENDING: usize = if cfg!(test) { 3 } else { 256 };

/// The most floors of answered changes kept for one organization: past it,
/// the oldest goes, and with it what it kept against a host going back.
pub const MAX_ANSWERED: usize = if cfg!(test) { 3 } else { 4_096 };

/// The changes kept, and the floors, as the chain holds them.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Unsents {
    /// By the tag of the message each changes: the person's, and its
    /// client id.
    changes: BTreeMap<String, Sealed>,
    /// By the same tag: the revision the host answered last.
    answered: BTreeMap<String, Floor>,
    next: u64,
    #[serde(skip)]
    changed: BTreeSet<String>,
    #[serde(skip)]
    changed_floors: BTreeSet<String>,
}

/// One change kept: the revision it signed, and the change itself, sealed.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Sealed {
    revision: u64,
    at: u64,
    change: String,
}

/// The revision the host answered for a message, with what names it in the
/// memory (its client id and the device that posted it), sealed: so the
/// floor can go once the memory holds it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Floor {
    revision: u64,
    at: u64,
    message: String,
}

/// What names a floor's message in the memory, before it is sealed.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Posted {
    client_id: ClientId,
    device: DeviceId,
}

/// A change as it went out, before it is sealed: with the client id of the
/// message it changes, and the device that posted that message.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Sent {
    message: ClientId,
    posted_by: DeviceId,
    client_id: ClientId,
    frame: String,
    attestation: Attestation,
}

/// A change kept unsent, opened.
#[derive(Clone, Debug)]
pub(super) struct Unsent {
    /// The client id of the message it changes: the person's own.
    pub(super) message: ClientId,
    /// The device that posted that message.
    posted_by: DeviceId,
    pub(super) attested: Attested,
    pub(super) revision: u64,
    /// Which keeping it is: only that one is cleared.
    at: u64,
}

/// What became of the changes kept unsent, sent again together.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Again {
    pub(super) answered: usize,
    /// Each message whose change the host judged and refused, which is kept
    /// no longer, with its refusal.
    pub(super) refused: Vec<(ClientId, Value)>,
    /// Still not sent: the first with no answer stops the rest, which stay
    /// kept as they are.
    pub(super) unsent: usize,
}

/// What one save changed.
#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Lesson {
    changes: BTreeMap<String, Option<Sealed>>,
    answered: BTreeMap<String, Option<Floor>>,
    next: u64,
}

impl Body for Unsents {
    const CHAIN: Chain = Chain::Pending;

    fn read(base: Option<&str>, lessons: &[String]) -> Result<Self, serde_json::Error> {
        fn set<T>(map: &mut BTreeMap<String, T>, changes: BTreeMap<String, Option<T>>) {
            for (key, value) in changes {
                match value {
                    Some(value) => map.insert(key, value),
                    None => map.remove(&key),
                };
            }
        }
        let mut unsents: Self = match base {
            Some(base) => serde_json::from_str(base)?,
            None => Self::default(),
        };
        for lesson in lessons {
            let lesson: Lesson = serde_json::from_str(lesson)?;
            set(&mut unsents.changes, lesson.changes);
            set(&mut unsents.answered, lesson.answered);
            unsents.next = lesson.next;
        }
        Ok(unsents)
    }

    fn changes(&self) -> Option<Result<String, serde_json::Error>> {
        if self.changed.is_empty() && self.changed_floors.is_empty() {
            return None;
        }
        let lesson = Lesson {
            changes: self
                .changed
                .iter()
                .map(|name| (name.clone(), self.changes.get(name).cloned()))
                .collect(),
            answered: self
                .changed_floors
                .iter()
                .map(|name| (name.clone(), self.answered.get(name).cloned()))
                .collect(),
            next: self.next,
        };
        Some(serde_json::to_string(&lesson))
    }

    fn saved(&mut self) {
        self.changed.clear();
        self.changed_floors.clear();
    }
}

/// One organization's kept changes, as this process holds them.
pub(super) type Pending = Chained<Unsents>;

/// The kept changes, by record id.
pub(super) type Pendings = HashMap<String, Arc<Mutex<Pending>>>;

/// The messages a change is being made to, by record id and client id.
pub(super) type Changing = HashMap<(String, ClientId), Arc<Mutex<()>>>;

/// A message of the person's as the memory names it: with the device that
/// posted it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Own<'a> {
    pub(super) principal: &'a PrincipalId,
    pub(super) device: &'a DeviceId,
    pub(super) client_id: &'a ClientId,
}

/// The message a change is to: the person's, by its client id, which the
/// host keeps for one message of theirs from any of their devices.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Mine<'a> {
    pub(super) principal: &'a PrincipalId,
    pub(super) client_id: &'a ClientId,
}

impl Mine<'_> {
    /// Its tag under the chain's key.
    fn tag(&self, key: &HeldKey) -> String {
        key.name(
            "change",
            &framed([
                self.principal.as_str().as_bytes(),
                self.client_id.as_str().as_bytes(),
            ]),
        )
    }
}

impl Own<'_> {
    /// Its name, each part after its length, as the memory names messages.
    pub(super) fn input(&self) -> Vec<u8> {
        framed([
            self.principal.as_str().as_bytes(),
            self.device.as_str().as_bytes(),
            self.client_id.as_str().as_bytes(),
        ])
    }
}

/// The message `command` changes, by its client id: a post's own, or the
/// one the window names for an edit or a deletion. Nothing else changes a
/// message.
pub(super) fn changed_message<'a>(
    command: &'a Command,
    target: Option<&'a Target>,
) -> Option<&'a ClientId> {
    match command {
        Command::Post { client_id, .. } => Some(client_id),
        Command::Edit { .. } | Command::Delete { .. } => target.map(|target| &target.client_id),
        _ => None,
    }
}

/// The revision a signed change is at: a post is the first.
pub(super) fn revision_of(command: &Command) -> u64 {
    match command {
        Command::Edit {
            signed: Some(signed),
            ..
        } => signed.revision,
        Command::Delete {
            signed: Some(signed),
            ..
        } => signed.revision,
        _ => 0,
    }
}

/// How a refusal bears on a change kept.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Refused {
    /// It says nothing of the change: busy, limited, frozen, low on disk.
    /// The change stays kept.
    Unjudged,
    /// This device is no longer in the workspace: what is kept goes with it.
    Revoked,
    /// The host judged the change and refused it: its revision is free.
    Judged,
}

pub(super) fn bearing(document: &Value) -> Refused {
    match document.get("refused").and_then(Value::as_str) {
        Some("busy" | "limited" | "frozen" | "disk_low") => Refused::Unjudged,
        Some("revoked") => Refused::Revoked,
        _ => Refused::Judged,
    }
}

impl DeviceClient {
    /// Signs and sends a change the person made, kept until the host answers
    /// it (D0 8.1): with what the host's counts said while it was signed.
    ///
    /// - A change to a message kept unsent is sent again first, as it went.
    ///   When it is the same change (the person tries again), that is all;
    ///   otherwise the new one is signed only once the host answered or
    ///   refused the old: [`ClientError::EarlierNotSent`] until then.
    /// - A post whose client id the memory holds, or a floor keeps used,
    ///   names another message.
    /// - An edit or deletion is not signed over a host that shows the
    ///   message at less than the revision it answered.
    /// - With no answer, the change stays kept: [`ClientError::NotSent`].
    pub(super) fn send_change(
        &self,
        kept: &Kept,
        command: Command,
        thread: Option<u64>,
        target: Option<&Target>,
        now_ms: u64,
    ) -> Result<(Answered<Reply>, Option<Use>), Failed> {
        let joined = kept.joined();
        let changes = matches!(command, Command::Edit { .. } | Command::Delete { .. });
        let posts = matches!(command, Command::Post { .. });
        if changes && target.is_none() {
            return Err(ClientError::Unsignable.into());
        }
        let changed = changed_message(&command, target).cloned();
        // One change at a time to a message: two windows never both sign
        // its next revision.
        let turn = changed
            .as_ref()
            .map(|client_id| self.changing(kept, client_id));
        let _turn = turn.as_ref().map(|turn| lock(turn));
        let message = changed.as_ref().map(|client_id| Mine {
            principal: &joined.principal,
            client_id,
        });
        if let Some(message) = &message {
            if let Some(earlier) = self.unsent(kept, message)? {
                let same = command_of(&earlier.attested)
                    .is_some_and(|before| same_change(&before, &command));
                // Another post under a kept post's client id is another
                // message.
                if posts && !same {
                    return Err(ClientError::ClientIdUsed.into());
                }
                match self.send_again(kept, message, &earlier) {
                    Ok(answered) if same => return Ok((answered, None)),
                    Err(failed) if same => return Err(failed),
                    // Answered, or judged and refused: the new change has
                    // the next revision.
                    Ok(_) => {}
                    Err(Failed {
                        error: ClientError::Refused(ref document),
                        ..
                    }) if bearing(document) == Refused::Judged => {}
                    Err(Failed {
                        error: ClientError::NotSent(cause),
                        key_use,
                    }) => {
                        return Err(Failed {
                            error: ClientError::EarlierNotSent(cause),
                            key_use,
                        })
                    }
                    Err(failed) => return Err(failed),
                }
            }
            if posts {
                let own = Own {
                    principal: &joined.principal,
                    device: &joined.device,
                    client_id: message.client_id,
                };
                match self.memory_of(kept, &own)? {
                    Remembering::Broken => return Err(ClientError::Unsignable.into()),
                    Remembering::At(_) => return Err(ClientError::ClientIdUsed.into()),
                    Remembering::Unknown => {}
                }
                if self.floor(kept, message)?.is_some() {
                    return Err(ClientError::ClientIdUsed.into());
                }
            }
            self.room(kept)?;
        }
        let found = self.sign_found(kept, command, thread, target, now_ms)?;
        let (command, said) = (found.command, found.said);
        let told = |failed: Failed| match said {
            Some(said) => told_too(failed, said),
            None => failed,
        };
        // Never over a host that shows less than what it answered.
        if let (Some(message), true) = (&message, changes) {
            let floor = self.floor(kept, message).map_err(told)?;
            if floor.is_some_and(|floor| revision_of(&command) <= floor) {
                return Err(told(ClientError::Unsignable.into()));
            }
        }
        let client_id = match own_client_id(&command) {
            Some(client_id) => client_id.clone(),
            None => fresh_client_id()?,
        };
        // What it relies on, as the core says of it signed: signatures.v1 too.
        let requires = command.requires();
        let attested = self
            .attest(kept, &requires, &command, &client_id)
            .map_err(told)?;
        let Some(message) = &message else {
            let answered = self.send_attested(kept, &attested).map_err(told)?;
            // What the person opened, created or joined is held from now on
            // as they made it (D0 8.3). Not kept, it is only not a ground:
            // what they did stands.
            if let Some(made) = self.made(kept, &command, &answered.document) {
                let _ = self.remember_own_place(kept, &made);
            }
            return Ok((answered, said));
        };
        // A post is this device's; an edit or a deletion is of a message
        // whichever device of the person's posted.
        let posted_by = match found.posted_by {
            Some(device) => device,
            None if posts => joined.device.clone(),
            None => return Err(told(ClientError::Unsignable.into())),
        };
        let revision = revision_of(&command);
        let at = self
            .keep_unsent(kept, message, &posted_by, revision, &attested, posts)
            .map_err(told)?;
        let sent = self.send_attested(kept, &attested);
        let answered = self
            .settle(kept, message, &posted_by, at, revision, false, sent)
            .map_err(told)?;
        Ok((answered, said))
    }

    /// The change to `message` kept unsent, as it went out; nothing when
    /// none is. When the kept changes do not hold, no change to any message
    /// is signed: one of them may be kept there.
    pub(super) fn unsent(&self, kept: &Kept, message: &Mine<'_>) -> Result<Option<Unsent>, Failed> {
        self.with_pending(kept, |unsents, key| {
            let name = message.tag(key);
            match unsents.changes.get(&name) {
                None => Ok(None),
                Some(sealed) => opened(key, &name, sealed)
                    .map(Some)
                    .ok_or_else(|| ClientError::UnsentBroken.into()),
            }
        })
    }

    /// Keeps `attested`, a change at `revision` to `message` (posted by
    /// `posted_by`), before it goes out; says which keeping it is. One kept
    /// for the message already is never replaced, and none is kept over a
    /// floor another program saved meanwhile.
    fn keep_unsent(
        &self,
        kept: &Kept,
        message: &Mine<'_>,
        posted_by: &DeviceId,
        revision: u64,
        attested: &Attested,
        posts: bool,
    ) -> Result<u64, Failed> {
        self.with_pending(kept, |unsents, key| {
            let name = message.tag(key);
            if unsents.changes.contains_key(&name) {
                return Err(
                    ClientError::EarlierNotSent(Box::new(ClientError::UnsentBroken)).into(),
                );
            }
            if unsents
                .answered
                .get(&name)
                .is_some_and(|floor| revision <= floor.revision)
            {
                let error = if posts {
                    ClientError::ClientIdUsed
                } else {
                    ClientError::Unsignable
                };
                return Err(error.into());
            }
            if unsents.changes.len() >= MAX_PENDING {
                return Err(ClientError::TooManyUnsent(unsents.changes.len()).into());
            }
            let sent = Sent {
                message: message.client_id.clone(),
                posted_by: posted_by.clone(),
                client_id: attested.client_id.clone(),
                frame: base64::engine::general_purpose::STANDARD.encode(&attested.frame),
                attestation: attested.attestation.clone(),
            };
            let plain = serde_json::to_vec(&sent).map_err(|_| ClientError::TooLarge)?;
            let change = key
                .seal(name.as_bytes(), &plain)
                .map_err(ClientError::from)?;
            unsents.next += 1;
            let at = unsents.next;
            unsents.changes.insert(
                name.clone(),
                Sealed {
                    revision,
                    at,
                    change,
                },
            );
            unsents.changed.insert(name);
            Ok(at)
        })
    }

    /// What became of a change sent, kept as the `at`th: answered or judged
    /// and refused, it is no longer kept; with no answer, or a refusal that
    /// says nothing of it, it stays kept, and the person is told it is not
    /// sent yet. A post `sent_again` and then refused keeps its client id
    /// used.
    #[allow(clippy::too_many_arguments)]
    fn settle(
        &self,
        kept: &Kept,
        message: &Mine<'_>,
        posted_by: &DeviceId,
        at: u64,
        revision: u64,
        sent_again: bool,
        sent: Result<Answered<Reply>, Failed>,
    ) -> Result<Answered<Reply>, Failed> {
        match sent {
            Ok(answered) => {
                self.cleared(kept, message, posted_by, at, Some(revision))?;
                Ok(answered)
            }
            Err(Failed {
                error: ClientError::Refused(document),
                key_use,
            }) => match bearing(&document) {
                Refused::Unjudged => Err(Failed {
                    error: ClientError::NotSent(Box::new(ClientError::Refused(document))),
                    key_use,
                }),
                Refused::Revoked => Err(Failed {
                    error: ClientError::Refused(document),
                    key_use,
                }),
                Refused::Judged => {
                    self.cleared(kept, message, posted_by, at, sent_again.then_some(0))?;
                    Err(Failed {
                        error: ClientError::Refused(document),
                        key_use,
                    })
                }
            },
            Err(Failed { error, key_use }) => Err(Failed {
                error: ClientError::NotSent(Box::new(error)),
                key_use,
            }),
        }
    }

    /// The `at`th change to `message` is settled: no longer kept, when it
    /// still is that one. With `floor`, the revision the host now holds is
    /// kept as the message's floor, with the device that posted it; past
    /// [`MAX_ANSWERED`], the oldest floor goes.
    fn cleared(
        &self,
        kept: &Kept,
        message: &Mine<'_>,
        posted_by: &DeviceId,
        at: u64,
        floor: Option<u64>,
    ) -> Result<(), Failed> {
        self.with_pending(kept, |unsents, key| {
            let name = message.tag(key);
            if unsents
                .changes
                .get(&name)
                .is_some_and(|sealed| sealed.at == at)
            {
                unsents.changes.remove(&name);
                unsents.changed.insert(name.clone());
            }
            let Some(revision) = floor else {
                return Ok(());
            };
            if unsents
                .answered
                .get(&name)
                .is_some_and(|floor| floor.revision >= revision)
            {
                return Ok(());
            }
            let posted = Posted {
                client_id: message.client_id.clone(),
                device: posted_by.clone(),
            };
            let plain = serde_json::to_vec(&posted).map_err(|_| ClientError::TooLarge)?;
            let sealed = key
                .seal(name.as_bytes(), &plain)
                .map_err(ClientError::from)?;
            unsents.next += 1;
            unsents.answered.insert(
                name.clone(),
                Floor {
                    revision,
                    at: unsents.next,
                    message: sealed,
                },
            );
            unsents.changed_floors.insert(name);
            while unsents.answered.len() > MAX_ANSWERED {
                let oldest = unsents
                    .answered
                    .iter()
                    .min_by_key(|(_, floor)| floor.at)
                    .map(|(name, _)| name.clone());
                let Some(oldest) = oldest else {
                    break;
                };
                unsents.answered.remove(&oldest);
                unsents.changed_floors.insert(oldest);
            }
            Ok(())
        })
    }

    /// The revision the host answered last for `message`, while the memory
    /// does not hold that much of it yet; once it does, the floor goes.
    fn floor(&self, kept: &Kept, message: &Mine<'_>) -> Result<Option<u64>, Failed> {
        let floor = self.with_pending(kept, |unsents, key| {
            let name = message.tag(key);
            Ok(unsents.answered.get(&name).map(|floor| {
                let posted = key
                    .open(name.as_bytes(), &floor.message)
                    .and_then(|plain| serde_json::from_slice::<Posted>(&plain).ok());
                (floor.revision, posted)
            }))
        })?;
        let Some((floor, posted)) = floor else {
            return Ok(None);
        };
        let Some(posted) = posted else {
            return Ok(Some(floor));
        };
        let own = Own {
            principal: message.principal,
            device: &posted.device,
            client_id: &posted.client_id,
        };
        match self.memory_of(kept, &own)? {
            Remembering::At(revision) if revision >= floor => {
                self.floors_learned(kept, message.principal, &[(posted.client_id, revision)])?;
                Ok(None)
            }
            _ => Ok(Some(floor)),
        }
    }

    /// The memory learned the person's messages `learned`, each by its
    /// client id at a revision: their floors at that revision or below go.
    pub(super) fn floors_learned(
        &self,
        kept: &Kept,
        principal: &PrincipalId,
        learned: &[(ClientId, u64)],
    ) -> Result<(), Failed> {
        if learned.is_empty() {
            return Ok(());
        }
        self.with_pending(kept, |unsents, key| {
            for (client_id, revision) in learned {
                let name = Mine {
                    principal,
                    client_id,
                }
                .tag(key);
                if unsents
                    .answered
                    .get(&name)
                    .is_some_and(|floor| floor.revision <= *revision)
                {
                    unsents.answered.remove(&name);
                    unsents.changed_floors.insert(name);
                }
            }
            Ok(())
        })
    }

    /// Room for one more change: under [`MAX_PENDING`] kept.
    fn room(&self, kept: &Kept) -> Result<(), Failed> {
        let kept_now = self.with_pending(kept, |unsents, _| Ok(unsents.changes.len()))?;
        if kept_now >= MAX_PENDING {
            return Err(ClientError::TooManyUnsent(kept_now).into());
        }
        Ok(())
    }

    /// Every change kept unsent, as it went out, the one kept first first.
    pub(super) fn all_unsent(&self, kept: &Kept) -> Result<Vec<Unsent>, Failed> {
        self.with_pending(kept, |unsents, key| {
            let mut all: Vec<(&String, &Sealed)> = unsents.changes.iter().collect();
            all.sort_by_key(|(_, sealed)| sealed.at);
            all.into_iter()
                .map(|(name, sealed)| {
                    opened(key, name, sealed).ok_or_else(|| ClientError::UnsentBroken.into())
                })
                .collect()
        })
    }

    /// Sends the change kept unsent to the person's message `client_id`
    /// again, as it went, and settles it: "Try again" on one message.
    /// Nothing kept for it: nothing is sent.
    pub fn try_again(
        &self,
        kept: &Kept,
        client_id: &ClientId,
    ) -> Result<Option<Answered<Reply>>, Failed> {
        let joined = kept.joined();
        let message = Mine {
            principal: &joined.principal,
            client_id,
        };
        let turn = self.changing(kept, client_id);
        let _turn = lock(&turn);
        let Some(now) = self.unsent(kept, &message)? else {
            return Ok(None);
        };
        self.send_again(kept, &message, &now).map(Some)
    }

    /// The place the person made with `command`, as they made it, once the
    /// host answered it with `reply`: the host gave the id. Only a channel
    /// can be joined, and it is what it was listed as when they joined it.
    fn made(&self, kept: &Kept, command: &Command, reply: &Reply) -> Option<Conversation> {
        let place = |id: &ResourceId, kind, visibility, parties| Conversation {
            id: id.clone(),
            kind,
            visibility,
            name: None,
            parties,
            last_seq: 0,
            purged_through: 0,
        };
        match (command, reply) {
            (Command::OpenDm { with, .. }, Reply::Conversation { id }) => Some(place(
                id,
                ConversationKind::Dm,
                Visibility::Private,
                Some(dm_parties(&kept.joined().principal, with)),
            )),
            (Command::CreateChannel { visibility, .. }, Reply::Conversation { id }) => {
                Some(place(id, ConversationKind::Channel, *visibility, None))
            }
            (Command::Join { conversation }, Reply::Done) => self
                .kept_conversation(kept, conversation)
                .filter(|joined| joined.kind == ConversationKind::Channel),
            _ => None,
        }
    }

    /// Sends every change kept unsent again, as it went, the one kept first
    /// first, but for those in the conversations `except`: they stay. The
    /// first with no answer, or a refusal that says nothing of it, stops the
    /// rest: the host is not taking them now. Being no longer in the
    /// workspace stops it with that.
    pub(super) fn send_all_again(
        &self,
        kept: &Kept,
        except: &[ResourceId],
    ) -> Result<Again, Failed> {
        let joined = kept.joined();
        let mut all = self.all_unsent(kept)?;
        all.retain(|unsent| {
            !command_of(&unsent.attested)
                .as_ref()
                .and_then(conversation_of)
                .is_some_and(|conversation| except.contains(conversation))
        });
        let mut again = Again::default();
        for (place, unsent) in all.iter().enumerate() {
            let message = Mine {
                principal: &joined.principal,
                client_id: &unsent.message,
            };
            let turn = self.changing(kept, &unsent.message);
            let _turn = lock(&turn);
            // Another change may have settled it while this one waited.
            let Some(now) = self.unsent(kept, &message)? else {
                continue;
            };
            if now.at != unsent.at {
                continue;
            }
            match self.send_again(kept, &message, &now) {
                Ok(_) => again.answered += 1,
                Err(Failed {
                    error: ClientError::Refused(document),
                    ..
                }) if bearing(&document) == Refused::Judged => {
                    again.refused.push((unsent.message.clone(), document));
                }
                Err(Failed {
                    error: ClientError::NotSent(_),
                    ..
                }) => {
                    again.unsent = all.len() - place;
                    break;
                }
                Err(failed) => return Err(failed),
            }
        }
        Ok(again)
    }

    /// Sends a kept change again, as it went, and settles it. A post kept
    /// and then refused keeps its client id used: by the kept change's own
    /// kind.
    fn send_again(
        &self,
        kept: &Kept,
        message: &Mine<'_>,
        unsent: &Unsent,
    ) -> Result<Answered<Reply>, Failed> {
        let kept_post = matches!(command_of(&unsent.attested), Some(Command::Post { .. }));
        let sent = self.send_attested(kept, &unsent.attested);
        self.settle(
            kept,
            message,
            &unsent.posted_by,
            unsent.at,
            unsent.revision,
            kept_post,
            sent,
        )
    }

    /// The turn to change `message`: held for the whole of one change.
    pub(super) fn changing(&self, kept: &Kept, message: &ClientId) -> Arc<Mutex<()>> {
        let mut all = lock(&self.home.changing);
        // Turns no change holds now go.
        all.retain(|_, turn| Arc::strong_count(turn) > 1);
        Arc::clone(
            all.entry((kept.id().to_owned(), message.clone()))
                .or_default(),
        )
    }

    /// Runs `change` on the kept changes, as read now, and saves what it
    /// changed. When they do not hold, no change to a message is made.
    fn with_pending<T>(
        &self,
        kept: &Kept,
        change: impl FnOnce(&mut Unsents, &HeldKey) -> Result<T, Failed>,
    ) -> Result<T, Failed> {
        let pending = self.pending(kept)?;
        let mut pending = lock(&pending);
        pending
            .load(&self.organizations, kept)
            .map_err(ClientError::from)?;
        let Some((unsents, key)) = pending.holding() else {
            return Err(ClientError::UnsentBroken.into());
        };
        let done = change(unsents, key);
        pending
            .save(&self.organizations, kept)
            .map_err(ClientError::from)?;
        done
    }

    pub(super) fn pending(&self, kept: &Kept) -> Result<Arc<Mutex<Pending>>, Failed> {
        let mut all = lock(&self.home.pending);
        Ok(Arc::clone(all.entry(kept.id().to_owned()).or_default()))
    }
}

/// A kept change, opened; nothing when it does not open as this chain's.
fn opened(key: &HeldKey, name: &str, sealed: &Sealed) -> Option<Unsent> {
    let plain = key.open(name.as_bytes(), &sealed.change)?;
    let sent: Sent = serde_json::from_slice(&plain).ok()?;
    let frame = base64::engine::general_purpose::STANDARD
        .decode(sent.frame)
        .ok()?;
    Some(Unsent {
        message: sent.message,
        posted_by: sent.posted_by,
        attested: Attested {
            client_id: sent.client_id,
            frame,
            attestation: sent.attestation,
        },
        revision: sealed.revision,
        at: sealed.at,
    })
}

/// The client id a command carries of its own, which its call must name too.
pub(super) fn own_client_id(command: &Command) -> Option<&ClientId> {
    match command {
        Command::CreateChannel { client_id, .. } | Command::Post { client_id, .. } => {
            Some(client_id)
        }
        _ => None,
    }
}

/// A client id of this call's own, for a command that names none: 16 random
/// bytes.
pub(super) fn fresh_client_id() -> Result<ClientId, ClientError> {
    use ring::rand::{SecureRandom, SystemRandom};

    let mut bytes = [0_u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| ClientError::NotSigned)?;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    ClientId::new(format!("dc-{hex}")).map_err(|_| ClientError::NotSigned)
}

/// Whether the person asks for the change kept: the same post (place,
/// thread, words and mentions), or the same edit or deletion of the same
/// message.
fn same_change(kept: &Command, asked: &Command) -> bool {
    match (kept, asked) {
        (
            Command::Post {
                conversation,
                thread,
                body,
                mentions,
                attachments,
                ..
            },
            Command::Post {
                conversation: again,
                thread: under,
                body: says,
                mentions: naming,
                attachments: with,
                ..
            },
        ) => {
            conversation == again
                && thread == under
                && body == says
                && mentions == naming
                && attachments == with
        }
        (
            Command::Edit {
                conversation,
                seq,
                body,
                ..
            },
            Command::Edit {
                conversation: again,
                seq: at,
                body: says,
                ..
            },
        ) => conversation == again && seq == at && body == says,
        (
            Command::Delete {
                conversation, seq, ..
            },
            Command::Delete {
                conversation: again,
                seq: at,
                ..
            },
        ) => conversation == again && seq == at,
        _ => false,
    }
}

/// The command a kept change carries.
pub(super) fn command_of(attested: &Attested) -> Option<Command> {
    match serde_json::from_slice::<ToHost<Command>>(&attested.frame).ok()? {
        ToHost::Command { document, .. } => Some(document),
        _ => None,
    }
}

/// The conversation a kept change is in.
fn conversation_of(command: &Command) -> Option<&ResourceId> {
    match command {
        Command::Post { conversation, .. }
        | Command::Edit { conversation, .. }
        | Command::Delete { conversation, .. } => Some(conversation),
        _ => None,
    }
}

#[cfg(test)]
#[path = "pending_tests.rs"]
mod tests;
