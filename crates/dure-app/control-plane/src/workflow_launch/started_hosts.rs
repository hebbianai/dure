//! The Hmux Host each terminal session this backend started runs in (#2843),
//! as the runtime it ran named the Host from the OS when it spawned it. Kept
//! in this process's memory only: no file says which Host is an agent's, the
//! store included, since a process of the same user can write any of them
//! and point it at a Host it started itself. A backend that restarts knows
//! none of the Hosts it did not start.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use dure_app::WorkflowSessionGenerationV1;
use hmux_client::ProcessDescriptor;

/// The most Hosts kept that no agent was given yet.
const MOST_UNGIVEN: usize = 64;

/// One generation of a terminal session, as its Host started it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Generation {
    workspace_id: String,
    session_id: String,
    host_instance_id: String,
    terminal_epoch: String,
}

impl Generation {
    pub(crate) fn new(
        workspace_id: &str,
        session_id: &str,
        host_instance_id: &str,
        terminal_epoch: &str,
    ) -> Self {
        Self {
            workspace_id: workspace_id.to_owned(),
            session_id: session_id.to_owned(),
            host_instance_id: host_instance_id.to_owned(),
            terminal_epoch: terminal_epoch.to_owned(),
        }
    }

    pub(crate) fn of(session: &WorkflowSessionGenerationV1) -> Self {
        Self::new(
            &session.workspace_id,
            &session.session_id,
            &session.host_instance_id,
            &session.terminal_epoch,
        )
    }
}

#[derive(Default)]
pub(crate) struct StartedHosts(Mutex<Kept>);

#[derive(Default)]
struct Kept {
    ungiven: Vec<(Generation, ProcessDescriptor)>,
    agents: HashMap<String, (Generation, ProcessDescriptor)>,
}

impl StartedHosts {
    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The runtime this backend ran started `host` for `generation`.
    pub(crate) fn started(&self, generation: Generation, host: ProcessDescriptor) {
        let mut kept = self.kept();
        kept.ungiven.retain(|(it, _)| *it != generation);
        if kept.ungiven.len() >= MOST_UNGIVEN {
            kept.ungiven.remove(0);
        }
        kept.ungiven.push((generation, host));
    }

    /// `agent` runs in `generation` now: it has that session's Host, when
    /// this backend started it, and no other.
    pub(crate) fn give(&self, agent: &str, generation: &Generation) {
        let mut kept = self.kept();
        let started = kept.ungiven.iter().position(|(it, _)| it == generation);
        match started.map(|at| kept.ungiven.remove(at)) {
            Some(host) => kept.agents.insert(agent.to_owned(), host),
            None => kept.agents.remove(agent),
        };
    }

    /// The Host of `agent`'s session `generation`, when this backend started
    /// that generation for it.
    pub(crate) fn of(&self, agent: &str, generation: &Generation) -> Option<ProcessDescriptor> {
        let kept = self.kept();
        let (given, host) = kept.agents.get(agent)?;
        (given == generation).then(|| host.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generation(epoch: &str) -> Generation {
        Generation::new("workspace", "session", "host-1", epoch)
    }

    fn host(process_id: u32) -> ProcessDescriptor {
        ProcessDescriptor {
            process_id,
            start_marker: format!("made-up-{process_id}"),
        }
    }

    /// An agent has the Host started for the generation it runs in, and
    /// none for another one, nor once it runs in a session this backend
    /// did not start.
    #[test]
    fn an_agent_has_the_host_started_for_its_own_session() {
        let hosts = StartedHosts::default();
        hosts.started(generation("1"), host(10));
        assert_eq!(
            hosts.of("lead", &generation("1")),
            None,
            "given to nobody yet"
        );

        hosts.give("lead", &generation("1"));
        assert_eq!(hosts.of("lead", &generation("1")), Some(host(10)));
        assert_eq!(hosts.of("lead", &generation("2")), None);
        assert_eq!(hosts.of("other", &generation("1")), None);

        // Given once: another agent bound to it later gets nothing.
        hosts.give("other", &generation("1"));
        assert_eq!(hosts.of("other", &generation("1")), None);

        // Moved to a session this backend did not start: no Host at all.
        hosts.give("lead", &generation("3"));
        assert_eq!(hosts.of("lead", &generation("1")), None);
    }

    #[test]
    fn hosts_given_to_nobody_are_kept_to_a_bound() {
        let hosts = StartedHosts::default();
        for at in 0..=MOST_UNGIVEN {
            hosts.started(generation(&at.to_string()), host(100 + at as u32));
        }
        hosts.give("first", &generation("0"));
        assert_eq!(hosts.of("first", &generation("0")), None);
        let last = MOST_UNGIVEN.to_string();
        hosts.give("last", &generation(&last));
        assert_eq!(
            hosts.of("last", &generation(&last)),
            Some(host(100 + MOST_UNGIVEN as u32))
        );
    }
}
