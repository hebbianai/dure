//! Conversations, messages and threads, as the host records them.

use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::ask::{Answers, Ask};
use crate::file::Attachment;
use crate::id::{
    AgentRef, ClientId, DeliveryId, DeviceId, HomeId, LimitKind, PrincipalId, PrincipalKind,
    ResourceId,
};
use crate::identity::{Content, LogHead, MessageName, MessageSignature, Place, RootName, Written};
use crate::policy::MAX_REQUESTERS;

/// The longest message body, in bytes.
pub const MAX_BODY_BYTES: usize = 16 * 1024;
/// The longest channel name, in bytes.
pub const MAX_NAME_BYTES: usize = 80;
/// The most principals one message may mention.
pub const MAX_MENTIONS: usize = 20;
/// The longest reaction, in bytes: one emoji, or a short name for one.
pub const MAX_REACTION_BYTES: usize = 64;
/// The most kinds of reaction one message carries.
pub const MAX_REACTION_KINDS: usize = 20;
/// The most kinds of reaction one person gives one message, their agents'
/// with their own. Fewer than a message carries, so nobody uses up every
/// kind for the rest.
pub const MAX_REACTION_KINDS_BY_ONE: usize = 5;
/// The most reactions one message carries, of every kind together. With
/// the bound on kinds it bounds what a message weighs however many people
/// read it.
pub const MAX_REACTIONS: usize = 200;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationKind {
    Channel,
    /// A direct conversation between two principals. Always private.
    Dm,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// Every member of the organization may read and join.
    Open,
    Private,
    /// A visibility a newer peer names that this build does not know. It
    /// opens nothing: who reads a conversation is said by rows, and no
    /// host makes a conversation of a visibility it does not know.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: ResourceId,
    pub kind: ConversationKind,
    pub visibility: Visibility,
    /// A channel's name. A direct conversation has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A direct conversation's two parties ([`dm_parties`]). Nobody else is
    /// ever part of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parties: Option<[PrincipalId; 2]>,
    /// The sequence number of its newest message, or zero.
    pub last_seq: u64,
    /// Every message up to this sequence number was removed by retention.
    /// Zero when none was. Of a thread that goes on, a mark of the first
    /// message is still there ([`Message::mark`]): whoever reads a reply
    /// finds it below this number.
    #[serde(default)]
    pub purged_through: u64,
}

/// The beginning of a text, as an alert or a list shows one that may be
/// longer: the whole text when it has at most `most` characters, otherwise
/// what fits of it cut at a word, with "…" in place of the rest. A text with
/// no space in the second half of what fits, such as one in a script
/// written without spaces, is cut where the room ends.
#[must_use]
pub fn beginning(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_string();
    }
    let mut characters = text.chars();
    let fits: String = characters.by_ref().take(most.saturating_sub(1)).collect();
    // What fits ends where a word does.
    if characters.next().is_some_and(char::is_whitespace) {
        return format!("{}…", fits.trim_end());
    }
    // Counted in characters, as the command's copy of this counts them.
    let half = fits.chars().count() / 2;
    let word_ends = fits
        .char_indices()
        .enumerate()
        .filter(|(_, (_, character))| character.is_whitespace())
        .last()
        .filter(|(position, _)| *position >= half)
        .map(|(_, (at, _))| at);
    let kept = word_ends.map_or(fits.as_str(), |at| &fits[..at]);
    format!("{}…", kept.trim_end())
}

/// One message. Its place is `(conversation, seq)` and never changes: an
/// edit or a delete keeps the sequence number.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    /// The message as a resource, for what is asked on one message.
    pub id: ResourceId,
    pub conversation: ResourceId,
    pub seq: u64,
    /// The top-level message this one replies to. A reply to a reply
    /// belongs to the same root: threads are one level deep.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<u64>,
    pub author: PrincipalId,
    /// The people an authoring agent's turn was bounded by, besides its
    /// owner, when it wrote this. Empty for a person's own message, and
    /// always stated: a message that does not say is not read as one
    /// written for nobody else.
    #[serde(deserialize_with = "crate::wire::stated")]
    pub on_behalf_of: Vec<PrincipalId>,
    /// Empty once deleted, and for a message that only carries files.
    pub body: String,
    pub mentions: Vec<PrincipalId>,
    pub client_id: ClientId,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at_ms: Option<i64>,
    /// How many replies a top-level message has.
    #[serde(default)]
    pub replies: u32,
    /// The agents the message would have reached and did not, because a
    /// limit stopped the delivery. The message itself was posted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_delivered: Vec<NotDelivered>,
    /// The reactions it was given, each kind in the order it was first
    /// given. None once deleted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<Reaction>,
    /// The files it carries. None once deleted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// What an agent's message asks its person, and where that stands
    /// ([`crate::ask`]). None once deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Ask>,
    /// Words found in the text for a suggested reply when shown to the
    /// person. They never wait for an answer as an `ask` does and grant
    /// no permission. Empty when written. An answer has them at most on the
    /// newest message it holds of a conversation: a client that reads older
    /// ones shows them only under the conversation's last message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    /// Which message of the same conversation this one answers or refers to.
    /// None once deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<Answers>,
    /// The message of the same author it is a newer version of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<Replaces>,
    /// The next version of it, once its author sent one. The message stays
    /// as it was: a client folds it under the newest version. The one named
    /// may have been deleted since, when a later version replaced it in turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced_by: Option<u64>,
    /// The device its author posted it with. Beside the author and the
    /// client id it is what names the message in what people sign
    /// ([`MessageName`]), so it stays once the message is deleted. `None`
    /// where nobody signs: in a personal organization, and for an agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceId>,
    /// The author's clock when they sent it, as they signed it: for showing.
    /// `None` once deleted, and where nobody signs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at_ms: Option<u64>,
    /// Its author's signature on it as it now stands. `None` where nobody
    /// signs, once a moderator removed it, and for a signature of a form
    /// this build does not know: such a message is nobody's word, and costs
    /// nobody the page it came in.
    #[serde(flatten)]
    pub signed: Option<SignedAs>,
}

/// Where a message stands among the versions of what its author sent: each
/// replaces the one before it, so only one of them is the newest.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Replaces {
    /// The version before it.
    pub seq: u64,
    /// The first version, which names them all.
    pub first: u64,
    /// How many versions came before it, ones deleted since included: a
    /// client that says how many there are counts those still there.
    pub earlier: u32,
}

/// How a person's message arrived when the backend could prove the connection
/// itself (never taken from what a request body claims, #5695).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonOrigin {
    /// From the verified Dure desktop app (for example, Apple Developer ID
    /// signed macOS desktop via `check_local_desktop_peer`).
    App,
    /// From a paired phone over the phone hub.
    Phone,
    /// An origin this build does not know. Treated as unverified.
    #[serde(other)]
    Unknown,
}

impl PersonOrigin {
    /// Whether this build recognizes this origin as a verified person client.
    pub fn is_verified(self) -> bool {
        matches!(self, Self::App | Self::Phone)
    }
}

/// An author's signature on a message as it now stands.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SignedAs {
    /// The newest entry of the membership log that the author's app held
    /// when it signed.
    pub log: LogHead,
    pub signature: MessageSignature,
}

impl Message {
    /// Takes away what it said and whom it named, and keeps its place and its
    /// name. `signed` is its author's word that they deleted it, when it is
    /// theirs.
    pub fn empty(&mut self, at_ms: i64, signed: Option<SignedAs>) {
        self.body.clear();
        self.choices.clear();
        self.mentions.clear();
        self.reactions.clear();
        self.attachments.clear();
        self.ask = None;
        self.answers = None;
        self.sent_at_ms = None;
        self.deleted_at_ms = Some(at_ms);
        self.signed = signed;
    }

    /// Leaves a mark of it, once retention takes away the first message of a
    /// thread that goes on: that it was there and when, and what its replies
    /// name it by. It has no text and no signature.
    pub fn mark(&mut self, at_ms: i64) {
        self.empty(self.deleted_at_ms.unwrap_or(at_ms), None);
        self.on_behalf_of.clear();
        self.edited_at_ms = None;
        self.not_delivered.clear();
    }

    /// What its author signed of it and the signature, for
    /// [`Trust::message`](crate::identity::Trust::message). A host asks this
    /// before it keeps a message, and an app before it shows one. `name` is
    /// its own ([`MessageName::of`]), and `thread_root` that of the message
    /// its thread began with ([`RootName::of`]).
    ///
    /// `None` when no signature covers it whole: without one, with files, a
    /// question or an answer, as a newer version, written for someone else, as a reply when that
    /// message is not given, in another conversation than `place`, and once
    /// it was deleted if it still says something.
    pub fn written<'a>(
        &'a self,
        name: &'a MessageName,
        place: Place<'a>,
        thread_root: Option<&'a RootName>,
    ) -> Option<(Written<'a>, &'a MessageSignature)> {
        let SignedAs { log, signature } = self.signed.as_ref()?;
        let whole = self.attachments.is_empty()
            && self.ask.is_none()
            && self.answers.is_none()
            && self.replaces.is_none()
            && self.on_behalf_of.is_empty()
            && self.thread_root.is_some() == thread_root.is_some()
            && place.conversation() == &self.conversation;
        if !whole {
            return None;
        }
        let content = match (self.deleted_at_ms, self.sent_at_ms) {
            (None, Some(sent_at_ms)) => Some(Content {
                sent_at_ms,
                body: &self.body,
                mentions: &self.mentions,
            }),
            (Some(_), None) if self.body.is_empty() && self.mentions.is_empty() => None,
            _ => return None,
        };
        let written = Written {
            name,
            place,
            head: *log,
            thread_root,
            content,
        };
        Some((written, signature))
    }
}

/// One kind of reaction on a message, and who gave it, in the order they
/// did. Nobody gives the same one twice.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reaction {
    pub emoji: String,
    pub by: Vec<PrincipalId>,
}

/// Adds one principal's reaction of one kind, or takes it away. A kind
/// nobody gives any more is gone.
pub fn set_reaction(
    reactions: &mut Vec<Reaction>,
    principal: PrincipalId,
    emoji: String,
    on: bool,
) {
    let kind = reactions
        .iter()
        .position(|reaction| reaction.emoji == emoji);
    match (kind, on) {
        (Some(kind), true) => {
            if !reactions[kind].by.contains(&principal) {
                reactions[kind].by.push(principal);
            }
        }
        (None, true) => reactions.push(Reaction {
            emoji,
            by: vec![principal],
        }),
        (Some(kind), false) => {
            reactions[kind].by.retain(|by| by != &principal);
            if reactions[kind].by.is_empty() {
                reactions.remove(kind);
            }
        }
        (None, false) => {}
    }
}

/// One agent a message did not reach, and the limit that stopped it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotDelivered {
    pub agent: PrincipalId,
    pub limit: LimitKind,
    /// When that limit's window ends, when it has one. The loop guard has
    /// none: it ends when a person writes in the conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<i64>,
}

/// Which messages of a conversation or thread, in sequence order.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Range {
    /// The newest.
    Latest,
    /// The ones just before this sequence number.
    Before(u64),
    /// The ones just after this sequence number.
    After(u64),
    /// A range a newer peer names that this build does not know. Asking for
    /// it is refused as unsupported.
    Unknown,
}

impl<'de> Deserialize<'de> for Range {
    /// Reads `"latest"`, `{"before": 5}` and `{"after": 5}`. Any other name is
    /// unknown, whatever comes with it.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let document = Value::deserialize(deserializer)?;
        let (name, seq) = match &document {
            Value::String(name) => (name.as_str(), None),
            Value::Object(fields) if fields.len() == 1 => {
                let field = fields.iter().next();
                field.map_or(("", None), |(name, seq)| (name.as_str(), seq.as_u64()))
            }
            _ => return Err(D::Error::custom("not a range")),
        };
        match (name, seq) {
            ("latest", None) => Ok(Self::Latest),
            ("before", Some(seq)) => Ok(Self::Before(seq)),
            ("after", Some(seq)) => Ok(Self::After(seq)),
            ("latest" | "before" | "after", _) => Err(D::Error::custom("not a range")),
            _ => Ok(Self::Unknown),
        }
    }
}

/// Who a message comes from, and whose request it carries.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sender {
    pub author: PrincipalId,
    /// The author's kind: an open name, least trusted when unknown.
    pub kind: PrincipalKind,
    /// The person the message goes back to: the author, or the person an
    /// authoring agent was asked by, or else that agent's owner.
    pub requester: PrincipalId,
    /// The owner of every agent the request passed through on its way
    /// here, the authoring agent's included. Empty for a person's own
    /// message, and always stated: a sender that does not say is not read
    /// as one whose request passed through nobody.
    #[serde(deserialize_with = "crate::wire::stated")]
    pub through: Vec<PrincipalId>,
}

impl Sender {
    /// A person's own message.
    pub fn person(author: PrincipalId, kind: PrincipalKind) -> Self {
        Self {
            requester: author.clone(),
            author,
            kind,
            through: Vec::new(),
        }
    }

    /// What an agent of `owner` sends: for the request its turn was started
    /// by, or on its own under its owner. `None` when the request would
    /// then be bounded by more people than one request may be
    /// ([`Sender::in_bounds`]): it goes no further.
    pub fn agent(
        author: PrincipalId,
        kind: PrincipalKind,
        owner: PrincipalId,
        started_by: Option<&Sender>,
    ) -> Option<Self> {
        let (requester, mut through) = match started_by {
            Some(request) => (request.requester.clone(), request.through.clone()),
            None => (owner.clone(), Vec::new()),
        };
        if !through.contains(&owner) {
            through.push(owner);
        }
        let sender = Self {
            author,
            kind,
            requester,
            through,
        };
        sender.in_bounds().then_some(sender)
    }

    /// Whether the request is bounded by no more people than one request
    /// may be ([`MAX_REQUESTERS`]). The list is measured before it is read,
    /// so one that came from elsewhere costs nothing to refuse.
    pub fn in_bounds(&self) -> bool {
        self.through.len() <= MAX_REQUESTERS && self.bounds().len() <= MAX_REQUESTERS
    }

    /// Everyone the request is bounded by: the person who asked and each
    /// owner it passed through, each once, the requester first.
    pub fn bounds(&self) -> Vec<PrincipalId> {
        let mut bounds = vec![self.requester.clone()];
        for owner in &self.through {
            if !bounds.contains(owner) {
                bounds.push(owner.clone());
            }
        }
        bounds
    }

    /// Whether the request is `person`'s own from end to end: they asked,
    /// and it passed through nobody's agents but their own.
    pub fn wholly(&self, person: &PrincipalId) -> bool {
        &self.requester == person && self.through.iter().all(|owner| owner == person)
    }
}

/// A direct conversation's two parties, in the one order they are stored
/// and looked up in.
pub fn dm_parties(one: &PrincipalId, other: &PrincipalId) -> [PrincipalId; 2] {
    if one <= other {
        [one.clone(), other.clone()]
    } else {
        [other.clone(), one.clone()]
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    /// Waiting to be sent to the agent's home.
    Pending,
    /// The home took it, and the agent has it.
    Taken,
    /// The home would not take it, by its owner's settings.
    Refused,
    /// The host withdrew it: the sender or the agent lost their place.
    Cancelled,
    /// The home keeps it until the agent's current turn ends: that turn is
    /// someone else's request. What the agent's owner sends it in a
    /// workspace their own backend hosts is never held.
    Held,
    /// The home let it go unread: the agent was gone, or its owner had
    /// closed it to the sender by the time its turn ended.
    Dropped,
    #[serde(other)]
    Unknown,
}

/// A change to the person's words. A previous delivery means the home
/// already took a version. Earlier replies cannot answer this version.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DeliveryUpdate {
    pub previous: Option<DeliveryId>,
    pub after: u64,
    pub retracted: bool,
    /// The agent marked this version read, even if its cursor was already ahead.
    pub read: bool,
}

/// One message on its way to one agent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub id: DeliveryId,
    /// Where the agent runs, and what that backend calls it.
    pub home: HomeId,
    pub agent: AgentRef,
    /// The agent as this organization knows it.
    pub principal: PrincipalId,
    pub conversation: ResourceId,
    pub seq: u64,
    /// The thread a reply belongs in: the message's root, or the message.
    pub thread: u64,
    pub sender: Sender,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<DeliveryUpdate>,
    /// The latest words while this delivery waits. Settled deliveries keep
    /// their identity for turns that cite them, but no copy of the words.
    pub body: String,
    pub state: DeliveryState,
    pub created_at_ms: i64,
}

impl Delivery {
    pub fn retracted(&self) -> bool {
        self.update.as_ref().is_some_and(|update| update.retracted)
    }

    /// Only a person can revise their words. A retraction carries no text.
    pub fn valid_update(&self) -> bool {
        self.update.is_none()
            || (self.sender.kind.is(PrincipalKind::PERSON)
                && (!self.retracted() || self.body.is_empty()))
    }

    /// The sequence is the message's own, including for a reply in a thread.
    pub fn words(&self, body: &str) -> String {
        if !self.valid_update() {
            return String::new();
        }
        let seq = self.seq;
        if self.retracted() {
            format!("The person took message {seq} back.")
        } else if self
            .update
            .as_ref()
            .is_some_and(|update| update.previous.is_some())
        {
            format!(
                "The person changed message {seq}. Please go by these; if what you already did differs, say so.\n\n{body}"
            )
        } else {
            body.to_owned()
        }
    }
}

/// Why a text is not acceptable.
pub(crate) fn check_text(text: &str, max_bytes: usize) -> Result<(), &'static str> {
    if text.trim().is_empty() {
        return Err("empty");
    }
    if text.len() > max_bytes {
        return Err("too_long");
    }
    if text
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\t'))
    {
        return Err("control_character");
    }
    Ok(())
}

/// Why a reaction is not acceptable. It is one short token: an emoji, or
/// a name a client shows as one. What it looks like is the client's.
pub(crate) fn check_reaction(emoji: &str) -> Result<(), &'static str> {
    if emoji.is_empty() {
        return Err("empty");
    }
    if emoji.len() > MAX_REACTION_BYTES {
        return Err("too_long");
    }
    if emoji
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err("not_one_token");
    }
    Ok(())
}

/// Why a message body is not acceptable. A message says something or
/// carries a file: beside files its text may be empty.
pub(crate) fn check_body(body: &str, has_files: bool) -> Result<(), &'static str> {
    if has_files && body.is_empty() {
        return Ok(());
    }
    // Allow CRLF in messages while keeping the signed bytes and size
    // limit intact. A bare carriage return is still a control character.
    if body.len() <= MAX_BODY_BYTES && body.contains("\r\n") {
        return check_text(&body.replace("\r\n", "\n"), MAX_BODY_BYTES);
    }
    check_text(body, MAX_BODY_BYTES)
}

/// Why a text is not one acceptable line of at most `max_bytes`.
pub(crate) fn check_line(line: &str, max_bytes: usize) -> Result<(), &'static str> {
    check_text(line, max_bytes)?;
    if line != line.trim() || line.contains(['\n', '\t']) {
        return Err("not_one_line");
    }
    Ok(())
}

/// Why what a person, an organization or a channel is called is not
/// acceptable: one line that shows what it holds. It keeps out what has no
/// place in any name: characters that are never drawn, that turn the reading
/// direction, or that draw a blank. It does not keep two names from looking
/// alike: where they must differ, as a channel's do, the caller checks that.
pub fn check_called(name: &str) -> Result<(), &'static str> {
    check_line(name, MAX_NAME_BYTES)?;
    if name.chars().any(is_unseen)
        || name
            .split_whitespace()
            .all(|word| word.chars().all(joins_letters))
    {
        return Err("invisible_character");
    }
    Ok(())
}

/// Whether `character` is one that formats text without being shown
/// (Unicode's general category Cf): the marks and overrides that reorder
/// what follows them, the joiners and spaces of no width, the tags. With
/// one in it `gpj.exe` can read as `exe.jpg`.
pub fn is_format(character: char) -> bool {
    matches!(
        u32::from(character),
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

/// What Unicode says may be left undrawn, the line and paragraph separators,
/// and the blank braille pattern. Not what [`joins_letters`].
pub(crate) fn is_unseen(character: char) -> bool {
    matches!(
        character,
        '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'
            | '\u{200e}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffc}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

/// What is undrawn too, and changes how the characters beside it are drawn:
/// some scripts and some emoji are written with it.
fn joins_letters(character: char) -> bool {
    matches!(character, '\u{200c}'..='\u{200d}' | '\u{fe00}'..='\u{fe0f}')
}

/// Why a channel name is not acceptable: it is called as a person or an
/// organization is, so it shows everything it holds.
pub(crate) fn check_name(name: &str) -> Result<(), &'static str> {
    check_called(name)
}

/// What a name looks like: its skeleton by Unicode's UTS 39, the same for two
/// names that a reader cannot tell apart, such as one with a Latin and one with
/// a Cyrillic а. A store keeps it beside a channel's name, to find one that
/// looks the same.
pub fn looks_like(name: &str) -> String {
    unicode_security::confusable_detection::skeleton(name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_beginning_is_cut_at_a_word_and_never_longer_than_its_room() {
        assert_eq!(beginning("short", 280), "short");
        let words = "word ".repeat(100);
        let cut = beginning(&words, 20);
        assert_eq!(cut, "word word word word…");
        assert!(cut.chars().count() <= 20);
        assert_eq!(beginning(&words, 22), "word word word word…");
        assert_eq!(beginning("one two three", 11), "one two…");
        let unspaced = "가".repeat(30);
        let cut = beginning(&unspaced, 10);
        assert_eq!(cut, format!("{}…", "가".repeat(9)));
        // Its second half is counted in characters, not bytes, as the
        // command's copy in `cli/lib/notify-command.mjs` counts it.
        assert_eq!(beginning("가나다라 bcdefgh", 11), "가나다라 bcdef…");
        assert_eq!(beginning("가나다라마 bcdefgh", 11), "가나다라마…");
    }

    /// A mark says that a message was there, and what its replies name it by.
    #[test]
    fn a_mark_is_a_name_and_nothing_else() {
        let whole: Message = serde_json::from_value(serde_json::json!({
            "id": "msg-1", "conversation": "general", "seq": 1, "author": "prn-bot",
            "onBehalfOf": ["prn-zoe"], "body": "done", "mentions": ["prn-mina"],
            "clientId": "c-1", "createdAtMs": 10, "editedAtMs": 20, "replies": 2,
            "notDelivered": [{"agent": "prn-lead", "limit": "agent.run"}],
            "reactions": [{"emoji": "+1", "by": ["prn-mina"]}],
            "attachments": [{"id": "att-1", "name": "a.png", "mediaType": "image/png",
                "bytes": 1, "sha256": "ab".repeat(32)}],
            "device": "mdev-1", "sentAtMs": 9,
            "log": {"seq": 1, "hash": "ab".repeat(32)},
            "signature": {"by": "mdev-1", "revision": 0, "value": "cd".repeat(64)},
        }))
        .expect("a message");
        assert!(whole.signed.is_some());
        let name = serde_json::json!({
            "id": "msg-1", "conversation": "general", "seq": 1, "author": "prn-bot",
            "onBehalfOf": [], "body": "", "mentions": [], "clientId": "c-1",
            "createdAtMs": 10, "deletedAtMs": 30, "replies": 2, "device": "mdev-1",
        });
        let mut swept = whole.clone();
        swept.mark(30);
        assert_eq!(serde_json::to_value(&swept).expect("encodes"), name);
        // The same of one that its author had deleted, with their signature.
        let mut deleted = whole.clone();
        deleted.empty(30, whole.signed);
        assert!(deleted.signed.is_some());
        deleted.mark(40);
        assert_eq!(serde_json::to_value(&deleted).expect("encodes"), name);
    }

    fn id(name: &str) -> PrincipalId {
        PrincipalId::new(name).expect("valid")
    }

    fn agent_kind() -> PrincipalKind {
        PrincipalKind::new("agent").expect("valid")
    }

    #[test]
    fn a_name_shows_everything_it_holds() {
        for right in [
            "Mina Park",
            "\u{bbfc}\u{c544}",
            "Zo\u{eb}",
            // What some scripts and some emoji are written with.
            "\u{0645}\u{06cc}\u{200c}\u{0646}\u{0627}",
            "Mina \u{1f469}\u{200d}\u{1f4bb}",
            "Mina \u{2764}\u{fe0f}",
        ] {
            assert_eq!(check_called(right), Ok(()), "{right:?}");
        }
        for unseen in [
            '\u{ad}',
            '\u{34f}',
            '\u{61c}',
            '\u{115f}',
            '\u{180e}',
            '\u{200b}',
            '\u{200e}',
            '\u{2028}',
            '\u{202e}',
            '\u{2063}',
            '\u{206a}',
            '\u{2800}',
            '\u{3164}',
            '\u{feff}',
            '\u{ffa0}',
            '\u{fffc}',
            '\u{e0061}',
        ] {
            let named = format!("Mi{unseen}na");
            assert_eq!(
                check_called(&named),
                Err("invisible_character"),
                "{unseen:?}"
            );
        }
        // Nor is a name made of nothing but what joins letters.
        for blank in ["\u{200d}", "\u{200c}\u{fe0f}", "\u{200d} \u{200d}"] {
            assert_eq!(check_called(blank), Err("invisible_character"), "{blank:?}");
        }
    }

    #[test]
    fn a_request_keeps_who_asked_and_gathers_every_owner_it_passes_through() {
        let person_kind = PrincipalKind::new("person").expect("valid");
        // Mina asks Theo's bot, which asks Mina's lead, which asks Mina's
        // reviewer.
        let asked = Sender::person(id("mina"), person_kind);
        assert_eq!(asked.bounds(), [id("mina")]);
        assert!(asked.wholly(&id("mina")));

        let relayed =
            Sender::agent(id("bot"), agent_kind(), id("theo"), Some(&asked)).expect("in bounds");
        assert_eq!(
            (&relayed.requester, &relayed.through),
            (&id("mina"), &vec![id("theo")])
        );
        // It is Mina's request and no longer wholly hers.
        assert!(!relayed.wholly(&id("mina")));
        assert!(!relayed.wholly(&id("theo")));

        let again =
            Sender::agent(id("lead"), agent_kind(), id("mina"), Some(&relayed)).expect("in bounds");
        assert_eq!(again.bounds(), [id("mina"), id("theo")]);
        assert!(!again.wholly(&id("mina")));
        let once_more = Sender::agent(id("reviewer"), agent_kind(), id("mina"), Some(&again))
            .expect("in bounds");
        assert_eq!(once_more.through, [id("theo"), id("mina")]);
    }

    #[test]
    fn what_an_agent_sends_on_its_own_is_its_owner_s() {
        let own = Sender::agent(id("lead"), agent_kind(), id("mina"), None).expect("in bounds");
        assert_eq!(
            (&own.requester, own.bounds()),
            (&id("mina"), vec![id("mina")])
        );
        assert!(own.wholly(&id("mina")));
        // And stays wholly hers through her other agents.
        let onward =
            Sender::agent(id("reviewer"), agent_kind(), id("mina"), Some(&own)).expect("in bounds");
        assert!(onward.wholly(&id("mina")));
    }

    #[test]
    fn a_request_is_bounded_by_only_so_many_people() {
        let person_kind = PrincipalKind::new("person").expect("valid");
        // A person asks, and the request passes through the agents of one
        // owner after another: as many people as a request may be bounded
        // by, the person included.
        let mut request = Some(Sender::person(id("asker"), person_kind));
        for hop in 1..MAX_REQUESTERS {
            let owner = id(&format!("owner-{hop}"));
            request = Sender::agent(id("agent"), agent_kind(), owner, request.as_ref());
        }
        let full = request.expect("as many people as a request may be bounded by");
        assert_eq!(full.bounds().len(), MAX_REQUESTERS);
        assert!(full.in_bounds());
        // One of those owners' agents may pass it on again. A further
        // owner's may not.
        assert!(Sender::agent(id("again"), agent_kind(), id("owner-3"), Some(&full)).is_some());
        assert_eq!(
            Sender::agent(id("next"), agent_kind(), id("one-more"), Some(&full)),
            None
        );
        // A list that came from elsewhere is measured as it is.
        let padded = Sender {
            through: vec![id("owner-1"); MAX_REQUESTERS + 1],
            ..full
        };
        assert!(!padded.in_bounds());
    }

    #[test]
    fn a_direct_conversation_s_parties_have_one_order() {
        assert_eq!(dm_parties(&id("b"), &id("a")), [id("a"), id("b")]);
        assert_eq!(
            dm_parties(&id("a"), &id("b")),
            dm_parties(&id("b"), &id("a"))
        );
    }
}
