use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dure_app::*;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::agent_conversation::{
    AgentConversationService, AgentProviderCommandErrorV1 as CommandError,
    AgentProviderCommandFuture, AgentProviderCommands,
};
use crate::hmux_session_inspection::AgentActivityEvidence;
use crate::managed_provider_connection::{
    ActivityFuture, AttachLogin, AttachedProviderConnection, ManagedProviderConnection,
    StartChecks, retry_read,
};
use crate::opencode_session_client::{
    Error as SessionError, OpenCodeEvents, OpenCodeSessionClient, PendingKind, SessionId,
};
use crate::provider_turn_settings::ProviderTurnSettings;
use crate::structured_provider_runtime::{
    StructuredProviderRuntimeErrorKindV1, StructuredProviderRuntimeErrorV1,
};

use crate::provider_timeline_journal::{ProviderTimelineJournal, digest, now_ms};
use crate::provider_turn_boundary::TurnBoundary;

mod history;
mod projection;
use history::*;
use projection::*;

#[derive(Default)]
struct Projection {
    turns: Turns,
    pending: BTreeMap<String, (PendingKind, Value)>,
    /// When the oldest message of the history window the attach read was
    /// created.
    history_starts_at_ms: Option<i64>,
}

pub(crate) struct OpenCodeTimelineBridge<S> {
    binding: AgentInteractionBindingV1,
    session: SessionId,
    client: OpenCodeSessionClient,
    settings: ProviderTurnSettings,
    service: Arc<AgentConversationService<S>>,
    journal: ProviderTimelineJournal<S>,
    projection: Mutex<Projection>,
    start_checks: StartChecks,
    stop: tokio::sync::Notify,
    /// Where the session's older history is read from; see [`history_page`].
    places: std::sync::Mutex<HistoryPlaces>,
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
    async {
        let client = OpenCodeSessionClient::connect(endpoint, cwd)
            .await
            .map_err(provider_error)?
            .with_patience(login.patience());
        client.health().await.map_err(provider_error)?;
        let session = SessionId::for_binding(binding).map_err(provider_error)?;
        if binding.provider_conversation_ref.is_some() {
            client.session(&session).await.map_err(provider_error)?;
        } else {
            client.create(&session).await.map_err(provider_error)?;
        }
        // Subscribe before the authoritative snapshot so changes during hydration
        // are observed afterwards. Each notification reads provider-owned state.
        let events = client.events().await.map_err(provider_error)?;
        let journal = ProviderTimelineJournal::new(Arc::clone(&service), binding).await?;
        let bridge = Arc::new(OpenCodeTimelineBridge {
            binding: binding.clone(),
            session,
            client,
            settings: settings.clone(),
            service: Arc::clone(&service),
            journal,
            projection: Mutex::new(Projection::default()),
            start_checks: Default::default(),
            stop: Default::default(),
            places: std::sync::Mutex::default(),
            connected: AtomicBool::new(true),
            accepting: AtomicBool::new(true),
        });
        if binding.provider_conversation_ref.is_none() {
            bridge
                .journal
                .commit(vec![
                    AgentTimelineMutationV1::EstablishProviderConversation {
                        provider_conversation_ref: bridge.session.as_str().into(),
                        established_at_ms: now_ms()?,
                    },
                ])
                .await?;
        }
        bridge.hydrate().await?;
        let binding = service
            .binding(&binding.interaction_session_id)
            .await
            .map_err(store_error)?
            .ok_or_else(|| protocol_error("binding missing after attach"))?;
        Ok(AttachedProviderConnection {
            binding,
            connection: bridge.clone(),
            commands: bridge.clone(),
            handler: bridge.spawn(events),
        })
    }
    .await
    .map_err(|error: CommandError| {
        StructuredProviderRuntimeErrorV1::new(
            StructuredProviderRuntimeErrorKindV1::LaunchFailed,
            error.code,
        )
        .with_detail(Some(error.detail))
    })
}

impl Projection {
    /// Whether a changed message is older than the history window, so the
    /// timeline holds it already or leaves it out behind a boundary.
    /// Appending it would place it after newer rows.
    fn precedes_history(&self, message: &Value) -> bool {
        let created = message
            .pointer("/info/time/created")
            .and_then(Value::as_i64);
        matches!((created, self.history_starts_at_ms), (Some(created), Some(start)) if created < start)
    }
}

impl<S: AgentTimelineStore + 'static> OpenCodeTimelineBridge<S> {
    async fn hydrate(&self) -> Result<(), CommandError> {
        self.hydrate_within(HistoryWindowBounds::ATTACH).await
    }

    async fn hydrate_within(&self, bounds: HistoryWindowBounds) -> Result<(), CommandError> {
        let mut projection = self.projection.lock().await;
        let existing = self.journal.existing_rows().await?;
        for row in &existing.rows {
            if let Some(context) = TurnContext::of_row(&row.item) {
                if let Some(user) = started_message(&row.item) {
                    projection.turns.know(user.to_owned(), context.clone());
                }
                projection.turns.know(context.first_message(), context);
            }
        }
        if let Some(active) = existing.active_turn {
            let context = TurnContext {
                turn_id: active.turn_id,
                client_message_id: active.client_message_id,
            };
            let first = context.first_message();
            projection.turns.running = Some(RunningTurn {
                started_at_ms: message_created_at_ms(&self.client, &self.session, &first).await?,
                context,
            });
        }
        let window = history_window(
            &self.client,
            &self.session,
            &mut projection.turns,
            &HeldTimeline::of(&existing.rows),
            bounds,
            &self.places,
        )
        .await?;
        projection.history_starts_at_ms = window.starts_at_ms;
        self.journal.append_once(window.items).await?;
        self.journal.settle_history().await?;
        self.sync_pending(&mut projection).await?;
        self.journal.start_session().await?;
        // Catalog discovery cannot revoke an otherwise attached conversation.
        if let Ok(catalog) = self.client.catalog().await {
            if let Ok(item) = item(
                &format!(
                    "catalog:{}:{}",
                    self.binding.runtime.runtime_generation,
                    digest(&catalog.to_string())
                ),
                None,
                None,
                AgentTimelineItemBodyV1::ProviderEvidence {
                    namespace: "provider.opencode".into(),
                    kind: "provider_catalog".into(),
                    value: catalog,
                },
                self.binding.updated_at_ms,
            ) {
                let _ = self.journal.append_once(vec![item]).await;
            }
        }
        Ok(())
    }

    async fn project_message(
        &self,
        projection: &mut Projection,
        message: &Value,
    ) -> Result<(), CommandError> {
        if projection.precedes_history(message) {
            return Ok(());
        }
        let items = message_items(message, &mut projection.turns)?;
        self.journal.append_once(items).await
    }

    async fn sync_pending(&self, projection: &mut Projection) -> Result<(), CommandError> {
        let pending = self
            .client
            .pending(&self.session)
            .await
            .map_err(provider_error)?;
        let mut drafts = Vec::new();
        let mut routes = BTreeMap::new();
        for (kind, request) in pending {
            if crate::opencode_connection_driver::automatically_answers(
                &self.settings.permission_mode,
                kind,
                &request,
            ) {
                continue;
            }
            let draft = pending_draft(kind, &request)?;
            routes.insert(draft.request_id.to_string(), (kind, request));
            drafts.push(draft);
        }
        self.service
            .reconcile_pending_snapshot(&AgentPendingSnapshotV1 {
                schema_version: 1,
                interaction_session_id: self.binding.interaction_session_id.clone(),
                runtime: self.binding.runtime.clone(),
                observed_through_sequence: self.journal.sequence().await,
                requests: drafts,
                observed_at_ms: now_ms()?,
            })
            .await
            .map_err(store_error)?;
        projection.pending = routes;
        Ok(())
    }

    async fn check_start(&self, message: &AgentClientMessageIdV1) -> Result<(), CommandError>
    where
        S: AgentSpawnJournalStore,
    {
        let id = user_message_id(message);
        let taken = retry_read(
            || self.client.message(&self.session, &id),
            |error| *error == SessionError::Timeout,
        )
        .await
        .map_err(provider_error)?
        .is_some();
        self.start_checks.resolved(message);
        if !taken {
            self.projection
                .lock()
                .await
                .turns
                .running
                .take_if(|running| running.context.client_message_id == *message);
        }
        self.service
            .settle_start(
                &self.binding,
                message,
                taken.then(|| json!({"messageID":id})),
            )
            .await
            .map_err(store_error)?;
        if taken {
            // The last answer may already be in the session, with no further event.
            retry_read(
                || self.catch_up(message),
                |error| error.code == "read_timeout",
            )
            .await?;
        }
        Ok(())
    }

    async fn catch_up(&self, message: &AgentClientMessageIdV1) -> Result<(), CommandError> {
        let mut projection = self.projection.lock().await;
        if projection
            .turns
            .running
            .as_ref()
            .is_none_or(|turn| turn.context.client_message_id != *message)
        {
            return Ok(());
        }
        let existing = self.journal.existing_rows().await?;
        let window = history_window(
            &self.client,
            &self.session,
            &mut projection.turns,
            &HeldTimeline::of(&existing.rows),
            HistoryWindowBounds::ATTACH,
            &self.places,
        )
        .await?;
        self.journal.append_once(window.items).await
    }

    fn spawn(self: &Arc<Self>, mut events: OpenCodeEvents) -> tokio::task::JoinHandle<()>
    where
        S: AgentSpawnJournalStore,
    {
        use futures_util::StreamExt;
        let mut starts = self.start_checks.listen();
        let bridge = self.clone();
        tokio::spawn(async move {
            // Keep observing the stream closing during a repeated GET.
            let (send, mut incoming) = tokio::sync::mpsc::channel(1);
            tokio::select! {
                _ = bridge.stop.notified() => {}
                _ = async {
                    while let Ok(event) = events.next().await {
                        if send.send(event).await.is_err() { break; }
                    }
                } => {}
                _ = async {
                    while let Some(id) = starts.next().await {
                        if bridge.check_start(&id).await.is_err() { break; }
                    }
                } => {}
                _ = async {
                    while let Some(event) = incoming.recv().await {
                        if retry_read(|| bridge.handle_event(&event), |error| error.code == "read_timeout").await.is_err() {
                            break;
                        }
                    }
                } => {}
            }
            bridge.connected.store(false, Ordering::SeqCst);
        })
    }

    fn stop_error(&self, error: SessionError) -> CommandError {
        if error == SessionError::Timeout {
            self.stop.notify_one();
        }
        command_error(error)
    }

    async fn handle_event(&self, event: &Value) -> Result<(), CommandError> {
        let properties = event.get("properties").unwrap_or(&Value::Null);
        let session = properties
            .get("sessionID")
            .or_else(|| properties.pointer("/info/sessionID"))
            .or_else(|| properties.pointer("/part/sessionID"))
            .and_then(Value::as_str);
        if session != Some(self.session.as_str()) {
            return Ok(());
        }
        let mut projection = self.projection.lock().await;
        match event.get("type").and_then(Value::as_str) {
            Some("message.updated" | "message.part.updated") => {
                let id = properties
                    .pointer("/info/id")
                    .or_else(|| properties.pointer("/part/messageID"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| protocol_error("message event lacks identity"))?;
                if let Some(message) = self
                    .client
                    .message(&self.session, id)
                    .await
                    .map_err(provider_error)?
                {
                    self.project_message(&mut projection, &message).await?;
                }
            }
            Some(
                "permission.asked" | "permission.replied" | "question.asked" | "question.replied"
                | "question.rejected",
            ) => self.sync_pending(&mut projection).await?,
            Some("session.error") => {
                let end = error_boundary(&properties["error"]);
                // OpenCode compacts the conversation and goes on. Where it
                // cannot, a message of the turn records the error.
                if end != TurnBoundary::Failed(AgentTurnFailureReasonV1::ContextWindowExceeded)
                    && let Some(running) = projection.turns.running.take()
                {
                    let end = turn_end(&running.context, None, end, now_ms()?)?;
                    self.journal.append_once(vec![end]).await?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// What OpenCode is doing: busy while Dure runs a turn there or
    /// OpenCode reports the session busy, and a permission or question that
    /// turn waits on names why. A request left after its turn holds nothing
    /// back. Its idle drain refuses on this and admission reads it, so the
    /// two agree (#2662). `None` when OpenCode's status can't be read.
    async fn activity_evidence(&self, projection: &Projection) -> Option<AgentActivityEvidence> {
        let working =
            projection.turns.running.is_some() || self.client.is_busy(&self.session).await.ok()?;
        Some(AgentActivityEvidence {
            working,
            attention_required: working && !projection.pending.is_empty(),
            ..AgentActivityEvidence::default()
        })
    }

    fn exact_binding(&self, binding: &AgentInteractionBindingV1) -> Result<(), CommandError> {
        if !self.connected.load(Ordering::SeqCst)
            || !self.binding.same_runtime_authority(binding)
            || binding.provider_conversation_ref.as_deref() != Some(self.session.as_str())
        {
            return Err(protocol_error("runtime binding is stale"));
        }
        Ok(())
    }
}

impl<S: AgentTimelineStore + 'static> ManagedProviderConnection for OpenCodeTimelineBridge<S> {
    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }
    fn begin_idle_drain(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + '_>> {
        Box::pin(async move {
            let projection = self.projection.lock().await;
            self.accepting.store(false, Ordering::SeqCst);
            self.activity_evidence(&projection)
                .await
                .is_some_and(|activity| !activity.working)
        })
    }
    fn cancel_drain(&self) {
        self.accepting.store(true, Ordering::SeqCst);
    }
    fn activity(&self) -> ActivityFuture<'_> {
        Box::pin(async move {
            let projection = self.projection.lock().await;
            self.activity_evidence(&projection).await
        })
    }
}

impl<S: AgentTimelineStore + 'static> AgentProviderCommands for OpenCodeTimelineBridge<S> {
    fn start_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(self.start_checks.track(intent, async move {
            let id = user_message_id(&intent.client_message_id);
            let (mut projection, existing) = retry_read(
                || async {
                    self.exact_binding(binding)?;
                    let projection = self.projection.lock().await;
                    if !self.accepting.load(Ordering::SeqCst) {
                        return Err(CommandError::new(
                            "runtime_draining",
                            "OpenCode is switching runtimes",
                        ));
                    }
                    if projection.turns.running.is_some()
                        || self
                            .client
                            .is_busy(&self.session)
                            .await
                            .map_err(provider_error)?
                    {
                        return Err(CommandError::new(
                            "turn_busy",
                            "OpenCode already has an active turn",
                        ));
                    }
                    let existing = self
                        .client
                        .message(&self.session, &id)
                        .await
                        .map_err(provider_error)?
                        .is_some();
                    Ok((projection, existing))
                },
                |error| error.code == "read_timeout",
            )
            .await?;
            let context = TurnContext {
                turn_id: intent.turn_id.clone(),
                client_message_id: intent.client_message_id.clone(),
            };
            projection.turns.know(id.clone(), context.clone());
            if existing {
                return Ok(json!({"messageID": id}));
            }
            // Events and Stop can arrive before the HTTP response.
            projection.turns.running = Some(RunningTurn {
                context: context.clone(),
                started_at_ms: Some(now_ms()?),
            });
            drop(projection);
            if let Err(error) = self
                .client
                .prompt(
                    &self.session,
                    &id,
                    &intent.input,
                    self.settings.model.as_ref(),
                    self.settings.effort.as_ref(),
                )
                .await
            {
                if error != SessionError::Timeout {
                    self.projection
                        .lock()
                        .await
                        .turns
                        .running
                        .take_if(|running| running.context == context);
                }
                return Err(command_error(error));
            }
            Ok(json!({"messageID": id}))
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
            let (kind, provider) = projection
                .pending
                .get(intent.request_id.as_str())
                .cloned()
                .ok_or_else(|| protocol_error("pending request is no longer live"))?;
            if request.request.request_id != intent.request_id {
                return Err(protocol_error("pending request identity changed"));
            }
            let answer = pending_answer(kind, &provider, &intent.answer)?;
            self.client
                .reply(kind, field(&provider, "id")?, answer.clone())
                .await
                .map_err(command_error)?;
            self.service
                .complete_pending_answer_success(
                    &intent.idempotency_key,
                    &intent.interaction_session_id,
                    answer.clone(),
                )
                .await
                .map_err(store_error)?;
            projection.pending.remove(intent.request_id.as_str());
            Ok(answer)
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
                self.stop.notify_one();
                return Err(CommandError::new(
                    "turn_not_ready",
                    "OpenCode has no active Dure turn",
                ));
            }
            let projection = self.projection.lock().await;
            let active = projection
                .turns
                .running
                .as_ref()
                .map(|running| &running.context)
                .ok_or_else(|| {
                    CommandError::new("turn_not_active", "OpenCode has no active Dure turn")
                })?;
            if active.turn_id != request.turn_id
                || active.client_message_id != request.client_message_id
            {
                return Err(CommandError::new(
                    "stale_turn",
                    "OpenCode active turn does not match the interrupt",
                ));
            }
            if !self
                .client
                .is_busy(&self.session)
                .await
                .map_err(|error| self.stop_error(error))?
            {
                return Err(CommandError::new(
                    "turn_not_active",
                    "OpenCode has completed this turn",
                ));
            }
            self.client
                .abort(&self.session)
                .await
                .map_err(|error| self.stop_error(error))?;
            Ok(json!({"interrupted": true}))
        })
    }

    fn read_history<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        before: u64,
        after: u64,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            let place = |value: u64| {
                i64::try_from(value).map_err(|_| protocol_error("history place is out of range"))
            };
            let page = retry_read(
                || async {
                    self.exact_binding(binding)?;
                    history_page(
                        &self.client,
                        self.binding.provider_id.as_str(),
                        &self.session,
                        &self.places,
                        place(before)?,
                        place(after)?,
                    )
                    .await
                },
                |error| error.code == "read_timeout",
            )
            .await?;
            serde_json::to_value(page).map_err(|error| protocol_error(&error.to_string()))
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;

fn user_message_id(client: &AgentClientMessageIdV1) -> String {
    format!("msg_dure_{}", digest(client.as_str()))
}
fn protocol_error(detail: &str) -> CommandError {
    CommandError::new("opencode_protocol_invalid", detail)
}
fn provider_error(error: SessionError) -> CommandError {
    if error == SessionError::Timeout {
        return CommandError::new("read_timeout", "request timed out");
    }
    CommandError::new("opencode_session_unavailable", format!("{error:?}"))
}
fn command_error(error: SessionError) -> CommandError {
    if error == SessionError::Timeout {
        return CommandError::new("request_timeout", "request timed out");
    }
    provider_error(error)
}
fn store_error(error: impl std::fmt::Display) -> CommandError {
    CommandError::new("opencode_timeline_store", error.to_string())
}
