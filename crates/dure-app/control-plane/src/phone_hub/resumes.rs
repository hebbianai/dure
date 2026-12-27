//! The phone can select an ended generation. Its binding alone supplies the
//! conversation, settings and account for the existing ended-session restart.
use super::chats::BackendChats;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked, read_unwaited};
use crate::agent_runtime_session_lookup::session_agent;
use crate::agent_runtime_transition_apply::deferred::{
    EndedConversationV1, HibernateBodyV1, hibernate_locked,
};
use crate::{BackendDispatchError, ServiceState};
use dure_app::{AgentIdV1, AgentRuntimeBindingAuthorityV1, AgentStartCauseV1};
use dure_hub_protocol::catalog::HubCatalogEntry;
use dure_hub_protocol::session_resume::{ResumeOutcome, ResumeSession};
use dure_phone_hub::permission::{Asks, PhonePermission};
use dure_phone_hub::session_resume::{SessionResumes, unexpected_exit};
use serde_json::json;
use std::time::Duration;

impl SessionResumes for BackendChats {
    fn offer(&self, rows: &mut [&mut HubCatalogEntry]) {
        let Ok(state) = self.backend() else { return };
        let _ = self.wait(Duration::from_secs(1), async {
            for row in rows {
                if let Some(agent) = owner(&state, row).await {
                    row.presentation.get_or_insert_default().agent_id = Some(agent.as_str().into());
                    row.resume_session = true;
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
        self.run_full(
            "agent_runtime.hibernate",
            Duration::from_secs(18),
            Asks::Writes(permission),
            move |state| async move { Ok(json!(resume(&state, &target, &device, &paired).await?)) },
        )
        .ok()
        .and_then(|answer| serde_json::from_value(answer).ok())
        .unwrap_or(ResumeOutcome::Failed)
    }
}

async fn owner(state: &ServiceState, row: &HubCatalogEntry) -> Option<AgentIdV1> {
    let agent = session_agent(state, &row.session_id, &row.workspace_id).await?;
    let (
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        },
        false,
    ) = read_unwaited(state, &agent).await.ok()?
    else {
        return None;
    };
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = &*authority else {
        return None;
    };
    (authority.binding.session_id == row.session_id
        && authority.runtime_workspace_id == row.workspace_id
        && authority.runner_principal == row.runner_principal
        && authority.runner_instance == row.runner_instance
        && authority.channel_epoch == row.channel_epoch
        && authority.host_instance_id == row.host_instance_id
        && authority.terminal_epoch == row.terminal_epoch
        && selection.provider_id.as_str() == row.provider_id
        && authority
            .binding
            .provider_conversation_id
            .as_ref()
            .is_some_and(|id| !id.trim().is_empty())
        && row
            .presentation
            .as_ref()
            .and_then(|p| p.agent_id.as_deref())
            .is_none_or(|id| id == agent.as_str()))
    .then_some(agent)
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
    let AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = read_locked(state, &agent).await?
    else {
        return Ok(ResumeOutcome::Refused);
    };
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = &*authority else {
        return Ok(ResumeOutcome::Refused);
    };
    if authority.binding.session_id != target.session_id {
        return Ok(ResumeOutcome::AlreadyResumed {
            session_id: authority.binding.session_id.clone(),
        });
    }
    let Some(conversation) = authority.binding.provider_conversation_id.clone() else {
        return Ok(ResumeOutcome::Refused);
    };
    if authority.runtime_workspace_id != target.workspace_id
        || authority.terminal_epoch != target.terminal_epoch
        || session_agent(state, &target.session_id, &target.workspace_id)
            .await
            .as_ref()
            != Some(&agent)
        || !permission.holds()
        || !state.is_mutation_authority()
    {
        return Ok(ResumeOutcome::Refused);
    }

    // Tauri may already have created the replacement, before apply_resume
    // had a chance to publish its completed Hmux receipt.
    let published = crate::agent_runtime_native_rehost::request::publish_swept_successor_locked(
        state, &selection, authority,
    )
    .await?;
    if !published {
        let Some(inspection) =
            crate::agent_final_response::inspect_terminal(state, &selection, authority).await?
        else {
            return Ok(ResumeOutcome::Refused);
        };
        if inspection.session_class != "managed"
            || !inspection.is_exited_exact()
            || !unexpected_exit(inspection.failure.as_ref(), &target.terminal_epoch)
            || !permission.holds()
        {
            return Ok(ResumeOutcome::Refused);
        }
        let attempt = json!(["phone-resume", device, target.action_id]).to_string();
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
                ended_conversation: Some(EndedConversationV1 {
                    id: Some(conversation),
                }),
            },
            AgentStartCauseV1::Request,
        )
        .await?;
    }
    if let AgentRuntimeObservedV1::Stable { authority, .. } = read_locked(state, &agent).await?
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
    Ok(ResumeOutcome::Failed)
}
