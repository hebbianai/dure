use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use dure_app::*;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::activity::AgentActivityEvidence;
use crate::agent_conversation::{
    AgentConversationService, AgentProviderCommandErrorV1 as Error, AgentProviderCommandFuture,
    AgentProviderCommands,
};
use crate::json_rpc_socket_client::JsonRpcSocketIncoming;
use crate::managed_provider_connection::{
    ActivityFuture, AttachLogin, AttachedProviderConnection, ManagedProviderConnection,
};
use crate::pi_session_client::{Entries, HistoryWindowBounds, PiSessionClient};
use crate::provider_timeline_journal::{
    LostStarts, ProviderTimelineJournal, accept_input, evidence_value, now_ms, protocol_error,
    store_error,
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
    /// The prompts Pi has not answered, or whose answer was lost. Pi reports
    /// no acceptance: it has the message once its session holds it.
    unanswered: BTreeSet<AgentClientMessageIdV1>,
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
    replies: crate::agent_conversation::TurnReplies,
    established: AtomicBool,
    compaction: crate::agent_conversation::CompactionClock,
    quiet_since: AtomicU64,
    idle: AtomicBool,
    connected: AtomicBool,
    accepting: AtomicBool,
}

pub async fn attach<S: AgentTimelineStore + 'static>(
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

async fn attach_inner<S: AgentTimelineStore + 'static>(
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
        unanswered: LostStarts::new(&existing.rows)
            .unanswered(&existing.rows, existing.active_turn.as_ref()),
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
        replies: Default::default(),
        established: AtomicBool::new(binding.provider_conversation_ref.is_some()),
        compaction: Default::default(),
        quiet_since: AtomicU64::default(),
        idle: AtomicBool::new(false),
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
        let mut taken = projection
            .unanswered
            .iter()
            .filter(|id| history.accepted.contains_key(*id))
            .cloned()
            .collect::<Vec<_>>();
        // The newest turn of a lost start is this bridge's to end, as one it
        // started itself.
        if projection.active.is_none()
            && let Some(id) = history.open_turn().filter(|id| taken.contains(id))
        {
            projection.active = projection
                .anchors
                .get(id)
                .map(|anchor| anchor.context.clone());
        }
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
        if newest != NewestTurn::Running {
            taken.extend(
                self.settle_active_turn(projection, &history, newest)
                    .await?,
            );
        }
        self.idle.store(
            !state.busy() && projection.active.is_none(),
            Ordering::Release,
        );
        for id in taken {
            if projection.unanswered.remove(&id) {
                self.journal.commit(vec![accept_input(id)?]).await?;
            }
        }
        let foreground = state.pending_ui.is_empty()
            && projection
                .active
                .as_ref()
                .is_some_and(|turn| projection.stopped.as_ref() != Some(&turn.client_message_id));
        let quiet = state
            .quiet_since_ms
            .filter(|_| foreground && state.is_streaming && !state.is_compacting);
        self.report_activity(foreground && state.is_compacting, quiet)
            .await;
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
    /// can end its run. Returns the message Pi says it took.
    async fn settle_active_turn(
        &self,
        projection: &mut Projection,
        history: &ProjectedHistory,
        newest: NewestTurn,
    ) -> Result<Option<AgentClientMessageIdV1>, Error> {
        let Some(active) = projection.active.clone() else {
            return Ok(None);
        };
        if history.completed.contains(&active.client_message_id) {
            projection.active = None;
            return Ok(None);
        }
        if self.replies.starting() {
            return Ok(None);
        }
        let ran_elsewhere = projection
            .anchors
            .get(&active.client_message_id)
            .is_some_and(|anchor| anchor.runtime != self.binding.runtime);
        let (end, took) = if ran_elsewhere {
            // The Pi that took this prompt is gone and recorded no end.
            let cut = AgentTurnFailureReasonV1::RuntimeReplaced;
            (TurnBoundary::Failed(cut), true)
        } else {
            let status = self
                .client
                .rpc
                .request(
                    "prompt_status",
                    json!({"clientMessageId":active.client_message_id}),
                )
                .await
                .map_err(crate::pi_session_client::read_error)?;
            match status.get("status").and_then(Value::as_str) {
                // A backend can stop after claiming a queued start, before
                // sending it. An idle driver with no such prompt holds no
                // active turn. Registration settles the durable claim.
                Some("missing") => {
                    projection.active = None;
                    return Ok(None);
                }
                Some("rejected") => (
                    TurnBoundary::Failed(AgentTurnFailureReasonV1::ProviderError),
                    false,
                ),
                Some("accepted") if newest == NewestTurn::Stopped => (TurnBoundary::Canceled, true),
                Some("accepted") => (TurnBoundary::Completed, true),
                _ => return Ok(None),
            }
        };
        if !history.accepted.contains_key(&active.client_message_id) {
            self.without_message(projection, &active).await?;
        }
        // The conversation itself ends a turn whose start Pi refused.
        if self.journal.runs_turn(&active.client_message_id).await? {
            self.journal
                .append_once(vec![lifecycle(&active, end, now_ms()?)?])
                .await?;
        }
        projection.active = None;
        Ok(took.then_some(active.client_message_id))
    }

    async fn without_message(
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

    async fn report_activity(&self, compacting: bool, quiet: Option<u64>) {
        let since = quiet.unwrap_or_default();
        let previous = self.quiet_since.swap(since, Ordering::Relaxed);
        if self.compaction.observe(compacting) || previous != since {
            let _ = self.service.invalidate_runtime(&self.binding).await;
        }
    }

    fn spawn(self: &Arc<Self>, mut incoming: JsonRpcSocketIncoming) -> tokio::task::JoinHandle<()> {
        self.replies.attach(self.clone());
        let bridge = self.clone();
        tokio::spawn(async move {
            let rpc = &bridge.client.rpc;
            'events: loop {
                tokio::select! {
                    event = incoming.recv() => match event {
                        None => break,
                        Some(event) if event.method != "pi/changed" => continue,
                        _ => (),
                    },
                    () = bridge.replies.refresh.notified() => (),
                }
                // A change may be the last one. Retry its reads even if no
                // more events come, releasing the projection between tries.
                let mut pause = Duration::from_secs(1);
                loop {
                    let result = bridge.sync(&mut *bridge.projection.lock().await).await;
                    let Err(error) = result else { break };
                    if !rpc.retry_read(&error.code, &mut pause).await {
                        break 'events;
                    }
                }
            }
            rpc.disconnect();
            bridge.connected.store(false, Ordering::SeqCst);
            bridge.report_activity(false, None).await;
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

impl<S: AgentTimelineStore + 'static> PiTimelineBridge<S> {
    async fn before_prompt(
        &self,
        projection: &mut Projection,
        id: Option<&AgentClientMessageIdV1>,
    ) -> Result<Option<String>, Error> {
        let read = async {
            let history = self.sync(projection).await?;
            if let Some(entry) = id.and_then(|id| history.accepted.get(id)) {
                return Ok(Some(entry.clone()));
            }
            if self.client.state().await?.busy() {
                return Err(Error::new("turn_busy", "Pi already has an active turn"));
            }
            Ok(None)
        };
        read.await.inspect_err(|e| {
            if e.code == "request_timeout" {
                self.client.rpc.disconnect();
            }
        })
    }

    fn prompt<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
        queued: bool,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.exact_binding(binding)?;
            let mut projection = self.projection.lock().await;
            if !self.accepting.load(Ordering::SeqCst) {
                return Err(Error::new("runtime_draining", "Pi is switching runtimes"));
            }
            if !queued
                && let Some(id) = self
                    .before_prompt(&mut projection, Some(&intent.client_message_id))
                    .await?
            {
                return Ok(json!({"entryId":id}));
            }
            let leaf = projection
                .entries
                .as_ref()
                .and_then(|entries| entries.leaf_id.clone());
            if projection
                .active
                .as_ref()
                .is_some_and(|turn| turn.client_message_id != intent.client_message_id)
            {
                return Err(Error::new("turn_busy", "Pi already has an active turn"));
            }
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
            projection.active = Some(context.clone());
            projection
                .unanswered
                .insert(context.client_message_id.clone());
            drop(projection);
            let result = self
                .client
                .rpc
                .request_once(
                    "prompt",
                    json!({"clientMessageId":intent.client_message_id,"message":intent.input}),
                )
                .await;
            // A lost answer ends this connection: its successor reads the
            // prompt from the timeline.
            if result.is_ok() {
                self.projection
                    .lock()
                    .await
                    .unanswered
                    .remove(&context.client_message_id);
            }
            if let Err(lost) = &result
                && !lost.unanswered
            {
                let mut projection = self.projection.lock().await;
                projection.unanswered.remove(&context.client_message_id);
                if projection.active.as_ref() == Some(&context) {
                    self.without_message(&mut projection, &context).await?;
                    projection.active = None;
                }
            }
            result.map_err(|lost| {
                if lost.unanswered {
                    Error::new(AGENT_INPUT_UNCONFIRMED_ERROR_CODE, lost.error.detail)
                } else {
                    store_error(lost.error)
                }
            })
        })
    }
}

impl<S: AgentTimelineStore + 'static> AgentProviderCommands for PiTimelineBridge<S> {
    fn attached_idle(&self) -> bool {
        self.idle.load(Ordering::Acquire)
    }

    fn connection_open(&self) -> bool {
        self.is_connected()
    }

    fn compacting_since_ms(&self) -> Option<u64> {
        self.connected
            .load(Ordering::SeqCst)
            .then(|| self.compaction.since())
            .flatten()
    }

    fn quiet_since_ms(&self) -> Option<u64> {
        let since = self.quiet_since.load(Ordering::Relaxed);
        (since != 0 && self.is_connected()).then_some(since)
    }

    fn turn_replies(&self) -> Option<(&crate::agent_conversation::TurnReplies, Duration)> {
        Some((&self.replies, self.client.rpc.request_timeout()))
    }

    fn queue_ready<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> futures_util::future::BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async move {
            self.exact_binding(binding)?;
            let mut projection = self.projection.lock().await;
            if self.replies.starting()
                || projection.active.is_some()
                || !self.accepting.load(Ordering::SeqCst)
            {
                return Ok(false);
            }
            self.before_prompt(&mut projection, None).await?;
            Ok(projection.active.is_none())
        })
    }

    fn start_queued<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        self.prompt(binding, intent, true)
    }

    fn start_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        self.prompt(binding, intent, false)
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
                .map_err(|error| {
                    if error.code == "request_timeout" {
                        self.replies.refresh.notify_one();
                        Error::new("answer_unconfirmed", error.to_string())
                    } else {
                        store_error(error)
                    }
                })?;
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
            let rpc = &self.client.rpc;
            if !self.replies.ready(request).await {
                rpc.disconnect();
                return Err(Error::new("request_timeout", "request timed out"));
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
            let state = self.client.state().await.inspect_err(|error| {
                if error.code == "request_timeout" {
                    rpc.disconnect();
                }
            })?;
            if !state.busy() {
                return Err(Error::new("turn_not_active", "Pi has completed this turn"));
            }
            let receipt = rpc
                .request_with_timeout("abort", json!({}), rpc.request_timeout())
                .await
                .map_err(store_error)?;
            self.report_activity(false, None).await;
            projection.stopped = Some(request.client_message_id.clone());
            Ok(receipt.result)
        })
    }
}

#[cfg(test)]
mod tests;
