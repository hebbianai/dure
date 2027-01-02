//! The type this build reads each JSON column of the app store with
//! (#2774). Every older store's JSON, as this build opened the store, is read
//! with these: a type that can no longer read what an older version stored,
//! such as one with a new field it requires, fails there. A column named
//! `…_json`, or holding a JSON object or array, is listed here, or that test
//! names it. A change to the type the store reads a column with changes it
//! here too.

use std::collections::{BTreeMap, BTreeSet};

use agent_orchestration::contract::Event;
use agent_orchestration::domain::graph::{
    WorkflowRecord, WorkflowRun, WorkflowRunSummary, WorkflowVersion,
};
use agent_orchestration::domain::{
    AudienceGrant, DispatchDeadline, InteractionRecord, WorkerEndpoint,
};
use agent_orchestration::ports::state::{DeliveryEntry, IdempotencyEntry};
use dure_app::{
    AgentExecutionProfileV1, AgentGoalRecordV1, AgentManagerChoiceRecordV1,
    AgentPendingAnswerIntentV1, AgentPendingRequestV1, AgentQueuedTurnRecordV1,
    AgentRecoveryAttemptV1, AgentRuntimeAtRestMoveV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeCloseRecordV1, AgentRuntimeRemovalV1, AgentRuntimeRequestOutcomeV1,
    AgentRuntimeSelectionV1, AgentRuntimeTransitionRecordV1, AgentScopeCardV1,
    AgentSpawnJournalEventBodyV1, AgentSpawnJournalReceiptV1, AgentStartTurnIntentV1,
    AgentTimelineCommitReceiptV1, AgentTimelineItemBodyV1, BrowserProfileSpecV1,
    ChildResultNoticeV1, ChildResultPolicyV1, ClientLinkConsentV1, ClientLinkDestinationV1,
    ClientLinkRelayConsentV1, ClientOutboxEntryV1, ClientViewPresentationV1,
    GitCheckoutRemovalReceiptV1, OperationEventBodyV1, PluginApplyJournalEventBodyV2,
    PluginApplyJournalReceiptV2, PluginNativeOwnershipLedgerEventBodyV2,
    PluginNativeOwnershipReceiptV2, ProviderIdV1, ProviderLaunchDefaultV1,
    ProviderLaunchDefaultsPutReceiptV1, ProviderLaunchDefaultsPutRequestV1,
    ProviderLaunchFeatureIdV1, ProviderRecoveryPolicyV1, PullRequestEventV1, QueuedStartRequestV1,
    QueuedStartWaitReasonV1, ScheduleRecordV1, SessionCheckoutBindingV1, SessionCheckoutIdentityV1,
    WorkClaimRecordV1, WorkflowPromptDeliveryEvidenceV1, WorkflowSessionGenerationV1,
    WorkflowSessionLaunchRequestV1,
};
use serde_json::Value;

use super::store_rows::{Read, StoredReads, read};
use crate::agent_dispatch_stop::StoredStopPlanTailV1;
use crate::{RestingTurn, StopRequester};

/// What a workflow definition's write returned: the definition's record, or
/// the run a manual start made.
fn definition_receipt(text: &str) -> Result<(), String> {
    read::<WorkflowRecord>(text).or_else(|record| {
        read::<WorkflowRun>(text).map_err(|run| format!("as a record: {record}; as a run: {run}"))
    })
}

/// A queued input's notice: the notice, or a remote message's sender.
fn waiting_notice(text: &str) -> Result<(), String> {
    crate::remote_message_notices::notice(text)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// A schedule's target: a new agent's template, bare as every older store
/// holds it, or another target under its name.
fn schedule_target(text: &str) -> Result<(), String> {
    crate::schedules::target_from_stored(text)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// How this build reads the app store's JSON.
pub(super) const STORED: StoredReads = StoredReads {
    reads: READS,
    kept: KEPT_AS_TEXT,
    ending: Some("_json"),
};

/// Each JSON column, as `table.column`, with what this build reads it with.
const READS: &[(&str, Read)] = &[
    (
        "agent_checkout_roots.origin_json",
        read::<SessionCheckoutIdentityV1>,
    ),
    (
        "agent_context_actions.record_json",
        read::<crate::ContextAction>,
    ),
    (
        "agent_dispatch_stops.runtime_authority_json",
        read::<AgentRuntimeBindingAuthorityV1>,
    ),
    (
        "agent_dispatch_stops.runtime_selection_json",
        read::<AgentRuntimeSelectionV1>,
    ),
    (
        "agent_dispatch_stops.terminal_workspace_receipt_json",
        read::<GitCheckoutRemovalReceiptV1>,
    ),
    (
        "agent_dispatch_stops.workspace_action_json",
        read::<StoredStopPlanTailV1>,
    ),
    (
        "agent_goal_mutations.record_json",
        read::<AgentGoalRecordV1>,
    ),
    ("agent_goals.record_json", read::<AgentGoalRecordV1>),
    (
        "agent_scope_revisions.record_json",
        read::<AgentScopeCardV1>,
    ),
    (
        "agent_interaction_sessions.execution_profile_json",
        read::<AgentExecutionProfileV1>,
    ),
    (
        "child_result_terminal_deliveries.part_json",
        read::<crate::orchestration::child_transfers::TerminalPart>,
    ),
    (
        "agent_hand_offs.workers_json",
        read::<Vec<dure_app::AgentIdV1>>,
    ),
    (
        "agent_manager_choices.record_json",
        read::<AgentManagerChoiceRecordV1>,
    ),
    (
        "agent_pending_answer_effects.intent_json",
        read::<AgentPendingAnswerIntentV1>,
    ),
    (
        "agent_pending_answer_effects.provider_receipt_json",
        read::<Value>,
    ),
    (
        "agent_pending_answer_effects.request_json",
        read::<AgentPendingRequestV1>,
    ),
    ("agent_pending_requests.outcome_json", read::<Value>),
    ("agent_pending_requests.payload_json", read::<Value>),
    (
        "agent_provider_gaps.receipt_json",
        read::<AgentTimelineCommitReceiptV1>,
    ),
    (
        "agent_queued_turns.record_json",
        read::<AgentQueuedTurnRecordV1>,
    ),
    (
        "agent_recoveries.record_json",
        read::<AgentRecoveryAttemptV1>,
    ),
    (
        "agent_runtime_at_rest_changes.move_to_json",
        read::<AgentRuntimeAtRestMoveV1>,
    ),
    (
        "agent_runtime_closes.record_json",
        read::<AgentRuntimeCloseRecordV1>,
    ),
    (
        "agent_runtime_closes.removal_json",
        read::<AgentRuntimeRemovalV1>,
    ),
    (
        "agent_runtime_closes.resting_turn_json",
        read::<RestingTurn>,
    ),
    (
        "agent_runtime_closes.stopped_by_json",
        read::<StopRequester>,
    ),
    (
        "agent_runtime_selections.selection_json",
        read::<AgentRuntimeSelectionV1>,
    ),
    (
        "agent_runtime_transition_requests.outcome_json",
        read::<AgentRuntimeRequestOutcomeV1>,
    ),
    (
        "agent_runtime_transition_requests.restart_outcomes_json",
        read::<crate::RestartOutcomes>,
    ),
    (
        "agent_runtime_transitions.record_json",
        read::<AgentRuntimeTransitionRecordV1>,
    ),
    (
        "agent_spawn_events.body_json",
        read::<AgentSpawnJournalEventBodyV1>,
    ),
    (
        "agent_spawn_events.launch_features_json",
        read::<BTreeSet<ProviderLaunchFeatureIdV1>>,
    ),
    (
        "agent_spawn_receipts.receipt_json",
        read::<AgentSpawnJournalReceiptV1>,
    ),
    (
        "agent_start_queue.request_json",
        read::<QueuedStartRequestV1>,
    ),
    (
        "agent_start_queue.wait_reason_json",
        read::<QueuedStartWaitReasonV1>,
    ),
    (
        "agent_timeline_rows.body_json",
        read::<AgentTimelineItemBodyV1>,
    ),
    (
        "agent_timeline_source_receipts.receipt_json",
        read::<AgentTimelineCommitReceiptV1>,
    ),
    (
        "agent_turn_effects.intent_json",
        read::<AgentStartTurnIntentV1>,
    ),
    ("agent_turn_effects.provider_receipt_json", read::<Value>),
    ("browser_profiles.spec_json", read::<BrowserProfileSpecV1>),
    (
        "child_result_notices.record_json",
        read::<ChildResultNoticeV1>,
    ),
    (
        "child_result_policies.record_json",
        read::<ChildResultPolicyV1>,
    ),
    (
        "client_link_consents.record_json",
        read::<ClientLinkConsentV1>,
    ),
    (
        "client_link_relay_consents.record_json",
        read::<ClientLinkRelayConsentV1>,
    ),
    (
        "remote_servers.destination_json",
        read::<ClientLinkDestinationV1>,
    ),
    ("client_outbox_clients.accepts_json", read::<Vec<String>>),
    (
        "client_outbox_entries.record_json",
        read::<ClientOutboxEntryV1>,
    ),
    (
        "client_view_write_receipts.presentation_json",
        read::<ClientViewPresentationV1>,
    ),
    (
        "client_views.presentation_json",
        read::<ClientViewPresentationV1>,
    ),
    ("operation_events.body_json", read::<OperationEventBodyV1>),
    (
        "plugin_apply_events.body_json",
        read::<PluginApplyJournalEventBodyV2>,
    ),
    (
        "plugin_apply_receipts.receipt_json",
        read::<PluginApplyJournalReceiptV2>,
    ),
    (
        "plugin_native_ownership.receipt_json",
        read::<PluginNativeOwnershipReceiptV2>,
    ),
    (
        "plugin_native_ownership_events.body_json",
        read::<PluginNativeOwnershipLedgerEventBodyV2>,
    ),
    (
        "provider_launch_defaults.defaults_json",
        read::<BTreeMap<ProviderIdV1, ProviderLaunchDefaultV1>>,
    ),
    (
        "provider_launch_defaults.launch_features_json",
        read::<BTreeMap<ProviderIdV1, BTreeSet<ProviderLaunchFeatureIdV1>>>,
    ),
    (
        "provider_launch_defaults_put_receipts.receipt_json",
        read::<ProviderLaunchDefaultsPutReceiptV1>,
    ),
    (
        "provider_launch_defaults_put_receipts.request_json",
        read::<ProviderLaunchDefaultsPutRequestV1>,
    ),
    (
        "provider_recovery_mutations.record_json",
        read::<ProviderRecoveryPolicyV1>,
    ),
    (
        "provider_recovery_policies.record_json",
        read::<ProviderRecoveryPolicyV1>,
    ),
    ("pull_request_events.event_json", read::<PullRequestEventV1>),
    (
        "pull_request_questions.review_json",
        read::<crate::pr_review::Details>,
    ),
    ("remote_message_notices.record_json", waiting_notice),
    (
        "schedule_mutation_receipts.result_json",
        read::<ScheduleRecordV1>,
    ),
    (
        "schedule_occurrences.progress_json",
        read::<dure_app::ScheduleProgressV1>,
    ),
    ("schedule_occurrences.run_template_json", schedule_target),
    (
        "schedules.auto_pause_json",
        read::<dure_app::ScheduleAutoPauseV1>,
    ),
    ("schedules.run_template_json", schedule_target),
    (
        "session_checkout_bindings.binding_json",
        read::<SessionCheckoutBindingV1>,
    ),
    (
        "session_checkout_bindings.close_payload_json",
        read::<Value>,
    ),
    ("work_claims.record_json", read::<WorkClaimRecordV1>),
    ("work_levels.document_json", read::<dure_app::WorkLevelsV1>),
    (
        "work_claims.other_issues_json",
        read::<crate::work_claims::OtherIssues>,
    ),
    (
        "agent_spawn_work_levels.selection_json",
        read::<dure_app::WorkLevelStartV1>,
    ),
    (
        "workflow_definition_receipts.result_json",
        definition_receipt,
    ),
    ("workflow_definitions.record_json", read::<WorkflowRecord>),
    (
        "workflow_dispatch_launches.prepared_launch_json",
        read::<WorkflowSessionLaunchRequestV1>,
    ),
    (
        "workflow_dispatch_launches.prompt_delivery_evidence_json",
        read::<WorkflowPromptDeliveryEvidenceV1>,
    ),
    (
        "workflow_interaction_authorities.coordinator_grant_json",
        read::<AudienceGrant>,
    ),
    (
        "workflow_interaction_authorities.deadline_json",
        read::<DispatchDeadline>,
    ),
    (
        "workflow_interaction_authorities.worker_endpoint_json",
        read::<WorkerEndpoint>,
    ),
    (
        "workflow_interaction_authorities.worker_session_json",
        read::<WorkflowSessionGenerationV1>,
    ),
    (
        "workflow_interaction_deliveries.delivery_json",
        read::<DeliveryEntry>,
    ),
    ("workflow_interaction_events.event_json", read::<Event>),
    (
        "workflow_interaction_idempotency.entry_json",
        read::<IdempotencyEntry>,
    ),
    (
        "workflow_interactions.record_json",
        read::<InteractionRecord>,
    ),
    ("workflow_run_sources.record_json", read::<WorkflowRun>),
    (
        "workflow_run_sources.summary_json",
        read::<WorkflowRunSummary>,
    ),
    ("workflow_versions.record_json", read::<WorkflowVersion>),
];

/// JSON columns this build reads no type from: a request kept as it was
/// sent, which a retry is compared with as text.
const KEPT_AS_TEXT: &[&str] = &[
    "agent_goal_mutations.request_json",
    "agent_scope_mutations.request_json",
    "provider_recovery_mutations.request_json",
];
