//! The phone can select an ended generation. Its binding alone supplies the
//! conversation, settings and account for the existing ended-session restart.
use super::chats::BackendChats;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked, read_unwaited};
use crate::agent_runtime_transition_apply::deferred::{
    EndedConversationV1, HibernateBodyV1, hibernate_locked, retry_ended_locked,
};
use crate::provider_credential_profile::ProviderCredentialProfileErrorV1;
use crate::{BackendDispatchError, ServiceState};
use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentIdV1, AgentInteractionProfileV1,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1, AgentRuntimeTransitionRecordV1,
    AgentRuntimeTransitionStateV1, AgentSpawnParentV1, AgentStartCauseV1,
};
use dure_hub_protocol::catalog::HubCatalogEntry;
use dure_hub_protocol::session_resume::{ResumeOutcome, ResumeReason, ResumeSession};
use dure_phone_hub::permission::{Asks, PhonePermission};
use dure_phone_hub::session_resume::{
    SessionResumes, has_current_epoch_failure, unexpected_exit,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::time::Duration;

#[cfg(not(test))]
const OFFER_BUDGET: Duration = Duration::from_millis(50);
#[cfg(test)]
pub(crate) const OFFER_BUDGET: Duration = Duration::from_secs(1);

#[cfg(test)]
thread_local! {
    pub(crate) static LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static LOOKUP_DELAY: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
    pub(crate) static STALL_AFTER_FIRST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl SessionResumes for BackendChats {
    fn offer(&self, rows: &mut [&mut HubCatalogEntry]) {
        let Ok(state) = self.backend() else { return };
        if rows.is_empty() {
            return;
        }
        // One budget for the whole list. Change the first lookup each time
        // so that a slow store cannot keep the same agents at the end.
        let start = self.resume_offset.fetch_add(1, Ordering::Relaxed) % rows.len();
        let (before, from_start) = rows.split_at_mut(start);
        let _ = self.wait(OFFER_BUDGET, async {
            let sessions: Vec<_> = from_start
                .iter()
                .chain(before.iter())
                .map(|row| AgentSpawnParentV1 {
                    workspace_id: row.workspace_id.clone(),
                    session_id: row.session_id.clone(),
                })
                .collect();
            #[cfg(test)]
            LOOKUPS.set(LOOKUPS.get() + 1);
            #[cfg(test)]
            if !LOOKUP_DELAY.get().is_zero() {
                tokio::time::sleep(LOOKUP_DELAY.get()).await;
            }
            let Ok(recorded) = state.store.recorded_session_agents(&sessions).await else {
                return;
            };
            // History includes old bindings. Only a unique owner with the
            // very generation in the catalog can make an offer.
            let mut owners = BTreeMap::new();
            for (session, agent) in recorded {
                owners
                    .entry((session.workspace_id, session.session_id))
                    .and_modify(|owner| *owner = None)
                    .or_insert(Some(agent));
            }
            for (row, session) in from_start.iter_mut().chain(before).zip(sessions) {
                if let Some(Some(agent)) = owners.get(&(session.workspace_id, session.session_id))
                    && matches_row(&state, row, agent).await
                {
                    row.presentation.get_or_insert_default().agent_id = Some(agent.as_str().into());
                    row.resume_session = true;
                    #[cfg(test)]
                    if STALL_AFTER_FIRST.get() {
                        std::future::pending::<()>().await;
                    }
                }
            }
        });
    }

    fn resume(
        &self,
        target: ResumeSession,
        device: &str,
        permission: &PhonePermission,
    ) -> ResumeOutcome {
        let paired = permission.clone();
        let device = device.to_owned();
        let answer = self.run_full(
            "agent_runtime.hibernate",
            dure_phone_hub::roundtrip::ROUND_TRIP_DEADLINE,
            Asks::Writes(permission),
            move |state| async move { Ok(json!(resume(&state, &target, &device, &paired).await?)) },
        );
        match answer {
            Ok(value) => {
                serde_json::from_value(value).unwrap_or(ResumeOutcome::Failed { reason: None })
            }
            Err(_) if !permission.holds() => ResumeOutcome::Refused,
            Err(error) => failed(
                crate::agent_runtime_stop_boundary::retained_reason(&error).unwrap_or(&error.code),
            ),
        }
    }
}

// A preflight refusal can name the registry's code directly. Later failures
// name the same login through the runtime's existing closed list.
fn failed(code: &str) -> ResumeOutcome {
    let reason = if crate::runtime_login_failures::wire_reason_code(code)
        || code == ProviderCredentialProfileErrorV1::Unavailable.code()
        || code == ProviderCredentialProfileErrorV1::StaleGeneration.code()
    {
        Some(ResumeReason::AccountUnavailable)
    } else if crate::agent_runtime_transition_apply::is_workspace_unavailable(code) {
        Some(ResumeReason::FolderGone)
    } else {
        None
    };
    ResumeOutcome::Failed { reason }
}

struct Source<'a> {
    selection: &'a AgentRuntimeSelectionV1,
    authority: &'a AgentCheckpointBindingAuthorityV1,
    conversation: &'a str,
    repair: Option<&'a AgentRuntimeTransitionRecordV1>,
}

/// The catalog and the locked press use the same eligibility check.
fn source(observed: &AgentRuntimeObservedV1) -> Result<Source<'_>, ResumeOutcome> {
    let (selection, binding, repair) = match observed {
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => (selection.as_ref(), authority.as_ref(), None),
        AgentRuntimeObservedV1::Transitioning {
            transition,
            source_close: None,
        } if !transition.is_dormant() => {
            if transition.state != AgentRuntimeTransitionStateV1::RepairRequired {
                return Err(ResumeOutcome::Failed { reason: None });
            }
            let intent = &transition.intent;
            if transition.replacement_authority.is_some()
                || transition.target_authority.is_some()
                || intent.workspace_move.is_some()
                || !intent.keeps_source_login()
                || intent.target_interaction_profile != AgentInteractionProfileV1::NativeCli
            {
                return Err(ResumeOutcome::Refused);
            }
            (
                &intent.source,
                &intent.source_authority,
                Some(transition.as_ref()),
            )
        }
        _ => return Err(ResumeOutcome::Refused),
    };
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = binding else {
        return Err(ResumeOutcome::Refused);
    };
    let conversation = authority
        .binding
        .provider_conversation_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .ok_or(ResumeOutcome::Refused)?;
    if repair.is_some_and(|record| {
        record.intent.provider_conversation_ref.as_option() != Some(conversation)
    }) {
        return Err(ResumeOutcome::Refused);
    }
    Ok(Source {
        selection,
        authority,
        conversation,
        repair,
    })
}

async fn matches_row(state: &ServiceState, row: &HubCatalogEntry, agent: &AgentIdV1) -> bool {
    if dure_provider_adapter::provider_shutdown_message(&row.provider_id).is_some() {
        return false;
    }
    let Ok((observed, false)) = read_unwaited(state, agent).await else {
        return false;
    };
    let Ok(Source {
        selection,
        authority,
        ..
    }) = source(&observed)
    else {
        return false;
    };
    authority.binding.session_id == row.session_id
        && authority.runtime_workspace_id == row.workspace_id
        && authority.runner_principal == row.runner_principal
        && authority.runner_instance == row.runner_instance
        && authority.channel_epoch == row.channel_epoch
        && authority.host_instance_id == row.host_instance_id
        && authority.terminal_epoch == row.terminal_epoch
        && selection.provider_id.as_str() == row.provider_id
        && row
            .presentation
            .as_ref()
            .and_then(|p| p.agent_id.as_deref())
            .is_none_or(|id| id == agent.as_str())
}

pub(crate) async fn resume(
    state: &ServiceState,
    target: &ResumeSession,
    device: &str,
    permission: &PhonePermission,
) -> Result<ResumeOutcome, BackendDispatchError> {
    let Ok(agent) = AgentIdV1::new(target.agent_id.as_str()) else {
        return Ok(ResumeOutcome::Refused);
    };
    // Desktop publication and every phone take this same lock. A late press
    // must observe the successor, even if it came from another device.
    let _guard = state.agent_operations.acquire(&agent).await;
    if super::personal_ops::removed(state, &agent).await? {
        return Ok(ResumeOutcome::Removed);
    }
    if !permission.holds() {
        return Ok(ResumeOutcome::Refused);
    }
    let session = AgentSpawnParentV1 {
        workspace_id: target.workspace_id.clone(),
        session_id: target.session_id.clone(),
    };
    if crate::agent_spawn_parents::session_agent(&state.store, &session)
        .await?
        .as_ref()
        != Some(&agent)
    {
        return Ok(ResumeOutcome::Refused);
    }
    let observed = read_locked(state, &agent).await?;
    let Source {
        selection,
        authority,
        conversation,
        repair,
    } = match source(&observed) {
        Ok(source) => source,
        Err(outcome) => return Ok(outcome),
    };
    if authority.binding.session_id != target.session_id && repair.is_none() {
        return Ok(ResumeOutcome::AlreadyResumed {
            session_id: authority.binding.session_id.clone(),
        });
    }
    if authority.binding.session_id != target.session_id
        || authority.runtime_workspace_id != target.workspace_id
        || authority.terminal_epoch != target.terminal_epoch
        || !permission.holds()
    {
        return Ok(ResumeOutcome::Refused);
    }
    if !state.is_mutation_authority() {
        return Ok(ResumeOutcome::Failed { reason: None });
    }

    // Tauri may already have created the replacement, before apply_resume
    // had a chance to publish its completed Hmux receipt.
    let published = crate::agent_runtime_native_rehost::request::publish_swept_successor_locked(
        state, selection, authority,
    )
    .await?;
    if !published {
        let Some(inspection) =
            crate::agent_final_response::inspect_terminal(state, selection, authority).await?
        else {
            return Ok(ResumeOutcome::Refused);
        };
        if inspection.session_class != "managed"
            || !inspection.is_exited_exact()
            || (!unexpected_exit(inspection.failure.as_ref(), &target.terminal_epoch)
                && (has_current_epoch_failure(
                    inspection.failure.as_ref(),
                    &target.terminal_epoch,
                ) || !crate::agent_unfinished::is_unfinished_with_host(
                    state,
                    &agent,
                    &inspection,
                )
                .await))
            || !permission.holds()
        {
            return Ok(ResumeOutcome::Refused);
        }
        let attempt = json!(["phone-resume", device, target.action_id]).to_string();
        let started = if let Some(current) = repair {
            retry_ended_locked(state, &attempt, current).await
        } else {
            hibernate_locked(
                state,
                &attempt,
                HibernateBodyV1 {
                    schema_version: 1,
                    agent_id: agent.clone(),
                    expected_source_revision: selection.revision,
                    expected_idle: None,
                    wake_after_stop: true,
                    scheduled_work_holds: false,
                    stop_background_work: false,
                    stop_processes: Vec::new(),
                    ended_conversation: Some(EndedConversationV1 {
                        id: Some(conversation.to_owned()),
                    }),
                },
                AgentStartCauseV1::Request,
            )
            .await
            .map(|_| ())
        };
        // A rejected start records the precise cause in the journal. Read it
        // under the same lock, including on a replay of that press.
        if let Err(error) = started
            && error.code != "agent_runtime_repair_required"
        {
            return Err(error);
        }
    }
    let observed = read_locked(state, &agent).await?;
    if let AgentRuntimeObservedV1::Transitioning { transition, .. } = &observed
        && transition.state == AgentRuntimeTransitionStateV1::RepairRequired
        && transition.intent.source == *selection
        && let Some(failure) = &transition.target_failure
    {
        return Ok(failed(&failure.provider_code));
    }
    if let AgentRuntimeObservedV1::Stable { authority, .. } = observed
        && let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = &*authority
        && authority.binding.session_id != target.session_id
    {
        let session_id = authority.binding.session_id.clone();
        return Ok(if published {
            ResumeOutcome::AlreadyResumed { session_id }
        } else {
            ResumeOutcome::Resumed { session_id }
        });
    }
    Ok(ResumeOutcome::Failed { reason: None })
}
