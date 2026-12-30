//! The Agents whose Hmux Host generation is gone, kept in memory.
//!
//! The Host pass archives an Agent when a probe shows the exact Host
//! generation its checkpoint names gone for good: the discovery root has no
//! Host record for the session, or records that generation as exited. Neither
//! comes back, and Resume or a rehost publishes a new generation, which the
//! archive does not name. For [`HOLDS`] the pass does not probe an archived
//! Agent, and the idle scan runs no `session show` for it, only the
//! publication of a successor a managed rehost may have left. After that the
//! pass reads its Host once more: a Host still gone archives it again, and a
//! healthy reading drops it, as any healthy reading of that generation does.
//!
//! In memory only: the fact is Hmux's, so a restarted backend reads each Host
//! once and archives again. The Agent stays open, and a person sees and
//! resumes it as before. Work's list goes by the archive for one fact: of a
//! first message such a Host held, nobody will know more.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use dure_app::{AgentCheckpointBindingAuthorityV1, AgentIdV1};

/// How long the Host pass leaves an archived Agent's Host unprobed before it
/// reads it again. Measured on the backend's monotonic clock, which a
/// sleeping computer does not advance.
pub(crate) const HOLDS: Duration = Duration::from_secs(24 * 60 * 60);

/// The Agents whose Host the pass leaves unprobed, each with the Host
/// generation that is gone and since when.
#[derive(Default)]
pub(crate) struct HostAbsences {
    absences: Mutex<HashMap<AgentIdV1, Absence>>,
    /// How far a test moved the clock on.
    #[cfg(test)]
    later: Mutex<Duration>,
}

struct Absence {
    generation: Generation,
    since: Instant,
}

/// The exact Host generation a checkpoint authority names.
#[derive(Eq, PartialEq)]
struct Generation {
    session_id: String,
    binding_generation: i64,
    runtime_workspace_id: String,
    runner_principal: String,
    runner_instance: String,
    channel_epoch: String,
    host_instance_id: String,
    terminal_epoch: String,
}

impl From<&AgentCheckpointBindingAuthorityV1> for Generation {
    fn from(authority: &AgentCheckpointBindingAuthorityV1) -> Self {
        Self {
            session_id: authority.binding.session_id.clone(),
            binding_generation: authority.binding.binding_generation,
            runtime_workspace_id: authority.runtime_workspace_id.clone(),
            runner_principal: authority.runner_principal.clone(),
            runner_instance: authority.runner_instance.clone(),
            channel_epoch: authority.channel_epoch.clone(),
            host_instance_id: authority.host_instance_id.clone(),
            terminal_epoch: authority.terminal_epoch.clone(),
        }
    }
}

impl HostAbsences {
    fn absences(&self) -> MutexGuard<'_, HashMap<AgentIdV1, Absence>> {
        self.absences
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn now(&self) -> Instant {
        #[cfg(test)]
        if let Ok(later) = self.later.lock() {
            return Instant::now() + *later;
        }
        Instant::now()
    }

    /// Archives the Agent whose exact Host generation `authority` names, read
    /// gone now. An Agent archived already is archived again from now.
    pub(crate) fn record(&self, authority: &AgentCheckpointBindingAuthorityV1) {
        let now = self.now();
        let mut absences = self.absences();
        absences.retain(|_, absence| now.saturating_duration_since(absence.since) < HOLDS);
        absences.insert(
            authority.binding.agent_id.clone(),
            Absence {
                generation: authority.into(),
                since: now,
            },
        );
    }

    /// Drops the Agent's archive if it names the generation `authority`
    /// names: a healthy reading of it proved the archive wrong.
    pub(crate) fn clear(&self, authority: &AgentCheckpointBindingAuthorityV1) {
        let mut absences = self.absences();
        if absences
            .get(&authority.binding.agent_id)
            .is_some_and(|absence| absence.generation == authority.into())
        {
            absences.remove(&authority.binding.agent_id);
        }
    }

    /// Whether the Agent is archived: less than [`HOLDS`] ago for the
    /// generation `authority` names, its current one. A new generation is
    /// never archived by an older one's absence.
    pub(crate) fn archives(&self, authority: &AgentCheckpointBindingAuthorityV1) -> bool {
        let now = self.now();
        self.absences()
            .get(&authority.binding.agent_id)
            .is_some_and(|absence| {
                now.saturating_duration_since(absence.since) < HOLDS
                    && absence.generation == authority.into()
            })
    }

    /// Moves the clock on by `by`, as if that much time went by.
    #[cfg(test)]
    pub(crate) fn pass(&self, by: Duration) {
        *self.later.lock().unwrap() += by;
    }

    /// The Agents archived now, in Agent order.
    #[cfg(test)]
    pub(crate) fn archived(&self) -> Vec<String> {
        let now = self.now();
        let mut archived = self
            .absences()
            .iter()
            .filter(|(_, absence)| now.saturating_duration_since(absence.since) < HOLDS)
            .map(|(agent_id, _)| agent_id.as_str().to_owned())
            .collect::<Vec<_>>();
        archived.sort();
        archived
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use dure_app::{AGENT_CHECKPOINT_SCHEMA_VERSION_V1, RuntimeKindIdV1, SessionBindingRecordV1};

    use super::*;

    fn authority() -> AgentCheckpointBindingAuthorityV1 {
        AgentCheckpointBindingAuthorityV1 {
            schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: SessionBindingRecordV1 {
                agent_id: AgentIdV1::new("agent-1").unwrap(),
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: "session-1".into(),
                provider_conversation_id: None,
                credential_reference_id: None,
                binding_generation: 1,
                bound_at_ms: 1,
            },
            runtime_workspace_id: "workspace-1".into(),
            runner_principal: "runner-1".into(),
            runner_instance: "instance-1".into(),
            channel_epoch: "1".into(),
            host_instance_id: "host-1".into(),
            terminal_epoch: "terminal-1".into(),
            updated_at_ms: 1,
        }
    }

    /// An archive holds a day, names one exact Host generation, and a
    /// healthy reading of only that generation drops it.
    #[test]
    fn an_archive_names_one_generation_for_a_day() {
        let absences = HostAbsences::default();
        let current = authority();
        assert!(!absences.archives(&current));
        absences.record(&current);
        assert!(absences.archives(&current));
        // The conversation it learned later is no other Host generation.
        let learned = AgentCheckpointBindingAuthorityV1 {
            binding: SessionBindingRecordV1 {
                provider_conversation_id: Some("conversation-1".into()),
                ..current.binding.clone()
            },
            updated_at_ms: 2,
            ..current.clone()
        };
        assert!(absences.archives(&learned));
        let resumed = AgentCheckpointBindingAuthorityV1 {
            binding: SessionBindingRecordV1 {
                binding_generation: 2,
                ..current.binding.clone()
            },
            terminal_epoch: "terminal-2".into(),
            ..current.clone()
        };
        assert!(!absences.archives(&resumed));
        absences.clear(&resumed);
        assert!(absences.archives(&current));

        absences.pass(HOLDS - Duration::from_secs(1));
        assert!(absences.archives(&current));
        absences.pass(Duration::from_secs(1));
        assert!(!absences.archives(&current));
        absences.record(&current);
        assert!(absences.archives(&current));
        absences.clear(&current);
        assert!(!absences.archives(&current));
        assert_eq!(absences.archived(), Vec::<String>::new());
    }
}
