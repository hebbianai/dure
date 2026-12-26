//! This backend as the home of the agents in its personal workspace
//! (#2651), as the host's store keeps it beside the host's own records:
//! the tables (`schema.sql`), what the home rules read of them, and the
//! writes of what they decide.

pub(crate) mod statement;

use std::cell::RefCell;

use dure_team::home::{Held, HomeChange, InboxRef, MAX_HELD, Origin, Turn};
use dure_team::id::{AgentRef, ClientId, HomeId, PrincipalId, ResourceId};
use rusqlite::{Connection, Row, params};

use self::statement as sql;
use crate::error::StoreError;
use crate::row::{bound, decoded, json, token};

/// Match a personal DM to its Run and automatic replies without reading the text.
pub struct StartMessage {
    pub conversation: ResourceId,
    pub start: ClientId,
    pub held: bool,
    pub agent: AgentRef,
    pub principal: PrincipalId,
    pub last_seq: u64,
    pub seq: u64,
    pub client_id: ClientId,
    pub question: bool,
}

/// What the home rules read of their own records, in the request's
/// transaction. A lookup that fails reads as nothing and fails the request
/// ([`HomeRecords::finish`]), as the host's facts do.
pub struct HomeRecords<'a> {
    connection: &'a Connection,
    failed: RefCell<Option<StoreError>>,
}

impl<'a> HomeRecords<'a> {
    pub(crate) fn new(connection: &'a Connection) -> Self {
        Self {
            connection,
            failed: RefCell::new(None),
        }
    }

    /// Whether every lookup so far was answered from the rows.
    pub(crate) fn finish(self) -> Result<(), StoreError> {
        self.failed.into_inner().map_or(Ok(()), Err)
    }

    fn found<T>(&self, looked_up: Result<T, StoreError>, otherwise: T) -> T {
        looked_up.unwrap_or_else(|error| {
            self.failed.borrow_mut().get_or_insert(error);
            otherwise
        })
    }

    /// The messages of direct conversations with no personal writing
    /// beyond their initial Run note. Read once per hosting.
    pub fn start_messages(&self, person: &PrincipalId, home: &HomeId) -> Vec<StartMessage> {
        let found =
            sql::START_MESSAGES.many(self.connection, [person.as_str(), home.as_str()], |row| {
                Ok(StartMessage {
                    conversation: token(row, "conversation")?,
                    start: token(row, "start")?,
                    held: row.get("held")?,
                    agent: token(row, "agent")?,
                    principal: token(row, "principal")?,
                    last_seq: crate::row::number(row, "last_seq")?,
                    seq: crate::row::number(row, "seq")?,
                    client_id: token(row, "client_id")?,
                    question: row.get("question")?,
                })
            });
        self.found(found, Vec::new())
    }

    /// Where the agent is between turns. One never recorded is idle, last
    /// under its owner's own authority, as a new agent starts.
    pub fn turn(&self, agent: &AgentRef) -> Turn {
        let read = |row: &Row<'_>| decoded(row, "turn");
        let found = sql::TURN.one(self.connection, [agent.as_str()], read);
        let idle = || Turn::Idle {
            last: Origin::Direct,
        };
        self.found(found, None).unwrap_or_else(idle)
    }

    /// The agents whose turn runs or is claimed, by name, after `after`
    /// when it names one, at most `limit`: whatever waits at this home waits
    /// for one of them.
    pub fn busy(&self, after: Option<&AgentRef>, limit: usize) -> Vec<AgentRef> {
        let read = |row: &Row<'_>| token(row, "agent");
        // No name is empty: every one sorts after "".
        let values = params![after.map_or("", AgentRef::as_str), bound(limit)];
        self.found(sql::BUSY.many(self.connection, values, read), Vec::new())
    }

    /// What waits for the agent's turn to end, oldest first, at most
    /// [`MAX_HELD`].
    pub fn held(&self, agent: &AgentRef) -> Vec<Held> {
        let values = params![agent.as_str(), bound(MAX_HELD)];
        let read = |row: &Row<'_>| decoded(row, "held");
        self.found(sql::HELD.many(self.connection, values, read), Vec::new())
    }

    /// Whether it was received before, whatever became of it.
    pub fn seen(&self, item: &InboxRef) -> bool {
        self.found(dropped(self.connection, item), None).is_some()
    }

    /// Whether it waited and was let go unread.
    pub fn dropped(&self, item: &InboxRef) -> bool {
        self.found(dropped(self.connection, item), None) == Some(true)
    }

    /// The name this backend last knew the agent by
    /// ([`HomeChange::Named`]).
    pub fn name(&self, agent: &AgentRef) -> Option<String> {
        let read = |row: &Row<'_>| Ok(row.get::<_, String>("name")?);
        self.found(
            sql::NAMED.one(self.connection, [agent.as_str()], read),
            None,
        )
    }
}

/// Whether the item was seen, and if so whether it was let go unread.
fn dropped(connection: &Connection, item: &InboxRef) -> Result<Option<bool>, StoreError> {
    let (kind, id) = key(item);
    let read = |row: &Row<'_>| Ok(row.get::<_, i64>("dropped")? != 0);
    sql::SEEN.one(connection, [kind, id], read)
}

/// How an item is kept: by the kind of its carrier and the id it gave it.
fn key(item: &InboxRef) -> (&'static str, &str) {
    match item {
        InboxRef::Delivery(id) => ("delivery", id.as_str()),
        InboxRef::Input(id) => ("input", id.as_str()),
    }
}

/// Writes what the home rules decided.
pub(crate) fn write(connection: &Connection, change: &HomeChange) -> Result<(), StoreError> {
    match change {
        HomeChange::SetTurn { agent, turn } => {
            let busy = !matches!(turn, Turn::Idle { .. });
            let values = params![agent.as_str(), json(turn)?, busy];
            sql::SET_TURN.write(connection, values).map(drop)
        }
        HomeChange::Hold { agent, held } => {
            let item = held.id();
            let (kind, id) = key(&item);
            let values = params![agent.as_str(), kind, id, json(held)?];
            sql::HOLD.write_one(connection, values)
        }
        HomeChange::Release { agent, held } => {
            let (kind, id) = key(held);
            sql::LET_GO
                .write(connection, [kind, id, agent.as_str()])
                .map(drop)
        }
        HomeChange::Drop { agent, held } => {
            let (kind, id) = key(held);
            sql::LET_GO.write(connection, [kind, id, agent.as_str()])?;
            sql::DROPPED.write(connection, [kind, id]).map(drop)
        }
        HomeChange::Seen(item) => {
            let (kind, id) = key(item);
            sql::SEE.write(connection, [kind, id]).map(drop)
        }
        HomeChange::DeliveryNotices {
            starting,
            message,
            notices,
        } => {
            let values = params![message.as_str(), json(notices)?];
            if *starting {
                sql::DELIVERY_NOTICES.write_one(connection, values)
            } else {
                sql::DELIVERY_NOTICES.write(connection, values).map(drop)
            }
        }
        HomeChange::SecretDeadline {
            message,
            deadline_ms,
        } => sql::DEADLINE.write_one(connection, params![message.as_str(), deadline_ms]),
        HomeChange::SecretOffer {
            message,
            label,
            phone_name,
        } => sql::OFFER.write_one(connection, params![message.as_str(), label, phone_name]),
        HomeChange::Named { agent, name } => sql::NAME
            .write(connection, [agent.as_str(), name.as_str()])
            .map(drop),
    }
}

/// Whether it takes away a held copy, which may keep a message's text.
pub(crate) fn takes_text_away(change: &HomeChange) -> bool {
    matches!(change, HomeChange::Release { .. } | HomeChange::Drop { .. })
}

/// Takes away the text the held copies of a message keep, as the message's
/// own goes. What waits of it is then let go unread when the turn ends.
pub(crate) fn forget_text(
    connection: &Connection,
    conversation: &ResourceId,
    seq: u64,
) -> Result<(), StoreError> {
    let values = params![conversation.as_str(), bound(seq)];
    sql::FORGET_HELD_TEXT.write(connection, values).map(drop)
}
