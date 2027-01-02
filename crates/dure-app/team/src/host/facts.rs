//! What the host role asks about an organization, beyond the policy facts.

use super::log::LogEntry;
use super::search::SearchCursor;
use crate::admission::{Counter, CounterKey, Limit, LimitPlace};
use crate::audit::{AuditEntry, AuditRecord, Denial, Window};
use crate::conversation::{Conversation, Delivery, Message, PersonOrigin, Range};
use crate::decision::Decision;
use crate::file::Upload;
use crate::id::{
    AgentRef, AttachmentId, ClientId, DeliveryId, DeviceId, Handle, HomeId, InviteId, LimitKind,
    PrincipalId, QuoteId, ResourceId, RoleName,
};
use crate::identity::{self, EntryHash, Membership, PublicKey};
use crate::member::{Charter, Device, Invite, Person};
use crate::notify::NotificationPref;
use crate::policy::PolicyFacts;
use crate::quote::Quote;
use crate::retention::Retention;

/// Which of a conversation's messages a page is read from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Among {
    /// Its top-level messages.
    TopLevel,
    /// The replies to the top-level message with this number.
    Replies(u64),
    /// Every message, top-level ones and replies alike.
    All,
}

impl Among {
    /// Whether a message with `thread_root` is one of these.
    pub fn holds(self, thread_root: Option<u64>) -> bool {
        match self {
            Self::TopLevel => thread_root.is_none(),
            Self::Replies(root) => thread_root == Some(root),
            Self::All => true,
        }
    }
}

/// What the disk a store writes to has left.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Disk {
    #[default]
    Enough,
    /// Too little for files. Messages are still taken: a team that could
    /// not talk could not say its disk is full.
    Low,
    /// Too little for anything that adds to what is kept
    /// ([`Change::adds`](super::Change::adds)).
    Full,
}

/// One organization, as its host's store holds it. Every method is a keyed
/// lookup or a bounded page. The policy facts it extends also answer for the
/// organization's messages: a message's parent is its conversation and its
/// owner is its author; an agent's owner is the person it belongs to. What
/// the rules of the membership log ask of it ([`Membership`]) is answered
/// from the same records.
pub trait HostFacts: PolicyFacts + Membership {
    /// What the organization was founded as, once it was.
    fn charter(&self) -> Option<Charter>;

    /// Whether its host froze the organization, and no owner opened it again
    /// since.
    fn frozen(&self) -> bool;

    /// The number of the newest freeze of the organization, which an unfreeze
    /// answers: 0 while its host never froze it.
    fn freezes(&self) -> u64;

    /// A person on record: in the membership log, or waiting for it.
    fn person_record(&self, id: &PrincipalId) -> Option<Person>;

    /// Whose `handle` it is: a member's, for good, or that of someone who
    /// waits. What a member wrote stays under their handle after they are
    /// gone, so nobody else gets it. Whoever was turned away has none.
    fn person_called(&self, handle: &Handle) -> Option<PrincipalId>;

    /// The people the membership log does not have: who waits for it, or was
    /// turned away. In id order after `after`, at most `limit`.
    fn uncertified(&self, after: Option<&PrincipalId>, limit: usize) -> Vec<Person>;

    /// The membership log after entry `seq`, in its order, at most `limit`.
    fn membership_after(&self, seq: u64, limit: usize) -> Vec<identity::LogEntry>;

    /// The entry with this hash, when it is kept beside the membership log.
    fn superseded(&self, hash: &EntryHash) -> Option<identity::LogEntry>;

    /// The entries kept beside the membership log, in the order they came,
    /// without the first `count`, at most `limit`.
    fn superseded_after(&self, count: u64, limit: usize) -> Vec<identity::LogEntry>;

    /// How many of the entries kept beside the membership log `sender` sent.
    fn superseded_by(&self, sender: &PrincipalId) -> u64;

    /// The whole record of a device people use here.
    fn device_record(&self, id: &DeviceId) -> Option<Device>;

    /// Whose `key` is: the person's, or the person's whose device it is on
    /// record for.
    fn key_holder(&self, key: &PublicKey) -> Option<PrincipalId>;

    fn invite(&self, id: &InviteId) -> Option<Invite>;

    /// The invite whose own key is `key`.
    fn invite_by_key(&self, key: &PublicKey) -> Option<Invite>;

    /// How many invites are open at `now_ms` ([`Invite::is_open`]) whose
    /// maker is still in, counted up to `limit`. An invite goes with the
    /// owner who made it.
    fn open_invites(&self, now_ms: i64, limit: usize) -> usize;

    fn conversation(&self, id: &ResourceId) -> Option<Conversation>;

    /// The devices of `principal` that are in use at `now_ms`
    /// ([`DeviceFacts::in_use`](crate::principal::DeviceFacts::in_use)), in
    /// the order of their ids, at most `limit`. One that was revoked or ran
    /// out is not among them: it takes no place of one that is in use.
    fn devices_of(&self, principal: &PrincipalId, now_ms: i64, limit: usize) -> Vec<DeviceId>;

    /// The channels whose names look like `name` ([`looks_like`]) among the
    /// candidates of `principal`, as [`candidate_objects`] finds them: with a
    /// row of their own, or a row of one of `set_roles` for a set they are in.
    /// In the order of their ids, at most `limit`. A channel that has no such
    /// row is never among them, so what is found tells nothing of it.
    ///
    /// [`looks_like`]: crate::conversation::looks_like
    /// [`candidate_objects`]: crate::policy::PolicyFacts::candidate_objects
    fn channels_like(
        &self,
        name: &str,
        principal: &PrincipalId,
        set_roles: &[RoleName],
        limit: usize,
    ) -> Vec<ResourceId>;

    /// How many channels `creator` made, counted up to `limit`.
    fn channels_made(&self, creator: &PrincipalId, limit: usize) -> usize;

    /// The conversation its creator's request under `client_id` made, if
    /// that request arrived before.
    fn conversation_by_client(
        &self,
        creator: &PrincipalId,
        client_id: &ClientId,
    ) -> Option<ResourceId>;

    /// The direct conversation whose two parties are exactly these, if
    /// there is one ([`dm_parties`](crate::conversation::dm_parties)).
    fn dm_between(&self, parties: &[PrincipalId; 2]) -> Option<ResourceId>;

    /// The direct conversations `party` is one of the two parties to, by
    /// the time of their newest message, newest first, each with that time:
    /// those before `before` (a time and an id) when it names one, at most
    /// `limit`. One with no message yet is not among them.
    fn direct_newest(
        &self,
        party: &PrincipalId,
        before: Option<(i64, &ResourceId)>,
        limit: usize,
    ) -> Vec<(Conversation, i64)>;

    fn message(&self, conversation: &ResourceId, seq: u64) -> Option<Message>;

    /// The sequence numbers of the messages of `conversation` whose question
    /// is open, oldest first, at most `limit`.
    fn open_asks(&self, conversation: &ResourceId, limit: usize) -> Vec<u64>;

    /// The questions that wait, in any conversation, whose time came by
    /// `at_ms`, soonest first, at most `limit` (#2843).
    fn due_asks(&self, at_ms: i64, limit: usize) -> Vec<(ResourceId, u64)>;

    /// When the next question that waits after `after_ms` has its time.
    fn next_due(&self, after_ms: i64) -> Option<i64>;

    /// The newest message that is still there of those that replace the one
    /// numbered `first`, or one another ([`Replaces::first`]).
    ///
    /// [`Replaces::first`]: crate::conversation::Replaces::first
    fn newest_version(&self, conversation: &ResourceId, first: u64) -> Option<u64>;

    /// How many messages of `conversation` after `seq` have a newer version.
    fn replaced_after(&self, conversation: &ResourceId, seq: u64) -> u64;

    /// The newest message `author` wrote in `conversation`, also one that was
    /// deleted since.
    fn last_by(&self, conversation: &ResourceId, author: &PrincipalId) -> Option<u64>;

    /// The newest message of `conversation` before `seq` that carries a file
    /// called `name` which `uploader` sent.
    fn file_sent_before(
        &self,
        conversation: &ResourceId,
        uploader: &PrincipalId,
        name: &str,
        seq: u64,
    ) -> Option<u64>;

    /// The message its author sent under `client_id`, if it arrived before.
    fn message_by_client(&self, author: &PrincipalId, client_id: &ClientId) -> Option<Message>;

    /// The messages of a conversation `among` its top level, one thread or
    /// both, in `range`, ascending, at most `limit`.
    fn messages(
        &self,
        conversation: &ResourceId,
        among: Among,
        range: Range,
        limit: usize,
    ) -> Vec<Message>;

    /// The messages of `conversations` whose text matches `text` and that
    /// are still there, newest first ([`SearchCursor`]), after the place
    /// `before` in that order, at most `limit`. How a text matches is the
    /// store's own. Which conversations to search is not: it searches
    /// exactly the ones it is given.
    fn search(
        &self,
        text: &str,
        conversations: &[ResourceId],
        before: Option<&SearchCursor>,
        limit: usize,
    ) -> Vec<Message>;

    /// The principal the agent a backend calls `agent` already has here,
    /// whoever owns it: one agent stands once in an organization, so one
    /// mention never wakes it twice.
    fn agent_principal(&self, home: &HomeId, agent: &AgentRef) -> Option<PrincipalId>;

    /// Where an agent principal runs, and what that backend calls it.
    fn agent_home(&self, principal: &PrincipalId) -> Option<(HomeId, AgentRef)>;

    /// The agents that manage an agent, nearest first, as its backend last
    /// said. Empty for an agent nobody manages, and for anyone else.
    fn managers(&self, agent: &PrincipalId) -> Vec<PrincipalId>;

    /// The current delivery per original recipient, in creation order.
    fn message_deliveries(&self, conversation: &ResourceId, seq: u64) -> Vec<Delivery>;

    /// Current revisions the agent has taken but not yet marked read.
    fn unread_updates(
        &self,
        principal: &PrincipalId,
        conversation: &ResourceId,
        through: u64,
    ) -> Vec<Delivery>;

    fn delivery(&self, id: &DeliveryId) -> Option<Delivery>;

    /// The oldest deliveries still waiting to be sent to `home`, made after
    /// `after` when it names one, at most `limit`: a reader that can't take
    /// up some of them now goes on past them.
    fn pending_deliveries(
        &self,
        home: &HomeId,
        after: Option<&DeliveryId>,
        limit: usize,
    ) -> Vec<Delivery>;

    /// How many deliveries wait to be sent to `agent`, counted up to
    /// `limit`.
    fn queued(&self, agent: &PrincipalId, limit: usize) -> usize;

    /// A file received for `conversation`.
    fn upload(&self, conversation: &ResourceId, id: &AttachmentId) -> Option<Upload>;

    /// The file its uploader sent under `client_id`, if it arrived before.
    fn upload_by_client(&self, uploader: &PrincipalId, client_id: &ClientId) -> Option<Upload>;

    /// The decisions the person kept for `project`, oldest first, at most
    /// `limit`.
    fn decisions(&self, project: &str, limit: usize) -> Vec<Decision>;

    /// The decision numbered `number`.
    fn decision(&self, number: u64) -> Option<Decision>;

    /// The decision kept from the question of this message.
    fn decision_from(&self, conversation: &ResourceId, seq: u64) -> Option<Decision>;

    /// The highest number a decision was ever given here, also one taken
    /// away since: 0 before the first.
    fn last_decision(&self) -> u64;

    /// The quote reference with this id.
    fn quote(&self, id: &QuoteId) -> Option<Quote>;

    /// The quote reference already minted for this exact message, if any.
    fn quote_for(&self, conversation: &ResourceId, seq: u64) -> Option<Quote>;

    /// The verified connection origin recorded for this message (`app` or
    /// `phone`), or `None` if it was not proven to come from the person.
    fn message_origin(&self, conversation: &ResourceId, seq: u64) -> Option<PersonOrigin>;

    /// What every file kept for `member` weighs, whether a message carries
    /// it yet or not: each file's bytes rounded up to the kibibyte
    /// ([`kibibytes`](crate::admission::kibibytes)), and those added up. A
    /// total of bytes rounded once would let files of one byte stop
    /// counting.
    ///
    /// One number a store keeps for each member as files come and go:
    /// asked on every upload, it is not a sum over their files.
    fn stored_kibibytes(&self, member: &PrincipalId) -> u32;

    /// How much the disk the store writes to has left. The floors are the
    /// machine's, so the store says this and no organization's limit sets
    /// it.
    fn disk(&self) -> Disk;

    /// What `principal` chose for `conversation`, or with none, for every
    /// conversation they chose nothing else for. Exactly that: one is not
    /// answered for the other.
    fn notification_pref(
        &self,
        principal: &PrincipalId,
        conversation: Option<&ResourceId>,
    ) -> Option<NotificationPref>;

    /// The people `principal` muted, in the order they did, at most
    /// `limit`.
    fn muted(&self, principal: &PrincipalId, limit: usize) -> Vec<PrincipalId>;

    fn is_muted(&self, principal: &PrincipalId, person: &PrincipalId) -> bool;

    /// Whether `principal` follows the thread of `root`, if that was ever
    /// recorded.
    fn follows(
        &self,
        principal: &PrincipalId,
        conversation: &ResourceId,
        root: u64,
    ) -> Option<bool>;

    /// Those recorded as following the thread of `root`, in the order of
    /// their ids, after `after`, at most `limit`.
    fn followers(
        &self,
        conversation: &ResourceId,
        root: u64,
        after: Option<&PrincipalId>,
        limit: usize,
    ) -> Vec<PrincipalId>;

    /// The retention set for `conversation`, or with none named, for the
    /// organization. Exactly that: one is not answered for the other.
    fn retention(&self, conversation: Option<&ResourceId>) -> Option<Retention>;

    /// Up to which sequence number every message of `conversation` that
    /// retention left was written before `at_ms`: the one just before the
    /// oldest message that was not, or the newest when all were. Zero when
    /// none was. A mark that retention made of a message
    /// ([`Message::mark`]) is not asked: it lies at or below the
    /// conversation's `purged_through`, and what comes after it goes by its
    /// own time.
    ///
    /// One lookup by time: a conversation's messages are written in the
    /// order of their sequence numbers, so a store finds this in an index
    /// of when each was written, and reads no message for it.
    fn seq_before(&self, conversation: &ResourceId, at_ms: i64) -> u64;

    /// The files received for `conversation` before `at_ms` that no
    /// message carries, oldest first, at most `limit`.
    fn stale_uploads(
        &self,
        conversation: &ResourceId,
        at_ms: i64,
        limit: usize,
    ) -> Vec<AttachmentId>;

    /// The audit log's newest entry, if it has one.
    fn audit_tail(&self) -> Option<AuditEntry>;

    /// The audit log's entries after entry `seq`, oldest first, at most
    /// `limit`.
    fn audit_after(&self, seq: u64, limit: usize) -> Vec<AuditEntry>;

    /// Whether the audit log holds an entry of `window` that says what
    /// `record` says of everything but the time
    /// ([`AuditRecord::repeats`]). Entries need not be in the order of
    /// their times: a clock can be set.
    fn audited_in(&self, record: &AuditRecord, window: &Window) -> bool;

    /// Why `caller` was denied, for each denial of theirs that the audit log
    /// holds of `window`, oldest first, at most `limit`.
    fn denials_in(&self, caller: &PrincipalId, window: &Window, limit: usize) -> Vec<Denial>;

    /// The limit stored for `kind` at exactly `place`, if one was set.
    fn limit(&self, kind: &LimitKind, place: &LimitPlace) -> Option<Limit>;

    /// What is counted under `key`, if anything was.
    fn counter(&self, key: &CounterKey) -> Option<Counter>;

    /// The sequence number of the log's newest entry, or zero.
    fn log_head(&self) -> u64;

    /// The log's entries after `seq`, ascending, at most `limit`.
    fn log_after(&self, seq: u64, limit: usize) -> Vec<LogEntry>;

    /// The last message `principal` has read in `conversation`, or zero.
    fn last_read(&self, principal: &PrincipalId, conversation: &ResourceId) -> u64;

    /// How many messages after `seq` in `conversation` name `principal` and
    /// are still there, counted up to `limit`.
    fn mentions_after(
        &self,
        principal: &PrincipalId,
        conversation: &ResourceId,
        seq: u64,
        limit: usize,
    ) -> usize;
}
