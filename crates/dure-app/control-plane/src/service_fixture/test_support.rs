//! The disposable backend used by integration programs. Its launcher, store
//! and request validation are the same ones exercised by the library tests.

use super::*;

pub use super::SourceLaunchAuthorityFixture;
pub use super::launch::{FakeLauncher, LaunchOutcome};
pub use super::prompt::{ActivityOutcome, DeliveryOutcome, FakePromptDeliverer};
pub use super::rehost::{
    NativeTransitionFixture, generation_json, runtime_transition_target_authority,
    write_hmux_rehost_evidence,
};
pub use super::requests::{existing_session_run_body, receipt, request};

pub struct Service(ServiceState);

impl Service {
    pub fn store(&self) -> &SqliteDomainStore {
        &self.0.store
    }
}

pub async fn fixture(
    outcomes: Vec<LaunchOutcome>,
) -> (TempDir, Service, FakeLauncher, FakePromptDeliverer) {
    let (root, state, launcher, deliverer) = super::fixture(outcomes).await;
    (root, Service(state), launcher, deliverer)
}

pub async fn fixture_with_source_launch_authority(
    outcomes: Vec<LaunchOutcome>,
    deliveries: Vec<DeliveryOutcome>,
    activity: Vec<ActivityOutcome>,
    permission_mode: HmuxPermissionMode,
    terminal_epoch: &str,
    source: SourceLaunchAuthorityFixture,
) -> (TempDir, Service, FakeLauncher, FakePromptDeliverer) {
    let (root, state, launcher, deliverer, _) = super::fixture_with_source_launch_authority(
        outcomes,
        deliveries,
        activity,
        permission_mode,
        terminal_epoch,
        source,
    )
    .await;
    (root, Service(state), launcher, deliverer)
}

pub async fn delegate_once(
    state: &Service,
    body: DelegateOnceRequestV1,
) -> Result<Value, impl std::fmt::Debug> {
    crate::delegate_once(&state.0, body).await
}

pub async fn invoke_orchestration(
    state: &Service,
    request_id: &str,
    method: &str,
    body: Value,
) -> Value {
    invoke_fixture_orchestration(&state.0, request_id, method, body).await
}

pub async fn try_invoke_orchestration(
    state: &Service,
    request_id: &str,
    method: &str,
    body: Value,
) -> Result<Value, String> {
    let request = orchestration_backend_request(&state.0, request_id, method, body);
    dispatch(&state.0, &request)
        .await
        .map_err(|error| error.code)
}

pub async fn bind_fixture_worker_context(state: &Service, active: &DelegateOnceReceiptV1) -> Value {
    super::bind_fixture_worker_context(&state.0, active).await
}

pub async fn resume_native(state: &Service, body: Value) -> Result<Value, impl std::fmt::Debug> {
    dispatch(&state.0, &rehost::native_resume_request(&state.0, body)).await
}

pub async fn inspect_runtime(
    state: &Service,
    agent_id: AgentIdV1,
) -> Result<impl Serialize, String> {
    agent_runtime_transition_apply::inspect(
        &state.0,
        agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 {
            schema_version: 1,
            agent_id,
        },
    )
    .await
}

pub async fn exact_hmux_rehost_operation_id(
    state: &Service,
    source: &WorkflowSessionGenerationV1,
    target: &WorkflowSessionGenerationV1,
) -> Result<String, impl std::fmt::Debug> {
    crate::exact_hmux_rehost_operation_id(&state.0, source, target, None).await
}

pub fn complete_fixture_managed_create(
    state: &Service,
    session: &WorkflowSessionGenerationV1,
    launch_idempotency_key: &str,
) {
    super::complete_fixture_managed_create(&state.0, session, launch_idempotency_key)
}

pub fn write_ready_hmux_session(
    state: &Service,
    session: &WorkflowSessionGenerationV1,
    conversation_id: &str,
) {
    rehost::write_ready_hmux_session(&state.0, session, conversation_id)
}

pub async fn assert_rehost_state_rejected(state: &Service, agent_id: &str) {
    rehost::assert_rehost_state_rejected(&state.0, agent_id).await
}

pub async fn initialize_structured_agent(
    state: &Service,
    agent_id: &str,
) -> (AgentRuntimeSelectionV1, AgentInteractionBindingV1) {
    rehost::initialize_structured_agent(&state.0, agent_id).await
}

pub async fn stop_native_runtime(
    state: &Service,
    agent_id: &AgentIdV1,
    operation: &str,
) -> (AgentRuntimeSelectionV1, OperationIdV1) {
    rehost::stop_native_runtime(&state.0, agent_id, operation).await
}

pub async fn start_native_runtime_transition(
    state: &Service,
    source: &AgentRuntimeSelectionV1,
    source_authority: &AgentCheckpointBindingAuthorityV1,
    fixture: NativeTransitionFixture<'_>,
) -> (
    AgentRuntimeTransitionRecordV1,
    AgentCheckpointBindingAuthorityV1,
    WorkflowSessionGenerationV1,
) {
    rehost::start_native_runtime_transition(&state.0, source, source_authority, fixture).await
}

pub async fn commit_native_runtime_transition(
    state: &Service,
    source: &AgentRuntimeSelectionV1,
    source_authority: &AgentCheckpointBindingAuthorityV1,
    fixture: NativeTransitionFixture<'_>,
) -> (
    AgentRuntimeSelectionV1,
    AgentCheckpointBindingAuthorityV1,
    WorkflowSessionGenerationV1,
) {
    rehost::commit_native_runtime_transition(&state.0, source, source_authority, fixture).await
}
