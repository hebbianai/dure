//! Prove that a local socket's process belongs to a particular live agent session.
use crate::ServiceState;
use crate::agent_runtime_session_lookup::session_owners;
use crate::agent_spawn_parent_claim::{CurrentBinding, current_binding};
use dure_app::{AgentIdV1, AgentSpawnParentV1, AgentTimelineStore as _, DomainStore as _};
use dure_backend_client::{local_stream::LocalStream, peer::Program};
use dure_session_runtime::workflow_launch::started_hosts::Generation;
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

/// Whether the program that opened this connection, as noted when it was
/// accepted, is still the one at its other end. Unknown is no.
pub(crate) fn is_still(opened: Option<&Program>, stream: &LocalStream) -> bool {
    opened.is_some() && dure_backend_client::peer::program(stream).as_ref() == opened
}

/// Lazily checks on the socket itself (never on unrelated connections) that
/// the connected caller matches the desktop app binary rather than a CLI
/// command, script, shell, SSH gateway, or agent runtime (#4898), and still is
/// the program that opened the connection.
///
/// - Release-signed macOS backend: requires the Apple Developer ID signed,
///   hardened-runtime desktop app (`io.hebbian.ade`) via `peer::desktop`.
/// - Unsigned macOS dev builds and Linux: there is no OS signature to ask, so
///   the binary-path check (`peer::is_trusted_desktop_binary_path` /
///   `peer::is_installed_linux_desktop`) plus the non-agent parent walk keeps
///   shells, scripts, and an agent's commands from removing conversations by
///   mistake. It is not proof that a person pressed Remove, so nothing else
///   may rely on it.
/// - Windows: unsupported until named-pipe peer identity is implemented in `peer.rs`.
///
/// Returns `Ok(true)` for a signed release macOS desktop (no further parent
/// walk needed), `Ok(false)` for an unsigned/Linux desktop (caller must still
/// pass [`is_any_live_agent_descendant`]), or `Err` when refused.
pub(crate) fn check_local_desktop_peer(
    state: &ServiceState,
    stream: &LocalStream,
    opened: Option<&Program>,
    peer: Option<&Peer>,
) -> Result<bool, &'static str> {
    // Windows names no program yet: a test that allows the caller goes on.
    #[cfg(any(not(test), target_os = "linux", target_os = "macos"))]
    if !is_still(opened, stream) {
        return Err("backend_operation_unavailable");
    }
    #[cfg(test)]
    if state.storage_inspection.test_allows_desktop_caller() {
        let _ = (stream, opened, peer);
        return Ok(can_prove_desktop(state));
    }

    #[cfg(target_os = "macos")]
    {
        if can_prove_desktop(state) {
            return dure_backend_client::peer::desktop(stream)
                .filter(|signed| opened.is_some_and(|opened| opened.runs_as(signed)))
                .map(|_| true)
                .ok_or("backend_operation_unavailable");
        }
        let exact =
            dure_backend_client::peer::exact_peer(stream).ok_or("backend_operation_unavailable")?;
        let executable = dure_backend_client::peer::executable_path(&exact)
            .ok_or("backend_operation_unavailable")?;
        let name = executable
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("backend_operation_unavailable")?;
        if !matches!(name, "Dure" | "dure")
            || !dure_backend_client::peer::is_trusted_desktop_binary_path(&executable)
        {
            return Err("backend_operation_unavailable");
        }
        if peer.is_none()
            || !opened.is_some_and(|opened| opened.runs_as(&exact))
            || dure_backend_client::peer::exact_peer(stream).as_ref() != Some(&exact)
        {
            return Err("backend_operation_unavailable");
        }
        Ok(false)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = state;
        let peer = peer.ok_or("backend_operation_unavailable")?;
        if !dure_backend_client::peer::is_installed_linux_desktop(&peer.0)
            || peer_of(stream).as_ref() != Some(peer)
        {
            return Err("backend_operation_unavailable");
        }
        Ok(false)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (state, stream, peer);
        Err("backend_operation_unavailable")
    }
}

/// Whether this backend can prove by a signature that Dure's own app calls: a
/// signed release on macOS. Only that lets the app speak for the person, and
/// the app offers it only where this says so (#4940).
pub(crate) fn can_prove_desktop(state: &ServiceState) -> bool {
    #[cfg(test)]
    return state.storage_inspection.test_signs_desktop_caller();
    #[cfg(not(test))]
    {
        let _ = state;
        #[cfg(target_os = "macos")]
        return dure_backend_client::peer::self_is_release_backend();
        #[cfg(not(target_os = "macos"))]
        false
    }
}

/// Verifies that an unsigned/Linux desktop caller does not descend from any
/// live agent session (#4898).
pub(crate) async fn verify_desktop_caller(
    state: &ServiceState,
    already_cryptographically_verified: bool,
    peer: Option<&Peer>,
) -> Result<(), &'static str> {
    if already_cryptographically_verified {
        return Ok(());
    }
    let peer = peer.ok_or("backend_operation_unavailable")?;
    if is_any_live_agent_descendant(state, &peer.0).await? {
        return Err("backend_operation_unavailable");
    }
    Ok(())
}

/// Returns `Ok(true)` if `peer` is or descends from any live Hmux session or
/// started agent host process; fails closed (`Ok(true)` or `Err`) if the live
/// session catalog, OS process tree, or ancestor depth limit is exceeded.
pub(crate) async fn is_any_live_agent_descendant(
    state: &ServiceState,
    peer: &ProcessDescriptor,
) -> Result<bool, &'static str> {
    descends_from_live_sessions(state, peer, false).await
}

/// Returns `true` only when the store confirms `(session_id, workspace_id)` has
/// neither a current agent owner nor any historical recorded agent binding.
/// Fails closed (`false`) if the store cannot confirm emptiness.
pub(crate) async fn is_confirmed_unbound_session(
    state: &ServiceState,
    session: &AgentSpawnParentV1,
) -> bool {
    match session_owners(state, &session.session_id, Some(&session.workspace_id), 1).await {
        Some(owners) if owners.is_empty() => {}
        _ => return false,
    }
    matches!(
        state
            .store
            .recorded_session_agents(std::slice::from_ref(session))
            .await,
        Ok(recorded) if recorded.is_empty()
    )
}

/// Returns `Ok(true)` if `peer` is or descends from a started agent host or a
/// live agent Hmux session (any non-shell provider session, or any `local-shell`
/// / `shell` session — Managed or Standalone — that is not confirmed unbound in
/// the store), failing closed on unreadable catalogs or uncertain process walks.
pub(crate) async fn is_live_agent_session_descendant(
    state: &ServiceState,
    peer: &ProcessDescriptor,
) -> Result<bool, &'static str> {
    descends_from_live_sessions(state, peer, true).await
}

async fn is_unbound_plain_shell_session(
    state: &ServiceState,
    descriptor: &hmux_client::SessionDescriptor,
) -> bool {
    if !matches!(descriptor.provider_id.as_str(), "local-shell" | "shell") {
        return false;
    }
    let session = AgentSpawnParentV1 {
        session_id: descriptor.session_id.clone(),
        workspace_id: descriptor.workspace_id.clone(),
    };
    is_confirmed_unbound_session(state, &session).await
}

async fn descends_from_live_sessions(
    state: &ServiceState,
    peer: &ProcessDescriptor,
    agent_sessions_only: bool,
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
    let descriptors = tokio::task::spawn_blocking(move || {
        hmux_client::LocalSessionCatalog::new(&discovery_root)
            .list()
            .map_err(|_| "hmux_unreadable")
    })
    .await
    .map_err(|_| "processes_unreadable")??;
    for descriptor in descriptors {
        if descriptor.lifecycle == hmux_client::SessionLifecycle::Ready
            && (!agent_sessions_only || !is_unbound_plain_shell_session(state, &descriptor).await)
        {
            roots.push(descriptor.host_process);
            roots.push(descriptor.provider_process);
        }
    }
    if roots.is_empty() {
        return Ok(false);
    }
    let peer = peer.clone();
    tokio::task::spawn_blocking(move || walk_parents_to_roots(&peer, &roots, true))
        .await
        .map_err(|_| "processes_unreadable")?
}

fn is_plain_shell_provider(provider_id: &str) -> bool {
    matches!(provider_id, "local-shell" | "shell")
}

/// Only a shell provider whose store lookup succeeded and confirmed zero bound
/// agents counts as a plain Dure terminal pane. An unreadable store (`None`)
/// fails closed (`false`) so an agent's session is never mistaken for a person.
fn is_plain_shell_session(
    provider_id: &str,
    owners: Option<&[dure_app::AgentCheckpointBindingAuthorityV1]>,
) -> bool {
    is_plain_shell_provider(provider_id) && matches!(owners, Some([]))
}

/// Like [`is_any_live_agent_descendant`], except a plain Dure terminal pane
/// (`provider_id` is `"local-shell"` or `"shell"` with the store confirming no
/// agent bound to its session) is treated as the person's terminal rather than
/// an agent session. Still fails closed if the session catalog, store lookup,
/// or OS process tree cannot be read.
pub(crate) async fn is_live_agent_descendant_excluding_plain_shell(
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
    let descriptors = tokio::task::spawn_blocking(move || {
        hmux_client::LocalSessionCatalog::new(&discovery_root)
            .list()
            .map_err(|_| "hmux_unreadable")
    })
    .await
    .map_err(|_| "processes_unreadable")??;

    for descriptor in descriptors {
        if descriptor.lifecycle != hmux_client::SessionLifecycle::Ready {
            continue;
        }
        let is_plain_shell = if is_plain_shell_provider(&descriptor.provider_id) {
            let owners = crate::agent_runtime_session_lookup::session_owners(
                state,
                &descriptor.session_id,
                Some(&descriptor.workspace_id),
                1,
            )
            .await;
            is_plain_shell_session(&descriptor.provider_id, owners.as_deref())
        } else {
            false
        };
        if !is_plain_shell {
            roots.push(descriptor.host_process);
            roots.push(descriptor.provider_process);
        }
    }
    if roots.is_empty() {
        return Ok(false);
    }
    let peer = peer.clone();
    tokio::task::spawn_blocking(move || walk_parents_to_roots(&peer, &roots, true))
        .await
        .map_err(|_| "processes_unreadable")?
}

/// Returns the verified `(workspace_id, session_id)` chain (innermost first) of
/// live, standalone Hmux sessions whose host or provider process is `peer` or
/// an exact ancestor of `peer`. Walks the full ancestor chain up to the root
/// and fails closed (`Ok(Vec::new())`) if any ancestor belongs to a
/// `StartedHosts` agent host or a non-standalone (`SessionClass::Managed`)
/// Hmux session so a stale, rebound, nested, or post-restart managed agent
/// never falls back to a standalone session identity.
pub(crate) async fn calling_hmux_session(
    state: &ServiceState,
    peer: &Peer,
) -> Result<Vec<(String, String)>, &'static str> {
    let discovery_root = state.hmux_identity.discovery_root.clone();
    let launcher = state.credential_aware_workflow_launcher.clone();
    let process = peer.0.clone();
    tokio::task::spawn_blocking(move || {
        let descriptors = hmux_client::LocalSessionCatalog::new(&discovery_root)
            .list()
            .map_err(|_| "hmux_unreadable")?;
        let mut sessions: Vec<(ProcessDescriptor, Option<(String, String)>)> = Vec::new();
        for descriptor in descriptors {
            let started = launcher.agent_of_host(&descriptor.host_process).is_some()
                || launcher
                    .agent_of_host(&descriptor.provider_process)
                    .is_some();
            let is_standalone = descriptor.session_class == hmux_client::SessionClass::Standalone;
            if descriptor.lifecycle == hmux_client::SessionLifecycle::Ready
                && is_standalone
                && !started
            {
                let key = Some((descriptor.workspace_id, descriptor.session_id));
                sessions.push((descriptor.host_process, key.clone()));
                sessions.push((descriptor.provider_process, key));
            } else if !is_standalone || started {
                sessions.push((descriptor.host_process, None));
                sessions.push((descriptor.provider_process, None));
            }
        }
        if sessions.is_empty() {
            return Ok(Vec::new());
        }
        standalone_sessions_in_chain_with(
            &process,
            |at| launcher.agent_of_host(at).is_some(),
            &sessions,
            || hmux_client::exact_local_process_generation(process.process_id).ok(),
            crate::held_process::parent_of,
        )
    })
    .await
    .map_err(|_| "processes_unreadable")?
}

fn standalone_sessions_in_chain_with<E>(
    peer: &ProcessDescriptor,
    is_started_host: impl Fn(&ProcessDescriptor) -> bool,
    sessions: &[(ProcessDescriptor, Option<(String, String)>)],
    connected: impl Fn() -> Option<ProcessDescriptor>,
    mut parent_of: impl FnMut(&ProcessDescriptor) -> Result<Option<ProcessDescriptor>, E>,
) -> Result<Vec<(String, String)>, &'static str> {
    if connected().as_ref() != Some(peer) {
        return Err("processes_unreadable");
    }
    let mut at = peer.clone();
    let mut matched: Vec<(String, String)> = Vec::new();
    for _ in 0..MOST_PARENTS {
        if is_started_host(&at) {
            return Ok(Vec::new());
        }
        for (root, key) in sessions {
            if root != &at {
                continue;
            }
            let Some(key) = key else {
                return Ok(Vec::new());
            };
            if !matched.contains(key) {
                matched.push(key.clone());
            }
        }
        match parent_of(&at).map_err(|_| "processes_unreadable")? {
            Some(parent) => at = parent,
            None => {
                return if connected().as_ref() == Some(peer) {
                    Ok(matched)
                } else {
                    Err("processes_unreadable")
                };
            }
        }
    }
    Err("processes_unreadable")
}

enum AncestorWalk<T> {
    Found(T),
    ReachedTop,
    Uncertain,
}

/// Single owner for walking a peer's exact parent chain up to `MOST_PARENTS`
/// levels, verifying the peer generation before and after the walk.
fn exact_ancestor_with<T, E>(
    peer: &ProcessDescriptor,
    identify: impl Fn(&ProcessDescriptor) -> Option<T>,
    connected: impl Fn() -> Option<ProcessDescriptor>,
    mut parent_of: impl FnMut(&ProcessDescriptor) -> Result<Option<ProcessDescriptor>, E>,
) -> Result<AncestorWalk<T>, &'static str> {
    if connected().as_ref() != Some(peer) {
        return Ok(AncestorWalk::Uncertain);
    }
    let mut at = peer.clone();
    for _ in 0..MOST_PARENTS {
        if let Some(found) = identify(&at) {
            return Ok(if connected().as_ref() == Some(peer) {
                AncestorWalk::Found(found)
            } else {
                AncestorWalk::Uncertain
            });
        }
        match parent_of(&at).map_err(|_| "processes_unreadable")? {
            Some(parent) => at = parent,
            None => {
                return Ok(if connected().as_ref() == Some(peer) {
                    AncestorWalk::ReachedTop
                } else {
                    AncestorWalk::Uncertain
                });
            }
        }
    }
    Ok(AncestorWalk::Uncertain)
}

fn exact_ancestor<T>(
    peer: &ProcessDescriptor,
    identify: impl Fn(&ProcessDescriptor) -> Option<T>,
) -> Result<Option<T>, &'static str> {
    match exact_ancestor_with(
        peer,
        identify,
        || hmux_client::exact_local_process_generation(peer.process_id).ok(),
        crate::held_process::parent_of,
    )? {
        AncestorWalk::Found(found) => Ok(Some(found)),
        AncestorWalk::ReachedTop | AncestorWalk::Uncertain => Ok(None),
    }
}

/// Walks `peer`'s parent chain against `roots`, returning `Ok(true)` when a
/// root matches OR (when `fail_closed_on_uncertain` is true) when the peer
/// changed or `MOST_PARENTS` was exhausted without reaching the top.
fn walk_parents_to_roots(
    peer: &ProcessDescriptor,
    roots: &[ProcessDescriptor],
    fail_closed_on_uncertain: bool,
) -> Result<bool, &'static str> {
    walk_parents_with(
        peer,
        roots,
        fail_closed_on_uncertain,
        || hmux_client::exact_local_process_generation(peer.process_id).ok(),
        crate::held_process::parent_of,
    )
}

fn walk_parents_with<E>(
    peer: &ProcessDescriptor,
    roots: &[ProcessDescriptor],
    fail_closed_on_uncertain: bool,
    connected: impl Fn() -> Option<ProcessDescriptor>,
    parent_of: impl FnMut(&ProcessDescriptor) -> Result<Option<ProcessDescriptor>, E>,
) -> Result<bool, &'static str> {
    Ok(
        match exact_ancestor_with(
            peer,
            |at| roots.contains(at).then_some(()),
            connected,
            parent_of,
        )? {
            AncestorWalk::Found(()) => true,
            AncestorWalk::ReachedTop => false,
            AncestorWalk::Uncertain => fail_closed_on_uncertain,
        },
    )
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
        match exact_ancestor_with(
            &process,
            |at| launcher.agent_of_host(at).map(|agent| (agent, at.clone())),
            || hmux_client::exact_local_process_generation(process.process_id).ok(),
            crate::held_process::parent_of,
        )? {
            AncestorWalk::Found(found) => Ok(Some(found)),
            AncestorWalk::ReachedTop => Ok(None),
            // No matching Host can mean a person only if the walk reached the
            // top and the same caller survived. A reused process ID or deep
            // parent chain never grants permission.
            AncestorWalk::Uncertain => Err("processes_unreadable"),
        }
    })
    .await
    .map_err(|_| "processes_unreadable")??;
    let Some((agent, host)) = identified else {
        // Also deny any caller descending from a live Hmux session that is not
        // in StartedHosts (e.g., an imported/standalone session or one surviving
        // an ungraceful backend restart), so it can never pose as the person.
        if is_any_live_agent_descendant(state, &peer.0).await? {
            return Err("not_the_agent");
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(pid: u32) -> ProcessDescriptor {
        ProcessDescriptor {
            process_id: pid,
            start_marker: format!("start-{pid}"),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn a_connection_counts_only_while_the_program_that_opened_it_holds_it() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("backend.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let _app = LocalStream::connect(&path).await.unwrap();
        let (backend, _) = listener.accept().await.unwrap();
        let opened = dure_backend_client::peer::program(&backend).unwrap();
        assert!(is_still(Some(&opened), &backend));
        assert!(!is_still(Some(&opened.of_another_process()), &backend));
        // The system didn't say when it was accepted.
        assert!(!is_still(None, &backend));
        // A connection the system names no program for.
        let (unnamed, _other) = LocalStream::pair().unwrap();
        assert!(!is_still(Some(&opened), &unnamed));
    }

    #[test]
    fn parent_walk_past_most_parents_fails_closed_for_agent_descendant_exclusion() {
        let peer = desc(200);
        let unrelated_root = [desc(999)];
        let deep_parent = |node: &ProcessDescriptor| -> Result<Option<ProcessDescriptor>, ()> {
            Ok((node.process_id > 1).then(|| desc(node.process_id - 1)))
        };
        // 200 -> 199 -> ... exceeds MOST_PARENTS (64) without reaching top:
        // proving "NOT an agent descendant" must fail closed (true), while
        // proving "IS this specific agent" must refuse (false).
        assert_eq!(
            walk_parents_with(
                &peer,
                &unrelated_root,
                true,
                || Some(peer.clone()),
                deep_parent
            ),
            Ok(true)
        );
        assert_eq!(
            walk_parents_with(
                &peer,
                &unrelated_root,
                false,
                || Some(peer.clone()),
                deep_parent
            ),
            Ok(false)
        );

        // Reaching top within MOST_PARENTS without matching a root returns false.
        let shallow_peer = desc(5);
        assert_eq!(
            walk_parents_with(
                &shallow_peer,
                &unrelated_root,
                true,
                || Some(shallow_peer.clone()),
                deep_parent
            ),
            Ok(false)
        );
    }

    #[test]
    fn unreadable_store_never_counts_as_plain_shell_session() {
        assert!(!is_plain_shell_session("local-shell", None));
        assert!(!is_plain_shell_session("shell", None));
        assert!(is_plain_shell_session("local-shell", Some(&[])));
        assert!(is_plain_shell_session("shell", Some(&[])));
        assert!(!is_plain_shell_session("claude", Some(&[])));
    }

    #[test]
    fn standalone_session_walk_rejects_managed_and_started_ancestors_and_nested_chains() {
        // Chain: peer(10) -> inner_standalone(9) -> outer(8) -> root(1).
        let peer = desc(10);
        let parent_of = |node: &ProcessDescriptor| -> Result<Option<ProcessDescriptor>, ()> {
            Ok(match node.process_id {
                10 => Some(desc(9)),
                9 => Some(desc(8)),
                8 => Some(desc(1)),
                _ => None,
            })
        };

        // Pure nested standalone sessions return innermost first.
        let nested_standalone = vec![
            (desc(9), Some(("ws-in".into(), "sess-in".into()))),
            (desc(8), Some(("ws-out".into(), "sess-out".into()))),
        ];
        assert_eq!(
            standalone_sessions_in_chain_with(
                &peer,
                |_| false,
                &nested_standalone,
                || Some(peer.clone()),
                parent_of,
            ),
            Ok(vec![
                ("ws-in".into(), "sess-in".into()),
                ("ws-out".into(), "sess-out".into()),
            ])
        );

        // Nested standalone descending from a StartedHosts ancestor fails closed.
        assert_eq!(
            standalone_sessions_in_chain_with(
                &peer,
                |at| at == &desc(8),
                &nested_standalone,
                || Some(peer.clone()),
                parent_of,
            ),
            Ok(Vec::new())
        );

        // Nested standalone descending from a Managed Hmux session (None) fails closed.
        let under_managed = vec![
            (desc(9), Some(("ws-in".into(), "sess-in".into()))),
            (desc(8), None),
        ];
        assert_eq!(
            standalone_sessions_in_chain_with(
                &peer,
                |_| false,
                &under_managed,
                || Some(peer.clone()),
                parent_of,
            ),
            Ok(Vec::new())
        );

        // Deep chain exceeding MOST_PARENTS fails closed with processes_unreadable.
        let deep_peer = desc(200);
        let deep_parent = |node: &ProcessDescriptor| -> Result<Option<ProcessDescriptor>, ()> {
            Ok((node.process_id > 1).then(|| desc(node.process_id - 1)))
        };
        assert_eq!(
            standalone_sessions_in_chain_with(
                &deep_peer,
                |_| false,
                &[(desc(200), Some(("ws".into(), "sess".into())))],
                || Some(deep_peer.clone()),
                deep_parent,
            ),
            Err("processes_unreadable")
        );
    }
}
