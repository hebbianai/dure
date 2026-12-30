use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentInteractionProfileV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeCloseOwnerV1, AgentRuntimeCloseRecordV1, AgentRuntimeCloseStateV1,
    AgentRuntimeCloseStoppedTransitionV1, AgentRuntimeLaunchSelectionV1, AgentRuntimeSelectionV1,
    AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionStateV1,
};
use dure_app_sqlite::SqliteDomainStore;
use serde::Serialize;

use crate::ServiceState;

const STORE_FAILED: &str = "agent_runtime_observation_store_failed";

pub(super) enum AgentRuntimeObservedV1 {
    Unmanaged,
    Closed {
        close: Box<AgentRuntimeCloseRecordV1>,
        owner: AgentRuntimeCloseOwnerV1,
    },
    Transitioning {
        transition: Box<AgentRuntimeTransitionRecordV1>,
        source_close: Option<Box<AgentRuntimeCloseRecordV1>>,
    },
    Stable {
        selection: Box<AgentRuntimeSelectionV1>,
        authority: Box<AgentRuntimeBindingAuthorityV1>,
    },
}

impl AgentRuntimeObservedV1 {
    /// Since when the Agent rests: it hibernated, and nothing has ended or
    /// woken it since (#3928).
    pub(super) fn resting_since_ms(&self) -> Option<i64> {
        match self {
            Self::Transitioning {
                transition,
                source_close: None,
            } if transition.is_resting() => Some(transition.updated_at_ms),
            _ => None,
        }
    }

    /// The failure the last turn of an Agent that rests stopped on.
    pub(super) fn resting_failure(&self) -> Option<dure_app::AgentRestAfterFailureV1> {
        match self {
            Self::Transitioning {
                transition,
                source_close: None,
            } => transition.resting_failure(),
            _ => None,
        }
    }

    /// Whether nothing runs the Agent until something other than a message
    /// starts it: a runtime change stopped for repair, or it waits for its
    /// account's limit. One that rests is not parked.
    pub(super) fn is_parked(&self) -> bool {
        matches!(self, Self::Transitioning { transition, .. }
            if transition.state == AgentRuntimeTransitionStateV1::RepairRequired
                || (transition.is_dormant() && !transition.is_resting()))
    }
}

pub(super) enum AgentRuntimeSourceBoundaryV1 {
    Active,
    Stopped {
        stopped_at_ms: i64,
        stopped_transition: Option<AgentRuntimeCloseStoppedTransitionV1>,
    },
}

impl AgentRuntimeSourceBoundaryV1 {
    pub(super) fn is_stopped(&self) -> bool {
        matches!(self, Self::Stopped { .. })
    }

    pub(super) fn updated_at_ms(&self, active_at_ms: i64) -> i64 {
        match self {
            Self::Active => active_at_ms,
            Self::Stopped { stopped_at_ms, .. } => *stopped_at_ms,
        }
    }

    pub(super) fn stopped_transition(&self) -> Option<&AgentRuntimeCloseStoppedTransitionV1> {
        match self {
            Self::Active => None,
            Self::Stopped {
                stopped_transition, ..
            } => stopped_transition.as_ref(),
        }
    }
}

pub(super) struct AgentRuntimeSuccessorSourceV1 {
    pub(super) selection: AgentRuntimeSelectionV1,
    pub(super) authority: AgentRuntimeBindingAuthorityV1,
    pub(super) boundary: AgentRuntimeSourceBoundaryV1,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AgentRuntimeSourceSnapshotV1 {
    selection_revision: i64,
    interaction_profile: AgentInteractionProfileV1,
    launch_selection: AgentRuntimeLaunchSelectionV1,
    /// The account it ran on, as a receipt names it; older backends omit it (#2733).
    execution_profile: AgentExecutionProfileV1,
}

impl From<&AgentRuntimeSelectionV1> for AgentRuntimeSourceSnapshotV1 {
    fn from(source: &AgentRuntimeSelectionV1) -> Self {
        Self {
            selection_revision: source.revision,
            interaction_profile: source.interaction_profile,
            launch_selection: AgentRuntimeLaunchSelectionV1 {
                model: source.model.clone(),
                effort: source.effort.clone(),
                permission_mode: Some(source.permission_mode.clone()),
            },
            execution_profile: source.execution_profile.clone(),
        }
    }
}

impl AgentRuntimeObservedV1 {
    /// Converts only a stable runtime or an exact terminal runtime stop into the
    /// source of a user-requested successor. A close owned by Agent removal is
    /// a permanent fence. Admission still owns destructive fences.
    pub(super) fn into_explicit_successor_source(
        self,
    ) -> Result<AgentRuntimeSuccessorSourceV1, Self> {
        match self {
            Self::Stable {
                selection,
                authority,
            } => Ok(AgentRuntimeSuccessorSourceV1 {
                selection: *selection,
                authority: *authority,
                boundary: AgentRuntimeSourceBoundaryV1::Active,
            }),
            Self::Closed { close, owner }
                if close.state == AgentRuntimeCloseStateV1::Stopped && owner.admits_successor() =>
            {
                let close = *close;
                Ok(AgentRuntimeSuccessorSourceV1 {
                    selection: close.intent.source,
                    authority: close.intent.source_authority,
                    boundary: AgentRuntimeSourceBoundaryV1::Stopped {
                        stopped_at_ms: close.updated_at_ms,
                        stopped_transition: close.intent.stopped_transition,
                    },
                })
            }
            observed => Err(observed),
        }
    }

    /// Whether the Agent's runtime was stopped and nothing has replaced it:
    /// the Agent was ended, keeping its conversation, or removed. A close
    /// that is only admitted, or that kept its source, stopped nothing: it
    /// can still be refused, and the Agent runs on.
    pub(super) fn is_stopped(&self) -> bool {
        matches!(
            self,
            Self::Closed { close, .. } if close.state == AgentRuntimeCloseStateV1::Stopped
        )
    }

    /// Whether the Agent is removed for good: stopped by its removal, which
    /// admits no successor.
    pub(super) fn is_removed(&self) -> bool {
        self.is_stopped() && matches!(self, Self::Closed { owner, .. } if !owner.admits_successor())
    }
}

/// Reads the newest durable runtime state for an Agent from one SQLite
/// transaction. A transition that explicitly follows a stopped close carries
/// that close as its source boundary; otherwise the close remains the latest
/// state.
pub(super) async fn read_locked(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<AgentRuntimeObservedV1, String> {
    read_from(&state.store, agent_id).await
}

/// [`read_locked`], for a reader that waits for no operation on the Agent,
/// since one can take minutes (#2512), and whether the Agent's lock was taken.
/// Then its runtime may be another one than its records say, or it may have
/// its first: a restart and a launch record the runtime last.
pub(super) async fn read_unwaited(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<(AgentRuntimeObservedV1, bool), String> {
    let guard = state.agent_operations.try_acquire(agent_id);
    let observed = read_from(&state.store, agent_id).await?;
    Ok((observed, guard.is_none()))
}

/// [`read_locked`], for a reader that holds the store alone.
pub(super) async fn read_from(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
) -> Result<AgentRuntimeObservedV1, String> {
    let snapshot = store
        .agent_runtime_state_snapshot(agent_id)
        .await
        .map_err(|_| STORE_FAILED.to_string())?;
    match (snapshot.close, snapshot.transition) {
        (Some(close), Some(transition)) => {
            if !snapshot.transition_follows_close {
                let owner = snapshot
                    .close_owner
                    .ok_or_else(|| STORE_FAILED.to_string())?;
                return Ok(AgentRuntimeObservedV1::Closed { close, owner });
            }
            Ok(AgentRuntimeObservedV1::Transitioning {
                transition,
                source_close: Some(close),
            })
        }
        (Some(close), None) => {
            let owner = snapshot
                .close_owner
                .ok_or_else(|| STORE_FAILED.to_string())?;
            Ok(AgentRuntimeObservedV1::Closed { close, owner })
        }
        (None, Some(transition)) => Ok(AgentRuntimeObservedV1::Transitioning {
            transition,
            source_close: None,
        }),
        (None, None) => {
            let Some(selection) = snapshot.selection else {
                return Ok(AgentRuntimeObservedV1::Unmanaged);
            };
            let authority = snapshot
                .authority
                .ok_or_else(|| "agent_runtime_observation_authority_unavailable".to_string())?;
            authority
                .validate_for_selection(&selection)
                .map_err(|_| "agent_runtime_observation_authority_stale".to_string())?;
            Ok(AgentRuntimeObservedV1::Stable {
                selection,
                authority,
            })
        }
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::{ProviderIdV1, ProviderPermissionModeV1};

    /// A stopped source names the account it ran on as a stable receipt does,
    /// by its reference and generation only (#2733).
    #[test]
    fn a_source_snapshot_names_its_account_by_reference_only() {
        let selection = AgentRuntimeSelectionV1 {
            schema_version: dure_app::AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "work".to_owned(),
                credential_generation: Some("generation-2".to_owned()),
            },
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 3,
            selected_by_operation_id: None,
            updated_at_ms: 1,
        };
        let snapshot = AgentRuntimeSourceSnapshotV1::from(&selection);
        let json = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(
            json["executionProfile"],
            serde_json::json!({
                "kind": "credential_reference",
                "reference_id": "work",
                "credential_generation": "generation-2",
            })
        );
        let mut keys = json
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        keys.sort();
        assert_eq!(
            keys,
            [
                "executionProfile",
                "interactionProfile",
                "launchSelection",
                "selectionRevision"
            ]
        );
        assert_eq!(
            format!("{:?}", snapshot.execution_profile),
            "CredentialReference { reference_id: \"work\", credential_generation: Some(\"generation-2\") }"
        );
    }
}
