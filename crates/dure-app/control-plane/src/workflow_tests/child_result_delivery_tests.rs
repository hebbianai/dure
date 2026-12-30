mod compaction;
mod endings;
mod late_inputs;
mod login_wait;
mod queue_wait;
pub(super) mod stops;
mod terminal_requests;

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

#[tokio::test]
async fn a_child_outcome_reaches_its_parent_once_as_a_durable_message() {
    let (_root, state, launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    assert_eq!(launcher.requests().len(), 1);
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    let parent = ChildParent::Session(AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    });
    let epoch = authority.terminal_epoch.clone();
    let mut deliveries = ChildResultDeliveries::new(&state);

    // A child that is still working has nothing to report.
    report_child(&state, &authority, "ready", "working", ("none", None), "0");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert!(prompt_deliverer.requests().is_empty());
    assert!(!state.run_links.is_settled(&child.operation_id));

    // A finished turn opens one Message on the parent and wakes it once.
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert!(state.run_links.is_settled(&child.operation_id));
    let turn = child_result_delivery::interaction_id(
        &child.operation_id,
        &parent,
        &format!("turn_completed:{epoch}:1"),
    );
    let message = parent_message(&state, &context, &turn).await;
    assert_eq!(message["kind"], "message");
    assert_eq!(message["common"]["title"], "fix-12 finished a turn");
    let body = message["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(body.starts_with("Your child Run **fix-12** finished a turn"));
    assert!(body.contains(child.operation_id.as_str()));
    let wakes = prompt_deliverer.requests();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].session.session_id, PARENT_SESSION);
    assert!(wakes[0].handoff.starts_with("Dure inbox message: "));

    // The same outcome is not sent again, nor after a restart forgets it.
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 1);
    parent_reads_inbox(&state, &context, "read-turn").await;

    // A pending approval is its own outcome, and so is the Run's exit.
    let approval_in_turn = |attention_id: &str| {
        child_result_delivery::interaction_id(
            &child.operation_id,
            &parent,
            &format!("approval_required:{epoch}:1:{attention_id}"),
        )
    };
    report_child(
        &state,
        &authority,
        "ready",
        "working",
        ("approval_required", Some("attention-4")),
        "1",
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(
        parent_message(&state, &context, &approval_in_turn("attention-4")).await["common"]["title"],
        "fix-12 needs approval"
    );
    assert_eq!(prompt_deliverer.requests().len(), 2);

    // The same pending request is not sent again.
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 2);
    parent_reads_inbox(&state, &context, "read-approval-4").await;

    // Once answered, the child works on in the same turn and asks again. The
    // new request is a new outcome even though no turn finished in between.
    report_child(&state, &authority, "ready", "working", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    report_child(
        &state,
        &authority,
        "ready",
        "working",
        ("approval_required", Some("attention-7")),
        "1",
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(
        parent_message(&state, &context, &approval_in_turn("attention-7")).await["common"]["title"],
        "fix-12 needs approval"
    );
    assert_eq!(prompt_deliverer.requests().len(), 3);
    parent_reads_inbox(&state, &context, "read-approval-7").await;
    report_child(&state, &authority, "exited", "waiting", ("none", None), "2");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let exited = child_result_delivery::interaction_id(
        &child.operation_id,
        &parent,
        &format!("exited:{epoch}"),
    );
    assert_eq!(
        parent_message(&state, &context, &exited).await["common"]["title"],
        "fix-12 exited"
    );
    assert_eq!(prompt_deliverer.requests().len(), 4);
    assert!(state.run_links.is_settled(&child.operation_id));

    // An exited Run is finished; nothing more is observed or sent, and its
    // parent goes on waiting for nothing.
    report_child(&state, &authority, "ready", "waiting", ("none", None), "3");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 4);
    assert!(state.run_links.is_settled(&child.operation_id));
}

#[tokio::test]
async fn a_terminal_child_is_inspected_again_only_once_the_host_pass_reads_it_changed() {
    let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    let parent = ChildParent::Session(AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    });
    let epoch = authority.terminal_epoch.clone();
    let mut deliveries = ChildResultDeliveries::new(&state);
    let mut pass = HostPass::default();
    let report = |revision, lifecycle, activity, turns| {
        report_child_at(
            &state,
            &authority,
            revision,
            lifecycle,
            activity,
            ("none", None),
            turns,
        );
    };

    // Delivery inspects the working child once, and the pass then reads its
    // Host unchanged.
    report("3", "ready", "working", "0");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    host_pass_reads_child(&state, &mut pass, &authority, true).await;

    // Its turn ends, but no pass read that yet. The kept inspection stands,
    // so delivery does not ask the Host and reports nothing.
    report("4", "ready", "waiting", "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert!(prompt_deliverer.requests().is_empty());

    // The pass reads the new revision: the child is inspected again and its
    // turn reported.
    host_pass_reads_child(&state, &mut pass, &authority, true).await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let turn = child_result_delivery::interaction_id(
        &child.operation_id,
        &parent,
        &format!("turn_completed:{epoch}:1"),
    );
    assert_eq!(
        parent_message(&state, &context, &turn).await["common"]["title"],
        "fix-12 finished a turn"
    );
    assert_eq!(prompt_deliverer.requests().len(), 1);
    parent_reads_inbox(&state, &context, "read-turn").await;

    // Its Host exits. The pass can't read it, so it is inspected again and
    // its exit reported.
    report("5", "exited", "waiting", "1");
    host_pass_reads_child(&state, &mut pass, &authority, false).await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let exited = child_result_delivery::interaction_id(
        &child.operation_id,
        &parent,
        &format!("exited:{epoch}"),
    );
    assert_eq!(
        parent_message(&state, &context, &exited).await["common"]["title"],
        "fix-12 exited"
    );
    assert_eq!(prompt_deliverer.requests().len(), 2);
}

/// What the Host reports once the coordinator's Session has exited.
fn exited_parent_session() -> Value {
    json!({
        "schema_version": 1,
        "session_id": PARENT_SESSION,
        "workspace_id": PARENT_WORKSPACE,
        "session_class": "managed",
        "lifecycle": "exited",
        "provider_id": "codex",
        "runner_principal": "coordinator-runner",
        "runner_instance": "coordinator-instance",
        "channel_epoch": "1",
        "host_instance_id": "coordinator-host",
        "terminal_epoch": "coordinator-terminal",
        "output_seq": "4",
        "health": "exited",
    })
}

#[tokio::test]
async fn a_child_whose_parent_exited_is_not_reported() {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join(format!("session-{PARENT_SESSION}.json")),
        exited_parent_session().to_string(),
    )
    .unwrap();
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    // No delivery is attempted; the fixture has no wake outcome to give.
    assert!(prompt_deliverer.requests().is_empty());
}

/// Moves the child onto the chat runtime the way a committed runtime switch
/// does, and returns its new conversation.
pub(super) async fn move_child_to_chat(
    state: &ServiceState,
    agent_id: &AgentIdV1,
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
    let at_ms = source.updated_at_ms + 1;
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
    state
        .store
        .create_agent_interaction(&binding)
        .await
        .unwrap();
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

#[tokio::test]
async fn a_chat_child_reports_each_outcome_once_after_moving_from_a_terminal() {
    let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 6],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let agent = child.plan.agent_id.clone();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent)
        .await
        .unwrap()
        .unwrap();
    let parent = ChildParent::Session(AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    });
    let message = |marker: String| {
        let id = child_result_delivery::interaction_id(&child.operation_id, &parent, &marker);
        let state = &state;
        let context = &context;
        async move { parent_message(state, context, &id).await }
    };
    let mut deliveries = ChildResultDeliveries::new(&state);

    // On its terminal, the child reports through its Host.
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 1);

    // Moved into Chat, its conversation is the authority. A conversation
    // that has not finished a turn reports nothing, and neither does a turn
    // that is still running.
    let binding = move_child_to_chat(&state, &agent).await;
    let session = binding.interaction_session_id.as_str().to_owned();
    let mut chat = ChatConversation {
        binding,
        sequence: 0,
    };
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    chat.commit(
        &state,
        vec![
            chat.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
            chat.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
        ],
    )
    .await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 1);
    parent_reads_inbox(&state, &context, "read-terminal-turn").await;

    // Two requests in one turn are two outcomes, each named by its request.
    chat.commit(
        &state,
        vec![chat.ask("permission-1", AgentPendingRequestKindV1::Permission)],
    )
    .await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let approval = message(format!("approval_required:{session}:permission-1")).await;
    assert_eq!(approval["common"]["title"], "fix-12 needs approval");
    let body = approval["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(body.contains(&format!("`dure transcript {}`", agent.as_str())));
    assert!(!body.contains("dure read"));
    parent_reads_inbox(&state, &context, "read-permission").await;
    chat.commit(
        &state,
        vec![
            chat.answer("permission-1"),
            chat.ask("question-2", AgentPendingRequestKindV1::Question),
        ],
    )
    .await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(
        message(format!("input_required:{session}:question-2")).await["common"]["title"],
        "fix-12 needs input"
    );
    assert_eq!(prompt_deliverer.requests().len(), 3);
    parent_reads_inbox(&state, &context, "read-question").await;

    // The finished turn carries its answer and pull request.
    chat.commit(
        &state,
        vec![
            chat.answer("question-2"),
            chat.message(
                "answer-1",
                AgentTimelineMessageRoleV1::Assistant,
                "Fixed in https://github.com/hebbianai/dure/pull/77",
            ),
            chat.lifecycle("completed-1", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let finished = message(format!("turn_completed:{session}:completed-1")).await;
    assert_eq!(finished["common"]["title"], "fix-12 finished a turn");
    let body = finished["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(body.contains("Pull requests:\n- https://github.com/hebbianai/dure/pull/77\n"));
    assert!(
        body.contains("Final response:\n\n> Fixed in https://github.com/hebbianai/dure/pull/77\n")
    );
    assert_eq!(prompt_deliverer.requests().len(), 4);

    // Nothing is sent again, nor by a restarted control plane, which reads
    // each chat child once and replays what it already delivered.
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 4);

    // An idle child's conversation is not read until it changes: a failure
    // written without its change notice is not seen yet.
    chat.write_unannounced(
        &state,
        vec![
            chat.message("user-2", AgentTimelineMessageRoleV1::User, "And #13"),
            chat.lifecycle("started-2", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.lifecycle("failed-2", AgentTimelineLifecycleStateV1::TurnFailed),
        ],
    )
    .await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 4);
    parent_reads_inbox(&state, &context, "read-finished").await;
    chat.commit(
        &state,
        vec![chat.row(
            "error-2",
            AgentTimelineItemBodyV1::Error {
                code: "provider_error".into(),
                message: "The provider failed".into(),
            },
        )],
    )
    .await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(
        message(format!("error:{session}:failed-2")).await["common"]["title"],
        "fix-12 stopped on an error"
    );
    assert_eq!(prompt_deliverer.requests().len(), 5);
    parent_reads_inbox(&state, &context, "read-error").await;

    // A manager feed opened after launch can still discover the child,
    // but not once it has stopped, even though its Run still succeeded.
    assert_eq!(
        state.store.current_run_children().await.unwrap().as_slice(),
        std::slice::from_ref(&agent)
    );
    // A stop ends the Run's reports.
    let close = chat.stop(&state).await;
    assert!(state.store.current_run_children().await.unwrap().is_empty());
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let stopped = message(format!("stopped:{}", close.as_str())).await;
    assert_eq!(stopped["common"]["title"], "fix-12 was stopped");
    assert!(
        stopped["common"]["descriptionMarkdown"]
            .as_str()
            .unwrap()
            .contains(&format!(
                "Read its conversation with `dure transcript {}`.",
                agent.as_str()
            ))
    );
    assert_eq!(prompt_deliverer.requests().len(), 6);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 6);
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

#[tokio::test]
async fn enabling_turn_notices_waits_for_the_chat_childs_background_work() {
    use super::child_result_policy_tests::set_policy;

    let (_root, mut state, _, wakes) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed]).await;
    prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    set_policy(&state, &child, "attention").await;
    let chat = stops::finish_chat_turn(&mut state, &child.plan.agent_id).await;
    run_chat_provider(
        &mut state,
        &chat.binding,
        ProviderActivity::background_work(Some(true)),
    );
    let mut deliveries = ChildResultDeliveries::new(&state);
    delivery_pass(&state, &mut deliveries).await;
    assert!(wakes.requests().is_empty());

    // The policy changes without a new conversation row.
    set_policy(&state, &child, "all").await;
    delivery_pass(&state, &mut deliveries).await;
    assert!(wakes.requests().is_empty(), "the child is still working");

    run_chat_provider(
        &mut state,
        &chat.binding,
        ProviderActivity::background_work(Some(false)),
    );
    delivery_pass(&state, &mut deliveries).await;
    delivery_pass(&state, &mut deliveries).await;
    assert_eq!(wakes.requests().len(), 1);
}

/// A chat child that finished a turn while background work its provider
/// started still runs is working, as a terminal child whose Host shows such
/// work is: its parent hears of the turn once that work ends, though nothing
/// in the conversation changes then, and only once. A provider that doesn't
/// answer in time tells nothing, and is asked again after a while (#2723).
#[tokio::test]
async fn a_chat_childs_parent_hears_its_turn_once_its_background_work_ends() {
    let (_root, mut state, _launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 1],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let binding = move_child_to_chat(&state, &child.plan.agent_id).await;
    let session = binding.interaction_session_id.as_str().to_owned();
    let mut deliveries = ChildResultDeliveries::new(&state);
    run_chat_provider(
        &mut state,
        &binding,
        ProviderActivity::background_work(Some(true)),
    );
    let mut chat = ChatConversation {
        binding: binding.clone(),
        sequence: 0,
    };
    chat.commit(
        &state,
        vec![
            chat.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
            chat.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.message(
                "answer-1",
                AgentTimelineMessageRoleV1::Assistant,
                "Tests run in the background.",
            ),
            chat.lifecycle("completed-1", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    for _ in 0..2 {
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
    }
    assert!(prompt_deliverer.requests().is_empty());
    run_chat_provider(&mut state, &binding, ProviderActivity::Hangs);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert!(prompt_deliverer.requests().is_empty());

    // Neither does one that a restarted backend still attaches to.
    run_chat_provider(&mut state, &binding, ProviderActivity::Reports(None));
    let attach = state.agent_operations.acquire(&binding.agent_id).await;
    deliveries.minutes_later(1);
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        child_result_delivery::tick(&state, &mut deliveries),
    )
    .await
    .expect("the pass waits for no attach")
    .unwrap();
    drop(attach);
    assert!(prompt_deliverer.requests().is_empty());

    run_chat_provider(
        &mut state,
        &binding,
        ProviderActivity::background_work(Some(false)),
    );
    deliveries.minutes_later(1);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let parent = ChildParent::Session(AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    });
    let id = child_result_delivery::interaction_id(
        &child.operation_id,
        &parent,
        &format!("turn_completed:{session}:completed-1"),
    );
    assert_eq!(
        parent_message(&state, &context, &id).await["common"]["title"],
        "fix-12 finished a turn"
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 1);
}

/// hebbianai/dure#2836: a chat child's background task reported back after
/// its turn ended, and Claude began a turn by itself to work on it. Its
/// provider reads working before the conversation records that turn, which
/// holds the turn before; its parent then hears of the turn Claude ran, with
/// that turn's answer, and of the one before it not at all.
#[tokio::test]
async fn a_chat_childs_parent_hears_the_turn_its_provider_began_by_itself() {
    let (_root, mut state, _launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 1],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let binding = move_child_to_chat(&state, &child.plan.agent_id).await;
    let session = binding.interaction_session_id.as_str().to_owned();
    let mut deliveries = ChildResultDeliveries::new(&state);
    run_chat_provider(
        &mut state,
        &binding,
        ProviderActivity::Reports(Some(
            crate::hmux_session_inspection::AgentActivityEvidence {
                background_work: Some(false),
                working: true,
                ..Default::default()
            },
        )),
    );
    let mut chat = ChatConversation {
        binding: binding.clone(),
        sequence: 0,
    };
    chat.commit(
        &state,
        vec![
            chat.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
            chat.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.message(
                "answer-1",
                AgentTimelineMessageRoleV1::Assistant,
                "Tests run in the background.",
            ),
            chat.lifecycle("completed-1", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert!(prompt_deliverer.requests().is_empty());

    let own = |id: &str, turn: Option<&str>, body| AgentTimelineItemDraftV1 {
        item_id: AgentTimelineItemIdV1::new(id).unwrap(),
        turn_id: turn.map(|turn| AgentTurnIdV1::new(turn).unwrap()),
        client_message_id: Some(AgentClientMessageIdV1::new("provider-turn-1").unwrap()),
        provider_message_id: None,
        body,
        created_at_ms: chat.at_ms(),
    };
    let lifecycle = |state| AgentTimelineItemBodyV1::Lifecycle {
        state,
        detail: None,
    };
    let answer = AgentTimelineItemDraftV1 {
        client_message_id: None,
        ..own(
            "answer-own",
            None,
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::Assistant,
                markdown: "The tests passed.".into(),
            },
        )
    };
    let mutations = vec![
        AgentTimelineMutationV1::StartTurn {
            item: own(
                "started-own",
                Some("provider-turn-1"),
                lifecycle(AgentTimelineLifecycleStateV1::TurnStarted),
            ),
        },
        AgentTimelineMutationV1::Append { item: answer },
        AgentTimelineMutationV1::Append {
            item: own(
                "completed-own",
                None,
                lifecycle(AgentTimelineLifecycleStateV1::TurnCompleted),
            ),
        },
    ];
    chat.commit(&state, mutations).await;
    run_chat_provider(
        &mut state,
        &binding,
        ProviderActivity::background_work(Some(false)),
    );
    deliveries.minutes_later(1);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let parent = ChildParent::Session(AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    });
    let id = child_result_delivery::interaction_id(
        &child.operation_id,
        &parent,
        &format!("turn_completed:{session}:completed-own"),
    );
    let message = parent_message(&state, &context, &id).await;
    assert_eq!(message["common"]["title"], "fix-12 finished a turn");
    let body = message["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(body.contains("The tests passed."), "{body}");
    assert!(!body.contains("Tests run in the background."), "{body}");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 1);
}

/// A chat child whose provider session ended outside a stop is not resting:
/// its parent hears so once per ending, and still hears from it once a
/// resume started the provider again.
#[tokio::test]
async fn a_chat_child_whose_session_ended_is_reported_once_and_keeps_reporting() {
    let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let agent = child.plan.agent_id.clone();
    let parent = ChildParent::Session(AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    });
    let message = |marker: String| {
        let id = child_result_delivery::interaction_id(&child.operation_id, &parent, &marker);
        let state = &state;
        let context = &context;
        async move { parent_message(state, context, &id).await }
    };
    let mut deliveries = ChildResultDeliveries::new(&state);
    let binding = move_child_to_chat(&state, &agent).await;
    let session = binding.interaction_session_id.as_str().to_owned();
    let mut chat = ChatConversation {
        binding,
        sequence: 0,
    };
    let ready = |chat: &ChatConversation, id: &str| {
        chat.lifecycle(id, AgentTimelineLifecycleStateV1::SessionReady)
    };

    chat.commit(
        &state,
        vec![
            ready(&chat, "ready-1"),
            chat.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
            chat.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.message(
                "answer-1",
                AgentTimelineMessageRoleV1::Assistant,
                "Tests run in the background.",
            ),
            chat.lifecycle("completed-1", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(
        message(format!("turn_completed:{session}:completed-1")).await["common"]["title"],
        "fix-12 finished a turn"
    );
    assert_eq!(prompt_deliverer.requests().len(), 1);
    parent_reads_inbox(&state, &context, "read-turn-1").await;

    // Its session ends after that turn. The parent hears it once, with the
    // answer it last gave and how to start it again.
    chat.commit(
        &state,
        vec![chat.session_ended(
            "exited-1",
            json!({ "reason": "sdk_stream_failed:initialize_cwd_mismatch" }),
        )],
    )
    .await;
    for _ in 0..2 {
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
    }
    let ended = message(format!("exited:{session}:exited-1")).await;
    assert_eq!(ended["common"]["title"], "fix-12 ended its session");
    let body = ended["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(body.contains("Final response:\n\n> Tests run in the background.\n"));
    assert!(body.contains(&format!(
        "`dure transcript {agent}`. Start it again with `dure runs resume {agent} --confirm-restart`, then send it work with `dure send fix-12 <text>`."
    )));
    assert!(body.contains("outcome `exited`"));
    assert_eq!(prompt_deliverer.requests().len(), 2);
    parent_reads_inbox(&state, &context, "read-ended-1").await;

    // The Run goes on: a resume started the provider again, and its next
    // turn reaches the parent.
    chat.commit(
        &state,
        vec![
            ready(&chat, "ready-2"),
            chat.message("user-2", AgentTimelineMessageRoleV1::User, "Continue"),
            chat.lifecycle("started-2", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.message("answer-2", AgentTimelineMessageRoleV1::Assistant, "Done."),
            chat.lifecycle("completed-2", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(
        message(format!("turn_completed:{session}:completed-2")).await["common"]["title"],
        "fix-12 finished a turn"
    );
    assert_eq!(prompt_deliverer.requests().len(), 3);
    parent_reads_inbox(&state, &context, "read-turn-2").await;

    // A session that ends inside a turn is another ending, reported once,
    // also by a restarted control plane.
    chat.commit(
        &state,
        vec![
            chat.message("user-3", AgentTimelineMessageRoleV1::User, "And #13"),
            chat.lifecycle("started-3", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.session_ended("exited-3", json!({ "code": 76, "signal": null })),
        ],
    )
    .await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(
        message(format!("exited:{session}:exited-3")).await["common"]["title"],
        "fix-12 ended its session"
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 4);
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
    start_refusal: StdMutex<Option<&'static str>>,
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

/// Where the coordinator's conversation holds the input for one child
/// outcome: queued (with its state), steered into a running turn, or nowhere.
#[derive(Debug, PartialEq)]
enum Held {
    Queued(AgentQueuedTurnStateV1),
    Steered(AgentTurnIdV1),
}

async fn held(
    state: &ServiceState,
    conversation: &AgentInteractionBindingV1,
    input_id: &str,
) -> Option<Held> {
    match state
        .store
        .inspect_agent_input(
            &conversation.interaction_session_id,
            &AgentClientMessageIdV1::new(input_id).unwrap(),
        )
        .await
        .unwrap()?
    {
        AgentInputReceiptV1::Queued { receipt } => Some(Held::Queued(receipt.state)),
        AgentInputReceiptV1::Turn { receipt } => {
            assert_eq!(receipt.state, AgentTurnEffectStateV1::Accepted);
            Some(Held::Steered(receipt.intent.turn_id))
        }
    }
}

/// The coordinator's conversation rows that hold Dure's notice under
/// `input_id`, with the turn each one is in. Dure's input written as the
/// person's message fails the test.
async fn message_rows(
    state: &ServiceState,
    conversation: &AgentInteractionBindingV1,
    input_id: &str,
) -> Vec<(Option<String>, String)> {
    let Some(page) = crate::agent_conversation_outcome::read_tail(&state.store, conversation, 64)
        .await
        .unwrap()
    else {
        return Vec::new();
    };
    page.rows
        .into_iter()
        .filter(|row| row.item.client_message_id.as_ref().map(|id| id.as_str()) == Some(input_id))
        .filter_map(|row| match row.item.body {
            AgentTimelineItemBodyV1::Notice { markdown, .. } => {
                Some((row.item.turn_id.map(|turn| turn.to_string()), markdown))
            }
            body => {
                assert!(
                    !body.is_turn_input(),
                    "{input_id} is the person's message: {body:?}"
                );
                None
            }
        })
        .collect()
}

/// The input ID of the one notice row in the coordinator's conversation
/// whose text starts with `text`. Such text in the person's message fails
/// the test.
async fn message_starting(
    state: &ServiceState,
    conversation: &AgentInteractionBindingV1,
    text: &str,
) -> String {
    let page = crate::agent_conversation_outcome::read_tail(&state.store, conversation, 64)
        .await
        .unwrap()
        .unwrap();
    let ids: Vec<_> = page
        .rows
        .into_iter()
        .filter(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Notice { markdown, .. } => markdown.starts_with(text),
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                markdown,
            } => {
                assert!(
                    !markdown.starts_with(text),
                    "the person's message: {markdown}"
                );
                false
            }
            _ => false,
        })
        .filter_map(|row| row.item.client_message_id.map(|id| id.to_string()))
        .collect();
    assert_eq!(ids.len(), 1, "{ids:?}");
    ids[0].clone()
}

/// A coordinator in the middle of a turn of its own, with one linked child.
struct BusyCoordinator {
    coordinator: ChatConversation,
    provider: Arc<RecordingCommands>,
    authority: AgentCheckpointBindingAuthorityV1,
    child: AgentSpawnJournalReceiptV1,
    _repository: TempDir,
}

impl BusyCoordinator {
    async fn start(state: &ServiceState) -> Self {
        let (mut coordinator, provider) = chat_coordinator(state).await;
        let coordinator_id = coordinator.binding.agent_id.clone();
        let (child, repository) = spawn_child_linked_to(
            state,
            json!({ "parentAgent": { "agentId": coordinator_id } }),
        )
        .await;
        let authority = state
            .store
            .agent_checkpoint_binding_authority(&child.plan.agent_id)
            .await
            .unwrap()
            .unwrap();
        coordinator
            .commit(
                state,
                vec![
                    coordinator.message(
                        "coordinator-user-1",
                        AgentTimelineMessageRoleV1::User,
                        "Fix #12 with a worker",
                    ),
                    coordinator.lifecycle(
                        "coordinator-started-1",
                        AgentTimelineLifecycleStateV1::TurnStarted,
                    ),
                ],
            )
            .await;
        Self {
            coordinator,
            provider,
            authority,
            child,
            _repository: repository,
        }
    }

    async fn end_turn(&mut self, state: &ServiceState) {
        let completed = self.coordinator.lifecycle(
            "coordinator-completed-1",
            AgentTimelineLifecycleStateV1::TurnCompleted,
        );
        self.coordinator.commit(state, vec![completed]).await;
    }

    async fn queue(&self, state: &ServiceState) -> Vec<dure_app::AgentQueuedInputV1> {
        state
            .store
            .read_queued_agent_turns(&self.coordinator.binding.interaction_session_id, 0)
            .await
            .unwrap()
            .inputs
    }
}

#[tokio::test]
async fn a_busy_chat_parent_hears_each_child_outcome_once_at_its_next_step() {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let mut busy = BusyCoordinator::start(&state).await;
    let coordinator_id = busy.coordinator.binding.agent_id.clone();
    let conversation = busy.coordinator.binding.clone();
    let mut deliveries = ChildResultDeliveries::new(&state);

    // A child that is still working has nothing to report.
    report_child(
        &state,
        &busy.authority,
        "ready",
        "working",
        ("none", None),
        "0",
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert!(busy.provider.steered().is_empty());

    // A finished turn reaches the running turn, which the provider takes up
    // at its next step: it does not wait in the queue for the turn to end.
    // No terminal inbox is involved.
    report_child(
        &state,
        &busy.authority,
        "ready",
        "waiting",
        ("none", None),
        "1",
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let steers = busy.provider.steered();
    assert_eq!(steers.len(), 1);
    let finished = message_starting(&state, &conversation, &steers[0]).await;
    assert!(
        steers[0].starts_with(
            "Your child Run **fix-12** finished a turn and is waiting for more work.\n"
        )
    );
    assert!(steers[0].contains(busy.child.operation_id.as_str()));
    assert!(steers[0].contains("`dure send fix-12 <text>`"));
    assert_eq!(
        held(&state, &conversation, &finished).await,
        Some(Held::Steered(AgentTurnIdV1::new("child-turn").unwrap()))
    );
    assert_eq!(
        message_rows(&state, &conversation, &finished).await,
        [(Some("child-turn".to_owned()), steers[0].clone())]
    );
    assert!(busy.queue(&state).await.is_empty());
    assert!(prompt_deliverer.requests().is_empty());

    // The same outcome is not delivered again, nor after a restart forgets
    // it, and the running turn is neither interrupted nor followed by a turn
    // of its own.
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    crate::agent_conversation::continuation::advance(&state, &coordinator_id, None)
        .await
        .unwrap();
    assert_eq!(busy.provider.steered().len(), 1);
    assert!(busy.provider.inputs().is_empty());

    // A later outcome reaches the same turn.
    report_child(
        &state,
        &busy.authority,
        "ready",
        "working",
        ("approval_required", Some("attention-4")),
        "1",
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let steers = busy.provider.steered();
    assert_eq!(steers.len(), 2);
    assert!(steers[1].starts_with("Your child Run **fix-12** is waiting for an approval."));

    // With no turn running, the next outcome starts the coordinator's next
    // turn through its queue.
    busy.end_turn(&state).await;
    report_child(
        &state,
        &busy.authority,
        "ready",
        "waiting",
        ("none", None),
        "2",
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let queue = busy.queue(&state).await;
    assert_eq!(queue.len(), 1);
    let next = queue[0].client_message_id.to_string();
    assert_eq!(
        held(&state, &conversation, &next).await,
        Some(Held::Queued(AgentQueuedTurnStateV1::Queued))
    );
    crate::agent_conversation::continuation::advance(&state, &coordinator_id, None)
        .await
        .unwrap();
    let inputs = busy.provider.inputs();
    assert_eq!(inputs.len(), 1);
    assert!(inputs[0].starts_with("Your child Run **fix-12** finished a turn"));
    assert_eq!(
        held(&state, &conversation, &next).await,
        Some(Held::Queued(AgentQueuedTurnStateV1::Dispatched))
    );
    assert_eq!(busy.provider.steered().len(), 2);
    assert!(prompt_deliverer.requests().is_empty());

    // A stopped coordinator can't take input. The child's exit waits instead
    // of being queued or sent anywhere else.
    busy.coordinator.stop(&state).await;
    report_child(
        &state,
        &busy.authority,
        "exited",
        "waiting",
        ("none", None),
        "2",
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert!(busy.queue(&state).await.is_empty());
    assert_eq!(busy.provider.steered().len(), 2);
    assert_eq!(busy.provider.inputs().len(), 1);
    let part = state
        .store
        .child_result_notice(&busy.child.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(part.pending, None);
    assert!(prompt_deliverer.requests().is_empty());
}

#[tokio::test]
async fn a_chat_parent_whose_provider_takes_no_input_mid_turn_gets_the_outcome_after_the_turn() {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let mut busy = BusyCoordinator::start(&state).await;
    busy.provider.lack_steering();
    let coordinator_id = busy.coordinator.binding.agent_id.clone();
    let conversation = busy.coordinator.binding.clone();
    let mut deliveries = ChildResultDeliveries::new(&state);

    // The steer is refused before anything is recorded, so the running turn
    // shows nothing it never received, and the outcome waits in the queue,
    // once.
    report_child(
        &state,
        &busy.authority,
        "ready",
        "waiting",
        ("none", None),
        "1",
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    let queue = busy.queue(&state).await;
    assert_eq!(queue.len(), 1);
    let finished = queue[0].client_message_id.to_string();
    assert!(busy.provider.steered().is_empty());
    assert_eq!(
        held(&state, &conversation, &finished).await,
        Some(Held::Queued(AgentQueuedTurnStateV1::Queued))
    );
    assert!(
        message_rows(&state, &conversation, &finished)
            .await
            .is_empty()
    );
    let queue = busy.queue(&state).await;
    assert_eq!(queue.len(), 1);
    assert!(
        queue[0]
            .preview
            .starts_with("Your child Run **fix-12** finished a turn")
    );

    // The running turn is not interrupted: the queue holds the result until
    // the turn ends, and then it starts the next one.
    crate::agent_conversation::continuation::advance(&state, &coordinator_id, None)
        .await
        .unwrap();
    assert!(busy.provider.inputs().is_empty());
    busy.end_turn(&state).await;
    crate::agent_conversation::continuation::advance(&state, &coordinator_id, None)
        .await
        .unwrap();
    let inputs = busy.provider.inputs();
    assert_eq!(inputs.len(), 1);
    assert!(inputs[0].starts_with("Your child Run **fix-12** finished a turn"));
    let rows = message_rows(&state, &conversation, &finished).await;
    assert_eq!(rows.len(), 1);
    assert_ne!(rows[0].0.as_deref(), Some("child-turn"));
    assert!(prompt_deliverer.requests().is_empty());
}

#[tokio::test]
async fn an_outcome_whose_steer_its_provider_refused_is_queued_once_under_a_second_id() {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let busy = BusyCoordinator::start(&state).await;
    busy.provider.refuse_steers("turn_not_running");
    let conversation = busy.coordinator.binding.clone();
    let mut deliveries = ChildResultDeliveries::new(&state);

    report_child(
        &state,
        &busy.authority,
        "ready",
        "waiting",
        ("none", None),
        "1",
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    // The failed effect stays stored, while the person sees its queued notice once.
    let page = crate::agent_conversation_outcome::read_tail(&state.store, &conversation, 64)
        .await
        .unwrap()
        .unwrap();
    let queue = &page.queued_inputs.inputs;
    assert_eq!(queue.len(), 1);
    let requeued = queue[0].client_message_id.as_str();
    let finished = requeued
        .strip_suffix("-queued")
        .expect("the second input ID");
    let effect = state
        .store
        .agent_input_effect(
            &conversation.interaction_session_id,
            &AgentClientMessageIdV1::new(finished).unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(effect.state, AgentTurnEffectStateV1::Failed);
    assert_eq!(
        effect.provider_receipt.as_ref().unwrap()["errorCode"],
        "turn_not_running"
    );
    assert_eq!(
        effect.intent.turn_id,
        page.active_turn.as_ref().unwrap().turn_id
    );
    assert!(
        effect
            .intent
            .input
            .starts_with("Your child Run **fix-12** finished a turn")
    );
    assert!(!queue[0].preview.is_empty());
    assert!(effect.intent.input.starts_with(&queue[0].preview));
    assert!(matches!(queue[0].notice.as_ref(), Some(notice)
        if notice.kind == dure_app::AgentNoticeKindV1::ChildResults));
    assert_eq!(
        held(&state, &conversation, requeued).await,
        Some(Held::Queued(AgentQueuedTurnStateV1::Queued))
    );
    let original = page
        .rows
        .iter()
        .find(|row| {
            row.item
                .client_message_id
                .as_ref()
                .is_some_and(|id| id.as_str() == finished)
        })
        .expect("the failed journal row remains");
    assert!(
        matches!(&original.item.body, AgentTimelineItemBodyV1::ProviderEvidence { namespace, kind, value }
        if namespace == "dure.delivery" && kind == "refused_steer" && value["queuedClientMessageId"] == requeued)
    );
    let visible_rows = page
        .rows
        .iter()
        .filter(|row| {
            row.item
                .client_message_id
                .as_ref()
                .is_some_and(|id| [finished, requeued].contains(&id.as_str()))
                && row.item.body.is_turn_input()
        })
        .count();
    assert_eq!(
        visible_rows + queue.len(),
        1,
        "one visible notice for this outcome"
    );
    assert!(busy.provider.inputs().is_empty());
    assert!(prompt_deliverer.requests().is_empty());
}

async fn refused_notice_start(state: &ServiceState, code: &'static str) -> BusyCoordinator {
    let mut busy = BusyCoordinator::start(state).await;
    busy.provider.refuse_steers("turn_not_running");
    report_child(
        state,
        &busy.authority,
        "ready",
        "waiting",
        ("none", None),
        "1",
    );
    child_result_delivery::tick(state, &mut ChildResultDeliveries::new(state))
        .await
        .unwrap();
    let queued = busy.queue(state).await;
    assert_eq!(queued.len(), 1);
    let id = &queued[0].client_message_id;
    assert!(id.as_str().ends_with("-queued"));
    busy.end_turn(state).await;
    *busy.provider.start_refusal.lock().unwrap() = Some(code);
    let binding = &busy.coordinator.binding;
    crate::agent_conversation::continuation::advance(state, &binding.agent_id, None)
        .await
        .unwrap_err();
    let effect = state
        .store
        .agent_input_effect(&binding.interaction_session_id, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(effect.state, AgentTurnEffectStateV1::Failed);
    assert_eq!(effect.provider_receipt.unwrap()["errorCode"], code);
    let part = state
        .store
        .child_result_notice(&busy.child.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(part.heard, None);
    assert_eq!(part.heard_turn, None);
    assert!(part.pending.is_some());
    busy
}

#[tokio::test]
async fn a_refused_start_after_a_refused_steer_delivers_the_child_result_once() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let busy = refused_notice_start(&state, "turn_busy").await;
    *busy.provider.start_refusal.lock().unwrap() = None;
    let agent = &busy.coordinator.binding.agent_id;
    let refused = state
        .store
        .refused_child_result_start(&busy.coordinator.binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    // The loop is told when to come back, unless the pause is over already.
    match crate::agent_conversation::continuation::advance(&state, agent, None)
        .await
        .unwrap()
    {
        Some(at) => assert_eq!(at, refused.updated_at_ms + 1000),
        None => assert_eq!(busy.provider.inputs().len(), 2),
    }
    tokio::time::sleep(Duration::from_millis(1100)).await;
    for _ in 0..2 {
        crate::agent_conversation::continuation::advance(&state, agent, None)
            .await
            .unwrap();
    }
    let inputs = busy.provider.inputs();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[1], inputs[0]);
    assert!(inputs[1].contains("fix-12"));
    assert!(busy.queue(&state).await.is_empty());
    let part = state
        .store
        .child_result_notice(&busy.child.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert!(part.heard.is_some());
    assert_eq!(part.pending, None);
}

#[tokio::test]
async fn a_refused_start_stops_after_three_attempts_until_the_leads_next_turn() {
    use crate::agent_conversation::continuation::advance;

    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let busy = refused_notice_start(&state, "turn_busy").await;
    let binding = &busy.coordinator.binding;
    let agent = &binding.agent_id;
    let mut deliveries = ChildResultDeliveries::new(&state);
    for (attempts, delay) in [(1, 1000), (2, 2000), (3, 0)] {
        let refused = state
            .store
            .refused_child_result_start(&binding.interaction_session_id)
            .await
            .unwrap()
            .unwrap();
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        assert_eq!(busy.provider.inputs().len(), attempts);
        let part = state
            .store
            .child_result_notice(&busy.child.operation_id)
            .await
            .unwrap()
            .unwrap();
        assert!(part.pending.is_some());
        assert_eq!(part.heard, None);
        assert!(busy.queue(&state).await.is_empty());
        let retry = |now| crate::child_result_notices::retry(&state, binding, now);
        if attempts == 3 {
            assert_eq!(retry(i64::MAX).await.unwrap(), None);
            assert!(busy.queue(&state).await.is_empty());
            break;
        }
        let at = refused.updated_at_ms + delay;
        assert_eq!(retry(at - 1).await.unwrap(), Some(at));
        assert!(busy.queue(&state).await.is_empty());
        assert_eq!(retry(at).await.unwrap(), None);
        advance(&state, agent, None).await.unwrap_err();
    }
    *busy.provider.start_refusal.lock().unwrap() = None;
    *busy.provider.steer_refusal.lock().unwrap() = None;
    let intent = crate::agent_inbox::input_intent(
        &busy.coordinator.binding,
        "new-turn".into(),
        "Continue".into(),
    )
    .unwrap();
    state
        .agent_conversations
        .start_turn_intent(&intent, None)
        .await
        .unwrap();
    advance(&state, agent, None).await.unwrap();
    assert_eq!(busy.provider.steered(), [busy.provider.inputs()[0].clone()]);
}

#[tokio::test]
async fn a_notice_that_never_reached_the_queue_again_is_put_back_later() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let busy = refused_notice_start(&state, "turn_busy").await;
    *busy.provider.start_refusal.lock().unwrap() = None;
    let binding = &busy.coordinator.binding;
    let session = &binding.interaction_session_id;
    let refused = state
        .store
        .refused_child_result_start(session)
        .await
        .unwrap()
        .unwrap();
    // It was recorded under a new ID, and queueing it failed.
    let mut part = state
        .store
        .child_result_notice(&busy.child.operation_id)
        .await
        .unwrap()
        .unwrap();
    part.pending.as_mut().unwrap().input_id =
        dure_app::AgentClientMessageIdV1::new("child-results-unqueued").unwrap();
    state
        .store
        .put_child_result_notices(std::slice::from_ref(&part))
        .await
        .unwrap();
    state.child_result_retries.lock().unwrap().insert(
        session.clone(),
        crate::child_result_notices::Retry {
            input: refused.intent.client_message_id,
            tries: 1,
            unfinished: true,
        },
    );
    crate::agent_conversation::continuation::advance(&state, &binding.agent_id, None)
        .await
        .unwrap();
    let inputs = busy.provider.inputs();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[1], inputs[0]);
}

#[tokio::test]
async fn a_known_account_failure_holds_the_refused_notice() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let busy = refused_notice_start(&state, "authentication_failed").await;
    let binding = &busy.coordinator.binding;
    assert_eq!(
        crate::child_result_notices::retry(&state, binding, i64::MAX)
            .await
            .unwrap(),
        None
    );
    assert!(busy.queue(&state).await.is_empty());
    assert_eq!(busy.provider.inputs().len(), 1);
}

#[tokio::test]
async fn a_parent_agent_moved_into_its_terminal_reads_outcomes_in_its_session_inbox() {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed]).await;
    let (context, _) = prepare_exact_session_run(&state).await;
    // The fixture's coordinator runs in its terminal Session.
    let coordinator = manage_coordinator(&state).await;
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentAgent": { "agentId": coordinator.as_str() } }),
    )
    .await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let id = child_result_delivery::interaction_id(
        &child.operation_id,
        &ChildParent::Agent {
            agent_id: coordinator,
            session: None,
        },
        &format!("turn_completed:{}:1", authority.terminal_epoch),
    );
    assert_eq!(
        parent_message(&state, &context, &id).await["common"]["title"],
        "fix-12 finished a turn"
    );
    let wakes = prompt_deliverer.requests();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].session.session_id, PARENT_SESSION);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 1);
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

#[tokio::test]
async fn a_run_that_recorded_only_its_leads_session_reports_where_the_lead_runs_now() {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed]).await;
    coordinator_moved_session(&state).await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let earlier = AgentSpawnParentV1 {
        session_id: EARLIER_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    };
    let (child, _repository) = spawn_child_linked_to(&state, json!({ "parent": earlier })).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    // The Message keeps the ID of the parent the Run recorded, so a backend
    // that sent it before the lead moved doesn't send it again.
    let id = child_result_delivery::interaction_id(
        &child.operation_id,
        &ChildParent::Session(earlier),
        &format!("turn_completed:{}:1", authority.terminal_epoch),
    );
    assert_eq!(
        parent_message(&state, &context, &id).await["common"]["title"],
        "fix-12 finished a turn"
    );
    let wakes = prompt_deliverer.requests();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].session.session_id, PARENT_SESSION);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 1);
}

#[tokio::test]
async fn a_moved_lead_hears_what_an_old_run_does_next_not_what_it_did_weeks_ago() {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed]).await;
    coordinator_moved_session(&state).await;
    prepare_exact_session_run(&state).await;
    let earlier = json!({ "sessionId": EARLIER_SESSION, "workspaceId": PARENT_WORKSPACE });
    let (child, _repository) = spawn_child_linked_to(&state, json!({ "parent": earlier })).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    let mut pass = HostPass::default();
    let mut deliveries = ChildResultDeliveries::with_runs_from(&state, 1).await;
    for _ in 0..2 {
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        assert!(prompt_deliverer.requests().is_empty());
        host_pass_reads_child(&state, &mut pass, &authority, true).await;
    }
    report_child_at(
        &state,
        &authority,
        "4",
        "ready",
        "waiting",
        ("none", None),
        "2",
    );
    host_pass_reads_child(&state, &mut pass, &authority, true).await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 1);
}

/// Starts a child whose provider refused its first prompt, with the given
/// parent fields on its request (#4183).
async fn spawn_child_with_failed_prompt(
    state: &mut ServiceState,
    mut fields: Value,
) -> (
    AgentSpawnJournalReceiptV1,
    AgentCheckpointBindingAuthorityV1,
    TempDir,
) {
    let repository = register_child_project(state).await;
    // Claude's brief never rides its launch command: the Host is given it to type.
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude",
        crate::fixture_programs::shell().to_str().unwrap(),
        false,
    ));
    fields["providerId"] = json!("claude");
    let child = apply_registered_child(state, fields, Some("fix the issue")).await;
    assert_eq!(
        child.state,
        dure_app::AgentSpawnJournalStateV1::PromptDeliveryUncertain
    );
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    (child, authority, repository)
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

#[tokio::test]
async fn a_child_whose_first_prompt_failed_reports_its_error_to_its_parent() {
    let (_root, mut state, _launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![
            DeliveryOutcome::Fail("provider_refused", true),
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let parent = AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    };
    let (child, authority, _repository) =
        spawn_child_with_failed_prompt(&mut state, json!({ "parent": parent })).await;
    let launch_deliveries = prompt_deliverer.requests().len();
    report_claude_child(&state, &authority, "3", ("error", Some("attention-1")), "0");
    let mut deliveries = ChildResultDeliveries::new(&state);
    for _ in 0..2 {
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        let heard = prompt_deliverer.requests().split_off(launch_deliveries);
        assert_eq!(heard.len(), 1);
        assert_eq!(heard[0].session.session_id, PARENT_SESSION);
    }
    let interaction_id = child_result_delivery::interaction_id(
        &child.operation_id,
        &ChildParent::Session(parent),
        &format!("error:{}:0:attention-1", authority.terminal_epoch),
    );
    assert_eq!(
        parent_message(&state, &context, &interaction_id).await["common"]["title"],
        "fix-12 stopped on an error"
    );
}

/// An earlier backend never told of such a Run, so what an old one did then is
/// no news, and what it does next is, for a lead here or on another computer.
#[tokio::test]
async fn an_old_run_whose_first_prompt_failed_is_not_caught_up_on() {
    for parent in [
        json!({ "parent": { "sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE } }),
        json!({ "parentClient": { "clientId": COMPUTER, "agentId": "remote-lead" } }),
    ] {
        let (_root, mut state, _launcher, prompt_deliverer) = fixture_with_delivery(
            vec![LaunchOutcome::Succeed],
            vec![
                DeliveryOutcome::Fail("provider_refused", true),
                DeliveryOutcome::Succeed,
            ],
        )
        .await;
        prepare_exact_session_run(&state).await;
        let (_, authority, _repository) =
            spawn_child_with_failed_prompt(&mut state, parent.clone()).await;
        let launch_deliveries = prompt_deliverer.requests().len();
        let mut deliveries = ChildResultDeliveries::with_runs_from(&state, 1).await;
        let mut pass = HostPass::default();
        for (revision, turns, heard) in [("3", "1", 0), ("4", "2", 1)] {
            report_claude_child(&state, &authority, revision, ("none", None), turns);
            host_pass_reads_child(&state, &mut pass, &authority, true).await;
            child_result_delivery::tick(&state, &mut deliveries)
                .await
                .unwrap();
            let page = outbox_request(
                &state,
                "client_outbox.read",
                read_body_accepting(0, &["child_result"]),
            )
            .await
            .unwrap();
            let left = page["entries"].as_array().unwrap().len();
            assert_eq!(
                prompt_deliverer.requests().len() - launch_deliveries + left,
                heard,
                "{parent} {turns}"
            );
        }
    }
}

/// What a computer was told of such a Run goes on after a restart, so no
/// question it waits on stays there once the child went on.
#[tokio::test]
async fn a_computer_told_of_an_old_run_whose_first_prompt_failed_hears_the_rest() {
    let (_root, mut state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Fail("provider_refused", true)],
    )
    .await;
    let read = || read_body_accepting(0, &["child_result"]);
    outbox_request(&state, "client_outbox.read", read())
        .await
        .unwrap();
    let (_, authority, _repository) = spawn_child_with_failed_prompt(
        &mut state,
        json!({ "parentClient": { "clientId": COMPUTER, "agentId": "remote-lead" } }),
    )
    .await;
    let mut pass = HostPass::default();
    for (revision, attention, turns, outcome) in [
        ("3", ("error", Some("attention-1")), "0", "error"),
        ("4", ("none", None), "1", "turn_completed"),
    ] {
        report_claude_child(&state, &authority, revision, attention, turns);
        host_pass_reads_child(&state, &mut pass, &authority, true).await;
        // Each reading is a restarted backend's first.
        let mut deliveries = ChildResultDeliveries::with_runs_from(&state, 1).await;
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        let page = outbox_request(&state, "client_outbox.read", read())
            .await
            .unwrap();
        let entries = page["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{page}");
        assert_eq!(entries[0]["content"]["outcome"], outcome);
    }
}

#[tokio::test]
async fn old_news_is_no_news_either_once_an_unreachable_lead_is_back() {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed]).await;
    coordinator_moved_session(&state).await;
    prepare_exact_session_run(&state).await;
    let lead = state
        .hmux_identity
        .discovery_root
        .join(format!("session-{PARENT_SESSION}.json"));
    fs::write(&lead, exited_parent_session().to_string()).unwrap();
    let earlier = json!({ "sessionId": EARLIER_SESSION, "workspaceId": PARENT_WORKSPACE });
    let (child, _repository) = spawn_child_linked_to(&state, json!({ "parent": earlier })).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    let mut pass = HostPass::default();
    let mut deliveries = ChildResultDeliveries::with_runs_from(&state, 1).await;
    for back in [false, true, true] {
        if back {
            let _ = fs::remove_file(&lead);
            deliveries.minutes_later(31);
        }
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        host_pass_reads_child(&state, &mut pass, &authority, true).await;
        assert!(prompt_deliverer.requests().is_empty(), "{back}");
    }
    report_child_at(
        &state,
        &authority,
        "4",
        "ready",
        "waiting",
        ("none", None),
        "2",
    );
    host_pass_reads_child(&state, &mut pass, &authority, true).await;
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(prompt_deliverer.requests().len(), 1);
}

#[tokio::test]
async fn a_moved_lead_hears_an_old_run_that_still_works_or_waits_for_someone() {
    // What the Run shows when the control plane first reads it, and then.
    for (first, then) in [
        (
            ("working", ("none", None), "0"),
            ("waiting", ("none", None), "1"),
        ),
        (
            ("working", ("approval_required", Some("approval-1")), "1"),
            ("working", ("approval_required", Some("approval-1")), "1"),
        ),
    ] {
        let (_root, state, _launcher, prompt_deliverer) =
            fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed])
                .await;
        coordinator_moved_session(&state).await;
        prepare_exact_session_run(&state).await;
        let earlier = json!({ "sessionId": EARLIER_SESSION, "workspaceId": PARENT_WORKSPACE });
        let (child, _repository) =
            spawn_child_linked_to(&state, json!({ "parent": earlier })).await;
        let authority = state
            .store
            .agent_checkpoint_binding_authority(&child.plan.agent_id)
            .await
            .unwrap()
            .unwrap();
        let mut pass = HostPass::default();
        let mut deliveries = ChildResultDeliveries::with_runs_from(&state, 1).await;
        for (revision, (activity, attention, turns)) in [("3", first), ("4", then)] {
            report_child_at(
                &state, &authority, revision, "ready", activity, attention, turns,
            );
            host_pass_reads_child(&state, &mut pass, &authority, true).await;
            child_result_delivery::tick(&state, &mut deliveries)
                .await
                .unwrap();
        }
        assert_eq!(prompt_deliverer.requests().len(), 1, "{first:?}");
    }
}

/// A lead that heard of its child in its terminal, read it there or not, and
/// moved into Chat before a new control plane started.
struct MovedIntoChat {
    _root: TempDir,
    _repository: TempDir,
    state: ServiceState,
    child: AgentCheckpointBindingAuthorityV1,
    binding: AgentInteractionBindingV1,
    commands: Arc<RecordingCommands>,
    deliveries: ChildResultDeliveries,
}

impl MovedIntoChat {
    async fn after(read: bool) -> Self {
        let (root, state, _launcher, prompt_deliverer) =
            fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed])
                .await;
        let coordinator = manage_coordinator(&state).await;
        let (context, _) = prepare_exact_session_run(&state).await;
        // The Run recorded only the Session its lead ran in.
        let (child, repository) = spawn_linked_child(&state).await;
        let child = state
            .store
            .agent_checkpoint_binding_authority(&child.plan.agent_id)
            .await
            .unwrap()
            .unwrap();
        report_child(&state, &child, "ready", "waiting", ("none", None), "1");
        child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
        assert_eq!(prompt_deliverer.requests().len(), 1);
        if read {
            parent_reads_inbox(&state, &context, "read-before-chat").await;
        }
        let binding = move_child_to_chat(&state, &coordinator).await;
        let commands = Arc::new(RecordingCommands::default());
        state
            .agent_conversation_runtimes
            .register(binding.clone(), commands.clone())
            .unwrap();
        let deliveries = ChildResultDeliveries::new(&state);
        Self {
            _root: root,
            _repository: repository,
            state,
            child,
            binding,
            commands,
            deliveries,
        }
    }

    /// What the conversation was given or holds, after another pass.
    async fn hears(&mut self) -> Vec<String> {
        child_result_delivery::tick(&self.state, &mut self.deliveries)
            .await
            .unwrap();
        let queued = self
            .state
            .store
            .read_queued_agent_turns(&self.binding.interaction_session_id, 0)
            .await
            .unwrap()
            .inputs;
        self.commands
            .inputs()
            .into_iter()
            .chain(queued.into_iter().map(|input| input.preview))
            .collect()
    }
}

#[tokio::test]
async fn a_lead_that_moved_into_chat_hears_again_only_what_it_had_not_read() {
    let mut read = MovedIntoChat::after(true).await;
    let mut unread = MovedIntoChat::after(false).await;
    for _ in 0..3 {
        assert_eq!(read.hears().await, [""; 0]);
        let heard = unread.hears().await;
        assert_eq!(heard.len(), 1, "{heard:?}");
        assert!(heard[0].contains("fix-12"), "{heard:?}");
    }
}

#[tokio::test]
async fn a_dialog_over_a_turn_the_lead_read_in_its_terminal_stays_in_its_chat() {
    let mut lead = MovedIntoChat::after(true).await;
    assert_eq!(lead.hears().await, [""; 0]);
    let path = lead
        .state
        .hmux_identity
        .discovery_root
        .join(format!("session-{}.json", lead.child.binding.session_id));
    report_child_at(
        &lead.state,
        &lead.child,
        "4",
        "ready",
        "waiting",
        ("input_required", Some("dialog-1")),
        "1",
    );
    let mut report: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    report["agentRuntimeState"]["input_reason"] = json!("terminal_dialog");
    fs::write(&path, report.to_string()).unwrap();
    let mut pass = HostPass::default();
    host_pass_reads_child(&lead.state, &mut pass, &lead.child, true).await;
    let first = lead.hears().await;
    assert_eq!(first.len(), 1, "{first:?}");
    for _ in 0..6 {
        host_pass_reads_child(&lead.state, &mut pass, &lead.child, true).await;
        assert_eq!(lead.hears().await, first);
    }
}

/// A child moved to a new Host stops there at Claude's one-time question,
/// before its first turn on that Host.
#[tokio::test]
async fn a_lead_hears_that_its_moved_child_asks_about_code_mode() {
    let mut lead = MovedIntoChat::after(true).await;
    assert_eq!(lead.hears().await, [""; 0]);
    let path = lead
        .state
        .hmux_identity
        .discovery_root
        .join(format!("session-{}.json", lead.child.binding.session_id));
    report_child_at(
        &lead.state,
        &lead.child,
        "4",
        "ready",
        "waiting",
        ("input_required", Some("first-run-1")),
        "0",
    );
    let mut report: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    report["agentRuntimeState"]["input_reason"] = json!("first_run_prompt");
    fs::write(&path, report.to_string()).unwrap();
    let mut pass = HostPass::default();
    host_pass_reads_child(&lead.state, &mut pass, &lead.child, true).await;
    let heard = lead.hears().await;
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert!(
        heard[0].contains("is asking once whether to turn on Code Mode"),
        "{heard:?}"
    );
}

#[tokio::test]
async fn a_session_two_agents_ran_in_names_no_lead() {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    coordinator_moved_session(&state).await;
    // Another Agent ran in the earlier Session too, so nobody can say which
    // of them started the Run.
    let coordinator = AgentIdV1::new("coordinator-1").unwrap();
    let mut shared = state
        .store
        .agent_checkpoint_binding_authority(&coordinator)
        .await
        .unwrap()
        .unwrap();
    let other = AgentIdV1::new("other-lead").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: other.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: ProviderIdV1::new("provider.codex").unwrap(),
            display_name: "Other lead".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    shared.binding.agent_id = other;
    shared.binding.session_id = EARLIER_SESSION.into();
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&shared)
        .await
        .unwrap();
    let mut exited = exited_parent_session();
    exited["session_id"] = json!(EARLIER_SESSION);
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join(format!("session-{EARLIER_SESSION}.json")),
        exited.to_string(),
    )
    .unwrap();
    let earlier = json!({ "sessionId": EARLIER_SESSION, "workspaceId": PARENT_WORKSPACE });
    let (child, _repository) = spawn_child_linked_to(&state, json!({ "parent": earlier })).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert!(prompt_deliverer.requests().is_empty());
}

/// The coordinator's one Message about the child's first finished turn, or
/// none while it waits.
async fn hears_the_first_turn(
    state: &ServiceState,
    deliveries: &mut ChildResultDeliveries,
    prompt_deliverer: &FakePromptDeliverer,
) -> usize {
    child_result_delivery::tick(state, deliveries)
        .await
        .unwrap();
    prompt_deliverer.requests().len()
}

/// `gone` is what the Host reports of the lead's Session meanwhile.
async fn a_lead_hears_its_children_once_it_runs_again(gone: Value) {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed]).await;
    let coordinator = manage_coordinator(&state).await;
    let (_, session) = prepare_exact_session_run(&state).await;
    let parent = state
        .hmux_identity
        .discovery_root
        .join(format!("session-{PARENT_SESSION}.json"));
    // Without a report of its own, the fixture's Host says the Session runs.
    fs::write(&parent, gone.to_string()).unwrap();
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentAgent": { "agentId": coordinator.as_str() } }),
    )
    .await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    let mut deliveries = ChildResultDeliveries::new(&state);
    assert_eq!(
        hears_the_first_turn(&state, &mut deliveries, &prompt_deliverer).await,
        0
    );

    // The lead is brought back. Nothing asks for it: the commit announces it.
    fs::remove_file(&parent).unwrap();
    assert_eq!(
        hears_the_first_turn(&state, &mut deliveries, &prompt_deliverer).await,
        0
    );
    crate::agent_runtime_changes::announce(&state, &coordinator).await;
    assert_eq!(
        hears_the_first_turn(&state, &mut deliveries, &prompt_deliverer).await,
        1
    );
    assert_eq!(
        hears_the_first_turn(&state, &mut deliveries, &prompt_deliverer).await,
        1
    );
    assert_eq!(
        prompt_deliverer.requests()[0].session.session_id,
        session["sessionId"]
    );
}

/// One pass hands on every child's result, so it waits for no operation on an
/// Agent, such as an attach to a provider that is slow to answer (#2512). A
/// terminal child's own result waits for its operation, which may be
/// replacing that terminal.
#[tokio::test]
async fn a_busy_agent_holds_up_no_other_childs_result() {
    let (_root, state, _launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed, LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 2],
    )
    .await;
    let coordinator = manage_coordinator(&state).await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let _repository = register_child_project(&state).await;
    let mut children = Vec::new();
    for name in ["busy", "free"] {
        let child = spawn_registered_child(
            &state,
            json!({
                "parentAgent": { "agentId": coordinator.as_str() },
                "agentName": name,
                "idempotencyKey": format!("child-result-{name}"),
            }),
        )
        .await;
        let authority = state
            .store
            .agent_checkpoint_binding_authority(&child.plan.agent_id)
            .await
            .unwrap()
            .unwrap();
        report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
        let message = child_result_delivery::interaction_id(
            &child.operation_id,
            &ChildParent::Agent {
                agent_id: coordinator.clone(),
                session: None,
            },
            &format!("turn_completed:{}:1", authority.terminal_epoch),
        );
        children.push((child.plan.agent_id.clone(), message));
    }
    let _lead_operation = state.agent_operations.acquire(&coordinator).await;
    let child_operation = state.agent_operations.acquire(&children[0].0).await;
    let mut deliveries = ChildResultDeliveries::new(&state);

    let sent = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        hears_the_first_turn(&state, &mut deliveries, &prompt_deliverer),
    )
    .await
    .expect("the pass waits for no operation");
    assert_eq!(sent, 1);
    assert_eq!(
        parent_message(&state, &context, &children[1].1).await["common"]["title"],
        "free finished a turn"
    );
    parent_reads_inbox(&state, &context, "read-free").await;

    drop(child_operation);
    assert_eq!(
        hears_the_first_turn(&state, &mut deliveries, &prompt_deliverer).await,
        2
    );
    assert_eq!(
        parent_message(&state, &context, &children[0].1).await["common"]["title"],
        "busy finished a turn"
    );
}

/// No Agent reads as gone, nor its terminal as its own, before that is sure: a
/// launch and a restart record the runtime last, and a removal's stop can
/// still be refused.
#[tokio::test]
async fn an_agent_reads_as_gone_only_once_it_is() {
    let (_root, state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let running = child.plan.agent_id.clone();
    let launching = AgentIdV1::new("agent-launching").unwrap();
    let read = async |agent: &AgentIdV1| {
        let recipient = ChildParent::Agent {
            agent_id: agent.clone(),
            session: None,
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            (
                child_runtime(&state, agent).await.unwrap(),
                AgentInbox::of(&state, &recipient).await,
            )
        })
        .await
        .expect("the reads wait for no operation")
    };

    let launch = state.agent_operations.acquire(&launching).await;
    assert!(matches!(
        read(&launching).await,
        (ChildRuntime::Changing, Err(_))
    ));
    drop(launch);
    assert!(matches!(
        read(&launching).await,
        (ChildRuntime::Gone, Ok(None))
    ));

    let restart = state.agent_operations.acquire(&running).await;
    assert!(matches!(read(&running).await.0, ChildRuntime::Changing));
    drop(restart);
    assert!(matches!(read(&running).await.0, ChildRuntime::Terminal(..)));

    super::agent_stake_tests::remove(&state, &running).await;
    let removal = state.agent_operations.acquire(&running).await;
    assert!(matches!(
        read(&running).await,
        (ChildRuntime::Changing, Err(_))
    ));
    drop(removal);
    // Its stop failed and is tried again later.
    assert!(matches!(
        read(&running).await,
        (ChildRuntime::Changing, Err(_))
    ));
    super::agent_stake_tests::finish_stop(&state, &running).await;
    assert!(matches!(
        read(&running).await,
        (ChildRuntime::Stopped { .. }, Ok(None))
    ));
}

/// The same for a lead in Chat that a restarted backend still attaches to: its
/// provider isn't registered yet, so the result waits in its queue.
#[tokio::test]
async fn a_result_is_queued_for_a_chat_lead_that_is_still_attaching() {
    let (_root, state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let busy = BusyCoordinator::start(&state).await;
    let lead = busy.coordinator.binding.clone();
    assert!(
        state
            .agent_conversation_runtimes
            .retire(&lead.interaction_session_id, &lead.runtime)
            .unwrap()
    );
    report_child(
        &state,
        &busy.authority,
        "ready",
        "waiting",
        ("none", None),
        "1",
    );

    let attach = state.agent_operations.acquire(&lead.agent_id).await;
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state)),
    )
    .await
    .expect("the pass waits for no attach")
    .unwrap();

    let queue = busy.queue(&state).await;
    assert_eq!(queue.len(), 1);
    assert!(
        queue[0]
            .preview
            .starts_with("Your child Run **fix-12** finished a turn")
    );
    assert!(busy.provider.steered().is_empty());
    drop(attach);
}

#[tokio::test]
async fn a_lead_whose_session_exited_hears_its_children_once_it_runs_again() {
    a_lead_hears_its_children_once_it_runs_again(exited_parent_session()).await;
}

#[tokio::test]
async fn a_lead_whose_host_is_gone_after_a_reboot_hears_its_children_once_it_runs_again() {
    let mut rebooted = exited_parent_session();
    rebooted["lifecycle"] = json!("ready");
    rebooted["health"] = json!("stale_transport");
    a_lead_hears_its_children_once_it_runs_again(rebooted).await;
}

#[tokio::test]
async fn a_lead_whose_host_missed_a_probe_hears_its_child_a_moment_later() {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed]).await;
    let coordinator = manage_coordinator(&state).await;
    prepare_exact_session_run(&state).await;
    let lead = state
        .hmux_identity
        .discovery_root
        .join(format!("session-{PARENT_SESSION}.json"));
    let mut busy = exited_parent_session();
    busy["lifecycle"] = json!("ready");
    busy["health"] = json!("unprobed");
    fs::write(&lead, busy.to_string()).unwrap();
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentAgent": { "agentId": coordinator.as_str() } }),
    )
    .await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    let mut deliveries = ChildResultDeliveries::new(&state);
    assert_eq!(
        hears_the_first_turn(&state, &mut deliveries, &prompt_deliverer).await,
        0
    );
    // It stays silent for long, as after a reboot, and is brought back. The
    // new Host misses a probe too, which starts the wait over.
    for _ in 0..12 {
        deliveries.minutes_later(31);
        assert_eq!(
            hears_the_first_turn(&state, &mut deliveries, &prompt_deliverer).await,
            0
        );
    }
    crate::agent_runtime_changes::announce(&state, &coordinator).await;
    assert_eq!(
        hears_the_first_turn(&state, &mut deliveries, &prompt_deliverer).await,
        0
    );
    // It answers again. Nothing about its runtime changed, so nothing is
    // announced: the next try has to come soon by itself.
    fs::remove_file(&lead).unwrap();
    deliveries.minutes_later(1);
    assert_eq!(
        hears_the_first_turn(&state, &mut deliveries, &prompt_deliverer).await,
        1
    );
}

#[tokio::test]
async fn a_lead_this_backend_has_no_runtime_of_pauses_its_children_and_does_not_end_them() {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed]).await;
    prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentAgent": { "agentId": "coordinator-1" } }),
    )
    .await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    let mut deliveries = ChildResultDeliveries::new(&state);
    assert_eq!(
        hears_the_first_turn(&state, &mut deliveries, &prompt_deliverer).await,
        0
    );

    // Another Agent's change is not this lead's.
    let coordinator = manage_coordinator(&state).await;
    crate::agent_runtime_changes::announce(&state, &child.plan.agent_id).await;
    assert_eq!(
        hears_the_first_turn(&state, &mut deliveries, &prompt_deliverer).await,
        0
    );
    crate::agent_runtime_changes::announce(&state, &coordinator).await;
    assert_eq!(
        hears_the_first_turn(&state, &mut deliveries, &prompt_deliverer).await,
        1
    );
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
        let path = state.hmux_identity.discovery_root.join(format!(
            "session-{}.json",
            self.children[child].binding.session_id
        ));
        let mut session: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        change(&mut session);
        fs::write(path, session.to_string()).unwrap();
    }

    /// What waits in the lead's queue: each input's ID and the start of its
    /// text.
    async fn queue(&self, state: &ServiceState) -> Vec<(String, String)> {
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

/// Whether the conversation's readers were told its timeline or queue
/// changed since this was last asked.
fn announced(
    notifications: &mut tokio::sync::broadcast::Receiver<
        crate::agent_conversation::AgentConversationNotificationV1,
    >,
    conversation: &AgentInteractionBindingV1,
) -> bool {
    let mut told = false;
    while let Ok(notification) = notifications.try_recv() {
        told |= notification.interaction_session_id == conversation.interaction_session_id;
    }
    told
}

#[tokio::test]
async fn a_busy_chat_lead_keeps_one_notice_of_its_childrens_results_not_one_queued_input_each() {
    let (_root, state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 3], Vec::new()).await;
    let mut lead = BusyLead::start(&state, &["work-5", "work-6", "work-7"]).await;
    // Its provider takes nothing mid-turn, so every result waits for the turn.
    lead.provider.lack_steering();
    let lead_id = lead.lead.binding.agent_id.clone();
    let mut deliveries = ChildResultDeliveries::new(&state);
    let mut notifications = state.agent_conversations.notifications();

    // Each child that finishes joins the one notice that waits.
    for child in 0..3 {
        lead.report(&state, child, "waiting", ("none", None), "1");
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        let queue = lead.queue(&state).await;
        assert_eq!(queue.len(), 1, "{queue:#?}");
    }
    let queue = lead.queue(&state).await;
    assert!(
        queue[0]
            .1
            .starts_with("3 runs need a look: work-5, work-6, work-7 finished a turn\n"),
        "{queue:#?}"
    );

    // A child's newer outcome replaces its older one, and a child that works
    // again leaves the notice.
    lead.report(
        &state,
        2,
        "working",
        ("input_required", Some("question-1")),
        "1",
    );
    lead.report(&state, 1, "working", ("none", None), "1");
    announced(&mut notifications, &lead.lead.binding);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    // Its readers are told the queue says something new.
    assert!(announced(&mut notifications, &lead.lead.binding));
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 1, "{queue:#?}");
    let (notice, text) = &queue[0];
    assert!(
        text.starts_with("2 runs need a look: work-5 finished a turn · work-7 needs input\n"),
        "{text}"
    );
    assert!(text.contains("Your child Run **work-7** is waiting for input."));
    assert!(!text.contains("work-6"));

    // Nothing changes on another pass, nor after a restart.
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(lead.queue(&state).await, [(notice.clone(), text.clone())]);
    assert!(!announced(&mut notifications, &lead.lead.binding));
    assert!(lead.provider.inputs().is_empty());
    assert!(lead.provider.steered().is_empty());

    // When the turn ends, the notice starts one turn that hears both.
    lead.end_turn(&state).await;
    crate::agent_conversation::continuation::advance(&state, &lead_id, None)
        .await
        .unwrap();
    let inputs = lead.provider.inputs();
    assert_eq!(inputs.len(), 1);
    assert!(
        inputs[0].starts_with("2 runs need a look: work-5 finished a turn · work-7 needs input\n")
    );
    assert!(lead.queue(&state).await.is_empty());

    // What the lead heard is not sent again, nor after a restart.
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    crate::agent_conversation::continuation::advance(&state, &lead_id, None)
        .await
        .unwrap();
    assert_eq!(lead.provider.inputs().len(), 1);
    assert!(lead.queue(&state).await.is_empty());
    assert!(prompt_deliverer.requests().is_empty());
}

#[tokio::test]
async fn a_new_result_reaches_the_running_turn_while_the_ones_that_waited_keep_their_place() {
    let (_root, state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 3], Vec::new()).await;
    let lead = BusyLead::start(&state, &["work-5", "work-6", "work-7"]).await;
    let binding = lead.lead.binding.clone();
    // The lead's runtime is down, so nothing takes a result mid-turn.
    state
        .agent_conversation_runtimes
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    let mut deliveries = ChildResultDeliveries::new(&state);
    for child in 0..2 {
        lead.report(&state, child, "waiting", ("none", None), "1");
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
    }
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 1, "{queue:#?}");
    assert!(
        queue[0]
            .1
            .starts_with("2 runs need a look: work-5, work-6 finished a turn\n")
    );

    let notice = queue[0].clone();

    // Its runtime is back while the turn still runs: the next result reaches
    // that turn at its next step. The results that waited stay queued as
    // they were, where stopping the turn can't drop them.
    state
        .agent_conversation_runtimes
        .register(binding, lead.provider.clone())
        .unwrap();
    lead.report(&state, 2, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let steered = lead.provider.steered();
    assert_eq!(steered.len(), 1);
    assert!(steered[0].starts_with("Your child Run **work-7** finished a turn"));
    assert_eq!(lead.queue(&state).await, std::slice::from_ref(&notice));

    // A newer outcome of a child that waits reaches the turn too, and leaves
    // the notice that waits.
    lead.report(
        &state,
        0,
        "working",
        ("approval_required", Some("approval-1")),
        "1",
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let steered = lead.provider.steered();
    assert_eq!(steered.len(), 2);
    assert!(steered[1].starts_with("Your child Run **work-5** is waiting for an approval."));
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 1, "{queue:#?}");
    assert_eq!(queue[0].0, notice.0);
    assert!(
        queue[0]
            .1
            .starts_with("Your child Run **work-6** finished a turn")
    );

    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(lead.provider.steered().len(), 2);
    assert!(lead.provider.inputs().is_empty());
    assert_eq!(lead.queue(&state).await.len(), 1);
}

#[tokio::test]
async fn a_notice_the_person_withdrew_or_an_earlier_backend_delivered_is_not_sent_again() {
    let (_root, state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &["work-5", "work-6"]).await;
    lead.provider.lack_steering();
    let conversation = lead.lead.binding.clone();
    let mut deliveries = ChildResultDeliveries::new(&state);

    // An earlier backend queued work-6's finished turn under its own ID.
    let parent = ChildParent::Agent {
        agent_id: conversation.agent_id.clone(),
        session: None,
    };
    let earlier = child_result_delivery::input_id(
        &lead.runs[1].operation_id,
        &parent,
        &format!("turn_completed:{}:1", lead.children[1].terminal_epoch),
    );
    state
        .agent_conversations
        .queue_input(
            &AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: conversation.interaction_session_id.clone(),
                runtime: conversation.runtime.clone(),
                turn_id: AgentTurnIdV1::new(earlier.clone()).unwrap(),
                client_message_id: AgentClientMessageIdV1::new(earlier.clone()).unwrap(),
                input: "Your child Run **work-6** finished a turn.".into(),
                requested_at_ms: 1,
            },
            dure_app::AgentQueuedInputRouteV1::Backend(None),
            None,
        )
        .await
        .unwrap();
    lead.report(&state, 1, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let queued_ids =
        |queue: Vec<(String, String)>| queue.into_iter().map(|(id, _)| id).collect::<Vec<_>>();
    assert_eq!(queued_ids(lead.queue(&state).await), [earlier.as_str()]);

    // The person withdraws the notice of work-5's turn: it is not sent again.
    lead.report(&state, 0, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 2, "{queue:#?}");
    let notice = &queue[1].0;
    assert!(
        queue[1]
            .1
            .starts_with("Your child Run **work-5** finished a turn")
    );
    state
        .agent_conversations
        .cancel_queued(&dure_app::AgentCancelQueuedTurnV1 {
            schema_version: 1,
            interaction_session_id: conversation.interaction_session_id.clone(),
            client_message_id: AgentClientMessageIdV1::new(notice.clone()).unwrap(),
            notice_revision: None,
        })
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(queued_ids(lead.queue(&state).await), [earlier.as_str()]);

    // Its next outcome is a notice of its own again.
    lead.report(
        &state,
        0,
        "working",
        ("approval_required", Some("approval-1")),
        "1",
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 2, "{queue:#?}");
    assert!(
        queue[1]
            .1
            .starts_with("Your child Run **work-5** is waiting for an approval.")
    );
}

#[tokio::test]
async fn a_restarted_control_plane_still_takes_a_child_that_works_again_out_of_the_waiting_notice()
{
    let (_root, state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &["work-5", "work-6"]).await;
    lead.provider.lack_steering();
    for child in 0..2 {
        lead.report(&state, child, "waiting", ("none", None), "1");
    }
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 1, "{queue:#?}");
    assert!(
        queue[0]
            .1
            .starts_with("2 runs need a look: work-5, work-6 finished a turn\n")
    );

    // The control plane restarts, and work-5 works again before it looks.
    let mut restarted = ChildResultDeliveries::new(&state);
    lead.report(&state, 0, "working", ("none", None), "1");
    for _ in 0..2 {
        child_result_delivery::tick(&state, &mut restarted)
            .await
            .unwrap();
    }
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 1, "{queue:#?}");
    assert!(
        queue[0]
            .1
            .starts_with("Your child Run **work-6** finished a turn"),
        "{queue:#?}"
    );
}

#[tokio::test]
async fn a_child_back_in_the_notice_after_leaving_it_is_heard_in_a_notice_of_its_own() {
    let (_root, state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let mut lead = BusyLead::start(&state, &["work-5", "work-6"]).await;
    lead.provider.lack_steering();
    let lead_id = lead.lead.binding.agent_id.clone();
    let mut deliveries = ChildResultDeliveries::new(&state);

    // The notice that waits keeps its place and ID while its words change.
    lead.report(&state, 0, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 1, "{queue:#?}");
    let notice = queue[0].0.clone();
    lead.report(&state, 1, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 1, "{queue:#?}");
    assert_eq!(queue[0].0, notice);
    assert!(
        queue[0]
            .1
            .starts_with("2 runs need a look: work-5, work-6 finished a turn\n")
    );

    // work-6 works again and leaves; work-5's part stays, as it said first.
    lead.report(&state, 1, "working", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 1, "{queue:#?}");
    assert_eq!(queue[0].0, notice);
    assert!(
        queue[0]
            .1
            .starts_with("Your child Run **work-5** finished a turn")
    );

    // The turn ends and the notice starts the next one.
    lead.end_turn(&state).await;
    crate::agent_conversation::continuation::advance(&state, &lead_id, None)
        .await
        .unwrap();
    let inputs = lead.provider.inputs();
    assert_eq!(inputs.len(), 1);
    assert!(inputs[0].starts_with("Your child Run **work-5** finished a turn"));
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert!(lead.queue(&state).await.is_empty());

    // work-6 is idle again on the same turn, which its parent never heard:
    // it is told in a notice of its own.
    lead.report(&state, 1, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 1, "{queue:#?}");
    assert_ne!(queue[0].0, notice);
    assert!(
        queue[0]
            .1
            .starts_with("Your child Run **work-6** finished a turn")
    );
}

#[tokio::test]
async fn a_dialog_after_a_heard_turn_is_reported_when_a_restarted_control_plane_first_misses_it() {
    let (_root, state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &["work-5", "work-6"]).await;
    lead.report(&state, 0, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(lead.provider.steered().len(), 1);

    // The control plane restarts while work-5's Host says nothing, and
    // work-6's result reaches the lead.
    let mut restarted = ChildResultDeliveries::new(&state);
    lead.report_nothing(&state, 0);
    lead.report(&state, 1, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut restarted)
        .await
        .unwrap();

    // work-5's program then shows a dialog after the turn its parent heard.
    lead.open_dialog(&state, 0);
    for _ in 0..2 {
        child_result_delivery::tick(&state, &mut restarted)
            .await
            .unwrap();
    }
    let steered = lead.provider.steered();
    assert_eq!(steered.len(), 3, "{steered:#?}");
    assert!(steered[1].starts_with("Your child Run **work-6** finished a turn"));
    assert!(steered[2].starts_with("Your child Run **work-5** has a dialog open"));
}

#[tokio::test]
async fn a_wait_that_ends_on_the_turn_its_parent_heard_leaves_the_notice() {
    let (_root, state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let mut lead = BusyLead::start(&state, &["work-5"]).await;
    lead.provider.lack_steering();
    let lead_id = lead.lead.binding.agent_id.clone();
    let mut deliveries = ChildResultDeliveries::new(&state);
    lead.report(&state, 0, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    lead.end_turn(&state).await;
    crate::agent_conversation::continuation::advance(&state, &lead_id, None)
        .await
        .unwrap();
    assert_eq!(lead.provider.inputs().len(), 1);

    // A dialog after that turn waits while the lead works on it, and leaves
    // once it closes on the turn the lead heard.
    lead.open_dialog(&state, 0);
    for _ in 0..2 {
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
    }
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 1, "{queue:#?}");
    assert!(
        queue[0]
            .1
            .starts_with("Your child Run **work-5** has a dialog open")
    );
    lead.report(&state, 0, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert!(lead.queue(&state).await.is_empty());
    assert_eq!(lead.provider.inputs().len(), 1);
}

#[tokio::test]
async fn a_dialog_within_a_turn_and_the_end_of_it_each_reach_the_parent_once() {
    let (_root, state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let lead = BusyLead::start(&state, &["work-5"]).await;
    let mut deliveries = ChildResultDeliveries::new(&state);
    for (activity, attention, turns, notices) in [
        ("working", "none", "0", 0),
        ("waiting", "input_required", "0", 1),
        ("working", "none", "0", 1),
        ("waiting", "none", "1", 2),
    ] {
        let dialog = attention == "input_required";
        lead.report(
            &state,
            0,
            activity,
            (attention, dialog.then_some("dialog-1")),
            turns,
        );
        if dialog {
            lead.rewrite_report(&state, 0, |session| {
                session["agentRuntimeState"]["input_reason"] = json!("terminal_dialog");
            });
        }
        for _ in 0..2 {
            child_result_delivery::tick(&state, &mut deliveries)
                .await
                .unwrap();
            assert_eq!(lead.provider.steered().len(), notices);
        }
    }
    let messages = lead.provider.steered();
    assert!(messages[0].starts_with("Your child Run **work-5** has a dialog open"));
    assert!(messages[1].starts_with("Your child Run **work-5** finished a turn"));
}

#[tokio::test]
async fn a_heard_dialog_that_closes_on_the_heard_turn_repeats_nothing_nor_after_a_restart() {
    let (_root, state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let lead = BusyLead::start(&state, &["work-5"]).await;
    let mut deliveries = ChildResultDeliveries::new(&state);
    lead.report(&state, 0, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    lead.open_dialog(&state, 0);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let steered = lead.provider.steered();
    assert_eq!(steered.len(), 2, "{steered:#?}");
    assert!(steered[1].starts_with("Your child Run **work-5** has a dialog open"));

    // A restarted control plane, with the dialog still open, repeats nothing.
    let mut restarted = ChildResultDeliveries::new(&state);
    for _ in 0..2 {
        child_result_delivery::tick(&state, &mut restarted)
            .await
            .unwrap();
    }
    assert_eq!(lead.provider.steered().len(), 2);

    // The dialog closes on the turn the lead heard: nothing to tell.
    lead.report(&state, 0, "waiting", ("none", None), "1");
    for deliveries in [&mut deliveries, &mut restarted] {
        child_result_delivery::tick(&state, deliveries)
            .await
            .unwrap();
    }
    assert_eq!(lead.provider.steered().len(), 2);
    assert!(lead.queue(&state).await.is_empty());
}

#[tokio::test]
async fn a_restarted_control_plane_keeps_a_waiting_dialog_in_its_place() {
    let (_root, state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let mut lead = BusyLead::start(&state, &["work-5"]).await;
    lead.provider.lack_steering();
    let lead_id = lead.lead.binding.agent_id.clone();
    let mut deliveries = ChildResultDeliveries::new(&state);
    lead.report(&state, 0, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    lead.end_turn(&state).await;
    crate::agent_conversation::continuation::advance(&state, &lead_id, None)
        .await
        .unwrap();
    lead.open_dialog(&state, 0);
    for _ in 0..2 {
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
    }
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 1, "{queue:#?}");
    assert!(
        queue[0]
            .1
            .starts_with("Your child Run **work-5** has a dialog open")
    );

    // A restarted control plane knows the turn the lead heard before it
    // looks at the child, so the dialog keeps its place and its notice.
    let mut restarted = ChildResultDeliveries::new(&state);
    for _ in 0..2 {
        child_result_delivery::tick(&state, &mut restarted)
            .await
            .unwrap();
    }
    assert_eq!(lead.queue(&state).await, queue);
    assert_eq!(lead.provider.inputs().len(), 1);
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

/// A v8 read as v7 showed it before notices were typed: each notice row is
/// the user message it was, and a waiting notice is queued input without
/// its mark. Written here as main serialized it.
fn as_main_showed_it(mut read: Value) -> Value {
    for row in read["page"]["rows"].as_array_mut().unwrap() {
        let body = &mut row["item"]["body"];
        if body["type"] == "notice" {
            *body = json!({ "type": "message", "role": "user", "markdown": body["markdown"] });
        }
    }
    for input in read["page"]["queuedInputs"]["inputs"]
        .as_array_mut()
        .unwrap()
    {
        input.as_object_mut().unwrap().remove("notice");
    }
    read
}

#[tokio::test]
async fn a_v7_reader_reads_a_lead_with_notices_exactly_as_before_and_a_v8_reader_reads_them_typed()
{
    let (_root, state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &["work-5", "work-6"]).await;
    let binding = lead.lead.binding.clone();
    let mut deliveries = ChildResultDeliveries::new(&state);
    // work-5's result is steered into the running turn; then the runtime is
    // down, and work-6's waits in the queue.
    lead.report(&state, 0, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    state
        .agent_conversation_runtimes
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    lead.report(&state, 1, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();

    // A read of the queue is no observation: it waits for this backend's
    // authority, which the fixture's descriptor gives it.
    let mut state = state;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let body = json!({
        "schemaVersion": 1,
        "interactionSessionId": binding.interaction_session_id,
        "direction": "tail",
        "cursor": null,
        "limit": 64,
    });
    let read = |capability: &'static str| {
        request_over_test_connection(
            Arc::clone(&state),
            "agent_conversation.read",
            capability,
            body.clone(),
        )
    };
    let typed = read("agent_conversation.read.v8").await["result"]["read"].clone();
    let rows = typed["page"]["rows"].as_array().unwrap();
    let notices: Vec<_> = rows
        .iter()
        .filter(|row| row["item"]["body"]["type"] == "notice")
        .collect();
    assert_eq!(notices.len(), 1, "{typed:#}");
    assert_eq!(
        notices[0]["item"]["body"]["notice"]["parts"],
        json!([{
            "agentId": lead.runs[0].plan.agent_id,
            "name": "work-5",
            "outcome": "turn_completed",
        }])
    );
    let queued = &typed["page"]["queuedInputs"]["inputs"][0];
    assert_eq!(queued["notice"]["parts"][0]["name"], "work-6");
    assert!(queued["notice"]["revision"].is_string());

    let before = as_main_showed_it(typed.clone());
    let v7 = read("agent_conversation.read.v7").await["result"]["read"].clone();
    assert_eq!(
        serde_json::to_vec(&v7).unwrap(),
        serde_json::to_vec(&before).unwrap()
    );
    assert!(!serde_json::to_string(&v7).unwrap().contains("notice"));
    // The steered result is the user message main wrote, and the queued one
    // has main's three keys and nothing else.
    let steered = v7["page"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["item"]["clientMessageId"] == notices[0]["item"]["clientMessageId"])
        .unwrap();
    assert_eq!(
        serde_json::to_string(&steered["item"]["body"]).unwrap(),
        serde_json::to_string(&json!({
            "type": "message",
            "role": "user",
            "markdown": notices[0]["item"]["body"]["markdown"],
        }))
        .unwrap()
    );
    assert!(
        steered["item"]["body"]["markdown"]
            .as_str()
            .unwrap()
            .starts_with("Your child Run **work-5** finished a turn")
    );
    let v7_queued = &v7["page"]["queuedInputs"]["inputs"][0];
    let mut keys: Vec<_> = v7_queued.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["clientMessageId", "preview", "sequence"]);
    assert_eq!(v7_queued["preview"], queued["preview"]);

    // A read of the queue answers each reader in its own form too.
    let queue_body = json!({
        "schemaVersion": 1,
        "interactionSessionId": binding.interaction_session_id,
        "afterSequence": 0,
    });
    let read_queue = |capability: &'static str| {
        request_over_test_connection(
            Arc::clone(&state),
            "agent_conversation.read_queue",
            capability,
            queue_body.clone(),
        )
    };
    let queue_v7 = read_queue("agent_conversation.read_queue").await;
    assert_eq!(
        queue_v7["result"]["page"]["inputs"], v7["page"]["queuedInputs"]["inputs"],
        "{queue_v7:#}"
    );
    let queue_typed = read_queue("agent_conversation.read.v8").await;
    assert_eq!(
        queue_typed["result"]["page"]["inputs"], typed["page"]["queuedInputs"]["inputs"],
        "{queue_typed:#}"
    );
    // A user message row is written as main wrote it, key for key.
    assert_eq!(
        serde_json::to_string(&AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: "x".into(),
        })
        .unwrap(),
        r#"{"type":"message","role":"user","markdown":"x"}"#
    );

    let subscribed = subscribe_over_test_connection(
        Arc::clone(&state),
        "agent_conversation.subscribe.v7",
        body.clone(),
    )
    .await;
    assert_eq!(
        serde_json::to_vec(&subscribed["result"]["read"]).unwrap(),
        serde_json::to_vec(&before).unwrap()
    );
    let subscribed_typed =
        subscribe_over_test_connection(Arc::clone(&state), "agent_conversation.subscribe.v8", body)
            .await;
    assert_eq!(subscribed_typed["result"]["read"], typed);
}

/// Where the person pressed Stop.
pub(super) enum StopFrom {
    /// The desktop or the CLI, over the backend's connection.
    Connection,
    /// The phone, through the hub's chat.
    Phone,
}

#[tokio::test]
async fn a_notice_claude_dropped_when_the_person_stopped_the_turn_waits_again() {
    a_dropped_notice_waits_again(StopFrom::Connection).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_notice_claude_dropped_when_the_person_stopped_the_turn_on_the_phone_waits_again() {
    a_dropped_notice_waits_again(StopFrom::Phone).await;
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

async fn a_dropped_notice_waits_again(stop: StopFrom) {
    let (_root, state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let lead = BusyLead::start(&state, &["work-5"]).await;
    lead.provider.drop_steers_on_stop();
    let binding = lead.lead.binding.clone();
    let mut deliveries = ChildResultDeliveries::new(&state);
    lead.report(&state, 0, "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(lead.provider.steered().len(), 1);
    assert!(lead.queue(&state).await.is_empty());

    // The person stops the turn before Claude read the steered notice.
    let mut state = state;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    interrupt_lead(&state, &binding, stop).await;
    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 1, "{queue:#?}");
    assert!(
        queue[0]
            .1
            .starts_with("Your child Run **work-5** finished a turn")
    );

    // It is not sent again on the next pass, nor once more after a restart.
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(lead.queue(&state).await, queue);
    assert_eq!(lead.provider.steered().len(), 1);
}

#[tokio::test]
async fn a_notice_out_of_date_is_withdrawn_also_while_its_lead_is_stopped() {
    let (_root, state, _launcher, _prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed, LaunchOutcome::Succeed],
        Vec::new(),
    )
    .await;
    let busy = BusyLead::start(&state, &["fix-1", "fix-2"]).await;
    busy.provider.lack_steering();
    let mut deliveries = ChildResultDeliveries::new(&state);
    let approval = ("approval_required", Some("approval-1"));
    busy.report(&state, 0, "working", approval, "0");
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(busy.queue(&state).await.len(), 1);

    // The person stops the lead, and answers the child. It finishes that
    // turn and takes up the next.
    busy.lead.stop(&state).await;
    for (activity, turns) in [("waiting", "1"), ("working", "1")] {
        busy.report(&state, 0, activity, ("none", None), turns);
        deliveries.minutes_later(6);
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
    }
    assert_eq!(busy.queue(&state).await, []);
}

/// Stopping a turn before the provider reads a steered notice brings back
/// only the child outcomes that were actually in that notice, never an
/// outcome that only counted as heard without being sent (#2425).
#[tokio::test]
async fn stopping_a_turn_does_not_bring_back_an_outcome_that_only_counted_as_heard() {
    use crate::child_result_notices::{NoticeOutcome, NoticeUpdate};
    use dure_app::ChildOutcomeV1;

    let (_root, state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &["work-5", "work-6"]).await;
    lead.provider.drop_steers_on_stop();
    let binding = lead.lead.binding.clone();

    let real_child = &lead.children[0];
    let old_child = &lead.children[1];
    let real_run = &lead.runs[0].operation_id;
    let old_run = &lead.runs[1].operation_id;
    let parts = crate::child_result_notices::update(
        &state,
        &binding,
        vec![
            NoticeUpdate {
                operation_id: real_run.clone(),
                heard_turn: None,
                outcome: Some(NoticeOutcome {
                    marker: format!("turn_completed:{}:1", real_child.terminal_epoch),
                    outcome: ChildOutcomeV1::TurnCompleted,
                    agent_id: real_child.binding.agent_id.clone(),
                    name: "work-5".into(),
                    markdown: "Your child Run **work-5** finished a turn.\n".into(),
                    earlier_input_id: "earlier-real".into(),
                    terminal_message_id: "terminal-real".into(),
                    old_news: false,
                }),
            },
            NoticeUpdate {
                operation_id: old_run.clone(),
                heard_turn: None,
                outcome: Some(NoticeOutcome {
                    marker: format!("turn_completed:{}:1", old_child.terminal_epoch),
                    outcome: ChildOutcomeV1::TurnCompleted,
                    agent_id: old_child.binding.agent_id.clone(),
                    name: "work-6".into(),
                    markdown: "Your child Run **work-6** finished a turn.\n".into(),
                    earlier_input_id: "earlier-old".into(),
                    terminal_message_id: "terminal-old".into(),
                    old_news: true,
                }),
            },
        ],
    )
    .await
    .unwrap();
    let old_part = parts
        .iter()
        .find(|part| part.operation_id == *old_run)
        .unwrap();
    assert_eq!(old_part.heard_part, None);
    assert_eq!(lead.provider.steered().len(), 1);

    let mut state = state;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    interrupt_lead(&state, &binding, StopFrom::Connection).await;

    let queue = lead.queue(&state).await;
    assert_eq!(queue.len(), 1, "{queue:#?}");
    assert!(
        queue[0].1.contains("work-5") && !queue[0].1.contains("work-6"),
        "only work-5 was in the dropped notice: {queue:#?}"
    );
}

/// When a new Chat notice part is created for a dialog opened over a turn
/// the lead already heard (for example, while the lead was still in a
/// terminal before moving into Chat without a restart), handing the heard
/// turn to the new part keeps the dialog from being told twice (#2425).
#[tokio::test]
async fn a_new_chat_notice_part_keeps_the_turn_already_heard_in_terminal() {
    use crate::child_result_notices::{NoticeOutcome, NoticeUpdate};
    use dure_app::ChildOutcomeV1;

    let (_root, state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let lead = BusyLead::start(&state, &["work-5"]).await;
    let binding = lead.lead.binding.clone();
    let child = &lead.children[0];
    let run = &lead.runs[0].operation_id;
    let heard_turn = format!("turn_completed:{}:1", child.terminal_epoch);

    let parts = crate::child_result_notices::update(
        &state,
        &binding,
        vec![NoticeUpdate {
            operation_id: run.clone(),
            heard_turn: Some(heard_turn.clone()),
            outcome: Some(NoticeOutcome {
                marker: format!("input_required:{}:1:dialog-1", child.terminal_epoch),
                outcome: ChildOutcomeV1::InputRequired,
                agent_id: child.binding.agent_id.clone(),
                name: "work-5".into(),
                markdown: "Your child Run **work-5** has a dialog open.\n".into(),
                earlier_input_id: "earlier-dialog".into(),
                terminal_message_id: "terminal-dialog".into(),
                old_news: false,
            }),
        }],
    )
    .await
    .unwrap();
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].heard_turn.as_deref(), Some(heard_turn.as_str()));
    assert_eq!(lead.provider.steered().len(), 1);

    // Passing the already-heard turn marker now counts as heard and does not
    // overwrite the dialog's heard marker, so re-observing the dialog sends
    // nothing a second time.
    crate::child_result_notices::update(
        &state,
        &binding,
        vec![NoticeUpdate {
            operation_id: run.clone(),
            heard_turn: Some(heard_turn.clone()),
            outcome: Some(NoticeOutcome {
                marker: heard_turn.clone(),
                outcome: ChildOutcomeV1::TurnCompleted,
                agent_id: child.binding.agent_id.clone(),
                name: "work-5".into(),
                markdown: "Your child Run **work-5** finished a turn.\n".into(),
                earlier_input_id: "earlier-turn".into(),
                terminal_message_id: "terminal-turn".into(),
                old_news: false,
            }),
        }],
    )
    .await
    .unwrap();
    crate::child_result_notices::update(
        &state,
        &binding,
        vec![NoticeUpdate {
            operation_id: run.clone(),
            heard_turn: Some(heard_turn),
            outcome: Some(NoticeOutcome {
                marker: format!("input_required:{}:1:dialog-1", child.terminal_epoch),
                outcome: ChildOutcomeV1::InputRequired,
                agent_id: child.binding.agent_id.clone(),
                name: "work-5".into(),
                markdown: "Your child Run **work-5** has a dialog open.\n".into(),
                earlier_input_id: "earlier-dialog".into(),
                terminal_message_id: "terminal-dialog".into(),
                old_news: false,
            }),
        }],
    )
    .await
    .unwrap();
    assert_eq!(lead.provider.steered().len(), 1);
}

/// When a terminal child's Host record is gone (`not_found`, archived in
/// `host_absences`), child-result delivery tells the parent it exited and
/// stops retrying, and settlement reports `exited` (#2180).
#[tokio::test]
async fn a_terminal_child_with_an_archived_host_absence_reports_exited_and_stops_retrying() {
    let (_root, state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let lead = BusyLead::start(&state, &["work-5"]).await;
    let child = &lead.children[0];

    // First, the Host record is missing before any absence is recorded:
    // delivery backs off and registers the uninspected child for Host pass.
    let mut deliveries = ChildResultDeliveries::new(&state);
    lead.report_nothing(&state, 0);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert!(lead.provider.steered().is_empty());

    // Host pass probes the child and records its exact generation absent.
    state.host_absences.record(child);
    let settlement = child_result_delivery::settlement(&state, &child.binding.agent_id).await;
    assert_eq!(
        settlement.reading["state"], "exited",
        "{:?}",
        settlement.reading
    );

    deliveries.minutes_later(6);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let steered = lead.provider.steered();
    assert_eq!(steered.len(), 1, "{steered:#?}");
    assert!(
        steered[0].contains("exited"),
        "parent should hear exited: {}",
        steered[0]
    );

    // Further ticks do not retry or send anything again.
    deliveries.minutes_later(6);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(lead.provider.steered().len(), 1);
}

#[tokio::test]
async fn a_held_first_prompt_is_listed_and_only_loss_tells_the_parent_even_after_restart() {
    for said in [
        json!({"state":"let_go", "reason":"write_failed"}),
        json!({"state":"written"}),
        json!({"state":"unknown"}),
        Value::Null,
    ] {
        let (_root, mut state, _, prompts) = fixture_with_delivery(
            vec![LaunchOutcome::Succeed],
            vec![
                DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
                DeliveryOutcome::Succeed,
            ],
        )
        .await;
        let (context, _) = prepare_exact_session_run(&state).await;
        let parent = AgentSpawnParentV1 {
            session_id: PARENT_SESSION.into(),
            workspace_id: PARENT_WORKSPACE.into(),
        };
        let (child, authority, _repository) =
            spawn_child_with_failed_prompt(&mut state, json!({"parent":parent})).await;
        report_claude_child(&state, &authority, "3", ("none", None), "0");
        if said["state"] == "unknown" {
            crate::first_prompt::settle_all(&state, crate::first_prompt::FirstPrompt::Unknown)
                .await;
        } else {
            super::first_prompt_tests::host_says(&state, &child.plan.agent_id, said.clone()).await;
        }
        let page = crate::agent_spawn_children::list(
            &state,
            &json!({"schemaVersion":1, "parent":parent}),
            true,
        )
        .await
        .unwrap();
        let listed = &page["runs"][0];
        assert_eq!(listed["launchState"], "prompt_delivery_uncertain");
        assert_eq!(listed["firstPrompt"], said);
        let before = prompts.requests().len();
        let mut deliveries = ChildResultDeliveries::new(&state);
        for _ in 0..2 {
            child_result_delivery::tick(&state, &mut deliveries)
                .await
                .unwrap();
        }
        let lost = said["state"] == "let_go";
        assert_eq!(prompts.requests().len(), before + usize::from(lost));
        if lost {
            let id = child_result_delivery::interaction_id(
                &child.operation_id,
                &ChildParent::Session(parent),
                &format!("first_prompt:{}:write_failed", authority.terminal_epoch),
            );
            let message = parent_message(&state, &context, &id).await;
            let body = message["common"]["descriptionMarkdown"].as_str().unwrap();
            assert!(
                body.contains("Dure couldn't type it") && body.contains("dure send"),
                "{body}"
            );
            assert!(!body.contains("stopped on an error"), "{body}");
            state.phone_hub.shutdown().await;
            state.store.close().await;
            let (next, _, wakes, _) = reopen_fixture_service_state_with_prompt_observation(
                &state,
                state.store.database_path(),
            )
            .await;
            child_result_delivery::tick(&next, &mut ChildResultDeliveries::new(&next))
                .await
                .unwrap();
            assert!(wakes.requests().is_empty());
            parent_reads_inbox(&next, &context, "read-loss").await;
            next.host_absences.record(&authority);
            child_result_delivery::tick(&next, &mut ChildResultDeliveries::new(&next))
                .await
                .unwrap();
            assert_eq!(
                wakes.requests().len(),
                1,
                "a write failure never reported the exit"
            );
        }
        if !said.is_null() {
            assert_eq!(
                listed["settlement"]["state"],
                if lost {
                    "launch_failed"
                } else if said["state"] == "unknown" {
                    "unobservable"
                } else {
                    "working"
                },
                "{listed}"
            );
        }
    }
}

#[tokio::test]
async fn after_a_lost_first_prompt_the_parent_hears_the_question_answer_and_exit() {
    after_a_second_send(true).await;
}

#[tokio::test]
async fn a_first_prompt_loss_already_followed_by_a_turn_is_told_once_before_the_turn() {
    after_a_second_send(false).await;
}

async fn after_a_second_send(question: bool) {
    let (_root, mut state, _, prompts) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![
            DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let parent = AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    };
    let (child, authority, _repository) =
        spawn_child_with_failed_prompt(&mut state, json!({"parent":parent})).await;
    let mut deliveries = ChildResultDeliveries::new(&state);
    let mut pass = HostPass::default();
    let lost = crate::first_prompt::FirstPrompt::LetGo(
        hmux_session_protocol::FreshPromptLetGoReason::WriteFailed,
    );
    crate::first_prompt::settle_all(&state, lost).await;
    let before = prompts.requests().len();
    for (index, (revision, attention, turns)) in [
        ("3", ("none", None), "0"),
        ("4", ("input_required", Some("question-1")), "0"),
        ("5", ("none", None), "1"),
    ]
    .into_iter()
    .filter(|(revision, _, _)| question || *revision == "5")
    .enumerate()
    {
        report_claude_child(&state, &authority, revision, attention, turns);
        super::first_prompt_tests::host_says(&state, &child.plan.agent_id, lost.wire().unwrap())
            .await;
        host_pass_reads_child(&state, &mut pass, &authority, true).await;
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        assert_eq!(prompts.requests().len(), before + index + 1, "{revision}");
        parent_reads_inbox(&state, &context, &format!("read-{revision}")).await;
        assert!(
            state.child_hosts.reader().widens(&state),
            "keep inspection {revision}"
        );
    }
    if !question {
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        assert_eq!(
            prompts.requests().len(),
            before + 2,
            "the finished turn follows the loss"
        );
        parent_reads_inbox(&state, &context, "read-turn").await;
    }
    state.host_absences.record(&authority);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(
        prompts.requests().len(),
        before + if question { 4 } else { 3 }
    );
    let id = child_result_delivery::interaction_id(
        &child.operation_id,
        &ChildParent::Session(parent),
        &format!("exited:{}", authority.terminal_epoch),
    );
    parent_message(&state, &context, &id).await;
}

#[tokio::test]
async fn a_silent_first_prompt_host_does_not_delay_its_sibling() {
    let (_root, mut state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Fail(
            workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START,
            true,
        )],
    )
    .await;
    let parent = json!({"sessionId":PARENT_SESSION,"workspaceId":PARENT_WORKSPACE});
    let (_, _slow, _repository) =
        spawn_child_with_failed_prompt(&mut state, json!({"parent":parent})).await;
    let other = spawn_registered_child(
        &state,
        json!({"parent":parent, "providerId":"claude",
        "agentName":"other","idempotencyKey":"other"}),
    )
    .await;
    // The test lock silences all terminal Hosts. A Chat sibling can answer independently.
    let binding = move_child_to_chat(&state, &other.plan.agent_id).await;
    let mut chat = ChatConversation {
        binding,
        sequence: 0,
    };
    chat.commit(
        &state,
        vec![
            chat.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
            chat.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.message("answer-1", AgentTimelineMessageRoleV1::Assistant, "Fixed"),
            chat.lifecycle("completed-1", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    let _silent = crate::HMUX_TEST_QUERY_LOCK.lock().await;
    let request = json!({"schemaVersion":1,"parent":parent});
    let page = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        child_result_delivery::with_settlement_timeout(
            std::time::Duration::from_millis(1500),
            crate::agent_spawn_children::list(&state, &request, true),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    let runs = page["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    assert!(
        runs.iter()
            .any(|run| run["settlement"]["state"] == "turn_completed"),
        "{page}"
    );
    assert!(
        runs.iter().any(|run| run["firstPrompt"]["state"] == "held"
            && run["settlement"]["errorCode"] == "child_settlement_timeout"),
        "{page}"
    );
}

#[tokio::test]
async fn a_chat_parent_hears_one_first_prompt_loss_then_a_request_turn_and_exit() {
    second_send_sequence(true, "approval_required").await;
    second_send_sequence(true, "input_required").await;
}

#[tokio::test]
async fn an_inbox_parent_hears_one_first_prompt_loss_then_approval_turn_and_exit_after_restart() {
    second_send_sequence(false, "approval_required").await;
}

async fn second_send_sequence(chat: bool, request: &str) {
    let (_root, mut state, _, prompts) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![
            DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    let mut inbox = None;
    let mut lead = None;
    let parent = if chat {
        let (mut agent, provider) = chat_coordinator(&state).await;
        agent
            .commit(
                &state,
                vec![
                    agent.message("lead-user", AgentTimelineMessageRoleV1::User, "Fix"),
                    agent.lifecycle("lead-start", AgentTimelineLifecycleStateV1::TurnStarted),
                ],
            )
            .await;
        let id = agent.binding.agent_id.clone();
        lead = Some((id.clone(), provider));
        json!({"parentAgent":{"agentId":id}})
    } else {
        inbox = Some(prepare_exact_session_run(&state).await.0);
        json!({"parent":{"sessionId":PARENT_SESSION,"workspaceId":PARENT_WORKSPACE}})
    };
    let (child, authority, _repository) =
        spawn_child_with_failed_prompt(&mut state, parent.clone()).await;
    let mut deliveries = ChildResultDeliveries::new(&state);
    let mut pass = HostPass::default();
    let before = prompts.requests().len();
    for (revision, activity, attention, turns, expected) in [
        ("3", "waiting", ("none", None), "0", 1),
        ("4", "working", ("none", None), "0", 1),
        ("5", "working", (request, Some("ask")), "0", 2),
        ("6", "working", ("none", None), "0", 2),
        ("7", "waiting", ("none", None), "1", 3),
    ] {
        report_claude_child(&state, &authority, revision, attention, turns);
        let path = state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", authority.binding.session_id));
        let mut session: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        session["agentRuntimeState"]["activity"] = json!(activity);
        session["agentRuntimeState"]["fresh_prompt"] =
            json!({"state":"let_go","reason":"write_failed"});
        fs::write(path, session.to_string()).unwrap();
        host_pass_reads_child(&state, &mut pass, &authority, true).await;
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        let mut status = json!({});
        crate::agent_spawn_children::attach(&state, &child, &mut status, true, false).await;
        let expected_state = match revision {
            "3" => "launch_failed",
            "5" => request,
            "7" => "turn_completed",
            _ => "working",
        };
        assert_eq!(status["firstPrompt"]["state"], "let_go");
        assert!(status.get("settlement").is_none());
        assert_eq!(
            status["firstPrompt"]["settlement"]["state"], expected_state,
            "{revision}"
        );
        if let Some((id, provider)) = &lead {
            assert_eq!(provider.steered().len(), expected, "{revision}");
            if matches!(revision, "5" | "7") {
                deliveries = ChildResultDeliveries::new(&state);
                delivery_pass(&state, &mut deliveries).await;
                assert_eq!(provider.steered().len(), expected, "restart at {revision}");
            }
            if revision == "6" {
                assert!(
                    crate::run_links::waits_for_a_child(&state, id)
                        .await
                        .unwrap()
                );
            }
        } else {
            assert_eq!(prompts.requests().len(), before + expected, "{revision}");
            parent_reads_inbox(&state, inbox.as_ref().unwrap(), &format!("read-{revision}")).await;
            if revision == "4" || revision == "6" {
                assert!(
                    !state.run_links.is_settled(&child.operation_id),
                    "{revision}"
                );
            }
        }
    }
    if let Some((_, provider)) = lead {
        state.host_absences.record(&authority);
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        assert_eq!(provider.steered().len(), 4);
        assert_eq!(
            provider
                .steered()
                .iter()
                .filter(|s| s.contains("couldn't type"))
                .count(),
            1
        );
    } else {
        state.phone_hub.shutdown().await;
        state.store.close().await;
        let (next, _, wakes, _) = reopen_fixture_service_state_with_prompt_observation(
            &state,
            state.store.database_path(),
        )
        .await;
        next.host_absences.record(&authority);
        child_result_delivery::tick(&next, &mut ChildResultDeliveries::new(&next))
            .await
            .unwrap();
        assert_eq!(wakes.requests().len(), 1);
        let id = child_result_delivery::interaction_id(
            &child.operation_id,
            &ChildParent::Session(serde_json::from_value(parent["parent"].clone()).unwrap()),
            &format!("exited:{}", authority.terminal_epoch),
        );
        parent_message(&next, inbox.as_ref().unwrap(), &id).await;
    }
}

#[tokio::test]
async fn a_first_prompt_loss_precedes_work_a_question_or_an_answer_already_seen() {
    for (activity, attention, turns, second) in [
        ("working", ("none", None), "0", false),
        ("waiting", ("input_required", Some("question")), "0", true),
        ("working", ("approval_required", Some("approve")), "0", true),
        ("waiting", ("none", None), "1", true),
    ] {
        let (_root, mut state, _, prompts) = fixture_with_delivery(
            vec![LaunchOutcome::Succeed],
            vec![
                DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
                DeliveryOutcome::Succeed,
                DeliveryOutcome::Succeed,
            ],
        )
        .await;
        let (context, _) = prepare_exact_session_run(&state).await;
        let parent = AgentSpawnParentV1 {
            session_id: PARENT_SESSION.into(),
            workspace_id: PARENT_WORKSPACE.into(),
        };
        let (child, authority, _repo) =
            spawn_child_with_failed_prompt(&mut state, json!({"parent":parent})).await;
        report_claude_child(&state, &authority, "3", attention, turns);
        let path = state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", authority.binding.session_id));
        let mut host: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        host["agentRuntimeState"]["activity"] = json!(activity);
        host["agentRuntimeState"]["fresh_prompt"] =
            json!({"state":"let_go","reason":"person_prompt"});
        fs::write(&path, host.to_string()).unwrap();
        let mut deliveries = ChildResultDeliveries::new(&state);
        let before = prompts.requests().len();
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
        assert_eq!(prompts.requests().len(), before + 1);
        if !second {
            assert!(
                !state.run_links.is_settled(&child.operation_id),
                "the loss is history while the child works"
            );
        }
        let id = child_result_delivery::interaction_id(
            &child.operation_id,
            &ChildParent::Session(parent),
            &format!("first_prompt:{}:person_prompt", authority.terminal_epoch),
        );
        let message = parent_message(&state, &context, &id).await;
        let body = message["common"]["descriptionMarkdown"].as_str().unwrap();
        assert!(body.contains("something was typed"), "{body}");
        assert!(
            !body.contains("dure send") && !body.contains("Send it again"),
            "{body}"
        );
        parent_reads_inbox(&state, &context, "read-loss").await;
        for _ in 0..2 {
            child_result_delivery::tick(&state, &mut deliveries)
                .await
                .unwrap();
        }
        assert_eq!(prompts.requests().len(), before + 1 + usize::from(second));
        if !second {
            assert!(!state.run_links.is_settled(&child.operation_id));
        }
        if attention.1.is_some() {
            report_claude_child(&state, &authority, "4", ("none", None), "0");
            super::first_prompt_tests::host_says(
                &state,
                &child.plan.agent_id,
                json!({"state":"let_go","reason":"person_prompt"}),
            )
            .await;
            host_pass_reads_child(&state, &mut HostPass::default(), &authority, true).await;
            child_result_delivery::tick(&state, &mut deliveries)
                .await
                .unwrap();
            assert!(state.run_links.is_settled(&child.operation_id));
            let unread = state.store.unread_child_requests().await.unwrap();
            assert_eq!(unread.len(), 1);
            assert!(unread[0].0.is_settled_message());
        }
    }
}

#[tokio::test]
async fn a_first_prompt_loss_only_reports_the_exit_if_the_agent_ended_before_delivery() {
    for (reason, restart) in [
        ("write_failed", false),
        ("write_failed", true),
        ("agent_exited", false),
    ] {
        let (_root, mut state, _, prompts) = fixture_with_delivery(
            vec![LaunchOutcome::Succeed],
            vec![
                DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
                DeliveryOutcome::Succeed,
                DeliveryOutcome::Succeed,
            ],
        )
        .await;
        let (context, _) = prepare_exact_session_run(&state).await;
        let parent = AgentSpawnParentV1 {
            session_id: PARENT_SESSION.into(),
            workspace_id: PARENT_WORKSPACE.into(),
        };
        let (child, authority, _repo) =
            spawn_child_with_failed_prompt(&mut state, json!({"parent":parent})).await;
        let mut deliveries = ChildResultDeliveries::new(&state);
        let before = prompts.requests().len();
        let mut pass = HostPass::default();
        for (revision, activity, ended) in [
            ("3", "waiting", false),
            ("4", "working", false),
            ("5", "waiting", true),
        ] {
            if reason == "agent_exited" && !ended {
                continue;
            }
            if restart && ended {
                deliveries = ChildResultDeliveries::new(&state);
            }
            report_child_at(
                &state,
                &authority,
                revision,
                if ended { "exited" } else { "ready" },
                activity,
                ("none", None),
                "0",
            );
            let path = state
                .hmux_identity
                .discovery_root
                .join(format!("session-{}.json", authority.binding.session_id));
            let mut host: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            host["provider_id"] = json!("claude");
            host["agentRuntimeState"]["fresh_prompt"] = json!({"state":"let_go","reason":reason});
            fs::write(&path, host.to_string()).unwrap();
            host_pass_reads_child(&state, &mut pass, &authority, true).await;
            for _ in 0..2 {
                child_result_delivery::tick(&state, &mut deliveries)
                    .await
                    .unwrap();
            }
            parent_reads_inbox(&state, &context, &format!("read-{revision}")).await;
        }
        assert_eq!(
            prompts.requests().len(),
            before + if reason == "agent_exited" { 1 } else { 2 },
            "{reason}"
        );
        let mut shown = json!({});
        crate::agent_spawn_children::attach(&state, &child, &mut shown, true, true).await;
        assert_eq!(
            shown["settlement"]["state"],
            if reason == "agent_exited" {
                "launch_failed"
            } else {
                "exited"
            }
        );
        state.phone_hub.shutdown().await;
        state.store.close().await;
        let (next, _, wakes, _) = reopen_fixture_service_state_with_prompt_observation(
            &state,
            state.store.database_path(),
        )
        .await;
        next.host_absences.record(&authority);
        child_result_delivery::tick(&next, &mut ChildResultDeliveries::new(&next))
            .await
            .unwrap();
        assert!(wakes.requests().is_empty());
    }
}

#[tokio::test]
async fn an_unread_first_prompt_after_restart_and_a_resumed_child_keep_their_settlements() {
    let (_root, mut state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Fail(
            workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START,
            true,
        )],
    )
    .await;
    let (child, mut authority, _repo) = spawn_child_with_failed_prompt(
        &mut state,
        json!({"parent":{"sessionId":PARENT_SESSION,"workspaceId":PARENT_WORKSPACE}}),
    )
    .await;
    state.phone_hub.shutdown().await;
    state.store.close().await;
    let (next, _) = reopen_fixture_service_state(&state, state.store.database_path()).await;
    let mut listed = json!({});
    {
        let _silent = crate::HMUX_TEST_QUERY_LOCK.lock().await;
        child_result_delivery::with_settlement_timeout(
            std::time::Duration::from_millis(100),
            crate::agent_spawn_children::attach(&next, &child, &mut listed, true, true),
        )
        .await;
    }
    assert_eq!(listed["settlement"]["state"], "unavailable", "{listed}");
    super::first_prompt_tests::runs_elsewhere_now(&next, &child.plan.agent_id).await;
    authority.terminal_epoch = "the-next-terminal".into();
    for (pending, turns, expected) in [
        (true, "0", "working"),
        (false, "0", "unobservable"),
        (false, "1", "turn_completed"),
    ] {
        report_claude_child(&next, &authority, "5", ("none", None), turns);
        let path = next
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", authority.binding.session_id));
        let mut host: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        host["controllerInputPending"] = json!(pending);
        fs::write(&path, host.to_string()).unwrap();
        let mut status = json!({});
        crate::agent_spawn_children::attach(&next, &child, &mut status, true, false).await;
        assert!(status.get("settlement").is_none());
        assert_eq!(status["firstPrompt"]["state"], "unknown", "{status}");
        assert_eq!(
            status["firstPrompt"]["settlement"]["state"], expected,
            "{status}"
        );
    }
}

async fn held_child_fixture() -> (TempDir, ServiceState, FakePromptDeliverer) {
    let (root, state, _, prompts) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![
            DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    (root, state, prompts)
}

async fn report_after_loss(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
    child: &AgentSpawnJournalReceiptV1,
    revision: &str,
    approval: bool,
    turns: &str,
) {
    let attention = if approval {
        ("approval_required", Some("approve"))
    } else {
        ("none", None)
    };
    let lost = json!({"state":"let_go","reason":"write_failed"});
    report_with_prompt(state, authority, child, revision, attention, turns, lost).await;
}

async fn report_with_prompt(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
    child: &AgentSpawnJournalReceiptV1,
    revision: &str,
    attention: (&str, Option<&str>),
    turns: &str,
    prompt: Value,
) {
    report_claude_child(state, authority, revision, attention, turns);
    super::first_prompt_tests::host_says(state, &child.plan.agent_id, prompt).await;
    host_pass_reads_child(state, &mut HostPass::default(), authority, true).await;
}

async fn delivery_pass(state: &ServiceState, deliveries: &mut ChildResultDeliveries) {
    child_result_delivery::tick(state, deliveries)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_kept_held_reading_does_not_hide_the_first_prompt_loss_at_exit() {
    use crate::first_prompt::{FirstPrompt, settle_all};
    use hmux_session_protocol::FreshPromptLetGoReason::AgentExited;

    let (_root, mut state, prompts) = held_child_fixture().await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let parent = AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    };
    let (child, authority, _repo) =
        spawn_child_with_failed_prompt(&mut state, json!({"parent":parent})).await;
    report_claude_child(&state, &authority, "3", ("none", None), "0");
    super::first_prompt_tests::host_says(&state, &child.plan.agent_id, json!({"state":"held"}))
        .await;
    let mut deliveries = ChildResultDeliveries::new(&state);
    let before = prompts.requests().len();
    delivery_pass(&state, &mut deliveries).await;
    assert_eq!(prompts.requests().len(), before);
    assert_eq!(settle_all(&state, FirstPrompt::LetGo(AgentExited)).await, 1);
    state.host_absences.record(&authority);
    delivery_pass(&state, &mut deliveries).await;
    let id = child_result_delivery::interaction_id(
        &child.operation_id,
        &ChildParent::Session(parent),
        &format!("first_prompt:{}:agent_exited", authority.terminal_epoch),
    );
    let message = parent_message(&state, &context, &id).await;
    let body = message["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(
        body.contains("dure runs resume") && body.contains("keeps no copy"),
        "{body}"
    );
    parent_reads_inbox(&state, &context, "read-exit").await;
    delivery_pass(&state, &mut deliveries).await;
    assert_eq!(prompts.requests().len(), before + 1);
}

#[tokio::test]
async fn an_unread_approval_survives_a_first_prompt_loss_on_restart() {
    for policy in ["all", "none"] {
        let (_root, mut state, _) = held_child_fixture().await;
        let (context, _) = prepare_exact_session_run(&state).await;
        let (child, authority, _repo) = spawn_child_with_failed_prompt(
            &mut state,
            json!({"parent":{"sessionId":PARENT_SESSION,"workspaceId":PARENT_WORKSPACE}}),
        )
        .await;
        let mut deliveries = ChildResultDeliveries::new(&state);
        report_after_loss(&state, &authority, &child, "3", false, "0").await;
        delivery_pass(&state, &mut deliveries).await;
        parent_reads_inbox(&state, &context, "read-loss").await;
        report_after_loss(&state, &authority, &child, "4", true, "0").await;
        delivery_pass(&state, &mut deliveries).await;
        let original = state.store.unread_child_requests().await.unwrap();
        assert_eq!(original.len(), 1);
        assert!(!original[0].0.is_settled_message());
        super::child_result_policy_tests::set_policy(&state, &child, policy).await;
        let mut restarted = ChildResultDeliveries::new(&state);
        for _ in 0..2 {
            delivery_pass(&state, &mut restarted).await;
            let unread = state.store.unread_child_requests().await.unwrap();
            assert_eq!(unread.len(), 1);
            assert!(!unread[0].0.is_settled_message(), "{policy}");
            assert_eq!(unread[0].0.common().id, original[0].0.common().id);
        }
    }
}

#[tokio::test]
async fn a_chat_lead_loses_the_queued_approval_when_only_the_told_loss_remains() {
    let (_root, mut state, _) = held_child_fixture().await;
    let (mut lead, provider) = chat_coordinator(&state).await;
    lead.commit(
        &state,
        vec![
            lead.message("lead-user", AgentTimelineMessageRoleV1::User, "Fix"),
            lead.lifecycle("lead-start", AgentTimelineLifecycleStateV1::TurnStarted),
        ],
    )
    .await;
    let (child, authority, _repo) = spawn_child_with_failed_prompt(
        &mut state,
        json!({"parentAgent":{"agentId":lead.binding.agent_id}}),
    )
    .await;
    let mut deliveries = ChildResultDeliveries::new(&state);
    report_after_loss(&state, &authority, &child, "3", false, "0").await;
    delivery_pass(&state, &mut deliveries).await;
    assert_eq!(provider.steered().len(), 1);
    provider.lack_steering();
    report_after_loss(&state, &authority, &child, "4", true, "0").await;
    delivery_pass(&state, &mut deliveries).await;
    let queue = || {
        state
            .store
            .read_queued_agent_turns(&lead.binding.interaction_session_id, 0)
    };
    let waiting = queue().await.unwrap().inputs;
    assert_eq!(waiting.len(), 1);
    let mut restarted = ChildResultDeliveries::new(&state);
    delivery_pass(&state, &mut restarted).await;
    assert_eq!(queue().await.unwrap().inputs, waiting);
    report_after_loss(&state, &authority, &child, "5", false, "0").await;
    delivery_pass(&state, &mut restarted).await;
    assert!(queue().await.unwrap().inputs.is_empty());
    assert!(state.run_links.is_settled(&child.operation_id));
}

/// An agent also asks while it starts, with its first prompt still held.
#[tokio::test]
async fn a_chat_lead_hears_the_loss_after_a_question_from_the_start() {
    for (restart, queued) in [(false, false), (true, false), (false, true), (true, true)] {
        let (_root, mut state, _) = held_child_fixture().await;
        let (mut lead, provider) = chat_coordinator(&state).await;
        lead.commit(
            &state,
            vec![
                lead.message("lead-user", AgentTimelineMessageRoleV1::User, "Fix"),
                lead.lifecycle("lead-start", AgentTimelineLifecycleStateV1::TurnStarted),
            ],
        )
        .await;
        let (child, authority, _repo) = spawn_child_with_failed_prompt(
            &mut state,
            json!({"parentAgent":{"agentId":lead.binding.agent_id}}),
        )
        .await;
        if queued {
            provider.lack_steering();
        }
        let ask = ("input_required", Some("ask"));
        let lost = json!({"state":"let_go","reason":"person_prompt"});
        let mut deliveries = ChildResultDeliveries::new(&state);
        let held = json!({"state":"held"});
        report_with_prompt(&state, &authority, &child, "3", ask, "0", held).await;
        delivery_pass(&state, &mut deliveries).await;
        let heard = async || {
            let queue = state
                .store
                .read_queued_agent_turns(&lead.binding.interaction_session_id, 0)
                .await
                .unwrap()
                .inputs;
            (provider.steered().len(), queue)
        };
        let question = heard().await;
        assert_eq!(question.0 + question.1.len(), 1, "queued={queued}");
        if restart {
            deliveries = ChildResultDeliveries::new(&state);
        }
        if queued {
            // The question still waits for its lead, and the loss behind it.
            report_with_prompt(&state, &authority, &child, "4", ask, "0", lost.clone()).await;
            delivery_pass(&state, &mut deliveries).await;
            assert_eq!(heard().await, question, "restart={restart}");
        }
        report_with_prompt(&state, &authority, &child, "5", ("none", None), "0", lost).await;
        for _ in 0..2 {
            delivery_pass(&state, &mut deliveries).await;
            let told = heard().await;
            assert_ne!(told, question, "restart={restart} queued={queued}");
            assert_eq!(told.0 + told.1.len(), if queued { 1 } else { 2 });
        }
    }
}

/// A Run has one entry waiting for its lead's computer, which may sleep.
#[tokio::test]
async fn a_sleeping_computer_loses_neither_the_question_nor_the_loss_behind_it() {
    let (_root, mut state, _) = held_child_fixture().await;
    let next = async |state: &ServiceState, settle: bool| {
        let read = read_body_accepting(0, &["child_result"]);
        let page = outbox_request(state, "client_outbox.read", read)
            .await
            .unwrap();
        let entries = page["entries"].as_array().unwrap();
        assert!(entries.len() <= 1, "{page}");
        let entry = entries.first().cloned().unwrap_or_default();
        if settle {
            let settlement = json!({
                "schemaVersion": 1, "clientId": COMPUTER,
                "settlements": [{ "entryId": entry["entryId"], "outcome": "delivered" }]
            });
            outbox_request(state, "client_outbox.settle", settlement)
                .await
                .unwrap();
        }
        entry["content"]["outcome"].clone()
    };
    next(&state, false).await;
    let (child, authority, _repo) = spawn_child_with_failed_prompt(
        &mut state,
        json!({"parentClient":{"clientId":COMPUTER,"agentId":"remote-lead"}}),
    )
    .await;
    let ask = ("input_required", Some("ask"));
    let none = ("none", None);
    let lost = json!({"state":"let_go","reason":"person_prompt"});
    let mut deliveries = ChildResultDeliveries::new(&state);
    for (revision, attention, turns, prompt, settle, expected) in [
        (
            "3",
            ask,
            "0",
            json!({"state":"held"}),
            false,
            "input_required",
        ),
        ("4", ask, "0", lost.clone(), true, "input_required"),
        ("5", none, "0", lost.clone(), false, "error"),
        ("6", none, "1", lost.clone(), true, "error"),
        ("7", none, "1", lost, true, "turn_completed"),
    ] {
        report_with_prompt(
            &state, &authority, &child, revision, attention, turns, prompt,
        )
        .await;
        for _ in 0..2 {
            delivery_pass(&state, &mut deliveries).await;
        }
        assert_eq!(next(&state, settle).await, expected, "{revision}");
    }
    delivery_pass(&state, &mut deliveries).await;
    assert_eq!(next(&state, false).await, Value::Null);
}

#[tokio::test]
async fn old_first_prompt_loss_and_the_turn_or_exit_behind_it_are_old_news() {
    let here = json!({"parent":{"sessionId":PARENT_SESSION,"workspaceId":PARENT_WORKSPACE}});
    let computer = json!({"parentClient":{"clientId":COMPUTER,"agentId":"remote-lead"}});
    for (archived, parent) in [
        (false, &here),
        (true, &here),
        (false, &computer),
        (true, &computer),
    ] {
        let (_root, mut state, prompts) = held_child_fixture().await;
        prepare_exact_session_run(&state).await;
        let (child, authority, _repo) =
            spawn_child_with_failed_prompt(&mut state, parent.clone()).await;
        report_after_loss(&state, &authority, &child, "3", false, "1").await;
        if archived {
            use crate::first_prompt::{FirstPrompt, settle_all};
            use hmux_session_protocol::FreshPromptLetGoReason::WriteFailed;
            settle_all(&state, FirstPrompt::LetGo(WriteFailed)).await;
            state.host_absences.record(&authority);
        }
        let mut deliveries = ChildResultDeliveries::with_runs_from(&state, 1).await;
        let before = prompts.requests().len();
        let heard = async || {
            let read = read_body_accepting(0, &["child_result"]);
            let page = outbox_request(&state, "client_outbox.read", read)
                .await
                .unwrap();
            prompts.requests().len() - before + page["entries"].as_array().unwrap().len()
        };
        // This reading also links the computer.
        assert_eq!(heard().await, 0);
        for _ in 0..3 {
            delivery_pass(&state, &mut deliveries).await;
            assert_eq!(heard().await, 0, "archived={archived} {parent}");
        }
        if !archived {
            report_after_loss(&state, &authority, &child, "4", false, "2").await;
            delivery_pass(&state, &mut deliveries).await;
            assert_eq!(heard().await, 1, "{parent}");
        }
    }
}
