use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use dure_app::{
    AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentClientMessageIdV1, AgentCompactionTriggerV1,
    AgentConversationSummaryV1, AgentInteractionBindingV1, AgentInteractionRequestIdV1,
    AgentInterruptTurnRequestV1, AgentPendingAnswerIntentV1, AgentPendingRequestDraftV1,
    AgentPendingRequestKindV1, AgentPendingRequestV1, AgentPendingSnapshotV1,
    AgentProviderEventCommitV1, AgentProviderEventIdentityV1, AgentProviderMessageIdV1,
    AgentSkippedHooksV1, AgentStartTurnIntentV1, AgentTimelineItemBodyV1, AgentTimelineItemDraftV1,
    AgentTimelineLifecycleStateV1, AgentTimelineLiveTextV1, AgentTimelineMessageRoleV1,
    AgentTimelineMutationV1, AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1,
    AgentTimelineReadV1, AgentTimelineRowV1, AgentTimelineStore, AgentTimelineTextFragmentV1,
    AgentTimelineTextKindV1, AgentTimelineToolStateV1, AgentTurnFailureReasonV1, AgentTurnIdV1,
    MAX_AGENT_TIMELINE_EVENT_MUTATIONS_V1, MAX_AGENT_TIMELINE_PAGE_ITEMS_V1,
};
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex, oneshot, watch};
use tokio::time::{Duration, timeout};

use crate::agent_conversation::{
    AgentConversationService, AgentProviderCommandErrorV1, AgentProviderCommandFuture,
    AgentProviderCommands,
};
use crate::codex_app_server_protocol::{provider_catalog_from_model_list, skipped_hooks};
use crate::hmux_session_inspection::AgentActivityEvidence;
use crate::json_rpc_socket_client::{
    ConnectionEnd, HandedOverIncoming, JsonRpcSocketClient, JsonRpcSocketClientError,
    JsonRpcSocketIncomingV1,
};
use crate::provider_timeline_journal::{LostStarts, accept_input, session_start};
use crate::provider_turn_settings::ProviderTurnSettings;

mod commands;
/// The files an edit changes, as the card that asks for it names them
/// (#2569). Codex's question carries neither a path nor a reason; the edit it
/// is about, which Codex reports just before it, has the paths.
mod edited_files;
mod events;
mod history;
/// A Codex approval as the common pending request: what it asks, and whether
/// that says everything.
mod pending;
mod projection;
mod turn_failure;
mod turn_settings;

use turn_failure::codex_error_reason;
/// Why a Codex turn failed, by the app-server's own error enum, and whether
/// that passes; the native terminal driver reads both too.
pub(crate) use turn_failure::{passing_failure_cause, turn_failure_reason};

use edited_files::*;
use pending::*;
use projection::*;
pub(crate) use turn_settings::CodexThreadSettings;

const PENDING_RESOLUTION_TIMEOUT: Duration = Duration::from_secs(4);
/// Codex lists its hooks from its own files. 0.142.5 first asks the account's
/// server for the settings of a workspace, for up to 10 s.
const HOOKS_LIST_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a launch waits for the models Codex offers.
const MODEL_LIST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone)]
struct ActiveTurn {
    turn_id: AgentTurnIdV1,
    client_message_id: AgentClientMessageIdV1,
    provider_turn_id: Option<String>,
    /// When the limit the App Server reported full during this turn resets,
    /// kept for the turn's failure (`full_limit_reset_ms`).
    limit_resets_at_ms: Option<i64>,
}

struct PendingAnswerFlight {
    delivered: watch::Receiver<bool>,
    confirmed: oneshot::Sender<()>,
    idempotency_key: String,
    provider_receipt: Value,
}

struct PendingRoute {
    request_id: AgentInteractionRequestIdV1,
    answer: Option<PendingAnswerFlight>,
}

pub(crate) struct CodexTimelineBridge<S> {
    binding: AgentInteractionBindingV1,
    client: JsonRpcSocketClient,
    thread_id: String,
    /// The folder the thread works in.
    workspace: PathBuf,
    /// The provider home whose rollout of the thread the backend pages older
    /// history from (`agent_conversation_history`), where a history window
    /// places its start.
    provider_home: Option<PathBuf>,
    /// What the next turn starts with: a pick of its model and effort
    /// changes it in place (#2718).
    settings: std::sync::Mutex<ProviderTurnSettings>,
    /// What Codex last said its thread runs at, recorded as timeline
    /// evidence when it changes.
    thread_settings: std::sync::Mutex<Option<CodexThreadSettings>>,
    /// What the newest `turn/start` sent, until its turn starts.
    started_settings: std::sync::Mutex<Option<ProviderTurnSettings>>,
    service: Arc<AgentConversationService<S>>,
    sequence: Mutex<i64>,
    connection_generation: String,
    active_turn: Mutex<Option<ActiveTurn>>,
    replies: crate::agent_conversation::TurnReplies,
    /// A confirmed Stop ends unanswered steers for that provider turn only.
    interrupted: tokio::sync::watch::Sender<Option<String>>,
    conversation_established: Mutex<bool>,
    compaction: crate::agent_conversation::CompactionClock,
    connected: AtomicBool,
    accepting_turns: AtomicBool,
    pending_routes: Mutex<BTreeMap<String, PendingRoute>>,
    timeline_projection: Mutex<CodexTimelineProjection>,
    replay_cover: Mutex<ReplayCover>,
    /// The sequence through which the incoming messages are handled.
    handled_through: AtomicU64,
    /// Whether the connection ended because this backend let go of it.
    detached: AtomicBool,
    /// Set once the connection's handler has ended.
    finished: tokio::sync::watch::Sender<bool>,
}

impl<S> CodexTimelineBridge<S>
where
    S: AgentTimelineStore + 'static,
{
    pub(crate) async fn new(
        binding: AgentInteractionBindingV1,
        client: JsonRpcSocketClient,
        thread_id: String,
        workspace: PathBuf,
        provider_home: Option<PathBuf>,
        settings: ProviderTurnSettings,
        service: Arc<AgentConversationService<S>>,
    ) -> Result<Self, AgentProviderCommandErrorV1> {
        let sequence = service
            .provider_cursor(&binding.interaction_session_id, &binding.runtime)
            .await
            .map_err(conversation_error)?
            .committed_through_sequence;
        let conversation_established = binding.provider_conversation_ref.is_some();
        let bridge = Self {
            binding,
            client,
            thread_id,
            workspace,
            provider_home,
            settings: std::sync::Mutex::new(settings),
            thread_settings: std::sync::Mutex::new(None),
            started_settings: std::sync::Mutex::new(None),
            service,
            sequence: Mutex::new(sequence),
            connection_generation: connection_generation()?,
            active_turn: Mutex::new(None),
            replies: Default::default(),
            interrupted: Default::default(),
            conversation_established: Mutex::new(conversation_established),
            compaction: Default::default(),
            connected: AtomicBool::new(true),
            accepting_turns: AtomicBool::new(true),
            pending_routes: Mutex::new(BTreeMap::new()),
            timeline_projection: Mutex::new(CodexTimelineProjection::default()),
            replay_cover: Mutex::new(ReplayCover::default()),
            handled_through: AtomicU64::new(0),
            detached: AtomicBool::new(false),
            finished: tokio::sync::watch::Sender::new(false),
        };
        bridge.reconcile_empty_pending_snapshot().await?;
        Ok(bridge)
    }

    /// Handles what arrived while the attach waited, in order, then the
    /// rest as it arrives. What arrived before the history snapshot's reply
    /// is handled without the deltas the replay already holds (#2467).
    pub(crate) fn spawn(
        self: &Arc<Self>,
        handed: HandedOverIncoming,
    ) -> tokio::task::JoinHandle<()> {
        self.replies.attach(self.clone());
        let bridge = Arc::clone(self);
        let HandedOverIncoming {
            early,
            mut incoming,
        } = handed;
        tokio::spawn(async move {
            let mut queued = std::collections::VecDeque::from(early);
            // Every message up to the snapshot's reply arrived before it, so
            // they are all here, early or in the channel, numbered from 1.
            let incoming_before = bridge.replay_cover.lock().await.incoming_before();
            let mut arrived = Vec::new();
            while arrived
                .last()
                .map_or(0, |event: &JsonRpcSocketIncomingV1| event.sequence)
                < incoming_before
            {
                match next_event(&mut queued, &mut incoming).await {
                    Some(event) => arrived.push(event),
                    None => break,
                }
            }
            let arrived = bridge.replay_cover.lock().await.without_repeats(arrived);
            let mut queued = arrived.into_iter().chain(queued).collect();
            loop {
                let Some(event) = next_event(&mut queued, &mut incoming).await else {
                    bridge
                        .handled_through
                        .store(bridge.client.delivered(), Ordering::SeqCst);
                    break;
                };
                let sequence = event.sequence;
                if bridge.handle_incoming(event).await.is_err() {
                    break;
                }
                bridge.handled_through.store(sequence, Ordering::SeqCst);
            }
            bridge.accepting_turns.store(false, Ordering::SeqCst);
            bridge.connected.store(false, Ordering::SeqCst);
            bridge.client.disconnect();
            // A connection this backend let go of leaves the provider's
            // requests standing for the next backend, as one that ends with
            // the backend's process does.
            if bridge.client.ended().await == ConnectionEnd::Detached {
                bridge.detached.store(true, Ordering::SeqCst);
            } else {
                let _ = bridge.reconcile_empty_pending_snapshot().await;
            }
            bridge.pending_routes.lock().await.clear();
            bridge.finished.send_replace(true);
        })
    }

    /// Lets go of the app-server as a backend that goes away (#2467): no
    /// turn starts from here, the connection closes as the connection
    /// driver expects of a client that leaves, and the provider runs on for
    /// the next backend. Resolves once what the app-server sent before it
    /// let go is handled.
    pub(crate) async fn detach(&self) {
        self.accepting_turns.store(false, Ordering::SeqCst);
        self.client.detach();
        let mut finished = self.finished.subscribe();
        let _ = finished.wait_for(|finished| *finished).await;
        // `record_skipped_hooks` writes beside the handler.
        drop(self.sequence.lock().await);
    }

    /// Whether the connection ended because this backend let go of it.
    pub(crate) fn detached(&self) -> bool {
        self.detached.load(Ordering::SeqCst)
    }

    /// How many incoming messages arrived and aren't handled.
    pub(crate) fn unhandled(&self) -> u64 {
        self.client
            .delivered()
            .saturating_sub(self.handled_through.load(Ordering::SeqCst))
    }

    pub(crate) fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst) && self.client.is_connected()
    }

    async fn reconcile_empty_pending_snapshot(&self) -> Result<(), AgentProviderCommandErrorV1> {
        let observed_through_sequence = *self.sequence.lock().await;
        self.service
            .reconcile_pending_snapshot(&AgentPendingSnapshotV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: self.binding.interaction_session_id.clone(),
                runtime: self.binding.runtime.clone(),
                observed_through_sequence,
                requests: Vec::new(),
                observed_at_ms: now_ms()?,
            })
            .await
            .map_err(conversation_error)?;
        Ok(())
    }

    pub(crate) async fn begin_idle_drain(&self) -> bool {
        self.accepting_turns.store(false, Ordering::SeqCst);
        !self.activity().await.working
    }

    /// The turn [`Self::begin_idle_drain`] waits for, and whether it waits on
    /// a request the app-server sent (an approval or a question). Only a
    /// running turn makes it busy: a request names why. The drain refuses on
    /// this and admission reads it, so the two agree (#2662).
    pub(crate) async fn activity(&self) -> AgentActivityEvidence {
        let working = self.active_turn.lock().await.is_some();
        let waiting = !self.pending_routes.lock().await.is_empty();
        AgentActivityEvidence {
            working,
            attention_required: working && waiting,
            ..AgentActivityEvidence::default()
        }
    }

    pub(crate) fn cancel_drain(&self) {
        self.accepting_turns.store(true, Ordering::SeqCst);
    }

    /// Resumes tracking the thread's newest turn while it still runs.
    pub(crate) async fn hydrate_active_turn(
        &self,
        newest_turn: Option<&Value>,
    ) -> Result<(), AgentProviderCommandErrorV1> {
        let Some(turn) = newest_turn
            .filter(|turn| turn.get("status").and_then(Value::as_str) == Some("inProgress"))
        else {
            return Ok(());
        };
        let provider_turn_id = field_string(turn, "id")?.to_owned();
        let projection = self.timeline_projection.lock().await;
        let (client_message_id, turn_id) = projection.history_turn_identity(turn)?;
        drop(projection);
        *self.active_turn.lock().await = Some(ActiveTurn {
            turn_id,
            client_message_id,
            provider_turn_id: Some(provider_turn_id),
            limit_resets_at_ms: None,
        });
        Ok(())
    }

    /// Records that Codex is up for this runtime ([`session_start`]) with
    /// the model and effort its thread runs at, as its `thread/start` or
    /// `thread/resume` answered, then the models it offers.
    pub(crate) async fn record_session_ready(
        &self,
        thread_settings: Option<CodexThreadSettings>,
    ) -> Result<(), AgentProviderCommandErrorV1> {
        let mut ready = vec![session_start(&self.binding.runtime)?];
        ready.extend(self.thread_settings_mutation(thread_settings, now_ms()?)?);
        self.commit(
            "thread/ready",
            &json!({ "threadId": self.thread_id }),
            ready,
        )
        .await?;

        let provider_catalog = self
            .client
            .request_if_answered(
                "model/list",
                json!({ "includeHidden": false, "limit": 100 }),
                MODEL_LIST_TIMEOUT,
            )
            .await
            .and_then(|response| provider_catalog_from_model_list(&response));
        let Some(catalog) = provider_catalog else {
            return Ok(());
        };
        let Ok(item) = provider_catalog_draft(&self.binding, &catalog) else {
            return Ok(());
        };
        // Picker discovery is optional evidence. Provider/version gaps or a
        // rejected observation never revoke an otherwise ready conversation.
        let _ = self
            .commit(
                "model/list",
                &catalog,
                vec![AgentTimelineMutationV1::Append { item }],
            )
            .await;
        Ok(())
    }

    /// Records which hooks Codex skips in this conversation because nobody has
    /// approved them, when that changed. Codex says nothing about them itself
    /// (observed on 0.142.5 and 0.179.0). One that can't list its hooks, knows
    /// no approval or doesn't answer leaves the timeline as it is.
    ///
    /// Codex decides it as the conversation starts and lists what its settings
    /// say by now, so only a Codex that just started answers for this
    /// conversation. Nothing waits for that: the answer may come during the
    /// first turn.
    pub(crate) async fn record_skipped_hooks(&self) {
        let Some(hooks) = self
            .client
            .request_if_answered(
                "hooks/list",
                json!({ "cwds": [self.workspace] }),
                HOOKS_LIST_TIMEOUT,
            )
            .await
            .and_then(|response| skipped_hooks(&response))
        else {
            return;
        };
        let Ok(observed_at_ms) = now_ms() else {
            return;
        };
        let source = json!({ "hooks": hooks, "observedAtMs": observed_at_ms });
        let item = self.item(
            "hooks-skipped",
            hooks.into_body("provider.codex"),
            None,
            None,
            None,
            observed_at_ms,
        );
        let Ok(item) = item else {
            return;
        };
        let unsaid = json!(AgentSkippedHooksV1::default());
        let mut sequence = self.sequence.lock().await;
        // Once this backend let go of Codex, the next one writes the timeline.
        if !self.is_connected() {
            return;
        }
        let _ = self
            .commit_after(
                &mut sequence,
                "hooks/list",
                &source,
                vec![AgentTimelineMutationV1::RecordChange { item, unsaid }],
            )
            .await;
    }

    pub(crate) async fn establish_thread(
        &self,
        established_at_ms: i64,
    ) -> Result<(), AgentProviderCommandErrorV1> {
        let mut conversation_established = self.conversation_established.lock().await;
        if *conversation_established {
            return Ok(());
        }
        self.commit(
            "thread/established",
            &json!({ "threadId": self.thread_id }),
            vec![AgentTimelineMutationV1::EstablishProviderConversation {
                provider_conversation_ref: self.thread_id.clone(),
                established_at_ms,
            }],
        )
        .await?;
        *conversation_established = true;
        Ok(())
    }

    async fn commit(
        &self,
        method: &str,
        source: &Value,
        mutations: Vec<AgentTimelineMutationV1>,
    ) -> Result<(), AgentProviderCommandErrorV1> {
        let mut sequence = self.sequence.lock().await;
        self.commit_after(&mut sequence, method, source, mutations)
            .await
    }

    async fn commit_after(
        &self,
        sequence: &mut i64,
        method: &str,
        source: &Value,
        mutations: Vec<AgentTimelineMutationV1>,
    ) -> Result<(), AgentProviderCommandErrorV1> {
        let next_sequence = sequence.checked_add(1).ok_or_else(|| {
            AgentProviderCommandErrorV1::new("codex_timeline_store", "provider sequence overflow")
        })?;
        let event = AgentProviderEventCommitV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: self.binding.interaction_session_id.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: self.binding.runtime.clone(),
                sequence: next_sequence,
            },
            source_fingerprint: source_fingerprint(method, source),
            mutations,
            recorded_at_ms: now_ms()?,
        };
        self.service
            .commit_provider_event(&event)
            .await
            .map_err(conversation_error)?;
        *sequence = next_sequence;
        Ok(())
    }

    fn item(
        &self,
        key: &str,
        body: AgentTimelineItemBodyV1,
        turn_id: Option<AgentTurnIdV1>,
        client_message_id: Option<AgentClientMessageIdV1>,
        provider_message_id: Option<AgentProviderMessageIdV1>,
        created_at_ms: i64,
    ) -> Result<AgentTimelineItemDraftV1, AgentProviderCommandErrorV1> {
        self.item_for_turn(
            key,
            &format!("live:{created_at_ms}"),
            body,
            TimelineItemContext {
                turn_id,
                client_message_id,
                provider_message_id,
                created_at_ms,
            },
        )
    }

    fn item_for_turn(
        &self,
        key: &str,
        scope: &str,
        body: AgentTimelineItemBodyV1,
        context: TimelineItemContext,
    ) -> Result<AgentTimelineItemDraftV1, AgentProviderCommandErrorV1> {
        Ok(AgentTimelineItemDraftV1 {
            item_id: timeline_item_id(key, &format!("{}:{scope}", self.thread_id))?,
            turn_id: context.turn_id,
            client_message_id: context.client_message_id,
            provider_message_id: context.provider_message_id,
            body,
            created_at_ms: context.created_at_ms,
        })
    }

    fn tool_item(
        &self,
        item: &Value,
        state: AgentTimelineToolStateV1,
        turn_id: Option<AgentTurnIdV1>,
        client_message_id: Option<AgentClientMessageIdV1>,
        created_at_ms: i64,
    ) -> Result<AgentTimelineItemDraftV1, AgentProviderCommandErrorV1> {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("codex-tool");
        let name = item.get("type").and_then(Value::as_str).unwrap_or("tool");
        let terminal = state != AgentTimelineToolStateV1::Running;
        Ok(AgentTimelineItemDraftV1 {
            item_id: timeline_item_id(id, &format!("{name}:{state:?}"))?,
            turn_id,
            client_message_id,
            provider_message_id: Some(provider_message_id(id)?),
            body: AgentTimelineItemBodyV1::Tool {
                tool_call_id: id.into(),
                name: name.into(),
                state,
                input: Some(tool_input(item)),
                output: terminal.then(|| tool_output(item)),
            },
            created_at_ms,
        })
    }

    fn exact_binding(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<(), AgentProviderCommandErrorV1> {
        if !self.binding.same_runtime_authority(binding) {
            return Err(AgentProviderCommandErrorV1::new(
                "stale_runtime",
                "Codex app-server binding is stale",
            ));
        }
        Ok(())
    }
}

/// The provider-owned conversation title ("thread name" in codex UIs) rides
/// the timeline as durable evidence; pane headers and the Spaces navigator
/// read the newest value. The agent name stays the only user-renamable
/// identity — this is a description, never an identity.
fn conversation_title_draft(
    thread_id: &str,
    title: &str,
    observed_at_ms: i64,
) -> Result<AgentTimelineItemDraftV1, AgentProviderCommandErrorV1> {
    Ok(AgentTimelineItemDraftV1 {
        item_id: timeline_item_id(
            "conversation-title",
            &format!("{thread_id}:live:{observed_at_ms}"),
        )?,
        turn_id: None,
        client_message_id: None,
        provider_message_id: None,
        body: AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: "provider.codex".into(),
            kind: "conversation_title".into(),
            value: json!({ "title": title }),
        },
        created_at_ms: observed_at_ms,
    })
}

fn provider_catalog_draft(
    binding: &AgentInteractionBindingV1,
    catalog: &Value,
) -> Result<AgentTimelineItemDraftV1, AgentProviderCommandErrorV1> {
    Ok(AgentTimelineItemDraftV1 {
        item_id: timeline_item_id(
            "provider-catalog",
            &format!(
                "{}:{}:{}",
                binding.runtime.runtime_generation,
                binding.runtime.provider_epoch,
                source_fingerprint("model/list", catalog),
            ),
        )?,
        turn_id: None,
        client_message_id: None,
        provider_message_id: None,
        body: AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: "provider.codex".into(),
            kind: "provider_catalog".into(),
            value: catalog.clone(),
        },
        created_at_ms: binding.updated_at_ms,
    })
}

fn notification_belongs_to_thread(method: &str, params: &Value, thread_id: &str) -> bool {
    if method == "thread/started" {
        return params.pointer("/thread/id").and_then(Value::as_str) == Some(thread_id);
    }
    params.get("threadId").and_then(Value::as_str) == Some(thread_id)
}

fn notification_turn_id<'a>(method: &str, params: &'a Value) -> Option<&'a str> {
    match method {
        "turn/started" | "turn/completed" => params.pointer("/turn/id").and_then(Value::as_str),
        "item/agentMessage/delta"
        | "item/reasoning/summaryTextDelta"
        | "item/reasoning/textDelta"
        | "turn/plan/updated"
        | "thread/tokenUsage/updated"
        | "item/started"
        | "item/completed"
        | "error" => params.get("turnId").and_then(Value::as_str),
        _ => None,
    }
}

fn provider_turn_matches(active: &ActiveTurn, observed: Option<&str>) -> bool {
    match (active.provider_turn_id.as_deref(), observed) {
        (Some(expected), Some(observed)) => expected == observed,
        (None, Some(_)) | (_, None) => true,
    }
}

fn pending_response(
    method: &str,
    params: &Value,
    answer: &Value,
) -> Result<Value, AgentProviderCommandErrorV1> {
    let decision = answer.get("decision").and_then(Value::as_str);
    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => Ok(json!({
            "decision": if decision == Some("allow") { "accept" } else { "decline" },
        })),
        "mcpServer/elicitation/request"
            if is_mcp_tool_approval(params) || asks_to_reconnect(params) =>
        {
            Ok(json!({
                "action": if decision == Some("allow") { "accept" } else { "decline" },
            }))
        }
        "item/permissions/requestApproval" => {
            let mut permissions = Map::new();
            if decision == Some("allow") {
                for key in ["network", "fileSystem"] {
                    if let Some(value) = params.pointer(&format!("/permissions/{key}"))
                        && !value.is_null()
                    {
                        permissions.insert(key.into(), value.clone());
                    }
                }
            }
            Ok(json!({ "permissions": permissions, "scope": PERMISSION_GRANT_SCOPE }))
        }
        "item/tool/requestUserInput" => {
            let submitted = answer.get("answers").and_then(Value::as_object);
            let mut answers = Map::new();
            for question in params
                .get("questions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(id) = question.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(text) = question.get("question").and_then(Value::as_str) else {
                    continue;
                };
                let key = question.get("id").and_then(Value::as_str).unwrap_or(text);
                let values = submitted
                    .and_then(|submitted| submitted.get(key))
                    .and_then(Value::as_str)
                    .map(|value| vec![Value::String(value.into())])
                    .unwrap_or_default();
                answers.insert(id.into(), json!({ "answers": values }));
            }
            Ok(json!({ "answers": answers }))
        }
        _ => Err(AgentProviderCommandErrorV1::new(
            "answer_invalid",
            "unsupported Codex request",
        )),
    }
}

fn provider_client_error(error: JsonRpcSocketClientError) -> AgentProviderCommandErrorV1 {
    AgentProviderCommandErrorV1::new(format!("codex_app_server_{}", error.code), error.detail)
}

fn conversation_error(error: impl std::fmt::Display) -> AgentProviderCommandErrorV1 {
    AgentProviderCommandErrorV1::new("codex_timeline_store", error.to_string())
}

fn connection_generation() -> Result<String, AgentProviderCommandErrorV1> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| {
        AgentProviderCommandErrorV1::new(
            "connection_identity_unavailable",
            "Codex connection identity could not be generated",
        )
    })?;
    let mut generation = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut generation, "{byte:02x}").map_err(|_| {
            AgentProviderCommandErrorV1::new(
                "connection_identity_unavailable",
                "Codex connection identity could not be encoded",
            )
        })?;
    }
    Ok(generation)
}

fn now_ms() -> Result<i64, AgentProviderCommandErrorV1> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| AgentProviderCommandErrorV1::new("clock_invalid", "clock before epoch"))?;
    i64::try_from(duration.as_millis())
        .map_err(|_| AgentProviderCommandErrorV1::new("clock_invalid", "clock overflow"))
}

/// The next message: from `queued` first, then as it arrives.
async fn next_event(
    queued: &mut std::collections::VecDeque<JsonRpcSocketIncomingV1>,
    incoming: &mut crate::json_rpc_socket_client::JsonRpcSocketIncoming,
) -> Option<JsonRpcSocketIncomingV1> {
    match queued.pop_front() {
        Some(event) => Some(event),
        None => incoming.recv().await,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use dure_app::{
        AgentTimelineCursorV1, AgentTimelineEpochV1, MAX_AGENT_TIMELINE_TEXT_BYTES_V1,
        ProviderPermissionModeV1,
    };
    use dure_backend_client::local_stream::LocalListener;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{accept_async, tungstenite::Message};

    use super::*;
    use crate::hmux_session_inspection::AgentBusyReason;
    use crate::json_rpc_socket_client::JsonRpcSocketIncoming;
    use crate::timeline_bridge_test_support::{
        conversation_fixture, newest_page, outlive_the_first_receipt, replace_runtime,
        replace_runtime_during_a_turn, session_starts, told_activity, told_failure, turn_ends,
    };

    /// A bridge `binding`'s runtime attaches to a Codex app server on
    /// `socket_path` that refuses every request, as one with no model list
    /// does, and ends its connection on a prompt. Its incoming half and server
    /// stay alive as long as the bridge.
    async fn refusing_codex(
        socket_path: &Path,
        service: &Arc<AgentConversationService<crate::SqliteDomainStore>>,
        binding: &AgentInteractionBindingV1,
    ) -> (
        CodexTimelineBridge<crate::SqliteDomainStore>,
        JsonRpcSocketIncoming,
        tokio::task::JoinHandle<()>,
    ) {
        codex_listing_hooks(socket_path, service, binding, Vec::new()).await
    }

    /// As [`refusing_codex`], but each `hooks/list` gets the next of `lists`.
    async fn codex_listing_hooks(
        socket_path: &Path,
        service: &Arc<AgentConversationService<crate::SqliteDomainStore>>,
        binding: &AgentInteractionBindingV1,
        lists: Vec<Value>,
    ) -> (
        CodexTimelineBridge<crate::SqliteDomainStore>,
        JsonRpcSocketIncoming,
        tokio::task::JoinHandle<()>,
    ) {
        let mut lists = lists.into_iter();
        let listener = LocalListener::bind(socket_path).unwrap();
        let server = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.unwrap();
            while let Some(Ok(message)) = socket.next().await {
                let Message::Text(source) = message else {
                    continue;
                };
                let request: Value = serde_json::from_str(&source).unwrap();
                let Some(id) = request.get("id") else {
                    continue;
                };
                // Codex took the prompt, and its answer is lost.
                if request["method"] == "turn/start" {
                    break;
                }
                let listed = (request["method"] == "hooks/list")
                    .then(|| lists.next())
                    .flatten();
                let reply = match listed {
                    Some(result) => json!({ "id": id, "result": result }),
                    None => json!({
                        "id": id,
                        "error": { "code": -32601, "message": "method unavailable" },
                    }),
                };
                socket
                    .send(Message::Text(reply.to_string().into()))
                    .await
                    .unwrap();
            }
        });
        let (client, incoming) = JsonRpcSocketClient::connect(socket_path, Default::default())
            .await
            .unwrap();
        let bridge = CodexTimelineBridge::new(
            binding.clone(),
            client,
            "thread-history".into(),
            PathBuf::new(),
            None,
            ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None),
            Arc::clone(service),
        )
        .await
        .unwrap();
        (bridge, incoming, server)
    }

    /// The bridge numbers its events from the committed cursor, so it goes on
    /// after receipts were removed, and an event replayed without one is
    /// neither written nor refused.
    #[tokio::test]
    async fn a_reattach_goes_on_after_the_oldest_receipts_are_gone() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let first = outlive_the_first_receipt(&temporary, &service, &binding).await;
        let (bridge, _incoming, _server) = refusing_codex(
            &crate::fixture_stream::endpoint(temporary.path(), "codex.sock"),
            &service,
            &binding,
        )
        .await;

        let replayed = service.commit_provider_event(&first).await.unwrap();
        bridge.record_session_ready(None).await.unwrap();

        assert!(replayed.duplicate);
        assert_eq!(session_starts(&newest_page(&service, &binding).await), 1);
        let cursor = service
            .provider_cursor(&binding.interaction_session_id, &binding.runtime)
            .await
            .unwrap();
        assert!(
            cursor.committed_through_sequence > replayed.provider_cursor.committed_through_sequence
        );
    }

    /// A Codex Chat agent whose session ended inside a turn reads waiting,
    /// not error, as soon as its relaunched runtime is up: the relaunch's
    /// session start follows the turn its replacement closed. Before, Codex
    /// started a conversation's session once, and the relaunch replayed that
    /// row, so the agent read error until its next turn. A repeated start
    /// from the same runtime adds no row.
    #[tokio::test]
    async fn a_relaunch_reads_waiting_once_codex_is_up_after_the_turn_it_closed() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let (first, _first_incoming, _first_server) = refusing_codex(
            &crate::fixture_stream::endpoint(temporary.path(), "first.sock"),
            &service,
            &binding,
        )
        .await;
        first.record_session_ready(None).await.unwrap();
        let replacement =
            replace_runtime_during_a_turn(&service, &binding, "codex-relaunched").await;
        let page = newest_page(&service, &replacement).await;
        assert!(told_failure(&page).is_some(), "until Codex is back up");

        let (relaunched, _incoming, _server) = refusing_codex(
            &crate::fixture_stream::endpoint(temporary.path(), "relaunched.sock"),
            &service,
            &replacement,
        )
        .await;
        relaunched.record_session_ready(None).await.unwrap();

        let page = newest_page(&service, &replacement).await;
        assert_eq!(
            told_activity(&page),
            json!({"activity": "waiting", "attention": "none"})
        );
        assert_eq!(turn_ends(&page), ["TurnFailed runtime_replaced"]);
        assert_eq!(session_starts(&page), 2);
        let (reattached, _reattached_incoming, _reattached_server) = refusing_codex(
            &crate::fixture_stream::endpoint(temporary.path(), "reattached.sock"),
            &service,
            &replacement,
        )
        .await;
        reattached.record_session_ready(None).await.unwrap();
        assert_eq!(
            session_starts(&newest_page(&service, &replacement).await),
            2,
            "the same runtime starts its session once"
        );
    }

    /// The Chat learns which hooks Codex skips each time Codex starts, and the
    /// timeline keeps it only when it changed (#2614).
    #[tokio::test]
    async fn skipped_hooks_are_recorded_when_they_change_and_once_they_are_approved() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let hook = |event: &str, source: &str, trust: &str| {
            json!({
                "eventName": event, "source": source, "trustStatus": trust, "enabled": true,
                "sourcePath": "/home/person/private/hooks.json", "command": "/secret/program",
            })
        };
        let list = |hooks: Vec<Value>| json!({ "data": [{ "cwd": "/work", "hooks": hooks, "errors": [] }] });
        let skipping = list(vec![
            hook("stop", "project", "untrusted"),
            hook("sessionStart", "user", "modified"),
            hook("preToolUse", "user", "trusted"),
        ]);
        let approved = list(vec![hook("stop", "project", "trusted")]);
        let recorded = |page: &dure_app::AgentTimelinePageV1| -> Vec<Value> {
            page.rows
                .iter()
                .filter_map(|row| match &row.item.body {
                    AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. }
                        if kind == dure_app::AGENT_HOOKS_SKIPPED_EVIDENCE_KIND_V1 =>
                    {
                        Some(value.clone())
                    }
                    _ => None,
                })
                .collect()
        };
        let skipped = json!({ "count": 2, "hooks": [
            { "event": "Stop", "source": "project", "reason": "new" },
            { "event": "SessionStart", "source": "user", "reason": "changed" },
        ]});
        let none = json!({ "count": 0, "hooks": [] });

        for (start, (listed, expected)) in [
            // Nothing to say: no row for a conversation without such a hook.
            (Some(approved.clone()), vec![]),
            (Some(skipping.clone()), vec![skipped.clone()]),
            (Some(skipping.clone()), vec![skipped.clone()]),
            // A Codex that can't list them says nothing new.
            (None, vec![skipped.clone()]),
            (Some(approved), vec![skipped.clone(), none.clone()]),
            (Some(skipping), vec![skipped.clone(), none, skipped]),
        ]
        .into_iter()
        .enumerate()
        {
            let (bridge, _incoming, _server) = codex_listing_hooks(
                &crate::fixture_stream::endpoint(temporary.path(), format!("{start}.sock")),
                &service,
                &binding,
                listed.into_iter().collect(),
            )
            .await;
            // An attach asks nothing: Codex may run since an earlier backend.
            let before = recorded(&newest_page(&service, &binding).await);
            bridge.record_session_ready(None).await.unwrap();
            assert_eq!(recorded(&newest_page(&service, &binding).await), before);
            bridge.record_skipped_hooks().await;
            assert_eq!(
                recorded(&newest_page(&service, &binding).await),
                expected,
                "start {start}"
            );
            // Two rows of the same millisecond would be one to the store.
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    /// A backend that let go of Codex leaves the timeline to the next one,
    /// also when the answer about the hooks comes late.
    #[tokio::test]
    async fn skipped_hooks_are_not_recorded_by_a_backend_that_let_go() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let skipping = json!({ "data": [{ "hooks": [
            { "eventName": "stop", "source": "project", "trustStatus": "untrusted" },
        ]}]});
        let (bridge, _incoming, _server) = codex_listing_hooks(
            &crate::fixture_stream::endpoint(temporary.path(), "left.sock"),
            &service,
            &binding,
            vec![skipping],
        )
        .await;
        bridge.connected.store(false, Ordering::SeqCst);
        bridge.record_skipped_hooks().await;
        assert!(newest_page(&service, &binding).await.rows.is_empty());
    }

    #[tokio::test]
    async fn large_history_and_runtime_catalog_commit_through_the_bounded_event_contract() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.unwrap();
            let mut model_list_requests = 0;
            while let Some(Ok(message)) = socket.next().await {
                let Message::Text(source) = message else {
                    continue;
                };
                let request: Value = serde_json::from_str(&source).unwrap();
                if request.get("method").and_then(Value::as_str) != Some("model/list") {
                    continue;
                }
                model_list_requests += 1;
                let reply = if model_list_requests == 1 {
                    json!({
                        "id": request.get("id"),
                        "result": {
                            "data": [{
                                "id": "gpt-fixture",
                                "model": "gpt-fixture",
                                "displayName": "GPT Fixture",
                                "supportedReasoningEfforts": [
                                    { "reasoningEffort": "low", "description": "Fast" },
                                    { "reasoningEffort": "ultra", "description": "Deep" },
                                ],
                                "defaultReasoningEffort": "low",
                                "isDefault": true,
                            }],
                            "nextCursor": null,
                        },
                    })
                } else {
                    json!({
                        "id": request.get("id"),
                        "error": { "code": -32601, "message": "method unavailable" },
                    })
                };
                socket
                    .send(Message::Text(reply.to_string().into()))
                    .await
                    .unwrap();
            }
        });
        let (client, incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .unwrap();
        let bridge = CodexTimelineBridge::new(
            binding.clone(),
            client,
            "thread-history".into(),
            PathBuf::new(),
            None,
            ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None),
            Arc::clone(&service),
        )
        .await
        .unwrap();

        let mut items = vec![json!({
            "type": "userMessage",
            "id": "history-user",
            "clientId": "history-client-message",
            "content": [{ "text": "Inspect the workspace" }],
        })];
        items.extend((0..65).map(|index| {
            json!({
                "type": "commandExecution",
                "id": format!("history-command-{index}"),
                "status": "completed",
                "command": "true",
                "aggregatedOutput": "",
                "exitCode": 0,
            })
        }));
        bridge
            .reconcile_history(
                json!({
                    "thread": {
                        "id": "thread-history",
                        "turns": [{
                            "id": "provider-turn-history",
                            "status": "completed",
                            "startedAt": 1,
                            "completedAt": 2,
                            "items": items,
                        }],
                    },
                }),
                0,
            )
            .await
            .unwrap();
        bridge.record_session_ready(None).await.unwrap();
        // Catalog discovery is optional and stable: an older provider can
        // reject a later probe without disconnecting or duplicating rows.
        bridge.record_session_ready(None).await.unwrap();

        let read = service
            .read(&AgentTimelineReadRequestV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id,
                direction: AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: MAX_AGENT_TIMELINE_PAGE_ITEMS_V1,
            })
            .await
            .unwrap();
        let AgentTimelineReadV1::Page { page } = read else {
            panic!("history timeline reset unexpectedly");
        };
        assert_eq!(page.rows.len(), 70);
        assert!(page.rows.iter().any(|row| {
            row.item.body
                == AgentTimelineItemBodyV1::ProviderEvidence {
                    namespace: "provider.codex".into(),
                    kind: "provider_catalog".into(),
                    value: json!({
                        "models": [{
                            "value": "gpt-fixture",
                            "displayName": "GPT Fixture",
                            "supportsEffort": true,
                            "supportedEffortLevels": ["low", "ultra"],
                            "isDefault": true,
                        }],
                    }),
                }
        }));

        drop(bridge);
        drop(incoming);
        server.abort();
    }

    fn history_turn(index: u32) -> Value {
        json!({
            "id": format!("provider-turn-{index}"),
            "status": "completed",
            "startedAt": index,
            "completedAt": index,
            "items": [
                {
                    "type": "userMessage",
                    "id": format!("history-user-{index}"),
                    "content": [{ "text": format!("Prompt {index}") }],
                },
                {
                    "type": "agentMessage",
                    "id": format!("history-answer-{index}"),
                    "text": format!("Answer {index}"),
                },
            ],
        })
    }

    /// A page of a thread's turns: the cursor it answers, its turns newest
    /// first, and the cursor that continues it.
    type ThreadPage = (Option<&'static str>, &'static [u32], Option<&'static str>);

    /// The five turns of a thread that pages them, newest page first.
    const THREAD_PAGES: &[ThreadPage] = &[
        (None, &[5, 4], Some("older-1")),
        (Some("older-1"), &[3, 2], Some("older-2")),
        (Some("older-2"), &[1], None),
    ];

    /// A `thread/resume` reply from a server that pages turns.
    fn paged_resume() -> Value {
        json!({
            "thread": { "id": "thread-history", "turns": [] },
            "turnsBackwardsCursor": "provider-turn-5",
        })
    }

    /// An app-server that answers `thread/turns/list` from `pages` and
    /// reports each request it answered.
    fn paged_thread_server(
        socket_path: &std::path::Path,
        pages: &'static [ThreadPage],
    ) -> (
        tokio::task::JoinHandle<()>,
        tokio::sync::mpsc::UnboundedReceiver<Value>,
    ) {
        let listener = LocalListener::bind(socket_path).unwrap();
        let (sent, received) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.unwrap();
            while let Some(Ok(Message::Text(source))) = socket.next().await {
                let request: Value = serde_json::from_str(&source).unwrap();
                assert_eq!(request["method"], "thread/turns/list");
                let cursor = request["params"]["cursor"].as_str();
                let (_, turns, next) = pages
                    .iter()
                    .find(|(at, _, _)| *at == cursor)
                    .expect("a page for the requested cursor");
                let response = json!({
                    "id": request["id"],
                    "result": {
                        "data": turns.iter().map(|index| history_turn(*index)).collect::<Vec<_>>(),
                        "nextCursor": next,
                        "backwardsCursor": null,
                    },
                });
                sent.send(request).unwrap();
                socket
                    .send(Message::Text(response.to_string().into()))
                    .await
                    .unwrap();
            }
        });
        (server, received)
    }

    async fn paged_bridge(
        socket_path: &std::path::Path,
        binding: &AgentInteractionBindingV1,
        service: &Arc<AgentConversationService<crate::SqliteDomainStore>>,
        provider_home: Option<PathBuf>,
    ) -> (
        CodexTimelineBridge<crate::SqliteDomainStore>,
        JsonRpcSocketIncoming,
    ) {
        let (client, incoming) = JsonRpcSocketClient::connect(socket_path, Default::default())
            .await
            .unwrap();
        let bridge = CodexTimelineBridge::new(
            binding.clone(),
            client,
            "thread-history".into(),
            PathBuf::new(),
            provider_home,
            ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None),
            Arc::clone(service),
        )
        .await
        .unwrap();
        (bridge, incoming)
    }

    /// The timeline's rows, oldest first.
    async fn timeline_rows(
        service: &AgentConversationService<crate::SqliteDomainStore>,
        binding: &AgentInteractionBindingV1,
    ) -> Vec<AgentTimelineRowV1> {
        let page = newest_page(service, binding).await;
        assert!(!page.has_more);
        page.rows
    }

    /// The timeline's user prompts and history boundaries, in order.
    async fn prompts_and_boundaries(
        service: &AgentConversationService<crate::SqliteDomainStore>,
        binding: &AgentInteractionBindingV1,
    ) -> Vec<String> {
        timeline_rows(service, binding)
            .await
            .iter()
            .filter_map(|row| match &row.item.body {
                AgentTimelineItemBodyV1::HistoryBoundary { reason, .. } => {
                    Some(format!("boundary:{reason}"))
                }
                AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::User,
                    markdown,
                } => Some(markdown.clone()),
                _ => None,
            })
            .collect()
    }

    /// Codex is busy only while a turn runs, as its idle drain says. A
    /// request the turn waits on names why; one left after its turn holds
    /// nothing back (#2662).
    #[tokio::test]
    async fn activity_is_busy_only_while_a_turn_runs() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let _socket = accept_async(stream).await.unwrap();
        });
        let (bridge, _incoming) = paged_bridge(&socket_path, &binding, &service, None).await;
        let busy = || async { bridge.activity().await.busy_reason() };

        assert_eq!(busy().await, None);
        bridge.pending_routes.lock().await.insert(
            "request-left".into(),
            PendingRoute {
                request_id: AgentInteractionRequestIdV1::new("request-left").unwrap(),
                answer: None,
            },
        );
        assert_eq!(busy().await, None, "a request left after its turn");
        *bridge.active_turn.lock().await = Some(ActiveTurn {
            turn_id: AgentTurnIdV1::new("chat-turn-1").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("chat-message-1").unwrap(),
            provider_turn_id: Some("provider-turn-1".into()),
            limit_resets_at_ms: None,
        });
        assert_eq!(busy().await, Some(AgentBusyReason::AttentionRequired));
        bridge.pending_routes.lock().await.clear();
        assert_eq!(busy().await, Some(AgentBusyReason::Working));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_long_paged_thread_seeds_its_newest_turns_behind_a_history_boundary() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, mut requests) = paged_thread_server(&socket_path, THREAD_PAGES);
        let (bridge, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;

        // The window's bound falls inside the second page, which it keeps
        // whole.
        let newest_page = encoded_len(&history_turn(5)) + encoded_len(&history_turn(4));
        let window = bridge
            .reconcile_history_within(paged_resume(), 0, newest_page + 1)
            .await
            .unwrap();

        assert_eq!(window.newest_turn().unwrap()["id"], "provider-turn-5");
        assert_eq!(
            prompts_and_boundaries(&service, &binding).await,
            [
                "boundary:provider_history_truncated",
                "Prompt 2",
                "Prompt 3",
                "Prompt 4",
                "Prompt 5",
            ]
        );
        // A page asks for its turns without items (#3099); this server
        // answers whole turns anyway, so none is asked for apart.
        assert_eq!(
            requests.recv().await.unwrap()["params"],
            json!({
                "threadId": "thread-history",
                "cursor": null,
                "limit": 8,
                "sortDirection": "desc",
                "itemsView": "notLoaded",
            })
        );
        assert_eq!(
            requests.recv().await.unwrap()["params"]["cursor"],
            "older-1"
        );
        assert!(
            requests.try_recv().is_err(),
            "a window stops paging once it holds its bound"
        );
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    /// A provider home holding the paged thread's rollout: each turn opened
    /// by its `task_started` event, with the turn's prompt and answer. Returns
    /// where each turn starts.
    fn rollout_home(home: &std::path::Path, turns: std::ops::RangeInclusive<u32>) -> Vec<u64> {
        let day = home.join("sessions/2026/11/25");
        std::fs::create_dir_all(&day).unwrap();
        let mut source = format!(
            "{}\n",
            json!({ "type": "session_meta", "payload": { "id": "thread-history" } })
        );
        let mut starts = Vec::new();
        for index in turns {
            starts.push(source.len() as u64);
            let turn_id = format!("provider-turn-{index}");
            for record in [
                json!({ "type": "event_msg",
                    "payload": { "type": "task_started", "turn_id": turn_id } }),
                json!({ "type": "response_item", "payload": { "type": "message", "role": "user",
                    "content": [{ "type": "input_text", "text": format!("Prompt {index}") }] } }),
                json!({ "type": "response_item", "payload": { "type": "message",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": format!("Answer {index}") }] } }),
                json!({ "type": "event_msg",
                    "payload": { "type": "task_complete", "turn_id": turn_id } }),
            ] {
                source.push_str(&format!("{record}\n"));
            }
        }
        std::fs::write(
            day.join("rollout-2026-11-25T00-00-00-thread-history.jsonl"),
            source,
        )
        .unwrap();
        starts
    }

    /// A window placed in the thread's rollout starts where its oldest turn
    /// does, so the older history the backend pages before it ends with the
    /// turn before the window: every turn shows once, in order.
    #[tokio::test]
    async fn a_windowed_thread_starts_its_history_where_its_oldest_turn_starts_in_the_rollout() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let home = temporary.path().join("codex-home");
        let starts = rollout_home(&home, 1..=5);
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, _requests) = paged_thread_server(&socket_path, THREAD_PAGES);
        let (bridge, incoming) =
            paged_bridge(&socket_path, &binding, &service, Some(home.clone())).await;

        let newest_page = encoded_len(&history_turn(5)) + encoded_len(&history_turn(4));
        bridge
            .reconcile_history_within(paged_resume(), 0, newest_page + 1)
            .await
            .unwrap();

        let rows = timeline_rows(&service, &binding).await;
        let AgentTimelineItemBodyV1::HistoryBoundary {
            reason,
            dropped_through_provider_sequence,
            ..
        } = &rows[0].item.body
        else {
            panic!("the window opens with its history boundary");
        };
        assert_eq!(
            reason,
            dure_app::PROVIDER_TRANSCRIPT_WINDOW_HISTORY_BOUNDARY_V1
        );
        assert_eq!(*dropped_through_provider_sequence, starts[1] as i64);
        assert_eq!(
            prompts_and_boundaries(&service, &binding).await[1..],
            ["Prompt 2", "Prompt 3", "Prompt 4", "Prompt 5"]
        );
        let older = dure_provider_profile::transcript::read_roots_activity_page(
            &dure_provider_profile::transcript::TranscriptRoots::in_state_directory(&home),
            "codex",
            "thread-history",
            starts[1],
            0,
        )
        .unwrap();
        assert_eq!(
            older
                .transcript
                .entries
                .iter()
                .map(|entry| entry.text.as_str())
                .collect::<Vec<_>>(),
            ["Prompt 1", "Answer 1"]
        );
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    /// A window whose start this backend cannot find in a rollout keeps the
    /// boundary that only says older turns precede it.
    #[tokio::test]
    async fn a_window_without_its_turn_in_the_rollout_stays_unplaced() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let home = temporary.path().join("codex-home");
        // The rollout starts after the window's oldest turn.
        rollout_home(&home, 3..=5);
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, _requests) = paged_thread_server(&socket_path, THREAD_PAGES);
        let (bridge, incoming) = paged_bridge(&socket_path, &binding, &service, Some(home)).await;

        let newest_page = encoded_len(&history_turn(5)) + encoded_len(&history_turn(4));
        bridge
            .reconcile_history_within(paged_resume(), 0, newest_page + 1)
            .await
            .unwrap();

        assert_eq!(
            prompts_and_boundaries(&service, &binding).await[0],
            "boundary:provider_history_truncated"
        );
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    /// An app-server that answers `thread/turns/list` from `pages` as Codex
    /// 0.178 does: a page asked without items leaves each turn's items out.
    /// When it `lists_items`, `thread/items/list` gives them one per reply,
    /// oldest first, each beside its turn; otherwise it refuses the method.
    /// Reports each request it answered.
    fn item_listing_thread_server(
        socket_path: &std::path::Path,
        pages: &'static [ThreadPage],
        lists_items: bool,
    ) -> (
        tokio::task::JoinHandle<()>,
        tokio::sync::mpsc::UnboundedReceiver<Value>,
    ) {
        let listener = LocalListener::bind(socket_path).unwrap();
        let (sent, received) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.unwrap();
            while let Some(Ok(Message::Text(source))) = socket.next().await {
                let request: Value = serde_json::from_str(&source).unwrap();
                let params = &request["params"];
                let result = match request["method"].as_str() {
                    Some("thread/turns/list") => {
                        let cursor = params["cursor"].as_str();
                        let (_, turns, next) = pages
                            .iter()
                            .find(|(at, _, _)| *at == cursor)
                            .expect("a page for the requested cursor");
                        let whole = params["itemsView"] != "notLoaded";
                        let turns = turns.iter().map(|index| {
                            let mut turn = history_turn(*index);
                            if whole {
                                turn["itemsView"] = json!("full");
                            } else {
                                turn["items"] = json!([]);
                                turn["itemsView"] = json!("notLoaded");
                            }
                            turn
                        });
                        Ok(json!({
                            "data": turns.collect::<Vec<_>>(),
                            "nextCursor": next,
                            "backwardsCursor": null,
                        }))
                    }
                    Some("thread/items/list") if lists_items => {
                        let index = params["turnId"]
                            .as_str()
                            .and_then(|id| id.strip_prefix("provider-turn-"))
                            .and_then(|index| index.parse().ok())
                            .expect("a turn of the thread");
                        let items = history_turn(index)["items"].as_array().unwrap().clone();
                        let at = params["cursor"]
                            .as_str()
                            .map_or(0, |cursor| cursor.parse::<usize>().unwrap());
                        Ok(json!({
                            "data": [{ "turnId": params["turnId"], "item": items[at] }],
                            "nextCursor": (at + 1 < items.len()).then(|| (at + 1).to_string()),
                            "backwardsCursor": null,
                        }))
                    }
                    _ => Err(json!({
                        "code": -32600,
                        "message": "Invalid request: unknown variant `thread/items/list`",
                    })),
                };
                let response = match result {
                    Ok(result) => json!({ "id": request["id"], "result": result }),
                    Err(error) => json!({ "id": request["id"], "error": error }),
                };
                sent.send(request).unwrap();
                socket
                    .send(Message::Text(response.to_string().into()))
                    .await
                    .unwrap();
            }
        });
        (server, received)
    }

    /// The timeline's item bodies, oldest first, when a thread that pages its
    /// turns is read from `server`, and the requests it answered.
    async fn seeded_bodies(
        server: impl FnOnce(
            &std::path::Path,
        ) -> (
            tokio::task::JoinHandle<()>,
            tokio::sync::mpsc::UnboundedReceiver<Value>,
        ),
    ) -> (Vec<Value>, Vec<(String, Value)>) {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, mut requests) = server(&socket_path);
        let (bridge, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;
        bridge.reconcile_history(paged_resume(), 0).await.unwrap();
        let bodies = timeline_rows(&service, &binding)
            .await
            .iter()
            .map(|row| serde_json::to_value(&row.item.body).unwrap())
            .collect();
        drop(bridge);
        drop(incoming);
        server.abort();
        let mut asked = Vec::new();
        while let Ok(request) = requests.try_recv() {
            asked.push((
                request["method"].as_str().unwrap().to_owned(),
                request["params"].clone(),
            ));
        }
        (bodies, asked)
    }

    /// A long thread's page of whole turns came to 165 MB, past what a
    /// connection reads, and ended the connection driver with the turn in it
    /// (#3099). A page now leaves the turns' items out and reads them in
    /// pieces, which seeds the same history as whole turns.
    #[tokio::test]
    async fn a_thread_whose_turns_come_without_items_seeds_the_history_of_whole_turns() {
        let (whole, _) = seeded_bodies(|path| paged_thread_server(path, THREAD_PAGES)).await;
        let (pieces, asked) =
            seeded_bodies(|path| item_listing_thread_server(path, THREAD_PAGES, true)).await;

        assert_eq!(pieces, whole);
        assert!(whole.len() >= 10, "{whole:?}");
        let pages = asked
            .iter()
            .filter(|(method, _)| method == "thread/turns/list")
            .map(|(_, params)| (params["cursor"].clone(), params["itemsView"].clone()))
            .collect::<Vec<_>>();
        assert_eq!(
            pages,
            [
                (Value::Null, json!("notLoaded")),
                (json!("older-1"), json!("notLoaded")),
                (json!("older-2"), json!("notLoaded")),
            ]
        );
        // Every turn's items, newest turn first, a piece at a time.
        let pieces = asked
            .iter()
            .filter(|(method, _)| method == "thread/items/list")
            .map(|(_, params)| {
                assert_eq!(params["limit"], 64);
                assert_eq!(params["sortDirection"], "asc");
                (
                    params["turnId"].as_str().unwrap().to_owned(),
                    params["cursor"].clone(),
                )
            })
            .collect::<Vec<_>>();
        let expected = [5, 4, 3, 2, 1]
            .into_iter()
            .flat_map(|index| {
                [
                    (format!("provider-turn-{index}"), Value::Null),
                    (format!("provider-turn-{index}"), json!("1")),
                ]
            })
            .collect::<Vec<_>>();
        assert_eq!(pieces, expected);
    }

    /// A server that pages turns without their items but can't list them is
    /// asked for each page with its items, as before.
    #[tokio::test]
    async fn a_server_that_lists_no_items_is_asked_for_whole_turns() {
        let (whole, _) = seeded_bodies(|path| paged_thread_server(path, THREAD_PAGES)).await;
        let (read, asked) =
            seeded_bodies(|path| item_listing_thread_server(path, THREAD_PAGES, false)).await;

        assert_eq!(read, whole);
        let asked = asked
            .iter()
            .map(|(method, params)| {
                (
                    method.as_str(),
                    params["cursor"].clone(),
                    params["itemsView"].clone(),
                )
            })
            .collect::<Vec<_>>();
        let mut expected = Vec::new();
        for cursor in [Value::Null, json!("older-1"), json!("older-2")] {
            expected.extend([
                ("thread/turns/list", cursor.clone(), json!("notLoaded")),
                ("thread/items/list", Value::Null, Value::Null),
                ("thread/turns/list", cursor, json!("full")),
            ]);
        }
        assert_eq!(asked, expected);
    }

    #[tokio::test]
    async fn a_paged_thread_read_to_its_start_seeds_its_whole_history() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, mut requests) = paged_thread_server(&socket_path, THREAD_PAGES);
        let (bridge, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;

        bridge.reconcile_history(paged_resume(), 0).await.unwrap();

        assert_eq!(
            prompts_and_boundaries(&service, &binding).await,
            ["Prompt 1", "Prompt 2", "Prompt 3", "Prompt 4", "Prompt 5"]
        );
        for cursor in [Value::Null, json!("older-1"), json!("older-2")] {
            assert_eq!(requests.recv().await.unwrap()["params"]["cursor"], cursor);
        }
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    #[tokio::test]
    async fn an_empty_paged_thread_seeds_nothing() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, mut requests) = paged_thread_server(&socket_path, &[(None, &[], None)]);
        let (bridge, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;

        let window = bridge
            .reconcile_history(
                json!({
                    "thread": { "id": "thread-history", "turns": [] },
                    "turnsBackwardsCursor": null,
                }),
                0,
            )
            .await
            .unwrap();

        assert!(window.newest_turn().is_none());
        assert!(prompts_and_boundaries(&service, &binding).await.is_empty());
        assert_eq!(
            requests.recv().await.unwrap()["params"]["cursor"],
            Value::Null
        );
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    #[tokio::test]
    async fn paging_back_stops_at_turns_the_timeline_already_holds() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, mut requests) = paged_thread_server(&socket_path, THREAD_PAGES);
        let (bridge, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;
        // An earlier attach seeded the thread's first three turns from a
        // server that answered the whole thread.
        bridge
            .reconcile_history(
                json!({
                    "thread": {
                        "id": "thread-history",
                        "turns": [history_turn(1), history_turn(2), history_turn(3)],
                    },
                }),
                0,
            )
            .await
            .unwrap();

        bridge.reconcile_history(paged_resume(), 0).await.unwrap();

        // The turns since then follow once, with no boundary between.
        assert_eq!(
            prompts_and_boundaries(&service, &binding).await,
            ["Prompt 1", "Prompt 2", "Prompt 3", "Prompt 4", "Prompt 5"]
        );
        assert_eq!(
            requests.recv().await.unwrap()["params"]["cursor"],
            Value::Null
        );
        assert_eq!(
            requests.recv().await.unwrap()["params"]["cursor"],
            "older-1"
        );
        assert!(
            requests.try_recv().is_err(),
            "paging stops at the page that reaches held history"
        );
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    async fn history_complete(
        service: &AgentConversationService<crate::SqliteDomainStore>,
        binding: &AgentInteractionBindingV1,
    ) -> bool {
        service
            .binding(&binding.interaction_session_id)
            .await
            .unwrap()
            .unwrap()
            .history_complete
    }

    /// A Terminal thread moved into Chat holds its whole history once Chat
    /// has read it to its start, so automatic turns and recovery admit it.
    #[tokio::test]
    async fn a_thread_read_to_its_start_completes_the_moved_history() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        assert!(!binding.history_complete);
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, _requests) = paged_thread_server(&socket_path, THREAD_PAGES);
        let (bridge, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;

        bridge.reconcile_history(paged_resume(), 0).await.unwrap();

        assert!(history_complete(&service, &binding).await);
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    /// Terminal turns since the held history that exceed the window leave
    /// the turns between out, so the history is no longer complete.
    #[tokio::test]
    async fn a_window_after_held_history_leaves_the_history_incomplete() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, _requests) = paged_thread_server(&socket_path, THREAD_PAGES);
        let (bridge, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;
        bridge
            .reconcile_history(
                json!({
                    "thread": { "id": "thread-history", "turns": [history_turn(1)] },
                }),
                0,
            )
            .await
            .unwrap();
        assert!(history_complete(&service, &binding).await);

        let newest_page = encoded_len(&history_turn(5)) + encoded_len(&history_turn(4));
        bridge
            .reconcile_history_within(paged_resume(), 0, newest_page)
            .await
            .unwrap();

        assert_eq!(
            prompts_and_boundaries(&service, &binding).await,
            [
                "Prompt 1",
                "boundary:provider_history_truncated",
                "Prompt 4",
                "Prompt 5"
            ]
        );
        assert!(!history_complete(&service, &binding).await);
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    /// The gap boundary of a timeline whose held turns a window follows: the
    /// rollout offsets where the held turns end and the window starts.
    async fn gap_offsets(
        service: &AgentConversationService<crate::SqliteDomainStore>,
        binding: &AgentInteractionBindingV1,
    ) -> (i64, i64) {
        timeline_rows(service, binding)
            .await
            .iter()
            .find_map(|row| match &row.item.body {
                AgentTimelineItemBodyV1::HistoryBoundary {
                    reason,
                    requested_after_provider_sequence,
                    dropped_through_provider_sequence,
                } if reason == dure_app::PROVIDER_TRANSCRIPT_GAP_HISTORY_BOUNDARY_V1 => Some((
                    *requested_after_provider_sequence,
                    *dropped_through_provider_sequence,
                )),
                _ => None,
            })
            .expect("a placed gap")
    }

    /// The prompts and answers the backend pages into a gap between `after`
    /// and `before` of the thread's rollout.
    fn gap_page(home: &std::path::Path, (after, before): (i64, i64)) -> Vec<String> {
        dure_provider_profile::transcript::read_roots_activity_page(
            &dure_provider_profile::transcript::TranscriptRoots::in_state_directory(home),
            "codex",
            "thread-history",
            u64::try_from(before).unwrap(),
            u64::try_from(after).unwrap(),
        )
        .unwrap()
        .transcript
        .entries
        .into_iter()
        .map(|entry| entry.text)
        .collect()
    }

    /// The same window after held turns, with the rollout on this machine:
    /// the gap is placed from where the newest held turn ends to where the
    /// window starts, so the backend pages exactly the turns between them,
    /// never the window's start back over the held turns.
    #[tokio::test]
    async fn a_window_after_held_turns_places_the_gap_between_them() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let home = temporary.path().join("codex-home");
        let starts = rollout_home(&home, 1..=5);
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, _requests) = paged_thread_server(&socket_path, THREAD_PAGES);
        let (bridge, incoming) =
            paged_bridge(&socket_path, &binding, &service, Some(home.clone())).await;
        bridge
            .reconcile_history(
                json!({
                    "thread": { "id": "thread-history", "turns": [history_turn(1)] },
                }),
                0,
            )
            .await
            .unwrap();

        let newest_page = encoded_len(&history_turn(5)) + encoded_len(&history_turn(4));
        bridge
            .reconcile_history_within(paged_resume(), 0, newest_page)
            .await
            .unwrap();

        assert_eq!(
            prompts_and_boundaries(&service, &binding).await,
            [
                "Prompt 1",
                "boundary:provider_transcript_gap",
                "Prompt 4",
                "Prompt 5"
            ]
        );
        // Turn 1 ends where turn 2 starts, and the window starts at turn 4.
        let gap = gap_offsets(&service, &binding).await;
        assert_eq!(gap, (starts[1] as i64, starts[3] as i64));
        assert_eq!(
            gap_page(&home, gap),
            ["Prompt 2", "Answer 2", "Prompt 3", "Answer 3"]
        );
        assert!(!history_complete(&service, &binding).await);
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    /// Chat → Terminal → Chat: the first Chat session's own turn keeps its
    /// provider turn in its rows, so the second session places the gap after
    /// it, where the Terminal's turns begin.
    #[tokio::test]
    async fn a_chat_turn_keeps_its_provider_turn_for_the_gap_after_it() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let home = temporary.path().join("codex-home");
        let starts = rollout_home(&home, 1..=5);
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, _requests) = paged_thread_server(&socket_path, THREAD_PAGES);
        let (bridge, incoming) =
            paged_bridge(&socket_path, &binding, &service, Some(home.clone())).await;
        // The first Chat session sends turn 1 itself, under Dure's ids.
        *bridge.active_turn.lock().await = Some(ActiveTurn {
            turn_id: AgentTurnIdV1::new("chat-turn-1").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("chat-message-1").unwrap(),
            provider_turn_id: Some("provider-turn-1".into()),
            limit_resets_at_ms: None,
        });
        for (method, turn) in [
            (
                "turn/started",
                json!({ "id": "provider-turn-1", "status": "inProgress", "items": [] }),
            ),
            (
                "turn/completed",
                json!({
                    "id": "provider-turn-1",
                    "status": "completed",
                    "items": [
                        { "type": "userMessage", "id": "chat-user-1",
                          "clientId": "chat-message-1",
                          "content": [{ "text": "Prompt 1" }] },
                        { "type": "agentMessage", "id": "chat-answer-1", "text": "Answer 1" },
                    ],
                }),
            ),
        ] {
            bridge
                .handle_incoming(JsonRpcSocketIncomingV1 {
                    sequence: 1,
                    method: method.into(),
                    id: None,
                    params: json!({ "threadId": "thread-history", "turn": turn }),
                })
                .await
                .unwrap();
        }
        let lifecycle_turns = timeline_rows(&service, &binding)
            .await
            .into_iter()
            .filter(|row| matches!(row.item.body, AgentTimelineItemBodyV1::Lifecycle { .. }))
            .filter_map(|row| row.item.provider_message_id)
            .map(|turn| turn.as_str().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(lifecycle_turns, ["provider-turn-1", "provider-turn-1"]);

        // The second Chat session's window holds only the Terminal's newest
        // turns.
        let newest_page = encoded_len(&history_turn(5)) + encoded_len(&history_turn(4));
        bridge
            .reconcile_history_within(paged_resume(), 0, newest_page)
            .await
            .unwrap();

        assert_eq!(
            prompts_and_boundaries(&service, &binding).await,
            [
                "Prompt 1",
                "boundary:provider_transcript_gap",
                "Prompt 4",
                "Prompt 5"
            ]
        );
        let gap = gap_offsets(&service, &binding).await;
        assert_eq!(gap, (starts[1] as i64, starts[3] as i64));
        assert_eq!(
            gap_page(&home, gap),
            ["Prompt 2", "Answer 2", "Prompt 3", "Answer 3"]
        );
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    /// Codex reports the refusing limit's windows just before the turn fails,
    /// without a thread. The failed turn keeps the full window's reset as the
    /// evidence backend recovery waits for, before its failure row; the next
    /// turn starts without that reading.
    #[tokio::test]
    async fn a_limited_turn_keeps_the_reset_of_the_window_reported_full() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, _requests) = paged_thread_server(&socket_path, THREAD_PAGES);
        let (bridge, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;
        let notify = |method: &'static str, params: Value| JsonRpcSocketIncomingV1 {
            sequence: 1,
            method: method.into(),
            id: None,
            params,
        };
        let limits = |used: u32, resets_at: i64| {
            json!({ "rateLimits": {
                "limitId": "codex", "limitName": null,
                "primary": { "usedPercent": used, "windowDurationMins": 300,
                    "resetsAt": resets_at },
                "secondary": { "usedPercent": 40, "windowDurationMins": 10080,
                    "resetsAt": 1_900_000_000 },
                "credits": null, "planType": "plus",
            }})
        };
        let failed = |turn: &str| {
            json!({ "threadId": "thread-history", "turn": {
                "id": turn, "status": "failed", "items": [],
                "error": { "message": "You've hit your usage limit.",
                    "codexErrorInfo": "usageLimitExceeded" },
            }})
        };
        for (number, reports) in [
            (
                1,
                vec![limits(100, 1_800_000_000), limits(30, 1_700_000_000)],
            ),
            (2, vec![]),
        ] {
            *bridge.active_turn.lock().await = Some(ActiveTurn {
                turn_id: AgentTurnIdV1::new(format!("chat-turn-{number}")).unwrap(),
                client_message_id: AgentClientMessageIdV1::new(format!("chat-message-{number}"))
                    .unwrap(),
                provider_turn_id: Some(format!("provider-turn-{number}")),
                limit_resets_at_ms: None,
            });
            for report in reports {
                bridge
                    .handle_incoming(notify("account/rateLimits/updated", report))
                    .await
                    .unwrap();
            }
            bridge
                .handle_incoming(notify(
                    "turn/completed",
                    failed(&format!("provider-turn-{number}")),
                ))
                .await
                .unwrap();
            // Live rows are named by the millisecond they were observed in.
            tokio::time::sleep(Duration::from_millis(2)).await;
        }

        let rows = timeline_rows(&service, &binding)
            .await
            .into_iter()
            .map(|row| {
                (
                    row.item.client_message_id.map(|id| id.as_str().to_owned()),
                    row.item.body,
                )
            })
            .collect::<Vec<_>>();
        let failure = AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            detail: Some("usage_limit".into()),
        };
        assert_eq!(
            rows,
            [
                (
                    Some("chat-message-1".into()),
                    AgentTimelineItemBodyV1::ProviderEvidence {
                        namespace: "provider.codex".into(),
                        kind: dure_app::AGENT_USAGE_LIMIT_RESET_EVIDENCE_KIND_V1.into(),
                        value: json!({ "resetsAtMs": 1_800_000_000_000_i64 }),
                    },
                ),
                (Some("chat-message-1".into()), failure.clone()),
                (Some("chat-message-2".into()), failure),
            ]
        );
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    /// Codex 0.177.4 compacts by itself as a turn starts and says so with a
    /// `contextCompaction` item that holds no summary. It is the turn's
    /// summary row, set off automatically and with nothing to open.
    #[tokio::test]
    async fn a_compaction_is_a_summary_row_in_its_turn() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, _requests) = paged_thread_server(&socket_path, THREAD_PAGES);
        let (bridge, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;
        *bridge.active_turn.lock().await = Some(ActiveTurn {
            turn_id: AgentTurnIdV1::new("chat-turn-1").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("chat-message-1").unwrap(),
            provider_turn_id: Some("provider-turn-1".into()),
            limit_resets_at_ms: None,
        });
        // What Codex 0.177.4 sends, item for item.
        let compaction = |completed: Option<i64>| {
            json!({ "threadId": "thread-history", "turnId": "provider-turn-1", "item": {
                "type": "contextCompaction", "id": "01a27158-e833-7f10-97d3-7712de48d750",
                "startedAtMs": 1_797_197_981_747_i64, "completedAtMs": completed,
            }})
        };
        for (method, params) in [
            ("item/started", compaction(None)),
            ("item/completed", compaction(Some(1_797_197_981_760))),
        ] {
            bridge
                .handle_incoming(JsonRpcSocketIncomingV1 {
                    sequence: 1,
                    method: method.into(),
                    id: None,
                    params,
                })
                .await
                .unwrap();
            assert_eq!(
                bridge.compacting_since_ms().is_some(),
                method == "item/started"
            );
        }
        let rows = timeline_rows(&service, &binding)
            .await
            .into_iter()
            .map(|row| {
                (
                    row.item.turn_id.map(|id| id.as_str().to_owned()),
                    row.item.client_message_id.map(|id| id.as_str().to_owned()),
                    row.item.body,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            [(
                Some("chat-turn-1".into()),
                Some("chat-message-1".into()),
                AgentTimelineItemBodyV1::ProviderEvidence {
                    namespace: "provider.codex".into(),
                    kind: dure_app::AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1.into(),
                    value: json!({ "markdown": "", "trigger": "auto" }),
                },
            )]
        );
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    /// Turn 1 of `thread-history`: its prompt and, when given, its answer.
    fn answering_turn(status: &str, answer: Option<&str>) -> Value {
        let mut items = vec![json!({
            "type": "userMessage",
            "id": "history-user-1",
            "content": [{ "text": "Prompt 1" }],
        })];
        items.extend(
            answer.map(
                |text| json!({ "type": "agentMessage", "id": "history-answer-1", "text": text }),
            ),
        );
        json!({
            "id": "provider-turn-1",
            "status": status,
            "startedAt": 1,
            "completedAt": (status == "completed").then_some(2),
            "items": items,
        })
    }

    /// A notification about turn 1's answer.
    fn answer_event(method: &str, mut params: Value) -> JsonRpcSocketIncomingV1 {
        params["threadId"] = json!("thread-history");
        params["turnId"] = json!("provider-turn-1");
        JsonRpcSocketIncomingV1 {
            sequence: 1,
            method: method.into(),
            id: None,
            params,
        }
    }

    /// Leaves the start of `dure-message` in `dure-turn` with its answer lost:
    /// nobody knows whether Codex has it.
    async fn lose_a_start(
        temporary: &tempfile::TempDir,
        service: &Arc<AgentConversationService<crate::SqliteDomainStore>>,
        binding: &AgentInteractionBindingV1,
    ) {
        let intent = AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            runtime: binding.runtime.clone(),
            turn_id: AgentTurnIdV1::new("dure-turn").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("dure-message").unwrap(),
            input: "Prompt 1".into(),
            requested_at_ms: now_ms().unwrap(),
        };
        let (first, _incoming, _server) = refusing_codex(
            &crate::fixture_stream::endpoint(temporary.path(), "first.sock"),
            service,
            binding,
        )
        .await;
        let error = service.start_turn(&first, &intent, None).await.unwrap_err();
        let page = newest_page(service, binding).await;
        assert!(says_unconfirmed(&page), "{error:?} {:?}", page.rows);
        assert_eq!(turn_ends(&page), ["TurnFailed provider_error"]);
    }

    fn says_unconfirmed(page: &dure_app::AgentTimelinePageV1) -> bool {
        page.rows.iter().any(|row| {
            matches!(&row.item.body, AgentTimelineItemBodyV1::Error { code, .. }
                if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        })
    }

    /// Codex's turn 1 as its history names Dure's message in it.
    fn dure_turn(status: &str, answer: Option<&str>) -> Value {
        let mut turn = answering_turn(status, answer);
        turn["items"][0]["clientId"] = json!("dure-message");
        turn
    }

    fn turn_one_of(turn: &Value) -> Value {
        json!({ "thread": { "id": "thread-history", "turns": [turn] } })
    }

    /// Codex took the prompt and its answer was lost with the connection:
    /// nobody knows whether it has the message. The history the next
    /// attachment reads says what Codex did with it, and the turn reads as
    /// that one turn: ended as Codex ended it, or running until it does
    /// (#4817).
    #[tokio::test]
    async fn a_prompt_whose_answer_was_lost_goes_on_with_what_codex_recorded() {
        let failed = |error: Value| {
            let mut turn = dure_turn("failed", None);
            turn["error"] = error;
            turn
        };
        let mut tool = dure_turn("inProgress", None);
        tool["items"].as_array_mut().unwrap().push(json!({
            "type": "commandExecution", "id": "history-tool-1", "command": "ls",
            "status": "inProgress",
        }));
        let limit = json!({ "message": "limit", "codexErrorInfo": "usageLimitExceeded" });
        for (case, turn, end) in [
            (
                "completed",
                dure_turn("completed", Some("Answer 1")),
                Some("TurnCompleted"),
            ),
            (
                "interrupted",
                dure_turn("interrupted", None),
                Some("TurnCanceled"),
            ),
            ("limited", failed(limit), Some("TurnFailed usage_limit")),
            (
                "failed",
                failed(Value::Null),
                Some("TurnFailed provider_error"),
            ),
            ("text", dure_turn("inProgress", Some("Ans")), None),
            ("tool", tool, None),
            ("message", dure_turn("inProgress", None), None),
        ] {
            for replaced in [false, true] {
                let case = format!("{case}, replaced: {replaced}");
                let (temporary, service, binding) =
                    conversation_fixture("codex", "thread-history").await;
                lose_a_start(&temporary, &service, &binding).await;
                let binding = if replaced {
                    replace_runtime(&service, &binding, "codex-relaunched").await
                } else {
                    binding
                };
                let (codex, _incoming, _server) = refusing_codex(
                    &crate::fixture_stream::endpoint(temporary.path(), "next.sock"),
                    &service,
                    &binding,
                )
                .await;
                let window = codex
                    .reconcile_history(turn_one_of(&turn), 0)
                    .await
                    .unwrap();
                codex
                    .hydrate_active_turn(window.newest_turn())
                    .await
                    .unwrap();
                codex.record_session_ready(None).await.unwrap();

                let page = newest_page(&service, &binding).await;
                assert!(!says_unconfirmed(&page), "{case}: {:?}", page.rows);
                assert_eq!(turn_ends(&page), Vec::from_iter(end), "{case}");
                let prompts = page.rows.iter().filter(|row| {
                    matches!(&row.item.body, AgentTimelineItemBodyV1::Message { role, .. }
                        if *role == AgentTimelineMessageRoleV1::User)
                });
                assert_eq!(prompts.count(), 1, "{case}");
                let reason = |page: &dure_app::AgentTimelinePageV1| {
                    page.latest_failure
                        .as_ref()
                        .map(|failure| format!("TurnFailed {}", failure.reason.as_token()))
                };
                let running = page.active_turn.as_ref().map(|turn| turn.turn_id.as_str());
                match end {
                    Some(end) => {
                        assert_eq!(running, None, "{case}");
                        let failure = end.starts_with("TurnFailed").then(|| end.to_owned());
                        assert_eq!(reason(&page), failure, "{case}");
                        assert_eq!(told_failure(&page).is_some(), failure.is_some(), "{case}");
                    }
                    None => {
                        assert_eq!(running, Some("dure-turn"), "{case}");
                        assert_eq!(reason(&page), None, "{case}");
                        let mut done = turn.clone();
                        done["status"] = json!("failed");
                        done["error"] = json!({ "message": "limit",
                            "codexErrorInfo": "usageLimitExceeded" });
                        for item in done["items"].as_array_mut().unwrap() {
                            if item["type"] == "commandExecution" {
                                item["status"] = json!("completed");
                            }
                        }
                        codex
                            .handle_incoming(answer_event(
                                "turn/completed",
                                json!({ "turn": done }),
                            ))
                            .await
                            .unwrap();
                        let page = newest_page(&service, &binding).await;
                        assert_eq!(page.active_turn, None, "{case}");
                        assert_eq!(turn_ends(&page), ["TurnFailed usage_limit"], "{case}");
                        assert_eq!(
                            reason(&page).as_deref(),
                            Some("TurnFailed usage_limit"),
                            "{case}"
                        );
                        continue;
                    }
                }

                // Reading it again tells nothing twice: the one event that
                // says the history was read, and no other.
                let before = codex_cursor(&service, &binding).await;
                codex
                    .reconcile_history(turn_one_of(&turn), 0)
                    .await
                    .unwrap();
                assert_eq!(codex_cursor(&service, &binding).await, before + 1, "{case}");
                let again = newest_page(&service, &binding).await;
                assert_eq!(again.rows, page.rows, "{case}");
            }
        }
    }

    async fn codex_cursor(
        service: &AgentConversationService<crate::SqliteDomainStore>,
        binding: &AgentInteractionBindingV1,
    ) -> i64 {
        service
            .provider_cursor(&binding.interaction_session_id, &binding.runtime)
            .await
            .unwrap()
            .committed_through_sequence
    }

    /// The backend ended while it waited for Codex's answer to a start. The
    /// history its successor reads names the message, so nothing says that
    /// its delivery is not confirmed; a history without it changes nothing.
    #[tokio::test]
    async fn a_start_no_one_heard_of_is_confirmed_by_the_history_that_names_it() {
        for named in [true, false] {
            let (temporary, service, binding) =
                conversation_fixture("codex", "thread-history").await;
            let path = temporary.path().join("domain.sqlite");
            let store = crate::SqliteDomainStore::open(&path).await.unwrap();
            let intent = AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: AgentTurnIdV1::new("dure-turn").unwrap(),
                client_message_id: AgentClientMessageIdV1::new("dure-message").unwrap(),
                input: "Prompt 1".into(),
                requested_at_ms: now_ms().unwrap(),
            };
            store.record_agent_turn_intent(&intent, None).await.unwrap();
            let (codex, _incoming, _server) = refusing_codex(
                &crate::fixture_stream::endpoint(temporary.path(), "next.sock"),
                &service,
                &binding,
            )
            .await;
            let turn = if named {
                dure_turn("inProgress", None)
            } else {
                answering_turn("completed", None)
            };
            codex
                .reconcile_history(turn_one_of(&turn), 0)
                .await
                .unwrap();
            let effect = store
                .agent_input_effect(&binding.interaction_session_id, &intent.client_message_id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                effect.state == dure_app::AgentTurnEffectStateV1::Accepted,
                named
            );
        }
    }

    /// Codex names the message in an event before it answers the start.
    #[tokio::test]
    async fn an_event_that_names_an_unanswered_start_confirms_it() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let store = crate::SqliteDomainStore::open(temporary.path().join("domain.sqlite"))
            .await
            .unwrap();
        let intent = AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            runtime: binding.runtime.clone(),
            turn_id: AgentTurnIdV1::new("dure-turn").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("dure-message").unwrap(),
            input: "Prompt 1".into(),
            requested_at_ms: now_ms().unwrap(),
        };
        store.record_agent_turn_intent(&intent, None).await.unwrap();
        let (codex, _incoming, _server) = refusing_codex(
            &crate::fixture_stream::endpoint(temporary.path(), "codex.sock"),
            &service,
            &binding,
        )
        .await;
        codex
            .timeline_projection
            .lock()
            .await
            .unanswered
            .insert(intent.client_message_id.clone());
        *codex.active_turn.lock().await = Some(ActiveTurn {
            turn_id: intent.turn_id.clone(),
            client_message_id: intent.client_message_id.clone(),
            provider_turn_id: None,
            limit_resets_at_ms: None,
        });
        let before = codex_cursor(&service, &binding).await;
        for _ in 0..2 {
            codex
                .handle_incoming(answer_event(
                    "item/started",
                    json!({ "item": dure_turn("inProgress", None)["items"][0] }),
                ))
                .await
                .unwrap();
        }
        assert_eq!(codex_cursor(&service, &binding).await, before + 1);
        let effect = store
            .agent_input_effect(&binding.interaction_session_id, &intent.client_message_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(effect.state, dure_app::AgentTurnEffectStateV1::Accepted);
    }

    /// What a reattach in the middle of turn 1's answer stored (#2467): the
    /// part Codex had written ("Answer "), the same part again and the rest
    /// ("1"), on a live row that Codex's text "Answer 1" no longer extends.
    async fn store_diverged_answer(bridge: &CodexTimelineBridge<crate::SqliteDomainStore>) {
        let running = answering_turn("inProgress", None);
        bridge
            .reconcile_history(
                json!({ "thread": { "id": "thread-history", "turns": [running] } }),
                0,
            )
            .await
            .unwrap();
        bridge.hydrate_active_turn(Some(&running)).await.unwrap();
        for delta in ["Answer ", "Answer ", "1"] {
            bridge
                .handle_incoming(answer_event(
                    "item/agentMessage/delta",
                    json!({ "itemId": "history-answer-1", "delta": delta }),
                ))
                .await
                .unwrap();
        }
    }

    /// The timeline's finished assistant answers and its unfinished ones.
    async fn answers(
        service: &AgentConversationService<crate::SqliteDomainStore>,
        binding: &AgentInteractionBindingV1,
    ) -> (Vec<String>, Vec<String>) {
        let page = newest_page(service, binding).await;
        let finished = page
            .rows
            .iter()
            .filter_map(|row| match &row.item.body {
                AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::Assistant,
                    markdown,
                } => Some(markdown.clone()),
                _ => None,
            })
            .collect();
        let unfinished = page
            .live_text
            .iter()
            .map(|live| live.text.clone())
            .collect();
        (finished, unfinished)
    }

    /// An answer whose live text Codex's final text no longer extends
    /// finishes as Codex's text, instead of failing the event and dropping
    /// the connection (#2467).
    #[tokio::test]
    async fn a_diverged_answer_finishes_as_codex_recorded_it() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, _requests) = paged_thread_server(&socket_path, THREAD_PAGES);
        let (bridge, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;
        store_diverged_answer(&bridge).await;

        bridge
            .handle_incoming(answer_event(
                "item/completed",
                json!({ "item": {
                    "type": "agentMessage", "id": "history-answer-1", "text": "Answer 1",
                }}),
            ))
            .await
            .unwrap();

        assert_eq!(
            answers(&service, &binding).await,
            (vec!["Answer 1".to_owned()], Vec::new())
        );
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    /// A backend that takes over while turn 1 runs: attached to Codex's
    /// snapshot of the turn, which holds `items` after its prompt, as a page
    /// of turns or in the reply with the whole thread.
    async fn take_over(
        (folder, name): (&std::path::Path, &str),
        binding: &AgentInteractionBindingV1,
        service: &Arc<AgentConversationService<crate::SqliteDomainStore>>,
        paged: bool,
        items: &[Value],
    ) -> (StoreBridge, JsonRpcSocketIncoming) {
        let mut running = answering_turn("inProgress", None);
        running["items"]
            .as_array_mut()
            .unwrap()
            .extend_from_slice(items);
        let socket_path = crate::fixture_stream::endpoint(folder, name);
        let listener = LocalListener::bind(&socket_path).unwrap();
        let page = json!({ "data": [&running], "nextCursor": null });
        tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.unwrap();
            while let Some(Ok(Message::Text(source))) = socket.next().await {
                let request: Value = serde_json::from_str(&source).unwrap();
                assert_eq!(request["method"], "thread/turns/list");
                let reply = json!({ "id": request["id"], "result": page });
                let reply = Message::Text(reply.to_string().into());
                socket.send(reply).await.unwrap();
            }
        });
        let (bridge, incoming) = paged_bridge(&socket_path, binding, service, None).await;
        let resumed = if paged {
            paged_resume()
        } else {
            json!({ "thread": { "id": "thread-history", "turns": [&running] } })
        };
        bridge.reconcile_history(resumed, 0).await.unwrap();
        bridge.hydrate_active_turn(Some(&running)).await.unwrap();
        (bridge, incoming)
    }

    type StoreBridge = CodexTimelineBridge<crate::SqliteDomainStore>;

    fn answer(id: &str, text: &str) -> Value {
        json!({ "type": "agentMessage", "id": id, "text": text })
    }

    fn command(id: &str, status: &str) -> Value {
        json!({ "type": "commandExecution", "id": id, "status": status, "command": "ls" })
    }

    async fn tell(bridge: &StoreBridge, method: &str, params: Value) {
        bridge
            .handle_incoming(answer_event(method, params))
            .await
            .unwrap();
    }

    async fn stream(bridge: &StoreBridge, id: &str, delta: &str) {
        let params = json!({ "itemId": id, "delta": delta });
        tell(bridge, "item/agentMessage/delta", params).await;
    }

    async fn end_turn(bridge: &StoreBridge) {
        let turn = json!({ "id": "provider-turn-1", "status": "completed", "items": [] });
        tell(bridge, "turn/completed", json!({ "turn": turn })).await;
    }

    #[tokio::test]
    async fn context_usage_keeps_only_the_last_window_of_this_turn() {
        for (compact, window, expected) in [
            (true, None, vec![]),
            (false, Some(0), vec![]),
            (false, None, vec![]),
            (false, Some(200_000), vec![124_000]),
            (true, Some(200_000), vec![124_000]),
        ] {
            let (dir, service, binding) = conversation_fixture("codex", "thread-history").await;
            let (bridge, _incoming) =
                take_over((dir.path(), "ctx.sock"), &binding, &service, true, &[]).await;
            let update = "thread/tokenUsage/updated";
            let usage = |tokens, capacity: Option<u64>| {
                json!({"tokenUsage": {
                    "total": {"totalTokens": 950_000}, "last": {"totalTokens": tokens},
                    "modelContextWindow": capacity,
                }})
            };
            let readings = |rows: Vec<AgentTimelineRowV1>| {
                rows.into_iter()
                    .filter_map(|row| match row.item.body {
                        AgentTimelineItemBodyV1::ProviderEvidence {
                            namespace,
                            kind,
                            value,
                        } if namespace == "provider.codex" && kind == "context_usage" => {
                            Some(value)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            for n in 1..100 {
                tell(&bridge, update, usage(n, Some(200_000))).await;
            }
            if compact {
                tell(
                    &bridge,
                    "item/completed",
                    json!({"item": {"type":"contextCompaction", "id":"compact"}}),
                )
                .await;
            }
            if !compact || window.is_some() {
                tell(&bridge, update, usage(124_000, window)).await;
            }
            for field in ["threadId", "turnId"] {
                let mut foreign = answer_event(update, usage(3, Some(40)));
                foreign.params[field] = json!("other");
                bridge.handle_incoming(foreign).await.unwrap();
            }
            assert!(readings(timeline_rows(&service, &binding).await).is_empty());
            end_turn(&bridge).await;
            assert_eq!(
                readings(timeline_rows(&service, &binding).await),
                expected
                    .iter()
                    .map(|n| json!({"usedTokens": n, "capacityTokens": 200_000}))
                    .collect::<Vec<_>>()
            );
        }
    }

    #[tokio::test]
    async fn context_usage_on_failed_or_interrupted_turns_requires_a_report() {
        for (status, reported) in [("failed", true), ("interrupted", true), ("failed", false)] {
            let (dir, service, binding) = conversation_fixture("codex", "thread-history").await;
            let (bridge, _incoming) =
                take_over((dir.path(), "ctx.sock"), &binding, &service, true, &[]).await;
            if reported {
                for tokens in [1, 45_000] {
                    tell(
                        &bridge,
                        "thread/tokenUsage/updated",
                        json!({"tokenUsage": {
                            "last": {"totalTokens": tokens}, "modelContextWindow": 200_000,
                        }}),
                    )
                    .await;
                }
            }
            let turn = json!({"id":"provider-turn-1", "status":status, "items":[]});
            tell(&bridge, "turn/completed", json!({"turn": turn})).await;
            let readings = timeline_rows(&service, &binding)
                .await
                .into_iter()
                .filter_map(|row| match row.item.body {
                    AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. }
                        if kind == "context_usage" =>
                    {
                        Some(value)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                readings,
                if reported {
                    vec![json!({"usedTokens":45_000,"capacityTokens":200_000})]
                } else {
                    vec![]
                },
                "{status}"
            );
        }
    }

    #[tokio::test]
    async fn context_usage_recomputed_inside_compaction_follows_the_summary_once() {
        let (dir, service, binding) = conversation_fixture("codex", "thread-history").await;
        let (bridge, _incoming) =
            take_over((dir.path(), "ctx.sock"), &binding, &service, true, &[]).await;
        let compact = json!({"item": {"type":"contextCompaction", "id":"summary"}});
        tell(&bridge, "item/started", compact.clone()).await;
        let update = "thread/tokenUsage/updated";
        let usage = |tokens| {
            json!({"tokenUsage": {
                "last": {"totalTokens": tokens}, "modelContextWindow": 200_000,
            }})
        };
        tell(&bridge, update, usage(10_000)).await;
        tell(&bridge, "item/completed", compact).await;
        tell(&bridge, update, usage(12_000)).await;
        end_turn(&bridge).await;
        let rows = timeline_rows(&service, &binding).await;
        let evidence = rows
            .iter()
            .filter_map(|row| match &row.item.body {
                AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. } => {
                    Some((kind.as_str(), value["usedTokens"].as_u64()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            evidence,
            [
                ("conversation_summary", None),
                ("context_usage", Some(10_000)),
                ("context_usage", Some(12_000))
            ]
        );
    }

    /// The answers and ended commands of the timeline, in order.
    async fn told(
        service: &AgentConversationService<crate::SqliteDomainStore>,
        binding: &AgentInteractionBindingV1,
    ) -> Vec<String> {
        timeline_rows(service, binding)
            .await
            .into_iter()
            .filter_map(|row| match row.item.body {
                AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::Assistant,
                    markdown,
                } => Some(markdown),
                AgentTimelineItemBodyV1::Tool {
                    tool_call_id,
                    state: AgentTimelineToolStateV1::Completed,
                    ..
                } => Some(tool_call_id),
                _ => None,
            })
            .collect()
    }

    /// A backend that ended with part of an answer not stored leaves a hole
    /// in the middle of it, as the next one stores what streams on. The
    /// finished answer is Codex's whole text (#3664), unless that is too
    /// large for the timeline. Before, it kept the hole and looked whole.
    #[tokio::test]
    async fn an_answer_with_a_part_not_stored_at_a_backends_end_finishes_whole() {
        let too_large = format!("one two {}", "x".repeat(MAX_AGENT_TIMELINE_TEXT_BYTES_V1));
        for (recorded, finished) in [
            ("one two three four five six", "one two three four five six"),
            (too_large.as_str(), "one two five six"),
        ] {
            let (temporary, service, binding) =
                conversation_fixture("codex", "thread-history").await;
            let folder = temporary.path();
            let (ending, incoming) =
                take_over((folder, "a.sock"), &binding, &service, true, &[]).await;
            stream(&ending, "answer", "one two ").await;
            // "three four " reached this backend, which ended before storing it.
            drop((ending, incoming));

            let (next, _incoming) =
                take_over((folder, "b.sock"), &binding, &service, true, &[]).await;
            stream(&next, "answer", "five six").await;
            let item = json!({ "item": answer("answer", recorded) });
            tell(&next, "item/completed", item).await;

            assert_eq!(
                answers(&service, &binding).await,
                (vec![finished.to_owned()], Vec::new())
            );
        }
    }

    /// The messages not stored can be the ones that ended an answer. Codex
    /// doesn't send them again, but its snapshot of the turn holds the
    /// answers, which keep their places in it (#3664). Before, they went away
    /// as the turn ended.
    #[tokio::test]
    async fn answers_whose_ends_were_not_stored_stay_in_their_places() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let folder = temporary.path();
        let (ending, incoming) = take_over((folder, "a.sock"), &binding, &service, true, &[]).await;
        stream(&ending, "first", "I look ").await;
        // The rest up to the end of the second answer isn't stored.
        drop((ending, incoming));

        let held = [
            answer("first", "I look first."),
            command("command-1", "completed"),
            answer("second", "Then I fix it."),
        ];
        let (next, _incoming) =
            take_over((folder, "b.sock"), &binding, &service, true, &held).await;
        for (method, status) in [
            ("item/started", "inProgress"),
            ("item/completed", "completed"),
        ] {
            tell(
                &next,
                method,
                json!({ "item": command("command-2", status) }),
            )
            .await;
        }
        let done = json!({ "item": answer("last", "Done.") });
        tell(&next, "item/completed", done).await;
        end_turn(&next).await;

        assert_eq!(
            told(&service, &binding).await,
            [
                "I look first.",
                "command-1",
                "Then I fix it.",
                "command-2",
                "Done."
            ]
        );
    }

    /// A reply with the whole thread can end with an answer Codex still
    /// writes. It goes on until Codex ends it, whatever the connection driver
    /// kept of the turn's earlier items.
    #[tokio::test]
    async fn a_half_written_answer_of_the_snapshot_goes_on() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let held = [
            command("command-1", "completed"),
            answer("answer", "one two "),
        ];
        let (next, _incoming) = take_over(
            (temporary.path(), "a.sock"),
            &binding,
            &service,
            false,
            &held,
        )
        .await;
        for (method, status) in [
            ("item/started", "inProgress"),
            ("item/completed", "completed"),
        ] {
            tell(
                &next,
                method,
                json!({ "item": command("command-1", status) }),
            )
            .await;
        }
        stream(&next, "answer", "three").await;
        assert_eq!(
            answers(&service, &binding).await,
            (Vec::new(), vec!["one two three".to_owned()])
        );
        let whole = json!({ "item": answer("answer", "one two three") });
        tell(&next, "item/completed", whole).await;
        end_turn(&next).await;

        assert_eq!(
            told(&service, &binding).await,
            ["command-1", "one two three"]
        );
    }

    /// A draft Codex gave up takes the place of the answer written instead
    /// when a snapshot is matched by position. It isn't that answer, and goes
    /// as the turn ends (#3571).
    #[tokio::test]
    async fn a_draft_given_up_before_a_takeover_does_not_repeat_the_answer_after_it() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let folder = temporary.path();
        let (ending, incoming) = take_over((folder, "a.sock"), &binding, &service, true, &[]).await;
        stream(&ending, "draft", "half a sen").await;
        drop((ending, incoming));

        let held = [answer("answer", "Done.")];
        let (next, _incoming) =
            take_over((folder, "b.sock"), &binding, &service, true, &held).await;
        // The connection driver kept these while no backend was attached.
        stream(&next, "answer", "Done.").await;
        tell(&next, "item/completed", json!({ "item": held[0] })).await;
        end_turn(&next).await;

        assert_eq!(
            answers(&service, &binding).await,
            (vec!["Done.".to_owned()], Vec::new())
        );
    }

    /// A command's input is kept once, on its ended row. Codex reporting the
    /// command again to a backend that attached since changes nothing.
    #[tokio::test]
    async fn an_ended_command_reported_again_after_a_reattach_keeps_its_input_once() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let running = answering_turn("inProgress", None);
        let command = |status: &str| {
            json!({ "item": {
                "type": "commandExecution", "id": "command-1", "status": status, "command": "ls",
            }})
        };
        for name in ["earlier.sock", "later.sock"] {
            let socket_path = crate::fixture_stream::endpoint(temporary.path(), name);
            let (server, _requests) = paged_thread_server(&socket_path, THREAD_PAGES);
            let (bridge, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;
            bridge
                .reconcile_history(
                    json!({ "thread": { "id": "thread-history", "turns": [&running] } }),
                    0,
                )
                .await
                .unwrap();
            bridge.hydrate_active_turn(Some(&running)).await.unwrap();
            for (method, status) in [
                ("item/started", "inProgress"),
                ("item/completed", "completed"),
            ] {
                bridge
                    .handle_incoming(answer_event(method, command(status)))
                    .await
                    .unwrap();
            }
            let commands: Vec<_> = newest_page(&service, &binding)
                .await
                .rows
                .into_iter()
                .filter_map(|row| match row.item.body {
                    AgentTimelineItemBodyV1::Tool { state, input, .. } => {
                        Some((state, input.map(|input| input["command"].clone())))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                commands,
                [
                    (AgentTimelineToolStateV1::Running, None),
                    (AgentTimelineToolStateV1::Completed, Some(json!("ls"))),
                ],
                "{name}"
            );
            drop((bridge, incoming));
            server.abort();
        }
    }

    /// A reattach to a conversation holding such an answer still opens
    /// (#2467): while the turn runs the answer stays as it was shown, and
    /// once Codex's snapshot holds the finished turn it finishes as Codex's.
    #[tokio::test]
    async fn a_reattach_keeps_a_diverged_answer_until_its_turn_ended() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let attach = |name: &str| {
            let socket_path = crate::fixture_stream::endpoint(temporary.path(), name);
            let (server, _requests) = paged_thread_server(&socket_path, THREAD_PAGES);
            (socket_path, server)
        };
        let (socket_path, earlier_server) = attach("earlier.sock");
        let (earlier, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;
        store_diverged_answer(&earlier).await;
        drop((earlier, incoming));

        let (socket_path, running_server) = attach("running.sock");
        let (running, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;
        running
            .reconcile_history(
                json!({ "thread": { "id": "thread-history", "turns": [
                    answering_turn("inProgress", Some("Answer 1")),
                ]}}),
                0,
            )
            .await
            .unwrap();
        assert_eq!(
            answers(&service, &binding).await,
            (Vec::new(), vec!["Answer Answer 1".to_owned()])
        );
        drop((running, incoming));

        let (socket_path, finished_server) = attach("finished.sock");
        let (finished, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;
        finished
            .reconcile_history(
                json!({ "thread": { "id": "thread-history", "turns": [
                    answering_turn("completed", Some("Answer 1")),
                ]}}),
                0,
            )
            .await
            .unwrap();
        assert_eq!(
            answers(&service, &binding).await,
            (vec!["Answer 1".to_owned()], Vec::new())
        );
        drop((finished, incoming));
        for server in [earlier_server, running_server, finished_server] {
            server.abort();
        }
    }

    /// Codex 0.128.0 reports a running turn without the clientId of its user
    /// message (#2583). A backend that attaches in the middle of a Chat's
    /// turn resumes that turn, which its rows name by the provider turn, and
    /// the answer streams on under the Chat's ids. Before, it took the turn
    /// for one of Codex's own: the next delta conflicted with the text the
    /// Chat had streamed, and the backend stopped Codex.
    #[tokio::test]
    async fn a_reattach_resumes_the_chat_turn_codex_reports_without_its_client_id() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let attach = |name: &str| {
            let socket_path = crate::fixture_stream::endpoint(temporary.path(), name);
            let (server, _requests) = paged_thread_server(&socket_path, THREAD_PAGES);
            (socket_path, server)
        };
        let delta = |text: &str| {
            answer_event(
                "item/agentMessage/delta",
                json!({ "itemId": "history-answer-1", "delta": text }),
            )
        };
        // The leaving backend runs the Chat's turn and streams part of it.
        let (socket_path, earlier_server) = attach("earlier.sock");
        let (earlier, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;
        *earlier.active_turn.lock().await = Some(ActiveTurn {
            turn_id: AgentTurnIdV1::new("chat-turn-1").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("chat-message-1").unwrap(),
            provider_turn_id: Some("provider-turn-1".into()),
            limit_resets_at_ms: None,
        });
        earlier
            .handle_incoming(JsonRpcSocketIncomingV1 {
                sequence: 1,
                method: "turn/started".into(),
                id: None,
                params: json!({ "threadId": "thread-history", "turn": {
                    "id": "provider-turn-1", "status": "inProgress", "items": [] } }),
            })
            .await
            .unwrap();
        earlier.handle_incoming(delta("Answer ")).await.unwrap();
        drop((earlier, incoming));

        // The next backend attaches while it runs, as 0.128.0 reports it.
        let (socket_path, running_server) = attach("running.sock");
        let (running, incoming) = paged_bridge(&socket_path, &binding, &service, None).await;
        let turn = answering_turn("inProgress", None);
        running
            .reconcile_history(
                json!({ "thread": { "id": "thread-history", "turns": [turn.clone()] } }),
                0,
            )
            .await
            .unwrap();
        running.hydrate_active_turn(Some(&turn)).await.unwrap();
        running.handle_incoming(delta("1")).await.unwrap();

        let page = newest_page(&service, &binding).await;
        let turns = page
            .rows
            .iter()
            .filter(|row| matches!(row.item.body, AgentTimelineItemBodyV1::Lifecycle { .. }))
            .filter_map(|row| {
                row.item
                    .turn_id
                    .as_ref()
                    .map(|turn| turn.as_str().to_owned())
            })
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            turns,
            std::collections::BTreeSet::from(["chat-turn-1".to_owned()])
        );
        assert_eq!(
            page.live_text
                .iter()
                .map(|live| (
                    live.turn_id.as_ref().map(|turn| turn.as_str()),
                    live.text.as_str()
                ))
                .collect::<Vec<_>>(),
            [(Some("chat-turn-1"), "Answer 1")]
        );
        drop((running, incoming));
        for server in [earlier_server, running_server] {
            server.abort();
        }
    }

    /// A timeline whose newest turn was stored before a turn's rows kept its
    /// provider turn cannot say where its held turns end, so its gap stays
    /// at no place rather than paging over held turns.
    #[tokio::test]
    async fn held_turns_that_do_not_name_their_provider_turn_keep_the_gap_unplaced() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let home = temporary.path().join("codex-home");
        rollout_home(&home, 1..=5);
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let (server, _requests) = paged_thread_server(&socket_path, THREAD_PAGES);
        let (bridge, incoming) = paged_bridge(&socket_path, &binding, &service, Some(home)).await;
        bridge
            .reconcile_history(
                json!({
                    "thread": { "id": "thread-history", "turns": [history_turn(1)] },
                }),
                0,
            )
            .await
            .unwrap();
        // A later Chat turn, stored before its rows named the provider turn.
        bridge
            .commit(
                "turn/completed",
                &json!({ "threadId": "thread-history", "stored": "before" }),
                vec![AgentTimelineMutationV1::Append {
                    item: bridge
                        .item(
                            "turn-completed",
                            AgentTimelineItemBodyV1::Lifecycle {
                                state: AgentTimelineLifecycleStateV1::TurnCompleted,
                                detail: None,
                            },
                            Some(AgentTurnIdV1::new("chat-turn-2").unwrap()),
                            Some(AgentClientMessageIdV1::new("chat-message-2").unwrap()),
                            None,
                            2,
                        )
                        .unwrap(),
                }],
            )
            .await
            .unwrap();

        let newest_page = encoded_len(&history_turn(5)) + encoded_len(&history_turn(4));
        bridge
            .reconcile_history_within(paged_resume(), 0, newest_page)
            .await
            .unwrap();

        assert_eq!(
            prompts_and_boundaries(&service, &binding).await,
            [
                "Prompt 1",
                "boundary:provider_history_truncated",
                "Prompt 4",
                "Prompt 5"
            ]
        );
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    #[tokio::test]
    async fn steering_targets_the_active_provider_turn_without_replacing_its_identity() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).unwrap();
        let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.unwrap();
            while let Some(Ok(Message::Text(source))) = socket.next().await {
                let request: Value = serde_json::from_str(&source).unwrap();
                let response = match request["method"].as_str().unwrap() {
                    "turn/start" => json!({"result": {"turn": {"id": "provider-turn"}}}),
                    "turn/steer" if request["params"]["input"][0]["text"] == "rejected" => {
                        json!({"error": {"code": -32000, "message": "turn changed"}})
                    }
                    "turn/steer" => json!({"result": {"turnId": "provider-turn"}}),
                    method => panic!("unexpected provider request {method}"),
                };
                let mut response = response;
                response["id"] = request["id"].clone();
                sent.send(request).unwrap();
                socket
                    .send(Message::Text(response.to_string().into()))
                    .await
                    .unwrap();
            }
        });
        let (client, incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .unwrap();
        let bridge = CodexTimelineBridge::new(
            binding.clone(),
            client,
            "thread-history".into(),
            PathBuf::new(),
            None,
            ProviderTurnSettings::new(ProviderPermissionModeV1::AutoEdit, None, None),
            service,
        )
        .await
        .unwrap();
        let initial = AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            runtime: binding.runtime.clone(),
            turn_id: AgentTurnIdV1::new("common-turn").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("initial-message").unwrap(),
            input: "start".into(),
            requested_at_ms: 1,
        };
        assert_eq!(
            bridge
                .steer_turn(&binding, &initial)
                .await
                .unwrap_err()
                .code,
            "turn_not_active"
        );
        bridge.start_turn(&binding, &initial).await.unwrap();
        assert_eq!(received.recv().await.unwrap()["method"], "turn/start");
        let mut steering = initial.clone();
        steering.client_message_id = AgentClientMessageIdV1::new("additional-message").unwrap();
        steering.input = "also make the handoff".into();
        let mut stale_binding = binding.clone();
        stale_binding.runtime.provider_epoch = "replaced".into();
        assert_eq!(
            bridge
                .steer_turn(&stale_binding, &steering)
                .await
                .unwrap_err()
                .code,
            "stale_runtime"
        );
        let mut stale_turn = steering.clone();
        stale_turn.turn_id = AgentTurnIdV1::new("old-turn").unwrap();
        assert_eq!(
            bridge
                .steer_turn(&binding, &stale_turn)
                .await
                .unwrap_err()
                .code,
            "stale_turn"
        );
        assert!(
            received.try_recv().is_err(),
            "stale identities cannot address another provider turn"
        );
        assert_eq!(
            bridge.steer_turn(&binding, &steering).await.unwrap(),
            json!({"turnId": "provider-turn"})
        );
        let request = received.recv().await.unwrap();
        assert_eq!(request["method"], "turn/steer");
        assert_eq!(
            request["params"],
            json!({
                "threadId": "thread-history", "expectedTurnId": "provider-turn",
                "clientUserMessageId": "additional-message",
                "input": [{"type": "text", "text": "also make the handoff", "text_elements": []}],
            })
        );
        steering.input = "rejected".into();
        assert_eq!(
            bridge
                .steer_turn(&binding, &steering)
                .await
                .unwrap_err()
                .detail,
            "turn changed"
        );
        assert_eq!(received.recv().await.unwrap()["method"], "turn/steer");
        assert!(
            received.try_recv().is_err(),
            "a rejected steering request must not start or replay a turn"
        );
        let active = bridge.active_turn.lock().await.clone().unwrap();
        assert_eq!(active.turn_id, initial.turn_id);
        assert_eq!(active.client_message_id, initial.client_message_id);
        assert_eq!(active.provider_turn_id.as_deref(), Some("provider-turn"));
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    /// A steer Codex read and never answered may have reached it, and the
    /// bridge says so. One that Codex refused, or that never left, is a
    /// refusal (#4301).
    #[tokio::test]
    async fn a_steer_codex_never_answered_says_so() {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).unwrap();
        let server = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.unwrap();
            while let Some(Ok(Message::Text(source))) = socket.next().await {
                let request: Value = serde_json::from_str(&source).unwrap();
                let mut response = match request["method"].as_str().unwrap() {
                    "turn/start" => json!({"result": {"turn": {"id": "provider-turn"}}}),
                    "turn/steer" if request["params"]["input"][0]["text"] == "refused" => {
                        json!({"error": {"code": -32000, "message": "turn changed"}})
                    }
                    // Read, and never answered: the connection ends instead.
                    "turn/steer" => return,
                    method => panic!("unexpected provider request {method}"),
                };
                response["id"] = request["id"].clone();
                socket
                    .send(Message::Text(response.to_string().into()))
                    .await
                    .unwrap();
            }
        });
        let (client, incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .unwrap();
        let bridge = CodexTimelineBridge::new(
            binding.clone(),
            client,
            "thread-history".into(),
            PathBuf::new(),
            None,
            ProviderTurnSettings::new(ProviderPermissionModeV1::AutoEdit, None, None),
            service,
        )
        .await
        .unwrap();
        let start = AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            runtime: binding.runtime.clone(),
            turn_id: AgentTurnIdV1::new("common-turn").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("initial-message").unwrap(),
            input: "start".into(),
            requested_at_ms: 1,
        };
        bridge.start_turn(&binding, &start).await.unwrap();
        let mut steer = start.clone();
        steer.client_message_id = AgentClientMessageIdV1::new("additional-message").unwrap();

        steer.input = "refused".into();
        let refused = bridge.steer_turn(&binding, &steer).await.unwrap_err();
        assert_eq!(refused.code, "codex_app_server_request_failed_-32000");

        steer.input = "and the summary".into();
        let unanswered = bridge.steer_turn(&binding, &steer).await.unwrap_err();
        assert_eq!(
            unanswered.code,
            crate::agent_conversation::STEER_UNANSWERED,
            "{unanswered:?}"
        );
        server.await.unwrap();

        // The connection is gone: this one never left.
        let not_sent = bridge.steer_turn(&binding, &steer).await.unwrap_err();
        assert_eq!(
            not_sent.code, "codex_app_server_connection_closed",
            "{not_sent:?}"
        );
        drop(bridge);
        drop(incoming);
    }

    /// A pick of a Codex Chat's model and effort starts its next turn, which
    /// says so as it starts, and what Codex ran that turn at is recorded at
    /// its end (#2718): from its rollout's `turn_context` when it should have
    /// run a pick Codex hadn't confirmed, else again as last confirmed, so the
    /// newest stays near the timeline's end.
    #[tokio::test]
    async fn a_pick_starts_the_next_turn_and_what_codex_runs_is_recorded() {
        use std::io::Write as _;

        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).unwrap();
        let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.unwrap();
            let mut turns = 0;
            while let Some(Ok(Message::Text(source))) = socket.next().await {
                let request: Value = serde_json::from_str(&source).unwrap();
                assert_eq!(request["method"], "turn/start");
                turns += 1;
                let response = json!({"id": request["id"].clone(),
                    "result": {"turn": {"id": format!("provider-turn-{turns}")}}});
                sent.send(request).unwrap();
                socket
                    .send(Message::Text(response.to_string().into()))
                    .await
                    .unwrap();
            }
        });
        // Codex records what each turn runs at in its rollout, by the turn's end.
        let home = temporary.path().join("codex-home");
        let day = home.join("sessions/2026/12/20");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(
            day.join("rollout-2026-12-20T00-00-00-thread-history.jsonl"),
            format!(
                "{}\n{}\n",
                json!({ "type": "session_meta", "payload": { "id": "thread-history" } }),
                json!({ "type": "turn_context",
                    "payload": { "model": "gpt-5.5", "effort": "low" } }),
            ),
        )
        .unwrap();
        let (client, incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .unwrap();
        let picked = |model: &str, effort: &str| {
            ProviderTurnSettings::new(
                ProviderPermissionModeV1::Default,
                Some(dure_app::AgentSpawnModelSelectionV1::parse(model).unwrap()),
                Some(dure_app::AgentSpawnEffortSelectionV1::parse(effort).unwrap()),
            )
        };
        let bridge = CodexTimelineBridge::new(
            binding.clone(),
            client,
            "thread-history".into(),
            PathBuf::new(),
            Some(home),
            picked("gpt-5.5", "low"),
            Arc::clone(&service),
        )
        .await
        .unwrap();
        let notify = |method: &'static str, params: Value| JsonRpcSocketIncomingV1 {
            sequence: 1,
            method: method.into(),
            id: None,
            params,
        };
        let completed = |turn: &str| {
            json!({ "threadId": "thread-history",
                "turn": { "id": turn, "status": "completed", "items": [] } })
        };
        let started = |turn: &str| json!({ "threadId": "thread-history", "turn": { "id": turn } });
        let turn = |number: u32| AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            runtime: binding.runtime.clone(),
            turn_id: AgentTurnIdV1::new(format!("chat-turn-{number}")).unwrap(),
            client_message_id: AgentClientMessageIdV1::new(format!("chat-message-{number}"))
                .unwrap(),
            input: "go on".into(),
            requested_at_ms: 1,
        };

        bridge.start_turn(&binding, &turn(1)).await.unwrap();
        let first = received.recv().await.unwrap();
        assert_eq!(
            (&first["params"]["model"], &first["params"]["effort"]),
            (&json!("gpt-5.5"), &json!("low"))
        );
        bridge
            .handle_incoming(notify("turn/completed", completed("provider-turn-1")))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;

        bridge.set_turn_settings(&picked("gpt-5.4", "high"));
        bridge.start_turn(&binding, &turn(2)).await.unwrap();
        let second = received.recv().await.unwrap();
        assert_eq!(
            (&second["params"]["model"], &second["params"]["effort"]),
            (&json!("gpt-5.4"), &json!("high"))
        );
        // The turn that carries the pick says so as it starts.
        bridge
            .handle_incoming(notify("turn/started", started("provider-turn-2")))
            .await
            .unwrap();
        let mut rollout = std::fs::OpenOptions::new()
            .append(true)
            .open(day.join("rollout-2026-12-20T00-00-00-thread-history.jsonl"))
            .unwrap();
        writeln!(
            rollout,
            "{}",
            json!({ "type": "turn_context",
                "payload": { "model": "gpt-5.4", "effort": "high" } })
        )
        .unwrap();
        bridge
            .handle_incoming(notify("turn/completed", completed("provider-turn-2")))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
        // A turn with no pick between: nothing waits as it starts, and at
        // its end what Codex last ran, again.
        bridge.start_turn(&binding, &turn(3)).await.unwrap();
        received.recv().await.unwrap();
        bridge
            .handle_incoming(notify("turn/started", started("provider-turn-3")))
            .await
            .unwrap();
        bridge
            .handle_incoming(notify("turn/completed", completed("provider-turn-3")))
            .await
            .unwrap();

        let recorded = timeline_rows(&service, &binding)
            .await
            .into_iter()
            .filter_map(|row| match row.item.body {
                AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. }
                    if kind == "turn_settings" =>
                {
                    Some(value)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            recorded,
            [
                json!({ "phase": "ran", "model": "gpt-5.5", "effort": "low" }),
                json!({ "phase": "started", "model": "gpt-5.4", "effort": "high" }),
                json!({ "phase": "ran", "model": "gpt-5.4", "effort": "high" }),
                json!({ "phase": "ran", "model": "gpt-5.4", "effort": "high" }),
            ]
        );
        drop(bridge);
        drop(incoming);
        server.abort();
    }

    /// Codex asks for a connector that needs its person (#2712). The request
    /// waits as a question, so the agent reads as needing input, and each
    /// answer reaches Codex, so its turn goes on either way.
    #[tokio::test]
    async fn a_connector_to_reconnect_waits_for_the_person_and_either_answer_reaches_codex() {
        connector_answers(false).await;
    }

    #[tokio::test]
    async fn a_late_permission_confirmation_still_closes_the_card() {
        connector_answers(true).await;
    }

    async fn connector_answers(late: bool) {
        let (temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let socket_path = crate::fixture_stream::endpoint(temporary.path(), "app.sock");
        let listener = LocalListener::bind(&socket_path).unwrap();
        let (answered, mut answers) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            let stream = crate::fixture_stream::accepted(&listener).await;
            let mut socket = accept_async(stream).await.unwrap();
            let ask = |id: u64| {
                json!({ "id": id, "method": "mcpServer/elicitation/request", "params": {
                    "threadId": "thread-history", "turnId": "provider-turn",
                    "serverName": "codex_apps", "environmentId": null, "mode": "url",
                    "message": "Reconnect GitHub on ChatGPT to restore access for this request.",
                    "url": "https://chatgpt.com/apps/github/connector_1",
                    "elicitationId": format!("codex_apps_auth_{id}"),
                    "_meta": { "_codex_apps": { "connector_auth_failure": {
                        "is_auth_failure": true, "connector_id": "connector_1",
                        "connector_name": "GitHub", "auth_reason": "reauthentication_required",
                    }}},
                }})
            };
            while let Some(Ok(Message::Text(source))) = socket.next().await {
                let said: Value = serde_json::from_str(&source).unwrap();
                let replies = if said["method"] == "turn/start" {
                    vec![
                        json!({ "id": said["id"], "result": { "turn": { "id": "provider-turn" } } }),
                        ask(1),
                    ]
                } else {
                    if late {
                        tokio::time::pause();
                        tokio::time::advance(Duration::from_secs(31)).await;
                        tokio::task::yield_now().await;
                        tokio::time::resume();
                    }
                    answered.send(said.clone()).unwrap();
                    let resolved = json!({ "method": "serverRequest/resolved", "params": {
                        "threadId": "thread-history", "requestId": said["id"],
                    }});
                    if said["id"] == 1 {
                        vec![resolved, ask(2)]
                    } else {
                        vec![resolved]
                    }
                };
                for reply in replies {
                    let reply = Message::Text(reply.to_string().into());
                    socket.send(reply).await.unwrap();
                }
            }
        });
        let (client, incoming) = JsonRpcSocketClient::connect(&socket_path, Default::default())
            .await
            .unwrap();
        let bridge = Arc::new(
            CodexTimelineBridge::new(
                binding.clone(),
                client,
                "thread-history".into(),
                PathBuf::new(),
                None,
                ProviderTurnSettings::new(ProviderPermissionModeV1::Default, None, None),
                Arc::clone(&service),
            )
            .await
            .unwrap(),
        );
        let handler = bridge.spawn(crate::json_rpc_socket_client::HandedOverIncoming {
            early: Vec::new(),
            incoming,
        });
        let turn = AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            runtime: binding.runtime.clone(),
            turn_id: AgentTurnIdV1::new("common-turn").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("initial-message").unwrap(),
            input: "open a pull request".into(),
            requested_at_ms: 1,
        };
        service
            .start_turn(bridge.as_ref(), &turn, None)
            .await
            .unwrap();

        let mut asked_before = None;
        for (decision, action) in [("allow", "accept"), ("deny", "decline")] {
            let pending = timeout(Duration::from_secs(5), async {
                loop {
                    let page = newest_page(&service, &binding).await;
                    let waiting = page.pending_requests.first().cloned();
                    if let Some(pending) = waiting.filter(|pending| {
                        Some(&pending.request.request_id) != asked_before.as_ref()
                    }) {
                        assert_eq!(
                            told_activity(&page),
                            json!({ "activity": "working", "attention": "input_required" })
                        );
                        break pending;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("Codex's request waits for the person");
            assert_eq!(pending.request.kind, AgentPendingRequestKindV1::Question);
            assert_eq!(pending.request.payload["reconnect"]["connector"], "GitHub");
            asked_before = Some(pending.request.request_id.clone());
            let answer = AgentPendingAnswerIntentV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                request_id: pending.request.request_id,
                client_message_id: pending.request.client_message_id,
                idempotency_key: format!("answer-{decision}"),
                answer: json!({ "decision": decision }),
                requested_at_ms: 2,
            };
            let receipt = service
                .answer_pending(bridge.as_ref(), &answer)
                .await
                .unwrap();
            if late {
                assert_eq!(
                    receipt.state,
                    dure_app::AgentPendingAnswerStateV1::Uncertain
                );
                timeout(Duration::from_secs(5), async {
                    while service
                        .answer_pending(bridge.as_ref(), &answer)
                        .await
                        .unwrap()
                        .state
                        != dure_app::AgentPendingAnswerStateV1::Succeeded
                    {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .unwrap();
            }
            let said = answers.recv().await.unwrap();
            assert_eq!(said["result"], json!({ "action": action }));
        }
        let page = newest_page(&service, &binding).await;
        assert!(page.pending_requests.is_empty());
        handler.abort();
        server.abort();
    }

    #[test]
    fn conversation_title_evidence_converges_to_the_newest_provider_title() {
        let mut projection = CodexTimelineProjection::default();
        assert!(!projection.adopt_conversation_title("   "));
        assert!(projection.adopt_conversation_title("Fix flaky pane recovery"));
        assert!(!projection.adopt_conversation_title("Fix flaky pane recovery"));
        assert!(!projection.adopt_conversation_title(""));
        assert!(projection.adopt_conversation_title("Ship steer support"));

        let draft = conversation_title_draft("thread-1", "Ship steer support", 42).unwrap();
        assert_eq!(draft.created_at_ms, 42);
        assert_eq!(
            draft.body,
            AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "provider.codex".into(),
                kind: "conversation_title".into(),
                value: json!({ "title": "Ship steer support" }),
            }
        );

        // A reattach replays the stored evidence: absorbing it must converge
        // the projection so the same title is not appended again.
        let mut resumed = CodexTimelineProjection::default();
        resumed.absorb_row(&AgentTimelineRowV1 {
            cursor: AgentTimelineCursorV1 {
                epoch: AgentTimelineEpochV1::new("epoch-1").unwrap(),
                sequence: 7,
            },
            item: draft.clone(),
        });
        assert!(!resumed.adopt_conversation_title("Ship steer support"));
        assert!(resumed.adopt_conversation_title("A different title"));
    }

    /// A timeline can hold two rows for one provider turn: the Chat's own,
    /// and the extra row under Codex's ids that a reattach of an earlier
    /// version wrote (#2583). A running turn Codex reports without a clientId
    /// resolves to the Chat's turn in either order, and one no row names
    /// keeps Codex's own ids, as before.
    #[test]
    fn a_turn_without_a_client_id_resolves_to_the_chat_turn_its_rows_name() {
        let row = |sequence, turn: &str, client: &str, provider: &str| AgentTimelineRowV1 {
            cursor: AgentTimelineCursorV1 {
                epoch: AgentTimelineEpochV1::new("epoch-1").unwrap(),
                sequence,
            },
            item: AgentTimelineItemDraftV1 {
                item_id: dure_app::AgentTimelineItemIdV1::new(format!("started-{sequence}"))
                    .unwrap(),
                turn_id: Some(AgentTurnIdV1::new(turn).unwrap()),
                client_message_id: Some(AgentClientMessageIdV1::new(client).unwrap()),
                provider_message_id: Some(AgentProviderMessageIdV1::new(provider).unwrap()),
                body: AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::TurnStarted,
                    detail: None,
                },
                created_at_ms: 1,
            },
        };
        let chat = row(5, "chat-turn-1", "chat-message-1", "provider-turn-1");
        let extra = row(
            6,
            "codex-turn-0123456789abcdef01234567",
            "codex-message-01",
            "provider-turn-1",
        );
        let running = json!({ "id": "provider-turn-1", "status": "inProgress",
            "items": [{ "type": "userMessage", "id": "user-1", "content": [{ "text": "Prompt 1" }] }] });
        for order in [[&chat, &extra], [&extra, &chat]] {
            let mut projection = CodexTimelineProjection::default();
            for row in order {
                projection.absorb_row(row);
            }
            let (client, turn) = projection.history_turn_identity(&running).unwrap();
            assert_eq!(
                (client.as_str(), turn.as_str()),
                ("chat-message-1", "chat-turn-1")
            );
        }
        let unnamed = json!({ "id": "provider-turn-2", "status": "inProgress", "items": [] });
        let (_, turn) = CodexTimelineProjection::default()
            .history_turn_identity(&unnamed)
            .unwrap();
        assert!(turn.as_str().starts_with("codex-turn-"));
    }

    #[test]
    fn demultiplexes_root_and_child_thread_notifications() {
        let active = ActiveTurn {
            turn_id: AgentTurnIdV1::new("turn-1").unwrap(),
            client_message_id: AgentClientMessageIdV1::new("message-1").unwrap(),
            provider_turn_id: Some("provider-turn-1".into()),
            limit_resets_at_ms: None,
        };
        let root = json!({ "threadId": "thread-1", "turnId": "provider-turn-1" });
        let child = json!({ "threadId": "child-thread", "turnId": "child-turn" });
        let stale = json!({ "threadId": "thread-1", "turnId": "stale-turn" });

        assert!(notification_belongs_to_thread(
            "item/started",
            &root,
            "thread-1"
        ));
        assert!(!notification_belongs_to_thread(
            "item/started",
            &child,
            "thread-1"
        ));
        assert!(provider_turn_matches(
            &active,
            notification_turn_id("item/started", &root)
        ));
        assert!(!provider_turn_matches(
            &active,
            notification_turn_id("item/started", &stale)
        ));
    }

    #[test]
    fn converges_live_assistant_text_by_appending_only_the_missing_suffix() {
        assert_eq!(
            assistant_text_plan("hel", "hello", false),
            AssistantTextPlan {
                suffix: "lo".into(),
                finish: false,
                final_text: "hello".into(),
                diverges: false,
                replaces: false,
            }
        );
        assert_eq!(
            assistant_text_plan("hello", "hello", true),
            AssistantTextPlan {
                suffix: String::new(),
                finish: true,
                final_text: "hello".into(),
                diverges: false,
                replaces: false,
            }
        );
        assert_eq!(
            assistant_text_plan("hello", "hel", false),
            AssistantTextPlan {
                suffix: String::new(),
                finish: false,
                final_text: "hello".into(),
                diverges: false,
                replaces: false,
            }
        );
        // A live text the snapshot no longer extends finishes as Codex's
        // text (#2467, #3664).
        assert_eq!(
            assistant_text_plan("hex", "hello", true),
            AssistantTextPlan {
                suffix: String::new(),
                finish: true,
                final_text: "hello".into(),
                diverges: true,
                replaces: true,
            }
        );
    }

    #[test]
    fn a_replay_cover_leaves_out_the_kept_deltas_the_replayed_text_ends_with() {
        let event =
            |sequence: u64, method: &str, item: &str, delta: &str| JsonRpcSocketIncomingV1 {
                sequence,
                method: method.into(),
                id: None,
                params: json!({ "itemId": item, "delta": delta }),
            };
        let stream = |item: &str| {
            timeline_stream_id(item, "item/agentMessage/delta")
                .unwrap()
                .as_str()
                .to_owned()
        };
        let kept = |events: Vec<JsonRpcSocketIncomingV1>, cover: &ReplayCover| {
            cover
                .without_repeats(events)
                .into_iter()
                .map(|event| event.sequence)
                .collect::<Vec<_>>()
        };
        let mut cover = ReplayCover::new(6);
        // "Answer" was stored, " 1" was lost, " 2" and " 3" were kept, and
        // " 4" came after Codex took its snapshot.
        cover.replayed(stream("answer"), " 1 2 3".into());
        let approval = JsonRpcSocketIncomingV1 {
            sequence: 3,
            method: "item/commandExecution/requestApproval".into(),
            id: Some(json!(7)),
            params: json!({}),
        };
        assert_eq!(
            kept(
                vec![
                    event(1, "item/agentMessage/delta", "answer", " 2"),
                    event(2, "item/agentMessage/delta", "other", " 2"),
                    approval,
                    event(4, "item/agentMessage/delta", "answer", " 3"),
                    event(5, "item/agentMessage/delta", "answer", " 4"),
                    event(6, "item/reasoning/textDelta", "answer", " 3"),
                ],
                &cover,
            ),
            [2, 3, 5, 6],
            "other streams, requests and text past the snapshot are kept"
        );
        // A run that diverges from the start keeps every delta.
        assert_eq!(
            kept(
                vec![event(1, "item/agentMessage/delta", "answer", "Else")],
                &cover
            ),
            [1]
        );
        // Only what the replay appended can hold a kept delta: of "go go go"
        // the stored "go go" can't, so the second " go" is new.
        let mut cover = ReplayCover::new(2);
        cover.replayed(stream("answer"), " go".into());
        assert_eq!(
            kept(
                vec![
                    event(1, "item/agentMessage/delta", "answer", " go"),
                    event(2, "item/agentMessage/delta", "answer", " go"),
                ],
                &cover
            ),
            [2]
        );
    }

    #[test]
    fn resumes_text_by_turn_kind_and_ordinal_when_provider_item_ids_change() {
        let turn_id = AgentTurnIdV1::new("turn-1").unwrap();
        let other_turn_id = AgentTurnIdV1::new("turn-2").unwrap();
        let first = provider_message_id("live-first").unwrap();
        let second = provider_message_id("live-second").unwrap();
        let resumed = provider_message_id("resumed-first").unwrap();
        let mut projection = CodexTimelineProjection::default();
        for provider_message_id in [&first, &second] {
            projection.remember_text_provider(Some(&turn_id), provider_message_id);
            projection.text.insert(
                provider_message_id.as_str().into(),
                ProjectedText::completed(
                    AgentTimelineTextKindV1::Assistant,
                    "identical text is still a distinct item",
                ),
            );
        }

        assert_eq!(
            projection.provider_for_history_text(
                &turn_id,
                &AgentTimelineTextKindV1::Assistant,
                0,
                &resumed,
            ),
            first
        );
        assert_eq!(
            projection.provider_for_history_text(
                &turn_id,
                &AgentTimelineTextKindV1::Assistant,
                1,
                &resumed,
            ),
            second
        );
        assert_eq!(
            projection.provider_for_history_text(
                &other_turn_id,
                &AgentTimelineTextKindV1::Assistant,
                0,
                &resumed,
            ),
            resumed
        );
    }

    #[test]
    fn advances_tool_snapshots_without_regressing_terminal_state() {
        let running = AgentTimelineItemBodyV1::Tool {
            tool_call_id: "tool-1".into(),
            name: "commandExecution".into(),
            state: AgentTimelineToolStateV1::Running,
            input: Some(json!({ "command": "pwd" })),
            output: None,
        };
        let completed = AgentTimelineItemBodyV1::Tool {
            tool_call_id: "tool-1".into(),
            name: "commandExecution".into(),
            state: AgentTimelineToolStateV1::Completed,
            input: Some(json!({ "command": "pwd" })),
            output: Some(json!({ "exitCode": 0 })),
        };
        let projected_running = ProjectedTool::from_body(&running);
        let projected_completed = ProjectedTool::from_body(&completed);
        assert!(!should_append_tool_snapshot(Some(&projected_running), &running).unwrap());
        assert!(should_append_tool_snapshot(Some(&projected_running), &completed).unwrap());
        assert!(!should_append_tool_snapshot(Some(&projected_completed), &running).unwrap());
        assert!(!should_append_tool_snapshot(Some(&projected_completed), &completed).unwrap());
    }

    #[test]
    fn completion_phase_finishes_statusless_tools() {
        let web_search = json!({ "type": "webSearch", "id": "search-1", "query": "hmux" });
        assert_eq!(
            snapshot_tool_state(&web_search, false).unwrap(),
            AgentTimelineToolStateV1::Running
        );
        assert_eq!(
            snapshot_tool_state(&web_search, true).unwrap(),
            AgentTimelineToolStateV1::Completed
        );
    }

    #[test]
    fn maps_permission_and_question_answers_to_exact_app_server_shapes() {
        assert_eq!(
            pending_response(
                "item/commandExecution/requestApproval",
                &json!({}),
                &json!({ "decision": "allow" }),
            )
            .expect("permission"),
            json!({ "decision": "accept" })
        );
        assert_eq!(
            pending_response(
                "item/tool/requestUserInput",
                &json!({ "questions": [{ "id": "database", "question": "Database?" }] }),
                &json!({ "answers": { "database": "SQLite" } }),
            )
            .expect("question"),
            json!({ "answers": { "database": { "answers": ["SQLite"] } } })
        );
    }

    /// The files an approval's card lists are those of the edit it is about:
    /// also one too large for the timeline, and one of a child agent.
    #[test]
    fn an_approval_lists_the_files_of_its_own_edit() {
        let mut projection = CodexTimelineProjection::default();
        let method = "item/fileChange/requestApproval";
        let item = |path: &str| {
            json!({ "id": "edit-1", "type": "fileChange", "changes": [{
                "path": path, "kind": { "type": "add" }, "diff": "x".repeat(60 * 1024),
            }]})
        };
        let files = |projection: &CodexTimelineProjection, thread: &str, item: &str| {
            projection.approval_files(
                "root",
                method,
                &json!({ "threadId": thread, "itemId": item }),
            )
        };
        for (thread, path) in [("root", "/qa/a"), ("child", "/elsewhere/b")] {
            let started = json!({ "threadId": thread, "item": item(path) });
            projection.observe_edit("item/started", &started);
        }
        let added = |path: &str| Some(vec![Some((path.to_owned(), FileChange::Add))]);
        assert_eq!(files(&projection, "root", "edit-1"), added("/qa/a"));
        assert_eq!(files(&projection, "child", "edit-1"), added("/elsewhere/b"));
        // One that Codex did not report: its card says that nobody knows.
        assert_eq!(files(&projection, "root", "edit-2"), Some(Vec::new()));
        // One that started before this backend attached is in the timeline.
        projection.tools.insert(
            provider_message_id("edit-3").unwrap().as_str().to_owned(),
            ProjectedTool::from_body(&AgentTimelineItemBodyV1::Tool {
                tool_call_id: "edit-3".into(),
                name: "fileChange".into(),
                state: AgentTimelineToolStateV1::Running,
                input: Some(json!({ "changes": [{ "path": "/qa/c", "kind": { "type": "add" } }] })),
                output: None,
            }),
        );
        assert_eq!(files(&projection, "root", "edit-3"), added("/qa/c"));
        projection.observe_edit(
            "item/completed",
            &json!({ "threadId": "root", "item": item("/qa/a") }),
        );
        assert_eq!(files(&projection, "root", "edit-1"), Some(Vec::new()));
        assert_eq!(
            projection.approval_files("root", "item/commandExecution/requestApproval", &json!({})),
            None
        );
    }

    #[test]
    fn file_approvals_use_only_the_matching_running_root_tool() {
        let mut projection = CodexTimelineProjection::default();
        let input = json!({"changes": [{
            "path": "/qa/result.txt", "kind": {"type": "add"}, "diff": "43\n",
        }]});
        let params = json!({"threadId": "root", "itemId": "edit-1"});
        let method = "item/fileChange/requestApproval";
        let key = provider_message_id("edit-1").unwrap().as_str().to_owned();
        assert!(
            projection
                .file_approval_input("root", method, &params)
                .is_none()
        );
        projection.tools.insert(
            key.clone(),
            ProjectedTool::from_body(&AgentTimelineItemBodyV1::Tool {
                tool_call_id: "edit-1".into(),
                name: "fileChange".into(),
                state: AgentTimelineToolStateV1::Running,
                input: Some(input.clone()),
                output: None,
            }),
        );
        assert_eq!(
            projection.file_approval_input("root", method, &params),
            Some(&input)
        );
        for (request_method, request_params) in [
            (method, json!({"threadId": "child", "itemId": "edit-1"})),
            (
                method,
                json!({"threadId": "root", "itemId": "another-edit"}),
            ),
            (method, json!({"threadId": "root"})),
            ("item/commandExecution/requestApproval", params.clone()),
        ] {
            assert!(
                projection
                    .file_approval_input("root", request_method, &request_params)
                    .is_none()
            );
        }
        for (name, state, tool_input) in [
            (
                "fileChange",
                AgentTimelineToolStateV1::Completed,
                Some(input.clone()),
            ),
            (
                "commandExecution",
                AgentTimelineToolStateV1::Running,
                Some(input),
            ),
            ("fileChange", AgentTimelineToolStateV1::Running, None),
        ] {
            projection.tools.insert(
                key.clone(),
                ProjectedTool::from_body(&AgentTimelineItemBodyV1::Tool {
                    tool_call_id: "edit-1".into(),
                    name: name.into(),
                    state,
                    input: tool_input,
                    output: None,
                }),
            );
            assert!(
                projection
                    .file_approval_input("root", method, &params)
                    .is_none()
            );
        }
    }

    /// A backend that attaches while an edit waits for approval reads the edit
    /// from the timeline, next to one that ended and let go of its first copy.
    #[tokio::test]
    async fn an_approval_after_a_reattach_reads_the_edit_that_still_runs() {
        let (_temporary, service, binding) = conversation_fixture("codex", "thread-history").await;
        let input =
            |path: &str| json!({ "changes": [{ "path": path, "kind": { "type": "add" } }] });
        let row = |id: &str, state: AgentTimelineToolStateV1| AgentTimelineMutationV1::Append {
            item: AgentTimelineItemDraftV1 {
                item_id: timeline_item_id(id, &format!("{state:?}")).unwrap(),
                turn_id: None,
                client_message_id: None,
                provider_message_id: Some(provider_message_id(id).unwrap()),
                body: AgentTimelineItemBodyV1::Tool {
                    tool_call_id: id.into(),
                    name: "fileChange".into(),
                    state,
                    input: Some(input(id)),
                    output: None,
                },
                created_at_ms: 1,
            },
        };
        service
            .commit_provider_event(&AgentProviderEventCommitV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                event: AgentProviderEventIdentityV1 {
                    runtime: binding.runtime.clone(),
                    sequence: 1,
                },
                source_fingerprint: "edits".into(),
                mutations: vec![
                    row("ended", AgentTimelineToolStateV1::Running),
                    row("waiting", AgentTimelineToolStateV1::Running),
                    row("ended", AgentTimelineToolStateV1::Completed),
                ],
                recorded_at_ms: 1,
            })
            .await
            .unwrap();
        let mut projection = CodexTimelineProjection::default();
        for row in &newest_page(&service, &binding).await.rows {
            projection.absorb_row(row);
        }

        let asked = |id: &str| {
            projection
                .file_approval_input(
                    "root",
                    "item/fileChange/requestApproval",
                    &json!({ "threadId": "root", "itemId": id }),
                )
                .cloned()
        };
        assert_eq!(asked("waiting"), Some(input("waiting")));
        assert_eq!(asked("ended"), None);
    }

    #[test]
    fn exposes_mcp_arguments_without_duplicating_or_changing_the_answer_route() {
        for arguments in [
            json!({"body": {"agentId": "agent-qa", "objective": "Verify parcel data", "status": "active", "expectedRevision": 0}}),
            json!({"content": "x".repeat(dure_app::MAX_AGENT_TIMELINE_JSON_BYTES_V1 * 3 / 4)}),
        ] {
            let params = json!({
                "threadId": "thread-qa", "turnId": "turn-qa", "serverName": "dure-orchestration",
                "message": "Allow the requested tool?", "mode": "form",
                "_meta": {"codex_approval_kind": "mcp_tool_call", "tool_params": arguments},
            });
            let payload =
                normalized_pending_payload("mcpServer/elicitation/request", &json!(19), &params);
            assert_eq!(payload.get("input"), Some(&arguments));
            assert_eq!(params.pointer("/_meta/tool_params"), Some(&arguments));
            assert!(
                payload
                    .pointer("/providerRequest/params/_meta/tool_params")
                    .is_none()
            );
            assert_eq!(payload["providerRequest"]["id"], 19);
            assert_eq!(
                payload["providerRequest"]["params"]["threadId"],
                "thread-qa"
            );
            assert_eq!(payload["providerRequest"]["params"]["turnId"], "turn-qa");
            for (decision, action) in [("allow", "accept"), ("deny", "decline")] {
                assert_eq!(
                    pending_response(
                        payload["providerRequest"]["method"].as_str().unwrap(),
                        &payload["providerRequest"]["params"],
                        &json!({"decision": decision}),
                    )
                    .unwrap(),
                    json!({"action": action}),
                );
            }
            AgentPendingRequestDraftV1 {
                request_id: AgentInteractionRequestIdV1::new("request-qa").unwrap(),
                kind: AgentPendingRequestKindV1::Permission,
                turn_id: None,
                client_message_id: AgentClientMessageIdV1::new("message-qa").unwrap(),
                payload,
                created_at_ms: 1,
            }
            .validate()
            .unwrap();
        }
    }

    #[test]
    fn exposes_command_text_without_duplicating_or_changing_the_answer_route() {
        for command in [
            "printf 'FIRST\\n' > result.txt".to_owned(),
            "x".repeat(dure_app::MAX_AGENT_TIMELINE_JSON_BYTES_V1 * 3 / 4),
        ] {
            let params = json!({
                "threadId": "thread-qa", "turnId": "turn-qa", "itemId": "command-qa",
                "command": command, "cwd": "/tmp/disposable-qa", "reason": "Write the requested file",
                "availableDecisions": ["accept", "decline"],
            });
            let payload = normalized_pending_payload(
                "item/commandExecution/requestApproval",
                &json!(21),
                &params,
            );
            assert_eq!(payload.get("input"), Some(&json!({"command": command})));
            assert_eq!(params["command"], command);
            let mut route_params = params.clone();
            route_params.as_object_mut().unwrap().remove("command");
            assert_eq!(payload["providerRequest"]["params"], route_params);
            assert_eq!(payload["providerRequest"]["id"], 21);
            assert_eq!(payload["presentation"]["description"], params["reason"]);
            assert_eq!(payload["presentation"]["blockedPath"], params["cwd"]);
            for (decision, action) in [("allow", "accept"), ("deny", "decline")] {
                assert_eq!(
                    pending_response(
                        payload["providerRequest"]["method"].as_str().unwrap(),
                        &payload["providerRequest"]["params"],
                        &json!({"decision": decision}),
                    )
                    .unwrap(),
                    json!({"decision": action}),
                );
            }
            AgentPendingRequestDraftV1 {
                request_id: AgentInteractionRequestIdV1::new("request-command-qa").unwrap(),
                kind: AgentPendingRequestKindV1::Permission,
                turn_id: None,
                client_message_id: AgentClientMessageIdV1::new("message-command-qa").unwrap(),
                payload,
                created_at_ms: 1,
            }
            .validate()
            .unwrap();
        }
    }

    #[test]
    fn leaves_other_pending_metadata_and_absent_inputs_unchanged() {
        for (method, params) in [
            (
                "mcpServer/elicitation/request",
                json!({"_meta": {"codex_approval_kind": "mcp_tool_call"}}),
            ),
            (
                "mcpServer/elicitation/request",
                json!({"_meta": {"tool_params": {"body": "ordinary question"}}}),
            ),
            (
                "item/commandExecution/requestApproval",
                json!({"_meta": {"codex_approval_kind": "mcp_tool_call", "tool_params": {"body": "other method"}}}),
            ),
            (
                "item/commandExecution/requestApproval",
                json!({"command": null, "cwd": "/tmp/qa"}),
            ),
            (
                "item/commandExecution/requestApproval",
                json!({"command": 17}),
            ),
            (
                "item/fileChange/requestApproval",
                json!({"command": "unrelated method"}),
            ),
        ] {
            let payload = normalized_pending_payload(method, &json!(20), &params);
            assert!(payload.get("input").is_none());
            assert_eq!(payload["providerRequest"]["params"], params);
        }
    }

    #[test]
    fn maps_only_codex_mcp_tool_approvals_to_permission_answers() {
        let params = json!({
            "_meta": {"codex_approval_kind": "mcp_tool_call", "tool_name": "agent_goal_put"},
            "message": "Allow the Dure goal update?",
            "mode": "form", "requestedSchema": {"type": "object", "properties": {}},
        });
        for (decision, action) in [("allow", "accept"), ("deny", "decline")] {
            assert_eq!(
                pending_response(
                    "mcpServer/elicitation/request",
                    &params,
                    &json!({"decision": decision})
                )
                .unwrap(),
                json!({"action": action})
            );
        }
        let payload =
            normalized_pending_payload("mcpServer/elicitation/request", &json!(19), &params);
        assert_eq!(payload["presentation"]["description"], params["message"]);
        assert_eq!(payload["providerRequest"]["params"], params);
        for ordinary in [
            json!({"mode": "form", "message": "Account name?", "requestedSchema": {"type": "object"}}),
            json!({"mode": "url", "url": "https://example.com", "message": "Sign in"}),
            json!({"_meta": {"codex_approval_kind": "tool_suggestion"}}),
        ] {
            assert!(
                pending_response(
                    "mcpServer/elicitation/request",
                    &ordinary,
                    &json!({"decision": "allow"})
                )
                .is_err(),
                "a generic elicitation is not tool permission"
            );
        }
    }

    #[test]
    fn normalizes_codex_questions_into_the_common_pending_card_contract() {
        let payload = normalized_pending_payload(
            "item/tool/requestUserInput",
            &json!(4),
            &json!({
                "questions": [{
                    "id": "database",
                    "header": "Database",
                    "question": "Database?",
                    "isOther": true,
                    "isSecret": false,
                    "options": [{ "label": "SQLite", "description": "Local" }],
                }],
            }),
        );
        assert_eq!(
            payload.pointer("/input/questions/0/allowOther"),
            Some(&json!(true))
        );
        assert_eq!(payload.pointer("/providerRequest/id"), Some(&json!(4)));
    }

    #[test]
    fn normalizes_nullable_options_and_preserves_sensitive_question_identity() {
        let payload = normalized_pending_payload(
            "item/tool/requestUserInput",
            &json!(5),
            &json!({
                "questions": [{
                    "id": "token",
                    "question": "Token?",
                    "isOther": true,
                    "isSecret": true,
                    "options": null,
                }],
            }),
        );
        assert_eq!(
            payload.pointer("/input/questions/0/id"),
            Some(&json!("token"))
        );
        assert_eq!(
            payload.pointer("/input/questions/0/isSecret"),
            Some(&json!(true))
        );
        assert_eq!(
            payload.pointer("/input/questions/0/options"),
            Some(&json!([]))
        );
    }
}
