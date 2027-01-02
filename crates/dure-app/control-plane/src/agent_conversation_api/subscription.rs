//! Framing and lifetime of subscriptions on a backend connection.
use std::future::Future;
use std::io;
use std::sync::Arc;

use dure_app::{AgentInteractionBindingV1, AgentTimelineFailureV1};
use dure_backend_client::local_stream::{LocalStream, LocalWriteHalf};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;

use super::{
    AgentConversationApiErrorV1, AgentConversationChangeV1, AgentConversationSubscriptionV1,
    ReadForm,
};
use crate::agent_runtime_projection::{self, AgentRuntimeObservedV1};
use crate::{
    BACKEND_ERROR_KIND, BACKEND_PROTOCOL_API, BACKEND_RESPONSE_KIND, BackendDispatchError,
    BackendRequest, MAX_RESPONSE_BYTES, REQUEST_DEADLINE, REQUEST_IO_TIMEOUT, ServiceState,
    agent_conversation_api_error, backend_error_body, backend_observation,
    requests_persistent_connection, validate_request,
};

pub(super) async fn write_persistent_frame(
    stream: &mut LocalStream,
    value: &Value,
) -> io::Result<()> {
    let mut source = serde_json::to_vec(value)?;
    if source.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "backend subscription frame is too large",
        ));
    }
    source.push(b'\n');
    timeout(REQUEST_IO_TIMEOUT, async {
        stream.write_all(&source).await?;
        stream.flush().await
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "backend response timed out"))?
}

/// Writes one subscription event in the backend's event envelope.
pub(crate) async fn write_subscription_event(
    writer: &mut LocalWriteHalf,
    state: &ServiceState,
    event: Value,
) -> io::Result<()> {
    let event = json!({
        "schemaVersion": 1,
        "apiVersion": BACKEND_PROTOCOL_API,
        "kind": "dure.backend.event",
        "backend": backend_observation(&state.descriptor),
        "event": event,
    });
    let mut source = serde_json::to_vec(&event)?;
    if source.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "backend subscription frame is too large",
        ));
    }
    source.push(b'\n');
    timeout(REQUEST_IO_TIMEOUT, async {
        writer.write_all(&source).await?;
        writer.flush().await
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "backend event timed out"))?
}

async fn stream_subscription(
    state: Arc<ServiceState>,
    stream: LocalStream,
    request_id: String,
    mut subscription: AgentConversationSubscriptionV1,
    _subscription_permit: OwnedSemaphorePermit,
) -> io::Result<()> {
    let (mut reader, mut writer) = stream.into_split();
    loop {
        let change = tokio::select! {
            read = reader.read_u8() => {
                let _ = read;
                return Ok(());
            }
            change = subscription.next() => change,
        };
        let event = match change {
            Some(AgentConversationChangeV1::Changed(notification)) => json!({
                "schemaVersion": 1,
                "topic": "agent_conversation.changed",
                "subscriptionRequestId": request_id,
                "notification": notification,
            }),
            Some(AgentConversationChangeV1::ResetRequired) => json!({
                "schemaVersion": 1,
                "topic": "agent_conversation.reset_required",
                "subscriptionRequestId": request_id,
                "interactionSessionId": subscription.interaction_session_id,
            }),
            None => return Ok(()),
        };
        write_subscription_event(&mut writer, &state, event).await?;
    }
}

// The page and binding have strict schemas shared by older clients. Keep
// these optional hints beside the read, outside both contracts: where the
// conversation runs, that its turn can't be stopped
// ([`super::AgentConversationApi::stops`]), and the login the latest failure is
// about when moving to another account answers it. A client offers Stop
// without the hint, and takes a failure for the login it first saw it on.
// A selection lets the phone hub check a reading after a between-turn pick.
pub(crate) async fn project_hints(
    state: &ServiceState,
    result: &mut Value,
    selection: bool,
) -> Result<(), AgentConversationApiErrorV1> {
    let Some(binding) = result
        .pointer("/read/page/binding")
        .and_then(|binding| AgentInteractionBindingV1::deserialize(binding).ok())
    else {
        return Ok(());
    };
    let in_cloud = state
        .store
        .agent_runs_in_cloud(&binding.agent_id)
        .await
        .map_err(|_| AgentConversationApiErrorV1::StoreFailed)?;
    if in_cloud {
        result["place"] = json!({"kind":"cloud"});
        // Keep the typed timeline readable by older clients. As with place,
        // the hint is beside the page, keyed by the original input ID.
        if let Some(rows) = result.pointer("/read/page/rows").and_then(Value::as_array)
            && let Ok(counts) = state
                .store
                .cloud_omissions(binding.interaction_session_id.as_str())
                .await
            && !counts.is_empty()
        {
            let shown: std::collections::HashSet<_> = rows
                .iter()
                .filter_map(|row| row.pointer("/item/clientMessageId")?.as_str())
                .collect();
            let counts: std::collections::BTreeMap<_, _> = counts
                .into_iter()
                .filter(|(id, _)| shown.contains(id.as_str()))
                .collect();
            if !counts.is_empty() {
                result["privateDetailsOmitted"] = json!(counts);
            }
        }
    }
    if !state.agent_conversations.stops(&binding, in_cloud) {
        result["stops"] = json!(false);
    }
    let failure = result
        .pointer("/read/page/latestFailure")
        .and_then(|failure| AgentTimelineFailureV1::deserialize(failure).ok())
        .filter(|failure| failure.reason.account_recovery_cause().is_some());
    if let Some(failure) = failure {
        match state
            .store
            .agent_login_at(&binding.agent_id, failure.created_at_ms)
            .await
        {
            Ok(Some((provider_id, login))) => {
                result["failedOn"] = json!({
                    "providerId": provider_id,
                    "credentialReferenceId": login.reference_id(),
                });
            }
            Ok(None) => {}
            // The conversation reads without it.
            Err(error) => {
                tracing::warn!(%error, "Could not read the login a failed turn ran on");
            }
        }
    }
    if !selection {
        return Ok(());
    }
    // A turn or a pick can hold the operation lock for minutes. Read the
    // committed selection directly, including the next launch while at rest.
    let selection = match agent_runtime_projection::read_from(&state.store, &binding.agent_id).await
    {
        Ok(AgentRuntimeObservedV1::Stable {
            authority,
            selection,
        }) => Some((*authority, selection.model)),
        Ok(AgentRuntimeObservedV1::Transitioning { transition, .. }) => {
            let model = transition.intent.effective_launch_selection().model;
            Some((transition.intent.source_authority, model))
        }
        _ => None,
    };
    // Only repeat the authority of this very page. Never expose a terminal
    // binding or another conversation's selection.
    if let Some((authority, model)) = selection
        && let dure_app::AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: current } =
            &authority
        && current.same_history_authority(&binding)
    {
        result["selection"] = json!({"authority": authority, "model": model});
    }
    Ok(())
}

pub(crate) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<LocalStream>,
    request: BackendRequest,
) -> io::Result<()> {
    let form = ReadForm::of(&request.expected.required_capabilities);
    serve_subscription(
        state,
        reader,
        request,
        move |state, body| async move {
            let mut subscription = state
                .agent_conversations
                .subscribe(&body)
                .await
                .map_err(agent_conversation_api_error)?;
            subscription.initial = form.shape(subscription.initial);
            let mut result = json!({ "schemaVersion": 1, "read": subscription.initial });
            project_hints(&state, &mut result, false)
                .await
                .map_err(agent_conversation_api_error)?;
            Ok((result, subscription))
        },
        stream_subscription,
    )
    .await
}

/// Admits and serves one backend subscription on a persistent connection.
/// Opening holds a request slot and the request deadline; streaming holds a
/// subscription slot until the client closes. `open` answers the request with
/// its result and the state `stream` serves events from.
pub(crate) async fn serve_subscription<T, Open, Opened, Stream, Streamed>(
    state: Arc<ServiceState>,
    reader: BufReader<LocalStream>,
    request: BackendRequest,
    open: Open,
    stream: Stream,
) -> io::Result<()>
where
    Open: FnOnce(Arc<ServiceState>, Value) -> Opened,
    Opened: Future<Output = Result<(Value, T), BackendDispatchError>>,
    Stream: FnOnce(Arc<ServiceState>, LocalStream, String, T, OwnedSemaphorePermit) -> Streamed,
    Streamed: Future<Output = io::Result<()>>,
{
    let slots = Arc::clone(&state.subscription_slots);
    serve_persistent_with_slots(
        state,
        reader,
        request,
        slots,
        |state, body| async move {
            open(state, body)
                .await
                .map(|(result, opened)| (result, Some(opened)))
        },
        stream,
    )
    .await
}

/// [`serve_subscription`] using a caller-selected pool of long-lived slots
/// (for example, heavy-command turns keep their own pool so they never compete
/// with conversation or Work subscriptions). When `open` returns `None`, the
/// response frame is sent and the connection closes immediately without taking
/// a long-lived slot.
pub(crate) async fn serve_persistent_with_slots<T, Open, Opened, Stream, Streamed>(
    state: Arc<ServiceState>,
    mut reader: BufReader<LocalStream>,
    request: BackendRequest,
    slots: Arc<Semaphore>,
    open: Open,
    stream: Stream,
) -> io::Result<()>
where
    Open: FnOnce(Arc<ServiceState>, Value) -> Opened,
    Opened: Future<Output = Result<(Value, Option<T>), BackendDispatchError>>,
    Stream: FnOnce(Arc<ServiceState>, LocalStream, String, T, OwnedSemaphorePermit) -> Streamed,
    Streamed: Future<Output = io::Result<()>>,
{
    let request_id = request.request_id.clone();
    let error = |error: Value| {
        json!({
            "schemaVersion": 1,
            "apiVersion": BACKEND_PROTOCOL_API,
            "kind": BACKEND_ERROR_KIND,
            "requestId": request_id,
            "backend": backend_observation(&state.descriptor),
            "error": error,
        })
    };
    let ok = |result: Value| {
        json!({
            "schemaVersion": 1,
            "apiVersion": BACKEND_PROTOCOL_API,
            "kind": BACKEND_RESPONSE_KIND,
            "requestId": request_id,
            "backend": backend_observation(&state.descriptor),
            "result": result,
        })
    };
    let response = match validate_request(&request, &state) {
        Ok(_) if !requests_persistent_connection(&request) => {
            error(backend_error_body(BackendDispatchError::terminal(
                "agent_conversation_subscription_requires_persistent_connection",
            )))
        }
        Ok(_) => match Arc::clone(&state.request_slots).try_acquire_owned() {
            Err(_) => error(json!({
                "code": "backend_busy",
                "message": "backend request capacity is exhausted",
                "details": { "disposition": "retry_same" }
            })),
            Ok(permit) => {
                let started = std::time::Instant::now();
                let opened = crate::request_execution::with_deadline(
                    REQUEST_DEADLINE,
                    open(Arc::clone(&state), request.body),
                )
                .await;
                drop(permit);
                match opened {
                    Err(deadline) => error(backend_error_body(crate::request_deadline_exceeded(
                        &request.operation,
                        started.elapsed(),
                        deadline,
                    ))),
                    Ok(Err(failure)) => error(backend_error_body(failure)),
                    Ok(Ok((result, None))) => ok(result),
                    Ok(Ok((result, Some(opened)))) => match slots.try_acquire_owned() {
                        Err(_) => error(json!({
                            "code": "backend_subscription_capacity",
                            "message": "backend subscription capacity is exhausted",
                            "details": { "disposition": "retry_same" }
                        })),
                        Ok(subscription_permit) => {
                            let response = ok(result);
                            write_persistent_frame(reader.get_mut(), &response).await?;
                            if !reader.buffer().is_empty() {
                                return Ok(());
                            }
                            return stream(
                                state,
                                reader.into_inner(),
                                request_id,
                                opened,
                                subscription_permit,
                            )
                            .await;
                        }
                    },
                }
            }
        },
        Err(code) => error(json!({ "code": code, "message": "backend request rejected" })),
    };
    write_persistent_frame(reader.get_mut(), &response).await
}
