//! What this device shows of the messages a host serves (contract D0, 8.3).
//!
//! A person's message is shown only when they signed exactly what is
//! served, at an entry of the membership log this device follows, with a
//! device they certified. An agent's message is nobody's to sign: an invited
//! agent posts through its owner's backend, and the host vouches for it. It
//! is shown as an agent's, never with the mark of a person's signature.
//! Whatever claims a person's authorship without a signature that holds is
//! dropped and counted, never shown, also briefly; but a channel message the
//! host left as an owner's take-down leaves one, with nothing of it, is shown
//! as removed: where it was, naming no one.

use std::collections::{BTreeMap, HashMap};

use dure_team::conversation::{Conversation, ConversationKind, Message, Range};
use dure_team::host::{Command, Query, SignedDelete, SignedEdit, SignedPost};
use dure_team::id::{DeviceId, PrincipalId};
use dure_team::identity::{
    Content, LogHead, Membership, MessageName, NotSigned, PersonRef, Place, RootName, Trust,
    Unverified, Use, Version, Written,
};

use super::client::{Answered, ClientError, DeviceClient, Failed};
use super::held::{Page, Remembered, Span};
use super::lock;
use super::membership::{Followed, Reading};
use super::reading::{heard, told_too, RootShown};
use super::record::{Joined, Kept};

/// The messages of one page that may be shown, and how many were not.
#[derive(Debug, Default, PartialEq)]
pub struct Checked {
    pub shown: Vec<Shown>,
    pub dropped: usize,
    /// The newest number among the messages the check let nothing of show:
    /// the person is told that some are missing there. Not those past what a
    /// page may hold, which are there to read, nor any while this app's own
    /// memory does not hold, which is told on its own.
    pub missing: Option<u64>,
    /// Reading the log for this page found that the host shows another
    /// membership: the person is told (D0 4.1).
    pub conflict: bool,
    /// What the host's counts said when the log was read for this page.
    pub key_use: Option<Use>,
    /// The conversation is another place than this app holds it as: its
    /// kind, visibility or parties changed. Nothing there shows as signed.
    pub place_conflict: bool,
    /// This app's own memory of what it verified does not hold: nothing that
    /// depends on it shows as signed. A fault of this app's files, not the
    /// host's.
    pub memory_broken: bool,
}

impl Checked {
    /// A page's verdicts as the memory let them show.
    fn of(
        verdicts: Vec<Option<Shown>>,
        seqs: &[u64],
        purged_through: u64,
        conflict: bool,
        key_use: Option<Use>,
        remembered: &Remembered,
    ) -> Self {
        let mut checked = Self {
            conflict,
            place_conflict: remembered.place_conflict,
            memory_broken: remembered.broken,
            key_use,
            ..Self::default()
        };
        for (verdict, seq) in verdicts.into_iter().zip(seqs) {
            match verdict {
                Some(shown) => checked.shown.push(shown),
                None => {
                    checked.dropped += 1;
                    // Below it is only the mark retention left.
                    if *seq > purged_through {
                        checked.missing = checked.missing.max(Some(*seq));
                    }
                }
            }
        }
        if checked.memory_broken {
            checked.missing = None;
        }
        checked
    }
}

/// The numbers of `messages`, in their order.
pub(super) fn numbers(messages: &[Message]) -> Vec<u64> {
    messages.iter().map(|message| message.seq).collect()
}

/// A change signed as the host shows the message now.
pub(super) struct Found {
    pub(super) command: Command,
    /// What the host's counts said while it was signed.
    pub(super) said: Option<Use>,
    /// For an edit or a deletion: the device that posted the message.
    pub(super) posted_by: Option<DeviceId>,
}

/// A message that may be shown, and whose word it is.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    /// A person signed it: `author` is who they are, by their key.
    Signed { message: Message, author: PersonRef },
    /// An agent's, as the host vouches for it. Nobody signed it.
    Agent { message: Message },
    /// Removed, as the host says: in its place in a channel, deleted, with
    /// nothing of it left and no signature, as an owner's take-down leaves a
    /// message. This is the host's word, unverified: a take-down keeps no
    /// proof today (an owner's signed `Moderate` served as one is a possible
    /// later addition), and a host can withhold any message anyway. It names
    /// no one, shows nothing of what was said, and nothing is done to it: no
    /// reply is signed under it. An author's own deletion, which they sign,
    /// is `Signed`. Its author, client id and device stay so that the memory
    /// can tell which message it says is gone; a window gets no device.
    Removed { message: Message },
}

/// Whether `message` is left as the host leaves one an owner took down:
/// deleted, with no text, mentions, files or signature, in a channel (a
/// direct conversation has no take-down), and above what retention took
/// away, whose marks of a thread's first message look the same.
fn removed(conversation: &Conversation, message: &Message) -> bool {
    conversation.kind == ConversationKind::Channel
        && message.seq > conversation.purged_through
        && message.deleted_at_ms.is_some()
        && message.body.is_empty()
        && message.mentions.is_empty()
        && message.attachments.is_empty()
        && message.signed.is_none()
}

/// What a removed message keeps: where it was, when it went, and the name
/// the memory knows it by (author, device and client id).
fn removed_form(message: Message) -> Message {
    Message {
        on_behalf_of: Vec::new(),
        edited_at_ms: None,
        not_delivered: Vec::new(),
        reactions: Vec::new(),
        ask: None,
        answers: None,
        replaces: None,
        replaced_by: None,
        sent_at_ms: None,
        ..message
    }
}

/// Whether `conversation` is one `person` may be shown at all: any that is
/// not a direct conversation, and a direct one only if they are one of its
/// two parties (D0 8.3). Nothing in another two people's is shown, counted
/// or signed, whoever's words it holds.
pub(super) fn is_for(conversation: &Conversation, person: &PrincipalId) -> bool {
    conversation.kind != ConversationKind::Dm
        || conversation
            .parties
            .as_ref()
            .is_some_and(|parties| parties.contains(person))
}

impl DeviceClient {
    /// Checks the messages of a page of `conversation`, as this app holds
    /// it. For the replies of a thread, `root` is the message the thread
    /// began with: a reply whose root is not given is not shown.
    pub fn check_messages(
        &self,
        kept: &Kept,
        conversation: &Conversation,
        messages: Vec<Message>,
        root: Option<&Message>,
    ) -> Result<Checked, Failed> {
        self.check_page(kept, conversation, messages, root, None)
    }

    /// As [`Self::check_messages`], for a page of a conversation's top level
    /// read in order: the memory takes note of the numbers it was read over.
    pub(super) fn check_timeline(
        &self,
        kept: &Kept,
        conversation: &Conversation,
        messages: Vec<Message>,
        span: Option<Span>,
    ) -> Result<Checked, Failed> {
        self.check_page(kept, conversation, messages, None, span)
    }

    fn check_page(
        &self,
        kept: &Kept,
        conversation: &Conversation,
        messages: Vec<Message>,
        root: Option<&Message>,
        span: Option<Span>,
    ) -> Result<Checked, Failed> {
        let seqs = numbers(&messages);
        let (verdicts, conflict, key_use) = self.verdicts(kept, conversation, messages, root)?;
        // What the memory lets show, kept before anything of it is shown.
        let mut remembered = self.remembered(
            kept,
            vec![Page {
                conversation,
                verdicts,
                span,
                delivered: Vec::new(),
            }],
        )?;
        let verdicts = remembered.pages.pop().unwrap_or_default();
        Ok(Checked::of(
            verdicts,
            &seqs,
            conversation.purged_through,
            conflict,
            key_use,
            &remembered,
        ))
    }

    /// As [`Self::check_messages`] for a thread's replies, with `root` itself
    /// checked as a timeline message in the same breath: the memory learns
    /// what both teach in one save. The replies are a page of the thread
    /// read over `span`. With the root as a window is shown it.
    pub(super) fn check_with_root(
        &self,
        kept: &Kept,
        conversation: &Conversation,
        messages: Vec<Message>,
        root: &Message,
        span: Option<Span>,
    ) -> Result<(Checked, RootShown), Failed> {
        let (root_verdicts, root_conflict, root_use) =
            self.verdicts(kept, conversation, vec![root.clone()], None)?;
        let seqs = numbers(&messages);
        let (verdicts, conflict, key_use) =
            self.verdicts(kept, conversation, messages, Some(root))?;
        let mut remembered = self.remembered(
            kept,
            vec![
                Page {
                    conversation,
                    verdicts: root_verdicts,
                    span: None,
                    delivered: Vec::new(),
                },
                Page {
                    conversation,
                    verdicts,
                    span,
                    delivered: Vec::new(),
                },
            ],
        )?;
        let verdicts = remembered.pages.pop().unwrap_or_default();
        let root_verdict = remembered
            .pages
            .pop()
            .unwrap_or_default()
            .into_iter()
            .next();
        let checked = Checked::of(
            verdicts,
            &seqs,
            conversation.purged_through,
            conflict || root_conflict,
            heard(key_use, root_use),
            &remembered,
        );
        Ok((checked, RootShown::of(root_verdict.flatten(), root)))
    }

    /// As [`Self::check_messages`], for a page of a conversation's messages
    /// from any of its places, as a watch page's are: the log read on once
    /// for them all, each reply under the message at its root's number and
    /// the rest at the top level, and what the memory learns saved once. A
    /// root the page holds at the top level is the host's word as much as
    /// one fetched, so only the others are fetched. A reply with nothing at
    /// its root's number is not shown. The page claims no span it was read
    /// over.
    pub(super) fn check_anywhere(
        &self,
        kept: &Kept,
        conversation: &Conversation,
        messages: Vec<Message>,
    ) -> Result<Checked, Failed> {
        let told = |failed: Failed, said: Option<Use>| match said {
            Some(said) => told_too(failed, said),
            None => failed,
        };
        let seqs = numbers(&messages);
        let (conflict, mut said) = self.read_on_for(kept, &messages)?;
        // What a root fetched would be: a top-level message of this
        // conversation at the root's number.
        let in_page: HashMap<u64, Message> = messages
            .iter()
            .filter(|message| {
                message.thread_root.is_none() && message.conversation == conversation.id
            })
            .map(|message| (message.seq, message.clone()))
            .collect();
        // Each place's messages, with where each is in the page.
        let mut places: BTreeMap<Option<u64>, Vec<(usize, Message)>> = BTreeMap::new();
        for (at, message) in messages.into_iter().enumerate() {
            places
                .entry(message.thread_root)
                .or_default()
                .push((at, message));
        }
        let mut verdicts: Vec<Option<Shown>> = vec![None; seqs.len()];
        for (thread, messages) in places {
            let root = match thread {
                Some(seq) => {
                    let root = match in_page.get(&seq) {
                        Some(root) => Some(root.clone()),
                        None => {
                            let (root, fetched) = self
                                .root(kept, conversation, seq)
                                .map_err(|failed| told(failed, said))?;
                            said = heard(said, fetched);
                            root
                        }
                    };
                    // Nothing to check the replies under: none is shown.
                    let Some(root) = root else { continue };
                    Some(root)
                }
                None => None,
            };
            let (at, messages): (Vec<usize>, Vec<Message>) = messages.into_iter().unzip();
            let judged = self
                .judge(kept, conversation, messages, root.as_ref())
                .map_err(|failed| told(failed, said))?;
            for (at, verdict) in at.into_iter().zip(judged) {
                verdicts[at] = verdict;
            }
        }
        let mut remembered = self
            .remembered(
                kept,
                vec![Page {
                    conversation,
                    verdicts,
                    span: None,
                    delivered: Vec::new(),
                }],
            )
            .map_err(|failed| told(failed, said))?;
        let verdicts = remembered.pages.pop().unwrap_or_default();
        Ok(Checked::of(
            verdicts,
            &seqs,
            conversation.purged_through,
            conflict,
            said,
            &remembered,
        ))
    }

    /// As [`Self::check_messages`], with a verdict for each message in its
    /// order: what may be shown of it, or nothing. With whether the host
    /// shows another membership.
    pub(super) fn verdicts(
        &self,
        kept: &Kept,
        conversation: &Conversation,
        messages: Vec<Message>,
        root: Option<&Message>,
    ) -> Result<Verdicts, Failed> {
        if Place::of(conversation).is_none() || !is_for(conversation, &kept.joined().principal) {
            // A conversation of a kind or with parties that contradict each
            // other, or another two people's: nothing in it names anyone.
            return Ok((messages.iter().map(|_| None).collect(), false, None));
        }
        let (conflict, key_use) = self.read_on_for(kept, &messages)?;
        let verdicts = self.judge(kept, conversation, messages, root)?;
        Ok((verdicts, conflict, key_use))
    }

    /// Reads the log on first when one of `messages` needs it: one names an
    /// entry beyond the log, since what the log does not reach is not shown;
    /// or one claims no signature, since only the log as the host has it now
    /// says whether its author is a person, also one who joined since. Says
    /// whether the host shows another membership, and what the host's counts
    /// said if it was asked.
    pub(super) fn read_on_for(
        &self,
        kept: &Kept,
        messages: &[Message],
    ) -> Result<(bool, Option<Use>), Failed> {
        let followed = self.followed(kept)?;
        let read_on = {
            let followed = lock(&followed);
            let head = followed.log_head();
            // Until a reading in this process reached the host's end, the log
            // may be the one kept beside the record, which verifies nothing
            // by itself.
            !followed.read_through()
                || messages.iter().any(|message| match &message.signed {
                    Some(signed) => signed.log.seq > head,
                    None => true,
                })
        };
        if !read_on {
            return Ok((false, None));
        }
        let (reading, key_use) = self.follow_telling(kept)?;
        match reading {
            Reading::Removed => Err(Failed {
                error: ClientError::Removed,
                key_use,
            }),
            other => Ok((other.shows_another() == Some(true), key_use)),
        }
    }

    /// Each message's verdict by the log as this app follows it now, which
    /// it does not read on: what may be shown of it, or nothing.
    pub(super) fn judge(
        &self,
        kept: &Kept,
        conversation: &Conversation,
        messages: Vec<Message>,
        root: Option<&Message>,
    ) -> Result<Vec<Option<Shown>>, Failed> {
        let joined = kept.joined();
        let place = Place::of(conversation).filter(|_| is_for(conversation, &joined.principal));
        let Some(place) = place else {
            return Ok(messages.iter().map(|_| None).collect());
        };
        let followed = self.followed(kept)?;
        let keys = self.organizations.keys(kept).map_err(ClientError::from)?;
        let followed = lock(&followed);
        let trust = Trust {
            organization: &joined.organization,
            root_key: &joined.root_key,
            log: &followed.log,
            keys: &keys,
        };
        let root_seq = root.map(|root| root.seq);
        let root = root.map(RootName::of);
        let mut verdicts = Vec::with_capacity(messages.len());
        for message in messages {
            // Each message is shown only where it says it is: in this
            // conversation, at the top of it or under the root of this
            // thread, whoever wrote it.
            let in_place =
                message.conversation == conversation.id && message.thread_root == root_seq;
            // Someone the log names is a person: their message is theirs only
            // when signed. Anyone else's, with nothing that claims a
            // signature, is an agent's.
            let a_person = is_person(&followed, joined, &message.author);
            let agents =
                in_place && !a_person && message.signed.is_none() && message.device.is_none();
            let signed_by = MessageName::of(&message)
                .filter(|_| in_place)
                .and_then(|name| {
                    message
                        .written(&name, place, root.as_ref())
                        .and_then(|(written, signature)| {
                            let devices = followed.devices();
                            match trust.message(devices, &written, signature) {
                                // Signed on a history the host keeps beside its
                                // log (D0 4.1 rule 5): judged on that history.
                                Err(Unverified::OtherHistory | Unverified::AheadOfLog) => {
                                    let history = followed.log.history(written.head)?;
                                    let trust = Trust {
                                        organization: trust.organization,
                                        root_key: trust.root_key,
                                        log: &history,
                                        keys: trust.keys,
                                    };
                                    trust.message(devices, &written, signature).ok()
                                }
                                judged => judged.ok(),
                            }
                        })
                });
            verdicts.push(match signed_by {
                Some(author) => Some(Shown::Signed {
                    message: as_signed(message),
                    author,
                }),
                None if agents => Some(Shown::Agent { message }),
                None if in_place && removed(conversation, &message) => Some(Shown::Removed {
                    message: removed_form(message),
                }),
                None => None,
            });
        }
        Ok(verdicts)
    }
}

/// The message a window shows and asks to change, by its name as the window
/// has it: its author and its client id.
#[derive(Clone, Debug, serde::Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    pub author: PrincipalId,
    pub client_id: dure_team::id::ClientId,
}

impl Target {
    /// Whether `message` is the one named.
    pub(super) fn names(&self, message: &Message) -> bool {
        message.author == self.author && message.client_id == self.client_id
    }
}

/// Each message's verdict in order, whether the host shows another
/// membership, and what its counts said when the log was read.
pub(super) type Verdicts = (Vec<Option<Shown>>, bool, Option<Use>);

/// A signed message with when it was edited or deleted as its author
/// signed it, not as the host says.
fn as_signed(message: Message) -> Message {
    let Some(version) = message
        .signed
        .as_ref()
        .map(|signed| signed.signature.version.clone())
    else {
        return message;
    };
    let at = |ms: Option<u64>| ms.map(|ms| i64::try_from(ms).unwrap_or(i64::MAX));
    Message {
        edited_at_ms: at(version.edited_at_ms),
        deleted_at_ms: at(version.deleted_at_ms),
        ..message
    }
}

impl DeviceClient {
    /// Signs what the person writes as this device (D0 8.2): a post, or an
    /// edit or deletion of their own message.
    ///
    /// - `conversation` is the place as this app holds it.
    /// - `root` is the message a reply's thread began with.
    /// - `current` is the message as this app last checked it, for an edit
    ///   or a deletion.
    ///
    /// The signature names the newest entry of the log this device follows.
    /// A command that is signed already, or does not fit what it is given,
    /// is not this device's to sign.
    pub fn sign(
        &self,
        kept: &Kept,
        conversation: &Conversation,
        root: Option<&Message>,
        current: Option<&Message>,
        command: Command,
        now_ms: u64,
    ) -> Result<Command, ClientError> {
        let place = Place::of(conversation).ok_or(ClientError::Frame)?;
        let joined = kept.joined();
        let keys = self.organizations.keys(kept)?;
        let head = self.head(kept)?;
        let followed = self.followed(kept).map_err(|failed| failed.error)?;
        let root_name = root.map(RootName::of);
        let by_this_device = |client_id: &dure_team::id::ClientId| MessageName {
            principal: joined.principal.clone(),
            device: joined.device.clone(),
            client_id: client_id.clone(),
        };
        let not_ours = || ClientError::Unsignable;
        let signature = |name: &MessageName, content: Option<Content<'_>>, version: Version| {
            Written {
                name,
                place,
                head,
                thread_root: root_name.as_ref(),
                content,
            }
            .sign(&joined.organization, version, &keys, &joined.device_key)
            .map(|signed| signed.value)
            .map_err(|error| match error {
                // A place this build has no signed form for: nothing to sign.
                NotSigned::NoForm => ClientError::Unsignable,
                NotSigned::Key(_) => ClientError::NotSigned,
            })
        };
        match command {
            Command::Post {
                conversation: id,
                thread,
                body,
                mentions,
                attachments,
                client_id,
                ask: None,
                answers: None,
                replaces: None,
                signed: None,
            } if id == conversation.id
                && attachments.is_empty()
                && thread == root.map(|root| root.seq)
                && in_thread_of(root, &id)
                && root.is_none_or(|root| !posing_as_agents(&lock(&followed), joined, root)) =>
            {
                let name = by_this_device(&client_id);
                let content = Content {
                    sent_at_ms: now_ms,
                    body: &body,
                    mentions: &mentions,
                };
                let value =
                    signature(&name, Some(content), Version::posted(joined.device.clone()))?;
                Ok(Command::Post {
                    conversation: id,
                    thread,
                    body,
                    mentions,
                    attachments,
                    client_id,
                    ask: None,
                    answers: None,
                    replaces: None,
                    signed: Some(SignedPost {
                        sent_at_ms: now_ms,
                        log: head,
                        signature: value,
                    }),
                })
            }
            Command::Edit {
                conversation: id,
                seq,
                body,
                signed: None,
            } if id == conversation.id && in_thread_of(root, &id) => {
                let current = own(current, &id, seq, &joined.principal)
                    .filter(|current| current.thread_root == root.map(|root| root.seq))
                    .ok_or_else(not_ours)?;
                let (name, revision, sent_at_ms) = versioned(current).ok_or_else(not_ours)?;
                let version = Version {
                    by: joined.device.clone(),
                    revision: revision + 1,
                    edited_at_ms: Some(now_ms),
                    deleted_at_ms: None,
                };
                let content = Content {
                    sent_at_ms,
                    body: &body,
                    mentions: &current.mentions,
                };
                let value = signature(&name, Some(content), version)?;
                Ok(Command::Edit {
                    conversation: id,
                    seq,
                    body,
                    signed: Some(SignedEdit {
                        revision: revision + 1,
                        edited_at_ms: now_ms,
                        log: head,
                        signature: value,
                    }),
                })
            }
            Command::Delete {
                conversation: id,
                seq,
                signed: None,
            } if id == conversation.id && in_thread_of(root, &id) => {
                let current = own(current, &id, seq, &joined.principal)
                    .filter(|current| current.thread_root == root.map(|root| root.seq))
                    .ok_or_else(not_ours)?;
                let (name, revision, _) = versioned(current).ok_or_else(not_ours)?;
                let version = Version {
                    by: joined.device.clone(),
                    revision: revision + 1,
                    edited_at_ms: None,
                    deleted_at_ms: Some(now_ms),
                };
                let value = signature(&name, None, version)?;
                Ok(Command::Delete {
                    conversation: id,
                    seq,
                    signed: Some(SignedDelete {
                        revision: revision + 1,
                        deleted_at_ms: now_ms,
                        log: head,
                        signature: value,
                    }),
                })
            }
            _ => Err(not_ours()),
        }
    }

    /// Signs what the person writes, over what the host shows now as this
    /// app checks it (D0 8.2): the conversation as the host lists it, the
    /// message a reply's thread began with, which must show, and for an
    /// edit or a deletion the message as it stands, which must be the
    /// person's own and signed.
    ///
    /// `thread` says in which thread an edit or a deletion finds a reply.
    /// It only says where to look: what is signed is what the app finds
    /// there and checks. Any command but a post, an edit or a deletion comes
    /// back as it is; one that carries a signature already is not signed.
    ///
    /// With the most telling of what the host's counts said on the way, as
    /// a failure carries it too.
    pub fn sign_as_found(
        &self,
        kept: &Kept,
        command: Command,
        thread: Option<u64>,
        target: Option<&Target>,
        now_ms: u64,
    ) -> Result<(Command, Option<Use>), Failed> {
        self.sign_found(kept, command, thread, target, now_ms)
            .map(|found| (found.command, found.said))
    }

    /// As [`Self::sign_as_found`], with the device that posted the message
    /// an edit or a deletion changes, as this app checked it.
    pub(super) fn sign_found(
        &self,
        kept: &Kept,
        command: Command,
        thread: Option<u64>,
        target: Option<&Target>,
        now_ms: u64,
    ) -> Result<Found, Failed> {
        let mut said: Option<Use> = None;
        let told = |failed: Failed, said: Option<Use>| match said {
            Some(said) => told_too(failed, said),
            None => failed,
        };
        let unsignable = || Failed::from(ClientError::Unsignable);
        let (id, root, changes) = match &command {
            Command::Post {
                conversation,
                thread,
                signed: None,
                ..
            } => (conversation.clone(), *thread, None),
            Command::Edit {
                conversation,
                seq,
                signed: None,
                ..
            }
            | Command::Delete {
                conversation,
                seq,
                signed: None,
            } => (conversation.clone(), thread, Some(*seq)),
            Command::Post { .. } | Command::Edit { .. } | Command::Delete { .. } => {
                return Err(unsignable())
            }
            // Not in a direct conversation this app has no ground for either,
            // nor in another two people's (D0 8.3).
            Command::React { conversation, .. } | Command::MarkRead { conversation, .. } => {
                self.conversation(kept, conversation)?;
                return Ok(Found {
                    command,
                    said: None,
                    posted_by: None,
                });
            }
            _ => {
                return Ok(Found {
                    command,
                    said: None,
                    posted_by: None,
                })
            }
        };
        // An edit or a deletion is of the message the window shows, and a
        // reply answers the root the window shows, each by its name: the
        // host's number only says where to look.
        if (changes.is_some() || root.is_some()) != target.is_some() {
            return Err(unsignable());
        }
        let conversation = self.conversation(kept, &id)?;
        // Not in a place this app holds as another, nor with a memory that
        // does not hold: the person would sign under a place the app knows
        // is not so.
        if self.place_is_held_otherwise(kept, &conversation)? {
            return Err(unsignable());
        }
        let root = match root {
            Some(seq) => {
                let (root, fetched) = self
                    .root(kept, &conversation, seq)
                    .map_err(|failed| told(failed, said))?;
                said = heard(said, fetched);
                let root = root.ok_or_else(|| told(unsignable(), said))?;
                // A new reply answers what the person sees: the root the
                // window names, and one that shows. An edit's or deletion's
                // reply already names its root.
                if changes.is_none() {
                    if target.is_none_or(|target| !target.names(&root)) {
                        return Err(told(unsignable(), said));
                    }
                    let checked = self
                        .check_messages(kept, &conversation, vec![root.clone()], None)
                        .map_err(|failed| told(failed, said))?;
                    // One the host says was removed shows nothing to answer.
                    if !matches!(
                        checked.shown.first(),
                        Some(Shown::Signed { .. } | Shown::Agent { .. })
                    ) {
                        return Err(told(unsignable(), said));
                    }
                }
                Some(root)
            }
            None => None,
        };
        let current = match changes {
            Some(seq) => {
                let current = self
                    .current(kept, &conversation, root.as_ref(), seq)
                    .map_err(|failed| told(failed, said))?;
                said = heard(said, Some(current.key_use));
                // What the host serves at that number is the message the
                // window shows, or nothing is signed.
                if target.is_none_or(|target| !target.names(&current.document)) {
                    return Err(told(unsignable(), said));
                }
                Some(current.document)
            }
            None => None,
        };
        let signed = self
            .sign(
                kept,
                &conversation,
                root.as_ref(),
                current.as_ref(),
                command,
                now_ms,
            )
            .map_err(|error| told(error.into(), said))?;
        Ok(Found {
            command: signed,
            said,
            posted_by: current.and_then(|current| current.device),
        })
    }

    /// Message `seq` of `conversation`, under `root` for a reply, as this
    /// app checks it now: one a person signed.
    fn current(
        &self,
        kept: &Kept,
        conversation: &Conversation,
        root: Option<&Message>,
        seq: u64,
    ) -> Result<Answered<Message>, Failed> {
        let Answered { document, key_use } = self.shown_at(kept, conversation, root, seq)?;
        match document {
            Shown::Signed { message, .. } => Ok(Answered {
                document: message,
                key_use,
            }),
            Shown::Agent { .. } | Shown::Removed { .. } => Err(Failed {
                error: ClientError::Unsignable,
                key_use: Some(key_use),
            }),
        }
    }

    /// Message `seq` of `conversation`, under `root` for a reply, as this
    /// app checks it now, when it shows.
    pub(super) fn shown_at(
        &self,
        kept: &Kept,
        conversation: &Conversation,
        root: Option<&Message>,
        seq: u64,
    ) -> Result<Answered<Shown>, Failed> {
        let unsignable = |key_use| Failed {
            error: ClientError::Unsignable,
            key_use,
        };
        let before = seq.checked_sub(1).ok_or_else(|| unsignable(None))?;
        let range = Range::After(before);
        let query = match root {
            Some(root) => Query::Thread {
                conversation: conversation.id.clone(),
                root: root.seq,
                range,
                limit: 1,
            },
            None => Query::Timeline {
                conversation: conversation.id.clone(),
                range,
                limit: 1,
            },
        };
        let page = self.messages_page(kept, &query)?;
        let key_use = page.key_use;
        let found: Vec<Message> = page
            .document
            .into_iter()
            .filter(|message| message.seq == seq)
            .take(1)
            .collect();
        let checked = self
            .check_messages(kept, conversation, found, root)
            .map_err(|failed| told_too(failed, key_use))?;
        match checked.shown.into_iter().next() {
            Some(shown) => Ok(Answered {
                document: shown,
                key_use,
            }),
            None => Err(unsignable(Some(key_use))),
        }
    }

    /// The newest entry of the log this device follows, read first when no
    /// reading in this process reached the host's end: the log kept beside
    /// the record is where a reading starts, not what a message names.
    fn head(&self, kept: &Kept) -> Result<LogHead, ClientError> {
        let followed = self.followed(kept).map_err(|failed| failed.error)?;
        if !lock(&followed).read_through()
            && self.follow(kept).map_err(|failed| failed.error)? == Reading::Removed
        {
            return Err(ClientError::Removed);
        }
        let head = lock(&followed).log.head();
        Ok(head)
    }
}

/// Whether `principal` is a person to this app: the log it follows names
/// them, they are this app's own person, or a log the app ever read named
/// them. Who it saw once stays a person, whatever a shorter log says.
fn is_person(followed: &Followed, joined: &Joined, principal: &PrincipalId) -> bool {
    followed.log.person(principal).is_some()
        || principal == &joined.principal
        || followed.log.seen().names(principal)
}

/// Whether `message` is a person's that claims to be nobody's to sign, as an
/// agent's is: a reply to it would bind a name that person never gave it.
fn posing_as_agents(followed: &Followed, joined: &Joined, message: &Message) -> bool {
    message.device.is_none() && is_person(followed, joined, &message.author)
}

/// Whether `root`, when there is one, can begin a thread in `conversation`:
/// a top-level message of it. The host goes by the top of a thread.
fn in_thread_of(root: Option<&Message>, conversation: &dure_team::id::ResourceId) -> bool {
    root.is_none_or(|root| root.thread_root.is_none() && &root.conversation == conversation)
}

/// `current`, when it is the person's own message `seq` in `conversation`.
fn own<'m>(
    current: Option<&'m Message>,
    conversation: &dure_team::id::ResourceId,
    seq: u64,
    author: &dure_team::id::PrincipalId,
) -> Option<&'m Message> {
    current.filter(|message| {
        &message.conversation == conversation && message.seq == seq && &message.author == author
    })
}

/// The name a message is signed under, its newest revision and the time it
/// was first sent: an edit or a deletion signs over them.
fn versioned(message: &Message) -> Option<(MessageName, u64, u64)> {
    let name = MessageName::of(message)?;
    let signed = message.signed.as_ref()?;
    Some((name, signed.signature.version.revision, message.sent_at_ms?))
}

#[cfg(test)]
#[path = "messages_tests.rs"]
mod tests;
