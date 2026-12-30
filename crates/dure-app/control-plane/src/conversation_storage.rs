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
    ProviderRetentionSettingsV1, RemovalProtection, RemovalSession,
    collect_project_old_conversations, ended_within_cutoff, filter_snapshot_for_project,
    is_removable_conversation_provider, live_claude_session_protection, measure_conversations,
    old_conversation_cutoff_secs, read_retention, remove_conversation_batch,
};

use dure_app::AgentIdV1;

use crate::{BackendDispatchError, ControlPlaneError, ServiceState, now_ms};

async fn attach_managed_children(
    state: &ServiceState,
    mut inventory: dure_app_sqlite::ConversationStorageInventoryV1,
) -> dure_app_sqlite::ConversationStorageInventoryV1 {
    let candidates: Vec<(String, Vec<(String, String)>)> = inventory
        .unprotected_agent_conversations
        .iter()
        .map(|(agent_id, conversations)| (agent_id.clone(), conversations.clone()))
        .collect();
    for (agent_id, conversations) in candidates {
        let manages_children = match AgentIdV1::new(agent_id) {
            Ok(parsed) => match crate::agent_runtime_stake::manages(state, &parsed).await {
                Ok(count) => count > 0,
                // Fail safe if a managed child's runtime state cannot be read.
                Err(_) => true,
            },
            // Fail safe if a stored agent identifier cannot be parsed.
            Err(_) => true,
        };
        if manages_children {
            inventory.protected_conversations.extend(conversations);
        }
    }
    inventory
}

/// Loads durable conversation attribution, stop times, and protection from
/// SQLite, adding the `agent_runtime_stake::manages` (active children) check
/// shared with `agent_lifecycle.rs` so measurement and removal agree (#4898).
pub(crate) async fn load_inventory(
    state: &ServiceState,
    failure_code: &'static str,
) -> Result<dure_app_sqlite::ConversationStorageInventoryV1, BackendDispatchError> {
    let inventory = state
        .store
        .conversation_storage_inventory()
        .await
        .map_err(|_| BackendDispatchError::from(failure_code))?;
    Ok(attach_managed_children(state, inventory).await)
}

/// Scoped mid-removal protection refresh limited to the remaining candidate
/// `(provider, conversation_id)` set (#4898).
pub(crate) async fn load_removal_inventory(
    state: &ServiceState,
    remaining_conversations: &BTreeSet<(String, String)>,
    failure_code: &'static str,
) -> Result<dure_app_sqlite::ConversationStorageInventoryV1, BackendDispatchError> {
    let inventory = state
        .store
        .conversation_storage_protection_for(remaining_conversations)
        .await
        .map_err(|_| BackendDispatchError::from(failure_code))?;
    Ok(attach_managed_children(state, inventory).await)
}

const SNAPSHOT_FILE: &str = "conversation-storage-v1.json";
const MAX_SNAPSHOT_BYTES: u64 = 256 * 1024;

/// Concrete provider identifiers whose conversation folders Dure measures and
/// can remove. Any other Hmux `descriptor.provider_id` (such as `"local-shell"`,
/// `"shell"`, or empty) can host any provider, so an uninspected live session
/// with such a descriptor fails closed across every provider.
fn is_known_conversation_provider(provider: &str) -> bool {
    matches!(
        provider,
        "claude" | "codex" | "antigravity" | "gemini" | "pi"
    )
}

fn process_is_proven_absent(process: &hmux_client::ProcessDescriptor) -> bool {
    matches!(
        hmux_client::probe_local_process_generation(process),
        Ok(hmux_client::LocalProcessGenerationStatus::Absent)
    )
}

struct ObservedHmuxSession<'a> {
    descriptor_provider: &'a str,
    health: hmux_client::SessionHealth,
    host_process: &'a hmux_client::ProcessDescriptor,
    provider_process: &'a hmux_client::ProcessDescriptor,
    identity: Option<(&'a str, &'a str)>,
}

fn classify_live_hmux_sessions<'a>(
    sessions: impl IntoIterator<Item = ObservedHmuxSession<'a>>,
    mut process_absent: impl FnMut(&hmux_client::ProcessDescriptor) -> bool,
) -> RemovalProtection {
    let mut protection = RemovalProtection::default();
    for session in sessions {
        let descriptor_provider = session.descriptor_provider.trim();
        let identity = session
            .identity
            .and_then(|(reported_provider, conversation_id)| {
                let id = conversation_id.trim();
                let reported = reported_provider.trim();
                let provider = if reported.is_empty() {
                    descriptor_provider
                } else {
                    reported
                };
                (!provider.is_empty() && !id.is_empty()).then_some((provider, id))
            });
        if let Some((provider, conversation_id)) = identity {
            protection
                .conversations
                .insert((provider.to_owned(), conversation_id.to_owned()));
            continue;
        }
        match session.health {
            hmux_client::SessionHealth::Exited => {}
            // A healthy provider session that has not yet reported a
            // conversation ID is genuinely running an agent of that provider:
            // mark the provider in use (NOT unverified). A plain shell with no
            // reported provider identity stays unprotected.
            hmux_client::SessionHealth::Healthy => {
                if is_known_conversation_provider(descriptor_provider) {
                    protection
                        .active_providers
                        .insert(descriptor_provider.to_owned());
                }
            }
            // `StaleTransport` covers non-timeout probe errors on live Hosts too,
            // so treat it as exited only when both recorded processes are proven
            // absent by the OS generation probe.
            hmux_client::SessionHealth::StaleTransport => {
                if !(process_absent(session.host_process)
                    && process_absent(session.provider_process))
                {
                    if is_known_conversation_provider(descriptor_provider) {
                        protection
                            .uninspected_providers
                            .insert(descriptor_provider.to_owned());
                    } else {
                        protection.protect_all = true;
                    }
                }
            }
            hmux_client::SessionHealth::Unprobed
            | hmux_client::SessionHealth::IncompatibleProtocol
            | hmux_client::SessionHealth::GenerationChanged => {
                if is_known_conversation_provider(descriptor_provider) {
                    protection
                        .uninspected_providers
                        .insert(descriptor_provider.to_owned());
                } else {
                    protection.protect_all = true;
                }
            }
        }
    }
    protection
}

/// Collects live local Hmux conversation IDs and any providers with an
/// uninspected Ready session so deletion fails closed rather than treating an
/// unreachable runtime as exited.
pub(crate) fn live_hmux_protection(discovery_root: &Path) -> Result<RemovalProtection, String> {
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
    Ok(classify_live_hmux_sessions(
        inspections.iter().map(|inspection| ObservedHmuxSession {
            descriptor_provider: &inspection.descriptor.provider_id,
            health: inspection.health,
            host_process: &inspection.descriptor.host_process,
            provider_process: &inspection.descriptor.provider_process,
            identity: inspection
                .provider_conversation_identity
                .as_deref()
                .map(|identity| {
                    (
                        identity.provider_id.as_str(),
                        identity.conversation_id.as_str(),
                    )
                }),
        }),
        process_is_proven_absent,
    ))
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
        // Never persist an empty stopped-early snapshot (0 files, 0 bytes):
        // after removal, drop any stale pre-removal snapshot so the next open
        // re-measures instead of serving a bogus empty cache for 24 hours.
        if snapshot.stopped_early && snapshot.file_count == 0 && snapshot.total_bytes == 0 {
            if replace_with_partial {
                let _ = std::fs::remove_file(&path);
            }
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

pub(crate) fn clear_snapshot(state: &ServiceState) {
    let Some(path) = snapshot_path(state) else {
        return;
    };
    let Some(root) = path.parent() else {
        return;
    };
    let _ = crate::service_lifecycle::with_descriptor_transition(root, |_| {
        if state.is_mutation_authority() {
            let _ = std::fs::remove_file(&path);
        }
        Ok(())
    });
}

pub(crate) fn current_wall_ms() -> Result<i64, crate::BackendDispatchError> {
    now_ms().map_err(|_| crate::BackendDispatchError::from("backend_clock_invalid"))
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;
    use hmux_client::{ProcessDescriptor, SessionHealth};

    fn proc_desc(pid: u32) -> ProcessDescriptor {
        ProcessDescriptor {
            process_id: pid,
            start_marker: "1".into(),
        }
    }

    #[test]
    fn live_hmux_classification_uses_reported_provider_and_fails_closed_on_shells_and_stale_live_hosts()
     {
        let live_host = proc_desc(100);
        let live_provider = proc_desc(101);
        let dead_host = proc_desc(200);
        let dead_provider = proc_desc(201);

        // 1. A shell session reporting a Claude conversation protects ("claude", id),
        //    not ("local-shell", id).
        let shell_with_claude = classify_live_hmux_sessions(
            [ObservedHmuxSession {
                descriptor_provider: "local-shell",
                health: SessionHealth::Healthy,
                host_process: &live_host,
                provider_process: &live_provider,
                identity: Some(("claude", "conv-in-shell")),
            }],
            |_| false,
        );
        assert!(shell_with_claude.is_protected("claude", "conv-in-shell"));
        assert!(!shell_with_claude.is_protected("claude", "other-conv"));
        assert!(!shell_with_claude.protect_all);

        // 2. An uninspected shell session fails closed across all providers.
        let uninspected_shell = classify_live_hmux_sessions(
            [ObservedHmuxSession {
                descriptor_provider: "local-shell",
                health: SessionHealth::Unprobed,
                host_process: &live_host,
                provider_process: &live_provider,
                identity: None,
            }],
            |_| false,
        );
        assert!(uninspected_shell.protect_all);
        assert!(uninspected_shell.is_protected("claude", "any"));
        assert!(uninspected_shell.is_protected("codex", "any"));

        // 3. An uninspected known provider blocks only that provider.
        let uninspected_codex = classify_live_hmux_sessions(
            [ObservedHmuxSession {
                descriptor_provider: "codex",
                health: SessionHealth::Unprobed,
                host_process: &live_host,
                provider_process: &live_provider,
                identity: None,
            }],
            |_| false,
        );
        assert!(!uninspected_codex.protect_all);
        assert!(uninspected_codex.is_protected("codex", "any"));
        assert!(!uninspected_codex.is_protected("claude", "any"));

        // 4. `StaleTransport` with a live/unproven process stays protected, while
        //    `StaleTransport` with both host and provider proven Absent does not block.
        let stale_live = classify_live_hmux_sessions(
            [ObservedHmuxSession {
                descriptor_provider: "claude",
                health: SessionHealth::StaleTransport,
                host_process: &live_host,
                provider_process: &live_provider,
                identity: None,
            }],
            |proc| proc.process_id >= 200,
        );
        assert!(stale_live.is_protected("claude", "any"));

        let stale_half_alive = classify_live_hmux_sessions(
            [ObservedHmuxSession {
                descriptor_provider: "claude",
                health: SessionHealth::StaleTransport,
                host_process: &dead_host,
                provider_process: &live_provider,
                identity: None,
            }],
            |proc| proc.process_id >= 200,
        );
        assert!(stale_half_alive.is_protected("claude", "any"));

        let stale_dead = classify_live_hmux_sessions(
            [ObservedHmuxSession {
                descriptor_provider: "claude",
                health: SessionHealth::StaleTransport,
                host_process: &dead_host,
                provider_process: &dead_provider,
                identity: None,
            }],
            |proc| proc.process_id >= 200,
        );
        assert!(!stale_dead.is_protected("claude", "any"));
        assert!(!stale_dead.protect_all);
    }

    #[test]
    fn live_hmux_protection_allows_absent_root_and_fails_closed_on_unreadable_root() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        let empty = live_hmux_protection(&missing).expect("missing discovery root is empty");
        assert!(!empty.protect_all);
        assert!(empty.conversations.is_empty());

        // A regular file where a discovery directory is expected fails closed.
        let not_a_dir = dir.path().join("not-a-directory");
        std::fs::write(&not_a_dir, b"blocked").unwrap();
        assert!(
            live_hmux_protection(&not_a_dir).is_err(),
            "unreadable discovery root must fail closed"
        );
    }

    #[test]
    fn healthy_provider_without_identity_protects_that_provider_while_plain_shell_does_not() {
        let host = proc_desc(100);
        let provider_proc = proc_desc(101);

        for provider in ["claude", "codex", "antigravity", "gemini", "pi"] {
            let protected = classify_live_hmux_sessions(
                [ObservedHmuxSession {
                    descriptor_provider: provider,
                    health: SessionHealth::Healthy,
                    host_process: &host,
                    provider_process: &provider_proc,
                    identity: None,
                }],
                |_| false,
            );
            assert!(
                protected.is_in_use(provider, "any-conv"),
                "healthy {provider} session without identity must mark {provider} in use"
            );
            assert!(
                !protected.is_unverified(provider),
                "healthy {provider} session answered and is in use, not unverified"
            );
            assert!(
                !protected.protect_all,
                "healthy {provider} session without identity must not block other providers"
            );
            let other = if provider == "claude" {
                "codex"
            } else {
                "claude"
            };
            assert!(!protected.is_protected(other, "any-conv"));
        }

        // Blank conversation ID must behave like missing identity.
        let blank_id = classify_live_hmux_sessions(
            [ObservedHmuxSession {
                descriptor_provider: "claude",
                health: SessionHealth::Healthy,
                host_process: &host,
                provider_process: &provider_proc,
                identity: Some(("claude", "   ")),
            }],
            |_| false,
        );
        assert!(blank_id.is_protected("claude", "any-conv"));

        // Plain shells with Healthy + no reported identity stay unprotected.
        for shell in ["local-shell", "shell", ""] {
            let plain = classify_live_hmux_sessions(
                [ObservedHmuxSession {
                    descriptor_provider: shell,
                    health: SessionHealth::Healthy,
                    host_process: &host,
                    provider_process: &provider_proc,
                    identity: None,
                }],
                |_| false,
            );
            assert!(
                !plain.protect_all,
                "plain shell {shell:?} must not protect_all"
            );
            assert!(!plain.is_protected("claude", "any-conv"));
            assert!(!plain.is_protected("codex", "any-conv"));
        }
    }
}
