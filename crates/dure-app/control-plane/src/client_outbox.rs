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

use std::fmt::Write as _;
use std::time::Duration;

use dure_app::{
    AgentIdV1, CLIENT_OUTBOX_MAX_WAIT_MS_V1, CLIENT_OUTBOX_SCHEMA_VERSION_V1,
    ClientOutboxContentV1, ClientOutboxReadRequestV1, ClientOutboxRecipientV1,
    ClientOutboxSendRefusalV1, ClientOutboxSendRequestV1, ClientOutboxSenderV1,
    ClientOutboxSettleRequestV1, DomainStore, DomainStoreErrorV1,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_runtime_session_lookup::session_agent;
use crate::{BackendDispatchError, BackendFailureDispositionV1, ServiceState, now_ms, valid_token};

pub(crate) const SEND: &str = "client_outbox.send";
pub(crate) const STATUS: &str = "client_outbox.status";
pub(crate) const CLIENTS: &str = "client_outbox.clients";
pub(crate) const READ: &str = "client_outbox.read";
pub(crate) const SETTLE: &str = "client_outbox.settle";

/// How long a read may hold its request, beyond what an ordinary request
/// may: the longest wait it may ask for.
pub(crate) const READ_WAIT: Duration = Duration::from_millis(CLIENT_OUTBOX_MAX_WAIT_MS_V1);

/// What the sending process says about itself: the Agent it runs as (a Chat
/// agent's `DURE_AGENT_ID`) or the exact Session it runs in. Like a tracked
/// message's sender it is a claim, not an authenticated identity: every
/// process here runs as this backend's one user.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SenderClaimV1 {
    #[serde(default)]
    agent_id: Option<AgentIdV1>,
    #[serde(default)]
    session: Option<SenderSessionV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SenderSessionV1 {
    session_id: String,
    workspace_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SendBodyV1 {
    schema_version: u16,
    #[serde(default)]
    client_id: Option<String>,
    recipient: ClientOutboxRecipientV1,
    content: ClientOutboxContentV1,
    sender: SenderClaimV1,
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
            let settled = state
                .store
                .client_outbox_settle(&request, clock()?)
                .await
                .map_err(store_error)?;
            Ok(json!({ "schemaVersion": CLIENT_OUTBOX_SCHEMA_VERSION_V1, "settled": settled }))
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
            state.client_outbox_changes.notify_waiters();
            encode(&status)
        }
        Err(refusal) => Err(refused(refusal)),
    }
}

/// The agent that sends: the claimed Agent when this backend has it,
/// otherwise the one Agent bound to the claimed Session. A process that is
/// neither sends nothing.
async fn sender(
    state: &ServiceState,
    claim: SenderClaimV1,
) -> Result<ClientOutboxSenderV1, BackendDispatchError> {
    let unknown = || {
        BackendDispatchError::terminal("client_outbox_sender_unknown")
            .with_message("only an agent of this backend can leave a message for a computer")
    };
    let agent_id = match (claim.agent_id, claim.session) {
        (Some(agent_id), _) => agent_id,
        (None, Some(session))
            if valid_token(&session.session_id) && valid_token(&session.workspace_id) =>
        {
            session_agent(state, &session.session_id, &session.workspace_id)
                .await
                .ok_or_else(unknown)?
        }
        _ => return Err(unknown()),
    };
    let record = state
        .store
        .agent(&agent_id)
        .await
        .map_err(store_error)?
        .ok_or_else(unknown)?;
    Ok(ClientOutboxSenderV1::of(agent_id, &record.display_name))
}

/// Reads a computer's page, and when nothing waits, waits up to `waitMs`
/// for a send before reading once more. The wait is armed before the first
/// read, so a send between the two is not missed.
async fn read(
    state: &ServiceState,
    request: ClientOutboxReadRequestV1,
) -> Result<Value, BackendDispatchError> {
    let changed = state.client_outbox_changes.notified();
    tokio::pin!(changed);
    changed.as_mut().enable();
    let epoch = random_hex()?;
    let page = state
        .store
        .client_outbox_read(&request, &epoch, clock()?)
        .await
        .map_err(store_error)?;
    if !page.entries.is_empty() || request.wait_ms == 0 {
        return encode(&page);
    }
    let _ = tokio::time::timeout(Duration::from_millis(request.wait_ms), changed).await;
    let page = state
        .store
        .client_outbox_read(&request, &epoch, clock()?)
        .await
        .map_err(store_error)?;
    encode(&page)
}

fn refused(refusal: ClientOutboxSendRefusalV1) -> BackendDispatchError {
    let error = BackendDispatchError::terminal(refusal.code());
    match refusal {
        ClientOutboxSendRefusalV1::NoLinkedClient => error.with_message(
            "no computer that uses this backend takes messages from it; the person turns messages on for this host on their computer",
        ),
        ClientOutboxSendRefusalV1::ClientAmbiguous(clients) => error
            .with_message("several computers take messages from this backend; name one")
            .with_details(json!({ "clients": clients })),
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
