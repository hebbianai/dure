//! This backend's unfinished-agent notices and per-episode dismissals as its
//! phone hub serves them (#4859), reusing the single backend owner
//! (`crate::agent_unfinished`).

use super::chats::BackendChats;
use crate::{BackendFailureDispositionV1, agent_unfinished};
use dure_app::{
    AgentIdV1, AgentUnfinishedCauseV1, AgentUnfinishedTriggerV1, AgentUnfinishedV1, valid_episode,
};
use dure_hub_protocol::agent_unfinished::DismissUnfinishedOutcome;
use dure_hub_protocol::catalog::{SessionUnfinished, SessionUnfinishedWorktree};
use dure_phone_hub::agent_unfinished::AgentUnfinishedNotices;
use dure_phone_hub::permission::PhonePermission;
use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

impl AgentUnfinishedNotices for BackendChats {
    fn list(&self, agent_ids: &[String], within: Duration) -> HashMap<String, SessionUnfinished> {
        let Ok(backend) = self.backend() else {
            return HashMap::new();
        };
        let ids: Vec<AgentIdV1> = agent_ids
            .iter()
            .filter_map(|id| AgentIdV1::new(id).ok())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if ids.is_empty() {
            return HashMap::new();
        }
        let deadline = Instant::now() + (within / 2).max(Duration::from_millis(250));
        self.wait(within, async move {
            let mut out = HashMap::new();
            for chunk in ids.chunks(agent_unfinished::MAX_AGENTS) {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let Ok(entries) =
                    agent_unfinished::list_for_agents(&backend, chunk, remaining).await
                else {
                    continue;
                };
                for entry in entries {
                    if let Some(wire) = to_wire(entry) {
                        out.insert(wire.0, wire.1);
                    }
                }
            }
            out
        })
        .unwrap_or_default()
    }

    fn dismiss(
        &self,
        agent_id: &str,
        episode: &str,
        within: Duration,
        permission: &PhonePermission,
    ) -> DismissUnfinishedOutcome {
        let Ok(agent_id) = AgentIdV1::new(agent_id) else {
            return DismissUnfinishedOutcome::Refused;
        };
        if !valid_episode(episode) {
            return DismissUnfinishedOutcome::Refused;
        }
        if permission.to_write().is_err() {
            return DismissUnfinishedOutcome::Refused;
        }
        let Ok((backend, _permit)) = self.admit(agent_unfinished::DISMISS_OPERATION) else {
            return DismissUnfinishedOutcome::Unavailable;
        };
        let episode = episode.to_owned();
        let outcome = async move {
            if permission.to_write().is_err() {
                return DismissUnfinishedOutcome::Refused;
            }
            match agent_unfinished::dismiss_episode(&backend, agent_id, episode).await {
                Ok(_) => DismissUnfinishedOutcome::Dismissed,
                Err(error) if error.disposition == BackendFailureDispositionV1::Terminal => {
                    DismissUnfinishedOutcome::Refused
                }
                Err(_) => DismissUnfinishedOutcome::Unavailable,
            }
        };
        self.wait(within, outcome)
            .unwrap_or(DismissUnfinishedOutcome::Unavailable)
    }
}

fn to_wire(entry: AgentUnfinishedV1) -> Option<(String, SessionUnfinished)> {
    let observed_at_ms = u64::try_from(entry.observed_at_ms).ok()?;
    if observed_at_ms == 0 {
        return None;
    }
    let trigger = match entry.trigger {
        AgentUnfinishedTriggerV1::Stopped => "stopped",
        AgentUnfinishedTriggerV1::Ended => "ended",
        AgentUnfinishedTriggerV1::Rested => "rested",
    };
    let cause = entry.cause.and_then(|cause| match cause {
        AgentUnfinishedCauseV1::NoCompletedTurn => Some("no_completed_turn".to_owned()),
        AgentUnfinishedCauseV1::CutOff => Some("cut_off".to_owned()),
        AgentUnfinishedCauseV1::Error => None,
    });
    let worktree = entry.worktree.and_then(|wt| {
        if wt.uncommitted_files == 0 && wt.unpushed_commits == 0 {
            return None;
        }
        Some(SessionUnfinishedWorktree {
            uncommitted_files: wt.uncommitted_files,
            unpushed_commits: wt.unpushed_commits,
            branch: wt.branch,
        })
    });
    Some((
        entry.agent_id.as_str().to_owned(),
        SessionUnfinished {
            episode: entry.episode,
            trigger: trigger.to_owned(),
            worktree,
            cause,
            last_sentence: entry.last_sentence,
            observed_at_ms,
            dismissable: true,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::AgentUnfinishedWorktreeV1;

    #[test]
    fn maps_unfinished_record_to_phone_wire_and_drops_empty_worktree() {
        let record = AgentUnfinishedV1 {
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            episode: "rest:term:ep1:1".into(),
            trigger: AgentUnfinishedTriggerV1::Stopped,
            worktree: Some(AgentUnfinishedWorktreeV1 {
                uncommitted_files: 3,
                unpushed_commits: 1,
                branch: Some("agent/auth-refresh".into()),
            }),
            cause: None,
            last_sentence: Some("Stopped before committing.".into()),
            observed_at_ms: 1_700_000_000_000,
        };
        let (agent_id, wire) = to_wire(record).expect("mapped");
        assert_eq!(agent_id, "agent-1");
        assert_eq!(wire.trigger, "stopped");
        assert!(wire.dismissable);
        assert_eq!(
            wire.worktree,
            Some(SessionUnfinishedWorktree {
                uncommitted_files: 3,
                unpushed_commits: 1,
                branch: Some("agent/auth-refresh".into()),
            })
        );

        let empty_wt = AgentUnfinishedV1 {
            agent_id: AgentIdV1::new("agent-2").unwrap(),
            episode: "rest:chat:ep2:0".into(),
            trigger: AgentUnfinishedTriggerV1::Ended,
            worktree: Some(AgentUnfinishedWorktreeV1 {
                uncommitted_files: 0,
                unpushed_commits: 0,
                branch: None,
            }),
            cause: Some(AgentUnfinishedCauseV1::NoCompletedTurn),
            last_sentence: None,
            observed_at_ms: 1_700_000_000_001,
        };
        let (_, wire) = to_wire(empty_wt).expect("mapped");
        assert_eq!(wire.worktree, None);
        assert_eq!(wire.cause.as_deref(), Some("no_completed_turn"));

        let error_cause = AgentUnfinishedV1 {
            agent_id: AgentIdV1::new("agent-3").unwrap(),
            episode: "rest:chat:ep3:0".into(),
            trigger: AgentUnfinishedTriggerV1::Stopped,
            worktree: None,
            cause: Some(AgentUnfinishedCauseV1::Error),
            last_sentence: None,
            observed_at_ms: 1_700_000_000_002,
        };
        let (_, wire) = to_wire(error_cause).expect("mapped");
        assert_eq!(wire.cause, None);
    }
}
