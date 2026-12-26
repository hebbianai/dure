use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dure_app::*;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::agent_conversation::{
    AgentConversationService, AgentProviderCommandErrorV1 as Error, AgentProviderCommandFuture,
    AgentProviderCommands,
};
use crate::hmux_session_inspection::AgentActivityEvidence;
use crate::json_rpc_socket_client::JsonRpcSocketIncoming;
use crate::managed_provider_connection::{
    ActivityFuture, AttachLogin, AttachedProviderConnection, ManagedProviderConnection,
    StartChecks, retry_read,
};
use crate::pi_session_client::{
    Entries, HistoryWindowBounds, PiSessionClient, command_error, read_error,
};
use crate::provider_timeline_journal::{
    ProviderTimelineJournal, evidence_value, now_ms, protocol_error, store_error,
};
use crate::provider_turn_boundary::TurnBoundary;
use crate::provider_turn_settings::ProviderTurnSettings;
use crate::structured_provider_runtime::{
    StructuredProviderRuntimeErrorKindV1, StructuredProviderRuntimeErrorV1,
};

mod projection;
use projection::*;

#[derive(Default)]
struct Projection {
    anchors: BTreeMap<AgentClientMessageIdV1, PromptAnchor>,
    active: Option<TurnContext>,
    /// The turn someone stopped last.
    stopped: Option<AgentClientMessageIdV1>,
    pending: BTreeMap<String, Value>,
    /// The session's entries from its newest prompt on, which the next sync
    /// extends with what Pi appended after them. `None` until the attach
    /// reads the session's newest window.
    entries: Option<Entries>,
    /// Whether the timeline holds any turn, which a window of the session's
    /// history then continues rather than opens.
    holds_turns: bool,
}

struct PiTimelineBridge<S> {
    binding: AgentInteractionBindingV1,
    client: PiSessionClient,
    service: Arc<AgentConversationService<S>>,
    journal: ProviderTimelineJournal<S>,
    projection: Mutex<Projection>,
    start_checks: StartChecks,
    established: AtomicBool,
    connected: AtomicBool,
    accepting: AtomicBool,
}

pub(crate) async fn attach<S: AgentTimelineStore + dure_app::AgentSpawnJournalStore + 'static>(
    binding: &AgentInteractionBindingV1,
    endpoint: &Path,
    cwd: &Path,
    login: AttachLogin<'_>,
    settings: &ProviderTurnSettings,
    service: Arc<AgentConversationService<S>>,
) -> Result<AttachedProviderConnection, StructuredProviderRuntimeErrorV1> {
    attach_inner(binding, endpoint, cwd, login, settings, service)
        .await
        .map_err(|error| {
            StructuredProviderRuntimeErrorV1::new(
                StructuredProviderRuntimeErrorKindV1::LaunchFailed,
                error.code,
            )
            .with_detail(Some(error.detail))
        })
}

async fn attach_inner<S: AgentTimelineStore + AgentSpawnJournalStore + 'static>(
    binding: &AgentInteractionBindingV1,
    endpoint: &Path,
    cwd: &Path,
    login: AttachLogin<'_>,
    settings: &ProviderTurnSettings,
    service: Arc<AgentConversationService<S>>,
) -> Result<AttachedProviderConnection, Error> {
    let (client, events) =
        PiSessionClient::connect(endpoint, cwd, binding, login.patience()).await?;
    let state = client.state().await?;
    if let Some(model) = &settings.model {
        let actual = format!(
            "{}/{}",
            crate::pi_session_client::field(&state.model, "provider")?,
            crate::pi_session_client::field(&state.model, "id")?
        );
        if actual != model.as_str() {
            return Err(protocol_error(
                "Pi did not select the requested exact model",
            ));
        }
    }
    if settings
        .effort
        .as_ref()
        .is_some_and(|effort| effort.as_str() != state.thinking_level)
    {
        return Err(protocol_error(
            "Pi did not select the requested thinking level",
        ));
    }
    let journal = ProviderTimelineJournal::new(service.clone(), binding).await?;
    let existing = journal.existing_rows().await?;
    let mut projection = Projection {
        active: existing.active_turn.map(|turn| TurnContext {
            turn_id: turn.turn_id,
            client_message_id: turn.client_message_id,
        }),
        holds_turns: existing.rows.iter().any(|row| row.item.turn_id.is_some()),
        ..Default::default()
    };
    for row in &existing.rows {
        if let Some(value) = evidence_value(row, "provider.pi", "prompt_anchor") {
            let anchor: PromptAnchor = serde_json::from_value(value).map_err(store_error)?;
            projection
                .anchors
                .insert(anchor.context.client_message_id.clone(), anchor);
        }
    }
    for row in &existing.rows {
        if let Some(value) = evidence_value(row, "provider.pi", "prompt_without_message") {
            let client: AgentClientMessageIdV1 =
                serde_json::from_value(value).map_err(store_error)?;
            projection.anchors.remove(&client);
        }
    }
    let bridge = Arc::new(PiTimelineBridge {
        binding: binding.clone(),
        client,
        service: service.clone(),
        journal,
        projection: Mutex::new(projection),
        start_checks: Default::default(),
        established: AtomicBool::new(binding.provider_conversation_ref.is_some()),
        connected: AtomicBool::new(true),
        accepting: AtomicBool::new(true),
    });
    // The first sync reads the session's newest window; later ones only
    // what Pi appends live.
    bridge.sync(&mut *bridge.projection.lock().await).await?;
    bridge.journal.settle_history().await?;
    bridge.journal.start_session().await?;
    let initialized = item(
        &format!("initialized:{}", binding.runtime.runtime_generation),
        None,
        None,
        AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: "provider.pi".into(),
            kind: "provider_session_initialized".into(),
            value: json!({
                "model": format!("{}/{}", state.model["provider"].as_str().unwrap_or_default(), state.model["id"].as_str().unwrap_or_default()),
                "permissionMode": "default", "effort": state.thinking_level,
            }),
        },
        binding.updated_at_ms,
    )?;
    bridge.journal.append_once(vec![initialized]).await?;
    if let Ok(catalog) = bridge.client.catalog(&state).await {
        let row = item(
            &format!("catalog:{}", binding.runtime.runtime_generation),
            None,
            None,
            AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "provider.pi".into(),
                kind: "provider_catalog".into(),
                value: catalog,
            },
            binding.updated_at_ms,
        )?;
        let _ = bridge.journal.append_once(vec![row]).await;
    }
    let binding = service
        .binding(&binding.interaction_session_id)
        .await
        .map_err(store_error)?
        .ok_or_else(|| protocol_error("Pi binding missing after attachment"))?;
    Ok(AttachedProviderConnection {
        binding,
        connection: bridge.clone(),
        commands: bridge.clone(),
        handler: bridge.spawn(events),
    })
}

impl<S: AgentTimelineStore + 'static> PiTimelineBridge<S> {
    /// Projects what Pi recorded since the last sync. The first sync reads the
    /// session's newest window, so a session longer than one answer opens
    /// with its newest history; later ones read only what Pi appended.
    async fn sync(&self, projection: &mut Projection) -> Result<ProjectedHistory, Error> {
        let state = self.client.state().await?;
        let mut entries = match projection.entries.take() {
            Some(mut entries) => {
                if let Err(error) = self.client.read_newer(&mut entries).await {
                    projection.entries = Some(entries);
                    return Err(error);
                }
                entries
            }
            None => {
                self.client
                    .history(&state, HistoryWindowBounds::ATTACH)
                    .await?
            }
        };
        let materialized = self.client.is_materialized(&state)?;
        if materialized && !self.established.load(Ordering::SeqCst) {
            self.journal
                .commit(vec![
                    AgentTimelineMutationV1::EstablishProviderConversation {
                        provider_conversation_ref: self.client.session.as_str().into(),
                        established_at_ms: now_ms()?,
                    },
                ])
                .await?;
            self.established.store(true, Ordering::SeqCst);
        } else if !materialized && self.established.load(Ordering::SeqCst) {
            return Err(protocol_error("Pi lost its persisted conversation"));
        }
        let newest = if state.busy() {
            NewestTurn::Running
        } else if projection
            .active
            .as_ref()
            .is_some_and(|turn| projection.stopped.as_ref() == Some(&turn.client_message_id))
        {
            NewestTurn::Stopped
        } else {
            NewestTurn::Settled
        };
        let mut history = project(&entries, &projection.anchors, newest)?;
        let meets_timeline = self.journal.holds_any(&history.items).await;
        let mut items = history.take_items(meets_timeline, projection.holds_turns)?;
        // A compaction before rows the timeline holds was stored by a version
        // that left compactions out. Appended now, it would follow them.
        if let Some(held) = self.journal.newest_held_once(&items).await {
            let mut index = 0;
            items.retain(|item| {
                index += 1;
                index > held + 1 || !is_conversation_summary(item)
            });
        }
        projection.holds_turns |= items.iter().any(|item| item.turn_id.is_some());
        self.journal.append_once(items).await?;
        if newest != NewestTurn::Running
            && let Err(error) = self.settle_active_turn(projection, &history, newest).await
        {
            projection.entries = Some(entries);
            return Err(error);
        }
        let mut pending = BTreeMap::new();
        let mut requests = Vec::new();
        for request in state.pending_ui {
            let draft = pending_draft(&request, projection.active.as_ref())?;
            pending.insert(draft.request_id.to_string(), request);
            requests.push(draft);
        }
        self.service
            .reconcile_pending_snapshot(&AgentPendingSnapshotV1 {
                schema_version: 1,
                interaction_session_id: self.binding.interaction_session_id.clone(),
                runtime: self.binding.runtime.clone(),
                observed_through_sequence: self.journal.sequence().await,
                requests,
                observed_at_ms: now_ms()?,
            })
            .await
            .map_err(store_error)?;
        projection.pending = pending;
        retain_newest_turn(&mut entries)?;
        projection.entries = Some(entries);
        Ok(history)
    }

    /// Releases the active turn once Pi runs it no more. Pi records every
    /// failed run as an error, so a turn it accepted and settled without any
    /// end in `history` was stopped, or ended the way Pi meant it to: a tool
    /// can end its run.
    async fn settle_active_turn(
        &self,
        projection: &mut Projection,
        history: &ProjectedHistory,
        newest: NewestTurn,
    ) -> Result<(), Error> {
        let Some(active) = projection.active.clone() else {
            return Ok(());
        };
        if history.completed.contains(&active.client_message_id) {
            projection.active = None;
            return Ok(());
        }
        let status = self
            .client
            .rpc
            .request(
                "prompt_status",
                json!({"clientMessageId":active.client_message_id}),
            )
            .await
            .map_err(read_error)?;
        let end = match status.get("status").and_then(Value::as_str) {
            Some("rejected") => TurnBoundary::Failed(AgentTurnFailureReasonV1::ProviderError),
            Some("accepted") if newest == NewestTurn::Stopped => TurnBoundary::Canceled,
            Some("accepted") => TurnBoundary::Completed,
            _ => return Ok(()),
        };
        if !history.accepted.contains_key(&active.client_message_id) {
            self.forget_anchor(projection, &active).await?;
        }
        // The conversation itself ends a turn whose start Pi refused.
        if self.journal.runs_turn(&active.client_message_id).await? {
            self.journal
                .append_once(vec![lifecycle(&active, end, now_ms()?)?])
                .await?;
        }
        projection.active = None;
        Ok(())
    }

    async fn forget_anchor(
        &self,
        projection: &mut Projection,
        active: &TurnContext,
    ) -> Result<(), Error> {
        self.journal
            .append_once(vec![item(
                &format!("no-message:{}", active.client_message_id),
                Some(active),
                None,
                AgentTimelineItemBodyV1::ProviderEvidence {
                    namespace: "provider.pi".into(),
                    kind: "prompt_without_message".into(),
                    value: json!(active.client_message_id),
                },
                now_ms()?,
            )?])
            .await?;
        projection.anchors.remove(&active.client_message_id);
        Ok(())
    }

    /// What Pi is doing once `projection` has caught up with it: busy while
    /// a turn Dure started is unsettled or Pi's own state is busy, and a
    /// request for the person the run waits on names why. Its idle drain
    /// refuses on this and admission reads it, so the two agree (#2662).
    /// `None` when Pi doesn't answer.
    async fn activity_evidence(
        &self,
        projection: &mut Projection,
    ) -> Option<AgentActivityEvidence> {
        self.sync(projection).await.ok()?;
        let state = self.client.state().await.ok()?;
        Some(AgentActivityEvidence {
            working: projection.active.is_some() || state.busy(),
            attention_required: !state.pending_ui.is_empty(),
            ..AgentActivityEvidence::default()
        })
    }

    async fn sync_live(&self) -> Result<(), Error> {
        retry_read(
            || async { self.sync(&mut *self.projection.lock().await).await },
            |error| error.code == "read_timeout",
        )
        .await
        .map(|_| ())
    }

    async fn check_start(&self, message: &AgentClientMessageIdV1) -> Result<(), Error>
    where
        S: AgentSpawnJournalStore,
    {
        let status = retry_read(
            || async {
                let status = self
                    .client
                    .rpc
                    .request("prompt_status", json!({"clientMessageId":message}))
                    .await
                    .map_err(read_error)?;
                match status["status"].as_str() {
                    Some("pending") => Err(Error::new("prompt_pending", "")),
                    Some("accepted") => Ok(Some(status)),
                    Some("missing" | "rejected") => Ok(None),
                    _ => Err(protocol_error("invalid prompt status")),
                }
            },
            |error| matches!(error.code.as_str(), "read_timeout" | "prompt_pending"),
        )
        .await?;
        self.start_checks.resolved(message);
        if status.is_none() {
            let mut projection = self.projection.lock().await;
            if let Some(active) = projection
                .active
                .take_if(|turn| turn.client_message_id == *message)
            {
                self.forget_anchor(&mut projection, &active).await?;
            }
        }
        let accepted = status.is_some();
        self.service
            .settle_start(&self.binding, message, status)
            .await
            .map_err(store_error)?;
        if accepted {
            self.sync_live().await?;
        }
        Ok(())
    }

    fn spawn(self: &Arc<Self>, mut incoming: JsonRpcSocketIncoming) -> tokio::task::JoinHandle<()>
    where
        S: AgentSpawnJournalStore,
    {
        use futures_util::StreamExt;
        let mut starts = self.start_checks.listen();
        let bridge = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = bridge.client.rpc.ended() => {}
                _ = async {
                    while let Some(id) = starts.next().await {
                        if bridge.check_start(&id).await.is_err() { break; }
                    }
                } => {}
                _ = async {
                    while let Some(event) = incoming.recv().await {
                        if event.method == "pi/changed" && bridge.sync_live().await.is_err() {
                            break;
                        }
                    }
                } => {}
            }
            bridge.connected.store(false, Ordering::SeqCst);
        })
    }

    fn exact_binding(&self, binding: &AgentInteractionBindingV1) -> Result<(), Error> {
        if !self.connected.load(Ordering::SeqCst)
            || !self.client.rpc.is_connected()
            || !self.binding.same_runtime_authority(binding)
            || binding
                .provider_conversation_ref
                .as_deref()
                .is_some_and(|id| id != self.client.session.as_str())
        {
            return Err(protocol_error("Pi runtime binding is stale"));
        }
        Ok(())
    }
}

impl<S: AgentTimelineStore + 'static> ManagedProviderConnection for PiTimelineBridge<S> {
    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst) && self.client.rpc.is_connected()
    }
    fn begin_idle_drain(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + '_>> {
        Box::pin(async move {
            let mut projection = self.projection.lock().await;
            self.accepting.store(false, Ordering::SeqCst);
            self.activity_evidence(&mut projection)
                .await
                .is_some_and(|activity| !activity.working)
        })
    }
    fn activity(&self) -> ActivityFuture<'_> {
        Box::pin(async move {
            let mut projection = self.projection.lock().await;
            self.activity_evidence(&mut projection).await
        })
    }
    fn cancel_drain(&self) {
        self.accepting.store(true, Ordering::SeqCst);
    }
}

impl<S: AgentTimelineStore + 'static> AgentProviderCommands for PiTimelineBridge<S> {
    fn start_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(self.start_checks.track(intent, async move {
            let (mut projection, accepted) = retry_read(
                || async {
                    self.exact_binding(binding)?;
                    let mut projection = self.projection.lock().await;
                    if !self.accepting.load(Ordering::SeqCst) {
                        return Err(Error::new("runtime_draining", "Pi is switching runtimes"));
                    }
                    let history = self.sync(&mut projection).await?;
                    let accepted = history.accepted.get(&intent.client_message_id).cloned();
                    if accepted.is_none()
                        && (projection.active.as_ref().is_some_and(|turn| {
                            turn.client_message_id != intent.client_message_id
                        }) || self.client.state().await?.busy())
                    {
                        return Err(Error::new("turn_busy", "Pi already has an active turn"));
                    }
                    Ok((projection, accepted))
                },
                |error| error.code == "read_timeout",
            )
            .await?;
            if let Some(id) = accepted {
                return Ok(json!({"entryId":id}));
            }
            let leaf = projection
                .entries
                .as_ref()
                .and_then(|entries| entries.leaf_id.clone());
            let context = TurnContext {
                turn_id: intent.turn_id.clone(),
                client_message_id: intent.client_message_id.clone(),
            };
            let anchor = projection
                .anchors
                .entry(intent.client_message_id.clone())
                .or_insert_with(|| PromptAnchor {
                    context: context.clone(),
                    previous_leaf: leaf.clone(),
                    runtime: self.binding.runtime.clone(),
                })
                .clone();
            if anchor.runtime != self.binding.runtime {
                return Err(Error::new(
                    "pi_prompt_outcome_unknown",
                    "The previous Pi process did not persist this prompt; an automatic resend cannot be proven safe",
                ));
            }
            if anchor.context != context || anchor.previous_leaf != leaf {
                return Err(protocol_error(
                    "Pi prompt boundary changed before submission",
                ));
            }
            self.journal
                .append_once(vec![item(
                    &format!("prompt:{}", intent.client_message_id),
                    Some(&context),
                    None,
                    AgentTimelineItemBodyV1::ProviderEvidence {
                        namespace: "provider.pi".into(),
                        kind: "prompt_anchor".into(),
                        value: serde_json::to_value(&anchor).map_err(store_error)?,
                    },
                    now_ms()?,
                )?])
                .await?;
            projection.active = Some(context);
            // Pi can report progress or take a Stop before it acknowledges the prompt.
            drop(projection);
            self.client
                .rpc
                .request(
                    "prompt",
                    json!({"clientMessageId":intent.client_message_id,"message":intent.input}),
                )
                .await
                .map_err(command_error)
        }))
    }

    fn answer_pending<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentPendingAnswerIntentV1,
        request: &'a AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.exact_binding(binding)?;
            let mut projection = self.projection.lock().await;
            let provider = projection
                .pending
                .get(intent.request_id.as_str())
                .ok_or_else(|| protocol_error("Pi question is no longer pending"))?;
            if request.request.request_id != intent.request_id {
                return Err(protocol_error("Pi answer targets another question"));
            }
            let reply = pending_answer(provider, &intent.answer)?;
            let receipt = self
                .client
                .rpc
                .request("extension_ui_response", reply)
                .await
                .map_err(command_error)?;
            self.service
                .complete_pending_answer_success(
                    &intent.idempotency_key,
                    &intent.interaction_session_id,
                    receipt.clone(),
                )
                .await
                .map_err(store_error)?;
            projection.pending.remove(intent.request_id.as_str());
            Ok(receipt)
        })
    }

    fn interrupt_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        request: &'a AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.exact_binding(binding)?;
            if self.start_checks.waiting_for(request) {
                self.client.rpc.disconnect();
                return Err(Error::new("turn_not_ready", "Pi has no active Dure turn"));
            }
            let mut projection = self.projection.lock().await;
            let active = projection
                .active
                .as_ref()
                .ok_or_else(|| Error::new("turn_not_active", "Pi has no active Dure turn"))?;
            if active.turn_id != request.turn_id
                || active.client_message_id != request.client_message_id
            {
                return Err(Error::new(
                    "stale_turn",
                    "Pi active turn does not match the interrupt",
                ));
            }
            if !self
                .client
                .state()
                .await
                .inspect_err(|error| {
                    if error.code == "read_timeout" {
                        self.client.rpc.disconnect();
                    }
                })?
                .busy()
            {
                return Err(Error::new("turn_not_active", "Pi has completed this turn"));
            }
            let receipt = self
                .client
                .rpc
                .request("abort", json!({}))
                .await
                .inspect_err(|error| {
                    if error.code == "request_timeout" {
                        self.client.rpc.disconnect();
                    }
                })
                .map_err(command_error)?;
            projection.stopped = Some(request.client_message_id.clone());
            Ok(receipt)
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
