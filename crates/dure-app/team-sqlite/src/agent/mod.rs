//! An organization's agents and the messages on their way to them (#2651),
//! as the host's store keeps them: their tables (`schema.sql`), the lookups
//! the rules ask of them and the writes of what the rules decide.

pub(crate) mod statement;

use dure_team::conversation::Delivery;
use dure_team::host::Change;
use dure_team::id::{AgentRef, DeliveryId, HomeId, PrincipalId, ResourceId};
use rusqlite::{Connection, Row, params};

use self::statement as sql;
use crate::error::StoreError;
use crate::member;
use crate::row::{bound, decoded, id, json, name, named, number, token};

type Found<T> = Result<T, StoreError>;

/// Writes one change of an agent or a delivery.
pub(crate) fn write(connection: &Connection, change: &Change) -> Result<(), StoreError> {
    match change {
        Change::AddAgent {
            id,
            facts,
            home,
            agent,
        } => {
            member::add_principal(connection, id, facts)?;
            let values = [id.as_str(), home.as_str(), agent.as_str()];
            sql::ADD_AGENT.write_one(connection, values)
        }
        Change::SetManagers { agent, managers } => {
            sql::FORGET_MANAGERS.write(connection, [agent.as_str()])?;
            managers
                .iter()
                .enumerate()
                .try_for_each(|(position, manager)| {
                    let values = params![agent.as_str(), bound(position), manager.as_str()];
                    sql::ADD_MANAGER.write_one(connection, values)
                })
        }
        Change::AddDelivery(delivery) => {
            let values = params![
                delivery.id.as_str(),
                delivery.home.as_str(),
                delivery.agent.as_str(),
                delivery.principal.as_str(),
                delivery.conversation.as_str(),
                bound(delivery.seq),
                bound(delivery.thread),
                json(&delivery.sender)?,
                delivery.body,
                name(&delivery.state)?,
                delivery.created_at_ms,
                delivery.update.as_ref().map(json).transpose()?,
            ];
            sql::ADD_DELIVERY.write_one(connection, values)
        }
        Change::ReviseDelivery(delivery) => {
            let values = params![
                delivery.id.as_str(),
                delivery.body,
                delivery.update.as_ref().map(json).transpose()?
            ];
            sql::REVISE_DELIVERY.write_one(connection, values)?;
            sql::REVISE_HELD.write(connection, values).map(drop)
        }
        Change::SettleDelivery { id, state } => {
            let values = params![id.as_str(), name(state)?];
            sql::SETTLE_DELIVERY.write(connection, values).map(drop)
        }
        _ => Err(StoreError::Conflict("not a change of an agent")),
    }
}

pub(crate) fn agent_principal(
    connection: &Connection,
    home: &HomeId,
    agent: &AgentRef,
) -> Found<Option<PrincipalId>> {
    let values = [home.as_str(), agent.as_str()];
    sql::AGENT_PRINCIPAL.one(connection, values, id)
}

pub(crate) fn agent_home(
    connection: &Connection,
    principal: &PrincipalId,
) -> Found<Option<(HomeId, AgentRef)>> {
    let read = |row: &Row<'_>| Ok((token(row, "home")?, token(row, "agent")?));
    sql::AGENT_HOME.one(connection, [principal.as_str()], read)
}

/// The person the agent that is `resource` belongs to: an agent as a
/// resource has its principal's id.
pub(crate) fn owner(connection: &Connection, resource: &ResourceId) -> Found<Option<PrincipalId>> {
    sql::OWNER.one(connection, [resource.as_str()], id)
}

pub(crate) fn managers(connection: &Connection, agent: &PrincipalId) -> Found<Vec<PrincipalId>> {
    sql::MANAGERS.many(connection, [agent.as_str()], id)
}

/// Takes away the copies the deliveries of a message keep of its text, as
/// the message's own goes. The deliveries stay as records.
pub(crate) fn forget_text(
    connection: &Connection,
    conversation: &ResourceId,
    seq: u64,
) -> Result<(), StoreError> {
    let values = params![conversation.as_str(), bound(seq)];
    sql::FORGET_TEXT.write(connection, values).map(drop)
}

pub(crate) fn delivery(connection: &Connection, id: &DeliveryId) -> Found<Option<Delivery>> {
    sql::DELIVERY.one(connection, [id.as_str()], read_delivery)
}

pub(crate) fn message_deliveries(
    connection: &Connection,
    conversation: &ResourceId,
    seqs: &[u64],
) -> Found<Vec<Delivery>> {
    let mut deliveries = Vec::new();
    for seq in seqs
        .iter()
        .copied()
        .collect::<std::collections::BTreeSet<_>>()
    {
        deliveries.extend(sql::MESSAGE_DELIVERIES.many(
            connection,
            params![conversation.as_str(), bound(seq)],
            read_delivery,
        )?);
    }
    Ok(deliveries)
}

pub(crate) fn unread_updates(
    connection: &Connection,
    principal: &PrincipalId,
    conversation: &ResourceId,
    through: u64,
) -> Found<Vec<Delivery>> {
    sql::UNREAD_UPDATES.many(
        connection,
        params![conversation.as_str(), bound(through), principal.as_str()],
        read_delivery,
    )
}

pub(crate) fn pending_deliveries(
    connection: &Connection,
    home: &HomeId,
    after: Option<&DeliveryId>,
    limit: usize,
) -> Found<Vec<Delivery>> {
    let values = params![home.as_str(), after.map(DeliveryId::as_str), bound(limit)];
    sql::PENDING_DELIVERIES.many(connection, values, read_delivery)
}

pub(crate) fn queued(connection: &Connection, agent: &PrincipalId, limit: usize) -> Found<usize> {
    let values = params![agent.as_str(), bound(limit)];
    let counted = sql::QUEUED.number(connection, values)?;
    usize::try_from(counted).map_err(|why| StoreError::corrupt("queued", why))
}

fn read_delivery(row: &Row<'_>) -> Result<Delivery, StoreError> {
    Ok(Delivery {
        id: token(row, "id")?,
        home: token(row, "home")?,
        agent: token(row, "agent")?,
        principal: token(row, "principal")?,
        conversation: token(row, "conversation")?,
        seq: number(row, "seq")?,
        thread: number(row, "thread")?,
        sender: decoded(row, "sender")?,
        body: row.get("body")?,
        update: crate::row::maybe_decoded(row, "message_update")?,
        state: named(row, "state")?,
        created_at_ms: row.get("created_at_ms")?,
    })
}
