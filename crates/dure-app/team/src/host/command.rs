//! What can be asked of a host, what it answers, and what it writes.

use std::borrow::Cow;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::ask::AskTo;
use super::log::Happened;
use super::signed::{SignedDelete, SignedEdit, SignedPost};
use crate::admission::{Counter, CounterKey, Limit, LimitPlace};
use crate::ask::{Answers, Ask, Question};
use crate::audit::AuditEntry;
use crate::conversation::{
    Conversation, Delivery, DeliveryState, Message, NotDelivered, PersonOrigin, SignedAs,
    Visibility,
};
use crate::decision::Decision;
use crate::file::{Received, Upload};
use crate::id::{
    AgentRef, AttachmentId, ClientId, DeliveryId, DeviceId, HomeId, InviteId, LimitKind,
    PrincipalId, QuoteId, ResourceId,
};
use crate::identity::{
    self, DeviceCertificate, EntryHash, InviteStatement, JoinAnswer, LogEntry, LogHead, PublicKey,
    Random, RootName,
};
use crate::member::{Charter, Device, Invite, Join, Person};
use crate::notify::{Alert, NotificationPref};
use crate::policy::{Actor, Context, DenyReason, RelationRow, RowError};
use crate::principal::PrincipalFacts;
use crate::quote::Quote;
use crate::retention::Retention;
use crate::wire::or_bare;

/// Who sends a command, as the transport proved it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Caller {
    /// The principal the transport authenticated: a person, or an invite.
    pub principal: PrincipalId,
    pub device: Option<DeviceId>,
    /// The backend the command came through, when the transport proves
    /// one: the link of a person's own backend. No command names its own.
    pub home: Option<HomeId>,
    /// Set by an agent's own backend when the command is the agent's. The
    /// caller must be the person who owns that agent, on the backend it
    /// runs on.
    pub acting: Option<Acting>,
    pub context: Context,
}

impl Caller {
    /// The caller as itself: the person on their device, speaking for no
    /// agent.
    pub(super) fn person(&self) -> Actor {
        Actor {
            device: self.device.clone(),
            ..Actor::of(self.principal.clone())
        }
    }
}

/// An agent acting through its backend.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Acting {
    pub agent: PrincipalId,
    /// The delivery that started the agent's current turn, as its backend
    /// recorded it. The host reads whose request it was from its own record
    /// of that delivery; the backend names nobody. `None` when the agent
    /// works under its owner alone, and a backend says so: a document that
    /// leaves this out is not read as one that claims the owner's
    /// authority.
    #[serde(deserialize_with = "crate::wire::stated")]
    pub for_delivery: Option<DeliveryId>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "do", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum Command {
    /// Makes a channel. The host gives it its id. Sent again under the
    /// same client id, it names the channel it made the first time.
    CreateChannel {
        name: String,
        visibility: Visibility,
        client_id: ClientId,
    },
    /// Opens the direct conversation with `with`, or names the one that
    /// exists: sent again, it opens nothing more. `via` is a conversation
    /// both can read: nobody is reached who shares none. An agent and its
    /// owner need none: each is the other's to reach (#2651).
    OpenDm {
        with: PrincipalId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        via: Option<ResourceId>,
    },
    Join {
        conversation: ResourceId,
    },
    Leave {
        conversation: ResourceId,
    },
    /// Puts another person of the organization in a channel the caller is
    /// a member of: the way into a private one. They are there as what
    /// they are in the organization, so someone who only views it only
    /// reads.
    AddMember {
        conversation: ResourceId,
        person: PrincipalId,
    },
    /// Seals the organization the caller founded, with the first entry of
    /// its membership log and their word on their device. It has nobody in
    /// it before.
    Seal {
        certificate: Box<LogEntry>,
        device_certificate: Box<DeviceCertificate>,
    },
    /// Opens again an organization its host froze, as an owner present at
    /// the device (D0 6), answering the freeze numbered `freeze`: the newest,
    /// as `hello` says. One signed for an earlier freeze opens no later one.
    /// The host freezes it by itself ([`freeze`]): that only takes away, and
    /// asks nobody.
    ///
    /// [`freeze`]: super::freeze
    Unfreeze {
        freeze: u64,
    },
    /// Invites one person, as the owner who sends it signed. The host gives
    /// the invite its id. Sent again, it names the invite it made the first
    /// time.
    Invite {
        statement: InviteStatement,
    },
    /// Spends an invite of the caller's own.
    CancelInvite {
        key: PublicKey,
    },
    /// The owner who invited someone answers their join, from the device
    /// that signed the answer.
    AnswerJoin {
        principal: PrincipalId,
        answer: Box<JoinAnswer>,
    },
    /// Someone who waits shows what they committed to, once they hold an
    /// answer.
    RevealJoin {
        random: Random,
    },
    /// Makes someone who waits a member, by the next entry of the log.
    ConfirmMember {
        certificate: Box<LogEntry>,
    },
    /// Turns away someone who waits. Nothing is signed about them: what an
    /// owner signs says something of a member.
    RefuseJoin {
        principal: PrincipalId,
    },
    /// Takes a member out of the organization for good, by the next entry of
    /// the log.
    RemoveMember {
        statement: Box<LogEntry>,
    },
    /// The caller leaves the organization for good, by the next entry of the
    /// log.
    LeaveOrganization {
        statement: Box<LogEntry>,
    },
    /// Gives the host the next entry of a log it lost the end of, as an app
    /// kept it. One that let someone in comes with their word on their
    /// device.
    ExtendLog {
        entry: Box<LogEntry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_certificate: Option<Box<DeviceCertificate>>,
    },
    /// Gives the host an entry the caller's app had in its log, where the
    /// host's log has another one. The host keeps it beside the log for other
    /// apps to read, and does nothing it says.
    KeepSuperseded {
        entry: Box<LogEntry>,
    },
    /// Makes an agent of the caller's own backend known here, or names the
    /// principal it already has, and says which agents manage it, nearest
    /// first. An agent is never known without its chain, so a registration
    /// that leaves the chain out is none.
    RegisterAgent {
        agent: AgentRef,
        managers: Vec<PrincipalId>,
    },
    /// Says which agents manage an agent, nearest first, as its backend
    /// reads them. The chain only ever narrows what the agent may do.
    SetManagers {
        agent: PrincipalId,
        managers: Vec<PrincipalId>,
    },
    /// Seats an agent in a channel. Every agent that manages it must be
    /// seated there too: already, or by this command when `with_managers`.
    SeatAgent {
        conversation: ResourceId,
        agent: PrincipalId,
        #[serde(default)]
        with_managers: bool,
    },
    UnseatAgent {
        conversation: ResourceId,
        agent: PrincipalId,
    },
    /// Posts a message, as a reply when `thread` names a message.
    Post {
        conversation: ResourceId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<u64>,
        body: String,
        #[serde(default)]
        mentions: Vec<PrincipalId>,
        /// Files of the author's own, received for this conversation and
        /// carried by no message yet.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<AttachmentId>,
        client_id: ClientId,
        /// What an agent asks its person with it, in their direct
        /// conversation ([`crate::ask`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ask: Option<Box<Question>>,
        /// Which message of the same direct conversation it answers or
        /// refers to. With a value it answers a question, and its words are
        /// the value's: its own text is empty.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answers: Option<Box<Answers>>,
        /// The agent's own message whose files these replace, in its direct
        /// conversation with its person. One that was replaced already
        /// stands for its newest version.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replaces: Option<u64>,
        /// The author's signature. In a team organization every person's
        /// message has one, and an agent's has none.
        #[serde(flatten)]
        signed: Option<SignedPost>,
    },
    /// Records a file whose bytes the host's adapter received for a
    /// conversation. No document is this command: only the adapter that
    /// measured the bytes builds it, so nobody else says how large a file
    /// is or what its hash is.
    #[serde(skip)]
    Upload {
        conversation: ResourceId,
        name: String,
        received: Received,
        client_id: ClientId,
    },
    Edit {
        conversation: ResourceId,
        seq: u64,
        body: String,
        /// As for a post.
        #[serde(flatten)]
        signed: Option<SignedEdit>,
    },
    Delete {
        conversation: ResourceId,
        seq: u64,
        /// As for a post.
        #[serde(flatten)]
        signed: Option<SignedDelete>,
    },
    /// Removes someone else's message, as a moderator. `name` is the message
    /// as the moderator's app showed it, so that a host takes down no other at
    /// that number.
    Moderate {
        conversation: ResourceId,
        seq: u64,
        name: RootName,
    },
    /// Gives a message one reaction of the caller's, or with `on: false`
    /// takes it back. Doing either twice changes nothing.
    React {
        conversation: ResourceId,
        seq: u64,
        emoji: String,
        on: bool,
    },
    /// The agent that asked a question says what became of it.
    SetAsk {
        conversation: ResourceId,
        seq: u64,
        to: AskTo,
    },
    /// An agent's backend says what became of a delivery.
    Settle {
        delivery: DeliveryId,
        settlement: Settlement,
    },
    /// Says the caller has read a conversation up to `seq`. It only ever
    /// moves forward, so two devices cannot undo each other.
    MarkRead {
        conversation: ResourceId,
        seq: u64,
    },
    /// Says what of a conversation alerts the caller, or with no
    /// conversation, what does wherever they said nothing else. With no
    /// `to`, what was said there is forgotten. A document says both: one
    /// that leaves the conversation out is not read as meaning every
    /// conversation, nor one that leaves `to` out as forgetting.
    SetNotifications {
        #[serde(deserialize_with = "crate::wire::stated")]
        conversation: Option<ResourceId>,
        #[serde(deserialize_with = "crate::wire::stated")]
        to: Option<NotificationPref>,
    },
    /// Stops what a person and their agents write from alerting the
    /// caller, or with `on: false`, lets it alert them again.
    MutePerson {
        person: PrincipalId,
        on: bool,
    },
    /// Follows the thread a message belongs to, so that replies in it
    /// alert the caller, or with `on: false`, stops following it.
    FollowThread {
        conversation: ResourceId,
        seq: u64,
        on: bool,
    },
    /// Sets how much of something may happen: for the organization, one
    /// conversation or one principal. With no `to`, the limit set there is
    /// removed and the next wider one holds again. A document says which:
    /// one that leaves `to` out is not read as taking a limit away.
    SetLimit {
        limit: LimitKind,
        place: LimitPlace,
        #[serde(deserialize_with = "crate::wire::stated")]
        to: Option<Limit>,
    },
    /// Sets how long messages are kept: in one conversation, or with none,
    /// in the organization. With no `to`, what was set there is removed
    /// and the next wider one holds again. A document says both: one that
    /// leaves the conversation out is not read as meaning every
    /// conversation, nor one that leaves `to` out as keeping everything.
    SetRetention {
        #[serde(deserialize_with = "crate::wire::stated")]
        conversation: Option<ResourceId>,
        #[serde(deserialize_with = "crate::wire::stated")]
        to: Option<Retention>,
    },
    /// Keeps what the person answered on the card of message `seq`'s
    /// question as decided for its project (#2846): every agent of the
    /// project reads it before it asks. Only the person keeps one, and kept
    /// again it is the same decision.
    KeepDecision {
        conversation: ResourceId,
        seq: u64,
    },
    /// Takes a decision away. Only the person does.
    RemoveDecision {
        number: u64,
    },
    /// Mints (or returns an existing) verifiable reference to a single
    /// person-authored message or answered non-secret question (#5695).
    Quote {
        conversation: ResourceId,
        seq: u64,
    },
    /// A command this build does not know. It is refused, never guessed at.
    #[serde(other)]
    Unsupported,
}

impl Command {
    /// The id its sender gave it, for a command that makes something: sent
    /// again with the same one, it makes it once. Any other command is safe to
    /// repeat as it is, and names none.
    pub fn client_id(&self) -> Option<&ClientId> {
        match self {
            Self::CreateChannel { client_id, .. }
            | Self::Post { client_id, .. }
            | Self::Upload { client_id, .. } => Some(client_id),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Settlement {
    /// The agent has it.
    Taken,
    Refused,
    /// It waits at the agent's backend until the agent's turn ends. The
    /// backend says what became of it then: taken, or dropped.
    Held,
    /// It waited, and was let go unread.
    Dropped,
    /// Something a newer backend says became of a delivery that this
    /// build does not know. It settles nothing: the command is refused as
    /// one this build does not know, and no other part of it is lost.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "reply",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Reply {
    Done,
    Conversation {
        id: ResourceId,
    },
    Invited {
        invite: InviteId,
    },
    /// They are a member now. `left_out` are the conversations of the invite
    /// they could not be put in any more.
    Confirmed {
        left_out: Vec<ResourceId>,
    },
    Agent {
        principal: PrincipalId,
    },
    Posted {
        seq: u64,
        /// The agents the message did not reach, as the message records
        /// them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        not_delivered: Vec<NotDelivered>,
    },
    /// The file is kept, under this id, for its uploader to attach.
    Uploaded {
        attachment: AttachmentId,
    },
    /// The decision is kept under `number`. `left` is the oldest of its
    /// project, which it pushed out: a project keeps at most
    /// [`MAX_DECISIONS`](crate::decision::MAX_DECISIONS).
    Decided {
        number: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        left: Option<Box<Decision>>,
    },
    /// A verifiable quote reference minted for the named message (#5695).
    Quoted {
        id: QuoteId,
    },
    /// A reply a newer host gave that this build does not know. The
    /// command was carried out; no more is known of what it answered.
    #[serde(other)]
    Unknown,
}

/// A short name for why something a request said is not acceptable, such
/// as `too_long`. The names this build gives are its own; one a newer host
/// gives is carried as it came.
pub type Why = Cow<'static, str>;

/// Why a command was not carried out, or a query not answered. Nothing was
/// changed.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    remote = "Self",
    tag = "refused",
    content = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Refusal {
    Denied(DenyReason),
    /// A relation row the command would write is not one that may exist.
    Row(RowError),
    UnknownConversation,
    UnknownMessage,
    UnknownPrincipal,
    /// No such delivery to an agent of the caller's. One that went to
    /// someone else's agent is as unknown as one that does not exist.
    UnknownDelivery,
    /// The delivery an agent's turn is said to have started with is not one
    /// its backend took.
    DeliveryNotTaken,
    /// The command needs the caller's own backend, and the transport proved
    /// none.
    NoHome,
    /// The caller's backend is not the one the agent runs on.
    WrongHome,
    /// Only a backend says this for its person. An agent does not.
    BackendOnly,
    /// Only a person says this, about themselves. An agent does not: not
    /// for itself, and not for its owner.
    PersonOnly,
    /// Only a person is muted, or put in a conversation by someone else.
    NotAPerson,
    /// The person has no place in the organization: removed, not yet
    /// confirmed, or never in it.
    NotInOrganization,
    TooManyMuted,
    NameTaken,
    /// The client id was already used for something else: another message,
    /// another file, another channel.
    ClientIdReused,
    /// The organization exists: it is founded and sealed once, and no
    /// request does it over again.
    AlreadyFounded,
    /// The caller is no longer in the organization. The proof is the entry of
    /// the log that says so: an owner signed it, or the caller themselves
    /// when they left.
    Revoked {
        proof: Box<LogEntry>,
        /// The log as far as that entry, for a caller who asked for it
        /// ([`Query::Members`](super::Query::Members)): what follows the entry
        /// they named, in order, at most
        /// [`MAX_REVOKED_ENTRIES`](super::MAX_REVOKED_ENTRIES). Who signed the proof may
        /// have become an owner since they last read it. Where the proof is
        /// not yet among these, they ask again from the last one.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        entries: Vec<LogEntry>,
    },
    /// The owner turned the caller away before they were a member.
    JoinRefused,
    /// Who the command is about is a member already.
    AlreadyMember,
    /// No invite of the caller's own has this key.
    UnknownInvite,
    /// The join has an answer, and there is only ever one.
    AlreadyAnswered,
    /// A joiner shows nothing before the owner answered them.
    NotAnswered,
    /// An entry of the membership log is signed, and may not follow. The name
    /// says which rule it breaks.
    InvalidEntry(Why),
    /// An entry is not the next one of the host's log, whose newest has this
    /// number: someone else was faster, or the host lost some.
    LogOutOfOrder {
        seq: u64,
    },
    /// An entry follows another one than the host's log has at that number,
    /// which is this: the two are different histories.
    LogConflict(LogHead),
    /// A signature does not hold, or is not on what it was sent for. The
    /// name says which one.
    InvalidSignature(Why),
    /// The invite gives more than one may, or lasts longer.
    InvalidInvite(Why),
    /// The invite is spent: someone began to join with it, its maker
    /// cancelled it or is gone, or it was tried too often.
    InviteUsed,
    InviteExpired,
    /// What a joiner shows is not what they committed to.
    CommitmentMismatch,
    /// A document has a key under which anyone can sign. No such key is ever
    /// decoded ([`PublicKey::from_bytes`]), so whoever reads a caller's
    /// document answers this, and no transition does. An entry of the log
    /// with such a key reads as one of a kind this build does not know.
    InvalidKey,
    /// A key is someone's already, or the same one is offered twice: for a
    /// person and for their device. Each has one of its own.
    KeyInUse,
    InvalidName(Why),
    InvalidBody(Why),
    InvalidReaction(Why),
    InvalidFile(Why),
    InvalidSearch(Why),
    /// What a message asks can't be asked, or not there, or not changed so.
    InvalidAsk(Why),
    /// What a message answers can't be answered so.
    InvalidAnswer(Why),
    /// What a message would replace can't be replaced so.
    InvalidReplacement(Why),
    /// What the person would keep can't be decided for a project: no
    /// question answered on its card, a permission, or one asked for no
    /// project.
    InvalidDecision(Why),
    /// No such verifiable quote reference exists.
    UnknownQuote,
    /// That message cannot be quoted or resolved as a verifiable quote
    /// (for example: not authored by a person, deleted, unanswered, or a secret).
    InvalidQuote(Why),
    TooManyAttachments,
    /// No such file for the author to attach, or for the asker to fetch
    /// through that message. Someone else's file, one of another
    /// conversation and one a message already carries are as unknown as one
    /// that does not exist.
    UnknownAttachment,
    /// The host's disk has less free than it keeps: it takes no more files
    /// for now, or nothing more at all ([`Disk`](super::Disk)).
    DiskLow,
    /// The message carries as many reactions, or as many kinds of them, as
    /// one message may.
    TooManyReactions,
    TooManyMentions,
    /// A mentioned principal cannot read the conversation, or is no party
    /// of a direct one.
    MentionOutside,
    /// Only people and agents are mentioned or written to.
    NotAddressable,
    /// The two share no conversation the command named.
    NotShared,
    /// A direct conversation is neither joined nor left.
    NotAChannel,
    /// An agent that manages the one being seated is not seated.
    ManagerNotSeated,
    TooManyManagers,
    /// A manager is an agent of the same owner, other than the agent itself.
    NotAManager,
    /// The request has passed through the agents of more owners than one
    /// request may.
    TooManyHops,
    NotAnAgent,
    /// Too much of it for now. With `digest`, whoever sent it gathers what
    /// it has into one and comes back at `until_ms`.
    Limited {
        limit: LimitKind,
        digest: bool,
        until_ms: Option<i64>,
    },
    /// The host has no place for the request just now, or its store cannot be
    /// reached. The same request may be sent again after this long. Whatever
    /// carries requests answers it, and no transition does.
    Busy {
        retry_after_ms: u64,
    },
    /// The organization was frozen by whoever runs its host.
    Frozen,
    /// The request relies on something this host does not do
    /// ([`Host::speaks`](super::Host::speaks)).
    FeatureMissing {
        feature: String,
    },
    /// Whoever opened the connection proved who they are with something that
    /// may not ask for this kind: a device where an invite joins, or an
    /// invite where a member asks or changes something. The use is counted
    /// all the same.
    KindNotAllowed,
    /// An edit or a deletion is not the next version of its message, which is
    /// at this one: someone was faster, or the app missed some.
    EditOutOfOrder {
        revision: u64,
    },
    /// An unfreeze answers another freeze than the newest, which is this
    /// one: it was signed for an earlier freeze, and opens no later one.
    FreezeMismatch {
        freeze: u64,
    },
    /// What the caller's device confirmed names another client id than the
    /// command does ([`Command::client_id`]).
    ClientIdMismatch,
    /// One thing that was asked for is larger than an answer may be.
    TooLarge,
    /// A limit this build does not ask.
    UnknownLimit,
    InvalidLimit(Why),
    InvalidRetention(Why),
    /// A command or query this build does not know.
    Unsupported,
    /// A refusal a newer host gave that this build does not know. Nothing
    /// was done, and no more is known of why.
    #[serde(other)]
    Unknown,
}

impl Serialize for Refusal {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Refusal::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for Refusal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        or_bare(deserializer, "refused", |document| {
            Refusal::deserialize(document)
        })
    }
}

impl From<DenyReason> for Refusal {
    fn from(reason: DenyReason) -> Self {
        Self::Denied(reason)
    }
}

/// One thing for the store to write. A transition's changes are applied
/// together.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Change {
    /// Makes the organization, as the first change of its store. A personal
    /// one's charter also makes its one person ([`Charter::person`]).
    Found(Charter),
    /// The host froze the organization, as its freeze numbered `number`, the
    /// one after the last: from now on it is read-only, but for what its
    /// owners do about an incident, anyone's leave, and the membership
    /// entries owners signed ([`goes_on_frozen`](super::goes_on_frozen)).
    Freeze {
        number: u64,
    },
    /// An owner opened the organization again.
    Unfreeze,
    /// Someone new, whom the membership log does not have yet.
    AddPerson {
        facts: PrincipalFacts,
        person: Box<Person>,
    },
    /// A device of someone on record. One with the same id, of someone who is
    /// gone, makes room for it.
    AddDevice(Device),
    /// Keeps the certificate of the device it names.
    CertifyDevice(DeviceCertificate),
    /// A connection was opened with the device's key, so often by now.
    UseDevice {
        device: DeviceId,
        uses: u64,
    },
    /// Appends an entry to the membership log, with its hash, and makes what
    /// it says hold: whoever it lets in is active, and no longer until a
    /// time; the standing of whoever it takes out has ended. On their record
    /// its number says when.
    Record {
        entry: Box<LogEntry>,
        hash: EntryHash,
    },
    /// Keeps an entry beside the membership log, after those that are there.
    /// Nothing it says holds here.
    Supersede {
        /// Who sent it.
        by: PrincipalId,
        entry: Box<LogEntry>,
        hash: EntryHash,
    },
    /// A new invite, which is a principal too.
    AddInvite {
        facts: PrincipalFacts,
        invite: Invite,
    },
    /// Replaces the invite with this id.
    PutInvite(Invite),
    /// Replaces how someone who waits asked to join.
    SetJoin {
        principal: PrincipalId,
        join: Box<Join>,
    },
    /// Ends the standing of someone who waited to be let in. It still runs
    /// out when it would have.
    TurnAway(PrincipalId),
    /// Removes someone the membership log never had, with their device: as
    /// if they had never come.
    Forget(PrincipalId),
    PutConversation(Conversation),
    /// Remembers which conversation a creator's request made, so that the
    /// same request sent again makes nothing more.
    Requested {
        by: PrincipalId,
        client_id: ClientId,
        conversation: ResourceId,
    },
    /// A new agent principal, with where it runs.
    AddAgent {
        id: PrincipalId,
        facts: PrincipalFacts,
        home: HomeId,
        agent: AgentRef,
    },
    /// Replaces the agents that manage an agent.
    SetManagers {
        agent: PrincipalId,
        managers: Vec<PrincipalId>,
    },
    AddRelation(RelationRow),
    /// Revokes the row with this id. The row comes whole, so what follows
    /// a change can say what was taken away.
    RevokeRelation(RelationRow),
    /// Appends the message, makes its sequence number the conversation's
    /// newest, counts it on the message it replies to, and records that it
    /// carries its files.
    AppendMessage(Box<Message>),
    EditMessage {
        conversation: ResourceId,
        seq: u64,
        body: String,
        edited_at_ms: i64,
        /// The signature in the place of the one it had.
        signed: Option<SignedAs>,
    },
    /// Replaces where the question a message asks stands. One that is open
    /// waits for the person; any other no longer does.
    SetAsk {
        conversation: ResourceId,
        seq: u64,
        ask: Box<Ask>,
    },
    /// Says which message is the next version of this one, or that none is.
    SetReplacedBy {
        conversation: ResourceId,
        seq: u64,
        by: Option<u64>,
    },
    /// Takes away what the message said and whom it named, its reactions, its
    /// files with their bytes, what it asked or answered and the time it was
    /// sent, and marks it deleted ([`Message::empty`]). Its place stays, and
    /// so does what names it.
    DeleteMessage {
        conversation: ResourceId,
        seq: u64,
        deleted_at_ms: i64,
        /// The author's signature on the deletion, in the place of the one
        /// the message had. `None` when a moderator removed it.
        signed: Option<SignedAs>,
    },
    /// Keeps a file that was received, with its bytes.
    PutUpload(Upload),
    /// Adds `principal`'s reaction to the message, or takes it away. A
    /// kind nobody gives any more is gone from the message.
    SetReaction {
        conversation: ResourceId,
        seq: u64,
        principal: PrincipalId,
        emoji: String,
        on: bool,
    },
    AddDelivery(Delivery),
    /// Replace the contents of a waiting delivery without moving it in line.
    ReviseDelivery(Delivery),
    /// What became of a delivery. It is sent no more, and its copy of the
    /// text goes; the row stays, as the record a turn it started acts by.
    SettleDelivery {
        id: DeliveryId,
        state: DeliveryState,
    },
    /// Stores what `principal` chose for one conversation, or with none,
    /// for every conversation they chose nothing else for. Or forgets it.
    SetNotifications {
        principal: PrincipalId,
        conversation: Option<ResourceId>,
        to: Option<NotificationPref>,
    },
    /// Adds `person` to the people `principal` muted, or takes them out.
    Mute {
        principal: PrincipalId,
        person: PrincipalId,
        on: bool,
    },
    /// Records whether `principal` follows the thread of `root`, as they
    /// said or as replying in it implies.
    Follow {
        principal: PrincipalId,
        conversation: ResourceId,
        root: u64,
        on: bool,
    },
    /// Queues an alert for whatever sends alerts to a person's devices.
    Alert(Alert),
    /// Stores the retention of one conversation, or with none named, of
    /// the organization. Or removes it.
    SetRetention {
        conversation: Option<ResourceId>,
        to: Option<Retention>,
    },
    /// Removes every message of the conversation up to `through`, with
    /// its reactions, its files and their bytes, and who followed its
    /// thread, and records on the conversation that they are gone. A
    /// delivery made of one of them loses its copy of the text and stays
    /// as a record: an agent's turn may still name it as what it started
    /// with.
    ///
    /// The first message of a thread that has a reply beyond `through` is not
    /// removed. A mark of it stays ([`Message::mark`]), with who follows the
    /// thread, until a purge takes the last reply: what people sign of a
    /// reply names that message, and whoever wrote one can always delete it.
    Purge {
        conversation: ResourceId,
        through: u64,
        at_ms: i64,
    },
    /// Removes a file no message carries, with its bytes.
    DropUpload {
        conversation: ResourceId,
        id: AttachmentId,
    },
    /// Keeps a decision of the person's for its project.
    PutDecision(Box<Decision>),
    /// Takes the decision numbered `number` away.
    DropDecision {
        number: u64,
    },
    /// Keeps a verifiable quote reference to one person-authored message.
    PutQuote(Box<Quote>),
    /// Records or clears how a person's message arrived when the backend
    /// checked its connection (`app` or `phone`, or `None` after an unverified
    /// edit). Never taken from a request body (#5695).
    SetMessageOrigin {
        conversation: ResourceId,
        seq: u64,
        origin: Option<PersonOrigin>,
    },
    /// Appends an entry to the audit log. It names its own place and the
    /// hash of the entry before it: a store that finds either wrong
    /// refuses the whole change set.
    Audit(AuditEntry),
    /// Stores the limit of `limit` at `place`, or removes it.
    SetLimit {
        limit: LimitKind,
        place: LimitPlace,
        to: Option<Limit>,
    },
    /// Replaces what is counted under `key`.
    Count {
        key: CounterKey,
        counter: Counter,
    },
    /// Moves a principal's read mark in a conversation.
    MarkRead {
        principal: PrincipalId,
        conversation: ResourceId,
        seq: u64,
    },
    /// Appends an entry to the organization's log, under the next sequence
    /// number.
    Log {
        at_ms: i64,
        happened: Happened,
    },
}

impl Change {
    /// Whether it adds to what the organization keeps. Such a change is not
    /// taken while the disk is full ([`Disk::Full`](super::Disk)). What
    /// takes something away is, and so is what is small and goes with
    /// reading and taking away: settings, read marks, counts, and what the
    /// logs say of them.
    pub fn adds(&self) -> bool {
        match self {
            Self::Found(_)
            | Self::AddPerson { .. }
            | Self::AddDevice(_)
            | Self::CertifyDevice(_)
            | Self::Supersede { .. }
            | Self::AddInvite { .. }
            // What a join brings while it waits: it goes on only once there
            // is room for whoever it lets in.
            | Self::SetJoin { .. }
            | Self::PutConversation(_)
            | Self::Requested { .. }
            | Self::AddAgent { .. }
            | Self::AddRelation(_)
            | Self::AppendMessage(_)
            | Self::EditMessage { .. }
            | Self::PutUpload(_)
            | Self::PutDecision(_)
            | Self::PutQuote(_)
            | Self::AddDelivery(_) => true,
            Self::SetReaction { on, .. } => *on,
            // An entry that lets someone in adds them, and one of a kind this
            // build does not read takes room like any other. A removal and a
            // leave take away, and are taken on a full disk. Every kind is
            // named, so that a new one is decided here.
            Self::Record { entry, .. } => match &entry.statement.change {
                identity::Change::Member { .. } | identity::Change::Unknown => true,
                identity::Change::Removal { .. } | identity::Change::Leave { .. } => false,
            },
            // A device's count of its hellos rises whatever the host answers,
            // also on a full disk.
            Self::UseDevice { .. }
            | Self::PutInvite(_)
            | Self::TurnAway(_)
            | Self::Forget(_)
            | Self::SetManagers { .. }
            | Self::RevokeRelation(_)
            // Where a question stands is one small mark on its message.
            | Self::SetAsk { .. }
            // So is the verified connection origin of a person's message.
            | Self::SetMessageOrigin { .. }
            // So is which version of it is the next.
            | Self::SetReplacedBy { .. }
            | Self::DeleteMessage { .. }
            | Self::ReviseDelivery(_)
            | Self::SettleDelivery { .. }
            | Self::SetNotifications { .. }
            | Self::Mute { .. }
            | Self::Follow { .. }
            | Self::Alert(_)
            | Self::SetRetention { .. }
            | Self::Purge { .. }
            | Self::DropUpload { .. }
            | Self::DropDecision { .. }
            | Self::Audit(_)
            | Self::SetLimit { .. }
            | Self::Count { .. }
            | Self::MarkRead { .. }
            | Self::Log { .. }
            // Whether it is frozen is one mark on the organization.
            | Self::Freeze { .. }
            | Self::Unfreeze => false,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Outcome {
    pub changes: Vec<Change>,
    pub reply: Reply,
    /// What to do once the changes are stored.
    pub effects: Vec<Effect>,
}

/// Something for whatever runs a host to do after it stored a transition's
/// changes. None is kept: a host that stops before it did one has no
/// connection left to close.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Effect {
    /// Closes every connection these devices have open, streams included.
    CloseConnections { devices: Vec<DeviceId> },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::{Handle, PrincipalId, RoleName};
    use crate::identity::{self, Departed, Entry, EntryHash, Member, PublicKey, Signature, Signed};

    fn record(change: identity::Change) -> Change {
        Change::Record {
            entry: Box::new(Signed {
                statement: Entry {
                    seq: 2,
                    prev: EntryHash::new([1; 32]),
                    change,
                },
                signature: Signature::new([0; 64]),
            }),
            hash: EntryHash::new([2; 32]),
        }
    }

    /// Whoever has to be taken out is, on a full disk, and whoever would
    /// be let in waits for room: what comes back with a removal or a leave
    /// adds nothing, and a member's entry does.
    #[test]
    fn a_removal_and_a_leave_add_nothing_and_letting_someone_in_does() {
        let principal = PrincipalId::new("prn-theo").expect("an id");
        let key = PublicKey::from_bytes([0x21; 32]).expect("a key");
        let departed = Departed {
            principal: principal.clone(),
            person_key: key,
            at_ms: 0,
        };
        let member = Member {
            principal: principal.clone(),
            person_key: key,
            role: RoleName::new("organization.member").expect("a role"),
            handle: Handle::new("theo").expect("a handle"),
            display_name: "Theo".to_string(),
        };
        let by = PrincipalId::new("prn-mina").expect("an id");
        let taken_out = [
            record(identity::Change::Removal {
                by: by.clone(),
                departed: departed.clone(),
            }),
            record(identity::Change::Leave { departed }),
            Change::TurnAway(principal.clone()),
            Change::Forget(principal.clone()),
        ];
        for change in &taken_out {
            assert!(!change.adds(), "{change:?}");
        }
        let let_in = record(identity::Change::Member { by, member });
        assert!(let_in.adds());
        // An entry of a kind this build does not read takes room too.
        assert!(record(identity::Change::Unknown).adds());
    }
}
