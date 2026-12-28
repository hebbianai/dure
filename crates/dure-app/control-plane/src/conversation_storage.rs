//! Control-plane snapshot persistence and live Hmux protection for provider
//! conversation storage (#4898).
//!
//! Provider folder layout, retention readers, and metadata-only measurement
//! live in `dure_provider_profile::conversation_storage`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub(crate) use dure_provider_profile::conversation_storage::{
    ConversationInventory, ConversationProjectRoot, ConversationRemovalSummaryV1,
    ConversationRoots, ConversationStorageSnapshotV1, OLD_CONVERSATION_CUTOFF_DAYS,
    ProviderRetentionSettingsV1, RemovalProtection, collect_project_old_conversations,
    filter_snapshot_for_project, measure_conversations, read_retention,
    remove_conversation_bundles,
};

use crate::{ControlPlaneError, ServiceState, now_ms};

const SNAPSHOT_FILE: &str = "conversation-storage-v1.json";
const MAX_SNAPSHOT_BYTES: u64 = 256 * 1024;

/// Collects live local Hmux conversation IDs and any providers with an
/// uninspected Ready session so deletion fails closed rather than treating an
/// unreachable runtime as exited.
pub(crate) fn live_hmux_protection(discovery_root: &Path) -> Result<RemovalProtection, String> {
    if !discovery_root.exists() {
        return Ok(RemovalProtection::default());
    }
    let catalog = hmux_client::LocalSessionCatalog::new(discovery_root);
    let descriptors = catalog
        .list()
        .map_err(|error| format!("live Hmux sessions could not be read: {error}"))?;
    let ready: Vec<_> = descriptors
        .into_iter()
        .filter(|descriptor| descriptor.lifecycle == hmux_client::SessionLifecycle::Ready)
        .collect();
    if ready.is_empty() {
        return Ok(RemovalProtection::default());
    }
    let inspections =
        hmux_client::inspect_local_sessions(&catalog, ready, 4, std::time::Duration::from_secs(2));
    let mut protection = RemovalProtection::default();
    for inspection in inspections {
        let provider = inspection.descriptor.provider_id.trim();
        if let Some(identity) = inspection.provider_conversation_identity {
            if !provider.is_empty() && !identity.conversation_id.is_empty() {
                protection
                    .conversations
                    .insert((provider.to_owned(), identity.conversation_id));
            }
        } else if !matches!(
            inspection.health,
            hmux_client::SessionHealth::Healthy
                | hmux_client::SessionHealth::Exited
                | hmux_client::SessionHealth::StaleTransport
        ) {
            if !provider.is_empty() {
                protection.uninspected_providers.insert(provider.to_owned());
            } else {
                protection.protect_all = true;
            }
        }
    }
    Ok(protection)
}

/// Best-effort live Hmux conversations for read-only measurement.
pub(crate) fn live_hmux_conversations(discovery_root: &Path) -> BTreeSet<(String, String)> {
    live_hmux_protection(discovery_root)
        .map(|protection| protection.conversations)
        .unwrap_or_default()
}

fn snapshot_path(state: &ServiceState) -> Option<PathBuf> {
    Some(
        state
            .canonical_descriptor_path
            .parent()?
            .join(SNAPSHOT_FILE),
    )
}

pub(crate) fn load_snapshot(state: &ServiceState) -> Option<ConversationStorageSnapshotV1> {
    let source =
        crate::private_record::read_bounded(&snapshot_path(state)?, MAX_SNAPSHOT_BYTES).ok()??;
    let snapshot: ConversationStorageSnapshotV1 = serde_json::from_slice(&source).ok()?;
    (snapshot.schema_version == 1).then_some(snapshot)
}

fn write_snapshot(
    state: &ServiceState,
    snapshot: &ConversationStorageSnapshotV1,
    replace_with_partial: bool,
) -> Result<(), ControlPlaneError> {
    let Some(path) = snapshot_path(state) else {
        return Ok(());
    };
    let Some(root) = path.parent() else {
        return Ok(());
    };
    let encoded = serde_json::to_vec(snapshot)
        .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
    if encoded.len() as u64 >= MAX_SNAPSHOT_BYTES {
        return Ok(());
    }
    crate::service_lifecycle::with_descriptor_transition(root, |_| {
        if !state.is_mutation_authority() {
            return Ok(());
        }
        if !replace_with_partial
            && snapshot.stopped_early
            && load_snapshot(state).is_some_and(|existing| !existing.stopped_early)
        {
            return Ok(());
        }
        crate::private_record::write(&path, snapshot)
    })
}

pub(crate) fn save_snapshot(
    state: &ServiceState,
    snapshot: &ConversationStorageSnapshotV1,
) -> Result<(), ControlPlaneError> {
    write_snapshot(state, snapshot, false)
}

pub(crate) fn save_snapshot_after_removal(
    state: &ServiceState,
    snapshot: &ConversationStorageSnapshotV1,
    removed_any: bool,
) -> Result<(), ControlPlaneError> {
    write_snapshot(state, snapshot, removed_any)
}

pub(crate) fn current_wall_ms() -> Result<i64, crate::BackendDispatchError> {
    now_ms().map_err(|_| crate::BackendDispatchError::from("backend_clock_invalid"))
}
