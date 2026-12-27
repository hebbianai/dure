//! A move whose target registered its own inbox before the move committed
//! (#3243). The commit parks that registration on the stopped source while
//! it holds nothing, and moves the Agent's Dispatch onto the target.
//!
//! "Holds nothing" has one exception: every new registration's own
//! `run_created` Event queues one delivery to its coordinator and one to its
//! worker. Those two count as nothing until one of them is acknowledged.

use super::*;
use agent_orchestration::contract::{
    CompleteDispatchRequest, CreateRunRequest, DispatchContextReceipt, EventAcknowledgement,
    InteractionDraft, InteractionDraftCommon, OpenInteractionRequest, ReadEventsRequest,
    ServiceError,
};
use agent_orchestration::domain::{
    Audience, AudienceGrant, CapabilityRef, DispatchState, EventCursor, InteractionId,
    MembershipRef, MessagePurpose, ParticipantRef, Revision, RoleRef, WorkerEndpointFence,
    WorkerEndpointRef,
};
use agent_orchestration::service::{create_run_target, worker_session_identity};
use dure_app::{AgentRuntimeTransitionRecordV1, WorkflowSessionGenerationV1};
use serde_json::json;
use sqlx::Row;

use crate::{OrchestrationDispatchGenerationV1, SqliteDomainStore};

const TARGET_STARTED_AT_MS: i64 = 130;

struct Move {
    store: SqliteDomainStore,
    _temp_dir: TempDir,
    started: AgentRuntimeTransitionRecordV1,
    source: WorkflowSessionGenerationV1,
    target: WorkflowSessionGenerationV1,
    /// The Agent's own Dispatch, registered by the source before the move.
    agent: DispatchContextReceipt,
}

impl Move {
    fn commit_request(&self, at_ms: i64) -> dure_app::AgentRuntimeTransitionAdvanceRequestV1 {
        advance(
            &self.started.intent.operation_id,
            self.started.journal_revision,
            AgentRuntimeTransitionAdvanceV1::Committed,
            at_ms,
        )
    }

    async fn commit(&self) -> Result<AgentRuntimeTransitionRecordV1, DomainStoreErrorV1> {
        self.store
            .advance_agent_runtime_transition(&self.commit_request(140))
            .await
    }

    async fn register_target(&self, key: &str, created_at_ms: i64) -> DispatchContextReceipt {
        register(&self.store, &self.target, key, created_at_ms)
            .await
            .unwrap()
    }

    async fn session_of(&self, context: &DispatchContextReceipt) -> WorkflowSessionGenerationV1 {
        self.store
            .orchestration_session_for_dispatch_target(
                &dure_app::TaskIdV1::new(context.target.task_id.as_str()).unwrap(),
                &dure_app::DispatchIdV1::new(context.target.dispatch_id.as_str()).unwrap(),
                i64::try_from(context.target.generation.get()).unwrap(),
            )
            .await
            .unwrap()
    }

    /// The Dispatch context a current reader of `session` resolves.
    async fn context_on(
        &self,
        context: &DispatchContextReceipt,
        session: &WorkflowSessionGenerationV1,
    ) -> DispatchContextReceipt {
        self.store
            .orchestration_dispatch_context_for_exact_session(
                &dure_app::TaskIdV1::new(context.target.task_id.as_str()).unwrap(),
                &dure_app::DispatchIdV1::new(context.target.dispatch_id.as_str()).unwrap(),
                i64::try_from(context.target.generation.get()).unwrap(),
                session,
            )
            .await
            .unwrap()
    }

    /// Asserts a commit is refused as before and changes nothing.
    async fn assert_refused(&self, registration: &DispatchContextReceipt) {
        assert!(matches!(
            self.commit().await,
            Err(DomainStoreErrorV1::IdentityConflict { .. })
        ));
        self.assert_unmoved(registration).await;
    }

    /// Asserts the move did not commit and changed nothing.
    async fn assert_unmoved(&self, registration: &DispatchContextReceipt) {
        let transition = self
            .store
            .agent_runtime_transition(&self.started.intent.operation_id)
            .await
            .unwrap();
        assert_eq!(transition.as_ref(), Some(&self.started));
        assert_eq!(
            self.store
                .agent_runtime_selection(&self.started.intent.source.agent_id)
                .await
                .unwrap(),
            Some(self.started.intent.source.clone())
        );
        assert_eq!(self.session_of(&self.agent).await, self.source);
        assert_eq!(self.session_of(registration).await, self.target);
    }

    /// The rows a move or a fold may change, in a stable order.
    async fn launches_and_endpoints(&self) -> Vec<String> {
        sqlx::query(
            r#"
            SELECT launch.dispatch_id || ' ' || launch.session_id || ' '
                || launch.runner_instance || ' ' || launch.updated_at_ms || ' '
                || authority.worker_session_json || ' ' || authority.worker_endpoint_json
                || ' ' || authority.updated_at_ms AS line
            FROM workflow_dispatch_launches AS launch
            JOIN workflow_interaction_authorities AS authority
              ON authority.dispatch_id = launch.dispatch_id
            ORDER BY launch.dispatch_id
            "#,
        )
        .fetch_all(&self.store.pool)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.get("line"))
        .collect()
    }
}

/// What a Dispatch holds: interactions, Events and deliveries.
async fn holdings(store: &SqliteDomainStore, context: &DispatchContextReceipt) -> (i64, i64, i64) {
    let dispatch_id = context.target.dispatch_id.as_str();
    let count = |sql: &'static str| async move {
        sqlx::query_scalar::<_, i64>(sql)
            .bind(dispatch_id)
            .fetch_one(&store.pool)
            .await
            .unwrap()
    };
    (
        count("SELECT COUNT(*) FROM workflow_interactions WHERE dispatch_id = ?1").await,
        count(
            "SELECT COUNT(*) FROM workflow_interaction_events
             WHERE json_extract(event_json, '$.target.dispatchId') = ?1",
        )
        .await,
        count(
            "SELECT COUNT(*) FROM workflow_interaction_deliveries AS delivery
             JOIN workflow_interaction_events AS event
               ON event.authority_key = delivery.authority_key
              AND event.cursor = delivery.event_cursor
             WHERE json_extract(event.event_json, '$.target.dispatchId') = ?1",
        )
        .await,
    )
}

/// A new registration holds its `run_created` Event and that Event's two
/// deliveries, to its coordinator and to its worker, and nothing else.
const JUST_REGISTERED: (i64, i64, i64) = (0, 1, 2);

fn neutral(
    session: &WorkflowSessionGenerationV1,
) -> agent_orchestration::domain::WorkerSessionGeneration {
    serde_json::from_value(serde_json::to_value(session).unwrap()).unwrap()
}

fn capability(name: &str, key: &str) -> CapabilityRef {
    CapabilityRef::new(format!("capability-{name}-{key}")).unwrap()
}

/// Registers `session`'s own durable inbox, as a provider's orchestration
/// server does when it starts (`run.create` for the current Session).
async fn register(
    store: &SqliteDomainStore,
    session: &WorkflowSessionGenerationV1,
    key: &str,
    created_at_ms: i64,
) -> Result<DispatchContextReceipt, ServiceError> {
    let request: CreateRunRequest = serde_json::from_value(json!({
        "schemaVersion": 1,
        "authority": { "workspaceId": "workspace-1" },
        "workflowKindRef": "workflow.existing-session-reporting",
        "task": {
            "summary": "Report the current managed session",
            "instructions": "Publish durable Markdown updates through the orchestration service."
        },
        "session": neutral(session),
        "integrationReceipt": {
            "installRootRef": "install-fixture",
            "version": "fixture-v1",
            "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "channel": "test",
            "capabilities": ["event_cursor_v1", "idempotent_delivery_receipt_v1"]
        },
        "runtimeRef": "runtime.hmux",
        "targetReference": "orchestration.current-session",
        "idempotencyKey": format!("register-{key}"),
        "createdAtMs": created_at_ms
    }))
    .unwrap();
    let target = create_run_target(&request)?;
    let worker_delivery = capability("worker-inbox", key);
    let worker_acknowledgement = capability("worker-ack", key);
    let coordinator_delivery = capability("coordinator-inbox", key);
    let coordinator_reply = capability("coordinator-reply", key);
    let context = DispatchContextReceipt {
        schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
        target: target.clone(),
        dispatch_revision: Revision::INITIAL,
        dispatch_state: DispatchState::Active,
        successor_required: false,
        participant: ParticipantRef::new(format!("participant-worker-{key}")).unwrap(),
        interaction_capability: capability("interaction", key),
        completion_capability: capability("completion", key),
        delivery_capability: worker_delivery.clone(),
        acknowledgement_capability: worker_acknowledgement.clone(),
        wake_capability: Some(capability("worker-wake", key)),
        endpoint_fence: WorkerEndpointFence {
            endpoint_ref: WorkerEndpointRef::new(format!("endpoint-{key}")).unwrap(),
            session_identity: worker_session_identity(&request.session)?,
            generation: target.generation,
            delivery_capability: worker_delivery,
            acknowledgement_capability: worker_acknowledgement,
        },
        coordinator_grant: AudienceGrant {
            membership_ref: MembershipRef::new(format!("membership-coordinator-{key}")).unwrap(),
            participant: ParticipantRef::new(format!("participant-coordinator-{key}")).unwrap(),
            roles: vec![RoleRef::new("role.coordinator").unwrap()],
            capabilities: vec![coordinator_delivery.clone(), coordinator_reply.clone()],
            delivery_capability: coordinator_delivery,
        },
        coordinator_reply_capability: coordinator_reply,
        integration_receipt: request.integration_receipt.clone(),
    };
    Ok(store
        .interaction_service()
        .create_run(request, context)
        .await?
        .context)
}

/// A Message to the worker, as a send to the Agent opens it.
fn message_to_worker(
    context: &DispatchContextReceipt,
    id: &str,
    at_ms: i64,
) -> OpenInteractionRequest {
    OpenInteractionRequest {
        schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
        idempotency_key: format!("message-{id}"),
        write_capability: context.interaction_capability.clone(),
        expected_dispatch_revision: context.dispatch_revision,
        opened_at_ms: at_ms,
        interaction: InteractionDraft::Message {
            common: InteractionDraftCommon {
                id: InteractionId::new(format!("message-{id}")).unwrap(),
                target: context.target.clone(),
                author: context.coordinator_grant.participant.clone(),
                audience: Audience {
                    grants: vec![AudienceGrant {
                        membership_ref: MembershipRef::new(format!("membership-worker-{id}"))
                            .unwrap(),
                        participant: context.participant.clone(),
                        roles: vec![RoleRef::new("role.worker").unwrap()],
                        capabilities: vec![context.delivery_capability.clone()],
                        delivery_capability: context.delivery_capability.clone(),
                    }],
                },
                title: "Message".into(),
                description_markdown: format!("Message {id}."),
            },
            purpose: MessagePurpose::Update,
        },
        sender: None,
    }
}

/// The worker's read of its inbox through `context`'s endpoint fence, from
/// the start or, acknowledging, after the cursor it acknowledges through.
fn worker_read(
    context: &DispatchContextReceipt,
    acknowledge: Option<EventCursor>,
) -> ReadEventsRequest {
    ReadEventsRequest {
        schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
        authority: context.target.authority.clone(),
        target: Some(context.target.clone()),
        participant: context.participant.clone(),
        delivery_capability: context.delivery_capability.clone(),
        endpoint_fence: Some(context.endpoint_fence.clone()),
        after: acknowledge.unwrap_or(EventCursor::BEGINNING),
        acknowledgement: acknowledge.map(|through| EventAcknowledgement {
            through,
            idempotency_key: format!("acknowledge-{}", through.get()),
            acknowledgement_capability: context.acknowledgement_capability.clone(),
        }),
        limit: 20,
        selection: None,
    }
}

fn target_authority() -> AgentCheckpointBindingAuthorityV1 {
    let AgentRuntimeBindingAuthorityV1::NativeCli {
        authority: mut target,
    } = native_authority()
    else {
        unreachable!()
    };
    target.binding.session_id = "session-b".into();
    target.binding.credential_reference_id = Some("account-b".into());
    target.binding.binding_generation = 2;
    target.binding.bound_at_ms = TARGET_STARTED_AT_MS;
    target.runner_principal = "runner-principal-b".into();
    target.runner_instance = "runner-instance-b".into();
    target.channel_epoch = "2".into();
    target.host_instance_id = "host-instance-b".into();
    target.terminal_epoch = "terminal-epoch-b".into();
    target.updated_at_ms = TARGET_STARTED_AT_MS;
    target
}

/// A native account move of `agent-1` from `session-1` to `session-b`,
/// stopped at `target_started`, with the Agent's Dispatch registered by the
/// source before the move.
async fn move_at_target_started() -> Move {
    let temp_dir = TempDir::new().unwrap();
    let store = initialized_store(&database_path(&temp_dir)).await;
    store
        .initialize_agent_runtime_selection(&native_selection())
        .await
        .unwrap();
    let AgentRuntimeBindingAuthorityV1::NativeCli {
        authority: source_authority,
    } = native_authority()
    else {
        unreachable!()
    };
    let provider = ProviderIdV1::new("claude").unwrap();
    let source =
        WorkflowSessionGenerationV1::from_checkpoint_authority(&source_authority, &provider);
    let agent = register(&store, &source, "agent", 105).await.unwrap();

    let mut plan = intent("transition-fold", "switch-fold");
    plan.target_interaction_profile = AgentInteractionProfileV1::NativeCli;
    plan.target_execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: "account-b".into(),
        credential_generation: Some("credential-b-1".into()),
    };
    let admitted = store.admit_agent_runtime_transition(&plan).await.unwrap();
    let stopped = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            admitted.journal_revision,
            AgentRuntimeTransitionAdvanceV1::SourceStopped,
            120,
        ))
        .await
        .unwrap();
    let target_authority = target_authority();
    store
        .upsert_agent_checkpoint_binding_authority(&target_authority)
        .await
        .unwrap();
    let target =
        WorkflowSessionGenerationV1::from_checkpoint_authority(&target_authority, &provider);
    let started = store
        .advance_agent_runtime_transition(&advance(
            &plan.operation_id,
            stopped.journal_revision,
            AgentRuntimeTransitionAdvanceV1::TargetStarted {
                workspace: None,
                launch_idempotency_key: Some("runtime-native-successor-key".into()),
                authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli {
                    authority: target_authority,
                }),
            },
            TARGET_STARTED_AT_MS,
        ))
        .await
        .unwrap();
    assert_eq!(started.state, AgentRuntimeTransitionStateV1::TargetStarted);
    Move {
        store,
        _temp_dir: temp_dir,
        started,
        source,
        target,
        agent,
    }
}

#[tokio::test]
async fn a_commit_parks_the_targets_empty_registration_and_moves_the_agents_dispatch() {
    let moved = move_at_target_started().await;
    // The target's provider registered its inbox 31 ms after target_started,
    // as in the report.
    let registration = moved
        .register_target("registration", TARGET_STARTED_AT_MS + 31)
        .await;
    assert_eq!(holdings(&moved.store, &registration).await, JUST_REGISTERED);

    let committed = moved.commit().await.unwrap();

    assert_eq!(committed.state, AgentRuntimeTransitionStateV1::Committed);
    assert_eq!(
        moved
            .store
            .orchestration_target_for_exact_session(&moved.target)
            .await
            .unwrap(),
        moved.agent.target
    );
    assert_eq!(moved.session_of(&moved.agent).await, moved.target);
    assert_eq!(moved.session_of(&registration).await, moved.source);
    assert_eq!(
        holdings(&moved.store, &registration).await,
        JUST_REGISTERED,
        "the move adds nothing to the parked registration"
    );
    // The parked registration's worker fence now names the stopped source.
    assert_eq!(
        moved
            .context_on(&registration, &moved.source)
            .await
            .endpoint_fence
            .session_identity,
        crate::orchestration_session_identity(&moved.source).unwrap()
    );

    // The registration's createdAtMs is its client's clock, which may read
    // before target_started: the binding generation shows it is the target's.
    let moved = move_at_target_started().await;
    let registration = moved
        .register_target("clock-behind", TARGET_STARTED_AT_MS - 5)
        .await;
    moved.commit().await.unwrap();
    assert_eq!(moved.session_of(&moved.agent).await, moved.target);
    assert_eq!(moved.session_of(&registration).await, moved.source);
}

/// A Dispatch on the target that is not its own new, empty registration is
/// kept: the commit is refused as before and changes nothing.
#[tokio::test]
async fn a_commit_keeps_refusing_a_target_registration_that_is_not_new_empty_and_its_own() {
    // Registered by the target Session under an older binding generation,
    // which this move did not start.
    let moved = move_at_target_started().await;
    let registration = moved
        .register_target("older-binding", TARGET_STARTED_AT_MS + 1)
        .await;
    sqlx::query("UPDATE workflow_runs SET coordinator_binding_generation = 1 WHERE run_id = ?1")
        .bind(registration.target.run_id.as_str())
        .execute(&moved.store.pool)
        .await
        .unwrap();
    moved.assert_refused(&registration).await;

    // The worker wrote a Message.
    let moved = move_at_target_started().await;
    let registration = moved
        .register_target("worker-wrote", TARGET_STARTED_AT_MS + 1)
        .await;
    let mut update = message_to_worker(&registration, "worker-update", TARGET_STARTED_AT_MS + 2);
    let InteractionDraft::Message { common, .. } = &mut update.interaction else {
        unreachable!()
    };
    common.author = registration.participant.clone();
    common.audience = Audience {
        grants: vec![registration.coordinator_grant.clone()],
    };
    moved
        .store
        .interaction_service()
        .open(update)
        .await
        .unwrap();
    moved.assert_refused(&registration).await;

    // A Message was delivered to the worker.
    let moved = move_at_target_started().await;
    let registration = moved
        .register_target("delivered", TARGET_STARTED_AT_MS + 1)
        .await;
    moved
        .store
        .interaction_service()
        .open(message_to_worker(
            &registration,
            "delivered",
            TARGET_STARTED_AT_MS + 2,
        ))
        .await
        .unwrap();
    moved.assert_refused(&registration).await;

    // The worker acknowledged its inbox, even only the run_created Event.
    let moved = move_at_target_started().await;
    let registration = moved
        .register_target("acknowledged", TARGET_STARTED_AT_MS + 1)
        .await;
    let read = moved
        .store
        .interaction_service()
        .read_events(worker_read(&registration, None))
        .await
        .unwrap();
    moved
        .store
        .interaction_service()
        .read_events(worker_read(&registration, Some(read.next_cursor)))
        .await
        .unwrap();
    moved.assert_refused(&registration).await;

    // The target holds a Dispatch that another Session registered.
    let moved = move_at_target_started().await;
    let registration = moved
        .register_target("not-its-own", TARGET_STARTED_AT_MS + 1)
        .await;
    sqlx::query(
        "UPDATE workflow_runs SET coordinator_session_id = 'another-session' WHERE run_id = ?1",
    )
    .bind(registration.target.run_id.as_str())
    .execute(&moved.store.pool)
    .await
    .unwrap();
    moved.assert_refused(&registration).await;
}

/// A completed registration is not folded: the existing path moves the
/// Agent's Dispatch beside it and leaves the completed one where it is.
#[tokio::test]
async fn a_completed_target_registration_is_left_where_it_is() {
    let moved = move_at_target_started().await;
    let registration = moved
        .register_target("completed", TARGET_STARTED_AT_MS + 1)
        .await;
    moved
        .store
        .interaction_service()
        .complete(CompleteDispatchRequest {
            schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
            idempotency_key: "complete-registration".into(),
            message_id: InteractionId::new("completion-registration").unwrap(),
            target: registration.target.clone(),
            expected_dispatch_revision: registration.dispatch_revision,
            completed_by: registration.participant.clone(),
            endpoint_fence: registration.endpoint_fence.clone(),
            audience: Audience {
                grants: vec![registration.coordinator_grant.clone()],
            },
            completion_capability: registration.completion_capability.clone(),
            title: "Completed".into(),
            result_markdown: "Done.".into(),
            completed_at_ms: TARGET_STARTED_AT_MS + 2,
        })
        .await
        .unwrap();

    moved.commit().await.unwrap();

    assert_eq!(moved.session_of(&moved.agent).await, moved.target);
    assert_eq!(moved.session_of(&registration).await, moved.target);
}

/// A failure between the two moves leaves both Dispatches and the move as
/// they were, and the next attempt commits.
#[tokio::test]
async fn a_failed_fold_leaves_both_dispatches_and_the_move_as_they_were() {
    let moved = move_at_target_started().await;
    let registration = moved
        .register_target("rolled-back", TARGET_STARTED_AT_MS + 1)
        .await;
    let before = moved.launches_and_endpoints().await;
    // The registration moves first; fail the second move, the Agent's.
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TRIGGER fail_second_fold_move
         BEFORE UPDATE OF session_id ON workflow_dispatch_launches
         WHEN OLD.dispatch_id = '{}'
         BEGIN SELECT RAISE(ABORT, 'fault-injected second fold move'); END",
        moved.agent.target.dispatch_id.as_str()
    )))
    .execute(&moved.store.pool)
    .await
    .unwrap();

    assert!(moved.commit().await.is_err());
    moved.assert_unmoved(&registration).await;
    assert_eq!(moved.launches_and_endpoints().await, before);

    sqlx::query("DROP TRIGGER fail_second_fold_move")
        .execute(&moved.store.pool)
        .await
        .unwrap();
    moved.commit().await.unwrap();
    assert_eq!(moved.session_of(&moved.agent).await, moved.target);
    assert_eq!(moved.session_of(&registration).await, moved.source);
}

/// Replaying the commit, running the fold again and reconciling the Agent's
/// Dispatch after it all find the move done and change nothing.
#[tokio::test]
async fn a_replayed_commit_and_a_second_fold_change_nothing() {
    let moved = move_at_target_started().await;
    let registration = moved
        .register_target("replayed", TARGET_STARTED_AT_MS + 1)
        .await;
    let committed = moved.commit().await.unwrap();
    let after = moved.launches_and_endpoints().await;
    let holdings_after = (
        holdings(&moved.store, &moved.agent).await,
        holdings(&moved.store, &registration).await,
    );

    assert_eq!(
        moved
            .store
            .advance_agent_runtime_transition(&moved.commit_request(140))
            .await
            .unwrap(),
        committed
    );
    assert_eq!(moved.launches_and_endpoints().await, after);

    // The fold itself, a second time, at a later time.
    let mut connection = moved.store.pool.acquire().await.unwrap();
    crate::agent_runtime_dispatch::rebind_committed_transition_on(&mut connection, &committed)
        .await
        .unwrap();
    drop(connection);
    assert_eq!(moved.launches_and_endpoints().await, after);

    let reconciled = moved
        .store
        .reconcile_orchestration_dispatch_runtime_transition(
            &committed.intent.source.agent_id,
            &OrchestrationDispatchGenerationV1 {
                task_id: dure_app::TaskIdV1::new(moved.agent.target.task_id.as_str()).unwrap(),
                dispatch_id: dure_app::DispatchIdV1::new(moved.agent.target.dispatch_id.as_str())
                    .unwrap(),
                generation: 1,
            },
            &moved.source,
            &moved.target,
            150,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        reconciled.dispatch_id.as_deref(),
        Some(moved.agent.target.dispatch_id.as_str())
    );
    assert_eq!(moved.launches_and_endpoints().await, after);
    assert_eq!(
        (
            holdings(&moved.store, &moved.agent).await,
            holdings(&moved.store, &registration).await,
        ),
        holdings_after
    );
}

/// A Message delivered to the Agent before the move and still unread is read
/// after it on the new Session, and nothing written through the source
/// generation's old binding lands after the commit.
#[tokio::test]
async fn an_unread_message_moves_with_the_agent_and_the_old_binding_is_refused() {
    let moved = move_at_target_started().await;
    let registration = moved
        .register_target("unread", TARGET_STARTED_AT_MS + 1)
        .await;
    let unread = moved
        .store
        .interaction_service()
        .open(message_to_worker(&moved.agent, "before-move", 125))
        .await
        .unwrap();

    moved.commit().await.unwrap();

    let current = moved.context_on(&moved.agent, &moved.target).await;
    assert_eq!(
        current.endpoint_fence.session_identity,
        crate::orchestration_session_identity(&moved.target).unwrap()
    );
    let read = moved
        .store
        .interaction_service()
        .read_events(worker_read(&current, None))
        .await
        .unwrap();
    assert!(
        read.events
            .iter()
            .any(|event| event.cursor == unread.events[0].cursor),
        "the Message opened before the move is in the Agent's inbox on its new Session"
    );

    // The old binding: the source generation's worker fence and Session.
    let service = moved.store.interaction_service();
    assert!(matches!(
        service.read_events(worker_read(&moved.agent, None)).await,
        Err(ServiceError::CapabilityDenied)
    ));
    assert!(matches!(
        service
            .read_events(worker_read(&moved.agent, Some(read.next_cursor)))
            .await,
        Err(ServiceError::CapabilityDenied)
    ));
    assert!(matches!(
        service
            .complete(CompleteDispatchRequest {
                schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
                idempotency_key: "late-completion".into(),
                message_id: InteractionId::new("late-completion").unwrap(),
                target: moved.agent.target.clone(),
                expected_dispatch_revision: moved.agent.dispatch_revision,
                completed_by: moved.agent.participant.clone(),
                endpoint_fence: moved.agent.endpoint_fence.clone(),
                audience: Audience {
                    grants: vec![moved.agent.coordinator_grant.clone()],
                },
                completion_capability: moved.agent.completion_capability.clone(),
                title: "Late".into(),
                result_markdown: "Late.".into(),
                completed_at_ms: 150,
            })
            .await,
        Err(ServiceError::CapabilityDenied)
    ));
    assert!(matches!(
        register(&moved.store, &moved.source, "late", 150).await,
        Err(ServiceError::GenerationConflict)
    ));
    assert_eq!(holdings(&moved.store, &registration).await, JUST_REGISTERED);
    // The refused acknowledgement left the Message unread.
    let delivery_state: String = sqlx::query_scalar(
        "SELECT delivery_state FROM workflow_interaction_deliveries
         WHERE event_cursor = ?1 AND participant = ?2",
    )
    .bind(i64::try_from(unread.events[0].cursor.get()).unwrap())
    .bind(current.participant.as_str())
    .fetch_one(&moved.store.pool)
    .await
    .unwrap();
    assert_ne!(delivery_state, "acknowledged");
}

/// After the commit, a send to the Agent goes to its Dispatch on the new
/// Session, and the registration parked on the stopped source gets nothing.
#[tokio::test]
async fn a_later_send_reaches_the_agents_dispatch_and_never_the_parked_one() {
    let moved = move_at_target_started().await;
    let registration = moved
        .register_target("later-send", TARGET_STARTED_AT_MS + 1)
        .await;
    moved.commit().await.unwrap();
    let agent_holdings = holdings(&moved.store, &moved.agent).await;

    // A send resolves the Agent's current Session, then its Dispatch there.
    let selected = moved
        .store
        .agent_checkpoint_binding_authority(&moved.started.intent.source.agent_id)
        .await
        .unwrap()
        .unwrap();
    let current_session = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &selected,
        &moved.started.intent.source.provider_id,
    );
    assert_eq!(current_session, moved.target);
    let target = moved
        .store
        .orchestration_target_for_exact_session(&current_session)
        .await
        .unwrap();
    assert_eq!(target, moved.agent.target);
    let current = moved.context_on(&moved.agent, &current_session).await;
    let sent = moved
        .store
        .interaction_service()
        .open(message_to_worker(&current, "after-move", 150))
        .await
        .unwrap();

    assert!(
        !sent.events.is_empty()
            && sent
                .events
                .iter()
                .all(|event| event.target == moved.agent.target)
    );
    let (interactions, events, deliveries) = holdings(&moved.store, &moved.agent).await;
    assert_eq!(interactions, agent_holdings.0 + 1);
    assert!(events > agent_holdings.1 && deliveries > agent_holdings.2);
    assert_eq!(holdings(&moved.store, &registration).await, JUST_REGISTERED);
}
