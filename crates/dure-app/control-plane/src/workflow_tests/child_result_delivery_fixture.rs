use super::agent_conversation_activity_tests::{host_chat_runtime, relay_of};
use super::client_outbox_tests::{COMPUTER, outbox_request, read_body_accepting};
use super::*;
use crate::agent_conversation::{AgentProviderCommandFuture, AgentProviderCommands};
use crate::agent_inbox::AgentInbox;
use crate::child_result_delivery::{self, ChildParent, ChildResultDeliveries};
use crate::host_pass::{HostPass, HostReader};
use crate::run_links::{ChildRuntime, child_runtime};
use dure_app::{
    AgentClientMessageIdV1, AgentInputReceiptV1, AgentInteractionRequestIdV1,
    AgentPendingRequestDraftV1, AgentPendingRequestKindV1, AgentProviderEventCommitV1,
    AgentProviderEventIdentityV1, AgentQueuedTurnStateV1, AgentQueuedTurnStore,
    AgentSpawnJournalReceiptV1, AgentSpawnParentV1, AgentStartTurnIntentV1,
    AgentTimelineItemBodyV1, AgentTimelineItemDraftV1, AgentTimelineItemIdV1,
    AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1, AgentTimelineMutationV1,
    AgentTimelineStore, AgentTurnEffectStateV1, AgentTurnIdV1,
};

pub(super) const PARENT_SESSION: &str = "coordinator-session";
pub(super) const PARENT_WORKSPACE: &str = "coordinator-workspace";

/// Starts a native child through the public spawn path, linked to the
/// fixture's coordinator Session as its parent. The repository it runs in is
/// returned so it outlives the Run.
pub(super) async fn spawn_linked_child(
    state: &ServiceState,
) -> (AgentSpawnJournalReceiptV1, TempDir) {
    spawn_child_linked_to(
        state,
        json!({ "parent": { "sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE } }),
    )
    .await
}

/// Starts a native child through the public spawn path with the given parent
/// fields (`parent` or `parentAgent`) on its request.
pub(super) async fn spawn_child_linked_to(
    state: &ServiceState,
    parent: Value,
) -> (AgentSpawnJournalReceiptV1, TempDir) {
    let repository = register_child_project(state).await;
    (spawn_registered_child(state, parent).await, repository)
}

/// The repository children run in, registered as their project.
pub(crate) async fn register_child_project(state: &ServiceState) -> TempDir {
    let repository = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        "child-result-project".into(),
        "Child result fixture".into(),
        dunce::canonicalize(repository.path())
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    trust_in_codex(&state.home, repository.path());
    repository
}

/// Starts a native child in the registered project, with the given fields
/// (its parent, and any other) on its request.
pub(super) async fn spawn_registered_child(
    state: &ServiceState,
    fields: Value,
) -> AgentSpawnJournalReceiptV1 {
    let receipt = apply_registered_child(state, fields, None).await;
    assert_eq!(receipt.state, dure_app::AgentSpawnJournalStateV1::Succeeded);
    receipt
}

/// Plans and applies one child's Run, however far its launch gets.
pub(super) async fn apply_registered_child(
    state: &ServiceState,
    fields: Value,
    prompt: Option<&str>,
) -> AgentSpawnJournalReceiptV1 {
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let mut request = json!({
        "schemaVersion": 1,
        "idempotencyKey": "child-result",
        "projectId": "child-result-project",
        "providerId": "codex",
        "agentName": "fix-12",
        "interactionPreference": "native_cli",
        "worktree": { "kind": "project_root" },
        "promptDigest": prompt.map(AgentSpawnPromptDigestV1::sha256),
    });
    for (field, value) in fields.as_object().unwrap() {
        request[field] = value.clone();
    }
    let preview = preview_agent_spawn(state, &authority, &request)
        .await
        .unwrap();
    let planned: AgentSpawnJournalReceiptV1 =
        serde_json::from_value(preview["receipt"].clone()).unwrap();
    let mut wire = orchestration_backend_request(state, "child-result-apply", "", Value::Null);
    wire.operation = "agent_spawn.apply".into();
    wire.expected.required_capabilities = vec!["agent_spawn.apply".into()];
    wire.body = json!({
        "schemaVersion": 1,
        "operationId": planned.operation_id,
        "planToken": planned.plan.plan_token,
        "expectedLastSequence": planned.last_sequence,
        "prompt": prompt,
    });
    let applied = dispatch(state, &wire).await.unwrap();
    serde_json::from_value(applied["receipt"].clone()).unwrap()
}

/// What the fixture Host reports for the child's exact Session. A pending
/// attention carries the ID the Host gave that request.
pub(super) fn report_child(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
    lifecycle: &str,
    activity: &str,
    attention: (&str, Option<&str>),
    turns: &str,
) {
    report_child_at(state, authority, "3", lifecycle, activity, attention, turns);
}

/// [`report_child`] at the Host's runtime revision `revision`.
fn report_child_at(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
    revision: &str,
    lifecycle: &str,
    activity: &str,
    attention: (&str, Option<&str>),
    turns: &str,
) {
    let (attention, attention_id) = attention;
    let session = json!({
        "schema_version": 1,
        "session_id": authority.binding.session_id,
        "workspace_id": authority.runtime_workspace_id,
        "session_class": "managed",
        "lifecycle": lifecycle,
        "provider_id": "codex",
        "runner_principal": authority.runner_principal,
        "runner_instance": authority.runner_instance,
        "channel_epoch": authority.channel_epoch,
        "host_instance_id": authority.host_instance_id,
        "host_build_version": "fixture-host",
        "terminal_epoch": authority.terminal_epoch,
        "output_seq": "9",
        "health": if lifecycle == "exited" { "exited" } else { "healthy" },
        "controllerInputPending": false,
        "agentRuntimeState": {
            "terminal_epoch": authority.terminal_epoch,
            "revision": revision,
            "observed_through_output_seq": "9",
            "turn_completed_count": turns,
            "lifecycle": if lifecycle == "exited" { "exited" } else { "running" },
            "activity": activity,
            "attention": attention,
            "attention_id": attention_id,
            "background_work": false,
        },
    });
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", authority.binding.session_id)),
        session.to_string(),
    )
    .unwrap();
}

pub(super) fn report_quiet_child(
    state: &ServiceState,
    host: &AgentCheckpointBindingAuthorityV1,
    since: i64,
) {
    report_child_at(state, host, "4", "ready", "working", ("none", None), "0");
    rewrite_report(state, host, |session| {
        session["provider_process"] = json!({"process_id":1234});
        session["agentRuntimeState"]["quiet_since_unix_ms"] = json!(since);
    });
}

pub(super) async fn quiet_pass(state: &ServiceState, deliveries: &mut ChildResultDeliveries) {
    crate::agent_runtime_transition_apply::left_work::QUIET_WAIT
        .scope(Some(false), child_result_delivery::tick(state, deliveries))
        .await
        .unwrap();
}

fn rewrite_report(
    state: &ServiceState,
    host: &AgentCheckpointBindingAuthorityV1,
    change: impl FnOnce(&mut Value),
) {
    let path = state
        .hmux_identity
        .discovery_root
        .join(format!("session-{}.json", host.binding.session_id));
    let mut session: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    change(&mut session);
    fs::write(path, session.to_string()).unwrap();
}

/// The Host pass reads the child's Host through the fixture's probe batch:
/// what the Host reports now, or nothing when its Host does not answer.
pub(super) async fn host_pass_reads_child(
    state: &ServiceState,
    pass: &mut HostPass,
    authority: &AgentCheckpointBindingAuthorityV1,
    answers: bool,
) {
    let root = &state.hmux_identity.discovery_root;
    let results = if answers {
        let session = root.join(format!("session-{}.json", authority.binding.session_id));
        let shown: Value = serde_json::from_str(&fs::read_to_string(session).unwrap()).unwrap();
        vec![json!({
            "sessionId": authority.binding.session_id,
            "workspaceId": authority.runtime_workspace_id,
            "status": "healthy",
            "runnerPrincipal": authority.runner_principal,
            "runnerInstance": authority.runner_instance,
            "channelEpoch": authority.channel_epoch,
            "hostInstanceId": authority.host_instance_id,
            "terminalEpoch": authority.terminal_epoch,
            "agentRuntimeState": shown["agentRuntimeState"],
        })]
    } else {
        Vec::new()
    };
    fs::write(
        root.join(PROBE_RECEIPT),
        json!({ "results": results }).to_string(),
    )
    .unwrap();
    let mut reader = state.child_hosts.reader();
    pass.read(state, &mut [&mut reader as &mut dyn HostReader])
        .await
        .unwrap();
}

/// The parent reads its inbox, as it does after a wake, so the next outcome
/// wakes it again instead of waiting for that read.
pub(super) async fn parent_reads_inbox(state: &ServiceState, context: &Value, request_id: &str) {
    super::inbox_digest_tests::worker_read(state, context, request_id, &json!(0), 128, None).await;
}

pub(super) async fn parent_message(
    state: &ServiceState,
    context: &Value,
    interaction_id: &str,
) -> Value {
    invoke_orchestration(
        state,
        &format!("read-{interaction_id}"),
        "interaction.get",
        json!({
            "schemaVersion": 1,
            "authority": context["target"]["authority"],
            "interactionId": interaction_id,
            // Read as the parent's inbox does.
            "participant": context["participant"],
            "readCapability": context["deliveryCapability"],
            "endpointFence": context["endpointFence"],
        }),
    )
    .await["receipt"]
        .clone()
}

/// Moves the child onto the chat runtime the way a committed runtime switch
/// does, and returns its new conversation.
pub(super) async fn move_child_to_chat(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> AgentInteractionBindingV1 {
    move_child_to_chat_at(state, agent_id, None, None).await
}

pub(super) async fn move_child_to_chat_at(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    at: Option<i64>,
    resume: Option<AgentInteractionBindingV1>,
) -> AgentInteractionBindingV1 {
    let source = state
        .store
        .agent_runtime_selection(agent_id)
        .await
        .unwrap()
        .unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(agent_id)
        .await
        .unwrap()
        .unwrap();
    let operation_id = OperationIdV1::new("child-to-chat").unwrap();
    let at_ms = at.unwrap_or(source.updated_at_ms + 1);
    let conversation = match authority.binding.provider_conversation_id.clone() {
        Some(conversation) => dure_app::AgentProviderConversationPlanV1::resume(conversation),
        None => Ok(dure_app::AgentProviderConversationPlanV1::fresh()),
    }
    .unwrap();
    let binding = AgentInteractionBindingV1 {
        schema_version: 1,
        interaction_session_id: AgentInteractionSessionIdV1::new("child-chat").unwrap(),
        agent_id: agent_id.clone(),
        provider_id: source.provider_id.clone(),
        execution_profile: source.execution_profile.clone(),
        provider_conversation_ref: authority.binding.provider_conversation_id.clone(),
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: "child-chat-runtime".into(),
            provider_epoch: "child-chat-provider".into(),
        },
        timeline_epoch: AgentTimelineEpochV1::new("child-chat-timeline").unwrap(),
        binding_revision: 1,
        history_complete: true,
        created_at_ms: at_ms,
        updated_at_ms: at_ms,
    };
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: operation_id.clone(),
            idempotency_key: "child-to-chat-key".into(),
            source: source.clone(),
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
            source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: conversation,
            target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            target_execution_profile: source.execution_profile.clone(),
            target_launch_selection: None,
            workspace_move: None,
            requested_at_ms: at_ms,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
        })
        .await
        .unwrap();
    let binding = if let Some(previous) = resume {
        previous
    } else {
        state
            .store
            .create_agent_interaction(&binding)
            .await
            .unwrap();
        binding
    };
    for (revision, advance) in [
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
        AgentRuntimeTransitionAdvanceV1::TargetStarted {
            authority: Box::new(AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: binding.clone(),
            }),
            launch_idempotency_key: None,
            workspace: None,
        },
        AgentRuntimeTransitionAdvanceV1::Committed,
    ]
    .into_iter()
    .enumerate()
    {
        state
            .store
            .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: operation_id.clone(),
                expected_journal_revision: i64::try_from(revision).unwrap() + 1,
                advance,
                advanced_at_ms: at_ms,
            })
            .await
            .unwrap();
    }
    binding
}

/// Writes the chat child's conversation as its provider bridge does. An
/// unannounced write reaches only the store, as if its change notice were
/// still in flight.
pub(super) struct ChatConversation {
    pub(super) binding: AgentInteractionBindingV1,
    pub(super) sequence: i64,
}

impl ChatConversation {
    pub(super) fn at_ms(&self) -> i64 {
        self.binding.created_at_ms + self.sequence
    }
}

impl ChatConversation {
    fn event(&mut self, mutations: Vec<AgentTimelineMutationV1>) -> AgentProviderEventCommitV1 {
        self.sequence += 1;
        AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: self.binding.interaction_session_id.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: self.binding.runtime.clone(),
                sequence: self.sequence,
            },
            source_fingerprint: format!("child-chat-event-{}", self.sequence),
            recorded_at_ms: self.at_ms(),
            mutations,
        }
    }

    pub(super) async fn commit(
        &mut self,
        state: &ServiceState,
        mutations: Vec<AgentTimelineMutationV1>,
    ) {
        let event = self.event(mutations);
        state
            .agent_conversations
            .service()
            .commit_provider_event(&event)
            .await
            .unwrap();
    }

    pub(super) async fn write_unannounced(
        &mut self,
        state: &ServiceState,
        mutations: Vec<AgentTimelineMutationV1>,
    ) {
        let event = self.event(mutations);
        state
            .store
            .apply_agent_provider_event(&event)
            .await
            .unwrap();
    }

    pub(super) fn row(&self, id: &str, body: AgentTimelineItemBodyV1) -> AgentTimelineMutationV1 {
        AgentTimelineMutationV1::Append {
            item: AgentTimelineItemDraftV1 {
                item_id: AgentTimelineItemIdV1::new(id).unwrap(),
                turn_id: Some(AgentTurnIdV1::new("child-turn").unwrap()),
                client_message_id: Some(AgentClientMessageIdV1::new("child-message").unwrap()),
                provider_message_id: None,
                body,
                created_at_ms: self.at_ms(),
            },
        }
    }

    pub(super) fn lifecycle(
        &self,
        id: &str,
        state: AgentTimelineLifecycleStateV1,
    ) -> AgentTimelineMutationV1 {
        let detail = (state == AgentTimelineLifecycleStateV1::TurnFailed)
            .then(|| "provider_error".to_owned());
        self.row(id, AgentTimelineItemBodyV1::Lifecycle { state, detail })
    }

    pub(super) fn message(
        &self,
        id: &str,
        role: AgentTimelineMessageRoleV1,
        text: &str,
    ) -> AgentTimelineMutationV1 {
        self.row(
            id,
            AgentTimelineItemBodyV1::Message {
                role,
                markdown: text.into(),
            },
        )
    }

    /// The provider session ended, as the Claude bridge records a Query that
    /// exited with this status.
    pub(super) fn session_ended(&self, id: &str, status: Value) -> AgentTimelineMutationV1 {
        self.row(
            id,
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionExited,
                detail: Some(status.to_string()),
            },
        )
    }

    pub(super) fn ask(&self, id: &str, kind: AgentPendingRequestKindV1) -> AgentTimelineMutationV1 {
        AgentTimelineMutationV1::PutPending {
            request: AgentPendingRequestDraftV1 {
                request_id: AgentInteractionRequestIdV1::new(id).unwrap(),
                kind,
                turn_id: Some(AgentTurnIdV1::new("child-turn").unwrap()),
                client_message_id: AgentClientMessageIdV1::new("child-message").unwrap(),
                payload: json!({}),
                created_at_ms: self.at_ms(),
            },
        }
    }

    /// Stops the chat runtime as a confirmed runtime stop does, and returns
    /// the close operation.
    pub(super) async fn stop(&self, state: &ServiceState) -> OperationIdV1 {
        let selection = state
            .store
            .agent_runtime_selection(&self.binding.agent_id)
            .await
            .unwrap()
            .unwrap();
        let close = OperationIdV1::new("child-chat-stop").unwrap();
        state
            .store
            .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
                schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
                operation_id: close.clone(),
                idempotency_key: "child-chat-stop-key".into(),
                source: selection,
                source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                    binding: self.binding.clone(),
                },
                stopped_transition: None,
                requested_at_ms: self.at_ms() + 1,
            })
            .await
            .unwrap();
        state
            .store
            .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
                schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
                operation_id: close.clone(),
                expected_journal_revision: 1,
                advance: AgentRuntimeCloseAdvanceV1::Stopped,
                advanced_at_ms: self.at_ms() + 2,
            })
            .await
            .unwrap();
        close
    }

    pub(super) fn answer(&self, id: &str) -> AgentTimelineMutationV1 {
        AgentTimelineMutationV1::ResolvePending {
            request_id: AgentInteractionRequestIdV1::new(id).unwrap(),
            outcome: json!({"allowed": true}),
            resolved_at_ms: self.at_ms(),
        }
    }
}

/// Runs `binding`'s provider as a test Chat runtime that answers what it is
/// doing as `activity` says.
pub(super) fn run_chat_provider(
    state: &mut ServiceState,
    binding: &AgentInteractionBindingV1,
    activity: ProviderActivity,
) {
    host_chat_runtime(
        state,
        HostingChatRuntime {
            session: relay_of(binding),
            binding: binding.clone(),
            recorded_relay: None,
            activity,
        },
    );
}

/// A Chat coordinator's provider, as far as input goes: it records the input
/// of each turn it is asked to start and each message steered into a running
/// turn, as the Claude and Codex Chat runtimes take them. It can be made a
/// provider without a mid-turn channel, as Pi and OpenCode are, or one that
/// refuses a steer it was given with a code of its own: a turn that ends just
/// as the steer arrives (`turn_not_running`), or a Claude query that cannot
/// take one (`steer_unsupported`).
#[derive(Default)]
pub(super) struct RecordingCommands {
    pub(super) quiet_since: StdMutex<Option<u64>>,
    pub(super) answers: StdMutex<Option<Vec<serde_json::Value>>>,
    pub(super) on_stop: StdMutex<Option<AgentProviderCommandFuture<'static>>>,
    inputs: StdMutex<Vec<String>>,
    steers: StdMutex<Vec<String>>,
    pub(super) delayed: std::sync::OnceLock<crate::agent_conversation::TurnReplies>,
    pub(super) accept_first: tokio::sync::Notify,
    /// The client message IDs of the steers it took, in order.
    steer_ids: StdMutex<Vec<String>>,
    lacks_steering: AtomicBool,
    steer_refusal: StdMutex<Option<&'static str>>,
    pub(super) start_refusal: StdMutex<Option<&'static str>>,
    /// Whether a Stop drops the steers it took but never read, as Claude
    /// drops a steer it has not reached its next step for.
    drops_steers: AtomicBool,
}

impl RecordingCommands {
    pub(super) fn inputs(&self) -> Vec<String> {
        self.inputs.lock().unwrap().clone()
    }

    pub(super) fn steered(&self) -> Vec<String> {
        self.steers.lock().unwrap().clone()
    }

    pub(super) fn lack_steering(&self) {
        self.lacks_steering.store(true, Ordering::SeqCst);
    }

    pub(super) fn refuse_steers(&self, code: &'static str) {
        *self.steer_refusal.lock().unwrap() = Some(code);
    }

    pub(super) fn read_steers(&self) {
        self.steer_ids.lock().unwrap().clear();
    }

    pub(super) fn drop_steers_on_stop(&self) {
        self.drops_steers.store(true, Ordering::SeqCst);
    }
}

impl AgentProviderCommands for RecordingCommands {
    fn quiet_since_ms(&self) -> Option<u64> {
        *self.quiet_since.lock().unwrap()
    }

    fn turn_replies(
        &self,
    ) -> Option<(&crate::agent_conversation::TurnReplies, std::time::Duration)> {
        self.delayed
            .get()
            .map(|replies| (replies, std::time::Duration::from_millis(100)))
    }

    fn stop_client(&self) -> AgentProviderCommandFuture<'_> {
        self.on_stop
            .lock()
            .unwrap()
            .take()
            .expect("unexpected cloud stop")
    }

    fn start_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        self.inputs.lock().unwrap().push(intent.input.clone());
        if let Some(code) = *self.start_refusal.lock().unwrap() {
            return Box::pin(async move {
                Err(crate::agent_conversation::AgentProviderCommandErrorV1::new(
                    code,
                    "the provider did not take the start",
                ))
            });
        }
        Box::pin(async { Ok(json!({ "accepted": true })) })
    }

    fn steers(&self) -> bool {
        !self.lacks_steering.load(Ordering::SeqCst)
    }

    fn steer_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        if let Some(code) = *self.steer_refusal.lock().unwrap() {
            return Box::pin(async move {
                Err(crate::agent_conversation::AgentProviderCommandErrorV1::new(
                    code,
                    "the provider did not take the steer",
                ))
            });
        }
        self.steers.lock().unwrap().push(intent.input.clone());
        self.steer_ids
            .lock()
            .unwrap()
            .push(intent.client_message_id.to_string());
        Box::pin(async move {
            if self.delayed.get().is_some() && self.steers.lock().unwrap().len() == 1 {
                self.accept_first.notified().await;
            }
            Ok(json!({ "accepted": true }))
        })
    }

    fn answer_pending<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        intent: &'a dure_app::AgentPendingAnswerIntentV1,
        _: &'a dure_app::AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        self.answers
            .lock()
            .unwrap()
            .as_mut()
            .expect("the coordinator answers no request here")
            .push(intent.answer.clone());
        Box::pin(async { Ok(json!({})) })
    }

    fn interrupt_turn<'a>(
        &'a self,
        _: &'a AgentInteractionBindingV1,
        _: &'a dure_app::AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        assert!(
            self.drops_steers.load(Ordering::SeqCst),
            "a child's outcome never interrupts a turn"
        );
        let dropped = std::mem::take(&mut *self.steer_ids.lock().unwrap());
        Box::pin(async move {
            Ok(json!({
                "receiptAvailable": true,
                "cancelledMessageIds": [],
                "cancelledClientMessageIds": dropped,
                "stillQueuedMessageIds": [],
            }))
        })
    }
}

/// A coordinating Agent on the chat runtime, with its conversation and a
/// running provider that records the turns it starts.
pub(super) async fn chat_coordinator(
    state: &ServiceState,
) -> (ChatConversation, Arc<RecordingCommands>) {
    chat_agent(
        state,
        "chat-coordinator",
        "Chat coordinator",
        "coordinator-conversation",
        "interaction-retained",
    )
    .await
}

/// An Agent `agent` called `name` on the chat runtime, with its
/// `conversation` in the interaction session `interaction` and a running
/// provider that records the turns it starts.
pub(super) async fn chat_agent(
    state: &ServiceState,
    agent: &str,
    name: &str,
    conversation: &str,
    interaction: &str,
) -> (ChatConversation, Arc<RecordingCommands>) {
    chat_agent_of(state, "codex", agent, name, conversation, interaction).await
}

/// [`chat_agent`] of another provider.
pub(super) async fn chat_agent_of(
    state: &ServiceState,
    provider: &str,
    agent: &str,
    name: &str,
    conversation: &str,
    interaction: &str,
) -> (ChatConversation, Arc<RecordingCommands>) {
    let agent = AgentIdV1::new(agent).unwrap();
    let provider = ProviderIdV1::new(provider).unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: agent.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider.clone(),
            display_name: name.into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let (_, binding) = initialize_structured_source_as(
        state,
        agent,
        provider,
        Some(conversation),
        None,
        AgentExecutionProfileV1::ProviderDefault,
        interaction,
    )
    .await;
    let commands = Arc::new(RecordingCommands::default());
    state
        .agent_conversation_runtimes
        .register(binding.clone(), commands.clone())
        .unwrap();
    (
        ChatConversation {
            binding,
            sequence: 0,
        },
        commands,
    )
}

/// Gives the fixture's coordinator the runtime record of an Agent this
/// backend manages.
pub(super) async fn manage_coordinator(state: &ServiceState) -> AgentIdV1 {
    let coordinator = AgentIdV1::new("coordinator-1").unwrap();
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: coordinator.clone(),
            provider_id: ProviderIdV1::new("provider.codex").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    coordinator
}

/// The Session the fixture's coordinator ran in before it moved, by an
/// account switch or a rehost, to [`PARENT_SESSION`].
pub(super) const EARLIER_SESSION: &str = "coordinator-earlier-session";

/// Records that the coordinator ran in [`EARLIER_SESSION`] and runs in
/// [`PARENT_SESSION`] now, the way each committed runtime change does.
pub(super) async fn coordinator_moved_session(state: &ServiceState) {
    let coordinator = manage_coordinator(state).await;
    let current = state
        .store
        .agent_checkpoint_binding_authority(&coordinator)
        .await
        .unwrap()
        .unwrap();
    for (step, session_id) in [(1, EARLIER_SESSION), (2, PARENT_SESSION)] {
        let mut next = current.clone();
        next.binding.session_id = session_id.into();
        next.binding.binding_generation += step;
        state
            .store
            .upsert_agent_checkpoint_binding_authority(&next)
            .await
            .unwrap();
    }
}

/// What the Host of a Claude child shows.
pub(super) fn report_claude_child(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
    revision: &str,
    attention: (&str, Option<&str>),
    turns: &str,
) {
    report_child_at(
        state, authority, revision, "ready", "waiting", attention, turns,
    );
    let path = state
        .hmux_identity
        .discovery_root
        .join(format!("session-{}.json", authority.binding.session_id));
    let mut shown: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    shown["provider_id"] = json!("claude");
    fs::write(path, shown.to_string()).unwrap();
}

/// A Chat lead in a long turn, with linked children.
pub(crate) struct BusyLead {
    pub(super) lead: ChatConversation,
    pub(super) provider: Arc<RecordingCommands>,
    pub(super) children: Vec<AgentCheckpointBindingAuthorityV1>,
    pub(crate) runs: Vec<AgentSpawnJournalReceiptV1>,
    _repository: TempDir,
}

impl BusyLead {
    pub(crate) async fn start(state: &ServiceState, names: &[&str]) -> Self {
        let (mut lead, provider) = chat_coordinator(state).await;
        let lead_id = lead.binding.agent_id.clone();
        let repository = register_child_project(state).await;
        let mut runs = Vec::new();
        let mut children = Vec::new();
        for name in names {
            let run = spawn_registered_child(
                state,
                json!({
                    "parentAgent": { "agentId": lead_id },
                    "agentName": name,
                    "idempotencyKey": format!("child-result-{name}"),
                }),
            )
            .await;
            children.push(
                state
                    .store
                    .agent_checkpoint_binding_authority(&run.plan.agent_id)
                    .await
                    .unwrap()
                    .unwrap(),
            );
            runs.push(run);
        }
        for child in &children {
            report_child(state, child, "ready", "working", ("none", None), "0");
        }
        lead.commit(
            state,
            vec![
                lead.message(
                    "lead-user-1",
                    AgentTimelineMessageRoleV1::User,
                    "Fix three issues with workers",
                ),
                lead.lifecycle("lead-started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            ],
        )
        .await;
        Self {
            lead,
            provider,
            children,
            runs,
            _repository: repository,
        }
    }

    pub(crate) fn report(
        &self,
        state: &ServiceState,
        child: usize,
        activity: &str,
        attention: (&str, Option<&str>),
        turns: &str,
    ) {
        report_child(
            state,
            &self.children[child],
            "ready",
            activity,
            attention,
            turns,
        );
    }

    pub(crate) async fn end_turn(&mut self, state: &ServiceState) {
        let completed = self.lead.lifecycle(
            "lead-completed-1",
            AgentTimelineLifecycleStateV1::TurnCompleted,
        );
        self.lead.commit(state, vec![completed]).await;
    }

    /// The child's program shows a dialog in its terminal after its first
    /// turn, which the Host reports as its own input wait.
    fn open_dialog(&self, state: &ServiceState, child: usize) {
        self.report(
            state,
            child,
            "waiting",
            ("input_required", Some("dialog-1")),
            "1",
        );
        self.rewrite_report(state, child, |session| {
            session["agentRuntimeState"]["input_reason"] = json!("terminal_dialog");
        });
    }

    /// The child's Host reports no response state.
    fn report_nothing(&self, state: &ServiceState, child: usize) {
        self.report(state, child, "working", ("none", None), "1");
        self.rewrite_report(state, child, |session| {
            session.as_object_mut().unwrap().remove("agentRuntimeState");
        });
    }

    fn rewrite_report(&self, state: &ServiceState, child: usize, change: impl FnOnce(&mut Value)) {
        rewrite_report(state, &self.children[child], change);
    }

    /// What waits in the lead's queue: each input's ID and the start of its
    /// text.
    pub(super) async fn queue(&self, state: &ServiceState) -> Vec<(String, String)> {
        state
            .store
            .read_queued_agent_turns(&self.lead.binding.interaction_session_id, 0)
            .await
            .unwrap()
            .inputs
            .into_iter()
            .map(|input| (input.client_message_id.to_string(), input.preview))
            .collect()
    }
}

/// The first frame of a conversation subscription that names `capability`.
pub(super) async fn subscribe_over_test_connection(
    state: Arc<ServiceState>,
    capability: &str,
    body: Value,
) -> Value {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let request = json!({
        "schemaVersion": 1,
        "apiVersion": BACKEND_PROTOCOL_API,
        "kind": BACKEND_REQUEST_KIND,
        "requestId": "wire-subscribe",
        "operation": "agent_conversation.subscribe",
        "expected": {
            "backendId": state.descriptor.backend_id,
            "generation": state.descriptor.generation,
            "protocol": {
                "minimum": { "major": 1, "minor": 0 },
                "maximum": { "major": 1, "minor": 0 }
            },
            "requiredCapabilities": [capability, "backend.connection.persistent"]
        },
        "body": body,
        "connection": { "mode": "persistent_v1" }
    });
    let (client, server) = crate::fixture_stream::pair().await;
    let handled = tokio::spawn(handle_connection(state, server.into()));
    let mut client = BufReader::new(client);
    let mut source = serde_json::to_vec(&request).unwrap();
    source.push(b'\n');
    client.get_mut().write_all(&source).await.unwrap();
    let mut line = String::new();
    client.read_line(&mut line).await.unwrap();
    drop(client);
    handled.abort();
    serde_json::from_str(&line).unwrap()
}

/// Where the person pressed Stop.
pub(super) enum StopFrom {
    /// The desktop or the CLI, over the backend's connection.
    Connection,
    /// The phone, through the hub's chat.
    Phone,
}

pub(super) async fn interrupt_lead(
    state: &Arc<ServiceState>,
    binding: &AgentInteractionBindingV1,
    stop: StopFrom,
) {
    let interrupt = json!({
        "schemaVersion": 1,
        "interactionSessionId": binding.interaction_session_id,
        "runtime": binding.runtime,
        "turnId": "child-turn",
        "clientMessageId": "child-message",
        "interruptRequestId": "stop-1",
        "requestedAtMs": 10,
    });
    match stop {
        StopFrom::Connection => {
            let stopped = request_over_test_connection(
                Arc::clone(state),
                "agent_conversation.interrupt_turn",
                "agent_conversation.interrupt_turn",
                interrupt,
            )
            .await;
            assert!(stopped.get("result").is_some(), "{stopped:#}");
        }
        StopFrom::Phone => {
            use dure_phone_hub::agent_chat::ChatBackend as _;
            let chats = crate::phone_hub::test_support::chat_backend(Arc::downgrade(state));
            let stopped = tokio::task::spawn_blocking(move || {
                chats.request(
                    "local",
                    "agent_conversation.interrupt_turn",
                    interrupt,
                    std::time::Duration::from_secs(10),
                    None,
                    dure_phone_hub::permission::Asks::Reads,
                )
            })
            .await
            .unwrap();
            assert!(
                stopped.is_ok(),
                "{:?}",
                stopped.err().map(|failure| failure.code)
            );
        }
    }
}

const ACCEPTANCE: &[&str] = &[hmux_runtime_contract::MANAGED_STOP_ACCEPTANCE_CAPABILITY];

fn pin_broker(state: &mut ServiceState, build: &str, capabilities: &[&str], replies: &str) {
    let info = json!({ "buildId": build, "capabilities": capabilities });
    let runtime = &state.hmux_identity.runtime_executable_path;
    write_fixture_executable(
        runtime,
        format!(
            r#"#!/bin/sh
if [ "$1" = hmux-build-info ]; then echo '{info}'; exit 0; fi
{replies}
"#
        ),
    );
    state.hmux_identity = resolve_hmux_toolchain_identity(
        &state.hmux_identity.executable_path,
        runtime,
        &state.hmux_identity.discovery_root,
    )
    .unwrap();
}

pub(super) async fn finish_chat_turn(
    state: &mut ServiceState,
    agent: &AgentIdV1,
) -> ChatConversation {
    let mut chat = ChatConversation {
        binding: move_child_to_chat(state, agent).await,
        sequence: 0,
    };
    chat.commit(
        state,
        vec![
            chat.lifecycle("started", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.lifecycle("done", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    install_runtime(state, chat.binding.provider_id.clone(), None);
    pin_broker(state, "fixture-host", ACCEPTANCE, "");
    chat
}

pub(super) async fn stop_via_api(
    state: &ServiceState,
    request_id: &str,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, request_id, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec![operation.into()];
    if body.get("caller").is_some() || body.get("callerClient").is_some() {
        wire.expected
            .required_capabilities
            .push("agent_runtime.stop.caller.v1".into());
    }
    wire.body = body;
    dispatch(state, &wire).await
}
