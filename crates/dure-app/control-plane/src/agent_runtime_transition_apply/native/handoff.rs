//! A native switch hands its conversation's Hmux writer claim straight from
//! its source session to its target create (hebbianai/dure#2381). Before the
//! source stops, the source's claim names the exact create the target will
//! send, so once the source stops, nothing but that create can take the
//! conversation, and every other create is told which Agent's switch holds it.
//! A handoff lives only while its switch still needs it: it ends when the
//! switch ends in any way, and at backend start for switches that are finished
//! or gone. Each handoff records the backend that wrote it, and a backend
//! ends only its own: several backends may share one discovery root. A switch
//! whose target waits for a wake (a hibernation) hands nothing over. Hmux keeps a handoff only when its runtime lists the handoff
//! capability; otherwise the switch goes on as before.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use dure_app::{
    AgentIdV1, AgentInteractionProfileV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionStateV1, AgentRuntimeTransitionStore,
    WorkflowSessionLaunchRequestV1,
};
use hmux_client::recovery_journal::managed_create_ledger::{
    ConversationWriterHandoffRelease, ConversationWriterSession,
    pending_conversation_writer_handoffs, prepare_conversation_writer_handoff,
    release_conversation_writer_handoff,
};
use hmux_client::{
    MANAGED_CONVERSATION_WRITER_HANDOFF_CAPABILITY, ManagedCreateReconcileRequest,
    PresentationCheckpointPredecessor, ProviderStateEnvironment,
};
use tokio::io::AsyncReadExt;

use super::{ServiceState, store_error, target_attempt_operation_id, target_identity};

const BUILD_INFO_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BUILD_INFO_BYTES: u64 = 64 * 1024;

/// Whether this switch hands its conversation over at all: a native source
/// and target on a recorded conversation, a target that starts now rather
/// than at a later wake, and a runtime that keeps a handoff.
pub(super) async fn applies(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> bool {
    matches!(
        transition.intent.source_authority,
        AgentRuntimeBindingAuthorityV1::NativeCli { .. }
    ) && transition.intent.target_interaction_profile == AgentInteractionProfileV1::NativeCli
        && transition
            .intent
            .provider_conversation_ref
            .as_option()
            .is_some()
        && !transition.target_is_deferred()
        && runtime_hands_off(state).await
}

/// Hand the switch's source conversation to the exact create `launch` sends.
/// Nothing here fails the switch: a request the launcher would refuse, a
/// conversation another session already holds, or a ledger Hmux can't read
/// leaves the switch as it was before handoffs, and its target's own create
/// then meets the same answer.
pub(super) async fn prepare(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    launch: &WorkflowSessionLaunchRequestV1,
    environment: &ProviderStateEnvironment,
    presentation_predecessor: Option<&PresentationCheckpointPredecessor>,
) {
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } =
        &transition.intent.source_authority
    else {
        return;
    };
    if launch.provider_conversation_ref.is_none() || !applies(state, transition).await {
        return;
    }
    let Ok(request) = crate::workflow_launch::managed_create_request(
        launch,
        environment.clone(),
        presentation_predecessor.cloned(),
    ) else {
        return;
    };
    let Ok(source) = ConversationWriterSession::new(
        &authority.runtime_workspace_id,
        &authority.binding.session_id,
    ) else {
        return;
    };
    let holder = transition.intent.source.agent_id.as_str().to_owned();
    let preparer = preparer(state);
    let root = state.hmux_identity.discovery_root.clone();
    let prepared = tokio::task::spawn_blocking(move || {
        prepare_conversation_writer_handoff(&root, &source, &request, &holder, &preparer)
    })
    .await;
    if let Ok(Err(error)) = prepared {
        tracing::info!(error = %error, "a runtime switch goes on without a conversation handoff");
    }
}

/// End every handoff this backend wrote that its switches no longer need: the
/// switch ended in any way, its target waits for a wake, or it no longer
/// exists, such as a removed Agent's. `agent` limits the pass to one Agent's
/// handoffs. Another backend's handoffs on the same discovery root are its own
/// to end.
pub(crate) async fn release_unused(
    state: &ServiceState,
    agent: Option<&AgentIdV1>,
) -> Result<usize, String> {
    let root = state.hmux_identity.discovery_root.clone();
    let pending = tokio::task::spawn_blocking(move || pending_conversation_writer_handoffs(&root))
        .await
        .map_err(|_| "agent_runtime_handoff_worker_failed".to_string())??;
    let mut released = 0;
    let mut failure = None;
    let ours = preparer(state);
    for handoff in pending {
        if handoff.preparer != ours {
            continue;
        }
        let holder = AgentIdV1::new(handoff.holder.clone()).ok();
        if let Some(agent) = agent
            && holder.as_ref() != Some(agent)
        {
            continue;
        }
        if let Some(holder) = &holder
            && state
                .store
                .active_agent_runtime_transition(holder)
                .await
                .map_err(store_error)?
                .is_some_and(|transition| still_needs(&transition, &handoff.target))
        {
            continue;
        }
        let root = state.hmux_identity.discovery_root.clone();
        match tokio::task::spawn_blocking(move || {
            release_conversation_writer_handoff(
                &root,
                &handoff.conversation,
                ConversationWriterHandoffRelease::Target(&handoff.target),
            )
        })
        .await
        .map_err(|_| "agent_runtime_handoff_worker_failed".to_string())?
        {
            Ok(true) => released += 1,
            Ok(false) => {}
            Err(error) => failure = Some(error),
        }
    }
    failure.map_or(Ok(released), Err)
}

/// This backend, as the handoffs it writes name it: its store, which alone
/// knows whether a handoff's switch still needs it, by a digest of where the
/// store lives. It stays the same across restarts.
fn preparer(state: &ServiceState) -> String {
    use sha2::{Digest, Sha256};
    let path = state.store.database_path();
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let digest = Sha256::digest(path.as_os_str().as_encoded_bytes());
    let hex: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("dure-backend-store-{hex}")
}

/// Whether `transition` still waits to start the exact create `target` now.
fn still_needs(
    transition: &AgentRuntimeTransitionRecordV1,
    target: &ManagedCreateReconcileRequest,
) -> bool {
    let identity = target_identity(target_attempt_operation_id(transition));
    matches!(
        transition.state,
        AgentRuntimeTransitionStateV1::Admitted | AgentRuntimeTransitionStateV1::SourceStopped
    ) && !transition.target_is_deferred()
        && identity.session_id == target.session_id()
        && identity.launch_idempotency_key == target.idempotency_key()
}

/// Whether the pinned Hmux runtime keeps a writer handoff. Its answer is kept
/// per runtime build. A runtime whose file changed since the backend pinned it,
/// an older one, or one that doesn't answer keeps today's path.
async fn runtime_hands_off(state: &ServiceState) -> bool {
    static ANSWERS: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    let identity = &state.hmux_identity;
    if !crate::hmux_toolchain_metadata_matches(identity).unwrap_or(false) {
        return false;
    }
    let answers = ANSWERS.get_or_init(Mutex::default);
    if let Some(known) = answers
        .lock()
        .ok()
        .and_then(|answers| answers.get(&identity.runtime_executable_sha256).copied())
    {
        return known;
    }
    let listed = runtime_lists_handoff(&identity.runtime_executable_path).await;
    if let Some(listed) = listed
        && let Ok(mut answers) = answers.lock()
    {
        answers.insert(identity.runtime_executable_sha256.clone(), listed);
    }
    listed.unwrap_or(false)
}

/// What the runtime's build info says, or `None` when it didn't answer.
async fn runtime_lists_handoff(runtime: &std::path::Path) -> Option<bool> {
    let mut command = tokio::process::Command::new(runtime);
    command
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .arg("hmux-build-info");
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let bytes = tokio::time::timeout(BUILD_INFO_TIMEOUT, async {
        let mut bytes = Vec::new();
        (&mut stdout)
            .take(MAX_BUILD_INFO_BYTES)
            .read_to_end(&mut bytes)
            .await
            .ok()?;
        child.wait().await.ok()?.success().then_some(bytes)
    })
    .await
    .ok()??;
    let info = serde_json::from_slice::<serde_json::Value>(&bytes).ok()?;
    Some(
        info.get("capabilities")
            .and_then(|capabilities| capabilities.as_array())
            .is_some_and(|capabilities| {
                capabilities
                    .iter()
                    .any(|capability| capability == MANAGED_CONVERSATION_WRITER_HANDOFF_CAPABILITY)
            }),
    )
}
