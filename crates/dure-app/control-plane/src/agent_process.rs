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

/// Verified identity of a local desktop app process connected on this
/// computer's socket.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DesktopPeer {
    #[cfg(target_os = "macos")]
    SignedMacos(dure_backend_client::peer::Exact),
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    LocalDesktop {
        peer: Peer,
        executable: std::path::PathBuf,
    },
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    Unsupported(std::convert::Infallible),
}

/// The process that connected over `stream`, as the kernel names it. Where
/// the kernel gives a pidfd of it, it is read through that: then one that
/// has ended is none, whichever process has its pid now.
pub(crate) fn peer_of(stream: &LocalStream) -> Option<Peer> {
    dure_backend_client::peer::request_process(stream).map(Peer)
}

/// Identifies a local desktop window process connected over `stream`, refusing
/// CLI commands, scripts, shells, SSH gateways, and agent runtimes (#4898).
///
/// On a release-signed macOS backend, only the Apple Developer ID signed
/// hardened-runtime desktop app (`io.hebbian.ade`) is accepted. On unsigned
/// macOS dev builds and Linux, the peer's kernel-verified executable must be
/// the desktop binary (`Dure`/`dure` on macOS dev, `dure-desktop` on Linux),
/// and [`verify_desktop_caller`] additionally proves it does not descend from
/// any live agent session.
pub(crate) fn desktop_peer_of(stream: &LocalStream) -> Option<DesktopPeer> {
    #[cfg(target_os = "macos")]
    {
        if dure_backend_client::peer::self_is_release_backend() {
            return dure_backend_client::peer::desktop(stream).map(DesktopPeer::SignedMacos);
        }
        let exact = dure_backend_client::peer::exact_peer(stream)?;
        let executable = dure_backend_client::peer::executable_path(&exact)?;
        let name = executable.file_name()?.to_str()?;
        if !matches!(name, "Dure" | "dure") {
            return None;
        }
        let peer = peer_of(stream)?;
        (dure_backend_client::peer::exact_peer(stream).as_ref() == Some(&exact))
            .then_some(DesktopPeer::LocalDesktop { peer, executable })
    }
    #[cfg(target_os = "linux")]
    {
        let peer = peer_of(stream)?;
        let executable = dure_backend_client::peer::process_executable_path(&peer.0)?;
        if executable.file_name().and_then(|name| name.to_str()) != Some("dure-desktop") {
            return None;
        }
        (peer_of(stream).as_ref() == Some(&peer))
            .then_some(DesktopPeer::LocalDesktop { peer, executable })
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = stream;
        None
    }
}

/// Verifies that the connected local caller is the person's desktop app and
/// not an agent session, CLI command, or remote caller (#4898).
pub(crate) async fn verify_desktop_caller(
    state: &ServiceState,
    verified_desktop: Option<&DesktopPeer>,
    peer: Option<&Peer>,
) -> Result<(), &'static str> {
    #[cfg(test)]
    if state.storage_inspection.test_allows_desktop_caller() {
        let peer = peer.ok_or("backend_operation_unavailable")?;
        if is_any_live_agent_descendant(state, &peer.0).await? {
            return Err("backend_operation_unavailable");
        }
        return Ok(());
    }
    let _ = peer;
    match verified_desktop {
        #[cfg(target_os = "macos")]
        Some(DesktopPeer::SignedMacos(_)) => Ok(()),
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        Some(DesktopPeer::LocalDesktop { peer, .. }) => {
            if is_any_live_agent_descendant(state, &peer.0).await? {
                return Err("backend_operation_unavailable");
            }
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        Some(DesktopPeer::Unsupported(never)) => match *never {},
        None => Err("backend_operation_unavailable"),
    }
}

/// Returns `Ok(true)` if `peer` is or descends from any live Hmux session or
/// started agent host process; fails closed (`Err`) if the live session
/// catalog or OS process tree cannot be read.
pub(crate) async fn is_any_live_agent_descendant(
    state: &ServiceState,
    peer: &ProcessDescriptor,
) -> Result<bool, &'static str> {
    let mut roots: Vec<ProcessDescriptor> = state
        .credential_aware_workflow_launcher
        .started_hosts_to_carry()
        .into_iter()
        .map(|carried| carried.process())
        .collect();
    #[cfg(test)]
    {
        let fixture = state.phone_hub.secrets.test();
        roots.extend(fixture.roots.values().cloned());
        if let Some(parents) = fixture.parents.as_ref() {
            return Ok(roots
                .iter()
                .any(|root| descends(peer.process_id, root.process_id, parents)));
        }
    }
    let discovery_root = state.hmux_identity.discovery_root.clone();
    let peer = peer.clone();
    tokio::task::spawn_blocking(move || {
        let descriptors = hmux_client::LocalSessionCatalog::new(&discovery_root)
            .list()
            .map_err(|_| "hmux_unreadable")?;
        for descriptor in descriptors {
            if descriptor.lifecycle == hmux_client::SessionLifecycle::Ready {
                roots.push(descriptor.host_process);
                roots.push(descriptor.provider_process);
            }
        }
        if roots.is_empty() {
            return Ok(false);
        }
        descends_any_exactly(&peer, &roots)
    })
    .await
    .map_err(|_| "processes_unreadable")?
}

fn descends_any_exactly(
    peer: &ProcessDescriptor,
    roots: &[ProcessDescriptor],
) -> Result<bool, &'static str> {
    let connected = || hmux_client::exact_local_process_generation(peer.process_id).ok();
    if connected().as_ref() != Some(peer) {
        return Ok(true);
    }
    let mut at = peer.clone();
    let mut found = false;
    for _ in 0..MOST_PARENTS {
        if roots.contains(&at) {
            found = true;
            break;
        }
        match crate::held_process::parent_of(&at).map_err(|_| "processes_unreadable")? {
            Some(parent) => at = parent,
            None => break,
        }
    }
    if connected().as_ref() != Some(peer) {
        return Ok(true);
    }
    Ok(found)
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

/// The most parents a walk reads: a terminal session is never this deep.
const MOST_PARENTS: usize = 64;

/// Whether `root` is exactly `peer` or one of its parents, each read from
/// the OS one at a time with its start, and `peer` the process that
/// connected both before the walk and once it is done.
pub(crate) fn descends_exactly(
    peer: &ProcessDescriptor,
    root: &ProcessDescriptor,
) -> Result<bool, &'static str> {
    // The process that connected, not one given its ID since.
    let connected = || hmux_client::exact_local_process_generation(peer.process_id).ok();
    if connected().as_ref() != Some(peer) {
        return Ok(false);
    }
    let mut at = peer.clone();
    let mut found = false;
    for _ in 0..MOST_PARENTS {
        if at == *root {
            found = true;
            break;
        }
        match crate::held_process::parent_of(&at).map_err(|_| "processes_unreadable")? {
            Some(parent) => at = parent,
            None => break,
        }
    }
    Ok(found && connected().as_ref() == Some(peer))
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
