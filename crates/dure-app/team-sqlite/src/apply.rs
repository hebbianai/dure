//! Writing what the rules decided. Nothing is decided here: a change that
//! does not fit what is stored fails, and the transaction with it.

use dure_team::ask::{Ask, AskState};
use dure_team::audit::{AuditEntry, Denial, verify};
use dure_team::conversation::{Conversation, Message, SignedAs, set_reaction};
use dure_team::host::{Change, Happened, log_keeps};
use dure_team::id::{DeviceId, HomeId, OrgId, PrincipalId, ResourceId};
use dure_team::policy::{RelationRow, Subject};
use dure_team::resource::{ResourceRef, Scope};
use rusqlite::{Connection, params};

use crate::agent;
use crate::error::StoreError;
use crate::home;
use crate::member;
use crate::row::{self, bound};
use crate::statement as sql;

pub(crate) fn apply(
    connection: &Connection,
    organization: &OrgId,
    changes: &[Change],
) -> Result<(), StoreError> {
    let writer = Writer {
        connection,
        organization,
    };
    changes.iter().try_for_each(|change| writer.write(change))
}

struct Writer<'a> {
    connection: &'a Connection,
    organization: &'a OrgId,
}

impl Writer<'_> {
    fn write(&self, change: &Change) -> Result<(), StoreError> {
        match change {
            Change::PutConversation(conversation) => self.put_conversation(conversation),
            Change::Requested {
                by,
                client_id,
                conversation,
            } => {
                let values = [by.as_str(), client_id.as_str(), conversation.as_str()];
                sql::ADD_REQUEST.write_one(self.connection, values)
            }
            Change::AddRelation(row) => self.add_relation(row),
            Change::RevokeRelation(row) => {
                sql::REVOKE_RELATION.write_one(self.connection, [row.id.as_str()])
            }
            Change::AppendMessage(message) => self.append(message),
            Change::EditMessage {
                conversation,
                seq,
                body,
                edited_at_ms,
                signed,
            } => {
                let signed = signed.as_ref().map(row::json).transpose()?;
                let values = params![
                    conversation.as_str(),
                    bound(*seq),
                    body,
                    edited_at_ms,
                    signed
                ];
                sql::EDIT_MESSAGE.write_one(self.connection, values)
            }
            Change::SetAsk {
                conversation,
                seq,
                ask,
            } => {
                let values = params![conversation.as_str(), bound(*seq), row::json(ask)?];
                sql::SET_ASK.write_one(self.connection, values)?;
                self.keep_open(conversation, *seq, Some(ask))
            }
            Change::DeleteMessage {
                conversation,
                seq,
                deleted_at_ms,
                signed,
            } => self.delete(conversation, *seq, *deleted_at_ms, signed.as_ref()),
            Change::SetReaction {
                conversation,
                seq,
                principal,
                emoji,
                on,
            } => {
                let mut reactions = self.message(conversation, *seq)?.reactions;
                set_reaction(&mut reactions, principal.clone(), emoji.clone(), *on);
                let values = params![conversation.as_str(), bound(*seq), row::json(&reactions)?];
                sql::SET_REACTIONS.write_one(self.connection, values)
            }
            Change::MarkRead {
                principal,
                conversation,
                seq,
            } => {
                let values = params![principal.as_str(), conversation.as_str(), bound(*seq)];
                sql::MARK_READ.write_one(self.connection, values)
            }
            Change::Follow {
                principal,
                conversation,
                root,
                on,
            } => {
                let values = params![conversation.as_str(), bound(*root), principal.as_str(), on];
                sql::FOLLOW.write_one(self.connection, values)
            }
            Change::SetLimit { limit, place, to } => {
                let (principal, conversation) =
                    row::limit_place(place).ok_or(StoreError::Conflict("limit"))?;
                let key = [limit.as_str(), principal, conversation];
                match to {
                    Some(to) => {
                        let [kind, principal, conversation] = key;
                        let values = params![kind, principal, conversation, to.max, to.window_ms];
                        sql::SET_LIMIT.write_one(self.connection, values)
                    }
                    None => sql::REMOVE_LIMIT.write_one(self.connection, key),
                }
            }
            Change::Count { key, counter } => {
                let (principal, conversation) = row::counted_for(key);
                let values = params![
                    key.limit.as_str(),
                    principal,
                    conversation,
                    counter.window_start_ms,
                    counter.count,
                ];
                sql::COUNT.write_one(self.connection, values)
            }
            Change::Found(_)
            | Change::AddPerson { .. }
            | Change::AddDevice(_)
            | Change::UseDevice { .. }
            | Change::CertifyDevice(_)
            | Change::Record { .. }
            | Change::Supersede { .. }
            | Change::AddInvite { .. }
            | Change::PutInvite(_)
            | Change::SetJoin { .. }
            | Change::TurnAway(_)
            | Change::Forget(_) => member::write(self.connection, self.organization, change),
            Change::Freeze { number } => {
                // One more than the last: no organization is frozen 2^63 times.
                let number = i64::try_from(*number).unwrap_or(i64::MAX);
                sql::FREEZE.write_one(self.connection, [number])
            }
            Change::Unfreeze => sql::UNFREEZE.write_one(self.connection, []),
            Change::Log { at_ms, happened } => self.log(*at_ms, happened),
            Change::Audit(entry) => self.audit(entry),
            // An alert is no record. Whoever sends alerts is told of it with
            // the rest of what was stored.
            Change::Alert(_) => Ok(()),

            Change::AddAgent { .. }
            | Change::SetManagers { .. }
            | Change::AddDelivery(_)
            | Change::SettleDelivery { .. } => agent::write(self.connection, change),
            Change::PutUpload(_) | Change::DropUpload { .. } => Err(StoreError::NotKept("files")),
            Change::SetNotifications { .. } | Change::Mute { .. } => {
                Err(StoreError::NotKept("notification choices"))
            }
            Change::SetRetention { .. } | Change::Purge { .. } => {
                Err(StoreError::NotKept("retention"))
            }
        }
    }

    /// A resource is stored by its kind and id. Its scope is the file's, so
    /// one of any other scope would be read back as something else.
    fn ours(&self, resource: &ResourceRef, what: &'static str) -> Result<(), StoreError> {
        match &resource.scope {
            Scope::Organization(id) if id == self.organization => Ok(()),
            _ => Err(StoreError::Foreign(what)),
        }
    }

    fn message(&self, conversation: &ResourceId, seq: u64) -> Result<Message, StoreError> {
        let values = params![conversation.as_str(), bound(seq)];
        sql::MESSAGE
            .one(self.connection, values, row::message)?
            .ok_or(StoreError::Conflict("message"))
    }

    fn put_conversation(&self, conversation: &Conversation) -> Result<(), StoreError> {
        let [party, other_party] = match &conversation.parties {
            Some(parties) => parties.each_ref().map(|party| Some(party.as_str())),
            None => [None, None],
        };
        let values = params![
            conversation.id.as_str(),
            self.organization.as_str(),
            row::name(&conversation.kind)?,
            row::name(&conversation.visibility)?,
            conversation.name,
            party,
            other_party,
            bound(conversation.last_seq),
            bound(conversation.purged_through),
        ];
        sql::PUT_CONVERSATION.write_one(self.connection, values)
    }

    fn add_relation(&self, relation: &RelationRow) -> Result<(), StoreError> {
        self.ours(&relation.object, "relation")?;
        let (principal, set) = match &relation.subject {
            Subject::Principal { id } => (Some(id.as_str()), None),
            Subject::Set(set) => {
                self.ours(&set.object, "relation")?;
                (None, Some(set))
            }
        };
        let values = params![
            relation.id.as_str(),
            self.organization.as_str(),
            principal,
            set.map(|set| set.object.kind.as_str()),
            set.map(|set| set.object.id.as_str()),
            set.map(|set| set.role.as_str()),
            relation.role.as_str(),
            relation.object.kind.as_str(),
            relation.object.id.as_str(),
            row::json(&relation.condition)?,
        ];
        sql::ADD_RELATION.write_one(self.connection, values)
    }

    fn append(&self, message: &Message) -> Result<(), StoreError> {
        if !message.attachments.is_empty() {
            return Err(StoreError::NotKept("files"));
        }
        let place = params![
            message.conversation.as_str(),
            bound(message.seq),
            message.created_at_ms
        ];
        sql::MOVE_LAST_SEQ.write_one(self.connection, place)?;
        if let Some(root) = message.thread_root {
            let root = params![message.conversation.as_str(), bound(root)];
            sql::COUNT_REPLY.write_one(self.connection, root)?;
        }
        let values = params![
            message.id.as_str(),
            message.conversation.as_str(),
            bound(message.seq),
            message.thread_root.map(bound),
            message.author.as_str(),
            row::json(&message.on_behalf_of)?,
            message.body,
            row::json(&message.mentions)?,
            message.client_id.as_str(),
            message.created_at_ms,
            message.edited_at_ms,
            message.deleted_at_ms,
            message.replies,
            row::json(&message.not_delivered)?,
            row::json(&message.reactions)?,
            message.device.as_ref().map(|device| device.as_str()),
            message.sent_at_ms.as_ref().map(row::json).transpose()?,
            message.signed.as_ref().map(row::json).transpose()?,
            message.ask.as_ref().map(row::json).transpose()?,
            message.answers.as_ref().map(row::json).transpose()?,
        ];
        sql::ADD_MESSAGE.write_one(self.connection, values)?;
        if message.ask.is_some() {
            self.keep_open(&message.conversation, message.seq, message.ask.as_ref())?;
        }
        message.mentions.iter().try_for_each(|mentioned| {
            let values = mention(mentioned, &message.conversation, message.seq);
            sql::ADD_MENTION.write_one(self.connection, values)
        })
    }

    /// Empties a message and keeps its place. A message that is gone names
    /// nobody who should still look at it.
    fn delete(
        &self,
        conversation: &ResourceId,
        seq: u64,
        deleted_at_ms: i64,
        signed: Option<&SignedAs>,
    ) -> Result<(), StoreError> {
        for mentioned in self.message(conversation, seq)?.mentions {
            let values = mention(&mentioned, conversation, seq);
            sql::DROP_MENTION.write_one(self.connection, values)?;
        }
        let signed = signed.map(row::json).transpose()?;
        let values = params![conversation.as_str(), bound(seq), deleted_at_ms, signed];
        sql::DELETE_MESSAGE.write_one(self.connection, values)?;
        self.keep_open(conversation, seq, None)?;
        agent::forget_text(self.connection, conversation, seq)?;
        home::forget_text(self.connection, conversation, seq)
    }

    /// Keeps whether the question a message asks waits for the person: one row
    /// while it is open, and none once it is settled or gone.
    fn keep_open(
        &self,
        conversation: &ResourceId,
        seq: u64,
        ask: Option<&Ask>,
    ) -> Result<(), StoreError> {
        let place = params![conversation.as_str(), bound(seq)];
        match ask.filter(|ask| ask.state == AskState::Open) {
            Some(ask) => {
                let values = params![conversation.as_str(), bound(seq), ask.question.by_ms];
                sql::OPEN_ASK.write_one(self.connection, values)
            }
            None => sql::CLOSE_ASK.write(self.connection, place).map(drop),
        }
    }

    /// Appends what happened, and drops what no watcher goes on from any more.
    fn log(&self, at_ms: i64, happened: &Happened) -> Result<(), StoreError> {
        let seq = sql::LOG_HEAD.number(self.connection, [])? + 1;
        let values = params![seq, at_ms, row::json(happened)?];
        sql::ADD_LOG.write_one(self.connection, values)?;
        let (from, to) = log_keeps(at_ms).into_inner();
        sql::TRIM_LOG.write(self.connection, [from, to])?;
        Ok(())
    }

    /// Appends an entry that continues the chain as it is stored.
    fn audit(&self, entry: &AuditEntry) -> Result<(), StoreError> {
        let record = &entry.record;
        self.ours(&record.resource, "audit entry")?;
        let tail = sql::AUDIT_TAIL.one(self.connection, [], |row| {
            row::audit_entry(row, &record.resource.scope)
        })?;
        verify(std::slice::from_ref(entry), tail.as_ref())
            .map_err(|_| StoreError::Conflict("audit entry"))?;
        let values = params![
            bound(entry.seq),
            entry.form,
            entry.previous_hash,
            entry.hash,
            record.at_ms,
            record.principal.as_str(),
            record.caller.as_str(),
            record.device.as_ref().map(DeviceId::as_str),
            record.home.as_ref().map(HomeId::as_str),
            row::json(&record.for_whom)?,
            record.action.as_str(),
            record.resource.kind.as_str(),
            record.resource.id.as_str(),
            record.denied.as_ref().map(Denial::as_str),
            record.about.as_ref().map(PrincipalId::as_str),
        ];
        sql::ADD_AUDIT.write_one(self.connection, values)
    }
}

fn mention<'a>(
    mentioned: &'a PrincipalId,
    conversation: &'a ResourceId,
    seq: u64,
) -> (&'a str, &'a str, i64) {
    (mentioned.as_str(), conversation.as_str(), bound(seq))
}
