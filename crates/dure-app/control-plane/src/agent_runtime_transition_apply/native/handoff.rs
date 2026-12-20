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
//!
//! A source can run on a conversation another session holds: one that
//! continued into it (Claude's `/clear`) after that session took it, or one
//! started before Hmux kept writer claims. Its handoff then finds that owner,
//! and the switch looks once more before its source stops (hebbianai/dure#2880).

use dure_app::{
    AgentIdV1, AgentInteractionProfileV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionStateV1, AgentRuntimeTransitionStore,
    WorkflowSessionLaunchRequestV1,
};
use hmux_client::recovery_journal::managed_create_ledger::{
    ConversationWriterHandoffRelease, ConversationWriterSession, ManagedCreateAdmissionError,
    conversation_writer_holder, pending_conversation_writer_handoffs,
    prepare_conversation_writer_handoff, release_conversation_writer_handoff,
};
use hmux_client::{
    MANAGED_CONVERSATION_WRITER_HANDOFF_CAPABILITY, ManagedCreateReconcileRequest,
    ManagedCreateRequest, PresentationCheckpointPredecessor, ProviderStateEnvironment,
};
use hmux_runtime_contract::MANAGED_CONVERSATION_WRITER_CONFLICT_CODE;

use super::{ServiceState, store_error, target_attempt_operation_id, target_identity};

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
        && crate::hmux_build_info::pinned(state)
            .await
            .is_some_and(|info| info.lists(MANAGED_CONVERSATION_WRITER_HANDOFF_CAPABILITY))
}

/// Another session that holds the conversation a switch's target would
/// resume, so Hmux would refuse that target's create.
pub(super) enum OtherWriter {
    /// A session other than the switch's source and target holds it now.
    Holds(ManagedCreateReconcileRequest),
    /// Preparing found another owner, and the look again could not tell
    /// whether it still holds it: it may not have exited.
    Unknown(String),
}

impl OtherWriter {
    /// The reason a source kept for it gives: a confirmed holder, or one that
    /// may still hold the conversation.
    pub(super) fn reason(&self) -> &'static str {
        match self {
            Self::Holds(_) => MANAGED_CONVERSATION_WRITER_CONFLICT_CODE,
            Self::Unknown(_) => CONVERSATION_WRITER_UNKNOWN_CODE,
        }
    }
}

/// Why a switch kept its source when it could not tell whether another
/// session still holds the conversation. The clients' list,
/// `cli/lib/contracts/conversation-writer-reasons.mjs`, names both reasons,
/// and a test keeps it equal.
const CONVERSATION_WRITER_UNKNOWN_CODE: &str = "agent_runtime_conversation_writer_unknown";

/// Hand the switch's source conversation to the exact create `launch` sends.
/// Nothing here fails the switch: a request the launcher would refuse, or a
/// ledger Hmux can't read, leaves the switch as it was before handoffs, and
/// its target's own create then meets the same answer. A conversation another
/// session holds is looked up once more, and a holder found is returned.
pub(super) async fn prepare(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
    launch: &WorkflowSessionLaunchRequestV1,
    environment: &ProviderStateEnvironment,
    presentation_predecessor: Option<&PresentationCheckpointPredecessor>,
) -> Option<OtherWriter> {
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } =
        &transition.intent.source_authority
    else {
        return None;
    };
    if launch.provider_conversation_ref.is_none() || !applies(state, transition).await {
        return None;
    }
    let request = crate::workflow_launch::managed_create_request(
        launch,
        environment.clone(),
        presentation_predecessor.cloned(),
    )
    .ok()?;
    let source = ConversationWriterSession::new(
        &authority.runtime_workspace_id,
        &authority.binding.session_id,
    )
    .ok()?;
    let holder = transition.intent.source.agent_id.as_str().to_owned();
    let preparer = preparer(state);
    let root = state.hmux_identity.discovery_root.clone();
    tokio::task::spawn_blocking(move || {
        match prepare_conversation_writer_handoff(&root, &source, &request, &holder, &preparer) {
            Ok(_) => None,
            Err(ManagedCreateAdmissionError::ConversationWriterConflict { .. }) => {
                other_writer(&root, &source, &request)
            }
            Err(error) => {
                tracing::info!(error = %error, "a runtime switch goes on without a conversation handoff");
                None
            }
        }
    })
    .await
    .ok()
    .flatten()
}

/// The session, other than `source` and the create `target`, that holds
/// `target`'s conversation now. Hmux's holder check repeats what every
/// create's admission does, so an owner that exited since the handoff found it
/// holds nothing, unless it handed the conversation on. A lookup that fails
/// cannot show that it exited.
fn other_writer(
    root: &std::path::Path,
    source: &ConversationWriterSession,
    target: &ManagedCreateRequest,
) -> Option<OtherWriter> {
    let conversation = target.conversation_identity()?;
    let found = ManagedCreateReconcileRequest::new(
        target.idempotency_key(),
        target.session_id(),
        target.workspace_id(),
    )
    .map_err(|error| error.to_string())
    .and_then(|target| conversation_writer_holder(root, conversation, &[&target]));
    match found {
        // The ledger names one create per session, and the source's own
        // create key is not in its binding.
        Ok(holder) => holder
            .filter(|holder| {
                holder.workspace_id() != source.workspace_id()
                    || holder.session_id() != source.session_id()
            })
            .map(OtherWriter::Holds),
        Err(error) => Some(OtherWriter::Unknown(error)),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The backend keeps a source for another session's hold with these
    /// codes, and the CLI words exactly the ones its list names (#2880).
    #[test]
    fn writer_reasons_are_the_clients_list() {
        let module =
            include_str!("../../../../../../cli/lib/contracts/conversation-writer-reasons.mjs");
        let list = module
            .split_once("CONVERSATION_WRITER_REASONS = Object.freeze([")
            .and_then(|(_, rest)| rest.split_once("]);"))
            .expect("the list the CLI reads")
            .0;
        let listed: Vec<&str> = list.split('"').skip(1).step_by(2).collect();
        let holder = ManagedCreateReconcileRequest::new("create-1", "session-1", "workspace-1")
            .expect("a valid create identity");
        let reasons = [
            OtherWriter::Holds(holder).reason(),
            OtherWriter::Unknown("unreadable".into()).reason(),
        ];
        assert_eq!(reasons.as_slice(), listed.as_slice());
    }
}
