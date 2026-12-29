//! Prove that a local socket's process belongs to a particular live agent session.
use crate::ServiceState;
use crate::agent_spawn_parent_claim::{CurrentBinding, current_binding};
use crate::workflow_launch::started_hosts::Generation;
use dure_app::{AgentIdV1, AgentTimelineStore as _, DomainStore as _};
use dure_backend_client::local_stream::LocalStream;
use hmux_client::ProcessDescriptor;
#[cfg(test)]
use std::collections::HashMap;

/// The process at the other end of this computer's socket as it connected:
/// its ID and its start, so that a process given the same ID later is not
/// taken for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Peer(pub(crate) ProcessDescriptor);

/// The process that connected over `stream`, as the kernel names it. Where
/// the kernel gives a pidfd of it, it is read through that: then one that
/// has ended is none, whichever process has its pid now.
pub(crate) fn peer_of(stream: &LocalStream) -> Option<Peer> {
    dure_backend_client::peer::request_process(stream).map(Peer)
}

/// Whether `peer` runs in `agent`'s own session: it is still the
/// process that connected, and the session's root process, as Hmux
/// started it in the agent's pane, is it or one of its parents.
pub(crate) async fn of_the_agent(
    state: &ServiceState,
    agent: &AgentIdV1,
    peer: Option<&Peer>,
) -> Result<ProcessDescriptor, &'static str> {
    let peer = peer.ok_or("not_the_agent")?.0.clone();
    let root = session_root(state, agent).await?;
    #[cfg(test)]
    let parents = state.phone_hub.secrets.test().parents.clone();
    #[cfg(test)]
    if let Some(parents) = parents {
        let descended = descends(peer.process_id, root.process_id, &parents);
        return descended.then_some(root).ok_or("not_the_agent");
    }
    let (descended, root) =
        tokio::task::spawn_blocking(move || descends_exactly(&peer, &root).map(|yes| (yes, root)))
            .await
            .map_err(|_| "processes_unreadable")??;
    descended.then_some(root).ok_or("not_the_agent")
}

/// Work claims can arrive without a caller ID or any terminal IDs. Find
/// the Host in the same parent walk, then check the agent's live binding.
pub(crate) async fn calling_agent(state: &ServiceState, peer: &Peer) -> Option<AgentIdV1> {
    checked_caller(state, peer).await.ok().flatten()
}

/// An unreadable parent or stale Host must not be mistaken for a person
/// when a request changes another agent's ability to receive messages.
pub(crate) async fn checked_caller(
    state: &ServiceState,
    peer: &Peer,
) -> Result<Option<AgentIdV1>, &'static str> {
    let launcher = state.credential_aware_workflow_launcher.clone();
    let process = peer.0.clone();
    let identified = tokio::task::spawn_blocking(move || {
        let identified = exact_ancestor(&process, |at| {
            launcher.agent_of_host(at).map(|agent| (agent, at.clone()))
        })?;
        // No matching Host can mean a person only if the same caller
        // survived the walk. A reused process ID never grants permission.
        if identified.is_none()
            && hmux_client::exact_local_process_generation(process.process_id)
                .as_ref()
                .ok()
                != Some(&process)
        {
            return Err("processes_unreadable");
        }
        Ok(identified)
    })
    .await
    .map_err(|_| "processes_unreadable")??;
    let Some((agent, host)) = identified else {
        return Ok(None);
    };
    if session_root(state, &agent).await? != host {
        return Err("not_the_agent");
    }
    Ok(Some(agent))
}

/// The most parents a walk reads: a terminal session is never this deep.
const MOST_PARENTS: usize = 64;

/// Whether `root` is exactly `peer` or one of its parents, each read from
/// the OS one at a time with its start, and `peer` the process that
/// connected both before the walk and once it is done.
pub(crate) fn descends_exactly(
    peer: &ProcessDescriptor,
    root: &ProcessDescriptor,
) -> Result<bool, &'static str> {
    Ok(exact_ancestor(peer, |at| (at == root).then_some(()))?.is_some())
}

fn exact_ancestor<T>(
    peer: &ProcessDescriptor,
    identify: impl Fn(&ProcessDescriptor) -> Option<T>,
) -> Result<Option<T>, &'static str> {
    // The process that connected, not one given its ID since.
    let connected = || hmux_client::exact_local_process_generation(peer.process_id).ok();
    if connected().as_ref() != Some(peer) {
        return Ok(None);
    }
    let mut at = peer.clone();
    for _ in 0..MOST_PARENTS {
        if let Some(found) = identify(&at) {
            return Ok((connected().as_ref() == Some(peer)).then_some(found));
        }
        match crate::held_process::parent_of(&at).map_err(|_| "processes_unreadable")? {
            Some(parent) => at = parent,
            None => return Ok(None),
        }
    }
    Err("processes_unreadable")
}

/// Whether `root` is `process` or one of its parents in `parents`: a
/// test's made-up processes.
#[cfg(test)]
pub(crate) fn descends(process: u32, root: u32, parents: &HashMap<u32, u32>) -> bool {
    let mut at = process;
    for _ in 0..=parents.len() {
        if at == root {
            return true;
        }
        match parents.get(&at) {
            Some(&parent) if parent != at && parent != 0 => at = parent,
            _ => return false,
        }
    }
    false
}

/// Only the active runtime can name the Chat session for this binding.
/// A recorded relay can populate a session listing but cannot authorize a run.
async fn chat_generation(state: &ServiceState, agent: &AgentIdV1) -> Option<Generation> {
    let binding = state
        .store
        .agent_interaction_for_agent(agent)
        .await
        .ok()??;
    if binding.agent_id != *agent {
        return None;
    }
    state
        .structured_runtimes
        .resolve(&binding.provider_id)?
        .live_generation(&binding)
        .await
        .ok()?
}

/// The current session selects a proof. Only a Host the backend started for
/// this agent or received in a verified handover can supply that proof.
pub(crate) async fn session_root(
    state: &ServiceState,
    agent: &AgentIdV1,
) -> Result<ProcessDescriptor, &'static str> {
    #[cfg(test)]
    if let Some(root) = state
        .phone_hub
        .secrets
        .test()
        .roots
        .get(agent.as_str())
        .cloned()
    {
        return Ok(root);
    }
    let generation = match current_binding(state, agent).await {
        CurrentBinding::Terminal(session) => {
            let authority = state
                .store
                .agent_checkpoint_binding_authority(agent)
                .await
                .ok()
                .flatten()
                .ok_or("not_in_a_terminal")?;
            Generation::new(
                &session.workspace_id,
                &session.session_id,
                &authority.host_instance_id,
                &authority.terminal_epoch,
            )
        }
        CurrentBinding::Chat if cfg!(any(target_os = "linux", target_os = "macos")) => {
            chat_generation(state, agent)
                .await
                .ok_or("started_before")?
        }
        _ => return Err("not_in_a_terminal"),
    };
    state
        .credential_aware_workflow_launcher
        .started_host(agent.as_str(), &generation)
        .ok_or("started_before")
}
