//! Subscribe to the same per-agent facts as the desktop while a phone has
//! either conversation open. Only the expiry of a measured line needs a timer.
use super::chats::BackendChats;
use crate::agent_change_feed::AgentChangeEvent;
use crate::agent_compaction::{handover, phone};
use crate::agent_runtime_session_lookup::session_agent;
use dure_app::AgentIdV1;
use dure_hub_protocol::{
    HubCatalog,
    agent_context::{ContextOutcome, ContextRequest},
};
use dure_phone_hub::{
    agent_context::{AgentContexts, Publish, Target},
    host::{ChatAgents, THIS_BOX_ID},
    permission::{Asks, PhonePermission},
};
use std::time::Duration;

const WITHIN: Duration = Duration::from_secs(10);
const READ_AGAIN_MS: i64 = 5_000;

impl AgentContexts for BackendChats {
    fn act(
        &self,
        catalog: &HubCatalog,
        device: &str,
        agent: &str,
        request: ContextRequest,
        permission: &PhonePermission,
    ) -> ContextOutcome {
        let Ok(id) = AgentIdV1::new(agent) else {
            return ContextOutcome::Refused;
        };
        // As for removal, the unfiltered catalog marks this backend's Chat
        // rows. A desktop seat alone doesn't authorize a write on the agent.
        let chat = catalog
            .chat_sessions
            .iter()
            .any(|r| r.box_id == THIS_BOX_ID && r.mark_read && r.agent_id == agent);
        let terminal = catalog.sessions.iter().find(|s| {
            s.box_id == THIS_BOX_ID
                && s.conversation
                && s.presentation.as_ref().and_then(|p| p.agent_id.as_deref()) == Some(agent)
        });
        if !chat && terminal.is_none() {
            return ContextOutcome::Refused;
        }
        let allowed = permission.clone();
        let device = device.to_owned();
        let terminal = terminal.map(|row| (row.session_id.clone(), row.workspace_id.clone()));
        let answer = self.run_full(
            handover::OPERATION,
            WITHIN,
            Asks::Writes(permission),
            |state| async move {
                if !chat
                    && let Some((session, workspace)) = terminal
                    && session_agent(&state, &session, &workspace).await.as_ref() != Some(&id)
                {
                    return Ok(serde_json::json!(ContextOutcome::Refused));
                }
                Ok(serde_json::json!(
                    phone::act(&state, &id, &device, request, &allowed).await?
                ))
            },
        );
        match answer {
            Ok(outcome) => serde_json::from_value(outcome).unwrap_or(ContextOutcome::Unknown),
            // The backend took none of these up. Any other failure may have
            // come after the action was saved.
            Err(error) => match error.code.as_str() {
                "phone_not_paired" => ContextOutcome::Refused,
                "recovering" | "backend_busy" => ContextOutcome::Busy,
                _ => ContextOutcome::Unknown,
            },
        }
    }

    fn watch(&self, target: Target<'_>, publish: Publish) -> Option<Box<dyn Send>> {
        let backend = self.backend().ok()?;
        let id = match target {
            Target::Chat(agent) => {
                if self.find(agent, WITHIN).ok()??.ended {
                    return None;
                }
                AgentIdV1::new(agent).ok()?
            }
            Target::Terminal(request) => self.wait(
                WITHIN,
                session_agent(&backend, &request.session_id, &request.workspace_id),
            )??,
        };
        let mut feed = backend.agent_runtime_changes.feed();
        let state = std::sync::Arc::downgrade(&backend);
        Some(self.follow(async move {
            while let Some(backend) = state.upgrade() {
                let until = match phone::reading(&backend, &id).await {
                    Ok((load, until)) => {
                        publish(load);
                        until
                    }
                    // The change that asked for this reading may be the last.
                    Err(_) => crate::now_ms().map_or(0, |now| now + READ_AGAIN_MS),
                };
                drop(backend);
                let expiry = async {
                    if until == 0 {
                        std::future::pending::<()>().await;
                    }
                    let delay = until.saturating_sub(crate::now_ms().unwrap_or(until));
                    tokio::time::sleep(Duration::from_millis(delay.try_into().unwrap_or_default()))
                        .await;
                };
                tokio::pin!(expiry);
                loop {
                    tokio::select! {
                        ()=&mut expiry=>break,
                        event=feed.next()=>match event{
                            Ok(AgentChangeEvent::Changed(agents)) if !agents.contains(&id)=>{},
                            Ok(_)=>break,
                            Err(_)=>return,
                        }
                    }
                }
            }
        }))
    }
}
