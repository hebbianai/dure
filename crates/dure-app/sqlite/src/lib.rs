//! SQLite-backed durable application state.
//!
//! This adapter persists domain identity and operation history. It deliberately
//! does not persist PTY bytes, terminal epochs or sequences, controller leases,
//! process liveness, or any other live Hmux runtime fact.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentDispatchStopStore, AgentIdV1, AgentRecordV1,
    AgentRuntimeTransitionStore, AgentSpawnJournalEventV1, AgentSpawnJournalReceiptV1,
    AgentSpawnJournalStore, AgentSpawnPlanIntentDraftV1, AgentSpawnPlanV1, AgentTimelineStore,
    ClientViewAuthorityV1, ClientViewGenerationAdvanceRequestV1, ClientViewGenerationReceiptV1,
    ClientViewIdentityV1, ClientViewNamespaceV1, ClientViewRecordV1, ClientViewWriteReceiptV1,
    ClientViewWriteRequestV1, DelegateOncePromptActivityRequestV1,
    DelegateOncePromptClaimRequestV1, DelegateOncePromptOutcomeRequestV1, DelegateOnceReceiptV1,
    DelegateOnceRequestV1, DelegateOnceSessionBindingRequestV1, DelegateOnceStartFailureRequestV1,
    DispatchIdV1, DomainStore, DomainStoreErrorV1, DomainStoreFuture, OperationEventIdV1,
    OperationEventV1, OperationIdV1, OperationReceiptV1, PluginApplyJournalEventV2,
    PluginApplyJournalReceiptV2, PluginApplyJournalStore, PluginNativeApplyAuthorityStore,
    PluginNativeOwnershipKeyV2, PluginNativeOwnershipReceiptV2,
    PluginNativePhysicalTargetBindingV2, ProjectIdV1, ProjectRecordV1,
    ProviderCredentialProfileRegistrationV1, ProviderCredentialProfileStore,
    ProviderLaunchDefaultsPutReceiptV1, ProviderLaunchDefaultsPutRequestV1,
    ProviderLaunchDefaultsV1, ProviderLaunchFeatureIdV1, ReviewIdV1, ReviewTargetRecordV1,
    ReviewTargetRetentionPolicyV1, ReviewTargetRootSnapshotV1, ReviewTargetSweepReceiptV1,
    SessionBindingRecordV1, StoreSchemaInfoV1, TaskIdV1, WorkflowEffectiveLaunchRepairRequestV1,
    WorkflowPromptDeliveryClaimV1, WorkflowStore, WorkspaceIdV1, WorkspaceRecordV1,
};
use sqlx::SqlitePool;

mod agent_bootstrap;
mod agent_deleted_messages;
mod agent_dispatch_stop;
mod agent_goals;
mod agent_hand_offs;
pub use agent_hand_offs::{HandOff, HandOffRequest};
mod agent_history_index;
mod agent_kept_awake;
mod agent_last_starts;
mod agent_lifecycle;
mod agent_manager_choices;
pub use agent_manager_choices::NoticeMove;
mod agent_mutes;
mod agent_names;
mod agent_person_inputs;
pub use agent_person_inputs::DeliveredInput;
mod agent_queue;
pub use agent_queue::QueuedInputPosition;
pub use agent_queue::context::{ContextAction, ContextAside, ContextStep, UnconfirmedMessage};
mod agent_queued_steer;
mod agent_read_marks;
mod agent_recovery;
pub use agent_recovery::{
    AgentRecoveryReselectInputV1, RecoveryPreparation, SignedOutSwitchPoliciesV1,
    resume_after_reset,
};
mod agent_recovery_pin;
mod agent_runtime_at_rest;
pub use agent_runtime_at_rest::{RestartOutcomes, RestartProcess};
mod agent_runtime_checkout;
mod agent_runtime_close;
mod agent_runtime_dispatch;
mod agent_runtime_rehost;
mod agent_runtime_removal;
mod agent_runtime_transition;
mod agent_scopes;
mod agent_sent_inputs;
mod agent_spawn;
mod agent_spawn_lookup;
mod agent_stake;
mod agent_start_names;
mod agent_start_queue;
mod agent_timeline;
mod agent_turn_stop;
mod agent_unfinished;
pub use agent_unfinished::AgentChatTurnSummaryV1;
mod app_selected_accounts;
mod browser_profiles;
mod checkpoint_bindings;
mod child_result_notices;
mod child_result_policies;
mod child_result_refused;
mod client_link_consents;
mod client_link_delivery;
mod client_outbox;
mod client_views;
mod commitments;
mod conversation_account;
pub use conversation_account::UsageBinding;
mod conversation_storage;
pub use conversation_storage::ConversationStorageInventoryV1;
mod error;
mod held_agent_starts;
mod open_steps;
mod operations;
mod orchestration;
mod personal_nudges;
mod plugin_apply;
mod plugin_native_target_binding;
mod provider_account_names;
mod provider_credential_profiles;
mod provider_launch_defaults;
mod provider_recovery;
mod provider_recovery_usage;
pub use provider_recovery_usage::Run as AccountRun;
pub mod pr_review;
mod pull_request_events;
mod records;
mod remote_message_notices;
mod remote_servers;
mod resource_reservations;
pub use resource_reservations::{ReservationCaller, ResourceReleaseOutcome, ResourceReleaseTarget};
mod schedule_occurrences;
mod schedule_runs;
mod schedule_schema;
mod schedules;
mod schema;
pub use schema::{StoreBackupsSummary, migration_backups_summary};
mod session_agents;
mod session_checkout;
pub mod slow_statements;
mod stored_projection;
mod tool_call_input;
mod work_claims;
pub use work_claims::{ClaimRun, ClaimRuntime};
mod work_levels;
mod workflow;
mod workflow_effect_bindings;
mod workflow_graph;
mod workspace_catalog;
mod write_receipts;

pub use agent_names::AgentOriginV1;
pub use agent_recovery::{NativeRecoveryCandidateV1, NativeTerminalAgentV1};
pub use agent_runtime_close::{RestingTurn, StopRequester};
pub use agent_runtime_transition::AgentRuntimeStateSnapshotV1;
pub use agent_spawn::{AgentSpawnListing, AgentSpawnOptions, RecentAgentStart, RunParentage};
pub use agent_timeline::{AgentTimelineMark, AgentTimelineRowKey};
pub use open_steps::{OnOpenStep, OpenStep};
pub use session_agents::sole_lead;
pub use session_checkout::SessionCheckoutAdmission;
pub use write_receipts::{KEPT_SOURCE_RECEIPTS, WriteReceiptTrim, WriteReceiptTrimStep};

pub use orchestration::{
    ExistingSessionRunAuthority, MAX_ORCHESTRATION_CONTEXT_BATCH_ITEMS,
    OrchestrationDispatchContextBatchItemV1, OrchestrationDispatchContextRequestV1,
    OrchestrationDispatchContextResolutionV1, OrchestrationDispatchGenerationV1,
    OrchestrationDispatchSessionInspectionReceiptV1, OrchestrationDispatchSessionRebindReceiptV1,
    OrchestrationDispatchSessionRebindRequestV1, OrchestrationManagedCreateKeyStateV1,
    SESSION_REBOUND_WAKE_REASON, WORK_CHECK_AT_REST, WORK_REBOUND_WAKE_REASON,
    child_transfers::TerminalPart,
    message_progress::OrchestrationMessageProgressV1,
    session_identity as orchestration_session_identity,
    wake_messages::{WokenInteractionV1, owner_work_message},
    wake_retries::{QueuedOrchestrationWakeV1, UnreadAgentDeliveryV1, WakeDigest},
};

/// A bounded SQLite pool implementing the durable domain-store port.
#[derive(Clone)]
pub struct SqliteDomainStore {
    pool: SqlitePool,
    // Leave half the pool for incoming requests while Chats recover.
    history_batches: std::sync::Arc<tokio::sync::Semaphore>,
    history_checks: agent_history_index::Checks,
    agent_lists: tokio::sync::watch::Sender<()>,
    path: PathBuf,
    schema_info: StoreSchemaInfoV1,
    /// Waits between `BEGIN IMMEDIATE` attempts that found the write lock held
    /// past the pool's busy timeout; see `schema::retry_busy_start`.
    busy_retry_delays: &'static [Duration],
}

impl SqliteDomainStore {
    /// Verifies that an existing database can be opened by this host without
    /// creating or mutating the database.
    pub async fn preflight(path: impl AsRef<Path>) -> Result<(), DomainStoreErrorV1> {
        schema::preflight_database(path.as_ref()).await
    }

    /// Reports whether an existing store at `path` still has a committed
    /// schema older than the current store schema version.
    ///
    /// Opens read-only with a short busy timeout so startup observers can tell
    /// an active schema upgrade apart from a generic slow start without
    /// creating or mutating the database.
    pub async fn needs_schema_upgrade(path: impl AsRef<Path>) -> bool {
        schema::database_needs_schema_upgrade(path.as_ref()).await
    }

    /// Opens or creates a domain database at `path`.
    ///
    /// Existing metadata is inspected read-only before writable SQLite options
    /// are enabled, so a database requiring a newer host fails closed before
    /// any domain schema or record is changed.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self, DomainStoreErrorV1> {
        Self::open_observed(path, &|_| {}).await
    }

    /// [`Self::open`] that tells `on_step` each step as it begins.
    pub async fn open_observed(
        path: impl AsRef<Path>,
        on_step: OnOpenStep<'_>,
    ) -> Result<Self, DomainStoreErrorV1> {
        Self::open_boxed(path.as_ref().to_owned(), on_step).await
    }

    /// Boxed, so that this crate compiles the schema and its migrations once: a
    /// program that awaits an `async fn` compiles its body again.
    fn open_boxed(path: PathBuf, on_step: OnOpenStep<'_>) -> DomainStoreFuture<'_, Self> {
        Box::pin(Self::open_at(path, on_step))
    }

    async fn open_at(path: PathBuf, on_step: OnOpenStep<'_>) -> Result<Self, DomainStoreErrorV1> {
        let (pool, path, schema_info) = schema::open_database(&path, on_step).await?;
        if let Err(error) = open_steps::rebuild(&pool, on_step).await {
            pool.close().await;
            return Err(error);
        }
        Ok(Self {
            pool,
            history_checks: Default::default(),
            agent_lists: tokio::sync::watch::Sender::new(()),
            history_batches: std::sync::Arc::new(tokio::sync::Semaphore::new(
                (schema::MAX_CONNECTIONS / 2) as usize,
            )),
            path,
            schema_info,
            busy_retry_delays: schema::BEGIN_IMMEDIATE_RETRY_DELAYS,
        })
    }

    /// When a row of a conversation's timeline was written, in Unix
    /// milliseconds: the one at `sequence`, or the one that holds `item_id`.
    /// `None` once that timeline holds no such row.
    pub async fn agent_timeline_row_time(
        &self,
        interaction_session_id: &dure_app::AgentInteractionSessionIdV1,
        timeline_epoch: &dure_app::AgentTimelineEpochV1,
        row: AgentTimelineRowKey<'_>,
    ) -> Result<Option<i64>, DomainStoreErrorV1> {
        agent_timeline::row_time(&self.pool, interaction_session_id, timeline_epoch, row).await
    }

    /// The newest `limit` rows of one timeline of a conversation, newest
    /// first, as far as a row's activity time reads them: the desktop dates a
    /// chat agent's row from the newest page it holds.
    pub async fn agent_timeline_tail_marks(
        &self,
        interaction_session_id: &dure_app::AgentInteractionSessionIdV1,
        timeline_epoch: &dure_app::AgentTimelineEpochV1,
        limit: u32,
    ) -> Result<Vec<AgentTimelineMark>, DomainStoreErrorV1> {
        agent_timeline::tail_marks(&self.pool, interaction_session_id, timeline_epoch, limit).await
    }

    /// Current native binding authorities that name one runtime Session,
    /// optionally narrowed to its runtime workspace, at most `limit` rows.
    pub async fn session_binding_authorities(
        &self,
        runtime_kind_id: &dure_app::RuntimeKindIdV1,
        session_id: &str,
        runtime_workspace_id: Option<&str>,
        limit: u32,
    ) -> Result<Vec<AgentCheckpointBindingAuthorityV1>, DomainStoreErrorV1> {
        checkpoint_bindings::authorities_for_session(
            &self.pool,
            runtime_kind_id,
            session_id,
            runtime_workspace_id,
            limit,
        )
        .await
    }

    /// Every Agent that may be on the chat runtime now, in Agent order. It
    /// leaves out those it can rule out at once: Agents whose chat runtime was
    /// stopped, and those that run in a terminal. So a list costs what is open,
    /// not every conversation ever recorded. The runtime observation says
    /// whether one really is on chat.
    pub async fn possible_chat_agents(&self) -> Result<Vec<AgentRecordV1>, DomainStoreErrorV1> {
        agent_timeline::possible_chat_agents(&self.pool).await
    }

    /// Every Agent this store recorded on one of these exact runtime
    /// Sessions, current or replaced since, as `(Session, Agent)` pairs.
    pub async fn recorded_session_agents(
        &self,
        sessions: &[dure_app::AgentSpawnParentV1],
    ) -> Result<Vec<(dure_app::AgentSpawnParentV1, AgentIdV1)>, DomainStoreErrorV1> {
        session_agents::recorded_agents(&self.pool, sessions).await
    }

    pub async fn list_agent_spawn_receipts(
        &self,
        after: Option<&OperationIdV1>,
        listing: AgentSpawnListing<'_>,
    ) -> Result<Vec<AgentSpawnJournalReceiptV1>, DomainStoreErrorV1> {
        agent_spawn::list_receipts(&self.pool, after, listing).await
    }

    /// Change watermark `(count, max_updated_at_ms)` for the Runs
    /// [`Self::parent_linked_agent_spawn_operations`] lists, so periodic link
    /// refreshers can skip listing them when idle.
    pub async fn launched_agent_spawn_watermark(&self) -> Result<(i64, i64), DomainStoreErrorV1> {
        agent_spawn::launched_watermark(&self.pool).await
    }

    /// Runs with a recorded parent whose launch left a child running, also one
    /// whose first prompt failed, paged by operation ID.
    pub async fn parent_linked_agent_spawn_operations(
        &self,
        after: Option<&OperationIdV1>,
        limit: u32,
    ) -> Result<Vec<OperationIdV1>, DomainStoreErrorV1> {
        agent_spawn::parent_linked_operations(&self.pool, after, limit).await
    }

    pub fn database_path(&self) -> &Path {
        &self.path
    }

    /// Takes `trim` one short batch further.
    pub async fn trim_write_receipts(
        &self,
        trim: &mut WriteReceiptTrim,
        now_ms: i64,
    ) -> Result<WriteReceiptTrimStep, DomainStoreErrorV1> {
        write_receipts::trim_batch(&self.pool, trim, now_ms).await
    }

    /// Removes the upgrade backups this store no longer needs.
    pub async fn remove_spent_migration_backups(&self) -> Result<(), DomainStoreErrorV1> {
        schema::remove_spent_backups(&self.pool, &self.path).await
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// Reads an Agent's durable runtime state in a single `BEGIN DEFERRED`
    /// transaction so close, transition, selection and binding always come
    /// from one commit (#2946).
    pub async fn agent_runtime_state_snapshot(
        &self,
        agent_id: &AgentIdV1,
    ) -> Result<AgentRuntimeStateSnapshotV1, DomainStoreErrorV1> {
        agent_runtime_transition::read_runtime_state_snapshot(&self.pool, agent_id).await
    }

    pub async fn commit_agent_runtime_native_rehost(
        &self,
        request: &dure_app::AgentRuntimeNativeRehostCommitV1,
    ) -> Result<dure_app::AgentRuntimeNativeRehostCommitReceiptV1, DomainStoreErrorV1> {
        agent_runtime_rehost::commit(&self.pool, request).await
    }

    pub async fn commit_initial_agent_runtime_native_adoption(
        &self,
        source_authority: Option<&AgentCheckpointBindingAuthorityV1>,
        target_authority: &AgentCheckpointBindingAuthorityV1,
        target_selection: &dure_app::AgentRuntimeSelectionV1,
        dispatch_rebind: Option<&OrchestrationDispatchSessionRebindRequestV1>,
        target_launch_idempotency_key: &str,
        checkout: Option<&dure_app::SessionCheckoutBindingV1>,
    ) -> Result<dure_app::AgentRuntimeSelectionV1, DomainStoreErrorV1> {
        agent_runtime_rehost::commit_initial_native_adoption(
            &self.pool,
            source_authority,
            target_authority,
            target_selection,
            dispatch_rebind,
            target_launch_idempotency_key,
            checkout,
        )
        .await
    }

    pub async fn agent_runtime_native_rehost_receipt(
        &self,
        agent_id: &AgentIdV1,
    ) -> Result<Option<dure_app::AgentRuntimeNativeRehostReceiptV1>, DomainStoreErrorV1> {
        agent_runtime_rehost::receipt(&self.pool, agent_id).await
    }

    pub async fn put_provider_launch_defaults(
        &self,
        request: &ProviderLaunchDefaultsPutRequestV1,
        updated_at_ms: i64,
    ) -> Result<ProviderLaunchDefaultsPutReceiptV1, DomainStoreErrorV1> {
        provider_launch_defaults::put(&self.pool, request, updated_at_ms).await
    }

    /// The launch features Run `operation_id`'s plan resolved.
    pub async fn agent_spawn_launch_features(
        &self,
        operation_id: &OperationIdV1,
    ) -> Result<BTreeSet<ProviderLaunchFeatureIdV1>, DomainStoreErrorV1> {
        agent_spawn::launch_features(&self.pool, operation_id).await
    }

    /// The subfolder inside a checkout recorded at preview for Run
    /// `operation_id`, or `None` when it starts at the workspace root.
    pub fn agent_spawn_start_folder<'a>(
        &'a self,
        operation_id: &'a OperationIdV1,
    ) -> DomainStoreFuture<'a, Option<String>> {
        Box::pin(agent_spawn::start_folder(&self.pool, operation_id))
    }

    pub async fn append_agent_spawn_plan_resolving_provider_defaults<F>(
        &self,
        draft: AgentSpawnPlanIntentDraftV1,
        event_id: OperationEventIdV1,
        recorded_at_ms: i64,
        started_by_agent: bool,
        admit: F,
    ) -> Result<AgentSpawnJournalReceiptV1, DomainStoreErrorV1>
    where
        F: FnOnce(AgentSpawnPlanV1) -> Result<AgentSpawnPlanV1, DomainStoreErrorV1>,
    {
        self.append_agent_spawn_plan_with_options(
            draft,
            event_id,
            recorded_at_ms,
            started_by_agent,
            AgentSpawnOptions::default(),
            admit,
        )
        .await
    }

    pub async fn append_agent_spawn_plan_with_options<F>(
        &self,
        draft: AgentSpawnPlanIntentDraftV1,
        event_id: OperationEventIdV1,
        recorded_at_ms: i64,
        started_by_agent: bool,
        options: AgentSpawnOptions<'_>,
        admit: F,
    ) -> Result<AgentSpawnJournalReceiptV1, DomainStoreErrorV1>
    where
        F: FnOnce(AgentSpawnPlanV1) -> Result<AgentSpawnPlanV1, DomainStoreErrorV1>,
    {
        agent_spawn::append_planned_resolving_provider_defaults(
            self,
            draft,
            event_id,
            recorded_at_ms,
            started_by_agent,
            options,
            admit,
        )
        .await
    }

    /// The subfolder inside a checkout recorded at admission for transition
    /// `operation_id`, or `None` when it starts at the workspace root.
    pub fn agent_runtime_transition_start_folder<'a>(
        &'a self,
        operation_id: &'a OperationIdV1,
    ) -> DomainStoreFuture<'a, Option<String>> {
        Box::pin(agent_runtime_transition::start_folder(
            &self.pool,
            operation_id,
        ))
    }

    /// Admits a runtime transition with its frozen `start_folder` in one
    /// transaction.
    pub fn admit_agent_runtime_transition_with_start_folder<'a>(
        &'a self,
        intent: &'a dure_app::AgentRuntimeTransitionIntentV1,
        deferred: Option<dure_app::AgentRuntimeDeferredTargetV1>,
        ends_at_rest: Option<&'a dure_app::AgentRuntimeAtRestEndV1>,
        rests_after_failure: Option<dure_app::AgentRestAfterFailureV1>,
        start_folder: Option<&'a str>,
    ) -> DomainStoreFuture<'a, dure_app::AgentRuntimeTransitionRecordV1> {
        Box::pin(agent_runtime_transition::admit(
            &self.pool,
            intent,
            deferred,
            ends_at_rest,
            rests_after_failure,
            start_folder,
        ))
    }

    /// Supersedes a runtime transition with the successor's frozen
    /// `start_folder` in one transaction.
    pub fn supersede_agent_runtime_transition_with_start_folder<'a>(
        &'a self,
        request: &'a dure_app::AgentRuntimeTransitionSupersedeRequestV1,
        ends_at_rest: Option<&'a dure_app::AgentRuntimeAtRestEndV1>,
        start_folder: Option<&'a str>,
    ) -> DomainStoreFuture<'a, dure_app::AgentRuntimeTransitionEffectAuthorizationV1> {
        Box::pin(agent_runtime_transition::supersede(
            &self.pool,
            request,
            ends_at_rest,
            start_folder,
        ))
    }

    /// Authorizes waking a dormant transition, clearing its stored
    /// `start_folder` in the same transaction when `clear_start_folder` is
    /// true and the wake is newly authorized (never on a replay).
    pub fn authorize_agent_runtime_transition_wake_checking_start_folder<'a>(
        &'a self,
        request: &'a dure_app::AgentRuntimeTransitionWakeRequestV1,
        clear_start_folder: bool,
    ) -> DomainStoreFuture<'a, dure_app::AgentRuntimeTransitionEffectAuthorizationV1> {
        Box::pin(agent_runtime_transition::authorize_wake(
            &self.pool,
            request,
            clear_start_folder,
        ))
    }

    pub async fn expire_dispatch_deadlines(
        &self,
        now_ms: i64,
    ) -> Result<usize, agent_orchestration::ports::StoreError> {
        orchestration::deadlines::expire(&self.interaction_store(), now_ms).await
    }

    pub async fn queued_orchestration_wakes(
        &self,
        reason_codes: &[&str],
        queued_before_ms: i64,
        window_opened_after_ms: i64,
        limit: u32,
    ) -> Result<Vec<QueuedOrchestrationWakeV1>, DomainStoreErrorV1> {
        orchestration::wake_retries::queued(
            &self.pool,
            reason_codes,
            queued_before_ms,
            window_opened_after_ms,
            limit,
        )
        .await
    }

    /// The Messages of the wake whose prompt names `reference`, oldest first;
    /// none when no one delivery has it.
    pub async fn orchestration_wake_messages(
        &self,
        reference: &str,
    ) -> Result<Vec<WokenInteractionV1>, DomainStoreErrorV1> {
        orchestration::wake_messages::read(&self.pool, reference).await
    }

    /// Records that the Host held a delivery's wake at a provider limit,
    /// which reopens its retry window.
    pub async fn record_held_orchestration_wake(
        &self,
        authority: &agent_orchestration::domain::AuthorityScope,
        receipt_id: &str,
        held_at_ms: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        orchestration::wake_retries::record_held(&self.pool, authority, receipt_id, held_at_ms)
            .await
    }

    pub fn interaction_service(&self) -> agent_orchestration::service::InteractionService {
        orchestration::interaction_service(self.interaction_store())
    }

    /// The orchestration interaction store on this pool. Its writes start on
    /// the same busy schedule as the rest of the store.
    fn interaction_store(&self) -> orchestration::WorkflowInteractionStore {
        orchestration::WorkflowInteractionStore::new(self.pool.clone(), self.busy_retry_delays)
    }

    pub async fn negotiate_orchestration_dispatch_context(
        &self,
        request: &OrchestrationDispatchContextRequestV1,
        proposal: &agent_orchestration::contract::DispatchContextReceipt,
    ) -> Result<agent_orchestration::contract::DispatchContextReceipt, DomainStoreErrorV1> {
        orchestration::negotiate_dispatch_context(&self.pool, request, proposal).await
    }

    pub async fn orchestration_dispatch_context_for_exact_session(
        &self,
        task_id: &TaskIdV1,
        dispatch_id: &DispatchIdV1,
        generation: i64,
        session: &dure_app::WorkflowSessionGenerationV1,
    ) -> Result<agent_orchestration::contract::DispatchContextReceipt, DomainStoreErrorV1> {
        orchestration::dispatch_context_for_exact_session(
            &self.pool,
            task_id,
            dispatch_id,
            generation,
            session,
        )
        .await
    }

    pub async fn orchestration_dispatch_contexts_for_exact_sessions(
        &self,
        sessions: &[dure_app::WorkflowSessionGenerationV1],
    ) -> Result<Vec<OrchestrationDispatchContextBatchItemV1>, DomainStoreErrorV1> {
        orchestration::dispatch_contexts_for_exact_sessions(&self.pool, sessions).await
    }

    pub async fn orchestration_target_for_exact_session(
        &self,
        session: &dure_app::WorkflowSessionGenerationV1,
    ) -> Result<agent_orchestration::domain::InteractionTarget, DomainStoreErrorV1> {
        orchestration::target_for_exact_session(&self.pool, session).await
    }

    pub async fn orchestration_session_for_dispatch_target(
        &self,
        task_id: &TaskIdV1,
        dispatch_id: &DispatchIdV1,
        generation: i64,
    ) -> Result<dure_app::WorkflowSessionGenerationV1, DomainStoreErrorV1> {
        orchestration::session_for_dispatch_target(&self.pool, task_id, dispatch_id, generation)
            .await
    }

    pub async fn inspect_orchestration_dispatch_session(
        &self,
        session: &dure_app::WorkflowSessionGenerationV1,
    ) -> Result<OrchestrationDispatchSessionInspectionReceiptV1, DomainStoreErrorV1> {
        orchestration::inspect_dispatch_session(&self.pool, session).await
    }

    pub async fn rebind_orchestration_dispatch_session(
        &self,
        request: &OrchestrationDispatchSessionRebindRequestV1,
        target_launch_idempotency_key: Option<&str>,
    ) -> Result<OrchestrationDispatchSessionRebindReceiptV1, DomainStoreErrorV1> {
        orchestration::rebind_dispatch_session(&self.pool, request, target_launch_idempotency_key)
            .await
    }

    pub async fn reconcile_orchestration_dispatch_session(
        &self,
        expected_agent_id: Option<&dure_app::AgentIdV1>,
        expected_runtime_kind_id: &dure_app::RuntimeKindIdV1,
        request: &OrchestrationDispatchSessionRebindRequestV1,
        exact: &OrchestrationDispatchGenerationV1,
        target_launch_idempotency_key: Option<&str>,
    ) -> Result<OrchestrationDispatchSessionRebindReceiptV1, DomainStoreErrorV1> {
        orchestration::reconcile_dispatch_session(
            &self.pool,
            expected_agent_id,
            expected_runtime_kind_id,
            request,
            exact,
            target_launch_idempotency_key,
        )
        .await
    }

    pub async fn reconcile_orchestration_dispatch_runtime_transition(
        &self,
        expected_agent_id: &dure_app::AgentIdV1,
        exact: &OrchestrationDispatchGenerationV1,
        source: &dure_app::WorkflowSessionGenerationV1,
        target: &dure_app::WorkflowSessionGenerationV1,
        reconciled_at_ms: i64,
    ) -> Result<Option<OrchestrationDispatchSessionRebindReceiptV1>, DomainStoreErrorV1> {
        agent_runtime_dispatch::reconcile_committed_transition_chain(
            &self.pool,
            expected_agent_id,
            exact,
            source,
            target,
            reconciled_at_ms,
        )
        .await
    }

    pub async fn orchestration_reporting_agent_for_exact_dispatch(
        &self,
        exact: &OrchestrationDispatchGenerationV1,
    ) -> Result<Option<dure_app::AgentIdV1>, DomainStoreErrorV1> {
        orchestration::reporting_agent_for_exact_dispatch(&self.pool, exact).await
    }

    pub async fn orchestration_dispatch_uses_managed_create_key(
        &self,
        session: &dure_app::WorkflowSessionGenerationV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        orchestration::dispatch_uses_managed_create_key(&self.pool, session).await
    }

    pub async fn exact_orchestration_dispatch_managed_create_key_state(
        &self,
        exact: &OrchestrationDispatchGenerationV1,
        session: &dure_app::WorkflowSessionGenerationV1,
        expected_runtime_kind_id: &dure_app::RuntimeKindIdV1,
    ) -> Result<OrchestrationManagedCreateKeyStateV1, DomainStoreErrorV1> {
        orchestration::exact_dispatch_managed_create_key_state(
            &self.pool,
            exact,
            session,
            expected_runtime_kind_id,
        )
        .await
    }

    pub async fn repair_workflow_effective_launch(
        &self,
        request: &WorkflowEffectiveLaunchRepairRequestV1,
    ) -> Result<(), DomainStoreErrorV1> {
        workflow::repair_effective_launch(&self.pool, request).await
    }

    pub async fn repair_orchestration_workflow_effective_launch(
        &self,
        request: &WorkflowEffectiveLaunchRepairRequestV1,
        expected_runtime_kind_id: &dure_app::RuntimeKindIdV1,
    ) -> Result<(), DomainStoreErrorV1> {
        workflow::repair_effective_launch_for_runtime(
            &self.pool,
            request,
            Some(expected_runtime_kind_id),
        )
        .await
    }

    pub async fn orchestration_run_authority_for_exact_session(
        &self,
        session: &dure_app::WorkflowSessionGenerationV1,
    ) -> Result<ExistingSessionRunAuthority, DomainStoreErrorV1> {
        orchestration::run_authority_for_exact_session(&self.pool, session).await
    }

    pub async fn has_pending_native_transition_for_session(
        &self,
        session: &dure_app::WorkflowSessionGenerationV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        agent_runtime_transition::has_pending_native_transition_for_session(&self.pool, session)
            .await
    }
}

impl AgentSpawnJournalStore for SqliteDomainStore {
    fn append_agent_spawn_event<'a>(
        &'a self,
        event: &'a AgentSpawnJournalEventV1,
    ) -> DomainStoreFuture<'a, AgentSpawnJournalReceiptV1> {
        Box::pin(agent_spawn::append_event(self, event))
    }

    fn agent_spawn_receipt<'a>(
        &'a self,
        operation_id: &'a OperationIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentSpawnJournalReceiptV1>> {
        Box::pin(agent_spawn::receipt(&self.pool, operation_id))
    }

    fn agent_spawn_receipt_by_idempotency_key<'a>(
        &'a self,
        idempotency_key: &'a str,
    ) -> DomainStoreFuture<'a, Option<AgentSpawnJournalReceiptV1>> {
        Box::pin(agent_spawn::receipt_by_idempotency_key(
            &self.pool,
            idempotency_key,
        ))
    }

    fn agent_spawn_receipt_by_agent_id<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentSpawnJournalReceiptV1>> {
        Box::pin(agent_spawn::receipt_by_agent_id(&self.pool, agent_id))
    }

    fn rebuild_agent_spawn_receipts(&self) -> DomainStoreFuture<'_, usize> {
        Box::pin(agent_spawn::rebuild_receipts(&self.pool))
    }
}

impl AgentDispatchStopStore for SqliteDomainStore {
    fn plan_agent_dispatch_stop<'a>(
        &'a self,
        plan: &'a dure_app::AgentDispatchStopPlanV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentDispatchStopRecordV1> {
        Box::pin(agent_dispatch_stop::plan(&self.pool, plan))
    }

    fn authorize_agent_dispatch_stop<'a>(
        &'a self,
        request: &'a dure_app::AgentDispatchStopAuthorizeRequestV1,
    ) -> DomainStoreFuture<
        'a,
        (
            dure_app::AgentDispatchStopRecordV1,
            dure_app::AgentRuntimeCloseRecordV1,
        ),
    > {
        Box::pin(agent_dispatch_stop::authorize(
            &self.pool, request, None, None,
        ))
    }

    fn terminalize_agent_dispatch_stop<'a>(
        &'a self,
        request: &'a dure_app::AgentDispatchStopTerminalRequestV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentDispatchStopRecordV1> {
        Box::pin(agent_dispatch_stop::terminalize(&self.pool, request))
    }

    fn agent_dispatch_stop<'a>(
        &'a self,
        operation_id: &'a OperationIdV1,
    ) -> DomainStoreFuture<'a, Option<dure_app::AgentDispatchStopRecordV1>> {
        Box::pin(agent_dispatch_stop::stop(&self.pool, operation_id))
    }

    fn agent_dispatch_stop_for_spawn_operation<'a>(
        &'a self,
        spawn_operation_id: &'a OperationIdV1,
    ) -> DomainStoreFuture<'a, Option<dure_app::AgentDispatchStopRecordV1>> {
        Box::pin(agent_dispatch_stop::stop_for_spawn_operation(
            &self.pool,
            spawn_operation_id,
        ))
    }

    fn active_agent_dispatch_stop<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<dure_app::AgentDispatchStopRecordV1>> {
        Box::pin(agent_dispatch_stop::active_stop(&self.pool, agent_id))
    }

    fn agent_dispatch_stop_recovery_candidates(&self) -> DomainStoreFuture<'_, Vec<AgentIdV1>> {
        Box::pin(agent_dispatch_stop::recovery_candidates(&self.pool))
    }
}

impl AgentTimelineStore for SqliteDomainStore {
    fn unread_handovers<'a>(
        &'a self,
        session: &'a dure_app::AgentInteractionSessionIdV1,
        input: &'a str,
    ) -> DomainStoreFuture<'a, Vec<String>> {
        Box::pin(agent_queue::unread_handovers(&self.pool, session, input))
    }

    fn create_agent_interaction<'a>(
        &'a self,
        binding: &'a dure_app::AgentInteractionBindingV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentInteractionBindingV1> {
        Box::pin(agent_timeline::create(&self.pool, binding))
    }

    fn agent_interaction<'a>(
        &'a self,
        interaction_session_id: &'a dure_app::AgentInteractionSessionIdV1,
    ) -> DomainStoreFuture<'a, Option<dure_app::AgentInteractionBindingV1>> {
        Box::pin(agent_timeline::binding(&self.pool, interaction_session_id))
    }

    fn agent_interaction_for_agent<'a>(
        &'a self,
        agent_id: &'a dure_app::AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<dure_app::AgentInteractionBindingV1>> {
        Box::pin(agent_timeline::binding_for_agent(&self.pool, agent_id))
    }

    fn agent_interactions<'a>(
        &'a self,
        after: Option<&'a dure_app::AgentInteractionSessionIdV1>,
        limit: usize,
    ) -> DomainStoreFuture<'a, Vec<dure_app::AgentInteractionBindingV1>> {
        Box::pin(agent_timeline::bindings_after(&self.pool, after, limit))
    }

    fn latest_agent_turn_completed<'a>(
        &'a self,
        interaction_session_id: &'a dure_app::AgentInteractionSessionIdV1,
    ) -> DomainStoreFuture<'a, Option<dure_app::AgentTimelineCursorV1>> {
        Box::pin(agent_timeline::latest_turn_completed(
            &self.pool,
            interaction_session_id,
        ))
    }

    fn replace_agent_interaction_runtime<'a>(
        &'a self,
        replacement: &'a dure_app::AgentRuntimeReplacementV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentInteractionBindingV1> {
        Box::pin(agent_timeline::replace_runtime(&self.pool, replacement))
    }

    fn agent_provider_cursor<'a>(
        &'a self,
        interaction_session_id: &'a dure_app::AgentInteractionSessionIdV1,
        runtime: &'a dure_app::AgentProviderRuntimeFenceV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentProviderCursorV1> {
        Box::pin(agent_timeline::provider_cursor(
            &self.pool,
            interaction_session_id,
            runtime,
        ))
    }

    fn apply_agent_provider_event_observed<'a>(
        &'a self,
        event: &'a dure_app::AgentProviderEventCommitV1,
        settled: Option<dure_app::AgentHistorySettled>,
    ) -> DomainStoreFuture<'a, dure_app::AgentTimelineCommitReceiptV1> {
        Box::pin(agent_timeline::apply_provider_event(self, event, settled))
    }

    fn record_agent_provider_gap<'a>(
        &'a self,
        gap: &'a dure_app::AgentProviderGapV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentTimelineCommitReceiptV1> {
        Box::pin(agent_timeline::record_provider_gap(&self.pool, gap))
    }

    fn backfill_agent_timeline_assistant_message<'a>(
        &'a self,
        interaction_session_id: &'a dure_app::AgentInteractionSessionIdV1,
        timeline_epoch: &'a dure_app::AgentTimelineEpochV1,
        item_id: &'a dure_app::AgentTimelineItemIdV1,
        markdown: &'a str,
    ) -> DomainStoreFuture<'a, Option<dure_app::AgentTimelineCursorV1>> {
        Box::pin(agent_timeline::backfill_assistant_message(
            &self.pool,
            interaction_session_id,
            timeline_epoch,
            item_id,
            markdown,
        ))
    }

    fn agent_history_hydration_authority<'a>(
        &'a self,
        interaction_session_id: &'a dure_app::AgentInteractionSessionIdV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentHistoryHydrationAuthorityV1> {
        Box::pin(agent_timeline::history_hydration_authority(
            &self.pool,
            interaction_session_id,
        ))
    }

    fn reconcile_agent_history<'a>(
        &'a self,
        snapshot: &'a dure_app::AgentHistorySnapshotV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentHistorySnapshotReceiptV1> {
        Box::pin(agent_timeline::reconcile_history(&self.pool, snapshot))
    }

    fn continue_agent_history<'a>(
        &'a self,
        snapshot: &'a dure_app::AgentHistorySnapshotV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentHistorySnapshotReceiptV1> {
        Box::pin(agent_timeline::continue_history(&self.pool, snapshot))
    }

    fn reconcile_agent_pending_snapshot<'a>(
        &'a self,
        snapshot: &'a dure_app::AgentPendingSnapshotV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentTimelineCommitReceiptV1> {
        Box::pin(agent_timeline::reconcile_pending_snapshot(
            &self.pool, snapshot,
        ))
    }

    fn record_agent_turn_intent<'a>(
        &'a self,
        intent: &'a dure_app::AgentStartTurnIntentV1,
        origin: Option<dure_app::AgentInputOriginV1>,
    ) -> DomainStoreFuture<'a, dure_app::AgentTurnEffectReceiptV1> {
        Box::pin(agent_timeline::record_turn_intent(
            &self.pool, intent, origin,
        ))
    }

    fn prepare_agent_continuation_turn<'a>(
        &'a self,
        request: &'a dure_app::AgentContinueTurnRequestV1,
    ) -> DomainStoreFuture<'a, Option<dure_app::AgentTurnEffectReceiptV1>> {
        Box::pin(agent_timeline::prepare_continuation_turn(self, request))
    }

    fn record_agent_steer_intent_from<'a>(
        &'a self,
        intent: &'a dure_app::AgentStartTurnIntentV1,
        origin: Option<dure_app::AgentInputOriginV1>,
        notice: Option<&'a dure_app::AgentNoticeV1>,
    ) -> DomainStoreFuture<'a, dure_app::AgentTurnEffectReceiptV1> {
        Box::pin(agent_timeline::record_steer_intent(
            &self.pool, intent, origin, notice,
        ))
    }

    fn record_agent_background_steer_intent_from<'a>(
        &'a self,
        intent: &'a dure_app::AgentStartTurnIntentV1,
        notice: Option<&'a dure_app::AgentNoticeV1>,
    ) -> DomainStoreFuture<'a, dure_app::AgentTurnEffectReceiptV1> {
        Box::pin(agent_timeline::record_background_steer_intent(
            &self.pool, intent, notice,
        ))
    }

    fn recover_agent_turn_effects_with_idle<'a>(
        &'a self,
        binding: &'a dure_app::AgentInteractionBindingV1,
        at_ms: i64,
        queues_steers: bool,
        provider_idle: bool,
    ) -> DomainStoreFuture<'a, ()> {
        Box::pin(agent_timeline::recover_turn_effects(
            &self.pool,
            binding,
            at_ms,
            queues_steers,
            provider_idle,
        ))
    }

    fn has_abandoned_queued_start<'a>(
        &'a self,
        binding: &'a dure_app::AgentInteractionBindingV1,
        client_message_id: &'a dure_app::AgentClientMessageIdV1,
    ) -> DomainStoreFuture<'a, bool> {
        Box::pin(agent_timeline::has_abandoned_queued_start(
            &self.pool,
            binding,
            client_message_id,
        ))
    }

    fn complete_agent_background_steer<'a>(
        &'a self,
        completion: &'a dure_app::AgentCompleteTurnEffectV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentTurnEffectReceiptV1> {
        Box::pin(agent_timeline::complete_turn_effect(
            &self.pool, completion, None, true,
        ))
    }

    fn complete_agent_turn_effect_with_admission<'a>(
        &'a self,
        completion: &'a dure_app::AgentCompleteTurnEffectV1,
        deferred: Option<dure_app::AgentTurnAdmission>,
    ) -> DomainStoreFuture<'a, dure_app::AgentTurnEffectReceiptV1> {
        Box::pin(agent_timeline::complete_turn_effect(
            &self.pool, completion, deferred, false,
        ))
    }

    fn agent_runs_in_cloud<'a>(
        &'a self,
        agent_id: &'a dure_app::AgentIdV1,
    ) -> DomainStoreFuture<'a, bool> {
        Box::pin(SqliteDomainStore::agent_runs_in_cloud(self, agent_id))
    }

    fn record_agent_turn_stop_asked<'a>(
        &'a self,
        request: &'a dure_app::AgentInterruptTurnRequestV1,
    ) -> DomainStoreFuture<'a, bool> {
        Box::pin(agent_turn_stop::record(&self.pool, request))
    }

    fn prepare_agent_pending_answer<'a>(
        &'a self,
        intent: &'a dure_app::AgentPendingAnswerIntentV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentPendingAnswerReceiptV1> {
        Box::pin(agent_timeline::prepare_pending_answer(&self.pool, intent))
    }

    fn complete_agent_pending_answer<'a>(
        &'a self,
        completion: &'a dure_app::AgentCompletePendingAnswerV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentPendingAnswerReceiptV1> {
        Box::pin(agent_timeline::complete_pending_answer(
            &self.pool, completion,
        ))
    }

    fn read_agent_timeline<'a>(
        &'a self,
        request: &'a dure_app::AgentTimelineReadRequestV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentTimelineReadV1> {
        Box::pin(agent_timeline::read(&self.pool, request, false))
    }

    fn read_agent_timeline_shown<'a>(
        &'a self,
        request: &'a dure_app::AgentTimelineReadRequestV1,
    ) -> DomainStoreFuture<'a, dure_app::AgentTimelineReadV1> {
        Box::pin(agent_timeline::read(&self.pool, request, true))
    }
}

impl ProviderCredentialProfileStore for SqliteDomainStore {
    fn provider_credential_profiles<'a>(
        &'a self,
        provider_id: &'a dure_app::ProviderIdV1,
    ) -> DomainStoreFuture<'a, Vec<dure_app::ProviderCredentialProfileV1>> {
        Box::pin(provider_credential_profiles::profiles(
            &self.pool,
            provider_id,
        ))
    }

    fn register_provider_credential_profile<'a>(
        &'a self,
        expected_credential_generation: Option<&'a str>,
        registration: &'a ProviderCredentialProfileRegistrationV1,
    ) -> DomainStoreFuture<'a, ProviderCredentialProfileRegistrationV1> {
        Box::pin(provider_credential_profiles::register(
            &self.pool,
            expected_credential_generation,
            registration,
        ))
    }

    fn provider_credential_profile<'a>(
        &'a self,
        provider_id: &'a dure_app::ProviderIdV1,
        reference_id: &'a str,
    ) -> DomainStoreFuture<'a, Option<ProviderCredentialProfileRegistrationV1>> {
        Box::pin(provider_credential_profiles::profile(
            &self.pool,
            provider_id,
            reference_id,
        ))
    }

    fn provider_credential_profile_for_launch_reference<'a>(
        &'a self,
        provider_id: &'a dure_app::ProviderIdV1,
        launch_reference: &'a str,
    ) -> DomainStoreFuture<'a, Option<ProviderCredentialProfileRegistrationV1>> {
        Box::pin(provider_credential_profiles::profile_for_launch_reference(
            &self.pool,
            provider_id,
            launch_reference,
        ))
    }

    fn unregister_provider_credential_profile_directory<'a>(
        &'a self,
        provider_id: &'a dure_app::ProviderIdV1,
        profile_directory_name: &'a dure_app::ProviderCredentialProfileDirectoryNameV1,
    ) -> DomainStoreFuture<'a, u64> {
        Box::pin(provider_credential_profiles::unregister_directory(
            &self.pool,
            provider_id,
            profile_directory_name,
        ))
    }

    fn forget_provider_credential_profile_reference<'a>(
        &'a self,
        provider_id: &'a dure_app::ProviderIdV1,
        reference_id: &'a str,
    ) -> DomainStoreFuture<'a, bool> {
        Box::pin(provider_credential_profiles::forget_reference(
            &self.pool,
            provider_id,
            reference_id,
        ))
    }
}

impl DomainStore for SqliteDomainStore {
    fn schema_info(&self) -> &StoreSchemaInfoV1 {
        &self.schema_info
    }

    fn provider_launch_defaults(&self) -> DomainStoreFuture<'_, ProviderLaunchDefaultsV1> {
        Box::pin(provider_launch_defaults::read(&self.pool))
    }

    fn upsert_project<'a>(&'a self, record: &'a ProjectRecordV1) -> DomainStoreFuture<'a, ()> {
        Box::pin(records::upsert_project(&self.pool, record))
    }

    fn project<'a>(
        &'a self,
        project_id: &'a ProjectIdV1,
    ) -> DomainStoreFuture<'a, Option<ProjectRecordV1>> {
        Box::pin(records::project(&self.pool, project_id))
    }

    fn upsert_workspace<'a>(&'a self, record: &'a WorkspaceRecordV1) -> DomainStoreFuture<'a, ()> {
        Box::pin(records::upsert_workspace(&self.pool, record))
    }

    fn workspace<'a>(
        &'a self,
        workspace_id: &'a WorkspaceIdV1,
    ) -> DomainStoreFuture<'a, Option<WorkspaceRecordV1>> {
        Box::pin(records::workspace(&self.pool, workspace_id))
    }

    fn upsert_agent<'a>(&'a self, record: &'a AgentRecordV1) -> DomainStoreFuture<'a, ()> {
        Box::pin(records::upsert_agent(&self.pool, record))
    }

    fn agent<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentRecordV1>> {
        Box::pin(records::agent(&self.pool, agent_id))
    }

    fn upsert_session_binding<'a>(
        &'a self,
        record: &'a SessionBindingRecordV1,
    ) -> DomainStoreFuture<'a, ()> {
        Box::pin(records::upsert_session_binding(&self.pool, record))
    }

    fn session_binding<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<SessionBindingRecordV1>> {
        Box::pin(records::session_binding(&self.pool, agent_id))
    }

    fn upsert_agent_checkpoint_binding_authority<'a>(
        &'a self,
        record: &'a AgentCheckpointBindingAuthorityV1,
    ) -> DomainStoreFuture<'a, ()> {
        Box::pin(checkpoint_bindings::upsert(self, record))
    }

    fn agent_checkpoint_binding_authority<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentCheckpointBindingAuthorityV1>> {
        Box::pin(checkpoint_bindings::get(&self.pool, agent_id))
    }

    fn converge_agent_checkpoint_provider_conversation<'a>(
        &'a self,
        expected: &'a AgentCheckpointBindingAuthorityV1,
        provider_conversation_id: &'a str,
    ) -> DomainStoreFuture<'a, AgentCheckpointBindingAuthorityV1> {
        Box::pin(checkpoint_bindings::converge_provider_conversation(
            &self.pool,
            expected,
            provider_conversation_id,
        ))
    }

    fn client_view_authority<'a>(
        &'a self,
        namespace: &'a ClientViewNamespaceV1,
    ) -> DomainStoreFuture<'a, Option<ClientViewAuthorityV1>> {
        Box::pin(client_views::authority(&self.pool, namespace))
    }

    fn advance_client_view_generation<'a>(
        &'a self,
        request: &'a ClientViewGenerationAdvanceRequestV1,
    ) -> DomainStoreFuture<'a, ClientViewGenerationReceiptV1> {
        Box::pin(client_views::advance_generation(&self.pool, request))
    }

    fn client_view<'a>(
        &'a self,
        identity: &'a ClientViewIdentityV1,
    ) -> DomainStoreFuture<'a, Option<ClientViewRecordV1>> {
        Box::pin(client_views::view(&self.pool, identity))
    }

    fn write_client_view<'a>(
        &'a self,
        request: &'a ClientViewWriteRequestV1,
    ) -> DomainStoreFuture<'a, ClientViewWriteReceiptV1> {
        Box::pin(client_views::write_view(&self.pool, request))
    }

    fn create_review_target<'a>(
        &'a self,
        record: &'a ReviewTargetRecordV1,
    ) -> DomainStoreFuture<'a, ()> {
        Box::pin(records::create_review_target(&self.pool, record))
    }

    fn review_target<'a>(
        &'a self,
        review_id: &'a ReviewIdV1,
    ) -> DomainStoreFuture<'a, Option<ReviewTargetRecordV1>> {
        Box::pin(records::review_target(&self.pool, review_id))
    }

    fn reconcile_review_target_roots<'a>(
        &'a self,
        snapshot: &'a ReviewTargetRootSnapshotV1,
        policy: &'a ReviewTargetRetentionPolicyV1,
    ) -> DomainStoreFuture<'a, ReviewTargetSweepReceiptV1> {
        Box::pin(records::reconcile_review_target_roots(
            &self.pool, snapshot, policy,
        ))
    }

    fn append_operation_event<'a>(
        &'a self,
        event: &'a OperationEventV1,
    ) -> DomainStoreFuture<'a, OperationReceiptV1> {
        Box::pin(operations::append_event(&self.pool, event))
    }

    fn operation_receipt<'a>(
        &'a self,
        operation_id: &'a OperationIdV1,
    ) -> DomainStoreFuture<'a, Option<OperationReceiptV1>> {
        Box::pin(operations::operation_receipt(&self.pool, operation_id))
    }

    fn rebuild_operation_receipts(&self) -> DomainStoreFuture<'_, usize> {
        Box::pin(operations::rebuild_receipts(&self.pool))
    }
}

impl PluginApplyJournalStore for SqliteDomainStore {
    fn append_plugin_apply_event<'a>(
        &'a self,
        event: &'a PluginApplyJournalEventV2,
    ) -> DomainStoreFuture<'a, PluginApplyJournalReceiptV2> {
        Box::pin(plugin_apply::append_event(&self.pool, event))
    }

    fn plugin_apply_receipt<'a>(
        &'a self,
        operation_id: &'a OperationIdV1,
    ) -> DomainStoreFuture<'a, Option<PluginApplyJournalReceiptV2>> {
        Box::pin(plugin_apply::receipt(&self.pool, operation_id))
    }

    fn plugin_native_ownership<'a>(
        &'a self,
        ownership_key: &'a PluginNativeOwnershipKeyV2,
    ) -> DomainStoreFuture<'a, Option<PluginNativeOwnershipReceiptV2>> {
        Box::pin(plugin_apply::ownership(&self.pool, ownership_key))
    }

    fn rebuild_plugin_apply_receipts(&self) -> DomainStoreFuture<'_, usize> {
        Box::pin(plugin_apply::rebuild_receipts(&self.pool))
    }

    fn rebuild_plugin_native_ownership(&self) -> DomainStoreFuture<'_, usize> {
        Box::pin(plugin_apply::rebuild_ownership(&self.pool))
    }
}

impl PluginNativeApplyAuthorityStore for SqliteDomainStore {
    fn validate_plugin_native_target_bindings<'a>(
        &'a self,
        operation_id: &'a OperationIdV1,
        bindings: &'a [PluginNativePhysicalTargetBindingV2],
    ) -> DomainStoreFuture<'a, ()> {
        Box::pin(plugin_native_target_binding::validate_operation_bindings(
            &self.pool,
            operation_id,
            bindings,
        ))
    }

    fn rebuild_plugin_native_target_bindings(&self) -> DomainStoreFuture<'_, usize> {
        Box::pin(plugin_native_target_binding::rebuild_bindings(&self.pool))
    }
}

impl WorkflowStore for SqliteDomainStore {
    fn prepare_delegate_once_launch<'a>(
        &'a self,
        request: &'a DelegateOnceRequestV1,
        launch: &'a dure_app::WorkflowSessionLaunchRequestV1,
    ) -> DomainStoreFuture<'a, dure_app::WorkflowSessionLaunchRequestV1> {
        Box::pin(workflow::launch::prepare(&self.pool, request, launch))
    }

    fn delegate_once_launch<'a>(
        &'a self,
        idempotency_key: &'a str,
    ) -> DomainStoreFuture<'a, Option<dure_app::WorkflowSessionLaunchRequestV1>> {
        Box::pin(workflow::launch::read(&self.pool, idempotency_key))
    }

    fn create_delegate_once<'a>(
        &'a self,
        request: &'a DelegateOnceRequestV1,
    ) -> DomainStoreFuture<'a, DelegateOnceReceiptV1> {
        Box::pin(workflow::create(&self.pool, request))
    }

    fn delegate_once_receipt<'a>(
        &'a self,
        idempotency_key: &'a str,
    ) -> DomainStoreFuture<'a, Option<DelegateOnceReceiptV1>> {
        Box::pin(workflow::receipt(&self.pool, idempotency_key))
    }

    fn delegate_once_receipt_for_dispatch<'a>(
        &'a self,
        task_id: &'a TaskIdV1,
        dispatch_id: &'a DispatchIdV1,
        generation: i64,
    ) -> DomainStoreFuture<'a, DelegateOnceReceiptV1> {
        Box::pin(workflow::receipt_for_exact_dispatch(
            &self.pool,
            task_id,
            dispatch_id,
            generation,
        ))
    }

    fn bind_delegate_once_session<'a>(
        &'a self,
        request: &'a DelegateOnceSessionBindingRequestV1,
    ) -> DomainStoreFuture<'a, DelegateOnceReceiptV1> {
        Box::pin(workflow::bind_session(&self.pool, request))
    }

    fn fail_delegate_once_start<'a>(
        &'a self,
        request: &'a DelegateOnceStartFailureRequestV1,
    ) -> DomainStoreFuture<'a, DelegateOnceReceiptV1> {
        Box::pin(workflow::fail_start(&self.pool, request))
    }

    fn claim_delegate_once_prompt<'a>(
        &'a self,
        request: &'a DelegateOncePromptClaimRequestV1,
    ) -> DomainStoreFuture<'a, WorkflowPromptDeliveryClaimV1> {
        Box::pin(workflow::claim_prompt(&self.pool, request))
    }

    fn record_delegate_once_prompt_outcome<'a>(
        &'a self,
        request: &'a DelegateOncePromptOutcomeRequestV1,
    ) -> DomainStoreFuture<'a, DelegateOnceReceiptV1> {
        Box::pin(workflow::record_prompt_outcome(&self.pool, request))
    }

    fn record_delegate_once_prompt_activity<'a>(
        &'a self,
        request: &'a DelegateOncePromptActivityRequestV1,
    ) -> DomainStoreFuture<'a, DelegateOnceReceiptV1> {
        Box::pin(workflow::record_prompt_activity(&self.pool, request))
    }
}

#[cfg(test)]
impl SqliteDomainStore {
    /// Another store on this database with one pooled connection and a zero
    /// busy timeout, so a write lock held elsewhere is observable as `Busy` at
    /// the moment of the call rather than inferred from a sleep. A busy write
    /// start retries on `busy_retry_delays`.
    pub(crate) async fn contending_writer(&self, busy_retry_delays: &'static [Duration]) -> Self {
        let options = self
            .pool
            .connect_options()
            .as_ref()
            .clone()
            .busy_timeout(Duration::ZERO);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        Self {
            pool,
            busy_retry_delays,
            ..self.clone()
        }
    }
}

#[cfg(test)]
mod agent_dispatch_stop_tests;
#[cfg(test)]
mod agent_runtime_close_tests;
#[cfg(test)]
mod agent_runtime_transition_tests;
#[cfg(test)]
mod agent_spawn_tests;
#[cfg(test)]
mod agent_timeline_tests;
#[cfg(test)]
mod checkpoint_tests;
#[cfg(test)]
mod migration_test_support;
#[cfg(test)]
mod provider_credential_profiles_tests;
#[cfg(test)]
mod provider_launch_defaults_tests;
#[cfg(test)]
mod provider_recovery_tests;

#[cfg(test)]
mod client_view_tests;
#[cfg(test)]
mod plugin_apply_tests;
#[cfg(test)]
mod pool_release_tests;
#[cfg(test)]
mod schedule_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;
