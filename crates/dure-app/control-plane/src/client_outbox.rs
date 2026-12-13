//! The client outbox's operations (`client_outbox.v1`, #1799).
//!
//! - `client_outbox.send`: an agent here leaves a message for an agent on a
//!   computer that uses this backend. The backend names the sending agent
//!   itself, from the Session or Agent the sending process runs as.
//! - `client_outbox.status`: where one entry stands, for its sender.
//! - `client_outbox.clients`: the computers linked now.
//! - `client_outbox.read`: a computer asks for its waiting entries, and
//!   waits up to `waitMs` for a first one, on its own persistent connection.
//! - `client_outbox.settle`: that computer reports what became of them.
//!
//! This backend never connects to a computer and runs nothing a computer
//! sends: a read and a settlement change only this outbox.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::time::Duration;

use tokio::sync::{Notify, Semaphore};
use tokio::time::Instant;

use dure_app::{
    CLIENT_OUTBOX_MAX_HELD_READS_V1, CLIENT_OUTBOX_MAX_WAIT_MS_V1, CLIENT_OUTBOX_SCHEMA_VERSION_V1,
    ClientOutboxContentV1, ClientOutboxReadRequestV1, ClientOutboxRecipientV1,
    ClientOutboxSendRefusalV1, ClientOutboxSendRequestV1, ClientOutboxSenderV1,
    ClientOutboxSettleRequestV1, DomainStore, DomainStoreErrorV1,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::{BackendDispatchError, BackendFailureDispositionV1, ServiceState, now_ms};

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
    held: StdMutex<BTreeSet<String>>,
}

impl Default for OutboxRuntime {
    fn default() -> Self {
        Self {
            changes: Notify::new(),
            read_slots: Arc::new(Semaphore::new(CLIENT_OUTBOX_MAX_HELD_READS_V1)),
            held: StdMutex::new(BTreeSet::new()),
        }
    }
}

impl OutboxRuntime {
    /// The slots `client_outbox.read` is admitted from.
    pub(crate) fn read_slots(&self) -> &Arc<Semaphore> {
        &self.read_slots
    }

    /// Marks that `client_id` has a read waiting, unless one already does.
    fn hold(&self, client_id: &str) -> Option<HeldRead<'_>> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.insert(client_id.to_owned()).then(|| HeldRead {
            runtime: self,
            client_id: client_id.to_owned(),
        })
    }
}

/// One computer's waiting read; dropping it lets the next one wait.
struct HeldRead<'a> {
    runtime: &'a OutboxRuntime,
    client_id: String,
}

impl Drop for HeldRead<'_> {
    fn drop(&mut self) {
        self.runtime
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.client_id);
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
    recipient: ClientOutboxRecipientV1,
    content: ClientOutboxContentV1,
    sender: CallerAgentClaimV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StatusBodyV1 {
    schema_version: u16,
    entry_id: String,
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
        SEND => send(state, parse(body)?).await,
        STATUS => {
            let request: StatusBodyV1 = parse(body)?;
            schema(request.schema_version)?;
            let status = state
                .store
                .client_outbox_status(&request.entry_id, clock()?)
                .await
                .map_err(store_error)?
                .ok_or_else(|| BackendDispatchError::terminal("client_outbox_entry_not_found"))?;
            encode(&status)
        }
        CLIENTS => {
            let request: ClientsBodyV1 = parse(body)?;
            schema(request.schema_version)?;
            let clients = state
                .store
                .client_outbox_clients(clock()?)
                .await
                .map_err(store_error)?;
            Ok(json!({ "schemaVersion": CLIENT_OUTBOX_SCHEMA_VERSION_V1, "clients": clients }))
        }
        READ => read(state, parse(body)?).await,
        SETTLE => {
            let request: ClientOutboxSettleRequestV1 = parse(body)?;
            let results = state
                .store
                .client_outbox_settle(&request, clock()?)
                .await
                .map_err(store_error)?;
            Ok(json!({ "schemaVersion": CLIENT_OUTBOX_SCHEMA_VERSION_V1, "results": results }))
        }
        _ => Err("backend_operation_unsupported".into()),
    }
}

async fn send(state: &ServiceState, body: SendBodyV1) -> Result<Value, BackendDispatchError> {
    let request = ClientOutboxSendRequestV1 {
        schema_version: body.schema_version,
        client_id: body.client_id,
        recipient: body.recipient,
        content: body.content,
    };
    request.validate().map_err(store_error)?;
    let sender = sender(state, body.sender).await?;
    let sent = state
        .store
        .client_outbox_send(&random_hex()?, &random_hex()?, &request, &sender, clock()?)
        .await
        .map_err(store_error)?;
    match sent {
        Ok(status) => {
            // A computer's read waiting for its first entry looks again.
            state.client_outbox.changes.notify_waiters();
            encode(&status)
        }
        Err(refusal) => Err(refused(refusal)),
    }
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
        .map_err(store_error)?
        .ok_or_else(unknown)?;
    Ok(ClientOutboxSenderV1::of(agent_id, &record.display_name))
}

/// Reads a computer's page. When nothing waits, it waits up to `waitMs`,
/// reading again after each send, until an entry comes or the time is up.
/// Each wait is armed before the read it follows, so no send is missed. A
/// computer has at most one read waiting: another of its reads answers at
/// once.
async fn read(
    state: &ServiceState,
    request: ClientOutboxReadRequestV1,
) -> Result<Value, BackendDispatchError> {
    let deadline = Instant::now() + Duration::from_millis(request.wait_ms);
    let epoch = random_hex()?;
    let mut held = None;
    loop {
        let changed = state.client_outbox.changes.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        let page = state
            .store
            .client_outbox_read(&request, &epoch, clock()?)
            .await
            .map_err(store_error)?
            .map_err(|refusal| BackendDispatchError::terminal(refusal.code()))?;
        if !page.entries.is_empty() || Instant::now() >= deadline {
            return encode(&page);
        }
        if held.is_none() {
            held = state.client_outbox.hold(&request.client.client_id);
            if held.is_none() {
                return encode(&page);
            }
        }
        if tokio::time::timeout_at(deadline, changed).await.is_err() {
            return encode(&page);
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
        ClientOutboxSendRefusalV1::Full => error
            .with_message("too many messages wait for that computer, or from this agent")
            .with_disposition(BackendFailureDispositionV1::RetrySame),
    }
}

fn parse<T: for<'de> Deserialize<'de>>(body: &Value) -> Result<T, BackendDispatchError> {
    serde_json::from_value(body.clone()).map_err(|_| request_invalid())
}

fn schema(version: u16) -> Result<(), BackendDispatchError> {
    if version == CLIENT_OUTBOX_SCHEMA_VERSION_V1 {
        Ok(())
    } else {
        Err(request_invalid())
    }
}

fn request_invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("client_outbox_request_invalid")
}

fn store_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    match error {
        DomainStoreErrorV1::InvalidRecord { .. } => request_invalid(),
        _ => "client_outbox_store_failed".into(),
    }
}

fn encode(value: &impl serde::Serialize) -> Result<Value, BackendDispatchError> {
    serde_json::to_value(value).map_err(|_| "client_outbox_receipt_invalid".into())
}

fn clock() -> Result<i64, BackendDispatchError> {
    now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))
}

/// 128 random bits as 32 lowercase hex digits.
fn random_hex() -> Result<String, BackendDispatchError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| BackendDispatchError::from("client_outbox_entropy_unavailable"))?;
    let mut value = String::with_capacity(32);
    for byte in bytes {
        let _ = write!(value, "{byte:02x}");
    }
    Ok(value)
}
