use hmux_client::recovery_journal::managed_create_ledger::{
    self, ConversationContinuationClaim,
};
use hmux_host::local_discovery::{ManifestCommon, SessionClass};
use hmux_runtime_contract::ProviderConversationIdentitySeed;
use std::path::Path;

/// The Host accepted that its provider continued into `continued`. A managed
/// generation becomes that conversation's writer in the create ledger too, so
/// no other create starts a second writer of it. The claim is an extra fence:
/// failing to record it never fails the report, and the reason is returned for
/// the platform's runtime log.
pub(crate) fn record(
    discovery_root: &Path,
    common: &ManifestCommon,
    continued: &ProviderConversationIdentitySeed,
) -> Option<String> {
    if common.session_class != SessionClass::Managed {
        return None;
    }
    match managed_create_ledger::claim_continued_conversation(
        discovery_root,
        &common.lifetime.workspace_id,
        &common.lifetime.session_id,
        continued,
    ) {
        Ok(ConversationContinuationClaim::HeldByAnother {
            workspace_id,
            session_id,
        }) => Some(format!(
            "continued conversation writer is held by session {session_id} in workspace {workspace_id}"
        )),
        Ok(_) => None,
        Err(error) => Some(format!(
            "continued conversation writer claim is degraded: {error}"
        )),
    }
}
