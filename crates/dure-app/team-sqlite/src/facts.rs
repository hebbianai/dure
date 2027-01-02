//! The core's lookups, answered from the rows of one transaction.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::Path;

use dure_team::admission::{Counter, CounterKey, Limit, LimitPlace};
use dure_team::audit::{AuditEntry, AuditRecord, Denial, Window};
use dure_team::conversation::{Conversation, Delivery, Message, PersonOrigin, Range};
use dure_team::decision::Decision;
use dure_team::file::Upload;
use dure_team::host::{Among, Disk, HostFacts, LogEntry, SearchCursor, Sought};
use dure_team::id::{
    AgentRef, AttachmentId, ClientId, DeliveryId, DeviceId, HomeId, LimitKind, OrgId, PrincipalId,
    QuoteId, ResourceId, ResourceKind, RoleName,
};
use dure_team::names::kind;
use dure_team::notify::NotificationPref;
use dure_team::policy::{MAX_SET_ROWS, PolicyFacts, RelationRow};
use dure_team::principal::{DeviceFacts, OrganizationFacts, PrincipalFacts};
use dure_team::quote::Quote;
use dure_team::resource::{ResourceRef, Scope};
use dure_team::retention::Retention;
use rusqlite::{Connection, params};

use dure_team::id::{Handle, InviteId};
use dure_team::identity::{self, EntryHash, LogHead, LoggedPerson, Membership, PublicKey};
use dure_team::member::{Charter, Device, Invite, Person};

use crate::agent;
use crate::disk::Floors;
use crate::error::StoreError;
use crate::member;
use crate::row::{self, bound};
use crate::statement as sql;
use crate::upload;

/// One organization as one transaction sees it.
///
/// A lookup has no way to fail: the rules are asked questions, not whether
/// the disk works. So the first failure is kept here and the lookup answers
/// as if there were nothing. Whoever ran the rules asks
/// [`Facts::finish`] before anything they decided is used, and throws it
/// all away if a lookup had failed.
///
/// What this store has no tables for was never stored, so a lookup for it
/// truthfully finds nothing: notification choices and retention.
/// [`apply`](crate::apply) refuses to write them.
pub(crate) struct Facts<'a> {
    connection: &'a Connection,
    organization: &'a OrgId,
    directory: &'a Path,
    floors: Floors,
    failed: RefCell<Option<StoreError>>,
}

impl<'a> Facts<'a> {
    pub(crate) fn new(
        connection: &'a Connection,
        organization: &'a OrgId,
        directory: &'a Path,
        floors: Floors,
    ) -> Self {
        Self {
            connection,
            organization,
            directory,
            floors,
            failed: RefCell::new(None),
        }
    }

    /// Whether every lookup so far was answered from the rows.
    pub(crate) fn finish(self) -> Result<(), StoreError> {
        self.failed.into_inner().map_or(Ok(()), Err)
    }

    fn found<T: Default>(&self, looked_up: Result<T, StoreError>) -> T {
        looked_up.unwrap_or_else(|error| {
            self.failed.borrow_mut().get_or_insert(error);
            T::default()
        })
    }

    fn scope(&self) -> Scope {
        Scope::Organization(self.organization.clone())
    }

    fn resource(&self, kind: ResourceKind, id: ResourceId) -> ResourceRef {
        ResourceRef::new(self.scope(), kind, id)
    }

    /// Whether `scope` is the one this file holds. Nothing of another is
    /// ever found here.
    fn holds(&self, scope: &Scope) -> bool {
        matches!(scope, Scope::Organization(id) if id == self.organization)
    }

    /// The message a resource is, if it is one of this organization's.
    fn message_of(&self, resource: &ResourceRef) -> Option<Message> {
        if !self.holds(&resource.scope) || resource.kind.as_str() != kind::MESSAGE {
            return None;
        }
        let found = sql::MESSAGE_BY_ID.one(self.connection, [resource.id.as_str()], row::message);
        self.found(found.and_then(|message| self.with_files(message)))
    }

    /// A message read, with the files it carries.
    fn with_files(&self, message: Option<Message>) -> Result<Option<Message>, StoreError> {
        message
            .map(|message| upload::with_files(self.connection, message))
            .transpose()
    }

    /// The first objects after `after` that someone's own rows are on, and
    /// the rows of each set they are in, each read in order and no further
    /// than the page goes. Which sets those are is asked of all their own
    /// rows. So a page costs what is theirs, and not what others have.
    fn candidates(
        &self,
        principal: &PrincipalId,
        kind: &ResourceKind,
        set_roles: &[RoleName],
        after: Option<&ResourceId>,
        limit: usize,
    ) -> Result<Vec<ResourceId>, StoreError> {
        let (principal, kind) = (principal.as_str(), kind.as_str());
        let after = after.map_or("", ResourceId::as_str);
        let limited = bound(limit);
        let own = params![principal, kind, after, limited];
        let own = sql::OWN_OBJECTS.many(self.connection, own, row::id)?;
        let mut found: BTreeSet<ResourceId> = own.into_iter().collect();
        let sets = sql::SETS_OF.many(self.connection, [principal, kind], row::set_of)?;
        for [of, id, held] in &sets {
            for role in set_roles {
                let values = params![of, id, held, kind, role.as_str(), after, limited];
                found.extend(sql::SET_OBJECTS.many(self.connection, values, row::id)?);
            }
        }
        Ok(found.into_iter().take(limit).collect())
    }

    /// [`HostFacts::channels_like`]: the candidates, as [`Self::candidates`]
    /// finds them, whose names look like `name`. It starts from the rows that
    /// make them candidates, so it costs what someone holds and what their
    /// sets hold, and nothing of the channels kept from them.
    fn channels_of(
        &self,
        name: &str,
        principal: &PrincipalId,
        set_roles: &[RoleName],
        limit: usize,
    ) -> Result<Vec<ResourceId>, StoreError> {
        let (principal, kind) = (principal.as_str(), kind::CONVERSATION);
        let limited = bound(limit);
        let own = params![principal, kind, name, limited];
        let own = sql::OWN_CHANNELS_LIKE.many(self.connection, own, row::id)?;
        let mut found: BTreeSet<ResourceId> = own.into_iter().collect();
        let sets = sql::SETS_OF.many(self.connection, [principal, kind], row::set_of)?;
        for [of, id, held] in &sets {
            for role in set_roles {
                let values = params![of, id, held, kind, role.as_str(), name, limited];
                found.extend(sql::SET_CHANNELS_LIKE.many(self.connection, values, row::id)?);
            }
        }
        Ok(found.into_iter().take(limit).collect())
    }

    /// The messages `among` a conversation's places in `range`, oldest
    /// first.
    fn page(
        &self,
        conversation: &ResourceId,
        among: Among,
        range: Range,
        limit: usize,
    ) -> Vec<Message> {
        let (from, newest_first) = match range {
            Range::After(seq) => (bound(seq), false),
            Range::Before(seq) => (bound(seq), true),
            Range::Latest => (i64::MAX, true),
            // A range a newer client names holds nothing this build knows.
            Range::Unknown => return Vec::new(),
        };
        let (conversation, limit) = (conversation.as_str(), bound(limit));
        let found = match among {
            Among::All => {
                let statement = if newest_first {
                    sql::EVERY_MESSAGE_BEFORE
                } else {
                    sql::EVERY_MESSAGE_AFTER
                };
                let values = params![conversation, from, limit];
                statement.many(self.connection, values, row::message)
            }
            // Under one root, or with none, the top-level ones.
            Among::TopLevel | Among::Replies(_) => {
                let root = match among {
                    Among::Replies(root) => Some(bound(root)),
                    _ => None,
                };
                let statement = if newest_first {
                    sql::MESSAGES_BEFORE
                } else {
                    sql::MESSAGES_AFTER
                };
                let values = params![conversation, root, from, limit];
                statement.many(self.connection, values, row::message)
            }
        };
        let found = found.and_then(|messages| {
            let with_files = |message| upload::with_files(self.connection, message);
            messages.into_iter().map(with_files).collect()
        });
        let mut messages: Vec<Message> = self.found(found);
        if newest_first {
            messages.reverse();
        }
        messages
    }
}

impl PolicyFacts for Facts<'_> {
    fn principal(&self, id: &PrincipalId) -> Option<PrincipalFacts> {
        let read = |row: &rusqlite::Row<'_>| row::principal(row, self.scope());
        self.found(sql::PRINCIPAL.one(self.connection, [id.as_str()], read))
    }

    fn device(&self, id: &DeviceId) -> Option<DeviceFacts> {
        self.found(sql::DEVICE.one(self.connection, [id.as_str()], row::device))
    }

    fn organization(&self, id: &OrgId) -> Option<OrganizationFacts> {
        if id != self.organization {
            return None;
        }
        self.found(sql::ORGANIZATION.one(self.connection, [], row::organization))
    }

    fn parent(&self, resource: &ResourceRef) -> Option<ResourceRef> {
        if !self.holds(&resource.scope) {
            return None;
        }
        let organization = || {
            let id = ResourceId::of_organization(self.organization);
            self.resource(kind::of(kind::ORGANIZATION), id)
        };
        match resource.kind.as_str() {
            kind::CONVERSATION => self.conversation(&resource.id).map(|_| organization()),
            kind::AGENT => Some(organization()),
            kind::MESSAGE => self
                .message_of(resource)
                .map(|message| self.resource(kind::of(kind::CONVERSATION), message.conversation)),
            _ => None,
        }
    }

    fn owner(&self, resource: &ResourceRef) -> Option<PrincipalId> {
        if !self.holds(&resource.scope) {
            return None;
        }
        match resource.kind.as_str() {
            kind::MESSAGE => self.message_of(resource).map(|message| message.author),
            kind::AGENT => self.found(agent::owner(self.connection, &resource.id)),
            _ => None,
        }
    }

    fn made_for(&self, resource: &ResourceRef) -> Vec<PrincipalId> {
        self.message_of(resource)
            .map(|message| message.on_behalf_of)
            .unwrap_or_default()
    }

    fn own_rows(&self, principal: &PrincipalId, object: &ResourceRef) -> Vec<RelationRow> {
        if !self.holds(&object.scope) {
            return Vec::new();
        }
        let values = [object.kind.as_str(), object.id.as_str(), principal.as_str()];
        self.found(sql::OWN_ROWS.many(self.connection, values, |row| {
            row::relation(row, &object.scope)
        }))
    }

    fn set_rows(&self, object: &ResourceRef) -> Vec<RelationRow> {
        if !self.holds(&object.scope) {
            return Vec::new();
        }
        let values = params![
            object.kind.as_str(),
            object.id.as_str(),
            bound(MAX_SET_ROWS)
        ];
        self.found(sql::SET_ROWS.many(self.connection, values, |row| {
            row::relation(row, &object.scope)
        }))
    }

    fn candidate_objects(
        &self,
        principal: &PrincipalId,
        scope: &Scope,
        kind: &ResourceKind,
        set_roles: &[RoleName],
        after: Option<&ResourceId>,
        limit: usize,
    ) -> Vec<ResourceId> {
        if !self.holds(scope) {
            return Vec::new();
        }
        self.found(self.candidates(principal, kind, set_roles, after, limit))
    }

    fn holders(
        &self,
        object: &ResourceRef,
        role: Option<&RoleName>,
        after: Option<&PrincipalId>,
        limit: usize,
    ) -> Vec<PrincipalId> {
        if !self.holds(&object.scope) {
            return Vec::new();
        }
        let values = params![
            object.kind.as_str(),
            object.id.as_str(),
            after.map_or("", PrincipalId::as_str),
            role.map(RoleName::as_str),
            bound(limit)
        ];
        self.found(sql::HOLDERS.many(self.connection, values, row::id))
    }
}

impl Membership for Facts<'_> {
    fn head(&self) -> LogHead {
        let head = self.found(member::head(self.connection));
        head.unwrap_or(LogHead::START)
    }

    fn hash_at(&self, seq: u64) -> Option<EntryHash> {
        self.found(member::hash_at(self.connection, seq))
    }

    fn person(&self, principal: &PrincipalId) -> Option<LoggedPerson> {
        self.found(member::logged(self.connection, principal))
    }

    fn key_was_given(&self, key: &PublicKey) -> bool {
        self.found(member::key_was_given(self.connection, key))
    }

    fn has_other_owner(&self, person: &PrincipalId) -> bool {
        self.found(member::has_other_owner(self.connection, person))
    }
}

impl HostFacts for Facts<'_> {
    fn charter(&self) -> Option<Charter> {
        self.found(member::charter(self.connection))
    }

    fn frozen(&self) -> bool {
        let frozen = sql::FROZEN.one(self.connection, [], |row| {
            Ok(row.get::<_, i64>("frozen")? != 0)
        });
        self.found(frozen.map(|frozen| frozen.unwrap_or(false)))
    }

    fn freezes(&self) -> u64 {
        let freezes = sql::FREEZES.one(self.connection, [], |row| {
            let number: i64 = row.get("freeze")?;
            u64::try_from(number).map_err(|_| StoreError::Corrupt {
                what: "a freeze number",
                why: number.to_string(),
            })
        });
        self.found(freezes.map(Option::unwrap_or_default))
    }

    fn person_record(&self, id: &PrincipalId) -> Option<Person> {
        self.found(member::person(self.connection, id))
    }

    fn person_called(&self, handle: &Handle) -> Option<PrincipalId> {
        self.found(member::person_called(self.connection, handle))
    }

    fn uncertified(&self, after: Option<&PrincipalId>, limit: usize) -> Vec<Person> {
        self.found(member::uncertified(self.connection, after, limit))
    }

    fn membership_after(&self, seq: u64, limit: usize) -> Vec<identity::LogEntry> {
        self.found(member::membership_after(self.connection, seq, limit))
    }

    fn superseded(&self, hash: &EntryHash) -> Option<identity::LogEntry> {
        self.found(member::superseded(self.connection, hash))
    }

    fn superseded_after(&self, count: u64, limit: usize) -> Vec<identity::LogEntry> {
        self.found(member::superseded_after(self.connection, count, limit))
    }

    fn superseded_by(&self, sender: &PrincipalId) -> u64 {
        self.found(member::superseded_by(self.connection, sender))
    }

    fn device_record(&self, id: &DeviceId) -> Option<Device> {
        self.found(member::device(self.connection, id))
    }

    fn key_holder(&self, key: &PublicKey) -> Option<PrincipalId> {
        self.found(member::key_holder(self.connection, key))
    }

    fn invite(&self, id: &InviteId) -> Option<Invite> {
        self.found(member::invite(self.connection, id))
    }

    fn invite_by_key(&self, key: &PublicKey) -> Option<Invite> {
        self.found(member::invite_by_key(self.connection, key))
    }

    fn open_invites(&self, now_ms: i64, limit: usize) -> usize {
        self.found(member::open_invites(self.connection, now_ms, limit))
    }

    fn devices_of(&self, principal: &PrincipalId, now_ms: i64, limit: usize) -> Vec<DeviceId> {
        let values = params![principal.as_str(), now_ms, bound(limit)];
        self.found(sql::DEVICES_IN_USE.many(self.connection, values, row::id))
    }

    fn conversation(&self, id: &ResourceId) -> Option<Conversation> {
        self.found(sql::CONVERSATION.one(self.connection, [id.as_str()], row::conversation))
    }

    fn channels_like(
        &self,
        name: &str,
        principal: &PrincipalId,
        set_roles: &[RoleName],
        limit: usize,
    ) -> Vec<ResourceId> {
        self.found(self.channels_of(name, principal, set_roles, limit))
    }

    fn channels_made(&self, creator: &PrincipalId, limit: usize) -> usize {
        let values = params![creator.as_str(), bound(limit)];
        let made = sql::CHANNELS_MADE.number(self.connection, values);
        usize::try_from(self.found(made)).unwrap_or(limit)
    }

    fn conversation_by_client(
        &self,
        creator: &PrincipalId,
        client_id: &ClientId,
    ) -> Option<ResourceId> {
        let values = [creator.as_str(), client_id.as_str()];
        self.found(sql::REQUESTED.one(self.connection, values, row::id))
    }

    fn dm_between(&self, parties: &[PrincipalId; 2]) -> Option<ResourceId> {
        let values = parties.each_ref().map(PrincipalId::as_str);
        self.found(sql::DM_BETWEEN.one(self.connection, values, row::id))
    }

    fn direct_newest(
        &self,
        party: &PrincipalId,
        before: Option<(i64, &ResourceId)>,
        limit: usize,
    ) -> Vec<(Conversation, i64)> {
        // No conversation is before the end of time with an empty id: every
        // one with a message comes after it.
        let (before_ms, before_id) =
            before.map_or((i64::MAX, ""), |(at_ms, id)| (at_ms, id.as_str()));
        let values = params![party.as_str(), before_ms, before_id, bound(limit)];
        let read = |row: &rusqlite::Row<'_>| Ok((row::conversation(row)?, row.get("last_at_ms")?));
        self.found(sql::DIRECT_NEWEST.many(self.connection, values, read))
    }

    fn message(&self, conversation: &ResourceId, seq: u64) -> Option<Message> {
        let values = params![conversation.as_str(), bound(seq)];
        let found = sql::MESSAGE.one(self.connection, values, row::message);
        self.found(found.and_then(|message| self.with_files(message)))
    }

    fn newest_version(&self, conversation: &ResourceId, first: u64) -> Option<u64> {
        let values = params![conversation.as_str(), bound(first)];
        let seq = |row: &rusqlite::Row<'_>| row::number(row, "seq");
        self.found(sql::NEWEST_VERSION.one(self.connection, values, seq))
    }

    fn replaced_after(&self, conversation: &ResourceId, seq: u64) -> u64 {
        let values = params![conversation.as_str(), bound(seq)];
        let replaced = sql::REPLACED_AFTER.number(self.connection, values);
        u64::try_from(self.found(replaced)).unwrap_or(0)
    }

    fn last_by(&self, conversation: &ResourceId, author: &PrincipalId) -> Option<u64> {
        let values = [conversation.as_str(), author.as_str()];
        let seq = |row: &rusqlite::Row<'_>| row::number(row, "seq");
        self.found(sql::LAST_MESSAGE_BY.one(self.connection, values, seq))
    }

    fn file_sent_before(
        &self,
        conversation: &ResourceId,
        uploader: &PrincipalId,
        name: &str,
        seq: u64,
    ) -> Option<u64> {
        let values = params![conversation.as_str(), bound(seq), uploader.as_str(), name];
        let at = |row: &rusqlite::Row<'_>| row::number(row, "attached_to");
        self.found(sql::FILE_SENT_BEFORE.one(self.connection, values, at))
    }

    fn open_asks(&self, conversation: &ResourceId, limit: usize) -> Vec<u64> {
        let values = params![conversation.as_str(), bound(limit)];
        let seq = |row: &rusqlite::Row<'_>| row::number(row, "seq");
        self.found(sql::OPEN_ASKS.many(self.connection, values, seq))
    }

    fn due_asks(&self, at_ms: i64, limit: usize) -> Vec<(ResourceId, u64)> {
        let values = params![at_ms, bound(limit)];
        let due = |row: &rusqlite::Row<'_>| {
            Ok((row::token(row, "conversation")?, row::number(row, "seq")?))
        };
        self.found(sql::DUE_ASKS.many(self.connection, values, due))
    }

    fn next_due(&self, after_ms: i64) -> Option<i64> {
        let by = |row: &rusqlite::Row<'_>| Ok(row.get::<_, Option<i64>>("by_ms")?);
        let next = sql::NEXT_DUE.one(self.connection, params![after_ms], by);
        self.found(next).flatten()
    }

    fn message_by_client(&self, author: &PrincipalId, client_id: &ClientId) -> Option<Message> {
        let values = [author.as_str(), client_id.as_str()];
        let found = sql::MESSAGE_BY_CLIENT.one(self.connection, values, row::message);
        self.found(found.and_then(|message| self.with_files(message)))
    }

    fn messages(
        &self,
        conversation: &ResourceId,
        among: Among,
        range: Range,
        limit: usize,
    ) -> Vec<Message> {
        self.page(conversation, among, range, limit)
    }

    /// Reads what was said in each conversation: a person searches now and
    /// then, and an index of the words would cost every message a write.
    /// Only the places of the newest hits are held meanwhile.
    fn search(
        &self,
        text: &str,
        conversations: &[ResourceId],
        before: Option<&SearchCursor>,
        limit: usize,
    ) -> Vec<Message> {
        let sought = Sought::new(text);
        let mut newest = BTreeSet::new();
        for conversation in conversations {
            let place = |row: &rusqlite::Row<'_>| {
                let body: String = row.get("body")?;
                if !sought.is_in(&body) {
                    return Ok(None);
                }
                Ok(Some(SearchCursor {
                    at_ms: row.get("created_at_ms")?,
                    conversation: conversation.clone(),
                    seq: row::number(row, "seq")?,
                }))
            };
            let said = sql::SAID_IN.many(self.connection, [conversation.as_str()], place);
            let places = self.found(said).into_iter().flatten();
            newest.extend(places.filter(|place| before.is_none_or(|before| place < before)));
            while newest.len() > limit {
                newest.pop_first();
            }
        }
        let hits = newest.iter().rev();
        hits.filter_map(|place| self.message(&place.conversation, place.seq))
            .collect()
    }

    fn agent_principal(&self, home: &HomeId, agent: &AgentRef) -> Option<PrincipalId> {
        self.found(agent::agent_principal(self.connection, home, agent))
    }

    fn agent_home(&self, principal: &PrincipalId) -> Option<(HomeId, AgentRef)> {
        self.found(agent::agent_home(self.connection, principal))
    }

    fn managers(&self, agent: &PrincipalId) -> Vec<PrincipalId> {
        self.found(agent::managers(self.connection, agent))
    }

    fn message_deliveries(&self, conversation: &ResourceId, seq: u64) -> Vec<Delivery> {
        self.found(agent::message_deliveries(
            self.connection,
            conversation,
            &[seq],
        ))
    }

    fn unread_updates(
        &self,
        principal: &PrincipalId,
        conversation: &ResourceId,
        through: u64,
    ) -> Vec<Delivery> {
        self.found(agent::unread_updates(
            self.connection,
            principal,
            conversation,
            through,
        ))
    }

    fn delivery(&self, id: &DeliveryId) -> Option<Delivery> {
        self.found(agent::delivery(self.connection, id))
    }

    fn pending_deliveries(
        &self,
        home: &HomeId,
        after: Option<&DeliveryId>,
        limit: usize,
    ) -> Vec<Delivery> {
        let pending = agent::pending_deliveries(self.connection, home, after, limit);
        self.found(pending)
    }

    fn queued(&self, agent: &PrincipalId, limit: usize) -> usize {
        self.found(agent::queued(self.connection, agent, limit))
    }

    fn upload(&self, conversation: &ResourceId, id: &AttachmentId) -> Option<Upload> {
        let values = [conversation.as_str(), id.as_str()];
        self.found(sql::UPLOAD.one(self.connection, values, row::upload))
    }

    fn upload_by_client(&self, uploader: &PrincipalId, client_id: &ClientId) -> Option<Upload> {
        let values = [uploader.as_str(), client_id.as_str()];
        self.found(sql::UPLOAD_BY_CLIENT.one(self.connection, values, row::upload))
    }

    fn decisions(&self, project: &str, limit: usize) -> Vec<Decision> {
        let values = params![project, bound(limit)];
        self.found(sql::DECISIONS.many(self.connection, values, row::decision))
    }

    fn decision(&self, number: u64) -> Option<Decision> {
        let values = params![bound(number)];
        self.found(sql::DECISION.one(self.connection, values, row::decision))
    }

    fn decision_from(&self, conversation: &ResourceId, seq: u64) -> Option<Decision> {
        let values = params![conversation.as_str(), bound(seq)];
        self.found(sql::DECISION_FROM.one(self.connection, values, row::decision))
    }

    fn last_decision(&self) -> u64 {
        let last = self.found(sql::LAST_DECISION.number(self.connection, []));
        u64::try_from(last).unwrap_or(0)
    }

    fn quote(&self, id: &QuoteId) -> Option<Quote> {
        self.found(sql::QUOTE.one(self.connection, [id.as_str()], row::quote))
    }

    fn quote_for(&self, conversation: &ResourceId, seq: u64) -> Option<Quote> {
        let values = params![conversation.as_str(), bound(seq)];
        self.found(sql::QUOTE_FOR.one(self.connection, values, row::quote))
    }

    fn message_origin(&self, conversation: &ResourceId, seq: u64) -> Option<PersonOrigin> {
        let values = params![conversation.as_str(), bound(seq)];
        self.found(sql::MESSAGE_ORIGIN.one(self.connection, values, |row| {
            row::maybe_named(row, "person_origin")
        }))
        .flatten()
    }

    fn stored_kibibytes(&self, member: &PrincipalId) -> u32 {
        let kept = sql::STORED_KIBIBYTES.number(self.connection, [member.as_str()]);
        let kept = self.found(kept);
        u32::try_from(kept.max(0)).unwrap_or(u32::MAX)
    }

    fn disk(&self) -> Disk {
        self.found(self.floors.measure(self.directory).map_err(StoreError::Io))
    }

    fn notification_pref(
        &self,
        _principal: &PrincipalId,
        _conversation: Option<&ResourceId>,
    ) -> Option<NotificationPref> {
        None
    }

    fn muted(&self, _principal: &PrincipalId, _limit: usize) -> Vec<PrincipalId> {
        Vec::new()
    }

    fn is_muted(&self, _principal: &PrincipalId, _person: &PrincipalId) -> bool {
        false
    }

    fn follows(
        &self,
        principal: &PrincipalId,
        conversation: &ResourceId,
        root: u64,
    ) -> Option<bool> {
        let values = params![conversation.as_str(), bound(root), principal.as_str()];
        self.found(sql::FOLLOWS.one(self.connection, values, |row| Ok(row.get(0)?)))
    }

    fn followers(
        &self,
        conversation: &ResourceId,
        root: u64,
        after: Option<&PrincipalId>,
        limit: usize,
    ) -> Vec<PrincipalId> {
        let values = params![
            conversation.as_str(),
            bound(root),
            after.map_or("", PrincipalId::as_str),
            bound(limit)
        ];
        self.found(sql::FOLLOWERS.many(self.connection, values, row::id))
    }

    fn retention(&self, _conversation: Option<&ResourceId>) -> Option<Retention> {
        None
    }

    /// Asked only to sweep what a retention no longer keeps, and none is
    /// kept. There are messages, so there is no true answer to give.
    fn seq_before(&self, _conversation: &ResourceId, _at_ms: i64) -> u64 {
        self.found(Err(StoreError::NotKept("retention")))
    }

    fn stale_uploads(
        &self,
        conversation: &ResourceId,
        at_ms: i64,
        limit: usize,
    ) -> Vec<AttachmentId> {
        let values = params![conversation.as_str(), at_ms, bound(limit)];
        self.found(sql::STALE_UPLOADS.many(self.connection, values, row::id))
    }

    fn audit_tail(&self) -> Option<AuditEntry> {
        let scope = self.scope();
        let read = |row: &rusqlite::Row<'_>| row::audit_entry(row, &scope);
        self.found(sql::AUDIT_TAIL.one(self.connection, [], read))
    }

    fn audit_after(&self, seq: u64, limit: usize) -> Vec<AuditEntry> {
        let scope = self.scope();
        let read = |row: &rusqlite::Row<'_>| row::audit_entry(row, &scope);
        self.found(sql::AUDIT_AFTER.many(self.connection, [bound(seq), bound(limit)], read))
    }

    fn audited_in(&self, record: &AuditRecord, window: &Window) -> bool {
        if !self.holds(&record.resource.scope) {
            return false;
        }
        let recorded = row::json(&record.for_whom).and_then(|for_whom| {
            let values = params![
                record.principal.as_str(),
                record.action.as_str(),
                record.resource.id.as_str(),
                window.start,
                window.end,
                record.resource.kind.as_str(),
                record.caller.as_str(),
                record.device.as_ref().map(DeviceId::as_str),
                record.home.as_ref().map(HomeId::as_str),
                for_whom,
                record.denied.as_ref().map(Denial::as_str),
                record.about.as_ref().map(PrincipalId::as_str),
            ];
            sql::AUDITED_IN.one(self.connection, values, |_| Ok(()))
        });
        self.found(recorded).is_some()
    }

    fn denials_in(&self, caller: &PrincipalId, window: &Window, limit: usize) -> Vec<Denial> {
        let values = params![caller.as_str(), window.start, window.end, bound(limit)];
        self.found(sql::DENIALS_IN.many(self.connection, values, row::denial))
    }

    fn limit(&self, kind: &LimitKind, place: &LimitPlace) -> Option<Limit> {
        let (principal, conversation) = row::limit_place(place)?;
        let values = [kind.as_str(), principal, conversation];
        self.found(sql::LIMIT.one(self.connection, values, row::limit))
    }

    fn counter(&self, key: &CounterKey) -> Option<Counter> {
        let (principal, conversation) = row::counted_for(key);
        let values = [key.limit.as_str(), principal, conversation];
        self.found(sql::COUNTER.one(self.connection, values, row::counter))
    }

    fn log_head(&self) -> u64 {
        let head = sql::LOG_HEAD.number(self.connection, []);
        self.found(head.and_then(row::counted))
    }

    fn log_after(&self, seq: u64, limit: usize) -> Vec<LogEntry> {
        let values = [bound(seq), bound(limit)];
        self.found(sql::LOG_AFTER.many(self.connection, values, row::log_entry))
    }

    fn last_read(&self, principal: &PrincipalId, conversation: &ResourceId) -> u64 {
        let values = [principal.as_str(), conversation.as_str()];
        let read = sql::LAST_READ.number(self.connection, values);
        self.found(read.and_then(row::counted))
    }

    fn mentions_after(
        &self,
        principal: &PrincipalId,
        conversation: &ResourceId,
        seq: u64,
        limit: usize,
    ) -> usize {
        let values = params![
            principal.as_str(),
            conversation.as_str(),
            bound(seq),
            bound(limit)
        ];
        let mentions = sql::MENTIONS_AFTER.number(self.connection, values);
        usize::try_from(self.found(mentions)).unwrap_or(limit)
    }
}
