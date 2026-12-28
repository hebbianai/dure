//! The Hmux Host each session this backend started runs in (#2843),
//! as the runtime it ran named the Host from the OS when it spawned it. Kept
//! in this process's memory only: no file says which Host is an agent's, the
//! store included, since a process of the same user can write any of them
//! and point it at a Host it started itself. A backend that restarts knows
//! none of the Hosts it did not start; one that replaces another takes the
//! Hosts that one gave its agents, in its answer to `backend.shutdown`
//! (`crate::replacement`).

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::{Mutex, PoisonError};

use dure_app::{AgentIdV1, AgentInteractionBindingV1, WorkflowSessionGenerationV1};
use hmux_client::{ProcessDescriptor, SessionDescriptor, SessionSelector};
use serde::{Deserialize, Serialize};

/// The most Hosts kept that no agent was given yet.
const MOST_UNGIVEN: usize = 64;

/// The most Hosts one backend hands to the one that replaces it, and the
/// most that one takes. Within the answer a replacing backend reads.
pub(crate) const MOST_CARRIED: usize = 128;

/// A Host given to an agent, as it goes to the backend that replaces this
/// one. Only in that answer and in memory: never written anywhere.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Carried {
    agent_id: String,
    workspace_id: String,
    session_id: String,
    host_instance_id: String,
    terminal_epoch: String,
    process_id: u32,
    start_marker: String,
}

impl Carried {
    pub(crate) fn process(&self) -> ProcessDescriptor {
        ProcessDescriptor {
            process_id: self.process_id,
            start_marker: self.start_marker.clone(),
        }
    }
}

/// One generation of an Hmux session, as its Host started it.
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

    pub(crate) fn from_descriptor(session: &SessionDescriptor) -> Self {
        Self::new(
            &session.workspace_id,
            &session.session_id,
            &session.host_instance_id,
            &session.terminal_epoch,
        )
    }

    /// Finds the session, whichever generation of it runs.
    pub(crate) fn selector(&self) -> SessionSelector {
        SessionSelector::new(&self.session_id, Some(self.workspace_id.clone()))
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

    /// Chat knows its agent at launch. Only a fresh create can supply the
    /// Host. Reattaching leaves any verified handover intact.
    pub(crate) fn chat_started(
        &self,
        binding: &AgentInteractionBindingV1,
        session: &SessionDescriptor,
        spawned_host: Option<ProcessDescriptor>,
    ) {
        if let Some(host) = spawned_host {
            self.kept().agents.insert(
                binding.agent_id.to_string(),
                (Generation::from_descriptor(session), host),
            );
        }
    }

    /// The Host of `agent`'s session `generation`, when this backend started
    /// that generation for it, or took it from the backend it replaced.
    pub(crate) fn of(&self, agent: &str, generation: &Generation) -> Option<ProcessDescriptor> {
        let kept = self.kept();
        let (given, host) = kept.agents.get(agent)?;
        (given == generation).then(|| host.clone())
    }

    /// A candidate only. The runtime must still confirm this generation.
    pub(crate) fn agent_of(&self, host: &ProcessDescriptor) -> Option<AgentIdV1> {
        let kept = self.kept();
        let mut matches = kept
            .agents
            .iter()
            .filter_map(|(agent, (_, root))| (root == host).then_some(agent));
        let agent = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        AgentIdV1::new(agent.as_str()).ok()
    }

    /// The Hosts given to agents, for the backend that replaces this one: at
    /// most [`MOST_CARRIED`]. A Host given to no agent stays behind.
    pub(crate) fn to_carry(&self) -> Vec<Carried> {
        let kept = self.kept();
        kept.agents
            .iter()
            .take(MOST_CARRIED)
            .map(|(agent, (generation, host))| Carried {
                agent_id: agent.clone(),
                workspace_id: generation.workspace_id.clone(),
                session_id: generation.session_id.clone(),
                host_instance_id: generation.host_instance_id.clone(),
                terminal_epoch: generation.terminal_epoch.clone(),
                process_id: host.process_id,
                start_marker: host.start_marker.clone(),
            })
            .collect()
    }

    /// Takes the Hosts that the backend this one replaced gave its agents, at
    /// most [`MOST_CARRIED`]. Each one counts only while the OS names that
    /// exact process, its pid with the start it had, and any other is left
    /// out alone. An agent that has a Host here keeps it. How many it took.
    pub(crate) fn take_carried(&self, carried: Vec<Carried>) -> usize {
        let mut taken = 0;
        for one in carried.into_iter().take(MOST_CARRIED) {
            let host = ProcessDescriptor {
                process_id: one.process_id,
                start_marker: one.start_marker,
            };
            let runs = hmux_client::exact_local_process_generation(host.process_id)
                .is_ok_and(|now| now == host);
            if !runs {
                continue;
            }
            let generation = Generation::new(
                &one.workspace_id,
                &one.session_id,
                &one.host_instance_id,
                &one.terminal_epoch,
            );
            if let Entry::Vacant(free) = self.kept().agents.entry(one.agent_id) {
                free.insert((generation, host));
                taken += 1;
            }
        }
        taken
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

    fn this_process() -> ProcessDescriptor {
        hmux_client::exact_local_process_generation(std::process::id()).unwrap()
    }

    fn carried(agent: &str, epoch: &str, host: &ProcessDescriptor) -> Carried {
        Carried {
            agent_id: agent.into(),
            workspace_id: "workspace".into(),
            session_id: "session".into(),
            host_instance_id: "host-1".into(),
            terminal_epoch: epoch.into(),
            process_id: host.process_id,
            start_marker: host.start_marker.clone(),
        }
    }

    /// Only Hosts given to an agent go to the backend that replaces this
    /// one, and no more than the bound.
    #[test]
    fn only_hosts_given_to_agents_are_carried_and_at_most_a_bound() {
        let hosts = StartedHosts::default();
        hosts.started(generation("given"), host(10));
        hosts.started(generation("ungiven"), host(11));
        hosts.give("lead", &generation("given"));
        assert_eq!(hosts.to_carry(), vec![carried("lead", "given", &host(10))]);

        let many = StartedHosts::default();
        for at in 0..=MOST_CARRIED {
            let epoch = at.to_string();
            many.started(generation(&epoch), host(100 + at as u32));
            many.give(&format!("agent-{at}"), &generation(&epoch));
        }
        assert_eq!(many.to_carry().len(), MOST_CARRIED);
    }

    /// A carried Host counts only as the OS names it now: a start that is
    /// not its own drops that entry and no other.
    #[test]
    fn a_carried_host_whose_start_does_not_match_is_left_out_alone() {
        let running = this_process();
        let restarted = ProcessDescriptor {
            process_id: running.process_id,
            start_marker: format!("{}-not-this-start", running.start_marker),
        };
        let hosts = StartedHosts::default();

        let taken = hosts.take_carried(vec![
            carried("lead", "1", &running),
            carried("other", "1", &restarted),
        ]);

        assert_eq!(taken, 1);
        assert_eq!(hosts.of("lead", &generation("1")), Some(running));
        assert_eq!(hosts.of("other", &generation("1")), None);
    }

    /// An agent that has a Host here already keeps it, and no more than
    /// the bound is taken.
    #[test]
    fn a_carried_host_never_replaces_one_here_and_is_taken_to_a_bound() {
        let running = this_process();
        let hosts = StartedHosts::default();
        hosts.started(generation("own"), host(10));
        hosts.give("lead", &generation("own"));

        assert_eq!(hosts.take_carried(vec![carried("lead", "1", &running)]), 0);
        assert_eq!(hosts.of("lead", &generation("own")), Some(host(10)));

        let many = (0..=MOST_CARRIED)
            .map(|at| carried(&format!("agent-{at}"), "1", &running))
            .collect();
        assert_eq!(hosts.take_carried(many), MOST_CARRIED);
    }
}
