// Nobody reads the backend's error output on a normal start. What it has to say
// is an event in its log (`backend_log/event.rs`).
#![cfg_attr(not(test), deny(clippy::print_stderr))]
// A partial library test build keeps fixtures that only the other part uses.
#![cfg_attr(
    all(
        test,
        any(feature = "test-service", feature = "test-workflow"),
        not(all(feature = "test-service", feature = "test-workflow"))
    ),
    allow(dead_code, unused_imports)
)]

// The control plane trusts owner-only Unix sockets, files and process groups
// throughout. A port to another platform belongs behind the existing
// platform adapters, not in fallbacks here.

mod account_sharing_log;
mod account_usage;
mod agent_change_feed;
mod agent_checkpoint_binding;
mod agent_compaction;
pub mod agent_conversation;
mod agent_conversation_activity;
pub mod agent_conversation_api;
mod agent_conversation_history;
mod agent_conversation_outcome;
mod agent_conversation_recover;
mod agent_dispatch_stop_apply;
mod agent_final_response;
mod agent_keep_awake;
mod agent_last_start;
mod agent_manager;
mod agent_mute;
mod agent_name;
mod agent_operation_lock;
mod agent_process;
mod agent_read;
mod agent_runtime_api;
mod agent_runtime_at_rest;
mod agent_runtime_changes;
mod agent_runtime_checkout;
mod agent_runtime_close_apply;
mod agent_runtime_conversation_lookup;
mod agent_runtime_native_io;
mod agent_runtime_native_rehost;
mod agent_runtime_projection;
mod agent_runtime_projection_context;
mod agent_runtime_recovery;
mod agent_runtime_remove_apply;
mod agent_runtime_resting;
mod agent_runtime_session_lookup;
mod agent_runtime_stake;
mod agent_runtime_stop_boundary;
mod agent_runtime_transition_apply;
mod agent_spawn_api;
mod agent_spawn_children;
mod agent_spawn_discard;
mod agent_spawn_host_check;
mod agent_spawn_parent_claim;
mod agent_spawn_parents;
mod agent_spawn_preview;
mod agent_spawn_worktree;
mod agent_start;
mod agent_turn_model;
mod agent_unfinished;
mod apps;
mod boot_clock;
mod chat_host_move;
mod cloud_task;
mod resume_choice;
use agent_spawn_preview::preview_agent_spawn;
use agent_spawn_preview::unattended_interaction_preference;
use folder_questions::UntrustedFolder;
use start_attendance::Attendance;
mod agent_goal;
mod agent_inbox;
mod agent_lifecycle;
mod agent_recovery;
mod agent_scope;
mod agent_spawn_apply;
mod agent_spawn_records;
mod agent_spawn_structured;
mod agent_spawn_support;
mod agent_start_queue;
mod asked_folders;
#[cfg(unix)]
mod backend_runtime_root;
#[cfg(windows)]
#[path = "backend_runtime_root_windows.rs"]
mod backend_runtime_root;
mod backend_scope;
mod browser_service;
mod chat_limits;
mod child_result_delivery;
mod child_result_notices;
mod child_result_policy;
pub mod claude_process_relay;
#[cfg(windows)]
pub mod cli_command;
mod conversation_folder;
mod deadline_operation;
mod dispatch_deadlines;
mod first_prompt;
mod folder_questions;
mod gateway;
mod gemini_extension;
mod generation_lock;
mod heavy_turn;
#[cfg(unix)]
mod held_process;
#[cfg(windows)]
#[path = "held_process_windows.rs"]
mod held_process;
mod hmux_build_info;
mod hmux_session_inspection;
mod host_pass;
mod hub_run_record;
mod inbox_wake_policy;
mod installation_identity;
mod interaction_wake;
pub mod macos_starter_cleanup;
pub mod macos_starter_launch;
// Hmux's own tests of the reporter use the rest of it.
#[cfg(all(test, unix))]
#[allow(dead_code)]
#[path = "../../../../hmux/crates/hmux-client/src/report_agent_state/late_host.rs"]
mod late_host;
mod limit_menu;
mod limit_stop;
// Claude reads the error output of a hook.
#[allow(clippy::print_stderr)]
pub mod managed_claude_hook;
#[cfg(any(windows, test))]
mod managed_launch;
mod managed_rehost_preflight;
pub mod slow_statement_log;
pub use dure_agent_transcripts::person_home;
#[cfg(windows)]
pub use managed_launch::managed_launch;
/// Has this program send Ctrl+C to the one whose process ID follows.
#[cfg(windows)]
pub const SEND_CTRL_C: &str = "send-ctrl-c";
pub use managed_rehost_preflight::managed_rehost_preflight;
mod managed_rehost_recovery;
mod managed_structured_runtime;
pub mod mcp_stdio_relay;
mod message_sender;
mod orchestration_context_batch;
mod orchestration_event_batch;
mod orchestration_event_inspection;
mod orchestration_invoke;
mod orchestration_session_observation;
mod orchestration_wake_inspection;
mod person_request;
mod phone_hub;
pub mod pi_connection_driver;
mod previous_backend;
mod project_resolve;
mod provider_account_name;
mod provider_commands;
pub mod provider_credential_profile;
mod provider_model_catalog;
mod provider_recovery_api;
mod refusal_record;
mod release_use;
mod resource_reservation;
pub use release_use::release_use;
mod workspace_environment;
use provider_executable::resolve_provider_executable;
mod provider_permission;
mod pull_requests;
mod request_execution;
mod run_links;
mod schedule_runtime;
mod workflow_graph;
use orchestration_invoke::invoke_orchestration;
mod caller_agent_claim;
mod capability_wire;
mod client_link;
mod client_outbox;
mod commitments;
mod conversation_storage;
mod macos_local_network;
mod private_details;
mod project_accounts;
mod project_redaction;
mod replacement;
mod service_lifecycle;
mod session_chat_runtime;
mod signed_folder_trust;
mod start_attendance;
mod start_gate;
mod storage_api;
mod storage_warning;
mod store_upkeep;
mod structured_provider_composition;
mod team;
mod timeline_turns;
mod work_claim;
mod work_levels;

#[cfg(all(test, unix))]
use dure_provider_runtime::managed_create_recovery_test_support;
#[cfg(any(unix, windows))]
use dure_provider_runtime::private_driver_socket;
pub use dure_provider_runtime::{
    acp_connection_driver, backend_log, claude_conversation_host, claude_sdk_host_client,
    claude_sdk_host_supervisor, claude_structured_runtime, claude_timeline_bridge,
    codex_connection_driver, managed_conversation_identity,
};
use dure_provider_runtime::{
    acp_timeline_bridge, attach_progress, backend_dispatch_error, bounded_log,
    codex_structured_connection, control_plane_build_identity, exact_path, file_access,
    launch_failures, managed_launch_left, managed_provider_connection, managed_stop,
    owned_process_group, owner_write_access, pi_session_client, pi_timeline_bridge,
    primary_checkout, private_record, project_catalog, provider_executable, provider_extension,
    provider_login_observation, provider_sign_in, provider_timeline_journal,
    provider_turn_boundary, provider_turn_settings, reread, runtime_login_failures,
    stdio_connection_driver, structured_provider_runtime, wall_clock, workspace_git,
};
#[cfg(test)]
pub use dure_provider_runtime::{fixture_executable, fixture_files};
#[cfg(test)]
use dure_provider_runtime::{fixture_programs, fixture_stream, timeline_bridge_test_support};

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use agent_orchestration::contract::{
    AnswerDecisionReceipt, AnswerDecisionRequest, CompleteDispatchRequest, CreateRunRequest,
    DispatchContextReceipt, GetInteractionRequest, InteractionDraft, InteractionDraftCommon,
    ORCHESTRATION_API_VERSION, OpenInteractionRequest, ServiceError,
};
use agent_orchestration::domain::{
    Audience, AudienceGrant, CapabilityRef, ChannelEpochRef, DecisionAnswer, HostInstanceRef,
    IntegrationCapabilityReceipt, InteractionId, InteractionSender, InteractionTarget,
    MembershipRef, MessagePurpose, ParticipantRef, ProviderRef, Revision, RoleRef, RunTaskSpec,
    RunnerInstanceRef, RunnerPrincipalRef, RuntimeRef, SessionIdentityRef, SessionRef,
    TargetReferenceRef, TerminalEpochRef, WorkerEndpointFence, WorkerEndpointRef,
    WorkerSessionGeneration, WorkflowKindRef, WorkspaceId,
};
use agent_orchestration::service::{create_run_target, worker_session_identity};
use dure_app::{
    AGENT_SPAWN_SCHEMA_VERSION_V1, AgentCheckpointBindingAuthorityV1, AgentExecutionProfileV1,
    AgentIdV1, AgentProviderConversationPlanV1, AgentProviderRegistry, AgentSpawnEffortSelectionV1,
    AgentSpawnInteractionPreferenceV1, AgentSpawnLaunchPlanV1, AgentSpawnModelSelectionV1,
    AgentSpawnParentAgentV1, AgentSpawnParentClientV1, AgentSpawnParentV1,
    AgentSpawnPreviewIntentV1, AgentSpawnPromptDigestV1, AgentSpawnSendDeliveryV1,
    AgentSpawnWorktreePolicyV1, AgentStartCauseV1, CLIENT_VIEW_STATE_SCHEMA_VERSION_V1,
    ClientViewGenerationAdvanceRequestV1, ClientViewIdentityV1, ClientViewNamespaceV1,
    ClientViewWriteRequestV1, DELEGATE_ONCE_SCHEMA_VERSION_V1, DelegateOnceCompletionRequestV1,
    DelegateOncePromptActivityRequestV1, DelegateOncePromptClaimRequestV1,
    DelegateOncePromptOutcomeRequestV1, DelegateOnceReceiptV1, DelegateOnceRequestV1,
    DelegateOnceSessionBindingRequestV1, DelegateOnceStartFailureRequestV1, DispatchIdV1,
    DomainStore, DomainStoreErrorV1, ProjectIdV1, ProviderIdV1, ProviderLaunchDefaultsPutRequestV1,
    ProviderLaunchPermissionOverrideV1, ProviderPermissionModeV1, RuntimeAdapterRegistry,
    RuntimeKindIdV1, RuntimeSessionProbeReceiptV1, TaskIdV1, WorkflowDispatchStateV1,
    WorkflowEffectiveLaunchRepairRequestV1, WorkflowPromptActivityObservationRequestV1,
    WorkflowPromptActivityObserver, WorkflowPromptActivityReceiptV1, WorkflowPromptActivityStateV1,
    WorkflowPromptDeliverer, WorkflowPromptDeliveryIntentV1, WorkflowPromptDeliveryOutcomeV1,
    WorkflowPromptDeliveryRequestV1, WorkflowPromptDeliveryStateV1, WorkflowSessionGenerationV1,
    WorkflowSessionLaunchFailureDispositionV1, WorkflowSessionLaunchRequestV1,
    WorkflowSessionPrelaunchCommandV1, WorkflowStore, WorkspaceIdV1, prepare_delegate_once,
    prepare_delegate_once_handoff,
};
use dure_app_sqlite::{
    OrchestrationDispatchContextRequestV1, OrchestrationDispatchGenerationV1,
    OrchestrationDispatchSessionRebindRequestV1, OrchestrationManagedCreateKeyStateV1,
    SqliteDomainStore, orchestration_session_identity,
};
use dure_backend_client::FileState;
use dure_backend_client::local_stream::{UncheckedStream, first_line};
use dure_private_files::{
    Entry, NotOwnerOnly, assert_owner_directory, assert_owner_regular_file,
    ensure_owner_subdirectory, open_without_following,
};
use hmux_client::{
    ManagedRehostResolution, PermissionMode as HmuxPermissionMode,
    recovery_journal::managed_create_ledger::completed_create_receipt,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Mutex, Notify, OwnedSemaphorePermit, Semaphore};
use tokio::time::{Duration, timeout};

use backend_dispatch_error::{BackendDispatchError, BackendFailureDispositionV1};
pub use dure_provider_runtime::ControlPlaneError;
#[cfg(windows)]
use file_access::made_or_opened;
pub(crate) use file_access::may_run;
use file_access::{owner_append_file, owner_file};
use project_catalog::{register_project, valid_project_id, valid_project_path};
pub use provider_extension::provider_runtime_integration_status;
use wall_clock::now_ms;
mod runtime_extension;
mod workflow_launch;

#[cfg(not(test))]
use control_plane_build_identity::capabilities as control_plane_capabilities;
use control_plane_build_identity::{
    current_build_id as control_plane_build_id,
    identity_api_version as control_plane_identity_api_version,
    identity_kind as control_plane_identity_kind, release_version as control_plane_release_version,
};
pub use gateway::gateway;
pub use generation_lock::{AwaitGenerationStoppedOptions, await_generation_stopped};
use hmux_session_inspection::{
    ExpectedHmuxSession, HmuxSessionInspection, HmuxSessionInspectionFailure,
    parse_exact_hmux_session, parse_exact_hmux_session_for_transition,
};
pub use hub_run_record::{HubLaunch, HubLaunchReason, LAUNCH_REASON_ENVIRONMENT};
use orchestration_session_observation::verify_exact_orchestration_session;
pub use previous_backend::{
    EndPreviousBackendOptions, EndPreviousOutcomeV1, EndRefusal, EndStage, PreviousBackendOptions,
    PreviousBackendV1, end_previous_backend, previous_backend,
};
pub use service_lifecycle::{
    ActivateStagedOptions, ControlPlaneEndpoint, PreparedControlPlane, ServiceFuture,
    activate_staged, prepare_with_agent_conversation_runtimes, serve,
};

const BACKEND_ID: &str = "dure-local";
const BACKEND_PROTOCOL_API: &str = "dure.backend-transport/v1";
const BACKEND_REQUEST_KIND: &str = "dure.backend.request";
const BACKEND_RESPONSE_KIND: &str = "dure.backend.response";
const BACKEND_ERROR_KIND: &str = "dure.backend.error";
const SERVICE_DESCRIPTOR_SCHEMA_VERSION: u16 = 5;
const CURRENT_SESSION_TARGET_REFERENCE: &str = "orchestration.current-session";
const HMUX_RUNTIME_KIND_ID: &str = "runtime.hmux";
const MAX_REQUEST_BYTES: u64 = dure_backend_client::MAX_REQUEST_BYTES as u64;
const MAX_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_HMUX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_HMUX_SESSION_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_HMUX_SESSION_CATALOG_BYTES: usize = 960 * 1024;
const MAX_PROJECT_QUERY_ITEMS: usize = 128;
const MAX_SESSION_ITEMS: usize = 128;
const MAX_SESSION_READ_LINES: usize = 512;
const MAX_SESSION_PROBE_BUDGET_MS: u64 = 10_000;
/// The largest file the backend accepts as an executable identity. It
/// resolves its own executable as one at startup, so a build of the backend
/// over this cannot start.
pub const MAX_LOCAL_EXECUTABLE_BYTES: u64 = 256 * 1024 * 1024;
const HMUX_QUERY_TIMEOUT: Duration = Duration::from_millis(2_500);
#[cfg(test)]
use workflow_tests::hmux_query::HMUX_TEST_QUERY_LOCK;
const REQUEST_IO_TIMEOUT: Duration = Duration::from_secs(2);
const PERSISTENT_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
// Response deadlines bound client waiting. request_execution keeps admitted,
// durable effects alive so a disconnect cannot leave their journaled state
// half-applied. The larger budget still avoids needless retry traffic on a
// loaded machine (owner decision 2026-09-01).
const REQUEST_DEADLINE: Duration = Duration::from_secs(20);
const WORKFLOW_REQUEST_DEADLINE: Duration = Duration::from_secs(180);
const MAX_ACTIVE_REQUESTS: usize = 16;
const MAX_ACTIVE_SUBSCRIPTIONS: usize = 64;
const MAX_ACTIVE_TURNS: usize = heavy_turn::MAX_ACTIVE_TURNS;
// Long-lived observers and heavy-command turns must not consume the admission
// budget ordinary framed requests need.
const MAX_ACTIVE_CONNECTIONS: usize =
    MAX_ACTIVE_SUBSCRIPTIONS + MAX_ACTIVE_REQUESTS + MAX_ACTIVE_TURNS;
const PERSISTENT_CONNECTION_CAPABILITY: &str = "backend.connection.persistent";
const PERSISTENT_CONNECTION_MODE: &str = "persistent_v1";
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlPlaneIdentityV1 {
    pub schema_version: u32,
    pub api_version: &'static str,
    pub kind: &'static str,
    pub build_id: &'static str,
    pub capabilities: Vec<&'static str>,
}

pub fn control_plane_identity() -> ControlPlaneIdentityV1 {
    ControlPlaneIdentityV1 {
        schema_version: 1,
        api_version: control_plane_identity_api_version(),
        kind: control_plane_identity_kind(),
        build_id: control_plane_build_id(),
        capabilities: control_plane_capabilities()
            .iter()
            .map(String::as_str)
            .collect(),
    }
}

#[derive(Clone, Debug)]
pub struct ServeOptions {
    pub home: PathBuf,
    pub hmux_bin: PathBuf,
    pub hmux_runtime_bin: PathBuf,
    pub hmux_discovery_root: PathBuf,
    pub claude_structured_runtime: Option<ClaudeStructuredRuntimeOptions>,
    pub launch_executable: Option<PathBuf>,
    pub expected_generation: Option<String>,
    pub activation_source_generation: Option<String>,
    pub staged: bool,
    /// The person's home, whose own Claude login the backend's usage check
    /// reads beside the registered accounts, and the `HOME` it reads and
    /// renews every account with (#3202). `None`, as a test passes, checks no
    /// account: each reads as the home unavailable, so no test reads or
    /// renews a login of the person running it.
    pub person_home: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct ClaudeStructuredRuntimeOptions {
    pub node_bin: PathBuf,
    pub host_entrypoint: PathBuf,
    pub relay_bin: PathBuf,
    pub runtime_root: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlPlanePreflightV1 {
    pub schema_version: u16,
    pub kind: &'static str,
    pub build_id: &'static str,
    pub descriptor_schema_version: u16,
    pub hmux_identity: HmuxToolchainIdentity,
}

#[derive(Clone, Debug)]
pub struct GatewayOptions {
    pub server_once: bool,
    pub server_apps: bool,
    pub socket_path: PathBuf,
    pub expected_generation: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProtocolVersion {
    major: u16,
    minor: u16,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExpectedProtocol {
    minimum: ProtocolVersion,
    maximum: ProtocolVersion,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExpectedBackend {
    backend_id: String,
    generation: String,
    #[serde(default)]
    scope_id: Option<String>,
    protocol: ExpectedProtocol,
    required_capabilities: Vec<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BackendRequest {
    schema_version: u16,
    api_version: String,
    kind: String,
    request_id: String,
    operation: String,
    expected: ExpectedBackend,
    body: Value,
    #[serde(default)]
    connection: Option<BackendConnection>,
    /// The person's mark on turn input: only a client the person writes in
    /// (the app's composer, and their paired phone through its hub) sends it. It names the route the input came on,
    /// not an authenticated identity.
    #[serde(default)]
    input_origin: Option<dure_app::AgentInputOriginV1>,
}

/// Its `Debug` leaves the body out: a body may hold what a person wrote, such
/// as a notice's text.
impl std::fmt::Debug for BackendRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BackendRequest")
            .field("schema_version", &self.schema_version)
            .field("api_version", &self.api_version)
            .field("kind", &self.kind)
            .field(
                "request_id",
                &(self.operation != phone_hub::personal_secret::OPERATION)
                    .then_some(&self.request_id),
            )
            .field("operation", &self.operation)
            .field("expected", &self.expected)
            .field("connection", &self.connection)
            .field("input_origin", &self.input_origin)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BackendConnection {
    mode: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BackendShutdownBody {
    schema_version: u16,
    mode: String,
    #[serde(default)]
    target: Option<BackendShutdownTarget>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BackendShutdownTarget {
    generation: String,
    build_id: String,
    control_plane_identity: LocalExecutableIdentity,
    hmux_identity: HmuxToolchainIdentity,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LocalExecutableIdentity {
    executable_path: PathBuf,
    executable_device: String,
    executable_inode: String,
    executable_size: String,
    executable_modified: String,
    executable_sha256: String,
}

const REPLACEMENT_INTENT_KIND: &str = "dure.local_backend_replacement_intent";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersistedReplacementIntent {
    schema_version: u16,
    kind: String,
    source: PersistedReplacementSource,
    target: BackendShutdownTarget,
    created_at_ms: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersistedReplacementSource {
    generation: String,
    build_id: Option<String>,
    hmux_identity: Option<HmuxToolchainIdentity>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HmuxStopFence {
    runner_principal: String,
    runner_instance: String,
    channel_epoch: String,
    host_instance_id: String,
    terminal_epoch: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BindingEnsureBody {
    schema_version: u16,
    agent_id: AgentIdV1,
    session_id: String,
    workspace_id: String,
    display_name: String,
    worktree_path: String,
    stop_fence: HmuxStopFence,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SessionsListBody {
    schema_version: u16,
    probe_budget_ms: u64,
    max_items: usize,
    #[serde(default)]
    prioritized: Vec<SessionsListPriority>,
    #[serde(default)]
    page: Option<hmux_client::SessionCatalogPage>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SessionsListPriority {
    session_id: String,
    workspace_id: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HmuxSessionCatalog {
    schema_version: u16,
    complete: bool,
    prioritized_items: usize,
    sessions: Vec<Value>,
    truncation: HmuxSessionCatalogTruncation,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HmuxSessionCatalogTruncation {
    items: bool,
    omitted_count: usize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SessionsShowBody {
    schema_version: u16,
    session_id: String,
    #[serde(default)]
    workspace_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SessionsReadBody {
    schema_version: u16,
    session_id: String,
    workspace_id: String,
    lines: usize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HmuxReadPayload {
    ok: bool,
    sequence_through: String,
    lines: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DelegateOnceCompleteBody {
    schema_version: u16,
    task_id: TaskIdV1,
    dispatch_id: DispatchIdV1,
    generation: i64,
    session: WorkflowSessionGenerationV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DelegateOnceShowBody {
    schema_version: u16,
    task_id: TaskIdV1,
    dispatch_id: DispatchIdV1,
    generation: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OrchestrationInvokeBody {
    api_version: String,
    method: String,
    body: Value,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OrchestrationContextBody {
    schema_version: u16,
    #[serde(default)]
    target: Option<InteractionTarget>,
    session: WorkflowSessionGenerationV1,
    integration_receipt: IntegrationCapabilityReceipt,
    idempotency_key: String,
    resolved_at_ms: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OrchestrationContextGetBody {
    resting_agent_id: Option<AgentIdV1>,
    schema_version: u16,
    session: WorkflowSessionGenerationV1,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OrchestrationDispatchSessionReconcileBody {
    schema_version: u16,
    expected: OrchestrationDispatchGenerationV1,
    target: WorkflowSessionGenerationV1,
    reconciled_at_ms: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExactSessionMessageOpenBody {
    wake_urgency: Option<inbox_wake_policy::Urgency>,
    resting_agent_id: Option<AgentIdV1>,
    schema_version: u16,
    session: WorkflowSessionGenerationV1,
    expected_endpoint_ref: String,
    idempotency_key: String,
    interaction_id: String,
    title: String,
    description_markdown: String,
    opened_at_ms: i64,
    #[serde(default)]
    sender: Option<message_sender::MessageSenderClaimV1>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExactSessionDecisionAnswerBody {
    schema_version: u16,
    session: WorkflowSessionGenerationV1,
    expected_dispatch_revision: Revision,
    expected_reply_capability: String,
    idempotency_key: String,
    interaction_id: InteractionId,
    expected_revision: Revision,
    answer: DecisionAnswer,
    answered_at_ms: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RunCreateBody {
    schema_version: u16,
    workflow_kind_ref: WorkflowKindRef,
    task: RunTaskSpec,
    session: WorkflowSessionGenerationV1,
    integration_receipt: IntegrationCapabilityReceipt,
    runtime_ref: RuntimeRef,
    target_reference: TargetReferenceRef,
    idempotency_key: String,
    created_at_ms: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProjectsListBody {
    schema_version: u16,
    max_items: usize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProjectsShowBody {
    schema_version: u16,
    project_id: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProjectsRegisterBody {
    schema_version: u16,
    project_id: String,
    display_name: String,
    root: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ServiceDescriptor {
    schema_version: u16,
    backend_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    build_id: Option<String>,
    generation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    activation_source_generation: Option<String>,
    socket_path: PathBuf,
    database_path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    control_plane_identity: Option<LocalExecutableIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_executable_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_executable_device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_executable_inode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_executable_size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_executable_modified: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_executable_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_runtime_executable_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_runtime_executable_device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_runtime_executable_inode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_runtime_executable_size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_runtime_executable_modified: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_runtime_executable_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_discovery_root: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_discovery_device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hmux_discovery_inode: Option<String>,
    process_id: u32,
    observed_at_ms: i64,
}

struct ServiceState {
    scope_id: String,
    account_usage: account_usage::AccountUsage,
    browser: browser_service::BrowserService,
    mail: apps::Connections,
    server_apps: apps::server::Desktops,
    phone_hub: phone_hub::PhoneHubService,
    descriptor: ServiceDescriptor,
    canonical_descriptor_path: PathBuf,
    hmux_identity: HmuxToolchainIdentity,
    projects_catalog_path: PathBuf,
    /// The Dure home this backend serves: its backend profile catalog and
    /// SSH references (`dure-backend-client`).
    home: PathBuf,
    /// How this backend asks the person for consent to a remote backend,
    /// fixed by the platform: the system's prompt on macOS, a typed host on
    /// Linux and Windows.
    consent_asking: client_link::ConsentAsking,
    /// Where this backend keeps the key it seals each consent with.
    consent_keys: client_link::ConsentKeys,
    /// The links to the remote backends this computer consented to.
    client_links: Arc<client_link::Links>,
    remote_outboxes: Arc<dyn client_link::RemoteOutboxes>,
    remote_inboxes: Arc<dyn client_link::RemoteInboxes>,
    agent_providers: Arc<AgentProviderRegistry>,
    provider_runtime_integrations: Arc<dyn provider_extension::ProviderRuntimeIntegrationSource>,
    runtime_adapters: Arc<RuntimeAdapterRegistry>,
    credential_aware_workflow_launcher:
        Arc<dyn workflow_launch::CredentialAwareWorkflowSessionLauncher>,
    workflow_prompt_deliverer: Arc<dyn WorkflowPromptDeliverer>,
    /// Messages typed into terminals that have no inbox (#1925).
    typed_messages: agent_inbox::TypedMessages,
    /// The first prompts Hosts hold, and what became of them (#4363).
    first_prompts: first_prompt::FirstPrompts,
    workflow_prompt_activity_observer: Arc<dyn WorkflowPromptActivityObserver>,
    workspace_acquirer: Arc<dyn workspace_git::WorkspaceAcquirer>,
    pull_requests: pull_requests::PullRequestService,
    store: Arc<SqliteDomainStore>,
    credential_profiles:
        Arc<provider_credential_profile::ProviderCredentialProfileRegistry<SqliteDomainStore>>,
    structured_runtimes: Arc<structured_provider_runtime::StructuredProviderRuntimeRegistry>,
    agent_conversation_runtimes: Arc<agent_conversation_api::AgentConversationRuntimeRegistry>,
    agent_conversations: Arc<agent_conversation_api::AgentConversationApi<SqliteDomainStore>>,
    agent_operations: agent_operation_lock::AgentOperationLocks,
    agent_start_names: tokio::sync::Mutex<()>,
    cloud_tasks: cloud_task::Clean,
    work_presses: std::sync::Mutex<cloud_task::later::Presses>,
    project_redaction_lock: tokio::sync::Mutex<()>,
    provider_suggestions: agent_spawn_preview::suggest::Queue,
    /// Progress probes run at most once a minute, independently of admissions.
    schedule_review: Mutex<schedule_runtime::Review>,
    start_queue: Arc<agent_start_queue::StartQueue>,
    resume_choices: resume_choice::Menus,
    agent_directory_root: PathBuf,
    /// Each parent-linked Run, shared by child results and the disk warning.
    run_links: run_links::RunLinks,
    /// What the Host pass read of the terminal children whose inspections
    /// child-result delivery keeps.
    child_hosts: Arc<child_result_delivery::ChildHosts>,
    child_result_retries: child_result_notices::Retries,
    wake_watch: Arc<interaction_wake::QueuedWakeWatch>,
    /// The Agents that keep a change for their rest (#3902).
    at_rest: Arc<agent_runtime_at_rest::AtRestWatch>,
    agent_runtime_changes: agent_change_feed::AgentChangeTopic,
    agent_manager_changes: agent_change_feed::AgentChangeTopic,
    agent_read_changes: agent_change_feed::AgentChangeTopic,
    agent_mutes: Arc<agent_mute::AgentMutes>,
    agent_unfinished: Arc<agent_unfinished::AgentUnfinished>,
    /// Starts that wait for the person to trust their folder.
    folder_questions: folder_questions::FolderQuestions,
    /// The client outbox's wake signal, read slots and waiting reads.
    client_outbox: client_outbox::OutboxRuntime,
    agent_runtime_recovery_wake: Notify,
    /// The runtimes an account switch started that recovery waits on.
    native_recovery_watches: Arc<agent_recovery::TargetWatches>,
    /// The native terminal Agents whose Host generation the Host pass read
    /// gone, which the pass leaves unprobed for a day.
    host_absences: Arc<host_pass::HostAbsences>,
    /// What usage readings decided about native error episodes with no
    /// reason, which the Host pass keeps to the open ones.
    native_limits: agent_recovery::LimitEpisodes,
    /// The other provider's earlier reset that Agents at both limits wait for.
    other_resets: agent_recovery::other_reset::OtherResets,
    /// What the sources of the latest changes had running in the background
    /// right before their stop, for the sessions that follow them.
    left_work: agent_runtime_transition_apply::left_work::LeftWorkNotes,
    /// What each Agent's latest turn ran on, for the listings.
    turn_models: agent_turn_model::TurnModels,
    compactions: agent_compaction::Compactions,
    limit_moves: phone_hub::LimitMoves,
    held_wakes: agent_runtime_transition_apply::HeldWakes,
    stable_runtime_requests: agent_runtime_recovery::StableRuntimeRequests,
    rehost_watches: managed_rehost_recovery::RehostWatches,
    managed_rehost_recovery_wake: Notify,
    goal_wakeup: Notify,
    commitments_wakeup: Notify,
    commitments_compaction_backoff: commitments::CompactionReminderBackoff,
    runtime_idle: agent_runtime_transition_apply::deferred::idle::IdleRuntime,
    project_catalog_lock: Mutex<()>,
    workflow_lock: Mutex<()>,
    /// Serializes `agent_manager.choose`, so crossing moves can't store a loop.
    agent_manager_lock: tokio::sync::RwLock<()>,
    request_slots: Arc<Semaphore>,
    /// For requests to stop: work that never ends may hold every other slot.
    stop_slots: Arc<Semaphore>,
    subscription_slots: Arc<Semaphore>,
    turn_slots: Arc<Semaphore>,
    connection_slots: Arc<Semaphore>,
    heavy_turns: Arc<heavy_turn::HeavyTurns>,
    storage_inspection: storage_api::InspectionWalk,
    background_loops: service_lifecycle::background_loops::BackgroundLoopHealth,
    replacement: replacement::Replacement,
    /// How long a terminal's stop is asked again while its outcome is
    /// unknown: `managed_stop::OUTCOME_TIMEOUT` outside tests.
    stop_patience: Duration,
    shutdown: Notify,
}

impl ServiceState {
    async fn first_setup_blocks(
        &self,
        source: &dure_app::AgentRuntimeSelectionV1,
        provider: &ProviderIdV1,
        profile: &AgentExecutionProfileV1,
        mode: dure_app::AgentInteractionProfileV1,
        wake: bool,
    ) -> bool {
        let profiles = &self.credential_profiles;
        mode == dure_app::AgentInteractionProfileV1::NativeCli
            && (wake
                || source.interaction_profile != mode
                || &source.provider_id != provider
                || source.execution_profile.reference_id() != profile.reference_id())
            && profiles.first_setup_open(provider, profile).await
    }

    async fn first_setup_on_resume(
        &self,
        intent: &dure_app::AgentRuntimeTransitionIntentV1,
        wake: bool,
    ) -> Result<Option<BackendDispatchError>, DomainStoreErrorV1> {
        let source = &intent.source;
        let provider = intent.target_provider_id();
        let profile = &intent.target_execution_profile;
        let mode = intent.target_interaction_profile;
        if mode == dure_app::AgentInteractionProfileV1::NativeCli
            && provider.as_str() == "antigravity"
            && !self.store.agent_runs_in_cloud(&source.agent_id).await?
            && self
                .first_setup_blocks(source, provider, profile, mode, wake)
                .await
        {
            return Ok(Some(self.first_setup_refusal(profile, true).await));
        }
        Ok(None)
    }

    async fn first_setup_refusal(
        &self,
        profile: &AgentExecutionProfileV1,
        unchanged: bool,
    ) -> BackendDispatchError {
        let provider = ProviderIdV1::new("antigravity").expect("valid provider");
        let account = profile.reference_id();
        let name = agent_recovery::account_name(&self.store, &provider, profile)
            .await
            .unwrap_or_default();
        let login = name.as_deref().unwrap_or("this account");
        let (prefix, choice) = match unchanged {
            true => ("Nothing changed. ", ""),
            false => ("", ", or start this one as a Chat"),
        };
        BackendDispatchError::terminal(provider_credential_profile::FIRST_SETUP_OPEN)
            .with_message(&format!("{prefix}Antigravity's first setup is still open for {login}. Start an agent on it without a task and answer its questions in its terminal{choice}. Then try again."))
            .with_details(json!({ "accountId": account, "accountName": name, "unchanged": unchanged }))
    }

    /// A provider refused to plan a launch. When the refused check is the
    /// managed integration, also name the unmet requirement and the document
    /// (relative to the Dure home) so the caller can fix the host.
    fn provider_preflight_failure(
        &self,
        code: &str,
        provider_id: &ProviderIdV1,
        reason: &str,
    ) -> BackendDispatchError {
        let mut error = BackendDispatchError::provider_preflight(code, reason);
        if reason == provider_extension::PROVIDER_RUNTIME_INTEGRATION_UNAVAILABLE {
            if let (Some(refusal), Some(Value::Object(details))) = (
                self.provider_runtime_integrations.refusal(provider_id),
                error.details.as_mut(),
            ) {
                details.insert("requirement".into(), refusal.requirement.as_str().into());
                details.insert("integrationFile".into(), refusal.document.into());
                if let Some(fault) = refusal.fault {
                    details.insert("integrationFault".into(), json!(fault));
                }
            }
        }
        error
    }

    /// One of `slots` to run `operation` in, for every client: the socket's
    /// and the phone hub's. Only the mutation authority changes agents; a
    /// backend that is being replaced still answers what reads durable state.
    /// The slots an operation is admitted from. A computer's outbox read
    /// may wait, so it takes one from the outbox's own small pool, not an
    /// ordinary request's or a conversation subscription's.
    fn slots_for(&self, operation: &str) -> &Arc<Semaphore> {
        if operation == client_outbox::READ {
            self.client_outbox.read_slots()
        } else if operation == "backend.shutdown" {
            &self.stop_slots
        } else {
            &self.request_slots
        }
    }

    fn admit_request(
        &self,
        operation: &str,
        slots: &Arc<Semaphore>,
    ) -> Result<OwnedSemaphorePermit, BackendDispatchError> {
        if !matches!(
            operation,
            "backend.ping"
                | "backend.release"
                | "backend.scope"
                | "backend.shutdown"
                | macos_local_network::STATUS_OPERATION
        ) && !dure_app::is_durable_agent_observation(operation)
            && !self.is_mutation_authority()
        {
            return Err(self.waits_for_authority());
        }
        Arc::clone(slots).try_acquire_owned().map_err(|_| {
            BackendDispatchError::retry_same(
                "backend_busy",
                "backend request capacity is exhausted",
            )
        })
    }

    /// Why a request that needs authority is refused. What passes within
    /// seconds needs no reason; a longer wait for the one it replaced does.
    fn waits_for_authority(&self) -> BackendDispatchError {
        let Some(wait) = self.wait_for_previous().filter(|wait| wait.long) else {
            return BackendDispatchError::retry_same(
                "recovering",
                "backend authority is switching generations",
            );
        };
        BackendDispatchError {
            details: Some(json!({ "waitsForPrevious": wait })),
            ..BackendDispatchError::retry_same(
                "recovering",
                "this backend waits for the older one it replaced to end, and takes no changes until then",
            )
        }
    }

    /// Whether this backend still waits for the one it replaced, as it is now.
    fn wait_for_previous(&self) -> Option<replacement::WaitsForPreviousV1> {
        if self.is_mutation_authority() {
            return None;
        }
        self.replacement
            .wait(self.canonical_descriptor_path.parent()?)
    }

    async fn wait_for_mutation_authority(&self) {
        // Staged activation is published by another process. Goal
        // continuation waits for this authority.
        while !self.is_mutation_authority() {
            tokio::time::sleep(self.replacement.poll()).await;
        }
    }

    fn is_canonical_authority(&self) -> bool {
        read_descriptor(&self.canonical_descriptor_path)
            .ok()
            .flatten()
            .is_some_and(|descriptor| descriptor == self.descriptor)
    }

    fn is_mutation_authority(&self) -> bool {
        if !self.is_canonical_authority() {
            return false;
        }
        self.canonical_descriptor_path
            .parent()
            .is_some_and(|root| self.replacement.is_finished(root, &self.descriptor))
    }
}

pub fn decode_gateway_socket_hex(value: &str) -> Result<PathBuf, ControlPlaneError> {
    if value.is_empty() || value.len() > 8 * 1024 || value.len() % 2 != 0 {
        return Err(ControlPlaneError::Invalid(
            "gateway socket encoding is invalid",
        ));
    }
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let high = (pair[0] as char).to_digit(16);
        let low = (pair[1] as char).to_digit(16);
        let (Some(high), Some(low)) = (high, low) else {
            return Err(ControlPlaneError::Invalid(
                "gateway socket encoding is invalid",
            ));
        };
        decoded.push(((high << 4) | low) as u8);
    }
    let decoded = String::from_utf8(decoded)
        .map_err(|_| ControlPlaneError::Invalid("gateway socket encoding is invalid"))?;
    if decoded.chars().any(char::is_control) {
        return Err(ControlPlaneError::Invalid(
            "gateway socket encoding is invalid",
        ));
    }
    let path = PathBuf::from(decoded);
    if !path.is_absolute() {
        return Err(ControlPlaneError::Invalid(
            "gateway socket path must be absolute",
        ));
    }
    Ok(path)
}

/// A moment as the text Dure writes for an agent names it.
fn utc_minute(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map_or_else(
        || "an unknown time".to_owned(),
        |time| time.format("%Y-%m-%d %H:%M UTC").to_string(),
    )
}

fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'/' | b'-')
        })
}

fn valid_generation(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
}

fn candidate_descriptor_path(root: &Path, generation: &str) -> PathBuf {
    root.join(format!("control-plane.{generation}.candidate.json"))
}

fn descriptor_socket_path_is_valid(root: &Path, descriptor: &ServiceDescriptor) -> bool {
    backend_runtime_root::from_durable(root).is_ok_and(|runtime_root| {
        runtime_root.may_serve_at(
            descriptor.schema_version,
            &descriptor.generation,
            &descriptor.socket_path,
        )
    })
}

fn descriptor_hmux_identity(descriptor: &ServiceDescriptor) -> Option<HmuxToolchainIdentity> {
    Some(HmuxToolchainIdentity {
        executable_path: descriptor.hmux_executable_path.clone()?,
        executable_device: descriptor.hmux_executable_device.clone()?,
        executable_inode: descriptor.hmux_executable_inode.clone()?,
        executable_size: descriptor.hmux_executable_size.clone()?,
        executable_modified: descriptor.hmux_executable_modified.clone()?,
        executable_sha256: descriptor.hmux_executable_sha256.clone()?,
        runtime_executable_path: descriptor.hmux_runtime_executable_path.clone()?,
        runtime_executable_device: descriptor.hmux_runtime_executable_device.clone()?,
        runtime_executable_inode: descriptor.hmux_runtime_executable_inode.clone()?,
        runtime_executable_size: descriptor.hmux_runtime_executable_size.clone()?,
        runtime_executable_modified: descriptor.hmux_runtime_executable_modified.clone()?,
        runtime_executable_sha256: descriptor.hmux_runtime_executable_sha256.clone()?,
        discovery_root: descriptor.hmux_discovery_root.clone()?,
        discovery_device: descriptor.hmux_discovery_device.clone()?,
        discovery_inode: descriptor.hmux_discovery_inode.clone()?,
    })
}

fn control_plane_build_sequence(build_id: &str) -> Option<u64> {
    if !valid_token(build_id) {
        return None;
    }
    let value = build_id.strip_prefix("dure-control-plane/v")?;
    let (sequence, label) = value.split_once('-')?;
    if sequence.is_empty()
        || sequence.starts_with('0')
        || label.is_empty()
        || !sequence.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    sequence.parse().ok()
}

fn valid_replacement_direction(source_build_id: Option<&str>, target_build_id: &str) -> bool {
    let Some(source_sequence) = source_build_id.and_then(control_plane_build_sequence) else {
        return control_plane_build_sequence(target_build_id).is_some();
    };
    let Some(target_sequence) = control_plane_build_sequence(target_build_id) else {
        return false;
    };
    target_sequence > source_sequence
        || (target_sequence == source_sequence && source_build_id == Some(target_build_id))
}

fn decimal_identity(value: &str) -> bool {
    !value.is_empty() && value.len() <= 64 && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn modified_identity(value: &str) -> bool {
    let Some((seconds, nanos)) = value.split_once(':') else {
        return false;
    };
    !seconds.is_empty()
        && seconds.len() <= 32
        && seconds.bytes().all(|byte| byte.is_ascii_digit())
        && !nanos.is_empty()
        && nanos.len() <= 32
        && nanos.bytes().all(|byte| byte.is_ascii_digit())
}

fn sha256_identity(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn valid_executable_identity_values(
    path: &Path,
    device: &str,
    inode: &str,
    size: &str,
    modified: &str,
    sha256: &str,
) -> bool {
    path.is_absolute()
        && decimal_identity(device)
        && decimal_identity(inode)
        && decimal_identity(size)
        && modified_identity(modified)
        && sha256_identity(sha256)
}

fn valid_local_executable_identity(identity: &LocalExecutableIdentity) -> bool {
    valid_executable_identity_values(
        &identity.executable_path,
        &identity.executable_device,
        &identity.executable_inode,
        &identity.executable_size,
        &identity.executable_modified,
        &identity.executable_sha256,
    )
}

fn valid_replacement_hmux(identity: &HmuxToolchainIdentity) -> bool {
    valid_executable_identity_values(
        &identity.executable_path,
        &identity.executable_device,
        &identity.executable_inode,
        &identity.executable_size,
        &identity.executable_modified,
        &identity.executable_sha256,
    ) && valid_executable_identity_values(
        &identity.runtime_executable_path,
        &identity.runtime_executable_device,
        &identity.runtime_executable_inode,
        &identity.runtime_executable_size,
        &identity.runtime_executable_modified,
        &identity.runtime_executable_sha256,
    ) && identity.discovery_root.is_absolute()
        && decimal_identity(&identity.discovery_device)
        && decimal_identity(&identity.discovery_inode)
}

fn ensure_backend_root(
    home: &Path,
) -> Result<backend_runtime_root::BackendRuntimeRoot, ControlPlaneError> {
    backend_runtime_root::ensure(home)
}

/// Opens or creates the store file at `path`, in the backend's private folder,
/// and leaves it owner-only. The app's helper made it with the umask's mode
/// where it started an agent before this backend was installed (#4085). A link,
/// another kind of file and one of another account are refused as they are.
fn owner_store_file(path: &Path) -> Result<File, ControlPlaneError> {
    let unopened = |error: io::Error| {
        ControlPlaneError::Message(format!(
            "backend/application-state.sqlite3 can't be opened: {error}"
        ))
    };
    #[cfg(unix)]
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP) => ControlPlaneError::Invalid(
                "backend/application-state.sqlite3 is a link, not the backend's own file",
            ),
            _ => unopened(error),
        })?;
    #[cfg(windows)]
    let file = made_or_opened(OpenOptions::new().read(true).write(true), path).map_err(unopened)?;
    let entry = Entry::of(&file)?;
    if !entry.metadata().is_file() {
        return Err(ControlPlaneError::Invalid(
            "backend/application-state.sqlite3 is not a regular file",
        ));
    }
    if !entry.is_this_accounts() {
        return Err(ControlPlaneError::Invalid(
            "backend/application-state.sqlite3 belongs to another account",
        ));
    }
    if !entry.owner_only() {
        #[cfg(unix)]
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        // Nothing before this backend made one on Windows.
        #[cfg(windows)]
        return Err(ControlPlaneError::Invalid(
            "others may open backend/application-state.sqlite3",
        ));
    }
    Ok(file)
}

fn random_generation() -> Result<String, ControlPlaneError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| {
        ControlPlaneError::Message(format!("random generation failed: {error}"))
    })?;
    let mut generation = String::with_capacity("local-v1-".len() + bytes.len() * 2);
    generation.push_str("local-v1-");
    for byte in bytes {
        write!(&mut generation, "{byte:02x}")
            .map_err(|_| ControlPlaneError::Invalid("random generation formatting failed"))?;
    }
    Ok(generation)
}

fn random_opaque_reference(prefix: &str) -> Result<String, BackendDispatchError> {
    let mut bytes = [0_u8; 24];
    getrandom::fill(&mut bytes)
        .map_err(|_| BackendDispatchError::from("orchestration_entropy_unavailable"))?;
    let mut value = String::with_capacity(prefix.len() + 1 + bytes.len() * 2);
    value.push_str(prefix);
    value.push('-');
    for byte in bytes {
        write!(&mut value, "{byte:02x}")
            .map_err(|_| BackendDispatchError::from("orchestration_entropy_unavailable"))?;
    }
    Ok(value)
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HmuxToolchainIdentity {
    pub executable_path: PathBuf,
    pub executable_device: String,
    pub executable_inode: String,
    pub executable_size: String,
    pub executable_modified: String,
    pub executable_sha256: String,
    pub runtime_executable_path: PathBuf,
    pub runtime_executable_device: String,
    pub runtime_executable_inode: String,
    pub runtime_executable_size: String,
    pub runtime_executable_modified: String,
    pub runtime_executable_sha256: String,
    pub discovery_root: PathBuf,
    pub discovery_device: String,
    pub discovery_inode: String,
}

fn modified(state: &FileState) -> String {
    format!("{}:{}", state.modified_seconds, state.modified_nanoseconds)
}

struct ExecutableIdentity {
    path: PathBuf,
    device: String,
    inode: String,
    size: String,
    modified: String,
    sha256: String,
}

fn resolve_executable_identity(executable: &Path) -> Result<ExecutableIdentity, ControlPlaneError> {
    if !executable.is_absolute() {
        return Err(ControlPlaneError::Invalid(
            "executable identity paths must be absolute",
        ));
    }
    let path = dunce::canonicalize(executable)?;
    let entry = Entry::behind(&path)?;
    let metadata = entry.metadata();
    if !metadata.is_file() || !may_run(metadata) || metadata.len() == 0 {
        return Err(ControlPlaneError::Invalid(
            "executable identities must reference executable regular files",
        ));
    }
    if metadata.len() > MAX_LOCAL_EXECUTABLE_BYTES {
        return Err(ControlPlaneError::Invalid(
            "executable identities must not exceed 256 MiB",
        ));
    }
    let mut file = File::open(&path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    let state = FileState::of(&entry);
    Ok(ExecutableIdentity {
        path,
        device: state.device.to_string(),
        inode: state.inode.to_string(),
        size: state.size.to_string(),
        modified: modified(&state),
        sha256: format!("{:x}", hasher.finalize()),
    })
}

fn resolve_control_plane_executable_identity(
    executable: &Path,
) -> Result<LocalExecutableIdentity, ControlPlaneError> {
    let identity = resolve_executable_identity(executable)?;
    Ok(LocalExecutableIdentity {
        executable_path: identity.path,
        executable_device: identity.device,
        executable_inode: identity.inode,
        executable_size: identity.size,
        executable_modified: identity.modified,
        executable_sha256: identity.sha256,
    })
}

fn resolve_hmux_toolchain_identity(
    executable: &Path,
    runtime_executable: &Path,
    discovery_root: &Path,
) -> Result<HmuxToolchainIdentity, ControlPlaneError> {
    if !discovery_root.is_absolute() {
        return Err(ControlPlaneError::Invalid(
            "Hmux discovery root must be absolute",
        ));
    }
    let executable = resolve_executable_identity(executable)?;
    let runtime_executable = resolve_executable_identity(runtime_executable)?;
    let discovery_root = dunce::canonicalize(discovery_root)?;
    let discovery = Entry::behind(&discovery_root)?;
    if !discovery.metadata().is_dir() {
        return Err(ControlPlaneError::Invalid(
            "Hmux discovery root must be a directory",
        ));
    }
    let discovery = FileState::of(&discovery);
    Ok(HmuxToolchainIdentity {
        executable_path: executable.path,
        executable_device: executable.device,
        executable_inode: executable.inode,
        executable_size: executable.size,
        executable_modified: executable.modified,
        executable_sha256: executable.sha256,
        runtime_executable_path: runtime_executable.path,
        runtime_executable_device: runtime_executable.device,
        runtime_executable_inode: runtime_executable.inode,
        runtime_executable_size: runtime_executable.size,
        runtime_executable_modified: runtime_executable.modified,
        runtime_executable_sha256: runtime_executable.sha256,
        discovery_root,
        discovery_device: discovery.device.to_string(),
        discovery_inode: discovery.inode.to_string(),
    })
}

fn hmux_toolchain_metadata_matches(
    identity: &HmuxToolchainIdentity,
) -> Result<bool, ControlPlaneError> {
    let executable_path = dunce::canonicalize(&identity.executable_path)?;
    let executable = Entry::behind(&executable_path)?;
    let runtime_executable_path = dunce::canonicalize(&identity.runtime_executable_path)?;
    let runtime_executable = Entry::behind(&runtime_executable_path)?;
    let discovery_root = dunce::canonicalize(&identity.discovery_root)?;
    let discovery = Entry::behind(&discovery_root)?;
    let runs = |program: &Entry, [device, inode, size, changed]: [&String; 4]| {
        let state = FileState::of(program);
        program.metadata().is_file()
            && may_run(program.metadata())
            && state.device.to_string() == *device
            && state.inode.to_string() == *inode
            && state.size.to_string() == *size
            && modified(&state) == *changed
    };
    let folder = FileState::of(&discovery);
    Ok(executable_path == identity.executable_path
        && runs(
            &executable,
            [
                &identity.executable_device,
                &identity.executable_inode,
                &identity.executable_size,
                &identity.executable_modified,
            ],
        )
        && runtime_executable_path == identity.runtime_executable_path
        && runs(
            &runtime_executable,
            [
                &identity.runtime_executable_device,
                &identity.runtime_executable_inode,
                &identity.runtime_executable_size,
                &identity.runtime_executable_modified,
            ],
        )
        && discovery_root == identity.discovery_root
        && discovery.metadata().is_dir()
        && folder.device.to_string() == identity.discovery_device
        && folder.inode.to_string() == identity.discovery_inode)
}

fn read_descriptor(path: &Path) -> Result<Option<ServiceDescriptor>, ControlPlaneError> {
    let Some(source) = private_record::read(path)? else {
        return Ok(None);
    };
    let descriptor: ServiceDescriptor = serde_json::from_slice(&source)
        .map_err(|error| ControlPlaneError::Message(format!("invalid descriptor: {error}")))?;
    let root = path
        .parent()
        .ok_or(ControlPlaneError::Invalid("invalid descriptor path"))?;
    let descriptor_root = backend_runtime_root::from_durable(root).ok();
    let hmux_executable_identity_complete = descriptor.hmux_executable_path.is_some()
        && descriptor.hmux_executable_device.is_some()
        && descriptor.hmux_executable_inode.is_some()
        && descriptor.hmux_executable_size.is_some()
        && descriptor.hmux_executable_modified.is_some()
        && descriptor.hmux_executable_sha256.is_some();
    let hmux_runtime_identity_complete = descriptor.hmux_runtime_executable_path.is_some()
        && descriptor.hmux_runtime_executable_device.is_some()
        && descriptor.hmux_runtime_executable_inode.is_some()
        && descriptor.hmux_runtime_executable_size.is_some()
        && descriptor.hmux_runtime_executable_modified.is_some()
        && descriptor.hmux_runtime_executable_sha256.is_some();
    let hmux_runtime_identity_absent = descriptor.hmux_runtime_executable_path.is_none()
        && descriptor.hmux_runtime_executable_device.is_none()
        && descriptor.hmux_runtime_executable_inode.is_none()
        && descriptor.hmux_runtime_executable_size.is_none()
        && descriptor.hmux_runtime_executable_modified.is_none()
        && descriptor.hmux_runtime_executable_sha256.is_none();
    let hmux_discovery_identity_complete = descriptor.hmux_discovery_root.is_some()
        && descriptor.hmux_discovery_device.is_some()
        && descriptor.hmux_discovery_inode.is_some();
    let hmux_identity_complete = hmux_executable_identity_complete
        && hmux_runtime_identity_complete
        && hmux_discovery_identity_complete;
    let hmux_legacy_identity = descriptor.build_id.as_deref() != Some(control_plane_build_id())
        && hmux_executable_identity_complete
        && hmux_runtime_identity_absent
        && hmux_discovery_identity_complete;
    let hmux_identity_absent = descriptor.hmux_executable_path.is_none()
        && descriptor.hmux_executable_device.is_none()
        && descriptor.hmux_executable_inode.is_none()
        && descriptor.hmux_executable_size.is_none()
        && descriptor.hmux_executable_modified.is_none()
        && descriptor.hmux_executable_sha256.is_none()
        && hmux_runtime_identity_absent
        && descriptor.hmux_discovery_root.is_none()
        && descriptor.hmux_discovery_device.is_none()
        && descriptor.hmux_discovery_inode.is_none();
    let control_plane_identity_valid = descriptor
        .control_plane_identity
        .as_ref()
        .is_some_and(valid_local_executable_identity);
    let control_plane_identity_invalid = match descriptor.schema_version {
        1..=3 => descriptor.control_plane_identity.is_some(),
        4 | SERVICE_DESCRIPTOR_SCHEMA_VERSION => {
            !descriptor
                .build_id
                .as_deref()
                .is_some_and(|build_id| control_plane_build_sequence(build_id).is_some())
                || !control_plane_identity_valid
        }
        _ => true,
    };
    if !matches!(
        descriptor.schema_version,
        1 | 2 | 3 | 4 | SERVICE_DESCRIPTOR_SCHEMA_VERSION
    ) || descriptor.backend_id != BACKEND_ID
        || !valid_generation(&descriptor.generation)
        || descriptor
            .activation_source_generation
            .as_deref()
            .is_some_and(|source| {
                !matches!(
                    descriptor.schema_version,
                    3 | 4 | SERVICE_DESCRIPTOR_SCHEMA_VERSION
                ) || !valid_generation(source)
                    || source == descriptor.generation
            })
        || !descriptor_socket_path_is_valid(root, &descriptor)
        || descriptor_root.as_ref().is_none_or(|descriptor_root| {
            descriptor.database_path != descriptor_root.durable().join("application-state.sqlite3")
        })
        || control_plane_identity_invalid
        || (!hmux_identity_complete && !hmux_legacy_identity && !hmux_identity_absent)
        || (descriptor.build_id.as_deref() == Some(control_plane_build_id())
            && !hmux_identity_complete)
        || descriptor
            .hmux_executable_path
            .as_ref()
            .is_some_and(|path| !path.is_absolute())
        || descriptor
            .hmux_discovery_root
            .as_ref()
            .is_some_and(|path| !path.is_absolute())
        || descriptor
            .hmux_runtime_executable_path
            .as_ref()
            .is_some_and(|path| !path.is_absolute())
        || [
            descriptor.hmux_executable_device.as_deref(),
            descriptor.hmux_executable_inode.as_deref(),
            descriptor.hmux_executable_size.as_deref(),
            descriptor.hmux_executable_modified.as_deref(),
            descriptor.hmux_executable_sha256.as_deref(),
            descriptor.hmux_runtime_executable_device.as_deref(),
            descriptor.hmux_runtime_executable_inode.as_deref(),
            descriptor.hmux_runtime_executable_size.as_deref(),
            descriptor.hmux_runtime_executable_modified.as_deref(),
            descriptor.hmux_runtime_executable_sha256.as_deref(),
            descriptor.hmux_discovery_device.as_deref(),
            descriptor.hmux_discovery_inode.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(str::is_empty)
    {
        return Err(ControlPlaneError::Invalid(
            "invalid control-plane descriptor",
        ));
    }
    Ok(Some(descriptor))
}

fn read_replacement_intent(
    root: &Path,
    source_generation: &str,
) -> Result<PersistedReplacementIntent, BackendDispatchError> {
    let intent_directory = root.join("replacement-intents");
    let path = intent_directory.join(format!("{source_generation}.json"));
    let file = open_without_following(&path, OpenOptions::new().read(true))
        .map_err(|_| BackendDispatchError::from("backend_shutdown_intent_unavailable"))?;
    assert_owner_directory(root)
        .map_err(|_| BackendDispatchError::from("backend_shutdown_intent_invalid"))?;
    assert_owner_directory(&intent_directory)
        .map_err(|_| BackendDispatchError::from("backend_shutdown_intent_invalid"))?;
    let read = || {
        Entry::of(&file)
            .map_err(|_| BackendDispatchError::from("backend_shutdown_intent_unavailable"))
    };
    let entry = read()?;
    let before = FileState::of(&entry);
    if !entry.metadata().is_file()
        || !entry.owner_only()
        || before.size == 0
        || before.size > 16 * 1024
    {
        return Err("backend_shutdown_intent_invalid".into());
    }
    let mut source = Vec::with_capacity(before.size as usize);
    let mut bounded = std::io::Read::take(&file, 16 * 1024 + 1);
    std::io::Read::read_to_end(&mut bounded, &mut source)
        .map_err(|_| BackendDispatchError::from("backend_shutdown_intent_unavailable"))?;
    if source.len() as u64 != before.size || FileState::of(&read()?) != before {
        return Err("backend_shutdown_intent_changed".into());
    }
    let intent: PersistedReplacementIntent = serde_json::from_slice(&source)
        .map_err(|_| BackendDispatchError::from("backend_shutdown_intent_invalid"))?;
    if intent.schema_version != 1
        || intent.kind != REPLACEMENT_INTENT_KIND
        || intent.created_at_ms < 0
        || intent.source.generation != source_generation
        || !valid_generation(&intent.target.generation)
        || intent.target.generation == source_generation
        || control_plane_build_sequence(&intent.target.build_id).is_none()
        || !valid_local_executable_identity(&intent.target.control_plane_identity)
        || !valid_replacement_hmux(&intent.target.hmux_identity)
    {
        return Err("backend_shutdown_intent_invalid".into());
    }
    Ok(intent)
}

fn read_shutdown_replacement_intent(
    state: &ServiceState,
) -> Result<PersistedReplacementIntent, BackendDispatchError> {
    let root = state
        .canonical_descriptor_path
        .parent()
        .ok_or_else(|| BackendDispatchError::from("backend_shutdown_intent_invalid"))?;
    let intent = read_replacement_intent(root, &state.descriptor.generation)?;
    if intent.source.build_id != state.descriptor.build_id
        || intent.source.hmux_identity.as_ref() != Some(&state.hmux_identity)
    {
        return Err("backend_shutdown_intent_invalid".into());
    }
    Ok(intent)
}

fn write_descriptor(path: &Path, descriptor: &ServiceDescriptor) -> Result<(), ControlPlaneError> {
    private_record::write(path, descriptor)
}

struct BackendRequestAuthority {
    backend_id: String,
    generation: String,
}

fn validate_request(
    request: &BackendRequest,
    state: &ServiceState,
) -> Result<BackendRequestAuthority, String> {
    let descriptor = &state.descriptor;
    if request.schema_version != 1
        || request.api_version != BACKEND_PROTOCOL_API
        || request.kind != BACKEND_REQUEST_KIND
        || !valid_token(&request.request_id)
        || !valid_token(&request.operation)
    {
        return Err("backend_request_invalid".into());
    }
    if request.connection.is_some() && !requests_persistent_connection(request) {
        return Err("backend_request_invalid".into());
    }
    // Refused, not dropped: a request on any other route carrying the
    // person's mark is a defect of its client.
    let required = &request.expected.required_capabilities;
    let confirming_start = request.operation == agent_start::OPERATION
        && request.body.get("confirmedPromptDigest").is_some()
        && required.iter().any(|c| c == cloud_task::CAPABILITY)
        && required
            .iter()
            .any(|c| c == dure_app::AGENT_PERSON_INPUT_CAPABILITY_V1);
    if request.input_origin.is_some()
        && !confirming_start
        && !agent_conversation_api::takes_input_origin(
            &request.operation,
            &request.expected.required_capabilities,
        )
    {
        return Err("backend_request_invalid".into());
    }
    let expected = &request.expected;
    if expected
        .scope_id
        .as_ref()
        .is_some_and(|scope| scope != &state.scope_id)
    {
        return Err("backend_scope_mismatch".into());
    }
    if expected.backend_id != descriptor.backend_id
        || expected.generation != descriptor.generation
        || expected.protocol.minimum.major != 1
        || expected.protocol.minimum.minor != 0
        || expected.protocol.maximum.major != 1
        || expected.protocol.maximum.minor != 0
        || expected
            .required_capabilities
            .iter()
            .any(|capability| !control_plane_capabilities().contains(capability))
    {
        return Err("backend_expectation_mismatch".into());
    }
    Ok(BackendRequestAuthority {
        backend_id: descriptor.backend_id.clone(),
        generation: descriptor.generation.clone(),
    })
}

fn requests_persistent_connection(request: &BackendRequest) -> bool {
    request.connection.as_ref().is_some_and(|connection| {
        connection.mode == PERSISTENT_CONNECTION_MODE
            && request
                .expected
                .required_capabilities
                .iter()
                .any(|capability| capability == PERSISTENT_CONNECTION_CAPABILITY)
    })
}

async fn query_hmux(
    hmux_identity: &HmuxToolchainIdentity,
    session_id: &str,
    workspace_id: &str,
    stop_fence: &HmuxStopFence,
) -> Result<HmuxSessionInspection, String> {
    query_hmux_with_lifecycle(hmux_identity, session_id, workspace_id, stop_fence, false)
        .await
        .map_err(|failure| failure.code().into())
}

async fn query_hmux_for_runtime_transition(
    hmux_identity: &HmuxToolchainIdentity,
    session_id: &str,
    workspace_id: &str,
    stop_fence: &HmuxStopFence,
) -> Result<HmuxSessionInspection, HmuxSessionInspectionFailure> {
    query_hmux_with_lifecycle(hmux_identity, session_id, workspace_id, stop_fence, true).await
}

enum BoundedHmuxCommandError {
    IdentityChanged,
    Unavailable,
    OutputLimit,
    Timeout,
    Failed,
}

struct BoundedHmuxProcess {
    child: tokio::process::Child,
    group: Option<owned_process_group::OwnedProcessGroup>,
}

impl BoundedHmuxProcess {
    fn spawn(command: &mut Command) -> std::io::Result<Self> {
        let child = owned_process_group::OwnedProcessGroup::lead(command).spawn()?;
        let group = owned_process_group::OwnedProcessGroup::of(&child);
        Ok(Self { child, group })
    }

    fn end_group(&mut self) {
        let Some(group) = self.group.take() else {
            return;
        };
        // On Unix, the PID of a child that was already reaped may be reused.
        #[cfg(unix)]
        if self.child.id().is_none() {
            std::mem::forget(group);
            return;
        }
        drop(group);
    }

    async fn terminate_and_reap(&mut self) {
        self.end_group();
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
    }
}

impl Drop for BoundedHmuxProcess {
    fn drop(&mut self) {
        self.end_group();
    }
}

async fn run_bounded_hmux_command(
    hmux_identity: &HmuxToolchainIdentity,
    arguments: &[String],
    max_output_bytes: usize,
    budget: Duration,
) -> Result<Vec<u8>, BoundedHmuxCommandError> {
    #[cfg(test)]
    let _test_query_guard = HMUX_TEST_QUERY_LOCK.lock().await;
    if !hmux_toolchain_metadata_matches(hmux_identity)
        .map_err(|_| BoundedHmuxCommandError::IdentityChanged)?
    {
        return Err(BoundedHmuxCommandError::IdentityChanged);
    }
    let mut command = Command::new(&hmux_identity.executable_path);
    command
        .kill_on_drop(true)
        .env_remove("DURE_HMUX_BIN")
        .env_remove("HMUX_DISCOVERY_ROOT")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .arg("--discovery-root")
        .arg(&hmux_identity.discovery_root)
        .arg("--json")
        .args(arguments);
    let mut process = BoundedHmuxProcess::spawn(&mut command)
        .map_err(|_| BoundedHmuxCommandError::Unavailable)?;
    let mut stdout = process
        .child
        .stdout
        .take()
        .ok_or(BoundedHmuxCommandError::Unavailable)?;
    let output = match timeout(budget, async {
        let mut bytes = Vec::new();
        let mut bounded = (&mut stdout).take(max_output_bytes as u64 + 1);
        bounded
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| BoundedHmuxCommandError::Unavailable)?;
        if bytes.len() > max_output_bytes {
            return Err(BoundedHmuxCommandError::OutputLimit);
        }
        let status = process
            .child
            .wait()
            .await
            .map_err(|_| BoundedHmuxCommandError::Unavailable)?;
        Ok((status, bytes))
    })
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            process.terminate_and_reap().await;
            return Err(error);
        }
        Err(_) => {
            process.terminate_and_reap().await;
            return Err(BoundedHmuxCommandError::Timeout);
        }
    };
    process.end_group();
    if !output.0.success() {
        return Err(BoundedHmuxCommandError::Failed);
    }
    Ok(output.1)
}

async fn query_hmux_with_lifecycle(
    hmux_identity: &HmuxToolchainIdentity,
    session_id: &str,
    workspace_id: &str,
    stop_fence: &HmuxStopFence,
    allow_exited: bool,
) -> Result<HmuxSessionInspection, HmuxSessionInspectionFailure> {
    let budget = HMUX_QUERY_TIMEOUT;
    #[cfg(test)]
    let budget = workflow_tests::hmux_query::QUERY_TIMEOUT
        .try_with(|limit| *limit)
        .unwrap_or(budget);
    let arguments = [
        "session".to_string(),
        "show".to_string(),
        session_id.to_string(),
        "--workspace".to_string(),
        workspace_id.to_string(),
    ];
    let bytes = run_bounded_hmux_command(hmux_identity, &arguments, MAX_HMUX_OUTPUT_BYTES, budget)
        .await
        .map_err(|error| match error {
            BoundedHmuxCommandError::IdentityChanged => {
                HmuxSessionInspectionFailure::RuntimeIdentityChanged
            }
            BoundedHmuxCommandError::Timeout => HmuxSessionInspectionFailure::DescriptorTimeout,
            BoundedHmuxCommandError::Unavailable
            | BoundedHmuxCommandError::OutputLimit
            | BoundedHmuxCommandError::Failed => {
                HmuxSessionInspectionFailure::DescriptorUnavailable
            }
        })?;
    let expected = ExpectedHmuxSession {
        session_id,
        workspace_id,
        runner_principal: &stop_fence.runner_principal,
        runner_instance: &stop_fence.runner_instance,
        channel_epoch: &stop_fence.channel_epoch,
        host_instance_id: &stop_fence.host_instance_id,
        terminal_epoch: &stop_fence.terminal_epoch,
    };
    if allow_exited {
        parse_exact_hmux_session_for_transition(&bytes, &expected)
    } else {
        parse_exact_hmux_session(&bytes, &expected)
    }
}

async fn query_hmux_sessions(
    hmux_identity: &HmuxToolchainIdentity,
    arguments: &[String],
) -> Result<Value, String> {
    let bytes = run_bounded_hmux_command(
        hmux_identity,
        arguments,
        MAX_HMUX_SESSION_OUTPUT_BYTES,
        HMUX_QUERY_TIMEOUT,
    )
    .await
    .map_err(|error| match error {
        BoundedHmuxCommandError::IdentityChanged => "hmux_session_runtime_identity_changed",
        BoundedHmuxCommandError::Unavailable => "hmux_session_query_unavailable",
        BoundedHmuxCommandError::OutputLimit => "hmux_session_query_output_limit",
        BoundedHmuxCommandError::Timeout => "hmux_session_query_timeout",
        BoundedHmuxCommandError::Failed => "hmux_session_query_failed",
    })?;
    serde_json::from_slice(&bytes).map_err(|_| "hmux_session_payload_invalid".to_string())
}

async fn list_sessions(state: &ServiceState, body: SessionsListBody) -> Result<Value, String> {
    let unique_priorities = body
        .prioritized
        .iter()
        .map(|priority| (&priority.workspace_id, &priority.session_id))
        .collect::<std::collections::BTreeSet<_>>();
    if body.schema_version != 1
        || body.max_items != MAX_SESSION_ITEMS
        || body.probe_budget_ms > MAX_SESSION_PROBE_BUDGET_MS
        || body.prioritized.len() > body.max_items
        || (body.page.is_some() && !body.prioritized.is_empty())
        || unique_priorities.len() != body.prioritized.len()
        || body.prioritized.iter().any(|priority| {
            !valid_token(&priority.session_id) || !valid_token(&priority.workspace_id)
        })
    {
        return Err("dure_session_query_invalid".into());
    }
    let requested_priorities = body.prioritized.len();
    let mut catalog_query = json!({
        "schemaVersion": 1,
        "maxItems": body.max_items,
        "maxOutputBytes": MAX_HMUX_SESSION_CATALOG_BYTES,
        "prioritized": body.prioritized,
    });
    if let Some(page) = body.page {
        let manifest = query_hmux_sessions(&state.hmux_identity, &["capabilities".into()]).await?;
        if !manifest["capabilities"]
            .as_array()
            .is_some_and(|capabilities| {
                capabilities
                    .iter()
                    .any(|capability| capability == "bounded_session_catalog_pagination_v1")
            })
        {
            return Err("hmux_session_catalog_pagination_unsupported".into());
        }
        catalog_query["page"] =
            serde_json::to_value(page).map_err(|_| "dure_session_query_invalid".to_string())?;
    }
    let payload = query_hmux_sessions(
        &state.hmux_identity,
        &[
            "session".into(),
            "list".into(),
            "--probe-budget-ms".into(),
            body.probe_budget_ms.to_string(),
            "--catalog-query-json".into(),
            catalog_query.to_string(),
        ],
    )
    .await?;
    let catalog: HmuxSessionCatalog =
        serde_json::from_value(payload).map_err(|_| "hmux_session_payload_invalid".to_string())?;
    if !catalog.complete {
        return Err("hmux_session_census_incomplete".into());
    }
    if catalog.schema_version != 1
        || catalog.sessions.len() > MAX_SESSION_ITEMS
        || catalog.prioritized_items > requested_priorities
        || catalog.prioritized_items > catalog.sessions.len()
        || catalog.truncation.items != (catalog.truncation.omitted_count > 0)
    {
        return Err("hmux_session_payload_invalid".into());
    }
    let mut sessions = catalog.sessions;
    session_chat_runtime::attach(state, &mut sessions).await;
    macos_local_network::attach_host_launch_mode(&mut sessions).await;
    let mut response = json!({
        "schemaVersion": 1,
        "complete": true,
        "sessions": sessions,
    });
    if catalog.truncation.items {
        response["truncation"] = json!({
            "items": true,
            "omittedCount": catalog.truncation.omitted_count,
        });
    }
    Ok(response)
}

async fn show_session(state: &ServiceState, body: &SessionsShowBody) -> Result<Value, String> {
    if body.schema_version != 1
        || !valid_token(&body.session_id)
        || body
            .workspace_id
            .as_deref()
            .is_some_and(|workspace_id| !valid_token(workspace_id))
    {
        return Err("dure_session_query_invalid".into());
    }
    let mut arguments = vec!["session".into(), "show".into(), body.session_id.clone()];
    if let Some(workspace_id) = &body.workspace_id {
        arguments.extend(["--workspace".into(), workspace_id.clone()]);
    }
    let mut session = match query_hmux_sessions(&state.hmux_identity, &arguments).await {
        Err(error) if error == "hmux_session_query_failed" && body.workspace_id.is_some() => {
            // A failed show alone proves nothing. Only exact discovery can confirm
            // that the manifest is gone. An exited one still shows its record.
            use hmux_client::{LocalSessionCatalog, SessionSelector};
            let catalog = LocalSessionCatalog::new(&state.hmux_identity.discovery_root);
            let selector = SessionSelector::new(&body.session_id, body.workspace_id.clone());
            let lookup = tokio::task::spawn_blocking(move || catalog.find(&selector));
            return Err(match timeout(HMUX_QUERY_TIMEOUT, lookup).await {
                Ok(Ok(Err(e))) if e.is_session_absent() => "hmux_session_not_found".into(),
                _ => error,
            });
        }
        result => result?,
    };
    if !session.is_object()
        || session["session_id"] != body.session_id
        || body
            .workspace_id
            .as_deref()
            .is_some_and(|workspace_id| session["workspace_id"] != workspace_id)
    {
        return Err("dure_session_query_identity_mismatch".into());
    }
    session_chat_runtime::attach(state, std::slice::from_mut(&mut session)).await;
    Ok(json!({ "schemaVersion": 1, "session": session }))
}

async fn read_session(state: &ServiceState, body: SessionsReadBody) -> Result<Value, String> {
    if body.schema_version != 1
        || !valid_token(&body.session_id)
        || !valid_token(&body.workspace_id)
        || !(1..=MAX_SESSION_READ_LINES).contains(&body.lines)
    {
        return Err("dure_session_read_invalid".into());
    }
    let payload = query_hmux_sessions(
        &state.hmux_identity,
        &[
            "read".into(),
            body.session_id.clone(),
            "--workspace".into(),
            body.workspace_id.clone(),
            "--lines".into(),
            body.lines.to_string(),
        ],
    )
    .await?;
    let payload: HmuxReadPayload = serde_json::from_value(payload)
        .map_err(|_| "dure_session_read_payload_invalid".to_string())?;
    if !payload.ok
        || payload.sequence_through.parse::<u64>().is_err()
        || payload.lines.len() > body.lines
    {
        return Err("dure_session_read_payload_invalid".into());
    }
    Ok(json!({
        "schemaVersion": 1,
        "sessionId": body.session_id,
        "workspaceId": body.workspace_id,
        "sequenceThrough": payload.sequence_through,
        "lines": payload.lines,
    }))
}

async fn projects_catalog(state: &ServiceState) -> Result<project_catalog::ProjectCatalog, String> {
    read_projects_catalog(state).await.map_err(String::from)
}

/// [`projects_catalog`] for a request that has run nothing yet: a catalog
/// replaced while it was read is read once more from the same path, with
/// every ownership, size, link and identity check repeated (#2909).
async fn projects_catalog_before_effects(
    state: &ServiceState,
) -> Result<project_catalog::ProjectCatalog, String> {
    reread::once(|| read_projects_catalog(state)).await
}

async fn read_projects_catalog(
    state: &ServiceState,
) -> Result<project_catalog::ProjectCatalog, reread::ReadFailure> {
    let path = state.projects_catalog_path.clone();
    tokio::task::spawn_blocking(move || project_catalog::read_project_catalog(&path))
        .await
        .unwrap_or(Err(reread::ReadFailure::Refused(
            "backend_projects_catalog_unavailable",
        )))
}

async fn list_projects(state: &ServiceState, body: ProjectsListBody) -> Result<Value, String> {
    if body.schema_version != 1 || !(1..=MAX_PROJECT_QUERY_ITEMS).contains(&body.max_items) {
        return Err("backend_projects_request_invalid".into());
    }
    let mut projects = projects_catalog_before_effects(state).await?.projections();
    let complete = projects.len() <= body.max_items;
    projects.truncate(body.max_items);
    Ok(json!({
        "schemaVersion": 1,
        "complete": complete,
        "projects": projects,
    }))
}

async fn show_project(state: &ServiceState, body: ProjectsShowBody) -> Result<Value, String> {
    if body.schema_version != 1 || !valid_project_id(&body.project_id) {
        return Err("backend_projects_request_invalid".into());
    }
    let project = projects_catalog_before_effects(state)
        .await?
        .project(&body.project_id)
        .ok_or_else(|| "backend_project_not_found".to_string())?;
    Ok(json!({ "schemaVersion": 1, "project": project.projection() }))
}

async fn register_backend_project(
    state: &ServiceState,
    body: ProjectsRegisterBody,
) -> Result<Value, String> {
    if body.schema_version != 1 {
        return Err("backend_project_registration_invalid".into());
    }
    let _guard = state.project_catalog_lock.lock().await;
    let project = register_project(
        &state.projects_catalog_path,
        body.project_id,
        body.display_name,
        body.root,
    )
    .map_err(str::to_string)?;
    Ok(json!({ "schemaVersion": 1, "project": project }))
}

fn default_agent_execution_profile() -> AgentExecutionProfileV1 {
    AgentExecutionProfileV1::ProviderDefault
}

fn provider_launch_defaults_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    match error {
        DomainStoreErrorV1::ProviderLaunchDefaultsRevisionConflict {
            expected_revision,
            actual_revision,
        } => BackendDispatchError {
            code: "provider_launch_defaults_revision_conflict".into(),
            message: "provider launch defaults changed before the write committed".into(),
            details: Some(json!({
                "expectedRevision": expected_revision,
                "actualRevision": actual_revision,
            })),
            disposition: BackendFailureDispositionV1::RetrySame,
        },
        DomainStoreErrorV1::IdempotencyConflict { .. } => BackendDispatchError {
            code: "provider_launch_defaults_idempotency_conflict".into(),
            message: "provider launch defaults idempotency key has different input".into(),
            details: None,
            disposition: BackendFailureDispositionV1::RetrySame,
        },
        DomainStoreErrorV1::InvalidRecord { .. } => BackendDispatchError {
            code: "provider_launch_defaults_request_invalid".into(),
            message: "provider launch defaults request is invalid".into(),
            details: None,
            disposition: BackendFailureDispositionV1::RetrySame,
        },
        DomainStoreErrorV1::Storage {
            code: "corrupt_provider_launch_defaults",
            ..
        } => BackendDispatchError {
            code: "provider_launch_defaults_malformed".into(),
            message: "provider launch defaults authority is malformed".into(),
            details: None,
            disposition: BackendFailureDispositionV1::RetrySame,
        },
        _ => BackendDispatchError {
            code: "provider_launch_defaults_unavailable".into(),
            message: "provider launch defaults authority is unavailable".into(),
            details: None,
            disposition: BackendFailureDispositionV1::RetrySame,
        },
    }
}

async fn agent_spawn_preview_failure(
    state: &ServiceState,
    body: &Value,
    error: BackendDispatchError,
) -> BackendDispatchError {
    // A structured refusal already has its wire code, guidance and disposition,
    // and so has one with words of its own.
    if agent_spawn_preview::is_structured_refusal(&error) || error.is_worded() {
        return error;
    }
    let code = error.message;
    if code == provider_credential_profile::FIRST_SETUP_OPEN {
        let profile = serde_json::from_value(body["executionProfile"].clone())
            .unwrap_or(AgentExecutionProfileV1::ProviderDefault);
        return state.first_setup_refusal(&profile, false).await;
    }
    if let Some(detail) = crate::managed_structured_runtime::cloud::diagnostic(&code) {
        return BackendDispatchError::terminal(&code).with_message(detail);
    }
    // Retrying the same request cannot succeed until the selector or the
    // repository changes.
    if code == "agent_spawn_project_not_found"
        || code == workspace_git::AGENT_SPAWN_WORKTREE_BRANCH_EXISTS
        || code == agent_spawn_preview::SETUP_NEEDS_GIT_FOR_WINDOWS
    {
        return BackendDispatchError::terminal(&code);
    }
    let Some(reason) = agent_spawn_api::provider_preflight_reason(&code) else {
        return agent_spawn_preview::account_refusal(code);
    };
    // A preflight refusal follows a validated request, so its provider parses.
    match body
        .get("providerId")
        .and_then(Value::as_str)
        .and_then(|provider_id| ProviderIdV1::new(provider_id).ok())
    {
        Some(provider_id) => state.provider_preflight_failure(
            agent_spawn_api::PROVIDER_PREFLIGHT_FAILED,
            &provider_id,
            reason,
        ),
        None => BackendDispatchError::provider_preflight(
            agent_spawn_api::PROVIDER_PREFLIGHT_FAILED,
            reason,
        ),
    }
}

async fn show_agent_spawn(
    state: &ServiceState,
    body: agent_spawn_api::AgentSpawnStatusBody,
) -> Result<Value, String> {
    let observe_conversation = body.observe_conversation;
    let include_start = body.include_start;
    let observe_first_prompt = body.observe_first_prompt;
    if observe_conversation && include_start {
        return Err("agent_spawn_status_request_invalid".into());
    }
    let receipt = agent_spawn_api::status(&state.store, body).await?;
    let mut shown = json!({ "schemaVersion": 1, "receipt": receipt });
    // Only a client that asks gets the field, so older clients read the
    // status exactly as before.
    if observe_conversation && let Some(receipt) = &receipt {
        shown["conversation"] =
            json!(agent_conversation_outcome::observe_agent(state, &receipt.plan.agent_id).await);
    }
    if observe_first_prompt && let Some(receipt) = &receipt {
        agent_spawn_children::attach(state, receipt, &mut shown, true, false).await;
    }
    if include_start && let Some(receipt) = &receipt {
        agent_start::add_status(state, receipt, &mut shown).await?;
    }
    Ok(shown)
}

/// Applies a start. `cause` is what starts the Agent (#3249), and
/// `attendance` who is there to answer it.
async fn apply_agent_spawn_in(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    body: agent_spawn_apply::AgentSpawnApplyBody,
    untrusted_folder: UntrustedFolder,
    cause: AgentStartCauseV1,
    attendance: Attendance,
    checked: Option<cloud_task::Checked>,
) -> Result<Value, BackendDispatchError> {
    let operation_id = body.operation_id.clone();
    let applied = boxed_operation(|| {
        apply_agent_spawn_once(
            state,
            authority,
            body,
            untrusted_folder,
            cause,
            attendance,
            checked,
        )
    })
    .await;
    if applied.is_err() {
        folder_questions::broke_off(state, &operation_id).await;
    }
    applied
}

async fn apply_agent_spawn_once(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    body: agent_spawn_apply::AgentSpawnApplyBody,
    untrusted_folder: UntrustedFolder,
    cause: AgentStartCauseV1,
    attendance: Attendance,
    checked: Option<cloud_task::Checked>,
) -> Result<Value, BackendDispatchError> {
    // The request authority already fences this dispatch to the active service
    // generation. The persisted plan generation identifies its creator; it
    // must remain resumable by a validated successor serving the same store.
    let observed = agent_spawn_apply::authorize(&state.store, &authority.backend_id, &body).await?;
    let checked = checked.filter(|check| check.covers(&observed.plan.request));
    if matches!(
        observed.plan.request.worktree,
        AgentSpawnWorktreePolicyV1::Cloud { .. }
    ) && observed.state != dure_app::AgentSpawnJournalStateV1::Succeeded
        && let Some(prompt) = body.prompt.as_deref()
        && checked.is_none()
    {
        cloud_task::guard_apply(state, authority, &observed, prompt).await?;
    }
    let mut locked_agent_ids = vec![observed.plan.agent_id.clone()];
    if agent_spawn_apply::requires_external_context(&observed) {
        agent_spawn_preview::require_active_provider(observed.plan.request.provider_id.as_str())?;
        if let AgentSpawnWorktreePolicyV1::ExistingWorkspace { source } =
            &observed.plan.request.worktree
        {
            locked_agent_ids.push(source.source_agent_id.clone());
        }
    }
    let earlier = state
        .store
        .chats_on_resume(&observed.plan)
        .await
        .map_err(agent_spawn_support::store_error)?;
    locked_agent_ids.extend(earlier.iter().cloned());
    let _agent_guards = state.agent_operations.acquire_all(locked_agent_ids).await;
    let receipt = agent_spawn_apply::authorize(&state.store, &authority.backend_id, &body).await?;
    let already_launched = receipt.completed.iter().any(|stage| {
        matches!(
            stage.stage,
            dure_app::AgentSpawnStageV1::RuntimeLaunch
                | dure_app::AgentSpawnStageV1::StructuredLaunch
        )
    });
    if !already_launched {
        let project_accounts::StartAccountSet {
            set: project_set,
            cross_project_helper,
        } = project_accounts::effective_set_for_start(
            state,
            &receipt.plan.request.project_id,
            receipt.plan.request.parent_agent.as_ref(),
            receipt.plan.request.parent.as_ref(),
        )
        .await?;
        if project_set.needs_check() || receipt.plan.request.source_conversation().is_some() {
            let now = now_ms()
                .map_err(|_| BackendDispatchError::from("agent_spawn_clock_unavailable"))?;
            if project_set.needs_check() {
                project_accounts::check_account_start(
                    state,
                    &project_set,
                    &receipt.plan.request.provider_id,
                    &receipt.plan.request.execution_profile,
                    now,
                    cross_project_helper,
                )
                .await?;
            }
            project_accounts::check_conversation_resume(
                state,
                &receipt.plan.request.project_id,
                &receipt.plan.request.provider_id,
                &receipt.plan.request.execution_profile,
                receipt.plan.request.source_conversation(),
                now,
            )
            .await?;
        }
    }
    let start = agent_start::is_start(&receipt);
    let has_note = start && agent_start::note_exists(state, &receipt).await?;
    // The plan alone can't distinguish a child's order from "Reports to".
    if start && !has_note && untrusted_folder != UntrustedFolder::AskFromStart {
        return Err(
            BackendDispatchError::terminal("agent_spawn_request_invalid")
                .with_message("Complete this New request through agent_spawn.start."),
        );
    }
    let requires_external_context = agent_spawn_apply::requires_external_context(&receipt);
    let structured_launcher = state
        .structured_runtimes
        .resolve(&receipt.plan.request.provider_id)
        .map(|runtime| {
            agent_spawn_structured::RegisteredStructuredAgentSessionLauncher::new(
                runtime,
                Arc::clone(&state.agent_conversations),
            )
        });
    let keep_folder = |operation_id: &dure_app::OperationIdV1,
                       mut folder: asked_folders::AskedFolder| {
        folder.confirmed_prompt_digest =
            checked.as_ref().and_then(cloud_task::Checked::confirmation);
        state
            .folder_questions
            .folders
            .keep(&state.home, operation_id, folder)
    };
    let execution = if requires_external_context {
        // Only the plan is recorded, under the locked authorization: no stage
        // has been prepared, so a catalog replaced while it was read is read
        // once more. The plan's project, root, repository and source checks
        // below hold the new read to the same target. A later stage may
        // already have used the root and keeps its single read.
        let catalog = if receipt.last_sequence == 1 {
            projects_catalog_before_effects(state).await?
        } else {
            projects_catalog(state).await?
        };
        let project = agent_start::execution_project(state, &catalog, &receipt)?;
        project_catalog::validate_project_root(&project).map_err(str::to_string)?;
        agent_spawn_apply::validate_project_authority(&receipt, &project)?;
        let start_folder = match &receipt.plan.launch {
            AgentSpawnLaunchPlanV1::NativeCli { .. } => state
                .store
                .agent_spawn_start_folder(&receipt.plan.operation_id)
                .await
                .map_err(agent_spawn_support::store_error)?,
            AgentSpawnLaunchPlanV1::StructuredProtocol => None,
        };
        let launch = match &receipt.plan.launch {
            AgentSpawnLaunchPlanV1::NativeCli { runtime, .. } => {
                if !state
                    .runtime_adapters
                    .contains_runtime_kind(&runtime.runtime_kind_id)
                {
                    return Err("agent_spawn_runtime_unavailable".into());
                }
                // The features the plan resolved, as its permission mode, so
                // every retry of this apply asks Hmux for the same launch.
                let launch_features = state
                    .store
                    .agent_spawn_launch_features(&receipt.plan.operation_id)
                    .await
                    .map_err(provider_launch_defaults_error)?;
                let provider = state
                    .agent_providers
                    .session_launch_plan(agent_spawn_api::session_request(
                        &receipt.plan.request,
                        &launch_features,
                    ))
                    .map_err(|error| {
                        state.provider_preflight_failure(
                            agent_spawn_api::PROVIDER_PREFLIGHT_FAILED,
                            &receipt.plan.request.provider_id,
                            error.code.as_str(),
                        )
                    })?
                    .ok_or_else(|| "agent_spawn_provider_unavailable".to_string())?;
                let prompt_target = state
                    .agent_providers
                    .prompt_target(
                        &receipt.plan.request.provider_id,
                        receipt.plan.request.launch_conversation(),
                    )
                    .ok_or_else(|| "agent_spawn_provider_unavailable".to_string())?;
                let provider_executable = resolve_provider_executable(&provider.launch.executable)
                    .map_err(|mut error| {
                        error.code = "agent_spawn_provider_unavailable".into();
                        error.with_disposition(BackendFailureDispositionV1::RetrySame)
                    })?
                    .to_str()
                    .ok_or_else(|| "agent_spawn_provider_path_invalid".to_string())?
                    .to_string();
                agent_spawn_apply::AgentSpawnLaunchExecution::NativeCli {
                    provider_executable,
                    provider_arguments: provider.launch.arguments,
                    provider_resume_arguments: provider.resume_arguments,
                    start_folder: start_folder.clone(),
                    prompt_target,
                    first_run_prompts: provider.first_run_prompts,
                    launcher: state.credential_aware_workflow_launcher.as_ref(),
                    provider_state_preparer: state.credential_profiles.as_ref(),
                    prompt_deliverer: state.workflow_prompt_deliverer.as_ref(),
                    prompt_activity_observer: state.workflow_prompt_activity_observer.as_ref(),
                }
            }
            AgentSpawnLaunchPlanV1::StructuredProtocol => {
                let launcher = structured_launcher
                    .as_ref()
                    .ok_or_else(|| "agent_spawn_structured_runtime_unavailable".to_string())?;
                agent_spawn_apply::AgentSpawnLaunchExecution::StructuredProtocol {
                    launcher,
                    provider_state_preparer: state.credential_profiles.as_ref(),
                }
            }
        };
        Some(agent_spawn_apply::AgentSpawnExecution {
            project_root: project.root().to_path_buf(),
            project_display_name: project.projection().display_name.clone(),
            workspace_acquirer: state.workspace_acquirer.as_ref(),
            hold_untrusted_folder: match untrusted_folder {
                UntrustedFolder::Ask | UntrustedFolder::AskFromStart => state
                    .folder_questions
                    .hold(state, &receipt)
                    .await?
                    .started_in(start_folder.as_deref()),
                UntrustedFolder::Decided(hold) => hold,
                UntrustedFolder::Launch => folder_questions::FolderHold::Nowhere,
            },
            keep_folder: &keep_folder,
            start_cause: Some(cause),
            unattended: match attendance {
                Attendance::Nobody => true,
                Attendance::Recorded => {
                    start_attendance::unattended(state, &receipt.plan.request).await?
                }
            },
            launch,
        })
    } else {
        None
    };
    if requires_external_context {
        validate_agent_spawn_source_authority(state, &receipt).await?;
        // Both launch modes acquire the workspace first. Refuse a blocked
        // account before that stage, without interfering with later replays.
        if receipt.completed.is_empty() {
            let request = &receipt.plan.request;
            if request.prompt_digest.is_some()
                && matches!(
                    receipt.plan.launch,
                    AgentSpawnLaunchPlanV1::NativeCli { .. }
                )
                && state
                    .credential_profiles
                    .first_setup_open(&request.provider_id, &request.execution_profile)
                    .await
            {
                return Err(state
                    .first_setup_refusal(&request.execution_profile, false)
                    .await);
            }
            state
                .credential_profiles
                .check_launch_links(&request.provider_id, &request.execution_profile)
                .await
                .map_err(|failure| {
                    agent_spawn_preview::occupied_spawn_refusal_with_alternative(
                        &request.execution_profile,
                        failure,
                        None,
                    )
                })?;
        }
    }
    let launching = agent_spawn_preview::lookup::launching(state, &receipt).await;
    let applied = agent_spawn_apply::apply(&state.store, receipt, &body, execution).await;
    // The Agent may be registered now, under the name its start kept.
    state
        .agent_manager_changes
        .announce(&observed.plan.agent_id);
    if has_note {
        state.phone_hub.personal_progress.invalidate();
    }
    let applied = applied?;
    if !already_launched
        && applied
            .completed
            .iter()
            .any(|stage| stage.stage == dure_app::AgentSpawnStageV1::RuntimeLaunch)
    {
        for agent in earlier {
            state.held_wakes.forget(&agent);
            agent_runtime_changes::announce(state, &agent).await;
        }
    }
    if let Some(session) = agent_spawn_apply::session_holding_prompt(&applied) {
        state
            .first_prompts
            .follow(session, first_prompt::HeldFor::Start);
    }
    folder_questions::settle_held(state, &applied).await?;
    if applied.state == dure_app::AgentSpawnJournalStateV1::Succeeded {
        if let Some(launch) = launching {
            launch.succeeded(applied.updated_at_ms);
        }
        if applied.plan.request.provider_id.as_str() == "claude" {
            state.compactions.runtime_changed(&applied.plan.agent_id);
        }
        // A child started before the update can still have a held note.
        if has_note {
            agent_start::finish_note(state, &applied).await?;
        }
        state.pull_requests.run_changed();
    } else if has_note
        && applied.state == dure_app::AgentSpawnJournalStateV1::PromptDeliveryUncertain
        && let Ok(wake) = state.phone_hub.personal_route_wake().await
    {
        // Discovery may have run before launch. If hosting already stopped,
        // the next host discovers the note on startup.
        wake.notify_one();
    }
    Ok(json!({ "schemaVersion": 1, "receipt": applied }))
}

async fn validate_agent_spawn_source_authority(
    state: &ServiceState,
    receipt: &dure_app::AgentSpawnJournalReceiptV1,
) -> Result<(), String> {
    let AgentSpawnWorktreePolicyV1::ExistingWorkspace { source } = &receipt.plan.request.worktree
    else {
        return Ok(());
    };
    let agent = state
        .store
        .agent(&source.source_agent_id)
        .await
        .map_err(|_| "agent_spawn_source_authority_unavailable".to_string())?
        .ok_or_else(|| "agent_spawn_source_authority_changed".to_string())?;
    let workspace = state
        .store
        .workspace(&source.workspace_id)
        .await
        .map_err(|_| "agent_spawn_source_authority_unavailable".to_string())?
        .ok_or_else(|| "agent_spawn_source_authority_changed".to_string())?;
    let observed = agent_runtime_projection::read_locked(state, &source.source_agent_id).await?;
    let agent_runtime_projection::AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = observed
    else {
        return Err("agent_spawn_source_authority_changed".into());
    };
    let current =
        agent_spawn_api::existing_workspace_authority(&agent, &workspace, &selection, &authority)?;
    if current != **source {
        return Err("agent_spawn_source_authority_changed".into());
    }
    Ok(())
}

async fn binding_authority(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentCheckpointBindingAuthorityV1>, String> {
    store
        .agent_checkpoint_binding_authority(agent_id)
        .await
        .map_err(|_| "agent_checkpoint_binding_store_failed".to_string())
}

fn authority_stop_fence(authority: &AgentCheckpointBindingAuthorityV1) -> HmuxStopFence {
    HmuxStopFence {
        runner_principal: authority.runner_principal.clone(),
        runner_instance: authority.runner_instance.clone(),
        channel_epoch: authority.channel_epoch.clone(),
        host_instance_id: authority.host_instance_id.clone(),
        terminal_epoch: authority.terminal_epoch.clone(),
    }
}

async fn probe_runtime_binding(
    runtime_adapters: &RuntimeAdapterRegistry,
    authority: AgentCheckpointBindingAuthorityV1,
) -> Result<RuntimeSessionProbeReceiptV1, String> {
    runtime_adapters
        .probe_session(authority)
        .await
        .map_err(|error| error.code.as_str().to_owned())?
        .ok_or_else(|| "runtime_adapter_unavailable".to_string())
}

fn workflow_store_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    let code = match error {
        DomainStoreErrorV1::InvalidRecord { .. } => "workflow_request_invalid",
        DomainStoreErrorV1::NotFound { .. } => "workflow_record_not_found",
        DomainStoreErrorV1::IdentityConflict { .. } => "workflow_identity_conflict",
        DomainStoreErrorV1::IdempotencyConflict { .. } => "workflow_idempotency_conflict",
        _ => "workflow_store_failed",
    };
    BackendDispatchError {
        code: code.into(),
        message: "workflow store rejected the transition".into(),
        details: None,
        disposition: BackendFailureDispositionV1::RetrySame,
    }
}

async fn workflow_launch_request(
    state: &ServiceState,
    request: &DelegateOnceRequestV1,
    receipt: &DelegateOnceReceiptV1,
) -> Result<WorkflowSessionLaunchRequestV1, BackendDispatchError> {
    if request.target_reference != "backend-profile:local" {
        return Err(BackendDispatchError::terminal(
            "workflow_target_unavailable",
        ));
    }
    if !state
        .runtime_adapters
        .contains_runtime_kind(&request.runtime_kind_id)
    {
        return Err(BackendDispatchError::terminal(
            "workflow_runtime_unavailable",
        ));
    }
    let authority = binding_authority(&state.store, &request.coordinator.agent_id)
        .await
        .map_err(|_| BackendDispatchError::terminal("workflow_coordinator_binding_unavailable"))?
        .ok_or_else(|| {
            BackendDispatchError::terminal("workflow_coordinator_binding_unavailable")
        })?;
    if authority.binding.session_id != request.coordinator.session_id
        || authority.binding.binding_generation != request.coordinator.binding_generation
    {
        return Err(BackendDispatchError::terminal(
            "workflow_coordinator_binding_mismatch",
        ));
    }
    let probe = probe_runtime_binding(&state.runtime_adapters, authority.clone())
        .await
        .map_err(|_| BackendDispatchError::terminal("workflow_coordinator_unavailable"))?;
    if probe.runtime_kind_id != authority.binding.runtime_kind_id
        || probe.session_id != authority.binding.session_id
        || probe.workspace_id != authority.runtime_workspace_id
    {
        return Err(BackendDispatchError::terminal(
            "workflow_coordinator_binding_mismatch",
        ));
    }

    let agent = state
        .store
        .agent(&request.coordinator.agent_id)
        .await
        .map_err(|_| BackendDispatchError::terminal("workflow_coordinator_workspace_unavailable"))?
        .ok_or_else(|| {
            BackendDispatchError::terminal("workflow_coordinator_workspace_unavailable")
        })?;
    let source_create = completed_create_receipt(
        &state.hmux_identity.discovery_root,
        &authority.runtime_workspace_id,
        &authority.binding.session_id,
    )
    .map_err(|_| BackendDispatchError::terminal("workflow_coordinator_permission_unavailable"))?
    .ok_or_else(|| BackendDispatchError::terminal("workflow_coordinator_permission_unavailable"))?;
    let source_provider_id = agent
        .provider_id
        .as_str()
        .strip_prefix("provider.")
        .unwrap_or_else(|| agent.provider_id.as_str());
    let source_fence = source_create.generation_fence().ok_or_else(|| {
        BackendDispatchError::terminal("workflow_coordinator_permission_mismatch")
    })?;
    if source_create.provider_id() != source_provider_id
        || !source_fence.matches_generation(
            &authority.runner_principal,
            &authority.runner_instance,
            &authority.channel_epoch,
            &authority.host_instance_id,
            &authority.terminal_epoch,
        )
    {
        return Err(BackendDispatchError::terminal(
            "workflow_coordinator_permission_mismatch",
        ));
    }
    let permission_override = match source_create.permission_mode() {
        HmuxPermissionMode::Default => ProviderLaunchPermissionOverrideV1::RequireApprovals,
        HmuxPermissionMode::BypassApprovals => ProviderLaunchPermissionOverrideV1::BypassApprovals,
    };
    let provider_defaults = state
        .store
        .provider_launch_defaults()
        .await
        .map_err(|error| match error {
            DomainStoreErrorV1::Storage {
                code: "corrupt_provider_launch_defaults",
                ..
            } => BackendDispatchError::from("workflow_provider_defaults_malformed"),
            _ => BackendDispatchError::from("workflow_provider_defaults_unavailable"),
        })?;
    let permission_mode =
        provider_defaults.resolve_permission_mode(&request.provider_id, Some(permission_override));
    let plan = state
        .agent_providers
        .session_launch_plan(dure_app::AgentProviderSessionLaunchRequestV1 {
            provider_id: &request.provider_id,
            permission_mode: &permission_mode,
            model: None,
            effort: None,
            provider_conversation_fork: None,
            provider_conversation_ref: None,
            conversation_placeholder: hmux_client::MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
            account_moved: false,
            launch_features: provider_defaults.launch_features(&request.provider_id),
            names_default_mode: false,
        })
        .map_err(|error| {
            state
                .provider_preflight_failure(
                    "workflow_provider_preflight_failed",
                    &request.provider_id,
                    error.code.as_str(),
                )
                .with_disposition(BackendFailureDispositionV1::Terminal)
        })?
        .ok_or_else(|| BackendDispatchError::terminal("workflow_provider_unavailable"))?;
    let executable = resolve_provider_executable(&plan.launch.executable)?;
    let workspace = state
        .store
        .workspace(&agent.workspace_id)
        .await
        .map_err(|_| BackendDispatchError::terminal("workflow_coordinator_workspace_unavailable"))?
        .ok_or_else(|| {
            BackendDispatchError::terminal("workflow_coordinator_workspace_unavailable")
        })?;
    let working_directory = dunce::canonicalize(&workspace.root_path).map_err(|_| {
        BackendDispatchError::terminal("workflow_coordinator_workspace_unavailable")
    })?;
    if !working_directory.is_dir() {
        return Err(BackendDispatchError::terminal(
            "workflow_coordinator_workspace_unavailable",
        ));
    }

    let session_id = dure_app::workflow_prepared_session_id(&receipt.dispatch_id)
        .map_err(|_| BackendDispatchError::terminal("workflow_dispatch_identity_invalid"))?;
    let launch = WorkflowSessionLaunchRequestV1 {
        runtime_kind_id: request.runtime_kind_id.clone(),
        launch_idempotency_key: receipt.launch_idempotency_key.clone(),
        session_id,
        workspace_id: authority.runtime_workspace_id,
        provider_id: request.provider_id.clone(),
        provider_conversation_ref: None,
        permission_mode,
        provider_executable: executable
            .to_str()
            .ok_or_else(|| BackendDispatchError::terminal("workflow_provider_path_invalid"))?
            .into(),
        provider_arguments: plan.launch.arguments,
        provider_resume: dure_app::WorkflowSessionResumePlanV1::from_arguments(
            plan.resume_arguments,
            &dure_app::AgentExecutionProfileV1::ProviderDefault,
        ),
        initial_prompt: None,
        working_directory: working_directory
            .to_str()
            .ok_or_else(|| BackendDispatchError::terminal("workflow_workspace_path_invalid"))?
            .into(),
        prelaunch_command: None,
        first_run_prompts: plan.first_run_prompts,
        // `delegate_once` says so on the launch it makes.
        unattended: false,
    };
    launch
        .validate()
        .map_err(|_| BackendDispatchError::terminal("workflow_launch_invalid"))?;
    Ok(launch)
}

async fn delegate_once(
    state: &ServiceState,
    request: DelegateOnceRequestV1,
) -> Result<Value, BackendDispatchError> {
    let prepared = prepare_delegate_once(&request).map_err(workflow_store_error)?;
    let workflow_guard = state.workflow_lock.lock().await;

    let observed_receipt = state
        .store
        .delegate_once_receipt(&request.idempotency_key)
        .await
        .map_err(workflow_store_error)?;
    let existing_receipt = if observed_receipt.is_some() {
        let receipt = state
            .store
            .create_delegate_once(&request)
            .await
            .map_err(workflow_store_error)?;
        let receipt = ensure_delegate_once_effective_launch(state, receipt).await?;
        if !delegate_once_needs_progress(&receipt) {
            return delegation_receipt(state, receipt).await;
        }
        Some(receipt)
    } else {
        None
    };

    let needs_launch = existing_receipt
        .as_ref()
        .is_none_or(|receipt| receipt.status == WorkflowDispatchStateV1::Starting);
    // A worker may already exist before its binding commits. Its retained
    // launch is independent of later coordinator or workspace changes.
    let retained_launch = if needs_launch {
        state
            .store
            .delegate_once_launch(&request.idempotency_key)
            .await
            .map_err(workflow_store_error)?
    } else {
        None
    };
    let binding_guard = if needs_launch && retained_launch.is_none() {
        Some(
            state
                .agent_operations
                .acquire(&request.coordinator.agent_id)
                .await,
        )
    } else {
        None
    };
    let launch = if needs_launch {
        let launch_receipt = existing_receipt.as_ref().unwrap_or(&prepared.receipt);
        let launch = match retained_launch {
            Some(launch) => launch,
            None => workflow_launch_request(state, &request, launch_receipt).await?,
        };
        // Delegated workers run on ProviderDefault; enforce the coordinator's
        // effective project account set before launching.
        let coordinator_set =
            project_accounts::effective_set_for_agent(state, &request.coordinator.agent_id).await?;
        if coordinator_set.needs_check() {
            let now =
                now_ms().map_err(|_| BackendDispatchError::from("workflow_clock_unavailable"))?;
            project_accounts::check_account_start(
                state,
                &coordinator_set,
                &launch.provider_id,
                &AgentExecutionProfileV1::ProviderDefault,
                now,
                false,
            )
            .await?;
        }
        let provider_state_environment =
            provider_credential_profile::native_provider_state_environment(
                &launch.provider_id,
                None,
            )
            .map_err(|_| BackendDispatchError::terminal("workflow_provider_state_unavailable"))?;
        Some((launch, provider_state_environment))
    } else {
        None
    };
    let receipt = match existing_receipt {
        Some(receipt) => receipt,
        None => state
            .store
            .create_delegate_once(&request)
            .await
            .map_err(workflow_store_error)?,
    };
    let mut permission_mode = None;
    let active = if receipt.status == WorkflowDispatchStateV1::Starting {
        let (launch, provider_state_environment) = launch
            .ok_or_else(|| BackendDispatchError::terminal("workflow_launch_state_inconsistent"))?;
        let mut launch = state
            .store
            .prepare_delegate_once_launch(&request, &launch)
            .await
            .map_err(workflow_store_error)?;
        // An agent coordinates it, and the prepared launch doesn't keep this.
        launch.unattended = true;
        permission_mode = Some(launch.permission_mode.clone());
        drop(binding_guard);
        // The worker runs on the person's own login, also when the coordinator
        // doesn't. Where the trust can't be carried, the provider asks.
        let _ = state
            .credential_profiles
            .carry_account_trust(
                &launch.provider_id,
                &AgentExecutionProfileV1::ProviderDefault,
                Path::new(&launch.working_directory),
            )
            .await;
        if let Some(folder) =
            folder_questions::delegated::waits_for(state, &receipt, &launch).await?
        {
            return Ok(json!({
                "schemaVersion": 1, "receipt": receipt, "waitingForFolderTrust": folder,
            }));
        }
        let launched = match workflow_launch::launch_independent(
            state,
            launch.clone(),
            provider_state_environment,
        )
        .await
        {
            Ok(session) => session,
            Err(failure)
                if failure.disposition == WorkflowSessionLaunchFailureDispositionV1::Rejected =>
            {
                let failed = state
                    .store
                    .fail_delegate_once_start(&DelegateOnceStartFailureRequestV1 {
                        schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
                        task_id: receipt.task_id,
                        dispatch_id: receipt.dispatch_id,
                        generation: receipt.generation,
                        launch_idempotency_key: receipt.launch_idempotency_key,
                        error_code: failure.code,
                        failed_at_ms: now_ms()
                            .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?
                            .max(receipt.created_at_ms),
                    })
                    .await
                    .map_err(workflow_store_error)?;
                folder_questions::delegated::settled(state, &failed.dispatch_id).await?;
                return Ok(json!({ "schemaVersion": 1, "receipt": failed }));
            }
            Err(failure) => {
                return Err(BackendDispatchError {
                    code: failure.code,
                    message: "workflow Session launch did not produce a definitive receipt".into(),
                    details: Some(json!({ "receipt": receipt })),
                    disposition: BackendFailureDispositionV1::RetrySame,
                });
            }
        };
        if launched.validate_for_request(&launch).is_err() {
            return Err(BackendDispatchError {
                code: "workflow_launch_identity_mismatch".into(),
                message: "workflow Session launch returned a different identity".into(),
                details: Some(json!({ "receipt": receipt })),
                disposition: BackendFailureDispositionV1::RetrySame,
            });
        }
        let effective_launch_idempotency_key = launched.launch_idempotency_key;
        let launched_session = launched.session;
        state
            .store
            .bind_delegate_once_session(&DelegateOnceSessionBindingRequestV1 {
                schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
                task_id: receipt.task_id,
                dispatch_id: receipt.dispatch_id,
                generation: receipt.generation,
                launch_idempotency_key: receipt.launch_idempotency_key,
                effective_launch_idempotency_key,
                session: launched_session,
                bound_at_ms: now_ms()
                    .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?
                    .max(receipt.created_at_ms),
            })
            .await
            .map_err(workflow_store_error)?
    } else {
        receipt
    };

    drop(workflow_guard);
    let delivered = deliver_delegate_once_prompt(state, &request, active).await?;
    // Only now: until the worker has its task, the next backend goes on by this.
    // What stays behind is forgotten when an app next lists the questions.
    let _ = folder_questions::delegated::settled(state, &delivered.dispatch_id).await;
    let observed =
        observe_delegate_once_prompt_activity(state, delivered, &request.runtime_kind_id).await?;
    let mut answer = json!({ "schemaVersion": 1, "receipt": observed });
    if let Some(mode) = permission_mode {
        answer["permissionMode"] = json!(mode);
    }
    Ok(answer)
}

async fn ensure_delegate_once_effective_launch(
    state: &ServiceState,
    receipt: DelegateOnceReceiptV1,
) -> Result<DelegateOnceReceiptV1, BackendDispatchError> {
    if receipt.effective_launch_idempotency_key.is_some()
        || !matches!(
            receipt.status,
            WorkflowDispatchStateV1::Active | WorkflowDispatchStateV1::Completed
        )
    {
        return Ok(receipt);
    }
    let session = receipt
        .session
        .as_ref()
        .ok_or_else(|| BackendDispatchError::from("workflow_launch_identity_mismatch"))?
        .clone();
    let effective_launch_idempotency_key = exact_managed_create_key(state, &session)?;
    state
        .store
        .repair_workflow_effective_launch(&WorkflowEffectiveLaunchRepairRequestV1 {
            schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
            task_id: receipt.task_id,
            dispatch_id: receipt.dispatch_id,
            generation: receipt.generation,
            session,
            effective_launch_idempotency_key,
            repaired_at_ms: now_ms()
                .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?
                .max(receipt.updated_at_ms),
        })
        .await
        .map_err(workflow_store_error)?;
    state
        .store
        .delegate_once_receipt(&receipt.idempotency_key)
        .await
        .map_err(workflow_store_error)?
        .ok_or_else(|| BackendDispatchError::from("workflow_receipt_unavailable"))
}

fn delegate_once_needs_progress(receipt: &DelegateOnceReceiptV1) -> bool {
    receipt.status == WorkflowDispatchStateV1::Starting
        || (receipt.status == WorkflowDispatchStateV1::Active
            && receipt.prompt_delivery.as_ref().is_some_and(|prompt| {
                prompt.state == WorkflowPromptDeliveryStateV1::Pending
                    || (prompt.state == WorkflowPromptDeliveryStateV1::WrittenToPty
                        && prompt
                            .evidence
                            .as_ref()
                            .is_some_and(|evidence| evidence.activity().is_none()))
            }))
}

async fn deliver_delegate_once_prompt(
    state: &ServiceState,
    request: &DelegateOnceRequestV1,
    receipt: DelegateOnceReceiptV1,
) -> Result<DelegateOnceReceiptV1, BackendDispatchError> {
    if receipt.status != WorkflowDispatchStateV1::Active {
        return Ok(receipt);
    }
    let prompt = receipt
        .prompt_delivery
        .as_ref()
        .ok_or_else(|| BackendDispatchError::from("workflow_prompt_receipt_missing"))?;
    if prompt.state != WorkflowPromptDeliveryStateV1::Pending {
        return Ok(receipt);
    }
    let session = receipt
        .session
        .clone()
        .ok_or_else(|| BackendDispatchError::from("workflow_prompt_session_missing"))?;
    let handoff = prepare_delegate_once_handoff(request, &receipt).map_err(workflow_store_error)?;
    let delivery = WorkflowPromptDeliveryRequestV1 {
        runtime_kind_id: request.runtime_kind_id.clone(),
        delivery_idempotency_key: prompt.idempotency_key.clone(),
        session: session.clone(),
        intent: WorkflowPromptDeliveryIntentV1::FreshAgent,
        handoff,
        start_wait: None,
    };
    let claimed_at_ms = now_ms()
        .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?
        .max(receipt.updated_at_ms);
    let claim = state
        .store
        .claim_delegate_once_prompt(&DelegateOncePromptClaimRequestV1 {
            schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
            task_id: receipt.task_id.clone(),
            dispatch_id: receipt.dispatch_id.clone(),
            generation: receipt.generation,
            delivery_idempotency_key: prompt.idempotency_key.clone(),
            session: session.clone(),
            claimed_at_ms,
        })
        .await
        .map_err(workflow_store_error)?;
    if !claim.claimed {
        return Ok(claim.receipt);
    }
    let claimed = claim.receipt;
    if claimed.prompt_delivery.as_ref().map(|value| value.state)
        != Some(WorkflowPromptDeliveryStateV1::Uncertain)
    {
        return Ok(claimed);
    }

    let outcome = match state.workflow_prompt_deliverer.deliver(delivery).await {
        Ok(evidence) => WorkflowPromptDeliveryOutcomeV1::WrittenToPty(evidence),
        Err(failure) if !failure.may_have_written => WorkflowPromptDeliveryOutcomeV1::Failed {
            error_code: failure.code,
        },
        // Never sent again: the Host may have written it, or holds it and
        // types it once the agent can take it.
        Err(failure) => {
            let message = if failure.code == crate::workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START
            {
                state.first_prompts.follow(
                    session,
                    first_prompt::HeldFor::Delegation(Box::new(claimed.clone())),
                );
                "the agent was not ready to take its prompt; the Host holds it and types it once \
                 the agent can take it, so it must not be sent again"
            } else {
                "workflow prompt delivery crossed an uncertain Hmux input boundary"
            };
            return Err(BackendDispatchError {
                code: failure.code,
                message: message.into(),
                details: Some(json!({ "receipt": claimed })),
                disposition: BackendFailureDispositionV1::RetrySame,
            });
        }
    };
    record_delegate_prompt(state, claimed, session, outcome).await
}

async fn record_delegate_prompt(
    state: &ServiceState,
    claimed: DelegateOnceReceiptV1,
    session: WorkflowSessionGenerationV1,
    outcome: WorkflowPromptDeliveryOutcomeV1,
) -> Result<DelegateOnceReceiptV1, BackendDispatchError> {
    let prompt = claimed
        .prompt_delivery
        .as_ref()
        .ok_or("workflow_prompt_receipt_missing")?;
    let recorded_at_ms = now_ms()
        .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?
        .max(claimed.updated_at_ms);
    state
        .store
        .record_delegate_once_prompt_outcome(&DelegateOncePromptOutcomeRequestV1 {
            schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
            task_id: claimed.task_id,
            dispatch_id: claimed.dispatch_id,
            generation: claimed.generation,
            delivery_idempotency_key: prompt.idempotency_key.clone(),
            session,
            outcome,
            recorded_at_ms,
        })
        .await
        .map_err(workflow_store_error)
}

async fn observe_delegate_once_prompt_activity(
    state: &ServiceState,
    receipt: DelegateOnceReceiptV1,
    runtime_kind_id: &RuntimeKindIdV1,
) -> Result<DelegateOnceReceiptV1, BackendDispatchError> {
    if receipt.status != WorkflowDispatchStateV1::Active {
        return Ok(receipt);
    }
    let prompt = receipt
        .prompt_delivery
        .as_ref()
        .ok_or_else(|| BackendDispatchError::from("workflow_prompt_receipt_missing"))?;
    if prompt.state != WorkflowPromptDeliveryStateV1::WrittenToPty {
        return Ok(receipt);
    }
    let evidence = prompt
        .evidence
        .as_ref()
        .ok_or_else(|| BackendDispatchError::from("workflow_prompt_evidence_missing"))?;
    if evidence.activity().is_some() {
        return Ok(receipt);
    }
    let session = receipt
        .session
        .clone()
        .ok_or_else(|| BackendDispatchError::from("workflow_prompt_session_missing"))?;
    let observation = WorkflowPromptActivityObservationRequestV1 {
        runtime_kind_id: runtime_kind_id.clone(),
        session: session.clone(),
        input_baseline_output_sequence: evidence.input_baseline_output_sequence().into(),
    };
    let activity = match state
        .workflow_prompt_activity_observer
        .observe(observation)
        .await
    {
        Ok(activity) => activity,
        Err(failure) => WorkflowPromptActivityReceiptV1 {
            state: WorkflowPromptActivityStateV1::Failed,
            observed_output_seq: failure.observed_output_seq,
            error_code: Some(failure.code),
        },
    };
    let observed_at_ms = now_ms()
        .map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?
        .max(receipt.updated_at_ms);
    state
        .store
        .record_delegate_once_prompt_activity(&DelegateOncePromptActivityRequestV1 {
            schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
            task_id: receipt.task_id,
            dispatch_id: receipt.dispatch_id,
            generation: receipt.generation,
            delivery_idempotency_key: prompt.idempotency_key.clone(),
            session,
            activity,
            observed_at_ms,
        })
        .await
        .map_err(workflow_store_error)
}

async fn complete_delegate_once(
    state: &ServiceState,
    body: DelegateOnceCompleteBody,
) -> Result<Value, BackendDispatchError> {
    let completed_at_ms =
        now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
    DelegateOnceCompletionRequestV1 {
        schema_version: body.schema_version,
        task_id: body.task_id.clone(),
        dispatch_id: body.dispatch_id.clone(),
        generation: body.generation,
        session: body.session.clone(),
        result: body.result.clone(),
        completed_at_ms,
    }
    .validate()
    .map_err(workflow_store_error)?;
    let context = state
        .store
        .orchestration_dispatch_context_for_exact_session(
            &body.task_id,
            &body.dispatch_id,
            body.generation,
            &body.session,
        )
        .await
        .map_err(orchestration_store_error)?;
    let result_markdown = body
        .result
        .unwrap_or_else(|| "The task is complete.".into());
    let current = state
        .store
        .delegate_once_receipt_for_dispatch(&body.task_id, &body.dispatch_id, body.generation)
        .await
        .map_err(workflow_store_error)?;
    if current.status == WorkflowDispatchStateV1::Completed {
        if current.result.as_deref() != Some(result_markdown.as_str()) {
            return Err(BackendDispatchError::terminal(
                "orchestration_idempotency_conflict",
            ));
        }
        let current = ensure_delegate_once_effective_launch(state, current).await?;
        return Ok(json!({ "schemaVersion": 1, "receipt": current }));
    }
    let identity = format!("{}:{}", body.dispatch_id, body.generation);
    let message_id = InteractionId::new(format!(
        "completion-{:x}",
        Sha256::digest(identity.as_bytes())
    ))
    .map_err(|_| BackendDispatchError::from("workflow_completion_identity_invalid"))?;
    state
        .store
        .interaction_service()
        .complete(CompleteDispatchRequest {
            schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
            idempotency_key: format!("legacy-complete-{:x}", Sha256::digest(identity.as_bytes())),
            message_id,
            target: context.target.clone(),
            expected_dispatch_revision: context.dispatch_revision,
            completed_by: context.participant,
            endpoint_fence: context.endpoint_fence,
            audience: Audience {
                grants: vec![context.coordinator_grant],
            },
            completion_capability: context.completion_capability,
            title: "Task complete".into(),
            result_markdown,
            completed_at_ms,
        })
        .await
        .map_err(orchestration_service_error)?;
    let receipt = state
        .store
        .delegate_once_receipt_for_dispatch(&body.task_id, &body.dispatch_id, body.generation)
        .await
        .map_err(workflow_store_error)?;
    let receipt = ensure_delegate_once_effective_launch(state, receipt).await?;
    Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
}

async fn show_delegate_once(
    state: &ServiceState,
    body: DelegateOnceShowBody,
) -> Result<Value, BackendDispatchError> {
    if body.schema_version != DELEGATE_ONCE_SCHEMA_VERSION_V1 || body.generation < 1 {
        return Err("workflow_request_invalid".into());
    }
    let receipt = state
        .store
        .delegate_once_receipt_for_dispatch(&body.task_id, &body.dispatch_id, body.generation)
        .await
        .map_err(workflow_store_error)?;
    let receipt = ensure_delegate_once_effective_launch(state, receipt).await?;
    delegation_receipt(state, receipt).await
}

/// A bound worker already started. Only a confirmed loss can settle its
/// uncertain delivery without inventing the PTY receipt required for a write.
async fn delegation_receipt(
    state: &ServiceState,
    mut receipt: DelegateOnceReceiptV1,
) -> Result<Value, BackendDispatchError> {
    use first_prompt::FirstPrompt;
    let mut result = json!({"schemaVersion":1});
    if let (Some(prompt), Some(session)) = (&receipt.prompt_delivery, &receipt.session) {
        let uncertain = prompt.state == WorkflowPromptDeliveryStateV1::Uncertain;
        let stored =
            serde_json::from_value(json!({"state":"let_go","reason":prompt.error_code})).ok();
        let mut answer = FirstPrompt::of(stored.as_ref());
        if uncertain || matches!(answer, FirstPrompt::LetGo(_)) {
            let epoch = &session.terminal_epoch;
            let host = agent_inbox::prompt_host(state, session).await;
            if uncertain {
                answer = state.first_prompts.standing(epoch, host.as_ref().ok());
            }
            let (current, _) = child_result_delivery::after_loss(host.as_ref().ok(), false, answer);
            result["settlement"] = json!({"state":current});
        }
        if let Some(value) = answer.wire() {
            if uncertain
                && receipt.status == WorkflowDispatchStateV1::Active
                && let Some(reason) = value["reason"].as_str()
                && let Ok(updated) = record_delegate_prompt(
                    state,
                    receipt.clone(),
                    session.clone(),
                    WorkflowPromptDeliveryOutcomeV1::Failed {
                        error_code: reason.into(),
                    },
                )
                .await
            {
                receipt = updated;
            }
            result["firstPrompt"] = value;
        }
    }
    result["receipt"] = json!(receipt);
    Ok(result)
}

async fn create_existing_session_run(
    state: &ServiceState,
    body: RunCreateBody,
) -> Result<agent_orchestration::contract::CreateRunReceipt, BackendDispatchError> {
    if body.schema_version != agent_orchestration::domain::INTERACTION_SCHEMA_VERSION
        || body.target_reference.as_str() != CURRENT_SESSION_TARGET_REFERENCE
    {
        return Err("orchestration_request_invalid".into());
    }
    let session = neutral_worker_session(&body.session)?;
    verify_exact_orchestration_session(state, &body.session).await?;
    wait_for_pending_native_transition_publish(
        state,
        &body.session,
        PENDING_TRANSITION_BINDING_WAIT,
    )
    .await;
    let run_authority = match state
        .store
        .orchestration_run_authority_for_exact_session(&body.session)
        .await
    {
        Ok(run_authority) => run_authority,
        Err(error) => return Err(run_authority_error(state, &body.session, error).await),
    };
    if run_authority.runtime_ref != body.runtime_ref {
        return Err("orchestration_generation_conflict".into());
    }

    let request = CreateRunRequest {
        schema_version: body.schema_version,
        authority: run_authority.authority,
        workflow_kind_ref: body.workflow_kind_ref,
        task: body.task,
        session,
        integration_receipt: body.integration_receipt,
        runtime_ref: body.runtime_ref,
        target_reference: body.target_reference,
        idempotency_key: body.idempotency_key,
        created_at_ms: body.created_at_ms,
    };
    let target = create_run_target(&request).map_err(orchestration_service_error)?;
    let context = orchestration_context_proposal(
        &target,
        worker_session_identity(&request.session).map_err(orchestration_service_error)?,
        &request.integration_receipt,
    )?;
    state
        .store
        .interaction_service()
        .create_run(request, context)
        .await
        .map_err(orchestration_service_error)
}

/// Refusal for a Session whose Agent runs on a Chat runtime, which has no
/// orchestration inbox.
const ORCHESTRATION_INTERACTION_PROFILE_UNSUPPORTED: &str =
    "orchestration_interaction_profile_unsupported";

/// Hmux observed this Session generation as live, but no Agent binds it as
/// its current Session. When a Chat runtime runs there, its provider reached
/// the orchestration tools through that runtime's Session: orchestration
/// enrolls only a native CLI Session, so the refusal is terminal and names the
/// Chat runtime. Otherwise a restart or account switch has not published its
/// binding yet, or the provider was started outside a Dure Agent. Resending
/// the same enrollment cannot succeed until that binding changes.
async fn run_authority_error(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    error: DomainStoreErrorV1,
) -> BackendDispatchError {
    if !matches!(error, DomainStoreErrorV1::IdentityConflict { .. }) {
        return orchestration_store_error(error);
    }
    if state
        .structured_runtimes
        .hosted_binding(&state.store, session)
        .await
        .is_some()
    {
        return BackendDispatchError {
            code: ORCHESTRATION_INTERACTION_PROFILE_UNSUPPORTED.into(),
            message: "orchestration reaches an agent that runs a native CLI; this agent runs on its Chat runtime".into(),
            details: Some(json!({ "reasonCode": "structured_protocol" })),
            disposition: BackendFailureDispositionV1::Terminal,
        };
    }
    BackendDispatchError {
        code: "orchestration_generation_conflict".into(),
        message: "No Agent binds this live Session generation as its current Session. Resolve the Agent's current Session, or finish a restart whose binding is not published, before retrying.".into(),
        details: Some(json!({ "reasonCode": "session_agent_binding_missing" })),
        disposition: BackendFailureDispositionV1::StaleGeneration,
    }
}

fn rehost_generation_matches_session(
    generation: &hmux_client::ManagedRehostGeneration,
    session: &WorkflowSessionGenerationV1,
) -> bool {
    generation.session_id() == session.session_id
        && generation.workspace_id() == session.workspace_id
        && generation.runner_principal() == session.runner_principal
        && generation.runner_instance() == session.runner_instance
        && generation.channel_epoch() == session.channel_epoch
        && generation.host_instance_id() == session.host_instance_id
        && generation.terminal_epoch() == session.terminal_epoch
}

fn exact_managed_create_key(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
) -> Result<String, BackendDispatchError> {
    let receipt = completed_create_receipt(
        &state.hmux_identity.discovery_root,
        &session.workspace_id,
        &session.session_id,
    )
    .map_err(|_| BackendDispatchError::from("orchestration_generation_conflict"))?
    .ok_or_else(|| BackendDispatchError::from("orchestration_generation_conflict"))?;
    let fence = receipt
        .generation_fence()
        .ok_or_else(|| BackendDispatchError::from("orchestration_generation_conflict"))?;
    if receipt.provider_id() != session.provider_id.as_str()
        || !fence.matches_generation(
            &session.runner_principal,
            &session.runner_instance,
            &session.channel_epoch,
            &session.host_instance_id,
            &session.terminal_epoch,
        )
    {
        return Err(BackendDispatchError::from(
            "orchestration_generation_conflict",
        ));
    }
    Ok(receipt.idempotency_key().to_owned())
}

async fn exact_hmux_rehost_operation_id(
    state: &ServiceState,
    source: &WorkflowSessionGenerationV1,
    target: &WorkflowSessionGenerationV1,
    expected_permission_mode: Option<&ProviderPermissionModeV1>,
) -> Result<String, ExactHmuxRehostError> {
    let resolution_value = query_hmux_sessions(
        &state.hmux_identity,
        &[
            "managed-rehost-resolve".into(),
            "--session".into(),
            source.session_id.clone(),
            "--workspace".into(),
            source.workspace_id.clone(),
        ],
    )
    .await
    .map_err(|_| ExactHmuxRehostError::Unavailable)?;
    match resolution_value.get("state").and_then(Value::as_str) {
        Some("retry_required") => return Err(ExactHmuxRehostError::Unavailable),
        Some("not_found") => return Err(ExactHmuxRehostError::Conflict),
        _ => {}
    }
    let resolution: ManagedRehostResolution =
        serde_json::from_value(resolution_value).map_err(|_| ExactHmuxRehostError::Conflict)?;
    resolution
        .validate()
        .map_err(|_| ExactHmuxRehostError::Conflict)?;
    if resolution.provider_id() != source.provider_id.as_str()
        || source.provider_id != target.provider_id
        || !rehost_generation_matches_session(resolution.source_generation(), source)
        || !rehost_generation_matches_session(resolution.current_generation(), target)
        || expected_permission_mode.is_some_and(|expected| {
            provider_permission::from_hmux(resolution.permission_mode()) != *expected
        })
    {
        return Err(ExactHmuxRehostError::Conflict);
    }
    resolution
        .operation_ids()
        .last()
        .cloned()
        .ok_or(ExactHmuxRehostError::Conflict)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExactHmuxRehostError {
    Unavailable,
    Conflict,
}

async fn reconcile_orchestration_dispatch_session(
    state: &ServiceState,
    body: OrchestrationDispatchSessionReconcileBody,
) -> Result<Value, BackendDispatchError> {
    if body.schema_version != agent_orchestration::domain::INTERACTION_SCHEMA_VERSION
        || body.expected.generation < 1
        || body.reconciled_at_ms < 0
    {
        return Err("orchestration_request_invalid".into());
    }
    body.target.validate().map_err(orchestration_store_error)?;
    let hmux_runtime_kind_id = RuntimeKindIdV1::new(HMUX_RUNTIME_KIND_ID)
        .map_err(|_| BackendDispatchError::from("orchestration_generation_conflict"))?;
    let reporting_agent_id = state
        .store
        .orchestration_reporting_agent_for_exact_dispatch(&body.expected)
        .await
        .map_err(orchestration_store_error)?;
    let _transition_guard = match reporting_agent_id.as_ref() {
        Some(agent_id) => Some(state.agent_operations.acquire(agent_id).await),
        None => None,
    };
    verify_exact_orchestration_session(state, &body.target).await?;
    let source = state
        .store
        .orchestration_session_for_dispatch_target(
            &body.expected.task_id,
            &body.expected.dispatch_id,
            body.expected.generation,
        )
        .await
        .map_err(orchestration_store_error)?;
    if source == body.target {
        let managed_create_key_state = state
            .store
            .exact_orchestration_dispatch_managed_create_key_state(
                &body.expected,
                &source,
                &hmux_runtime_kind_id,
            )
            .await
            .map_err(orchestration_store_error)?;
        if managed_create_key_state == OrchestrationManagedCreateKeyStateV1::Missing {
            let effective_launch_idempotency_key = exact_managed_create_key(state, &body.target)?;
            state
                .store
                .repair_orchestration_workflow_effective_launch(
                    &WorkflowEffectiveLaunchRepairRequestV1 {
                        schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
                        task_id: body.expected.task_id.clone(),
                        dispatch_id: body.expected.dispatch_id.clone(),
                        generation: body.expected.generation,
                        session: body.target.clone(),
                        effective_launch_idempotency_key,
                        repaired_at_ms: body.reconciled_at_ms,
                    },
                    &hmux_runtime_kind_id,
                )
                .await
                .map_err(orchestration_store_error)?;
        }
        return Ok(json!({
            "schemaVersion": 1,
            "outcome": "current",
            "source": source,
            "target": body.target,
            "taskId": body.expected.task_id,
            "dispatchId": body.expected.dispatch_id,
            "generation": body.expected.generation,
        }));
    }
    if let Some(agent_id) = reporting_agent_id.as_ref() {
        if let Some(receipt) = state
            .store
            .reconcile_orchestration_dispatch_runtime_transition(
                agent_id,
                &body.expected,
                &source,
                &body.target,
                body.reconciled_at_ms,
            )
            .await
            .map_err(orchestration_store_error)?
        {
            return serde_json::to_value(receipt)
                .map_err(|_| BackendDispatchError::from("orchestration_receipt_invalid"));
        }
    }
    let target_launch_idempotency_key = if state
        .store
        .orchestration_dispatch_uses_managed_create_key(&source)
        .await
        .map_err(orchestration_store_error)?
    {
        Some(exact_managed_create_key(state, &body.target)?)
    } else {
        None
    };
    let operation_id = exact_hmux_rehost_operation_id(state, &source, &body.target, None)
        .await
        .map_err(|_| BackendDispatchError::from("orchestration_generation_conflict"))?;
    let request = OrchestrationDispatchSessionRebindRequestV1 {
        schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
        operation_id,
        source,
        target: body.target,
        rebound_at_ms: body.reconciled_at_ms,
    };
    serde_json::to_value(
        state
            .store
            .reconcile_orchestration_dispatch_session(
                reporting_agent_id.as_ref(),
                &hmux_runtime_kind_id,
                &request,
                &body.expected,
                target_launch_idempotency_key.as_deref(),
            )
            .await
            .map_err(orchestration_store_error)?,
    )
    .map_err(|_| BackendDispatchError::from("orchestration_receipt_invalid"))
}

async fn exact_orchestration_context(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
) -> Result<DispatchContextReceipt, BackendDispatchError> {
    verify_exact_orchestration_session(state, session).await?;
    stored_orchestration_context(state, session).await
}

async fn stored_orchestration_context(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
) -> Result<DispatchContextReceipt, BackendDispatchError> {
    let target = dispatch_context_target(state, session).await?;
    let task_id = TaskIdV1::new(target.task_id.as_str())
        .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))?;
    let dispatch_id = DispatchIdV1::new(target.dispatch_id.as_str())
        .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))?;
    let generation = i64::try_from(target.generation.get())
        .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))?;
    state
        .store
        .orchestration_dispatch_context_for_exact_session(
            &task_id,
            &dispatch_id,
            generation,
            session,
        )
        .await
        .map_err(exact_context_error)
}

fn worker_audience_grant(
    context: &DispatchContextReceipt,
) -> Result<AudienceGrant, BackendDispatchError> {
    let evidence = format!(
        "{}:{}:{}",
        context.target.dispatch_id, context.endpoint_fence.endpoint_ref, context.participant
    );
    Ok(AudienceGrant {
        membership_ref: MembershipRef::new(format!(
            "membership-worker-{:x}",
            Sha256::digest(evidence.as_bytes())
        ))
        .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))?,
        participant: context.participant.clone(),
        roles: vec![
            RoleRef::new("role.worker")
                .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))?,
        ],
        capabilities: vec![context.delivery_capability.clone()],
        delivery_capability: context.delivery_capability.clone(),
    })
}

async fn open_exact_session_message(
    state: &ServiceState,
    body: ExactSessionMessageOpenBody,
) -> Result<agent_orchestration::contract::OpenInteractionReceipt, BackendDispatchError> {
    let opened = open_session_message(state, body, None).await?;
    opened.wake?;
    Ok(opened.receipt)
}

// The Message commits before the separate wake. A sender that needs only
// inbox acceptance must not treat a failed wake as permission to resend.
struct OpenedSessionMessage {
    receipt: agent_orchestration::contract::OpenInteractionReceipt,
    wake: Result<(), BackendDispatchError>,
}

/// Opens a Message in a managed Session's inbox. Its sender is the one this
/// backend `recorded` itself, an agent on another backend as a link read it
/// (#1799), else the body's claim, resolved here: a request never names a
/// recorded sender.
async fn open_session_message(
    state: &ServiceState,
    body: ExactSessionMessageOpenBody,
    recorded: Option<InteractionSender>,
) -> Result<OpenedSessionMessage, BackendDispatchError> {
    if body.schema_version != agent_orchestration::domain::INTERACTION_SCHEMA_VERSION {
        return Err(BackendDispatchError::terminal(
            "orchestration_request_invalid",
        ));
    }
    let expected_endpoint_ref = WorkerEndpointRef::new(&body.expected_endpoint_ref)
        .map_err(|_| BackendDispatchError::terminal("orchestration_request_invalid"))?;
    let context = inbox_wake_policy::context(state, &body.session, body.resting_agent_id.as_ref())
        .await
        .map_err(BackendDispatchError::stale_as_terminal)?;
    if expected_endpoint_ref != context.endpoint_fence.endpoint_ref {
        return Err(BackendDispatchError::terminal(
            "orchestration_generation_conflict",
        ));
    }
    let session = body.session.clone();
    let interaction_id = InteractionId::new(body.interaction_id)
        .map_err(|_| BackendDispatchError::terminal("orchestration_request_invalid"))?;
    let worker_grant = worker_audience_grant(&context)
        .map_err(|error| error.with_disposition(BackendFailureDispositionV1::Terminal))?;
    let sender = match recorded {
        Some(sender) => Some(sender),
        None => message_sender::resolve(state, body.sender).await?,
    };
    let agent = match body.resting_agent_id.as_ref() {
        Some(agent) => Some(agent.clone()),
        None => {
            agent_runtime_session_lookup::session_agent(
                state,
                &session.session_id,
                &session.workspace_id,
            )
            .await
        }
    };
    let inbox_wake_policy::MessageWake { hold, immediate } =
        inbox_wake_policy::message_wake(state, agent.as_ref(), sender.as_ref(), body.wake_urgency)
            .await?;
    if body.resting_agent_id.is_some() && hold.is_none() {
        return Err(agent_inbox::RECIPIENT_UNAVAILABLE.into());
    }
    let mut receipt = state
        .store
        .inbox_service(hold)
        .open(OpenInteractionRequest {
            schema_version: body.schema_version,
            idempotency_key: body.idempotency_key,
            write_capability: context.interaction_capability.clone(),
            expected_dispatch_revision: context.dispatch_revision,
            opened_at_ms: body.opened_at_ms,
            interaction: InteractionDraft::Message {
                common: InteractionDraftCommon {
                    id: interaction_id,
                    target: context.target.clone(),
                    author: context.coordinator_grant.participant.clone(),
                    audience: Audience {
                        grants: vec![worker_grant],
                    },
                    title: body.title,
                    description_markdown: body.description_markdown,
                },
                purpose: MessagePurpose::Update,
            },
            sender,
        })
        .await
        .map_err(exact_message_error)?;
    if receipt
        .deliveries
        .iter()
        .any(|d| d.wake.as_ref().is_some_and(|w| w.intentional_hold()))
    {
        if let Some(agent) = agent {
            state.agent_runtime_changes.announce(&agent);
        }
        return Ok(OpenedSessionMessage {
            receipt,
            wake: Ok(()),
        });
    }
    let wake = interaction_wake::wake_exact_session_delivery(
        state,
        &session,
        &context,
        &mut receipt.deliveries,
        body.opened_at_ms,
        immediate,
    )
    .await;
    Ok(OpenedSessionMessage { receipt, wake })
}

async fn answer_exact_session_decision(
    state: &ServiceState,
    body: ExactSessionDecisionAnswerBody,
) -> Result<AnswerDecisionReceipt, BackendDispatchError> {
    if body.schema_version != agent_orchestration::domain::INTERACTION_SCHEMA_VERSION {
        return Err(BackendDispatchError::terminal(
            "orchestration_request_invalid",
        ));
    }
    let expected_reply_capability = CapabilityRef::new(&body.expected_reply_capability)
        .map_err(|_| BackendDispatchError::terminal("orchestration_request_invalid"))?;
    let context = exact_orchestration_context(state, &body.session).await?;
    if expected_reply_capability != context.coordinator_reply_capability {
        return Err(
            BackendDispatchError::from("orchestration_generation_conflict")
                .with_disposition(BackendFailureDispositionV1::StaleGeneration),
        );
    }
    let session = body.session.clone();
    let mut receipt = state
        .store
        .interaction_service()
        .answer(AnswerDecisionRequest {
            schema_version: body.schema_version,
            idempotency_key: body.idempotency_key,
            interaction_id: body.interaction_id,
            target: context.target.clone(),
            expected_revision: body.expected_revision,
            expected_dispatch_revision: body.expected_dispatch_revision,
            answered_by: context.coordinator_grant.participant.clone(),
            reply_capability: context.coordinator_reply_capability.clone(),
            answer: body.answer,
            answered_at_ms: body.answered_at_ms,
            // The app names no person, so its answers stay answers.
            sender: None,
        })
        .await
        .map_err(exact_decision_error)?;
    interaction_wake::wake_exact_session_delivery(
        state,
        &session,
        &context,
        &mut receipt.deliveries,
        body.answered_at_ms,
        true,
    )
    .await?;
    Ok(receipt)
}

fn neutral_worker_session(
    session: &WorkflowSessionGenerationV1,
) -> Result<WorkerSessionGeneration, BackendDispatchError> {
    let invalid = |_| BackendDispatchError::from("orchestration_request_invalid");
    Ok(WorkerSessionGeneration {
        session_id: SessionRef::new(&session.session_id).map_err(invalid)?,
        workspace_id: WorkspaceId::new(&session.workspace_id).map_err(invalid)?,
        provider_id: ProviderRef::new(session.provider_id.as_str()).map_err(invalid)?,
        runner_principal: RunnerPrincipalRef::new(&session.runner_principal).map_err(invalid)?,
        runner_instance: RunnerInstanceRef::new(&session.runner_instance).map_err(invalid)?,
        channel_epoch: ChannelEpochRef::new(&session.channel_epoch).map_err(invalid)?,
        host_instance_id: HostInstanceRef::new(&session.host_instance_id).map_err(invalid)?,
        terminal_epoch: TerminalEpochRef::new(&session.terminal_epoch).map_err(invalid)?,
    })
}

async fn resolve_dispatch_context(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
) -> Result<DispatchContextReceipt, BackendDispatchError> {
    let target = dispatch_context_target(state, session).await?;
    let task_id = TaskIdV1::new(target.task_id.as_str())
        .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))?;
    let dispatch_id = DispatchIdV1::new(target.dispatch_id.as_str())
        .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))?;
    let generation = i64::try_from(target.generation.get())
        .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))?;
    state
        .store
        .orchestration_dispatch_context_for_exact_session(
            &task_id,
            &dispatch_id,
            generation,
            session,
        )
        .await
        .map_err(dispatch_context_error)
}

fn orchestration_context_proposal(
    target: &InteractionTarget,
    session_identity: SessionIdentityRef,
    integration_receipt: &IntegrationCapabilityReceipt,
) -> Result<DispatchContextReceipt, BackendDispatchError> {
    let interaction_capability = capability("capability-interaction")?;
    let completion_capability = capability("capability-completion")?;
    let delivery_capability = capability("capability-worker-inbox")?;
    let acknowledgement_capability = capability("capability-worker-ack")?;
    let wake_capability = Some(capability("capability-worker-wake")?);
    let coordinator_delivery_capability = capability("capability-coordinator-inbox")?;
    let coordinator_reply_capability = capability("capability-coordinator-reply")?;
    let participant = ParticipantRef::new(random_opaque_reference("participant-worker")?)
        .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))?;
    let coordinator_participant =
        ParticipantRef::new(random_opaque_reference("participant-coordinator")?)
            .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))?;
    let endpoint_fence = WorkerEndpointFence {
        endpoint_ref: WorkerEndpointRef::new(random_opaque_reference("endpoint")?)
            .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))?,
        session_identity,
        generation: target.generation,
        delivery_capability: delivery_capability.clone(),
        acknowledgement_capability: acknowledgement_capability.clone(),
    };
    let receipt = DispatchContextReceipt {
        schema_version: agent_orchestration::domain::INTERACTION_SCHEMA_VERSION,
        target: target.clone(),
        dispatch_revision: agent_orchestration::domain::Revision::INITIAL,
        dispatch_state: agent_orchestration::domain::DispatchState::Active,
        successor_required: false,
        participant,
        interaction_capability,
        completion_capability,
        delivery_capability,
        acknowledgement_capability,
        wake_capability,
        endpoint_fence,
        coordinator_grant: AudienceGrant {
            membership_ref: MembershipRef::new(random_opaque_reference("membership")?)
                .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))?,
            participant: coordinator_participant,
            roles: vec![
                RoleRef::new("role.coordinator")
                    .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))?,
            ],
            capabilities: vec![
                coordinator_delivery_capability.clone(),
                coordinator_reply_capability.clone(),
            ],
            delivery_capability: coordinator_delivery_capability,
        },
        coordinator_reply_capability,
        integration_receipt: integration_receipt.clone(),
    };
    receipt
        .validate()
        .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))?;
    Ok(receipt)
}

fn capability(prefix: &str) -> Result<CapabilityRef, BackendDispatchError> {
    CapabilityRef::new(random_opaque_reference(prefix)?)
        .map_err(|_| BackendDispatchError::from("orchestration_context_invalid"))
}

fn orchestration_service_error(error: ServiceError) -> BackendDispatchError {
    let disposition = if matches!(
        &error,
        ServiceError::Invalid { .. } | ServiceError::IdempotencyConflict
    ) {
        BackendFailureDispositionV1::Terminal
    } else {
        BackendFailureDispositionV1::RetrySame
    };
    let (code, details) = match error {
        ServiceError::Invalid { field, code } => (
            "orchestration_request_invalid",
            Some(json!({ "field": field, "reasonCode": code })),
        ),
        ServiceError::NotFound { resource } => (
            "orchestration_record_not_found",
            Some(json!({ "resource": resource })),
        ),
        ServiceError::IdempotencyConflict => ("orchestration_idempotency_conflict", None),
        ServiceError::GenerationConflict => ("orchestration_generation_conflict", None),
        ServiceError::RevisionConflict => ("orchestration_revision_conflict", None),
        ServiceError::CapabilityDenied => ("orchestration_capability_denied", None),
        ServiceError::StateConflict { code } => (
            "orchestration_state_conflict",
            Some(json!({ "reasonCode": code })),
        ),
        // The store's reason tells a busy write lock (`adapter_busy`) apart
        // from a failed adapter, so a transient refusal does not read as an
        // outage.
        ServiceError::StorageUnavailable { code } => (
            "orchestration_store_unavailable",
            Some(json!({ "reasonCode": code })),
        ),
        ServiceError::StorageCorrupt { code } => (
            "orchestration_store_corrupt",
            Some(json!({ "reasonCode": code })),
        ),
    };
    BackendDispatchError {
        code: code.into(),
        message: "orchestration service rejected the operation".into(),
        details,
        disposition,
    }
}

fn orchestration_store_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    let disposition = if matches!(
        &error,
        DomainStoreErrorV1::InvalidRecord { .. } | DomainStoreErrorV1::IdempotencyConflict { .. }
    ) {
        BackendFailureDispositionV1::Terminal
    } else {
        BackendFailureDispositionV1::RetrySame
    };
    let (code, details) = match error {
        DomainStoreErrorV1::InvalidRecord { field, .. } => (
            "orchestration_request_invalid",
            Some(json!({ "field": field })),
        ),
        DomainStoreErrorV1::NotFound { .. } => ("orchestration_record_not_found", None),
        DomainStoreErrorV1::IdentityConflict { .. } => ("orchestration_generation_conflict", None),
        DomainStoreErrorV1::IdempotencyConflict { .. } => {
            ("orchestration_idempotency_conflict", None)
        }
        DomainStoreErrorV1::Busy { .. } => (
            "orchestration_store_unavailable",
            Some(json!({ "reasonCode": "adapter_busy" })),
        ),
        _ => ("orchestration_store_unavailable", None),
    };
    BackendDispatchError {
        code: code.into(),
        message: "orchestration store rejected the operation".into(),
        details,
        disposition,
    }
}

fn dispatch_context_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    let disposition = match &error {
        DomainStoreErrorV1::NotFound { .. } => BackendFailureDispositionV1::Unassigned,
        DomainStoreErrorV1::IdentityConflict { .. } => BackendFailureDispositionV1::StaleGeneration,
        DomainStoreErrorV1::InvalidRecord { .. } => BackendFailureDispositionV1::Terminal,
        _ => BackendFailureDispositionV1::RetrySame,
    };
    orchestration_store_error(error).with_disposition(disposition)
}

fn exact_context_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    let disposition = match &error {
        DomainStoreErrorV1::NotFound { .. } | DomainStoreErrorV1::IdentityConflict { .. } => {
            BackendFailureDispositionV1::StaleGeneration
        }
        DomainStoreErrorV1::InvalidRecord { .. } => BackendFailureDispositionV1::Terminal,
        _ => BackendFailureDispositionV1::RetrySame,
    };
    orchestration_store_error(error).with_disposition(disposition)
}

async fn dispatch_context_target(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
) -> Result<InteractionTarget, BackendDispatchError> {
    match dispatch_of_session(state, session).await? {
        SessionDispatch::Bound(target) => Ok(target),
        SessionDispatch::Unassigned => Err(session_dispatch_unassigned()),
    }
}

/// What binds a live Session generation.
enum SessionDispatch {
    /// The Dispatch whose inbox it reads.
    Bound(InteractionTarget),
    /// No Dispatch: [`session_dispatch_unassigned`].
    Unassigned,
}

/// The Dispatch that binds this live Session generation, if any.
async fn dispatch_of_session(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
) -> Result<SessionDispatch, BackendDispatchError> {
    let error = match state
        .store
        .orchestration_target_for_exact_session(session)
        .await
    {
        Ok(target) => return Ok(SessionDispatch::Bound(target)),
        Err(error) => error,
    };
    if !matches!(&error, DomainStoreErrorV1::IdentityConflict { .. }) {
        return Err(dispatch_context_error(error));
    }
    let inspection = state
        .store
        .inspect_orchestration_dispatch_session(session)
        .await
        .map_err(dispatch_context_error)?;
    if inspection.target.is_none() {
        verify_exact_orchestration_session(state, session).await?;
        wait_for_pending_native_transition_publish(state, session, PENDING_TRANSITION_BINDING_WAIT)
            .await;
        if let Ok(target) = state
            .store
            .orchestration_target_for_exact_session(session)
            .await
        {
            return Ok(SessionDispatch::Bound(target));
        }
        return Ok(SessionDispatch::Unassigned);
    }
    Err(orchestration_store_error(error)
        .with_disposition(BackendFailureDispositionV1::StaleGeneration))
}

/// How long an orchestration lookup or enrollment waits for an in-flight
/// native restart/transition to publish its target Session's binding and
/// commit before refusing with `session_agent_binding_missing` (#1371).
const PENDING_TRANSITION_BINDING_WAIT: Duration = Duration::from_secs(5);
const PENDING_TRANSITION_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Waits up to `max_wait` while an active native runtime transition is
/// publishing `session` as its target Session (`SourceStopped` or
/// `TargetStarted`). Returns `true` if a pending transition was observed so
/// the caller can re-check store state; returns `false` immediately when no
/// transition targets `session`.
async fn wait_for_pending_native_transition_publish(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    max_wait: Duration,
) -> bool {
    if !state
        .store
        .has_pending_native_transition_for_session(session)
        .await
        .unwrap_or(false)
    {
        return false;
    }
    let mut feed = state
        .agent_runtime_changes
        .feed_with_coalesce(Duration::ZERO);
    let deadline = tokio::time::Instant::now() + max_wait;
    loop {
        if !state
            .store
            .has_pending_native_transition_for_session(session)
            .await
            .unwrap_or(false)
        {
            return true;
        }
        let Some(remaining) = deadline.checked_duration_since(tokio::time::Instant::now()) else {
            return true;
        };
        if remaining.is_zero() {
            return true;
        }
        let step = remaining.min(PENDING_TRANSITION_POLL_INTERVAL);
        let _ = tokio::time::timeout(step, feed.next()).await;
    }
}

/// Hmux observed this Session generation as live, but no Dispatch binds it,
/// so it has no durable inbox yet. Only the Session's own context lookup can
/// enroll it; no message opens in its inbox until then, and what this backend
/// writes to its agent is typed instead ([`agent_inbox::AgentInbox`], #1925).
/// Exact-session methods report this as terminal.
fn session_dispatch_unassigned() -> BackendDispatchError {
    BackendDispatchError {
        code: "orchestration_generation_conflict".into(),
        message: "No Dispatch binds this live Session generation, so it has no durable inbox yet. The Session opens one when it resolves its own orchestration context.".into(),
        details: Some(json!({ "reasonCode": "session_dispatch_unassigned" })),
        disposition: BackendFailureDispositionV1::Unassigned,
    }
}

fn exact_message_error(error: ServiceError) -> BackendDispatchError {
    let disposition = match &error {
        ServiceError::StorageUnavailable { .. } | ServiceError::StorageCorrupt { .. } => {
            BackendFailureDispositionV1::RetrySame
        }
        _ => BackendFailureDispositionV1::Terminal,
    };
    orchestration_service_error(error).with_disposition(disposition)
}

/// An interaction commits with its Event, so one this reader cannot see now
/// will not appear by repeating the same read.
fn interaction_read_error(error: ServiceError) -> BackendDispatchError {
    let not_found = matches!(error, ServiceError::NotFound { .. });
    let error = orchestration_service_error(error);
    if not_found {
        error.with_disposition(BackendFailureDispositionV1::Terminal)
    } else {
        error
    }
}

fn exact_decision_error(error: ServiceError) -> BackendDispatchError {
    let disposition = match &error {
        ServiceError::Invalid { .. } | ServiceError::IdempotencyConflict => {
            BackendFailureDispositionV1::Terminal
        }
        ServiceError::StorageUnavailable { .. } | ServiceError::StorageCorrupt { .. } => {
            BackendFailureDispositionV1::RetrySame
        }
        _ => BackendFailureDispositionV1::StaleGeneration,
    };
    orchestration_service_error(error).with_disposition(disposition)
}

fn binding_ensure_error(code: String) -> BackendDispatchError {
    let terminal = matches!(
        code.as_str(),
        "agent_checkpoint_binding_invalid"
            | "agent_checkpoint_binding_runtime_owned"
            | "agent_checkpoint_binding_launch_authority_stale"
            | "agent_checkpoint_binding_credential_authority_unsupported"
            | "agent_checkpoint_binding_profile_stale"
            | "agent_checkpoint_binding_workspace_stale"
            | "agent_checkpoint_binding_identity_mismatch"
    );
    let error = BackendDispatchError::from(code);
    if terminal {
        error.with_disposition(BackendFailureDispositionV1::Terminal)
    } else {
        error
    }
}

async fn ensure_binding(state: &ServiceState, body: BindingEnsureBody) -> Result<Value, String> {
    agent_checkpoint_binding::ensure(state, body).await
}

/// Starts one routed backend operation on the heap for its router to await.
///
/// A router that awaits each operation inline keeps a separate stack slot for
/// every route's state machine in its poll frame in unoptimized builds, so the
/// frame grows with the sum of all routes instead of the one being run. The
/// request and runtime routers grew to hundreds of KiB each that way, enough
/// for one native rehost request to overflow a 2 MiB test thread, the same
/// default stack Tokio gives its workers. Building the operation inside this
/// call leaves that slot in a frame that has returned before the operation is
/// polled, so each route costs its router a pointer.
fn boxed_operation<'a, F, Fut>(
    start: F,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Fut::Output> + Send + 'a>>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future + Send + 'a,
{
    Box::pin(start())
}

impl BackendRequest {
    fn asks_first_prompt(&self) -> bool {
        self.expected
            .required_capabilities
            .iter()
            .any(|cap| cap == "agent_spawn.first_prompt.v1")
    }
}

fn workflow_response(
    request: &BackendRequest,
    response: Result<Value, BackendDispatchError>,
) -> Result<Value, BackendDispatchError> {
    let mut value = response?;
    if !request.asks_first_prompt()
        && let Some(fields) = value.as_object_mut()
    {
        fields.remove("firstPrompt");
        fields.remove("settlement");
    }
    Ok(value)
}

pub(crate) async fn dispatch_authorized(
    state: &ServiceState,
    authority: BackendRequestAuthority,
    request: &BackendRequest,
    peer: Option<&agent_process::Peer>,
) -> Result<Value, BackendDispatchError> {
    if (request.operation == inbox_wake_policy::PUT
        || commitments::MUTATION_OPERATIONS.contains(&request.operation.as_str()))
        && peer.is_none()
    {
        return Err(BackendDispatchError::terminal("not_the_agent"));
    }
    if matches!(
        request.operation.as_str(),
        pull_requests::review::REVIEW
            | pull_requests::review::ANSWER
            | pull_requests::review::READER
            | pull_requests::review::WAITING
    ) {
        return boxed_operation(|| pull_requests::review::dispatch(state, request, None)).await;
    }
    if request.operation == browser_service::OPERATION {
        return boxed_operation(|| state.browser.dispatch(&state.store, &request.body)).await;
    }
    if phone_hub::notices::OPERATIONS.contains(&request.operation.as_str()) {
        return boxed_operation(|| {
            phone_hub::notices::dispatch(state, &request.operation, &request.body)
        })
        .await;
    }
    if phone_hub::OPERATIONS.contains(&request.operation.as_str()) {
        return boxed_operation(|| state.phone_hub.dispatch(&request.operation, &request.body))
            .await;
    }
    if phone_hub::personal_ops::OPERATIONS.contains(&request.operation.as_str()) {
        return boxed_operation(|| {
            phone_hub::personal_ops::dispatch(state, &request.operation, &request.body)
        })
        .await;
    }
    // Served on this computer's socket alone (`handle_connection`), where the
    // caller's process is known; every other way it is refused by name.
    if request.operation == phone_hub::personal_secret::OPERATION {
        return Err(phone_hub::personal_secret::elsewhere());
    }
    if let Some(result) = boxed_operation(|| {
        child_result_notices::serve(
            state,
            &request.operation,
            &request.body,
            agent_conversation_api::ReadForm::of(&request.expected.required_capabilities),
            request.input_origin,
        )
    })
    .await
    {
        return result.map_err(agent_conversation_api_error);
    }
    match request.operation.as_str() {
        "workspace_environment.invoke" => {
            boxed_operation(|| workspace_environment::invoke(state, &request.body)).await
        }
        "provider_recovery.get"
        | "provider_recovery.put"
        | "provider_recovery.observe_usage"
        | "agent_recovery.read"
        | "agent_recovery.waits"
        | provider_recovery_api::FAULT_SETTLE_OPERATION
        | provider_recovery_api::PIN_GET_OPERATION
        | provider_recovery_api::PIN_PUT_OPERATION => {
            boxed_operation(|| {
                provider_recovery_api::invoke(state, &request.operation, &request.body)
            })
            .await
        }
        "agent_goal.get" | "agent_goal.put" => {
            boxed_operation(|| {
                agent_goal::invoke(
                    state,
                    &request.operation,
                    &request.body,
                    dure_app::AgentGoalWriter::Person,
                )
            })
            .await
        }
        agent_conversation_history::OPERATION => {
            boxed_operation(|| agent_conversation_history::read(state, &request.body))
                .await
                .map_err(agent_conversation_api_error)
        }
        client_link::CONSENT_ASK
        | client_link::CONSENT_WAIT
        | client_link::CONSENT_PUT
        | client_link::CONSENT_REMOVE
        | client_link::CONSENTS
        | client_link::CONSENTS_RESET
        | client_link::RELAY_ASK
        | client_link::RELAY_PUT
        | client_link::RELAY_REMOVE
        | client_link::INTRODUCE
        | client_link::RECORD_RUN
        | client_link::CLIENT => {
            boxed_operation(|| client_link::invoke(state, &request.operation, &request.body)).await
        }
        // Only for a client that asked for relays by name: one that checked
        // this backend's profile lists them (#1799).
        client_link::RELAY_DELIVER => {
            if !request
                .expected
                .required_capabilities
                .iter()
                .any(|capability| capability == dure_app::CLIENT_LINK_RELAY_CAPABILITY_V1)
            {
                return Err("backend_expectation_mismatch".into());
            }
            boxed_operation(|| client_link::invoke(state, &request.operation, &request.body)).await
        }
        client_outbox::SEND
        | client_outbox::STATUS
        | client_outbox::CLIENTS
        | client_outbox::READ
        | client_outbox::SETTLE => {
            boxed_operation(|| client_outbox::invoke(state, &request.operation, &request.body))
                .await
        }
        commitments::ADD
        | commitments::LIST
        | commitments::SHOW
        | commitments::DONE
        | commitments::MOVE
        | commitments::CANCEL => {
            boxed_operation(|| {
                commitments::invoke(state, &request.operation, &request.body, peer, false)
            })
            .await
        }
        work_claim::PUT | "work_claim.list" | "work_claim.progress" | "work_claim.release" => {
            if request.operation == "work_claim.progress"
                && !request
                    .expected
                    .required_capabilities
                    .iter()
                    .any(|c| c == dure_app::WORK_CLAIM_PROGRESS_CAPABILITY)
            {
                return Err(BackendDispatchError::terminal(
                    "backend_capability_required",
                ));
            }
            boxed_operation(|| work_claim::invoke(state, &request.operation, &request.body, peer))
                .await
        }
        resource_reservation::RESERVE
        | resource_reservation::RELEASE
        | resource_reservation::LIST
        | resource_reservation::BLACKOUT_PUT
        | resource_reservation::BLACKOUT_REMOVE
        | resource_reservation::PRECEDENCE_SET
        | resource_reservation::PRECEDENCE_REMOVE => {
            boxed_operation(|| {
                resource_reservation::invoke(
                    state,
                    &request.operation,
                    &request.body,
                    &request.expected.required_capabilities,
                    peer,
                    false,
                )
            })
            .await
        }
        heavy_turn::LIST_OPERATION | heavy_turn::CONFIGURE_OPERATION => {
            boxed_operation(|| heavy_turn::invoke(state, &request.operation, &request.body)).await
        }
        storage_api::INSPECT_OPERATION
        | storage_api::RECLAIM_OPERATION
        | storage_api::CONVERSATIONS_INSPECT_OPERATION => {
            boxed_operation(|| storage_api::invoke(state, &request.operation, &request.body)).await
        }
        inbox_wake_policy::GET | inbox_wake_policy::PUT => {
            boxed_operation(|| {
                inbox_wake_policy::invoke(state, &request.operation, &request.body, peer)
            })
            .await
        }
        // Served on this computer's socket alone (`handle_connection`), where
        // the calling desktop window process is verified (#4898).
        resume_choice::GET => resume_choice::settings(state, request),
        resume_choice::SET
        | resume_choice::ANSWER
        | storage_api::CONVERSATIONS_REMOVE_OPERATION
        | pull_requests::review::PERSON_ANSWER => Err(BackendDispatchError::terminal(
            "backend_operation_unavailable",
        )),
        child_result_policy::GET_OPERATION | child_result_policy::PUT_OPERATION => {
            boxed_operation(|| {
                child_result_policy::invoke(state, &request.operation, &request.body)
            })
            .await
        }
        agent_final_response::READ_OPERATION => {
            boxed_operation(|| agent_final_response::read(state, &request.body)).await
        }
        agent_manager::LINKS_OPERATION => {
            boxed_operation(|| agent_manager::links(state, &request.body)).await
        }
        agent_manager::CHOOSE_OPERATION => {
            boxed_operation(|| agent_manager::choose(state, &request.body)).await
        }
        agent_mute::LIST_OPERATION => {
            boxed_operation(|| agent_mute::list(state, &request.body)).await
        }
        agent_mute::SET_OPERATION => {
            boxed_operation(|| agent_mute::set(state, &request.body)).await
        }
        agent_unfinished::LIST_OPERATION => {
            boxed_operation(|| agent_unfinished::list(state, &request.body)).await
        }
        agent_unfinished::DISMISS_OPERATION => {
            boxed_operation(|| agent_unfinished::dismiss(state, &request.body)).await
        }
        agent_name::SET_OPERATION => {
            boxed_operation(|| agent_name::set(state, &request.body)).await
        }
        agent_lifecycle::GET_OPERATION => {
            boxed_operation(|| agent_lifecycle::get(state, &request.body)).await
        }
        agent_lifecycle::PUT_OPERATION => {
            boxed_operation(|| agent_lifecycle::put(state, &request.body)).await
        }
        agent_scope::GET_OPERATION
        | agent_scope::HISTORY_OPERATION
        | agent_scope::PUT_OPERATION => {
            let via_gateway = request
                .expected
                .required_capabilities
                .iter()
                .any(|cap| cap == "backend.transport.ssh_gateway");
            boxed_operation(|| {
                agent_scope::invoke(
                    state,
                    &request.operation,
                    &request.body,
                    dure_app::AgentScopeWriterV1::Person,
                    peer,
                    via_gateway,
                )
            })
            .await
        }
        agent_read::MARKS_OPERATION => {
            boxed_operation(|| agent_read::marks(state, &request.body)).await
        }
        agent_read::MARK_OPERATION => {
            boxed_operation(|| agent_read::mark(state, &request.body)).await
        }
        account_usage::by_agent::OPERATION => {
            boxed_operation(|| account_usage::by_agent::read(state, request)).await
        }
        account_usage::REFRESH_OPERATION => {
            boxed_operation(|| account_usage::refresh(state, &request.body)).await
        }
        "backend.scope" => {
            if request.body != json!({ "schemaVersion": 1 }) {
                return Err(BackendDispatchError::terminal(
                    "backend_scope_request_invalid",
                ));
            }
            Ok(json!({ "schemaVersion": 1, "scopeId": state.scope_id }))
        }
        macos_local_network::STATUS_OPERATION => {
            macos_local_network::status(&request.expected.required_capabilities, &request.body)
                .await
        }
        macos_local_network::REQUEST_OPERATION => {
            macos_local_network::request(&request.expected.required_capabilities, &request.body)
                .await
        }
        "backend.shutdown" => {
            let body: BackendShutdownBody = serde_json::from_value(request.body.clone())
                .map_err(|_| "backend_shutdown_invalid".to_string())?;
            if body.schema_version != 2 {
                return Err("backend_shutdown_invalid".into());
            }
            match (body.mode.as_str(), body.target) {
                ("stop", None) if state.is_mutation_authority() => {
                    Ok(json!({ "schemaVersion": 1, "status": "stopping" }))
                }
                ("replace", Some(target_hint)) => {
                    let intent = read_shutdown_replacement_intent(state)?;
                    if !valid_replacement_direction(
                        Some(control_plane_build_id()),
                        &intent.target.build_id,
                    ) {
                        return Err("backend_shutdown_downgrade_rejected".into());
                    }
                    if intent.target != target_hint {
                        return Err("backend_shutdown_intent_mismatch".into());
                    }
                    // The Hosts this backend gave its agents go to the one
                    // that replaces it, which takes them from this process
                    // only (#2843). Readers of the plain answer read status.
                    let started_hosts = state
                        .credential_aware_workflow_launcher
                        .started_hosts_to_carry();
                    Ok(json!({
                        "schemaVersion": 1,
                        "status": "stopping",
                        "startedHosts": started_hosts,
                    }))
                }
                _ => Err("backend_shutdown_invalid".into()),
            }
        }
        "backend.ping" => {
            if request.body != json!({ "schemaVersion": 1 }) {
                return Err("backend_ping_invalid".into());
            }
            Ok(json!({ "schemaVersion": 1, "status": "ready" }))
        }
        "backend.release" => {
            let version = control_plane_release_version();
            // Only who asks for the wait gets that field: the readers of the plain
            // answer take exactly its two.
            if request.body == json!({ "schemaVersion": 1 }) {
                Ok(json!({ "schemaVersion": 1, "version": version }))
            } else if request.body == json!({ "schemaVersion": 1, "waitsForPrevious": true }) {
                let log_is_on = tokio::task::spawn_blocking(backend_log::is_on).await;
                Ok(json!({
                    "schemaVersion": 1,
                    "version": version,
                    "waitsForPrevious": state.wait_for_previous(),
                    "openFilesLow": dure_phone_hub::open_files::too_low(),
                    "logOff": !log_is_on.unwrap_or(false),
                    "failingLoops": state.background_loops.failing(),
                }))
            } else {
                Err("backend_release_invalid".into())
            }
        }
        agent_start::CLOUD_ENVIRONMENTS => {
            boxed_operation(|| agent_start::cloud_environments(state, &request.body)).await
        }
        agent_start::CLOUD_CHOICE => {
            boxed_operation(|| agent_start::cloud_choice(state, &request.body)).await
        }
        agent_start::CLOUD_OFFER => {
            boxed_operation(|| agent_start::cloud_offer(state, &request.body)).await
        }
        agent_start::CHOOSE_PLACE => {
            if request.body.get("note").is_some()
                && !request
                    .expected
                    .required_capabilities
                    .iter()
                    .any(|cap| cap == cloud_task::CAPABILITY)
            {
                return Err(BackendDispatchError::terminal(
                    "backend_capability_required",
                ));
            }
            boxed_operation(|| agent_start::choose_place(state, &request.body)).await
        }
        agent_spawn_preview::suggest::OPERATION => {
            boxed_operation(|| agent_spawn_preview::suggest::read(state, request)).await
        }
        op if agent_start_queue::takes(op) => {
            boxed_operation(|| agent_start_queue::invoke(state, &authority, request)).await
        }
        agent_start::OPERATION | agent_start::SUGGEST_NAME => {
            if !agent_start::supported(&request.body, &request.expected.required_capabilities) {
                return Err(
                    BackendDispatchError::terminal("backend_capability_required")
                        .with_message("Update the backend to start a new agent from this note."),
                );
            }
            if request.operation == agent_start::SUGGEST_NAME {
                boxed_operation(|| agent_start::suggest_name(state, &request.body)).await
            } else {
                boxed_operation(|| {
                    agent_start::start(
                        state,
                        &authority,
                        if request.input_origin == Some(dure_app::AgentInputOriginV1::Person) {
                            agent_start::Source::Person
                        } else {
                            agent_start::Source::DesktopOrCli
                        },
                        &request.body,
                    )
                })
                .await
            }
        }
        "agent_spawn.preview" => {
            match boxed_operation(|| {
                agent_spawn_preview::preview_agent_spawn_at(state, &authority, &request.body, None)
            })
            .await
            {
                Ok(value) => Ok(value),
                Err(error) => Err(agent_spawn_preview_failure(state, &request.body, error).await),
            }
        }
        "agent_spawn.apply" => {
            let body: agent_spawn_apply::AgentSpawnApplyBody =
                serde_json::from_value(request.body.clone())
                    .map_err(|_| "agent_spawn_apply_request_invalid".to_string())?;
            let cause = AgentStartCauseV1::Request;
            boxed_operation(|| {
                let attendance = Attendance::Recorded;
                apply_agent_spawn_in(
                    state,
                    &authority,
                    body,
                    UntrustedFolder::Ask,
                    cause,
                    attendance,
                    None,
                )
            })
            .await
        }
        agent_spawn_discard::OPERATION => {
            boxed_operation(|| agent_spawn_discard::discard(state, &authority, &request.body)).await
        }
        "agent_spawn.list" => {
            let body: agent_spawn_api::AgentSpawnListBody =
                serde_json::from_value(request.body.clone())
                    .map_err(|_| "agent_spawn_list_request_invalid".to_string())?;
            boxed_operation(|| {
                let follows = request
                    .expected
                    .required_capabilities
                    .iter()
                    .any(|name| name == pull_requests::follow::CAPABILITY);
                agent_spawn_api::list(
                    &state.store,
                    state.pull_requests.observations(),
                    follows,
                    body,
                )
            })
            .await
            .map_err(Into::into)
        }
        folder_questions::LIST => boxed_operation(|| folder_questions::list(state, &request.body))
            .await
            .map_err(Into::into),
        folder_questions::SETTLE => {
            boxed_operation(|| folder_questions::settle(state, &authority, &request.body)).await
        }
        signed_folder_trust::GIVE => {
            boxed_operation(|| signed_folder_trust::give(state, &request.body)).await
        }
        signed_folder_trust::GIVE_PROJECTS => {
            boxed_operation(|| signed_folder_trust::give_projects(state, &request.body)).await
        }
        signed_folder_trust::UNTRUSTED_PROJECTS => {
            boxed_operation(|| signed_folder_trust::untrusted_projects(state, &request.body)).await
        }
        signed_folder_trust::GIVEN => {
            boxed_operation(|| signed_folder_trust::given(state, &request.body)).await
        }
        signed_folder_trust::TAKE_BACK => {
            boxed_operation(|| signed_folder_trust::take_back(state, &request.body)).await
        }
        project_accounts::KEEP_LIST => {
            boxed_operation(|| project_accounts::list_keeps(state, &request.body)).await
        }
        project_accounts::KEEP_SET => {
            boxed_operation(|| project_accounts::set_keep(state, &request.body)).await
        }
        project_accounts::GET => {
            boxed_operation(|| project_accounts::get(state, &request.body)).await
        }
        project_accounts::LIST => {
            boxed_operation(|| project_accounts::list(state, &request.body)).await
        }
        project_accounts::SET => {
            boxed_operation(|| project_accounts::set(state, &request.body)).await
        }
        project_accounts::CLEAR => {
            boxed_operation(|| project_accounts::clear(state, &request.body)).await
        }
        project_redaction::GET => {
            boxed_operation(|| project_redaction::get(state, &request.body)).await
        }
        project_redaction::UPDATE => {
            boxed_operation(|| {
                project_redaction::update(
                    state,
                    &request.body,
                    project_redaction::CallerPeer::from_socket(peer),
                )
            })
            .await
        }
        project_redaction::APPLY => {
            boxed_operation(|| project_redaction::apply(state, &request.body)).await
        }
        agent_spawn_host_check::OPERATION => {
            boxed_operation(|| agent_spawn_host_check::read(state, &request.body)).await
        }
        agent_spawn_children::OPERATION => {
            boxed_operation(|| {
                agent_spawn_children::list(state, &request.body, request.asks_first_prompt())
            })
            .await
        }
        agent_spawn_parents::OPERATION => {
            let body: agent_spawn_parents::AgentSpawnParentsBodyV1 =
                serde_json::from_value(request.body.clone())
                    .map_err(|_| "agent_spawn_parents_request_invalid".to_string())?;
            boxed_operation(|| agent_spawn_parents::read(&state.store, body))
                .await
                .map_err(Into::into)
        }
        "agent_spawn.status" => {
            let body: agent_spawn_api::AgentSpawnStatusBody =
                serde_json::from_value(request.body.clone())
                    .map_err(|_| "agent_spawn_status_request_invalid".to_string())?;
            boxed_operation(|| show_agent_spawn(state, body))
                .await
                .map_err(Into::into)
        }
        work_levels::GET | work_levels::PUT => {
            boxed_operation(|| work_levels::dispatch(state, request)).await
        }
        "provider_launch_defaults.get"
        | "provider_launch_defaults.put"
        | "provider_credential_profile.register"
        | "provider_credential_profile.select"
        | provider_account_name::RENAME_OPERATION
        | provider_account_name::CLEAR_NAME_OPERATION
        | provider_credential_profile::FORGET_OPERATION
        | provider_sign_in::START_OPERATION
        | provider_sign_in::READ_OPERATION
        | provider_sign_in::ANSWER_OPERATION
        | provider_sign_in::CANCEL_OPERATION
        | provider_sign_in::REMOVE_OPERATION
        | "provider_extension.gemini"
        | "provider_catalog.read" => {
            boxed_operation(|| provider_commands::dispatch(state, request)).await
        }
        agent_conversation_api::RECOVER_OPERATION => {
            let body: agent_conversation_recover::AgentConversationRecoverBodyV1 =
                serde_json::from_value(request.body.clone()).map_err(|_| {
                    agent_conversation_api_error(
                        agent_conversation_api::AgentConversationApiErrorV1::RequestInvalid,
                    )
                })?;
            let binding = boxed_operation(|| agent_conversation_recover::recover(state, body))
                .await
                .map_err(agent_conversation_api_error)?;
            Ok(json!({ "schemaVersion": 1, "binding": binding }))
        }
        "dispatch.stop.preview" => {
            let body: agent_dispatch_stop_apply::DispatchStopPreviewBodyV1 =
                serde_json::from_value(request.body.clone()).map_err(|_| {
                    BackendDispatchError::terminal("agent_dispatch_stop_request_invalid")
                })?;
            boxed_operation(|| agent_dispatch_stop_apply::preview(state, &request.request_id, body))
                .await
        }
        "dispatch.stop.apply" => {
            let body: agent_dispatch_stop_apply::DispatchStopApplyBodyV1 =
                serde_json::from_value(request.body.clone()).map_err(|_| {
                    BackendDispatchError::terminal("agent_dispatch_stop_request_invalid")
                })?;
            boxed_operation(|| agent_dispatch_stop_apply::apply(state, body)).await
        }
        "dispatch.stop.status" => {
            let body: agent_dispatch_stop_apply::DispatchStopStatusBodyV1 =
                serde_json::from_value(request.body.clone()).map_err(|_| {
                    BackendDispatchError::terminal("agent_dispatch_stop_request_invalid")
                })?;
            boxed_operation(|| agent_dispatch_stop_apply::status(state, body)).await
        }
        operation if agent_runtime_native_io::takes(operation) => {
            boxed_operation(|| agent_runtime_api::dispatch(state, request)).await
        }
        "agent_runtime.project_move.availability.v1"
        | "agent_runtime.project_move.preview.v1"
        | "agent_runtime.project_move.apply.v1"
        | "agent_runtime.transition"
        | "agent_runtime.repair_intent.inspect.v1"
        | "agent_runtime.inspect"
        | "agent_runtime.projection.inspect"
        | "agent_runtime.at_rest.inspect"
        | "agent_runtime.conversation_account.inspect"
        | "agent_runtime.native_session.resolve.v1"
        | agent_runtime_session_lookup::LIST_OPERATION
        | agent_runtime_conversation_lookup::OPERATION
        | agent_runtime_stake::OPERATION
        | "agent_runtime.native_rehost.reconcile"
        | "agent_runtime.native_resume.publish"
        | "agent_runtime.stop"
        | "agent_runtime.remove"
        | "agent_runtime.hibernate"
        | "agent_runtime.idle.inspect"
        | agent_runtime_resting::OPERATION
        | agent_compaction::hand_off::OPERATION
        | agent_compaction::OPERATION
        | agent_compaction::handover::OPERATION
        | agent_turn_model::OPERATION
        | pull_requests::follow::GET
        | pull_requests::follow::SET
        | agent_keep_awake::GET_OPERATION
        | agent_keep_awake::SET_OPERATION
        | "agent_runtime.idle.configure"
        | "agent_runtime.wake" => {
            boxed_operation(|| agent_runtime_api::dispatch(state, request)).await
        }
        "agent_checkpoint.binding.ensure" => {
            let body: BindingEnsureBody = serde_json::from_value(request.body.clone())
                .map_err(|_| binding_ensure_error("agent_checkpoint_binding_invalid".into()))?;
            boxed_operation(|| ensure_binding(state, body))
                .await
                .map_err(binding_ensure_error)
        }
        "client_view.authority.read" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct ReadBody {
                schema_version: u16,
                namespace: ClientViewNamespaceV1,
            }
            let body: ReadBody = serde_json::from_value(request.body.clone())
                .map_err(|_| "client_view_request_invalid".to_string())?;
            if body.schema_version != CLIENT_VIEW_STATE_SCHEMA_VERSION_V1 {
                return Err("client_view_request_invalid".into());
            }
            let authority = state
                .store
                .client_view_authority(&body.namespace)
                .await
                .map_err(client_view_error)?;
            Ok(json!({ "schemaVersion": 1, "authority": authority }))
        }
        "client_view.generation.advance" => {
            let body: ClientViewGenerationAdvanceRequestV1 =
                serde_json::from_value(request.body.clone())
                    .map_err(|_| "client_view_request_invalid".to_string())?;
            let receipt = state
                .store
                .advance_client_view_generation(&body)
                .await
                .map_err(client_view_error)?;
            Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
        }
        "client_view.read" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct ReadBody {
                schema_version: u16,
                identity: ClientViewIdentityV1,
            }
            let body: ReadBody = serde_json::from_value(request.body.clone())
                .map_err(|_| "client_view_request_invalid".to_string())?;
            if body.schema_version != CLIENT_VIEW_STATE_SCHEMA_VERSION_V1 {
                return Err("client_view_request_invalid".into());
            }
            let record = state
                .store
                .client_view(&body.identity)
                .await
                .map_err(client_view_error)?;
            Ok(json!({ "schemaVersion": 1, "record": record }))
        }
        "client_view.write" => {
            let body: ClientViewWriteRequestV1 = serde_json::from_value(request.body.clone())
                .map_err(|_| "client_view_request_invalid".to_string())?;
            let receipt = state
                .store
                .write_client_view(&body)
                .await
                .map_err(client_view_error)?;
            Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
        }
        apps::PROJECT => boxed_operation(|| apps::terminal_project(state, &request.body)).await,
        "projects.list" => {
            let body: ProjectsListBody = serde_json::from_value(request.body.clone())
                .map_err(|_| "backend_projects_request_invalid".to_string())?;
            boxed_operation(|| list_projects(state, body))
                .await
                .map_err(Into::into)
        }
        "projects.register" => {
            let body: ProjectsRegisterBody = serde_json::from_value(request.body.clone())
                .map_err(|_| "backend_project_registration_invalid".to_string())?;
            boxed_operation(|| register_backend_project(state, body))
                .await
                .map_err(Into::into)
        }
        "projects.resolve" => {
            boxed_operation(|| project_resolve::resolve(state, &request.body)).await
        }
        "projects.show" => {
            let body: ProjectsShowBody = serde_json::from_value(request.body.clone())
                .map_err(|_| "backend_projects_request_invalid".to_string())?;
            boxed_operation(|| show_project(state, body))
                .await
                .map_err(Into::into)
        }
        operation if operation.starts_with("schedule.") => {
            let form = schedule_runtime::ScheduleForm::of(&request.expected.required_capabilities);
            boxed_operation(|| schedule_runtime::invoke(state, form, operation, &request.body))
                .await
        }
        "sessions.list" => {
            let body: SessionsListBody = serde_json::from_value(request.body.clone())
                .map_err(|_| "dure_session_query_invalid".to_string())?;
            boxed_operation(|| list_sessions(state, body))
                .await
                .map_err(Into::into)
        }
        "sessions.read" => {
            let body: SessionsReadBody = serde_json::from_value(request.body.clone())
                .map_err(|_| "dure_session_read_invalid".to_string())?;
            boxed_operation(|| read_session(state, body))
                .await
                .map_err(Into::into)
        }
        "sessions.show" => {
            let body: SessionsShowBody = serde_json::from_value(request.body.clone())
                .map_err(|_| "dure_session_query_invalid".to_string())?;
            let shown = boxed_operation(|| show_session(state, &body)).await;
            if request.asks_first_prompt()
                && shown.is_err()
                && body.schema_version == 1
                && let Some(workspace) = &body.workspace_id
                && let Some(answer) = state.first_prompts.remembered(&body.session_id, workspace)
            {
                return Ok(answer);
            }
            let mut result = shown?;
            if request.asks_first_prompt()
                && let Some(epoch) = result["session"]["terminal_epoch"].as_str()
                && let Some(answer) = state.first_prompts.standing(epoch, None).wire()
            {
                result["firstPrompt"] = answer;
            }
            Ok(result)
        }
        "orchestration.invoke" => {
            let body: OrchestrationInvokeBody = serde_json::from_value(request.body.clone())
                .map_err(|_| "orchestration_request_invalid".to_string())?;
            boxed_operation(|| invoke_orchestration(state, body, peer)).await
        }
        "workflow.delegate_once" => {
            let body: DelegateOnceRequestV1 = serde_json::from_value(request.body.clone())
                .map_err(|_| "workflow_request_invalid".to_string())?;
            let response = boxed_operation(|| delegate_once(state, body)).await;
            match response {
                Err(error)
                    if request.asks_first_prompt()
                        && error.code == workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START =>
                {
                    Ok(
                        json!({"schemaVersion":1, "receipt":error.details.unwrap_or_default()["receipt"],"firstPrompt":{"state":"held"}}),
                    )
                }
                other => workflow_response(request, other),
            }
        }
        "workflow.delegate_once.complete" => {
            let body: DelegateOnceCompleteBody = serde_json::from_value(request.body.clone())
                .map_err(|_| "workflow_request_invalid".to_string())?;
            boxed_operation(|| complete_delegate_once(state, body)).await
        }
        "workflow.delegate_once.show" => {
            let body: DelegateOnceShowBody = serde_json::from_value(request.body.clone())
                .map_err(|_| "workflow_request_invalid".to_string())?;
            workflow_response(
                request,
                boxed_operation(|| show_delegate_once(state, body)).await,
            )
        }
        _ => Err("backend_operation_unsupported".into()),
    }
}

fn agent_conversation_api_error(
    error: agent_conversation_api::AgentConversationApiErrorV1,
) -> BackendDispatchError {
    use agent_conversation_api::AgentConversationApiErrorV1;

    if let AgentConversationApiErrorV1::PrivateMessage(refusal) = error {
        return refusal;
    }
    let disposition = agent_conversation_disposition(&error);
    BackendDispatchError {
        code: error.code().into(),
        message: match &error {
            AgentConversationApiErrorV1::ProviderFailed(provider) => provider.to_string(),
            _ => error.code().into(),
        },
        details: match error {
            AgentConversationApiErrorV1::WorkspaceUnavailable => Some(json!({
                "reasonCode": agent_conversation_recover::WORKSPACE_UNAVAILABLE
            })),
            AgentConversationApiErrorV1::ProviderFailed(provider) => {
                Some(json!({ "providerCode": provider.code }))
            }
            AgentConversationApiErrorV1::OwnLogin {
                reason_code,
                reason_check,
                ..
            } => Some(match reason_check {
                Some(check) => json!({ "reasonCode": reason_code, "reasonCheck": check }),
                None => json!({ "reasonCode": reason_code }),
            }),
            _ => None,
        },
        disposition,
    }
}

fn agent_conversation_disposition(
    error: &agent_conversation_api::AgentConversationApiErrorV1,
) -> BackendFailureDispositionV1 {
    use agent_conversation_api::AgentConversationApiErrorV1;

    match error {
        AgentConversationApiErrorV1::PrivateMessage(refusal) => refusal.disposition,
        AgentConversationApiErrorV1::RequestInvalid
        | AgentConversationApiErrorV1::WorkspaceUnavailable
        | AgentConversationApiErrorV1::NotFound
        | AgentConversationApiErrorV1::SteerUnsupported
        | AgentConversationApiErrorV1::ProviderFailed(_)
        | AgentConversationApiErrorV1::HistoryUnavailable => BackendFailureDispositionV1::Terminal,
        AgentConversationApiErrorV1::Conflict => BackendFailureDispositionV1::StaleGeneration,
        AgentConversationApiErrorV1::RuntimeUnavailable
        | AgentConversationApiErrorV1::StoreFailed => BackendFailureDispositionV1::RetrySame,
        AgentConversationApiErrorV1::OwnLogin { failure, .. } => {
            agent_conversation_disposition(&failure.answers_as())
        }
    }
}

fn structured_provider_runtime_error(
    error: structured_provider_runtime::StructuredProviderRuntimeErrorV1,
) -> BackendDispatchError {
    use structured_provider_runtime::StructuredProviderRuntimeErrorKindV1 as Kind;

    let disposition = match error.kind {
        Kind::RequestInvalid | Kind::ExplicitRecoveryRequired => {
            BackendFailureDispositionV1::Terminal
        }
        Kind::RuntimeConflict | Kind::CredentialStale | Kind::SourceBusy => {
            BackendFailureDispositionV1::StaleGeneration
        }
        Kind::RuntimeUnavailable
        | Kind::CredentialUnavailable
        | Kind::LaunchFailed
        | Kind::StopFailed => BackendFailureDispositionV1::RetrySame,
    };
    let details = error.detail.map(|detail| json!({ "detail": detail }));
    BackendDispatchError {
        message: error.code.clone(),
        code: error.code,
        details,
        disposition,
    }
}

#[cfg(test)]
async fn dispatch(
    state: &ServiceState,
    request: &BackendRequest,
) -> Result<Value, BackendDispatchError> {
    let authority = validate_request(request, state).map_err(BackendDispatchError::from)?;
    dispatch_authorized(state, authority, request, None).await
}

fn client_view_error(error: DomainStoreErrorV1) -> BackendDispatchError {
    let (code, details) = match &error {
        DomainStoreErrorV1::ClientViewGenerationConflict {
            client_id,
            expected_generation,
            actual_generation,
        } => (
            "client_view_generation_conflict",
            Some(json!({
                "clientId": client_id,
                "expectedGeneration": expected_generation,
                "actualGeneration": actual_generation,
            })),
        ),
        DomainStoreErrorV1::ClientViewInstanceConflict {
            client_id,
            client_generation,
        } => (
            "client_view_instance_conflict",
            Some(json!({
                "clientId": client_id,
                "clientGeneration": client_generation,
            })),
        ),
        DomainStoreErrorV1::ClientViewRevisionConflict {
            client_id,
            view_id,
            expected_revision,
            actual_revision,
        } => (
            "client_view_revision_conflict",
            Some(json!({
                "clientId": client_id,
                "viewId": view_id,
                "expectedRevision": expected_revision,
                "actualRevision": actual_revision,
            })),
        ),
        DomainStoreErrorV1::IdempotencyConflict { .. } => {
            ("client_view_idempotency_conflict", None)
        }
        DomainStoreErrorV1::InvalidRecord { field, .. } => (
            "client_view_request_invalid",
            Some(json!({ "field": field })),
        ),
        _ => ("client_view_store_failed", None),
    };
    BackendDispatchError {
        code: code.into(),
        message: error.to_string(),
        details,
        disposition: BackendFailureDispositionV1::RetrySame,
    }
}

fn backend_observation(descriptor: &ServiceDescriptor) -> Value {
    json!({
        "id": descriptor.backend_id,
        "generation": descriptor.generation,
        "protocol": { "major": 1, "minor": 0 },
        "capabilities": control_plane_capabilities(),
        "observedAtMs": now_ms().unwrap_or(0),
    })
}

/// The longest `message` of a refusal that the app's and the CLI's readers
/// take. They call a longer one, or one with a control character, a malformed
/// response, and the refusal it carries is lost (#2653).
const MAX_ERROR_MESSAGE_BYTES: usize = 512;

/// `message` on one line and within [`MAX_ERROR_MESSAGE_BYTES`]: a provider's
/// own text can be longer, or span lines.
fn wire_error_message(message: &str, code: &str) -> String {
    let line = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>();
    let line = line.trim();
    if line.is_empty() {
        return code.to_owned();
    }
    if line.len() <= MAX_ERROR_MESSAGE_BYTES {
        return line.to_owned();
    }
    let (kept, _) = agent_final_response::cut(line, MAX_ERROR_MESSAGE_BYTES - '…'.len_utf8());
    format!("{kept}…")
}

fn backend_error_body(error: BackendDispatchError) -> Value {
    let message = wire_error_message(&error.message, &error.code);
    let mut details = match error.details {
        Some(Value::Object(details)) => details,
        Some(value) => {
            let mut details = serde_json::Map::new();
            details.insert("context".into(), value);
            details
        }
        None => serde_json::Map::new(),
    };
    details.insert("disposition".into(), json!(error.disposition));
    json!({
        "code": error.code,
        "message": message,
        "details": Value::Object(details),
    })
}

/// What became of an executed request, in the codes every client knows.
/// Only the backend log records where a request was waiting.
fn execution_result(
    operation: &str,
    elapsed: Duration,
    outcome: request_execution::RequestExecutionOutcome<Result<Value, BackendDispatchError>>,
) -> Result<Value, BackendDispatchError> {
    use request_execution::RequestExecutionOutcome;
    match outcome {
        RequestExecutionOutcome::Completed(result) => result,
        RequestExecutionOutcome::ResponseDeadlineExceeded(step) => {
            Err(request_deadline_exceeded(operation, elapsed, step))
        }
        // Nobody reads the answer to a client that has gone.
        RequestExecutionOutcome::ClientGone => Err(BackendDispatchError::deadline_exceeded()),
        RequestExecutionOutcome::WorkerFailed => Err(BackendDispatchError::retry_same(
            "backend_request_worker_failed",
            "backend request worker failed",
        )),
    }
}

fn request_deadline_exceeded(
    operation: &str,
    elapsed: Duration,
    deadline: Option<request_execution::Deadline>,
) -> BackendDispatchError {
    let holder = deadline.as_ref().and_then(|d| d.holder);
    backend_log::record(backend_log::event::request_deadline_exceeded(
        deadline_operation::named(operation),
        elapsed,
        backend_log::event::RequestDeadlineCode::BackendRequestDeadlineExceeded,
        deadline.as_ref().map(|d| d.step),
        deadline.and_then(|d| d.agent),
        holder.map(|h| h.site.into()),
        holder.map(|h| h.since.elapsed()),
    ));
    BackendDispatchError::deadline_exceeded()
}

fn backend_request_response(
    descriptor: &ServiceDescriptor,
    request_id: &str,
    result: Result<Value, BackendDispatchError>,
) -> Value {
    let (kind, field, value) = match result {
        Ok(result) => (BACKEND_RESPONSE_KIND, "result", result),
        Err(error) => (BACKEND_ERROR_KIND, "error", backend_error_body(error)),
    };
    let mut response = json!({
        "schemaVersion": 1,
        "apiVersion": BACKEND_PROTOCOL_API,
        "kind": kind,
        "requestId": request_id,
        "backend": backend_observation(descriptor),
    });
    response[field] = value;
    response
}

/// What `person_request` has confirmed.
async fn serve_the_person(
    state: &ServiceState,
    request: &BackendRequest,
) -> Result<Value, BackendDispatchError> {
    match request.operation.as_str() {
        resume_choice::SET => resume_choice::settings(state, request),
        resume_choice::ANSWER => agent_runtime_native_io::dispatch(state, request).await,
        pull_requests::review::PERSON_ANSWER => {
            pull_requests::review::dispatch(state, request, None).await
        }
        storage_api::CONVERSATIONS_REMOVE_OPERATION => {
            storage_api::remove_conversations(state, &request.body).await
        }
        _ => Err(BackendDispatchError::terminal(
            "backend_operation_unavailable",
        )),
    }
}

/// Answers one client. This is the only place where an accepted client becomes
/// a stream, so nobody else's request is ever acted on.
async fn handle_connection(state: Arc<ServiceState>, stream: UncheckedStream) -> io::Result<()> {
    use dure_backend_client::{Wiped, WipedBytes};
    // Only the first request may carry a value: it is read into the guarded
    // allocation, without a copy left in the reader of the ones after it.
    let limit = MAX_REQUEST_BYTES as usize + 1;
    let mut first = WipedBytes(Vec::with_capacity(limit));
    let request = async {
        let mut stream = stream.check().await?;
        // Which process connected, and when it started: an agent's secret goes
        // only to its own session (#2843), and conversation removal only to the
        // person's desktop window (#4898).
        let peer = agent_process::peer_of(&stream);
        let opened = dure_backend_client::peer::program(&stream);
        first_line(&mut stream, &mut first.0, limit).await?;
        io::Result::Ok((stream, peer, opened))
    };
    let Ok(request) = timeout(REQUEST_IO_TIMEOUT, request).await else {
        return Ok(());
    };
    let (stream, peer, opened) = request?;
    let mut reader = BufReader::new(stream);
    let mut first = Some(first);
    let mut persistent = false;
    loop {
        let mut received = match first.take() {
            Some(first) => first,
            None => {
                let mut next = WipedBytes(Vec::new());
                let mut bounded = (&mut reader).take(MAX_REQUEST_BYTES + 1);
                let read = bounded.read_until(b'\n', &mut next.0);
                match timeout(PERSISTENT_IDLE_TIMEOUT, read).await {
                    Err(_) => return Ok(()),
                    Ok(read) => read?,
                };
                next
            }
        };
        let source = &mut received.0;
        if source.len() as u64 > MAX_REQUEST_BYTES || !source.ends_with(b"\n") {
            return Ok(());
        }
        let mut request: BackendRequest = match serde_json::from_slice(source) {
            Ok(request) => request,
            Err(_) => return Ok(()),
        };
        // What may hold a secret's value is zeroed once read, and its body
        // when it goes, however the request ends (#2843). It is served once
        // this build advertises it, one request a connection.
        let secret = request.operation == phone_hub::personal_secret::OPERATION;
        let mail = apps::operation(&request.operation);
        let redaction_sensitive = matches!(
            request.operation.as_str(),
            project_redaction::UPDATE | project_redaction::APPLY
        );
        if persistent && !secret && !mail && !redaction_sensitive {
            received.0.clear();
        }
        drop(received);
        let secret_body = secret.then(|| Wiped::new(std::mem::take(&mut request.body)));
        let redaction_body =
            redaction_sensitive.then(|| Wiped::new(std::mem::take(&mut request.body)));
        let alone = !persistent && !requests_persistent_connection(&request);
        let serve_secret = secret && phone_hub::personal_secret::served() && alone;
        if request.operation == dure_app::app_sign_in::server::OPERATION {
            if alone && validate_request(&request, &state).is_ok() {
                let _ = apps::server::open(&state, reader, opened.as_ref(), request).await;
            }
            return Ok(());
        }
        if request.operation == dure_app::app_sign_in::relay::REGISTER {
            if alone && validate_request(&request, &state).is_ok() {
                let _ = apps::register(&state, reader, opened.as_ref(), request).await;
            }
            return Ok(());
        }
        if request.operation == agent_conversation_api::SUBSCRIBE_OPERATION {
            return agent_conversation_api::handle_subscription(state, reader, request).await;
        }
        if request.operation == agent_conversation_activity::SUBSCRIBE_OPERATION {
            return agent_conversation_activity::handle_subscription(state, reader, request).await;
        }
        if request.operation == agent_runtime_changes::SUBSCRIBE_OPERATION {
            return agent_runtime_changes::handle_subscription(state, reader, request).await;
        }
        if request.operation == agent_manager::SUBSCRIBE_OPERATION {
            return agent_manager::handle_subscription(state, reader, request).await;
        }
        if request.operation == agent_mute::SUBSCRIBE_OPERATION {
            return agent_mute::handle_subscription(state, reader, request).await;
        }
        if request.operation == agent_unfinished::SUBSCRIBE_OPERATION {
            return agent_unfinished::handle_subscription(state, reader, request).await;
        }
        if request.operation == folder_questions::SUBSCRIBE {
            let required = &request.expected.required_capabilities;
            let _here = required
                .iter()
                .any(|capability| capability == folder_questions::ANSWERS_DELEGATED)
                .then(|| state.folder_questions.answering_here());
            return agent_change_feed::handle_subscription(state, reader, request, |state| {
                state.folder_questions.changes()
            })
            .await;
        }
        if request.operation == agent_read::SUBSCRIBE_OPERATION {
            return agent_read::handle_subscription(state, reader, request).await;
        }
        if request.operation == heavy_turn::ACQUIRE_OPERATION {
            return heavy_turn::handle_acquire(state, reader, request).await;
        }
        // Off, it is an operation this backend does not know.
        if request.operation == phone_hub::notices::SUBSCRIBE_OPERATION
            && state.phone_hub.notices.on()
        {
            return phone_hub::notices::handle_subscription(state, reader, request).await;
        }
        let request_id = request.request_id.clone();
        let request_operation = request.operation.clone();
        let asked = refusal_record::Asked::of(
            &request_operation,
            &request.body,
            request.input_origin.as_ref(),
        );
        let request_persistent = requests_persistent_connection(&request);
        if persistent && !request_persistent {
            return Ok(());
        }
        let result = validate_request(&request, &state);
        let response = match result {
            Ok(authority) => {
                let kept = dure_backend_client::kept_for_the_person(&request_operation);
                let caller = person_request::Caller {
                    opened: opened.as_ref(),
                    peer: peer.as_ref(),
                };
                // Before it takes a slot: the app answers first.
                let confirmed = match kept {
                    Some(capability) => {
                        person_request::confirm(
                            &state,
                            &mut reader,
                            &caller,
                            &request,
                            capability,
                            alone,
                        )
                        .await
                    }
                    None => Ok(()),
                };
                let dispatched = match confirmed.and_then(|()| {
                    state.admit_request(&request_operation, state.slots_for(&request_operation))
                }) {
                    Err(refused) => Err(refused),
                    Ok(permit) => {
                        let policy = request_execution::policy_for(
                            &request_operation,
                            REQUEST_DEADLINE,
                            WORKFLOW_REQUEST_DEADLINE,
                        );
                        let dispatch_state = Arc::clone(&state);
                        let gone = request_execution::client_gone(reader.get_ref());
                        let started = std::time::Instant::now();
                        let commitment_mutation =
                            commitments::MUTATION_OPERATIONS.contains(&request.operation.as_str());
                        // The same process still, now that its request is read:
                        // on macOS the kernel names who last used its end (#2843).
                        let reservation_peer_op =
                            resource_reservation::needs_peer(&request.operation);
                        let peer = peer.clone().filter(|peer| {
                            (serve_secret
                                || (alone
                                    && (mail
                                        || request.operation == work_claim::PUT
                                        || request.operation == commitments::LIST
                                        || ((commitment_mutation || reservation_peer_op)
                                            && agent_process::is_still(
                                                opened.as_ref(),
                                                reader.get_ref(),
                                            ))
                                        || request.operation == inbox_wake_policy::PUT
                                        || request.operation == project_redaction::UPDATE
                                        || (request.operation == agent_scope::PUT_OPERATION
                                            && agent_process::is_still(
                                                opened.as_ref(),
                                                reader.get_ref(),
                                            ))
                                        || request.operation == agent_scope::GET_OPERATION
                                        || request.operation == agent_scope::HISTORY_OPERATION
                                        || request.operation == "orchestration.invoke"
                                        || request.operation == pull_requests::review::ANSWER)))
                                && agent_process::peer_of(reader.get_ref()).as_ref() == Some(peer)
                        });
                        let via_gateway_peer = opened
                            .as_ref()
                            .is_some_and(|program| program.is_gateway_peer());
                        let commitment_via_gateway = commitment_mutation && via_gateway_peer;
                        let scope_via_gateway = request.operation == agent_scope::PUT_OPERATION
                            && (via_gateway_peer
                                || request
                                    .expected
                                    .required_capabilities
                                    .iter()
                                    .any(|cap| cap == "backend.transport.ssh_gateway"));
                        let reservation_via_gateway = reservation_peer_op && via_gateway_peer;
                        let app_writer = opened
                            .as_ref()
                            .filter(|program| {
                                alone
                                    && request.operation == apps::CHECK_WRITE
                                    && apps::signed_desktop(reader.get_ref(), Some(program))
                                        .is_some()
                            })
                            .cloned();
                        // Once more, right before it acts.
                        let still = kept.map(|capability| {
                            person_request::still_the_app(&state, &reader, &caller, capability)
                        });
                        // Note whether a personal-workspace command arrived
                        // directly from the verified Dure desktop app (never
                        // from what the request claims, and never over SSH
                        // gateway, #5695).
                        let verified_desktop = request.operation
                            == phone_hub::personal_ops::COMMAND
                            && state.is_mutation_authority()
                            && !request
                                .expected
                                .required_capabilities
                                .iter()
                                .any(|cap| cap == "backend.transport.ssh_gateway")
                            && {
                                let same_peer = caller.peer.filter(|peer| {
                                    agent_process::peer_of(reader.get_ref()).as_ref() == Some(*peer)
                                });
                                matches!(
                                    agent_process::check_local_desktop_peer(
                                        &state,
                                        reader.get_ref(),
                                        caller.opened,
                                        same_peer,
                                    ),
                                    Ok(true)
                                )
                            };
                        let outcome =
                            request_execution::execute(policy, permit, gone, async move {
                                if let Some(still) = still {
                                    still?;
                                    return boxed_operation(|| {
                                        serve_the_person(&dispatch_state, &request)
                                    })
                                    .await;
                                }
                                if request.operation == pull_requests::review::ANSWER {
                                    return boxed_operation(|| {
                                        pull_requests::review::dispatch(
                                            &dispatch_state,
                                            &request,
                                            peer.as_ref(),
                                        )
                                    })
                                    .await;
                                }
                                if request.operation == apps::CHECK_WRITE {
                                    return apps::check_write(
                                        &dispatch_state,
                                        app_writer.as_ref(),
                                        request,
                                    )
                                    .await;
                                }
                                if mail {
                                    return apps::dispatch(&dispatch_state, peer.as_ref(), request)
                                        .await;
                                }
                                if let Some(body) = secret_body {
                                    if !serve_secret {
                                        return Err("backend_operation_unsupported".into());
                                    }
                                    return phone_hub::personal_secret::dispatch(
                                        &dispatch_state,
                                        peer.as_ref(),
                                        &body.0,
                                        &request.request_id,
                                        &request.expected.required_capabilities,
                                    )
                                    .await;
                                }
                                if commitment_mutation {
                                    return boxed_operation(|| {
                                        commitments::invoke(
                                            &dispatch_state,
                                            &request.operation,
                                            &request.body,
                                            peer.as_ref(),
                                            commitment_via_gateway,
                                        )
                                    })
                                    .await;
                                }
                                if let Some(body) = redaction_body {
                                    return if request.operation == project_redaction::UPDATE {
                                        if !alone {
                                            return Err(BackendDispatchError::terminal(
                                                "project_redaction_person_only",
                                            )
                                            .with_message(
                                                "project_redaction.update requires a dedicated one-request connection.",
                                            ));
                                        }
                                        let caller_peer =
                                            project_redaction::CallerPeer::from_socket(
                                                peer.as_ref(),
                                            );
                                        boxed_operation(|| {
                                            project_redaction::update(
                                                &dispatch_state,
                                                &body.0,
                                                caller_peer,
                                            )
                                        })
                                        .await
                                    } else {
                                        boxed_operation(|| {
                                            project_redaction::apply(&dispatch_state, &body.0)
                                        })
                                        .await
                                    };
                                }
                                if request.operation == phone_hub::personal_ops::COMMAND {
                                    return boxed_operation(|| {
                                        phone_hub::personal_ops::dispatch_from_connection(
                                            &dispatch_state,
                                            &request.operation,
                                            &request.body,
                                            verified_desktop,
                                        )
                                    })
                                    .await;
                                }
                                if request.operation == agent_scope::PUT_OPERATION {
                                    return boxed_operation(|| {
                                        agent_scope::invoke(
                                            &dispatch_state,
                                            &request.operation,
                                            &request.body,
                                            dure_app::AgentScopeWriterV1::Person,
                                            peer.as_ref(),
                                            scope_via_gateway,
                                        )
                                    })
                                    .await;
                                }
                                if reservation_peer_op {
                                    return boxed_operation(|| {
                                        resource_reservation::invoke(
                                            &dispatch_state,
                                            &request.operation,
                                            &request.body,
                                            &request.expected.required_capabilities,
                                            peer.as_ref(),
                                            reservation_via_gateway,
                                        )
                                    })
                                    .await;
                                }
                                dispatch_authorized(
                                    &dispatch_state,
                                    authority,
                                    &request,
                                    peer.as_ref(),
                                )
                                .await
                            })
                            .await;
                        execution_result(&request_operation, started.elapsed(), outcome)
                    }
                };
                if let Some(asked) = asked {
                    asked.answered(&state, &dispatched);
                }
                backend_request_response(&state.descriptor, &request_id, dispatched)
            }
            Err(code) => json!({
                "schemaVersion": 1,
                "apiVersion": BACKEND_PROTOCOL_API,
                "kind": BACKEND_ERROR_KIND,
                "requestId": request_id,
                "backend": backend_observation(&state.descriptor),
                "error": { "code": code, "message": "backend request rejected" },
            }),
        };
        let should_shutdown =
            request_operation == "backend.shutdown" && response["kind"] == BACKEND_RESPONSE_KIND;
        let mut answered = response;
        let mut guarded;
        let mut ordinary;
        let response = if secret || mail {
            let answer = Wiped::new(std::mem::take(&mut answered));
            guarded = WipedBytes::encode(&answer.0, dure_backend_client::MAX_RESPONSE_BYTES)?;
            &mut guarded.0
        } else {
            ordinary = serde_json::to_vec(&answered)?;
            &mut ordinary
        };
        if request_persistent {
            response.push(b'\n');
        }
        let stream = reader.get_mut();
        let written = timeout(REQUEST_IO_TIMEOUT, async {
            stream.write_all(response).await?;
            if request_persistent {
                stream.flush().await
            } else {
                stream.shutdown().await
            }
        })
        .await;
        written
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "backend response timed out"))??;
        if should_shutdown {
            replacement::handover::wait_until_read(&mut reader, &answered).await;
            state.shutdown.notify_one();
            return Ok(());
        }
        if !request_persistent {
            return Ok(());
        }
        persistent = true;
    }
}

pub async fn preflight(
    options: &ServeOptions,
) -> Result<ControlPlanePreflightV1, ControlPlaneError> {
    if !options.home.is_absolute() {
        return Err(ControlPlaneError::Invalid("DURE_HOME must be absolute"));
    }
    let hmux_identity = resolve_hmux_toolchain_identity(
        &options.hmux_bin,
        &options.hmux_runtime_bin,
        &options.hmux_discovery_root,
    )?;
    let root = options.home.join("backend");
    match fs::symlink_metadata(&root) {
        Ok(_) => {
            assert_owner_directory(&root)?;
            SqliteDomainStore::preflight(root.join("application-state.sqlite3"))
                .await
                .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(ControlPlanePreflightV1 {
        schema_version: 1,
        kind: "dure.control_plane.preflight",
        build_id: control_plane_build_id(),
        descriptor_schema_version: SERVICE_DESCRIPTOR_SCHEMA_VERSION,
        hmux_identity,
    })
}

#[cfg(test)]
mod service_fixture;
#[cfg(test)]
use service_fixture::control_plane_capabilities;
#[cfg(test)]
mod workflow_tests;
