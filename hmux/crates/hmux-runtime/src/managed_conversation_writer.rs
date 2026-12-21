use crate::agent_state_report::ObservedConversation;
use hmux_client::recovery_journal::managed_create_ledger::{
    self, ConversationContinuationClaim,
};
use hmux_host::local_discovery::{ManifestCommon, SessionClass};
use std::path::Path;

/// The Host accepted the conversation its provider writes: the first one it
/// named, or one it continued into. A managed generation becomes that
/// conversation's writer in the create ledger too, so no other create starts a
/// second writer of it, and a session whose create named none can later be
/// ordered against a newer one. The claim is an extra fence: failing to record
/// it never fails the report, and the reason is returned for the platform's
/// runtime log.
pub(crate) fn record(
    discovery_root: &Path,
    common: &ManifestCommon,
    observed: &ObservedConversation,
) -> Option<String> {
    if common.session_class != SessionClass::Managed {
        return None;
    }
    let claim = if observed.continued {
        managed_create_ledger::claim_continued_conversation
    } else {
        managed_create_ledger::claim_first_observed_conversation
    };
    match claim(
        discovery_root,
        &common.lifetime.workspace_id,
        &common.lifetime.session_id,
        &observed.identity,
    ) {
        Ok(ConversationContinuationClaim::HeldByAnother {
            workspace_id,
            session_id,
        }) => Some(format!(
            "conversation writer is held by session {session_id} in workspace {workspace_id}"
        )),
        Ok(_) => None,
        Err(error) => Some(format!("conversation writer claim is degraded: {error}")),
    }
}
