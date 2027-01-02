//! The client outbox's operations (`client_outbox.v1`, #1799).
//!
//! - `client_outbox.send`: an agent here leaves a message for an agent on a
//!   computer that uses this backend. The backend names the sending agent
//!   itself, from the Session or Agent the sending process runs as. A sender
//!   that an agent of a computer started (its Run's `parentClient`) leaves
//!   it for that computer unless it names another, and may send to that
//!   agent itself (`parent`).
//! - `client_outbox.status`: where one entry stands, for its sender.
//! - `client_outbox.clients`: the computers linked now.
//! - `client_outbox.read`: a computer asks for its waiting entries, and
//!   waits up to `waitMs` for a first one, on its own persistent connection.
//! - `client_outbox.settle`: that computer reports what became of them.
//!
//! This backend also leaves entries of its own: what became of a Run an
//! agent of a computer started here ([`leave_child_result`]).
//!
//! This backend never connects to a computer and runs nothing a computer
//! sends: a read and a settlement change only this outbox.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::time::Duration;

use tokio::sync::{Notify, Semaphore};
use tokio::time::Instant;

use dure_app::{
    AgentIdV1, AgentSpawnJournalStore as _, AgentSpawnParentClientV1,
    CLIENT_OUTBOX_MAX_HELD_READS_V1, CLIENT_OUTBOX_MAX_WAIT_MS_V1, CLIENT_OUTBOX_SCHEMA_VERSION_V1,
    ClientOutboxContentV1, ClientOutboxReadRequestV1, ClientOutboxRecipientV1,
    ClientOutboxSendRefusalV1, ClientOutboxSendRequestV1, ClientOutboxSenderV1,
    ClientOutboxSettleRequestV1, DomainStore, OperationIdV1,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::capability_wire::{CapabilityWire, clock, random_id};
use crate::{BackendDispatchError, BackendFailureDispositionV1, ServiceState};

const WIRE: CapabilityWire = CapabilityWire {
    schema_version: CLIENT_OUTBOX_SCHEMA_VERSION_V1,
    request_invalid: "client_outbox_request_invalid",
    store_failed: "client_outbox_store_failed",
    receipt_invalid: "client_outbox_receipt_invalid",
};

pub(crate) const SEND: &str = "client_outbox.send";
pub(crate) const STATUS: &str = "client_outbox.status";
pub(crate) const CLIENTS: &str = "client_outbox.clients";
pub(crate) const READ: &str = "client_outbox.read";
pub(crate) const SETTLE: &str = "client_outbox.settle";

/// What this backend keeps for its outbox while it runs: the signal a send
/// gives waiting reads, the reads' own pool of slots, apart from
/// conversation subscriptions, and which computers have a read waiting.
pub(crate) struct OutboxRuntime {
    changes: Notify,
    read_slots: Arc<Semaphore>,
    held: StdMutex<BTreeMap<String, Holder>>,
    generations: AtomicU64,
}

/// The read a computer has waiting now.
struct Holder {
    generation: u64,
    released: Arc<Notify>,
}

impl Default for OutboxRuntime {
    fn default() -> Self {
        Self {
            changes: Notify::new(),
            read_slots: Arc::new(Semaphore::new(CLIENT_OUTBOX_MAX_HELD_READS_V1)),
            held: StdMutex::new(BTreeMap::new()),
            generations: AtomicU64::new(0),
        }
    }
}

impl OutboxRuntime {
    /// The slots `client_outbox.read` is admitted from.
    pub(crate) fn read_slots(&self) -> &Arc<Semaphore> {
        &self.read_slots
    }

    #[cfg(test)]
    pub(crate) fn has_waiting_read(&self) -> bool {
        !self.held.lock().unwrap().is_empty()
    }

    /// Makes this read the one `client_id` has waiting. A read it already
    /// had is told to answer now: its connection may be gone, and a
    /// computer that reads again must not wait behind it.
    fn hold(&self, client_id: &str) -> HeldRead<'_> {
        let generation = self.generations.fetch_add(1, Ordering::Relaxed);
        let released = Arc::new(Notify::new());
        let previous = self
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                client_id.to_owned(),
                Holder {
                    generation,
                    released: Arc::clone(&released),
                },
            );
        if let Some(previous) = previous {
            previous.released.notify_one();
        }
        HeldRead {
            runtime: self,
            client_id: client_id.to_owned(),
            generation,
            released,
        }
    }
}

/// One computer's waiting read. Dropping it frees the place, unless a newer
/// read took it.
struct HeldRead<'a> {
    runtime: &'a OutboxRuntime,
    client_id: String,
    generation: u64,
    released: Arc<Notify>,
}

impl Drop for HeldRead<'_> {
    fn drop(&mut self) {
        let mut held = self
            .runtime
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if held
            .get(&self.client_id)
            .is_some_and(|holder| holder.generation == self.generation)
        {
            held.remove(&self.client_id);
        }
    }
}

/// How long a read may hold its request, beyond what an ordinary request
/// may: the longest wait it may ask for.
pub(crate) const READ_WAIT: Duration = Duration::from_millis(CLIENT_OUTBOX_MAX_WAIT_MS_V1);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SendBodyV1 {
    schema_version: u16,
    #[serde(default)]
    client_id: Option<String>,
    /// Who it is for on the computer, by Agent ID or name; absent with
    /// `parent`.
    #[serde(default)]
    recipient: Option<ClientOutboxRecipientV1>,
    /// For the agent of a computer that started the sender's Run, by its
    /// Agent ID, on that computer.
    #[serde(default)]
    parent: bool,
    content: ClientOutboxContentV1,
    sender: CallerAgentClaimV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StatusBodyV1 {
    schema_version: u16,
    /// The whole ID, or with `sender` its beginning, as text shows one.
    entry_id: String,
    /// The agent that asks: a beginning is looked for among its own messages.
    #[serde(default)]
    sender: Option<CallerAgentClaimV1>,
}

/// Whether `text` is the beginning of an entry ID, 6 to 31 of its 32 hex
/// digits.
fn entry_beginning(text: &str) -> bool {
    (6..32).contains(&text.len())
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClientsBodyV1 {
    schema_version: u16,
}

pub(crate) async fn invoke(
    state: &ServiceState,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    match operation {
        SEND => send(state, WIRE.parse(body)?).await,
        STATUS => {
            let request: StatusBodyV1 = WIRE.parse(body)?;
            WIRE.schema(request.schema_version)?;
            let not_found = || BackendDispatchError::terminal("client_outbox_entry_not_found");
            let entry_id = match request.sender {
                Some(claim) if entry_beginning(&request.entry_id) => {
                    let sender = sender(state, claim).await?;
                    let begun = state
                        .store
                        .client_outbox_messages_beginning(&request.entry_id, &sender.agent_id)
                        .await
                        .map_err(|error| WIRE.store_error(error))?;
                    // One that fits several names none, as one that fits none.
                    let [entry_id] = begun.as_slice() else {
                        return Err(not_found());
                    };
                    entry_id.clone()
                }
                _ => request.entry_id,
            };
            let status = state
                .store
                .client_outbox_status(&entry_id, clock()?)
                .await
                .map_err(|error| WIRE.store_error(error))?
                .ok_or_else(not_found)?;
            WIRE.encode(&status)
        }
        CLIENTS => {
            let request: ClientsBodyV1 = WIRE.parse(body)?;
            WIRE.schema(request.schema_version)?;
            let clients = state
                .store
                .client_outbox_clients(clock()?)
                .await
                .map_err(|error| WIRE.store_error(error))?;
            Ok(json!({ "schemaVersion": CLIENT_OUTBOX_SCHEMA_VERSION_V1, "clients": clients }))
        }
        READ => read(state, WIRE.parse(body)?).await,
        SETTLE => {
            let request: ClientOutboxSettleRequestV1 = WIRE.parse(body)?;
            let results = state
                .store
                .client_outbox_settle(&request, clock()?)
                .await
                .map_err(|error| WIRE.store_error(error))?;
            Ok(json!({ "schemaVersion": CLIENT_OUTBOX_SCHEMA_VERSION_V1, "results": results }))
        }
        _ => Err("backend_operation_unsupported".into()),
    }
}

async fn send(state: &ServiceState, body: SendBodyV1) -> Result<Value, BackendDispatchError> {
    WIRE.schema(body.schema_version)?;
    // One recipient, or `parent`, never both.
    if body.recipient.is_some() == body.parent {
        return Err(WIRE.request_invalid());
    }
    let sender = sender(state, body.sender).await?;
    // The sender's Run is read only when it decides something.
    let started_by = if body.parent || body.client_id.is_none() {
        parent_client(state, &sender.agent_id).await?
    } else {
        None
    };
    let named = body.client_id.is_some();
    let (client_id, recipient) = match (body.recipient, started_by) {
        // A sender a computer's agent started leaves it for that computer,
        // unless it names another.
        (Some(recipient), started_by) => (
            body.client_id
                .or_else(|| started_by.map(|parent| parent.client_id)),
            recipient,
        ),
        (None, Some(parent)) => {
            if body
                .client_id
                .as_ref()
                .is_some_and(|named| *named != parent.client_id)
            {
                return Err(WIRE.request_invalid());
            }
            (
                Some(parent.client_id),
                ClientOutboxRecipientV1::AgentId(parent.agent_id),
            )
        }
        (None, None) => {
            return Err(
                BackendDispatchError::terminal("client_outbox_no_parent_client").with_message(
                    "the agent this process runs as wasn't started by an agent of a computer",
                ),
            );
        }
    };
    let request = ClientOutboxSendRequestV1 {
        schema_version: body.schema_version,
        client_id,
        recipient,
        content: body.content,
    };
    request
        .validate()
        .map_err(|error| WIRE.store_error(error))?;
    let sent = state
        .store
        .client_outbox_send(&random_id()?, &random_id()?, &request, &sender, clock()?)
        .await
        .map_err(|error| WIRE.store_error(error))?;
    match sent {
        Ok(status) => {
            // A computer's read waiting for its first entry looks again.
            state.client_outbox.changes.notify_waiters();
            WIRE.encode(&status)
        }
        Err(ClientOutboxSendRefusalV1::ClientUnknown) if !named => Err(BackendDispatchError::terminal(
            ClientOutboxSendRefusalV1::ClientUnknown.code(),
        )
        .with_message(
            "the computer whose agent started this one doesn't read messages from this backend now",
        )),
        Err(ClientOutboxSendRefusalV1::RecipientUnsupported)
            if matches!(request.recipient, ClientOutboxRecipientV1::Relay(_)) =>
        {
            Err(BackendDispatchError::terminal(
                ClientOutboxSendRefusalV1::RecipientUnsupported.code(),
            )
            .with_message(
                "that computer's Dure backend does not support relaying messages to another \
                 backend yet; update Dure on that computer",
            ))
        }
        Err(refusal) => Err(refused(refusal)),
    }
}

/// The agent of a computer that started `agent`'s Run here, as the Run
/// recorded it, if one did.
async fn parent_client(
    state: &ServiceState,
    agent: &AgentIdV1,
) -> Result<Option<AgentSpawnParentClientV1>, BackendDispatchError> {
    Ok(state
        .store
        .agent_spawn_receipt_by_agent_id(agent)
        .await
        .map_err(|error| WIRE.store_error(error))?
        .and_then(|receipt| receipt.plan.request.parent_client))
}

/// Leaves the latest result of a Run an agent of `parent`'s computer started
/// here, from its child `sender`, for that agent (#1799, slice 4), under
/// `entry_id`, which names the outcome: one already left isn't left again.
/// While that computer isn't linked nothing reads for it, so the result is
/// left out and the child's next outcome is left once it is. `Err` when as
/// many entries wait as may: the caller tries again. A quiet report uses
/// its own retry clock so a full outbox never holds up a later result.
pub(crate) async fn leave_child_result(
    state: &ServiceState,
    entry_id: &str,
    parent: &AgentSpawnParentClientV1,
    sender: &ClientOutboxSenderV1,
    content: &ClientOutboxContentV1,
) -> Result<bool, BackendDispatchError> {
    let left = state
        .store
        .client_outbox_put_child_result(entry_id, &random_id()?, parent, sender, content, clock()?)
        .await
        .map_err(|error| WIRE.store_error(error))?;
    match left {
        Ok(true) => {
            // The computer's read waiting for its first entry looks again.
            state.client_outbox.changes.notify_waiters();
            Ok(true)
        }
        Err(full @ ClientOutboxSendRefusalV1::Full(_)) if !content.is_quiet_report() => {
            Err(refused(full))
        }
        Ok(false) | Err(_) => Ok(false),
    }
}

/// Whether a computer was ever left a result of this Run.
pub(crate) async fn child_result_was_left(
    state: &ServiceState,
    operation_id: &OperationIdV1,
) -> Result<bool, BackendDispatchError> {
    state
        .store
        .client_outbox_child_result_was_left(operation_id)
        .await
        .map_err(|error| WIRE.store_error(error))
}

/// The agent that sends: the one the sending process claims to run as, when
/// this backend has it (`CallerAgentClaimV1`). A process that names no such
/// agent sends nothing. The body has no other field that names a sender.
async fn sender(
    state: &ServiceState,
    claim: CallerAgentClaimV1,
) -> Result<ClientOutboxSenderV1, BackendDispatchError> {
    let unknown = || {
        BackendDispatchError::terminal("client_outbox_sender_unknown")
            .with_message("only an agent of this backend can leave a message for a computer")
    };
    let agent_id = claim.agent(state).await.ok_or_else(unknown)?;
    let record = state
        .store
        .agent(&agent_id)
        .await
        .map_err(|error| WIRE.store_error(error))?
        .ok_or_else(unknown)?;
    Ok(ClientOutboxSenderV1::of(agent_id, &record.display_name))
}

/// Reads a computer's page. When nothing waits, it waits up to `waitMs`,
/// reading again after each send, until an entry comes or the time is up.
/// Each wait is armed before the read it follows, so no send is missed. A
/// computer has one read waiting: a newer read of it takes the place, and
/// the older one answers at once.
async fn read(
    state: &ServiceState,
    request: ClientOutboxReadRequestV1,
) -> Result<Value, BackendDispatchError> {
    let deadline = Instant::now() + Duration::from_millis(request.wait_ms);
    let epoch = random_id()?;
    let mut held = None;
    loop {
        let changed = state.client_outbox.changes.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        let page = state
            .store
            .client_outbox_read(&request, &epoch, clock()?)
            .await
            .map_err(|error| WIRE.store_error(error))?
            .map_err(|refusal| BackendDispatchError::terminal(refusal.code()))?;
        if !page.entries.is_empty() || Instant::now() >= deadline {
            return WIRE.encode(&page);
        }
        let held = held.get_or_insert_with(|| state.client_outbox.hold(&request.client.client_id));
        tokio::select! {
            () = &mut changed => {}
            () = held.released.notified() => return WIRE.encode(&page),
            () = tokio::time::sleep_until(deadline) => return WIRE.encode(&page),
        }
    }
}

fn refused(refusal: ClientOutboxSendRefusalV1) -> BackendDispatchError {
    let error = BackendDispatchError::terminal(refusal.code());
    match refusal {
        ClientOutboxSendRefusalV1::NoLinkedClient => {
            error.with_message("no computer reads messages from this backend yet")
        }
        ClientOutboxSendRefusalV1::ClientAmbiguous => {
            error.with_message("several computers take messages from this backend; name one")
        }
        ClientOutboxSendRefusalV1::ClientUnknown => {
            error.with_message("no linked computer has that ID")
        }
        ClientOutboxSendRefusalV1::RecipientUnsupported => error.with_message(
            "that computer's Dure backend does not support this recipient form yet; \
             update Dure on that computer, or use the agent's Agent ID or single-word name",
        ),
        ClientOutboxSendRefusalV1::Full(full) => error
            .with_details(json!({ "outboxFull": full }))
            .with_message(
                "as many messages as may wait already wait: for that agent, for that computer, or from this agent",
            )
            .with_disposition(BackendFailureDispositionV1::RetrySame),
    }
}
