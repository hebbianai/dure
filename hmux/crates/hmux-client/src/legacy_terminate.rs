use crate::{ClientError, ProcessDescriptor, SessionDescriptor};
use hmux_local_platform::peer_attestation::ColocatedSameUserPeer;
#[cfg(not(target_os = "macos"))]
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::io;
use std::thread;
use std::time::{Duration, Instant};

mod platform;
#[cfg(not(target_os = "macos"))]
use platform::process_group;
#[cfg(any(target_os = "macos", target_os = "ios"))]
use platform::signal_process_generation;
use platform::{
    observe_process, parse_platform_start_marker, preflight_process_generation,
    process_exit_finished, process_ids, process_is_stopped, process_is_stopped_or_zombie,
    process_session, verify_host_executable,
};
#[cfg(target_os = "macos")]
use platform::{process_unique_generation_is_current, process_unique_identity};

/// A bounded snapshot for discovery only. A PID is not a process identity.
pub fn local_process_ids() -> io::Result<Vec<libc::pid_t>> {
    process_ids()
}

const PROCESS_START_TOLERANCE: Duration = Duration::from_secs(2);
const FREEZE_ROUNDS: usize = 4;
const REQUIRED_STABLE_SNAPSHOTS: usize = 2;
const PROCESS_STATE_POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Linux applies a SIGSTOP, like a SIGKILL, only when it next runs the
/// process, so a loaded machine delays both alike: each freeze round waits as
/// long as the kill does for its signals to take effect.
#[cfg(not(target_os = "macos"))]
const FREEZE_VERIFICATION_TIMEOUT: Duration = KILL_VERIFICATION_TIMEOUT;
const THAW_VERIFICATION_TIMEOUT: Duration = Duration::from_millis(250);
const KILL_VERIFICATION_TIMEOUT: Duration = Duration::from_secs(1);
const REQUIRED_EMPTY_SNAPSHOTS: usize = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ProcessObservation {
    process_id: u32,
    parent_process_id: u32,
    process_group_id: u32,
    process_session_id: u32,
    start_unix_ms: u64,
    platform_start_identity: PlatformStartIdentity,
    /// The whole process finished exiting: it can no longer run, and the
    /// kernel already closed its files and with them their `flock`s. Only its
    /// process-table entry is left until it is reaped. Read from the same
    /// kernel snapshot as the identity above, so it never describes a process
    /// that reused the id.
    exited: bool,
}

/// Empty on a platform with no process adapter, and deliberately so. The only
/// producers are `observe_process` and `parse_platform_start_marker`, both of
/// which give up there, so a placeholder variant would be a value nothing can
/// ever hold — and the compiler says as much.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PlatformStartIdentity {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    MacOs {
        unique_id: u64,
        id_version: i32,
        seconds: u64,
        microseconds: u32,
    },
    #[cfg(target_os = "linux")]
    Linux { boot_id: u128, ticks: u64 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProcessStartMarker {
    SpawnedAfter {
        process_id: u32,
        unix_ms: u64,
    },
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    MacOsUnique {
        unique_id: u64,
        seconds: u64,
        microseconds: u32,
    },
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    MacOsUniqueV2 {
        unique_id: u64,
        id_version: i32,
        seconds: u64,
        microseconds: u32,
    },
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    MacOsLegacy {
        seconds: u64,
        microseconds: u32,
    },
    #[cfg(target_os = "linux")]
    PlatformExact(PlatformStartIdentity),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(target_os = "macos", target_os = "ios"))]
enum ProcessGenerationPreflight {
    Current,
    Absent,
    ExitInProgress,
}
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
type ProcessGenerationPreflight = std::convert::Infallible;

/// Captures the exact OS generation of one local process for durable
/// discovery. Unlike the legacy `pid-unix_ms` marker, this identity does not
/// depend on how long process startup took before the descriptor was written.
pub fn exact_local_process_generation(process_id: u32) -> Result<ProcessDescriptor, ClientError> {
    checked_process_id(process_id)?;
    let observed =
        observe_process(process_id).map_err(|reason| verification_refused("process", reason))?;
    if observed.process_id != process_id {
        return Err(verification_refused(
            "process",
            io::Error::other("observed process id changed"),
        ));
    }
    Ok(ProcessDescriptor {
        process_id,
        start_marker: platform_start_marker(observed.platform_start_identity),
    })
}

/// The parent of exactly `process`, as the kernel says now, or `None` when
/// it is the system's first process or has none.
///
/// Each process is read from the OS itself, never from a process table that
/// another process serves. Refused when `process` no longer holds its ID, and
/// when the process now holding the parent's ID is not its parent: on macOS
/// by the parent's generation, which the kernel keeps with each process;
/// everywhere because a parent starts before its child, which one given the
/// ID after the real parent ended does not. `process` is read again after its
/// parent, so a parent it lost meanwhile is not named.
pub fn exact_local_process_parent(
    process: &ProcessDescriptor,
) -> Result<Option<ProcessDescriptor>, ClientError> {
    let refused = |reason: &'static str| verification_refused("parent", io::Error::other(reason));
    let exact = |expected: &ProcessDescriptor| {
        let observed = observe_process(expected.process_id)
            .map_err(|reason| verification_refused("process", reason))?;
        let same = observed.process_id == expected.process_id
            && platform_start_marker(observed.platform_start_identity) == expected.start_marker;
        same.then_some(observed)
            .ok_or_else(|| refused("the process no longer holds its id"))
    };
    let child = exact(process)?;
    let parent_id = child.parent_process_id;
    if parent_id <= 1 || parent_id == process.process_id {
        return Ok(None);
    }
    let parent =
        observe_process(parent_id).map_err(|reason| verification_refused("parent", reason))?;
    if parent.process_id != parent_id || parent.start_unix_ms > child.start_unix_ms {
        return Err(refused(
            "the process with the parent's id started after the child",
        ));
    }
    #[cfg(target_os = "macos")]
    {
        let PlatformStartIdentity::MacOs { unique_id, .. } = parent.platform_start_identity;
        let lineage = process_unique_identity(process.process_id)
            .map_err(|reason| verification_refused("process", reason))?;
        if lineage.parent_unique_id != unique_id {
            return Err(refused(
                "the process with the parent's id is another generation",
            ));
        }
    }
    if exact(process)?.parent_process_id != parent_id {
        return Err(refused("the process changed parents while it was read"));
    }
    Ok(Some(ProcessDescriptor {
        process_id: parent_id,
        start_marker: platform_start_marker(parent.platform_start_identity),
    }))
}

/// When the kernel started exactly `process`, by the wall clock.
pub fn exact_process_start_unix_ms(process: &ProcessDescriptor) -> Result<u64, ClientError> {
    observe_process(process.process_id)
        .and_then(|observed| verify_process(process, observed))
        .map(|observed| observed.start_unix_ms)
        .map_err(|reason| verification_refused("process", reason))
}

/// The unique ID in an exact macOS start marker.
#[cfg(target_os = "macos")]
fn exact_unique_id(process: &ProcessDescriptor) -> io::Result<u64> {
    match parse_start_marker(&process.start_marker)? {
        ProcessStartMarker::MacOsUnique { unique_id, .. } => Ok(unique_id),
        _ => Err(io::Error::other("process start marker is not exact")),
    }
}

/// Whether exactly `process` still has its PID.
#[cfg(target_os = "macos")]
pub(crate) fn exact_generation_is_current(process: &ProcessDescriptor) -> io::Result<bool> {
    process_unique_generation_is_current(process.process_id, exact_unique_id(process)?)
}

/// Signals exactly `process`; false when it has ended.
#[cfg(target_os = "macos")]
pub(crate) fn signal_exact_generation(
    process: &ProcessDescriptor,
    signal: libc::c_int,
) -> io::Result<bool> {
    // A process that is gone reads as signalled below, so ask first.
    Ok(exact_generation_is_current(process)?
        && signal_process_generation(process.process_id, exact_unique_id(process)?, signal)?)
}

fn platform_start_marker(identity: PlatformStartIdentity) -> String {
    match identity {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        PlatformStartIdentity::MacOs {
            unique_id,
            seconds,
            microseconds,
            ..
        } => format!("macos-proc-unique-v3:{unique_id}:{seconds}:{microseconds}"),
        #[cfg(target_os = "linux")]
        PlatformStartIdentity::Linux { boot_id, ticks } => {
            format!("linux-proc-start-v2:{boot_id:032x}:{ticks}")
        }
    }
}

/// Signals the session's process group.
///
/// Takes a colocation witness **by argument** because pids only mean anything
/// on the kernel that issued them. This function reads the local process table
/// with ids that came from a manifest; if that manifest could ever describe
/// another machine, the ids would name unrelated local processes and the kill
/// would land on them. Requiring the witness makes that a compile error at
/// every call site rather than a silent wrong answer once a relay exists.
pub(crate) fn terminate_verified_process_session(
    _colocation: &ColocatedSameUserPeer,
    descriptor: &SessionDescriptor,
) -> Result<(), ClientError> {
    if !local_process_generation_retained(&descriptor.provider_process)? {
        return Ok(());
    }
    VerifiedStandaloneProcesses::inspect(descriptor)?.terminate()
}

/// Signals the Host process. Same reasoning as
/// [`terminate_verified_process_session`].
pub(crate) fn terminate_verified_host(
    _colocation: &ColocatedSameUserPeer,
    descriptor: &SessionDescriptor,
) -> Result<(), ClientError> {
    require_provider_terminated(&descriptor.provider_process)?;
    if process_generation_is_absent(&descriptor.host_process)? {
        return Ok(());
    }
    let host = observe_process(descriptor.host_process.process_id)
        .and_then(|observed| verify_process(&descriptor.host_process, observed))
        .map_err(|reason| verification_refused("Host", reason))?;
    if host.process_group_id != host.process_id || host.process_session_id != host.process_id {
        return Err(verification_refused(
            "Host",
            io::Error::other("Host no longer owns its process group and POSIX session"),
        ));
    }
    verify_host_executable(host.process_id)?;

    let host_process = checked_process_id(host.process_id)?;
    // SAFETY: getpgrp has no arguments and dereferences no memory.
    let caller_group = unsafe { libc::getpgrp() };
    if host_process == caller_group {
        return Err(verification_refused(
            "Host",
            io::Error::other("Host process group aliases the caller"),
        ));
    }
    signal_verified_host(
        &descriptor.host_process,
        caller_group,
        host_process,
        libc::SIGTERM,
    )?;
    if wait_until_process_exited(&descriptor.host_process, Duration::from_millis(500))? {
        return Ok(());
    }
    signal_verified_host(
        &descriptor.host_process,
        caller_group,
        host_process,
        libc::SIGKILL,
    )?;
    if wait_until_process_exited(&descriptor.host_process, Duration::from_secs(1))? {
        return Ok(());
    }
    Err(ClientError::transport(
        "hmux_legacy_termination_incomplete",
        "legacy Hmux Host remained alive after verified termination",
    ))
}

struct VerifiedStandaloneProcesses {
    host: ProcessDescriptor,
    provider: ProcessDescriptor,
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct MacProcessGeneration {
    process_id: u32,
    unique_id: u64,
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct MacProcessLineage {
    generation: MacProcessGeneration,
    parent_unique_id: u64,
}

impl VerifiedStandaloneProcesses {
    fn inspect(descriptor: &SessionDescriptor) -> Result<Self, ClientError> {
        let host = observe_process(descriptor.host_process.process_id)
            .and_then(|observed| verify_process(&descriptor.host_process, observed))
            .map_err(|reason| verification_refused("Host", reason))?;
        let provider = observe_process(descriptor.provider_process.process_id)
            .and_then(|observed| verify_process(&descriptor.provider_process, observed))
            .map_err(|reason| verification_refused("provider", reason))?;

        verify_process_tree(host, provider)?;
        if provider.process_session_id == current_process_session()? {
            return Err(verification_refused(
                "provider",
                io::Error::other("provider POSIX session aliases the caller"),
            ));
        }
        verify_host_executable(host.process_id)?;

        Ok(Self {
            host: descriptor.host_process.clone(),
            provider: descriptor.provider_process.clone(),
        })
    }

    fn terminate(&self) -> Result<(), ClientError> {
        #[cfg(target_os = "macos")]
        {
            self.terminate_macos_generations()
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.terminate_posix_groups()
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn terminate_posix_groups(&self) -> Result<(), ClientError> {
        self.revalidate()?;
        let leader = checked_process_id(self.provider.process_id)?;
        // SAFETY: getpgrp has no arguments and dereferences no memory.
        let caller_group = unsafe { libc::getpgrp() };
        let mut stopped = BTreeSet::new();
        let killable = match freeze_provider_process_session(leader, caller_group, &mut stopped) {
            Ok(true) => self.revalidate(),
            Ok(false) => Err(ClientError::transport(
                "hmux_legacy_termination_incomplete",
                "legacy Hmux provider termination stopped before kill because a complete frozen process-session census could not be proven",
            )),
            Err(error) => Err(termination_failed(error)),
        };
        if let Err(error) = killable {
            resume_stopped_groups(leader, caller_group, &stopped)?;
            return Err(error);
        }
        let process_session_terminated =
            kill_provider_process_session(leader, caller_group, KILL_VERIFICATION_TIMEOUT)
                .map_err(termination_failed)?;
        let provider_terminated = require_provider_terminated(&self.provider).is_ok();
        if !process_session_terminated || !provider_terminated {
            return Err(ClientError::transport(
                "hmux_legacy_termination_incomplete",
                "legacy Hmux provider termination could not prove complete process-session cleanup",
            ));
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn terminate_macos_generations(&self) -> Result<(), ClientError> {
        self.revalidate()?;
        let leader = checked_process_id(self.provider.process_id)?;
        let provider = observe_process(self.provider.process_id)
            .and_then(|observed| verify_process(&self.provider, observed))
            .map_err(|reason| verification_refused("provider", reason))?;
        let PlatformStartIdentity::MacOs {
            unique_id: leader_unique_id,
            ..
        } = provider.platform_start_identity;
        let mut captured = BTreeSet::new();
        let mut stopped = BTreeSet::new();
        let leader_generation = MacProcessGeneration {
            process_id: self.provider.process_id,
            unique_id: leader_unique_id,
        };
        let mut leader_retired = false;

        // A stable cut can be invalidated by an external SIGCONT immediately
        // after it is observed. Keep the exact leader alive as the census
        // anchor, retire descendants, and then census again before crossing
        // the leader's destructive boundary.
        for _ in 0..FREEZE_ROUNDS {
            let mut stable_snapshots = 0;
            let mut failure = None;
            for _ in 0..FREEZE_ROUNDS {
                if let Err(error) = self.revalidate() {
                    failure = Some(error);
                    break;
                }
                let snapshot =
                    match macos_provider_generations(leader, leader_unique_id, &captured, true) {
                        Ok(snapshot) => snapshot,
                        Err(error) => {
                            failure = Some(termination_failed(error));
                            break;
                        }
                    };
                let changed = !snapshot.is_subset(&captured);
                captured.extend(snapshot);
                let descendants = macos_provider_descendants(&captured, leader_generation);
                if let Some(error) = stop_macos_generations(&descendants, &mut stopped) {
                    failure = Some(termination_failed(error));
                    break;
                }
                let frozen = match macos_generations_are_frozen(&descendants) {
                    Ok(frozen) => frozen,
                    Err(error) => {
                        failure = Some(termination_failed(error));
                        break;
                    }
                };
                let after =
                    match macos_provider_generations(leader, leader_unique_id, &captured, true) {
                        Ok(after) => after,
                        Err(error) => {
                            failure = Some(termination_failed(error));
                            break;
                        }
                    };
                if frozen && !changed && after.is_subset(&captured) {
                    stable_snapshots += 1;
                } else {
                    captured.extend(after);
                    stable_snapshots = 0;
                }
                if stable_snapshots >= REQUIRED_STABLE_SNAPSHOTS {
                    // Recheck both the frozen state and the leader-anchored
                    // census at the final cut. A SIGCONT/fork between the two
                    // stable samples sends the algorithm back through freeze.
                    if let Err(error) = self.revalidate() {
                        failure = Some(error);
                        break;
                    }
                    let final_descendants =
                        macos_provider_descendants(&captured, leader_generation);
                    let final_frozen = match macos_generations_are_frozen(&final_descendants) {
                        Ok(frozen) => frozen,
                        Err(error) => {
                            failure = Some(termination_failed(error));
                            break;
                        }
                    };
                    let final_snapshot =
                        match macos_provider_generations(leader, leader_unique_id, &captured, true)
                        {
                            Ok(snapshot) => snapshot,
                            Err(error) => {
                                failure = Some(termination_failed(error));
                                break;
                            }
                        };
                    if macos_frozen_cut_is_stable(&captured, final_frozen, &final_snapshot) {
                        break;
                    }
                    captured.extend(final_snapshot);
                    stable_snapshots = 0;
                }
            }

            if let Some(error) = failure {
                return abort_macos_termination(&stopped, error);
            }
            if stable_snapshots < REQUIRED_STABLE_SNAPSHOTS {
                return abort_macos_termination(
                    &stopped,
                    ClientError::transport(
                        "hmux_legacy_termination_incomplete",
                        "legacy Hmux provider termination stopped before kill because a complete exact-generation census could not be proven",
                    ),
                );
            }
            if !captured.contains(&leader_generation) {
                return abort_macos_termination(
                    &stopped,
                    verification_refused(
                        "provider",
                        io::Error::other("provider leader is absent from the frozen census"),
                    ),
                );
            }

            let descendants = macos_provider_descendants(&captured, leader_generation);
            if let Some(error) = signal_macos_generations_best_effort(&descendants, libc::SIGKILL) {
                return abort_macos_termination(&stopped, termination_failed(error));
            }
            match wait_for_macos_generations_gone(&descendants, KILL_VERIFICATION_TIMEOUT) {
                Ok(true) => {}
                Ok(false) => {
                    return abort_macos_termination(
                        &stopped,
                        ClientError::transport(
                            "hmux_legacy_termination_incomplete",
                            "legacy Hmux provider descendants remained alive after exact termination",
                        ),
                    );
                }
                Err(error) => {
                    return abort_macos_termination(&stopped, termination_failed(error));
                }
            }

            if let Err(error) = self.revalidate() {
                return abort_macos_termination(&stopped, error);
            }
            let after_descendants =
                match macos_provider_generations(leader, leader_unique_id, &captured, true) {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        return abort_macos_termination(&stopped, termination_failed(error));
                    }
                };
            captured.extend(after_descendants.iter().copied());
            if after_descendants == BTreeSet::from([leader_generation]) {
                match signal_process_generation(
                    leader_generation.process_id,
                    leader_generation.unique_id,
                    libc::SIGKILL,
                ) {
                    Ok(_) => {
                        leader_retired = true;
                        break;
                    }
                    Err(error) => {
                        return abort_macos_termination(&stopped, termination_failed(error));
                    }
                }
            }
        }

        if !leader_retired {
            return abort_macos_termination(
                &stopped,
                ClientError::transport(
                    "hmux_legacy_termination_incomplete",
                    "legacy Hmux provider kept creating exact descendants during bounded termination",
                ),
            );
        }

        // The leader can be externally resumed for the few instructions
        // between the final census and SIGKILL. Once it is retired no new
        // descendants can be created, so sweep exact lineage/session members
        // to two consecutive empty snapshots before reporting success.
        let mut empty_snapshots = 0;
        let mut cleanup_error = None;
        for _ in 0..FREEZE_ROUNDS {
            let remaining =
                match macos_provider_generations(leader, leader_unique_id, &captured, false) {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        cleanup_error.get_or_insert(error);
                        continue;
                    }
                };
            if remaining.is_empty() {
                empty_snapshots += 1;
                if empty_snapshots >= REQUIRED_STABLE_SNAPSHOTS {
                    break;
                }
                continue;
            }
            empty_snapshots = 0;
            captured.extend(remaining.iter().copied());
            if let Some(error) = signal_macos_generations_best_effort(&remaining, libc::SIGKILL) {
                cleanup_error.get_or_insert(error);
            }
        }
        let all_captured_gone =
            wait_for_macos_generations_gone(&captured, KILL_VERIFICATION_TIMEOUT).unwrap_or(false);
        if cleanup_error.is_some()
            || empty_snapshots < REQUIRED_STABLE_SNAPSHOTS
            || !all_captured_gone
            || require_provider_terminated(&self.provider).is_err()
        {
            let primary = cleanup_error.map_or_else(
                || {
                    ClientError::transport(
                        "hmux_legacy_termination_incomplete",
                        "legacy Hmux provider termination could not prove exact process-generation cleanup",
                    )
                },
                termination_failed,
            );
            return abort_macos_termination(&stopped, primary);
        }
        Ok(())
    }

    fn revalidate(&self) -> Result<(), ClientError> {
        let host = observe_process(self.host.process_id)
            .and_then(|observed| verify_process(&self.host, observed))
            .map_err(|reason| verification_refused("Host", reason))?;
        let provider = observe_process(self.provider.process_id)
            .and_then(|observed| verify_process(&self.provider, observed))
            .map_err(|reason| verification_refused("provider", reason))?;
        verify_process_tree(host, provider)
    }
}

#[cfg(target_os = "macos")]
fn macos_provider_generations(
    leader: libc::pid_t,
    leader_unique_id: u64,
    known: &BTreeSet<MacProcessGeneration>,
    require_live_leader: bool,
) -> io::Result<BTreeSet<MacProcessGeneration>> {
    let leader_id = u32::try_from(leader)
        .map_err(|_| io::Error::other("provider leader process id is out of range"))?;
    if require_live_leader && !process_unique_generation_is_current(leader_id, leader_unique_id)? {
        return Err(io::Error::other(
            "provider leader generation changed during process census",
        ));
    }
    let mut lineages = Vec::new();
    for process in process_ids()? {
        if process <= 1 {
            continue;
        }
        let process_id = u32::try_from(process)
            .map_err(|_| io::Error::other("provider member process id is out of range"))?;
        let identity = match process_unique_identity(process_id) {
            Ok(identity) => identity,
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => continue,
            Err(error) => return Err(error),
        };
        lineages.push(MacProcessLineage {
            generation: MacProcessGeneration {
                process_id,
                unique_id: identity.unique_id,
            },
            parent_unique_id: identity.parent_unique_id,
        });
    }

    let mut readable = BTreeSet::new();
    let mut outside_session = BTreeSet::new();
    let mut permission_denied = BTreeSet::new();
    for lineage in &lineages {
        let observed = match observe_process(lineage.generation.process_id) {
            Ok(observed) => observed,
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => continue,
            Err(error) if error.raw_os_error() == Some(libc::EPERM) => {
                permission_denied.insert(lineage.generation);
                continue;
            }
            Err(error) => return Err(error),
        };
        let PlatformStartIdentity::MacOs { unique_id, .. } = observed.platform_start_identity;
        if unique_id != lineage.generation.unique_id {
            continue;
        }
        let process = libc::pid_t::try_from(lineage.generation.process_id)
            .map_err(|_| io::Error::other("provider member process id is out of range"))?;
        match process_exit_finished(process) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => continue,
            Err(error) => return Err(error),
        }
        if observed.process_session_id == leader_id {
            readable.insert(lineage.generation);
        } else {
            outside_session.insert(lineage.generation);
        }
    }

    let owned = macos_owned_unique_ids(
        &lineages,
        known,
        &readable,
        leader_unique_id,
        require_live_leader,
    )?;
    if let Some(generation) = permission_denied
        .iter()
        .find(|generation| owned.contains(&generation.unique_id))
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "provider descendant {} denied exact BSD/session inspection",
                generation.process_id
            ),
        ));
    }
    if let Some(generation) = outside_session
        .iter()
        .find(|generation| owned.contains(&generation.unique_id))
    {
        return Err(io::Error::other(format!(
            "provider descendant {} escaped the provider POSIX session",
            generation.process_id
        )));
    }

    let generations = lineages
        .iter()
        .filter(|lineage| owned.contains(&lineage.generation.unique_id))
        .map(|lineage| lineage.generation)
        .collect::<BTreeSet<_>>();
    if require_live_leader
        && !generations.contains(&MacProcessGeneration {
            process_id: leader_id,
            unique_id: leader_unique_id,
        })
    {
        return Err(io::Error::other(
            "provider leader is absent from the exact process census",
        ));
    }
    if require_live_leader && !process_unique_generation_is_current(leader_id, leader_unique_id)? {
        return Err(io::Error::other(
            "provider leader generation changed during process census",
        ));
    }
    Ok(generations)
}

#[cfg(target_os = "macos")]
fn macos_admit_lineage(
    lineages: &[MacProcessLineage],
    mut owned_unique_ids: BTreeSet<u64>,
) -> BTreeSet<u64> {
    loop {
        let before = owned_unique_ids.len();
        for lineage in lineages {
            if owned_unique_ids.contains(&lineage.parent_unique_id) {
                owned_unique_ids.insert(lineage.generation.unique_id);
            }
        }
        if owned_unique_ids.len() == before {
            return owned_unique_ids;
        }
    }
}

#[cfg(target_os = "macos")]
fn macos_owned_unique_ids(
    lineages: &[MacProcessLineage],
    known: &BTreeSet<MacProcessGeneration>,
    readable_session_members: &BTreeSet<MacProcessGeneration>,
    leader_unique_id: u64,
    require_live_leader: bool,
) -> io::Result<BTreeSet<u64>> {
    let mut ownership_roots = known
        .iter()
        .map(|generation| generation.unique_id)
        .collect::<BTreeSet<_>>();
    ownership_roots.insert(leader_unique_id);
    if require_live_leader {
        // A verified-live exact leader owns its numeric POSIX session. Once
        // that leader is gone the same PID/SID can be reused, so SID members
        // must never become new roots in post-leader cleanup.
        ownership_roots.extend(
            readable_session_members
                .iter()
                .map(|generation| generation.unique_id),
        );
    }
    let owned = macos_admit_lineage(lineages, ownership_roots);
    if !require_live_leader
        && readable_session_members
            .iter()
            .any(|generation| !owned.contains(&generation.unique_id))
    {
        return Err(io::Error::other(
            "post-leader process census found an ambiguous reused POSIX session",
        ));
    }
    Ok(owned)
}

#[cfg(target_os = "macos")]
fn macos_provider_descendants(
    generations: &BTreeSet<MacProcessGeneration>,
    leader: MacProcessGeneration,
) -> BTreeSet<MacProcessGeneration> {
    generations
        .iter()
        .copied()
        .filter(|generation| *generation != leader)
        .collect()
}

#[cfg(target_os = "macos")]
fn macos_generations_are_frozen(generations: &BTreeSet<MacProcessGeneration>) -> io::Result<bool> {
    for generation in generations {
        if !process_unique_generation_is_current(generation.process_id, generation.unique_id)? {
            continue;
        }
        let process = libc::pid_t::try_from(generation.process_id)
            .map_err(|_| io::Error::other("provider member process id is out of range"))?;
        if !process_is_stopped_or_zombie(process)? {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(target_os = "macos")]
fn macos_frozen_cut_is_stable(
    captured: &BTreeSet<MacProcessGeneration>,
    all_descendants_frozen: bool,
    fresh: &BTreeSet<MacProcessGeneration>,
) -> bool {
    all_descendants_frozen && fresh.is_subset(captured)
}

#[cfg(target_os = "macos")]
fn stop_macos_generations(
    generations: &BTreeSet<MacProcessGeneration>,
    stopped: &mut BTreeSet<MacProcessGeneration>,
) -> Option<io::Error> {
    stop_macos_generations_with(generations, stopped, |generation, signal| {
        signal_process_generation(generation.process_id, generation.unique_id, signal)
    })
}

#[cfg(target_os = "macos")]
fn stop_macos_generations_with(
    generations: &BTreeSet<MacProcessGeneration>,
    stopped: &mut BTreeSet<MacProcessGeneration>,
    mut signal_generation: impl FnMut(MacProcessGeneration, libc::c_int) -> io::Result<bool>,
) -> Option<io::Error> {
    let mut first_error = None;
    for generation in generations.iter().copied() {
        // Reissue SIGSTOP on every freeze round. `stopped` records cleanup
        // ownership, not current state: an external actor may have delivered
        // SIGCONT since the previous census.
        match signal_generation(generation, libc::SIGSTOP) {
            Ok(true) => {
                stopped.insert(generation);
            }
            Ok(false) => {}
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    first_error
}

#[cfg(target_os = "macos")]
fn signal_macos_generations_best_effort(
    generations: &BTreeSet<MacProcessGeneration>,
    signal: libc::c_int,
) -> Option<io::Error> {
    signal_macos_generations_best_effort_with(generations, signal, |generation, signal| {
        signal_process_generation(generation.process_id, generation.unique_id, signal)
    })
}

#[cfg(target_os = "macos")]
fn signal_macos_generations_best_effort_with(
    generations: &BTreeSet<MacProcessGeneration>,
    signal: libc::c_int,
    mut signal_generation: impl FnMut(MacProcessGeneration, libc::c_int) -> io::Result<bool>,
) -> Option<io::Error> {
    let mut first_error = None;
    for generation in generations.iter().copied() {
        if let Err(error) = signal_generation(generation, signal) {
            first_error.get_or_insert(error);
        }
    }
    first_error
}

#[cfg(target_os = "macos")]
fn abort_macos_termination(
    stopped: &BTreeSet<MacProcessGeneration>,
    primary: ClientError,
) -> Result<(), ClientError> {
    match resume_macos_generations(stopped) {
        Ok(()) => Err(primary),
        Err(cleanup) => Err(ClientError::transport(
            "hmux_legacy_termination_failed",
            format!("{primary}; exact-generation cleanup also failed: {cleanup}"),
        )),
    }
}

#[cfg(target_os = "macos")]
fn resume_macos_generations(stopped: &BTreeSet<MacProcessGeneration>) -> Result<(), ClientError> {
    let mut errors = Vec::new();
    for generation in stopped {
        if let Err(error) =
            signal_process_generation(generation.process_id, generation.unique_id, libc::SIGCONT)
        {
            errors.push(format!(
                "SIGCONT for pid {} generation {} failed: {error}",
                generation.process_id, generation.unique_id
            ));
        }
    }
    let deadline = Instant::now() + THAW_VERIFICATION_TIMEOUT;
    loop {
        let mut frozen = false;
        for generation in stopped {
            match process_unique_generation_is_current(generation.process_id, generation.unique_id)
            {
                Ok(false) => continue,
                Ok(true) => {}
                Err(error) => {
                    errors.push(format!(
                        "pid {} generation {} could not be inspected after SIGCONT: {error}",
                        generation.process_id, generation.unique_id
                    ));
                    frozen = true;
                    continue;
                }
            }
            let process = match libc::pid_t::try_from(generation.process_id) {
                Ok(process) if process > 1 => process,
                _ => {
                    errors.push(format!(
                        "pid {} generation {} became invalid during cleanup",
                        generation.process_id, generation.unique_id
                    ));
                    frozen = true;
                    continue;
                }
            };
            match process_is_stopped(process) {
                Ok(true) => frozen = true,
                Ok(false) => {}
                Err(error) => {
                    errors.push(format!(
                        "pid {} generation {} stopped state could not be inspected: {error}",
                        generation.process_id, generation.unique_id
                    ));
                    frozen = true;
                }
            }
        }
        if !frozen {
            return if errors.is_empty() {
                Ok(())
            } else {
                Err(ClientError::transport(
                    "hmux_legacy_termination_failed",
                    format!(
                        "legacy Hmux provider termination resumed all observable exact generations, but cleanup reported: {}",
                        errors.join("; ")
                    ),
                ))
            };
        }
        if Instant::now() >= deadline {
            return Err(ClientError::transport(
                "hmux_legacy_termination_failed",
                format!(
                    "legacy Hmux provider termination aborted but an exact stopped generation did not resume{}",
                    if errors.is_empty() {
                        String::new()
                    } else {
                        format!("; cleanup reported: {}", errors.join("; "))
                    }
                ),
            ));
        }
        thread::sleep(PROCESS_STATE_POLL_INTERVAL);
    }
}

#[cfg(target_os = "macos")]
fn wait_for_macos_generations_gone(
    generations: &BTreeSet<MacProcessGeneration>,
    timeout: Duration,
) -> io::Result<bool> {
    let deadline = Instant::now() + timeout;
    loop {
        let mut all_gone = true;
        for generation in generations {
            if !process_unique_generation_is_current(generation.process_id, generation.unique_id)? {
                continue;
            }
            let process = libc::pid_t::try_from(generation.process_id)
                .map_err(|_| io::Error::other("provider member process id is out of range"))?;
            if !process_exit_finished(process).unwrap_or(false) {
                all_gone = false;
                break;
            }
        }
        if all_gone {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        thread::sleep(PROCESS_STATE_POLL_INTERVAL);
    }
}

#[cfg(not(target_os = "macos"))]
fn resume_stopped_groups(
    leader: libc::pid_t,
    caller_group: libc::pid_t,
    stopped: &BTreeSet<libc::pid_t>,
) -> Result<(), ClientError> {
    let deadline = Instant::now() + THAW_VERIFICATION_TIMEOUT;
    let mut stable_snapshots = 0;
    let mut last_signal_error = None;
    loop {
        let groups = provider_process_groups(leader).map_err(termination_failed)?;
        for group in stopped {
            if let Some(witness) = groups.get(group) {
                match signal_provider_group(leader, caller_group, *group, *witness, libc::SIGCONT) {
                    Ok(true) => {}
                    Ok(false) => stable_snapshots = 0,
                    Err(error) => {
                        stable_snapshots = 0;
                        last_signal_error = Some(error);
                    }
                }
            }
        }

        let mut affected_process_is_stopped = false;
        for process in session_members(leader).map_err(termination_failed)? {
            let Some(group) = process_group_if_present(process).map_err(termination_failed)? else {
                continue;
            };
            if stopped.contains(&group)
                && process_is_stopped(process).map_err(termination_failed)?
            {
                affected_process_is_stopped = true;
                break;
            }
        }
        if affected_process_is_stopped {
            stable_snapshots = 0;
        } else {
            stable_snapshots += 1;
            if stable_snapshots >= REQUIRED_EMPTY_SNAPSHOTS {
                return Ok(());
            }
        }
        if Instant::now() >= deadline {
            if let Some(error) = last_signal_error {
                return Err(termination_failed(error));
            }
            return Err(ClientError::transport(
                "hmux_legacy_termination_failed",
                "legacy Hmux provider termination aborted but could not prove that every stopped process resumed",
            ));
        }
        thread::sleep(PROCESS_STATE_POLL_INTERVAL);
    }
}

fn verify_process_tree(
    host: ProcessObservation,
    provider: ProcessObservation,
) -> Result<(), ClientError> {
    if host.process_group_id != host.process_id
        || host.process_session_id != host.process_id
        || provider.parent_process_id != host.process_id
        || provider.process_group_id != provider.process_id
        || provider.process_session_id != provider.process_id
    {
        return Err(verification_refused(
            "process tree",
            io::Error::other(
                "Host/provider parent, process-group, or POSIX-session ownership changed",
            ),
        ));
    }
    Ok(())
}

fn verification_refused(subject: &str, reason: io::Error) -> ClientError {
    ClientError::transport(
        "hmux_legacy_termination_unverified",
        format!(
            "refusing legacy Hmux termination: {subject} identity is not verifiable ({reason})"
        ),
    )
}

fn termination_failed(reason: io::Error) -> ClientError {
    ClientError::transport(
        "hmux_legacy_termination_failed",
        format!("legacy Hmux provider termination failed: {reason}"),
    )
}

fn require_provider_terminated(provider: &ProcessDescriptor) -> Result<(), ClientError> {
    validate_process_marker(provider)?;
    if exact_generation_exited(provider, "provider")? {
        Ok(())
    } else {
        Err(verification_refused(
            "provider",
            io::Error::other("provider is still running"),
        ))
    }
}

/// Whether the exact generation is gone or finished exiting. Unlike
/// [`probe_local_process_generation`], a macOS generation that only began its
/// exit is not exited yet: the callers here go on to signal its Host or take
/// a lock it holds until the exit finishes.
fn exact_generation_exited(
    expected: &ProcessDescriptor,
    subject: &str,
) -> Result<bool, ClientError> {
    match observe_process(expected.process_id) {
        Ok(observed) => {
            Ok(observed_generation_status(expected, observed)
                == LocalProcessGenerationStatus::Absent)
        }
        Err(_) if process_generation_is_absent(expected)? => Ok(true),
        Err(reason) => Err(verification_refused(subject, reason)),
    }
}

/// A different generation, or the exact one after its exit finished, is
/// `Absent`. The exit state comes from the same observation as the identity.
fn observed_generation_status(
    expected: &ProcessDescriptor,
    observed: ProcessObservation,
) -> LocalProcessGenerationStatus {
    match verify_process(expected, observed) {
        Ok(observed) if !observed.exited => LocalProcessGenerationStatus::Live,
        _ => LocalProcessGenerationStatus::Absent,
    }
}

/// Read-only lifecycle posture for one discovery process generation.
///
/// `Absent` means the recorded generation is gone, has been replaced, or is
/// already in an irreversible kernel-exit state. It never authorizes adopting
/// or signaling the current numeric PID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalProcessGenerationStatus {
    Live,
    Absent,
}

/// Inspects local process identity without delivering a signal.
///
/// Callers must fail closed on `Err`: it means the adapter could not prove
/// either the exact generation or its absence.
pub fn probe_local_process_generation(
    process: &ProcessDescriptor,
) -> Result<LocalProcessGenerationStatus, ClientError> {
    probe_local_process_generation_with(process, preflight_process_generation)
}

/// Whether the exact generation still holds its process-table entry: it runs,
/// or it finished exiting and is not reaped yet. The probe reports the latter
/// `Absent`, since it can no longer act, but until it is reaped it still pins
/// its POSIX session id. A Host keeps its exited provider unreaped on purpose
/// until the rest of the provider's session is gone, so a caller that
/// terminates a generation's session must still do so while this holds.
/// macOS hides a zombie from the process-info calls, so there an exited
/// generation is not retained. Like the probe, `Err` proves nothing.
pub fn local_process_generation_retained(process: &ProcessDescriptor) -> Result<bool, ClientError> {
    if !process_generation_is_absent(process)? {
        return Ok(true);
    }
    Ok(observe_process_if_present(process)?
        .and_then(|observed| verify_process(process, observed).ok())
        .is_some_and(|observed| observed.exited))
}

/// Whether the process now holding this numeric id finished exiting: it can
/// no longer run, and its files, with their `flock`s, are closed. Only its
/// process-table entry is left until it is reaped. A census that found the id
/// by its POSIX session uses this to skip such a member; it names no process
/// generation and never authorizes signaling the id.
pub fn local_process_exit_finished(process_id: u32) -> io::Result<bool> {
    let process = libc::pid_t::try_from(process_id)
        .map_err(|_| io::Error::other("process id is out of range"))?;
    process_exit_finished(process)
}

/// What a read-only census found of a provider generation and its POSIX
/// session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderSessionCensus {
    /// The exact provider generation and every member of its session are gone.
    Empty,
    /// The exact provider generation still runs.
    ProviderLive,
    /// This member of the provider's session has not finished its exit.
    MemberLive(u32),
}

/// Proves that the exact provider generation is gone and its entire POSIX
/// session is empty across two complete process-table snapshots.
pub(crate) fn provider_process_session_is_stably_empty(
    provider: &ProcessDescriptor,
) -> Result<bool, ClientError> {
    Ok(provider_process_session_census(provider)? == ProviderSessionCensus::Empty)
}

/// The read-only counterpart to the census used by legacy termination, and
/// the rule the managed stop broker, rehost source checks, and Starting
/// retirement apply before retiring a generation whose Host cannot answer, and
/// the conversation writer check before releasing one whose Host is gone. A
/// member that has not finished its exit, including one whose state cannot be
/// read, is live; an incomplete census is an error, never absence. A process
/// the provider started in a session of its own is outside this census on
/// every platform.
pub fn provider_process_session_census(
    provider: &ProcessDescriptor,
) -> Result<ProviderSessionCensus, ClientError> {
    provider_process_session_census_with(
        provider,
        probe_local_process_generation,
        session_members,
        process_exit_finished,
    )
}

fn provider_process_session_census_with(
    provider: &ProcessDescriptor,
    mut probe: impl FnMut(&ProcessDescriptor) -> Result<LocalProcessGenerationStatus, ClientError>,
    mut session_members: impl FnMut(libc::pid_t) -> io::Result<Vec<libc::pid_t>>,
    mut exit_finished: impl FnMut(libc::pid_t) -> io::Result<bool>,
) -> Result<ProviderSessionCensus, ClientError> {
    let leader = checked_process_id(provider.process_id)?;
    for snapshot in 0..REQUIRED_EMPTY_SNAPSHOTS {
        if probe(provider)? != LocalProcessGenerationStatus::Absent {
            return Ok(ProviderSessionCensus::ProviderLive);
        }
        let members = session_members(leader)
            .map_err(|error| verification_refused("provider process session", error))?;
        if let Some(member) = members
            .into_iter()
            .find(|&member| !exit_finished(member).unwrap_or(false))
        {
            return Ok(ProviderSessionCensus::MemberLive(member.unsigned_abs()));
        }
        if snapshot + 1 < REQUIRED_EMPTY_SNAPSHOTS {
            thread::sleep(PROCESS_STATE_POLL_INTERVAL);
        }
    }
    Ok(ProviderSessionCensus::Empty)
}

/// Read-only retirement proof for a process launched as a POSIX session leader.
/// macOS additionally checks kernel parent generations, refusing descendants
/// that escaped the session. This never signals or adopts a numeric PID.
/// Errors and surviving members must retain the caller's storage claim.
pub fn local_process_session_is_stably_empty(
    process: &ProcessDescriptor,
) -> Result<bool, ClientError> {
    #[cfg(target_os = "macos")]
    {
        let leader = checked_process_id(process.process_id)?;
        let unique_id = match parse_start_marker(&process.start_marker) {
            Ok(ProcessStartMarker::MacOsUnique { unique_id, .. })
            | Ok(ProcessStartMarker::MacOsUniqueV2 { unique_id, .. }) => unique_id,
            _ => {
                return Err(verification_refused(
                    "process tree",
                    io::Error::other("exact kernel generation required"),
                ));
            }
        };
        let known = BTreeSet::from([MacProcessGeneration {
            process_id: process.process_id,
            unique_id,
        }]);
        for snapshot in 0..REQUIRED_EMPTY_SNAPSHOTS {
            if probe_local_process_generation(process)? != LocalProcessGenerationStatus::Absent {
                return Ok(false);
            }
            if !macos_provider_generations(leader, unique_id, &known, false)
                .map_err(|error| verification_refused("process tree", error))?
                .is_empty()
            {
                return Ok(false);
            }
            if snapshot + 1 < REQUIRED_EMPTY_SNAPSHOTS {
                thread::sleep(PROCESS_STATE_POLL_INTERVAL);
            }
        }
        Ok(true)
    }
    #[cfg(not(target_os = "macos"))]
    provider_process_session_is_stably_empty(process)
}

fn probe_local_process_generation_with(
    process: &ProcessDescriptor,
    preflight: impl FnOnce(u32, ProcessStartMarker) -> io::Result<Option<ProcessGenerationPreflight>>,
) -> Result<LocalProcessGenerationStatus, ClientError> {
    validate_process_marker(process)?;
    let parsed = parse_start_marker(&process.start_marker)
        .map_err(|error| verification_refused("process", error))?;
    match preflight(process.process_id, parsed) {
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        Ok(Some(
            ProcessGenerationPreflight::Absent | ProcessGenerationPreflight::ExitInProgress,
        )) => {
            return Ok(LocalProcessGenerationStatus::Absent);
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        Ok(Some(ProcessGenerationPreflight::Current)) => {}
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        Ok(Some(impossible)) => match impossible {},
        Ok(None) => {}
        Err(error) if error.raw_os_error() == Some(libc::ESRCH) => {
            return Ok(LocalProcessGenerationStatus::Absent);
        }
        Err(error) => return Err(verification_refused("process", error)),
    }
    Ok(match observe_process_if_present(process)? {
        Some(observed) => observed_generation_status(process, observed),
        None => LocalProcessGenerationStatus::Absent,
    })
}

/// Observes the process holding the numeric id, or `None` once no process
/// holds it. An observation that fails while a process still holds the id
/// proves nothing and refuses.
fn observe_process_if_present(
    process: &ProcessDescriptor,
) -> Result<Option<ProcessObservation>, ClientError> {
    match observe_process(process.process_id) {
        Ok(observed) => Ok(Some(observed)),
        Err(observe_error) => match process_session(checked_process_id(process.process_id)?) {
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Ok(None),
            Err(error) => Err(verification_refused("process", error)),
            Ok(_) => Err(verification_refused("process", observe_error)),
        },
    }
}

fn process_generation_is_absent(process: &ProcessDescriptor) -> Result<bool, ClientError> {
    Ok(matches!(
        probe_local_process_generation(process)?,
        LocalProcessGenerationStatus::Absent
    ))
}

fn validate_process_marker(process: &ProcessDescriptor) -> Result<(), ClientError> {
    checked_process_id(process.process_id)?;
    match parse_start_marker(&process.start_marker)
        .map_err(|error| verification_refused("process", error))?
    {
        ProcessStartMarker::SpawnedAfter {
            process_id,
            unix_ms,
        } if process_id == process.process_id && unix_ms != 0 => {}
        #[cfg(target_os = "linux")]
        ProcessStartMarker::PlatformExact(_) => {}
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        ProcessStartMarker::MacOsUnique { .. }
        | ProcessStartMarker::MacOsUniqueV2 { .. }
        | ProcessStartMarker::MacOsLegacy { .. } => {}
        ProcessStartMarker::SpawnedAfter { .. } => {
            return Err(verification_refused(
                "process",
                io::Error::other("process start marker is not signal-safe"),
            ));
        }
    }
    Ok(())
}

fn signal_verified_host(
    expected: &ProcessDescriptor,
    caller_group: libc::pid_t,
    host_group: libc::pid_t,
    signal: libc::c_int,
) -> Result<(), ClientError> {
    let observed = observe_process(expected.process_id)
        .and_then(|observed| verify_process(expected, observed))
        .map_err(|reason| verification_refused("Host", reason))?;
    if observed.process_group_id != observed.process_id
        || observed.process_session_id != observed.process_id
        || host_group == caller_group
    {
        return Err(verification_refused(
            "Host",
            io::Error::other("Host process-group ownership changed"),
        ));
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let PlatformStartIdentity::MacOs { unique_id, .. } = observed.platform_start_identity;
        signal_process_generation(expected.process_id, unique_id, signal)
            .map(|_| ())
            .map_err(termination_failed)
    }
    // SAFETY: on platforms without a generation-fenced signal API, the exact
    // Host generation and its process-group ownership were revalidated
    // immediately above. The negative PID addresses that group.
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    if unsafe { libc::kill(-host_group, signal) } == 0 {
        return Ok(());
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    let reason = io::Error::last_os_error();
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    if reason.raw_os_error() == Some(libc::ESRCH) {
        return Ok(());
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    Err(termination_failed(reason))
}

fn wait_until_process_exited(
    expected: &ProcessDescriptor,
    timeout: Duration,
) -> Result<bool, ClientError> {
    let deadline = Instant::now() + timeout;
    loop {
        if exact_generation_exited(expected, "Host")? {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        thread::sleep(PROCESS_STATE_POLL_INTERVAL);
    }
}

fn checked_process_id(process_id: u32) -> Result<libc::pid_t, ClientError> {
    let process = libc::pid_t::try_from(process_id).map_err(|_| {
        verification_refused("process", io::Error::other("process id is out of range"))
    })?;
    if process <= 1 {
        return Err(verification_refused(
            "process",
            io::Error::other("process id is not signal-safe"),
        ));
    }
    Ok(process)
}

fn verify_process(
    expected: &ProcessDescriptor,
    observed: ProcessObservation,
) -> io::Result<ProcessObservation> {
    if observed.process_id != expected.process_id {
        return Err(io::Error::other("process id changed"));
    }
    match parse_start_marker(&expected.start_marker)? {
        ProcessStartMarker::SpawnedAfter {
            process_id,
            unix_ms,
        } => {
            if process_id != expected.process_id {
                return Err(io::Error::other(
                    "process start marker belongs to another process id",
                ));
            }
            let maximum_delay =
                u64::try_from(PROCESS_START_TOLERANCE.as_millis()).unwrap_or(u64::MAX);
            if unix_ms < observed.start_unix_ms || unix_ms - observed.start_unix_ms > maximum_delay
            {
                return Err(io::Error::other(
                    "OS process start time does not match the discovery marker",
                ));
            }
        }
        #[cfg(target_os = "linux")]
        ProcessStartMarker::PlatformExact(identity) => {
            if identity != observed.platform_start_identity {
                return Err(io::Error::other(
                    "OS process start identity does not match the discovery marker",
                ));
            }
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        ProcessStartMarker::MacOsUnique {
            unique_id,
            seconds,
            microseconds,
        } => match observed.platform_start_identity {
            PlatformStartIdentity::MacOs {
                unique_id: actual_unique_id,
                seconds: actual_seconds,
                microseconds: actual_microseconds,
                ..
            } if unique_id == actual_unique_id
                && seconds == actual_seconds
                && microseconds == actual_microseconds => {}
            _ => {
                return Err(io::Error::other(
                    "macOS unique process generation does not match the discovery marker",
                ));
            }
        },
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        ProcessStartMarker::MacOsUniqueV2 {
            unique_id,
            seconds,
            microseconds,
            ..
        } => match observed.platform_start_identity {
            PlatformStartIdentity::MacOs {
                unique_id: actual_unique_id,
                seconds: actual_seconds,
                microseconds: actual_microseconds,
                ..
            } if unique_id == actual_unique_id
                && seconds == actual_seconds
                && microseconds == actual_microseconds => {}
            _ => {
                return Err(io::Error::other(
                    "macOS v2 process generation does not match the discovery marker",
                ));
            }
        },
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        ProcessStartMarker::MacOsLegacy {
            seconds,
            microseconds,
        } => match observed.platform_start_identity {
            PlatformStartIdentity::MacOs {
                seconds: actual_seconds,
                microseconds: actual_microseconds,
                ..
            } if seconds == actual_seconds && microseconds == actual_microseconds => {}
            _ => {
                return Err(io::Error::other(
                    "legacy macOS process start identity does not match",
                ));
            }
        },
    }
    Ok(observed)
}

fn parse_start_marker(marker: &str) -> io::Result<ProcessStartMarker> {
    if let Some((process_id, unix_ms)) = marker
        .split_once('-')
        .filter(|(process_id, _)| process_id.bytes().all(|byte| byte.is_ascii_digit()))
    {
        let process_id = process_id
            .parse()
            .map_err(|_| io::Error::other("invalid process id in start marker"))?;
        let unix_ms = unix_ms
            .parse()
            .map_err(|_| io::Error::other("invalid timestamp in start marker"))?;
        return Ok(ProcessStartMarker::SpawnedAfter {
            process_id,
            unix_ms,
        });
    }
    if let Some(marker) = parse_platform_start_marker(marker) {
        return Ok(marker);
    }
    Err(io::Error::other("unsupported process start marker"))
}

fn current_process_session() -> Result<u32, ClientError> {
    // SAFETY: getsid reads kernel process metadata and dereferences no memory.
    let session = unsafe { libc::getsid(0) };
    if session < 0 {
        return Err(verification_refused("caller", io::Error::last_os_error()));
    }
    u32::try_from(session).map_err(|_| {
        verification_refused(
            "caller",
            io::Error::other("caller process session id is out of range"),
        )
    })
}

#[cfg(not(target_os = "macos"))]
fn provider_process_groups(leader: libc::pid_t) -> io::Result<BTreeMap<libc::pid_t, libc::pid_t>> {
    let mut groups = BTreeMap::new();
    for process in process_ids()? {
        if process <= 1 || process_session_if_present(process)? != Some(leader) {
            continue;
        }
        let Some(group) = process_group_if_present(process)? else {
            continue;
        };
        if group <= 1 {
            continue;
        }
        groups
            .entry(group)
            .and_modify(|witness| {
                if process == group {
                    *witness = process;
                }
            })
            .or_insert(process);
    }
    Ok(groups)
}

#[cfg(not(target_os = "macos"))]
fn process_session_if_present(process: libc::pid_t) -> io::Result<Option<libc::pid_t>> {
    match process_session(process) {
        Ok(session) => Ok(Some(session)),
        Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(not(target_os = "macos"))]
fn process_group_if_present(process: libc::pid_t) -> io::Result<Option<libc::pid_t>> {
    match process_group(process) {
        Ok(group) => Ok(Some(group)),
        Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(not(target_os = "macos"))]
fn signal_provider_group(
    leader: libc::pid_t,
    caller_group: libc::pid_t,
    group: libc::pid_t,
    witness: libc::pid_t,
    signal: libc::c_int,
) -> io::Result<bool> {
    if group <= 1 || group == caller_group {
        return Err(io::Error::other(
            "refusing to signal an invalid or caller-owned process group",
        ));
    }
    if process_session_if_present(witness)? != Some(leader)
        || process_group_if_present(witness)? != Some(group)
    {
        return Ok(false);
    }
    // SAFETY: the process-session and group ownership were revalidated
    // immediately above. A negative PID addresses that exact provider group.
    if unsafe { libc::kill(-group, signal) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        return Ok(true);
    }
    Err(error)
}

fn session_members(leader: libc::pid_t) -> io::Result<Vec<libc::pid_t>> {
    session_members_with(leader, process_ids, process_session)
}

fn session_members_with(
    leader: libc::pid_t,
    mut census: impl FnMut() -> io::Result<Vec<libc::pid_t>>,
    mut session_of: impl FnMut(libc::pid_t) -> io::Result<libc::pid_t>,
) -> io::Result<Vec<libc::pid_t>> {
    let mut members = Vec::new();
    for process in census()? {
        if process <= 1 {
            continue;
        }
        match session_of(process) {
            Ok(session) if session == leader => members.push(process),
            Ok(_) => {}
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(members)
}

#[cfg(not(target_os = "macos"))]
fn provider_group_is_frozen(leader: libc::pid_t, group: libc::pid_t) -> io::Result<bool> {
    let mut found = false;
    for process in session_members(leader)? {
        if process_group_if_present(process)? != Some(group) {
            continue;
        }
        found = true;
        if !process_is_stopped_or_zombie(process)? {
            return Ok(false);
        }
    }
    Ok(found)
}

/// Stops every process group of the provider's POSIX session and proves the
/// session frozen: every member stopped, with the same groups found in
/// `REQUIRED_STABLE_SNAPSHOTS` consecutive rounds. Answers false at the first
/// round that cannot stop a group or see every member stopped, since no later
/// round can prove the census complete. Every group it signals is added to
/// `stopped`, which the caller resumes whenever it does not kill.
#[cfg(not(target_os = "macos"))]
fn freeze_provider_process_session(
    leader: libc::pid_t,
    caller_group: libc::pid_t,
    stopped: &mut BTreeSet<libc::pid_t>,
) -> io::Result<bool> {
    let mut groups = BTreeMap::from([(leader, leader)]);
    let mut stable_snapshots = 0;
    for _ in 0..FREEZE_ROUNDS {
        let previous = groups.clone();
        groups.extend(provider_process_groups(leader)?);
        for (&group, &witness) in &groups {
            if stopped.contains(&group) || provider_group_is_frozen(leader, group)? {
                continue;
            }
            if !matches!(
                signal_provider_group(leader, caller_group, group, witness, libc::SIGSTOP),
                Ok(true)
            ) {
                return Ok(false);
            }
            stopped.insert(group);
        }
        if !wait_until_frozen(leader, FREEZE_VERIFICATION_TIMEOUT)? {
            return Ok(false);
        }
        if groups == previous {
            stable_snapshots += 1;
            if stable_snapshots >= REQUIRED_STABLE_SNAPSHOTS {
                return Ok(true);
            }
        } else {
            stable_snapshots = 0;
        }
    }
    Ok(false)
}

#[cfg(not(target_os = "macos"))]
fn wait_until_frozen(leader: libc::pid_t, timeout: Duration) -> io::Result<bool> {
    let deadline = Instant::now() + timeout;
    loop {
        let mut frozen = true;
        for process in session_members(leader)? {
            if !process_is_stopped_or_zombie(process)? {
                frozen = false;
                break;
            }
        }
        if frozen {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        thread::sleep(PROCESS_STATE_POLL_INTERVAL);
    }
}

#[cfg(not(target_os = "macos"))]
fn kill_provider_process_session(
    leader: libc::pid_t,
    caller_group: libc::pid_t,
    timeout: Duration,
) -> io::Result<bool> {
    let deadline = Instant::now() + timeout;
    let mut last_signal_error = None;
    let mut empty_snapshots = 0;
    loop {
        let groups = provider_process_groups(leader)?;
        for (&group, &witness) in &groups {
            if let Err(error) =
                signal_provider_group(leader, caller_group, group, witness, libc::SIGKILL)
            {
                last_signal_error = Some(error);
            }
        }

        let members = session_members(leader)?;
        let descendants_exited = members.iter().all(|process| *process == leader);
        let leader_terminated =
            !members.contains(&leader) || process_exit_finished_or_absent(leader)?;
        if descendants_exited && leader_terminated {
            empty_snapshots += 1;
            if empty_snapshots >= REQUIRED_EMPTY_SNAPSHOTS {
                return Ok(true);
            }
        } else {
            empty_snapshots = 0;
        }
        if Instant::now() >= deadline {
            if let Some(error) = last_signal_error {
                return Err(error);
            }
            return Ok(false);
        }
        thread::sleep(PROCESS_STATE_POLL_INTERVAL);
    }
}

#[cfg(not(target_os = "macos"))]
fn process_exit_finished_or_absent(process: libc::pid_t) -> io::Result<bool> {
    match process_exit_finished(process) {
        Ok(exited) => Ok(exited),
        Err(observe_error) => match process_session(process) {
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Ok(true),
            Err(error) => Err(error),
            Ok(_) => Err(observe_error),
        },
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", target_os = "ios")))]
mod tests {

    /// The kernel names each process's parent, read from the OS: a child
    /// this test started names exactly this process, which names its own
    /// parent, and a process that no longer holds its ID names none.
    #[test]
    fn a_process_names_its_exact_parent_from_the_os() {
        let me = super::exact_local_process_generation(std::process::id()).unwrap();
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let named = super::exact_local_process_generation(child.id())
            .and_then(|it| super::exact_local_process_parent(&it));
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(named.unwrap(), Some(me.clone()));

        // SAFETY: getppid has no arguments and cannot fail.
        let parent = u32::try_from(unsafe { libc::getppid() }).unwrap();
        let mine = super::exact_local_process_parent(&me).unwrap();
        if parent > 1 {
            assert_eq!(mine.map(|it| it.process_id), Some(parent));
        }

        let stale = ProcessDescriptor {
            start_marker: format!("{}-stale", me.start_marker),
            ..me
        };
        assert!(super::exact_local_process_parent(&stale).is_err());
    }

    /// The census behind a stop that cannot reach its Host proves absence
    /// only from complete readings. A session it cannot read, or a member that
    /// vanishes before its exit state is read, never reads as gone, and it
    /// names what it found still able to act.
    #[test]
    fn an_unreadable_provider_session_census_is_never_absence() {
        let provider = ProcessDescriptor {
            process_id: 4242,
            start_marker: "unused-by-the-injected-probe".to_string(),
        };
        let absent = |_: &ProcessDescriptor| Ok(LocalProcessGenerationStatus::Absent);
        for error in [libc::EPERM, libc::EIO] {
            assert!(
                provider_process_session_census_with(
                    &provider,
                    absent,
                    |_| Err(io::Error::from_raw_os_error(error)),
                    |_| Ok(true),
                )
                .is_err(),
                "a census that fails with {error} proves nothing"
            );
        }
        assert_eq!(
            provider_process_session_census_with(
                &provider,
                absent,
                |_| Ok(vec![4243]),
                |_| Err(io::Error::from_raw_os_error(libc::ESRCH)),
            )
            .unwrap(),
            ProviderSessionCensus::MemberLive(4243),
            "a member whose exit state vanished mid-read still counts"
        );
        assert_eq!(
            provider_process_session_census_with(
                &provider,
                |_| Ok(LocalProcessGenerationStatus::Live),
                |_| Ok(Vec::new()),
                |_| Ok(true),
            )
            .unwrap(),
            ProviderSessionCensus::ProviderLive,
            "a live provider generation is named before its session"
        );
        assert!(
            provider_process_session_census_with(
                &provider,
                |_| Err(ClientError::transport(
                    "probe_failed",
                    "fault-injected probe"
                )),
                |_| Ok(Vec::new()),
                |_| Ok(true),
            )
            .is_err(),
            "an unreadable provider generation proves nothing"
        );
        assert_eq!(
            provider_process_session_census_with(
                &provider,
                absent,
                |_| Ok(vec![4243]),
                |_| Ok(true),
            )
            .unwrap(),
            ProviderSessionCensus::Empty,
            "members that only wait to be reaped cannot act"
        );
    }

    #[test]
    fn provider_session_absence_requires_two_complete_strict_censuses() {
        use std::cell::Cell;

        let provider = ProcessDescriptor {
            process_id: 41,
            start_marker: "unused-by-the-injected-probe".to_string(),
        };
        let absent = |_: &ProcessDescriptor| Ok(LocalProcessGenerationStatus::Absent);

        // First snapshot empty, second snapshot observes a live member.
        let census_calls = Cell::new(0);
        let presence = provider_process_session_census_with(
            &provider,
            absent,
            |leader| {
                session_members_with(
                    leader,
                    || {
                        let call = census_calls.get();
                        census_calls.set(call + 1);
                        Ok(vec![if call == 0 { 51 } else { 52 }])
                    },
                    |process| Ok(if process == 52 { leader } else { 7 }),
                )
            },
            |_| Ok(false),
        )
        .expect("both complete censuses must be observable");
        assert_eq!(presence, ProviderSessionCensus::MemberLive(52));
        assert_eq!(census_calls.get(), 2);

        // ESRCH on getsid is exact absence across both snapshots.
        let census_calls = Cell::new(0);
        let presence = provider_process_session_census_with(
            &provider,
            absent,
            |leader| {
                session_members_with(
                    leader,
                    || {
                        census_calls.set(census_calls.get() + 1);
                        Ok(vec![51])
                    },
                    |_| Err(io::Error::from_raw_os_error(libc::ESRCH)),
                )
            },
            |_| Ok(false),
        )
        .expect("ESRCH members are exact absence");
        assert_eq!(presence, ProviderSessionCensus::Empty);
        assert_eq!(census_calls.get(), 2);

        // First snapshot empty, second snapshot fails closed.
        let census_calls = Cell::new(0);
        let census_error = provider_process_session_census_with(
            &provider,
            absent,
            |leader| {
                session_members_with(
                    leader,
                    || {
                        let call = census_calls.get();
                        census_calls.set(call + 1);
                        if call == 0 {
                            Ok(Vec::new())
                        } else {
                            Err(io::Error::other("fault-injected truncated census"))
                        }
                    },
                    |_| Ok(7),
                )
            },
            |_| Ok(false),
        )
        .expect_err("an incomplete second census must fail closed");
        assert!(census_error.to_string().contains("truncated census"));
        assert_eq!(census_calls.get(), 2);

        // Non-ESRCH getsid failures remain unknown, never absence.
        for error_code in [libc::EPERM, libc::EIO] {
            let observation_error = session_members_with(
                41,
                || Ok(vec![51]),
                |_| Err(io::Error::from_raw_os_error(error_code)),
            )
            .expect_err("non-ESRCH getsid failure must stay unknown");
            assert_eq!(observation_error.raw_os_error(), Some(error_code));
        }

        // Member counts until its exit is proven finished across both snapshots.
        for (exit_result, expected) in [
            (Ok(false), ProviderSessionCensus::MemberLive(51)),
            (
                Err(io::Error::from_raw_os_error(libc::EACCES)),
                ProviderSessionCensus::MemberLive(51),
            ),
        ] {
            let exit_result = Cell::new(Some(exit_result));
            let outcome = provider_process_session_census_with(
                &provider,
                absent,
                |_| Ok(vec![51]),
                |_| {
                    exit_result
                        .take()
                        .unwrap_or_else(|| Err(io::Error::other("asked twice")))
                },
            )
            .unwrap();
            assert_eq!(outcome, expected);
        }

        let finished = Cell::new(0);
        assert_eq!(
            provider_process_session_census_with(
                &provider,
                absent,
                |_| Ok(vec![51]),
                |_| {
                    finished.set(finished.get() + 1);
                    Ok(true)
                },
            )
            .unwrap(),
            ProviderSessionCensus::Empty,
            "a member that only waits to be reaped cannot act"
        );
        assert_eq!(finished.get(), 2, "both censuses check the member");
    }

    /// Nothing reaps a killed session leader until its parent waits for it.
    /// Until then it is still a member of its session, but it cannot act
    /// (#1556).
    #[test]
    fn a_session_whose_only_member_exited_unreaped_is_empty() {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};

        let mut command = Command::new("/bin/sleep");
        command
            .arg("60")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: setsid is async-signal-safe and places the child in its own
        // POSIX session.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn().unwrap();
        let leader = child.id();
        let deadline = Instant::now() + STATE_WAIT;
        let descriptor = loop {
            let candidate = exact_local_process_generation(leader).unwrap();
            if process_session(libc::pid_t::try_from(leader).unwrap()).ok()
                == Some(libc::pid_t::try_from(leader).unwrap())
            {
                break candidate;
            }
            assert!(Instant::now() < deadline, "child did not enter its session");
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(
            provider_process_session_census(&descriptor).unwrap(),
            ProviderSessionCensus::ProviderLive
        );

        // SAFETY: the direct child is unreaped, so its id still names it.
        assert_eq!(
            unsafe { libc::kill(libc::pid_t::try_from(leader).unwrap(), libc::SIGKILL) },
            0
        );
        // SAFETY: siginfo_t is plain C data that waitid fills in; WNOWAIT
        // waits for this child's exit and leaves it unreaped.
        let mut exit = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
        assert_eq!(
            unsafe {
                libc::waitid(
                    libc::P_PID,
                    leader,
                    &mut exit,
                    libc::WEXITED | libc::WNOWAIT,
                )
            },
            0
        );

        let census = provider_process_session_census(&descriptor).unwrap();
        let _ = child.wait();
        assert_eq!(census, ProviderSessionCensus::Empty);
    }

    /// A marker this build cannot read is refused, never read as absence.
    ///
    /// `Absent` is acted on destructively — the phone's listing drops the row,
    /// the legacy termination path treats the process as safe to forget — so
    /// the only thing allowed to produce it is evidence that the recorded
    /// process is gone. `verify_process` returns `io::Error` for both "this pid
    /// is a different process now" and, on its own, "unsupported marker form";
    /// only the first is evidence. What keeps them apart is that
    /// `validate_process_marker` parses the marker *before* anything is
    /// observed, so an unreadable one leaves through `Err`.
    ///
    /// This pins that ordering. Moving the validation after the observation
    /// would turn every manifest written with a newer marker form into a
    /// session that silently disappears.
    #[test]
    fn an_unreadable_start_marker_is_refused_rather_than_read_as_absent() {
        let outcome = probe_local_process_generation(&ProcessDescriptor {
            // This process, so absence cannot be what is detected.
            process_id: std::process::id(),
            start_marker: "marker-form-from-a-newer-build".to_string(),
        });

        assert!(
            outcome.is_err(),
            "an unreadable marker proves nothing, so it must refuse rather than \
             report a status: {outcome:?}"
        );
    }
    use super::*;
    use crate::state_wait::STATE_WAIT;

    fn observation(start_unix_ms: u64) -> ProcessObservation {
        ProcessObservation {
            process_id: 42,
            parent_process_id: 10,
            process_group_id: 42,
            process_session_id: 42,
            start_unix_ms,
            platform_start_identity: platform_identity(1_700_000_000, 123_000),
            exited: false,
        }
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    fn platform_identity(seconds: u64, subsecond: u64) -> PlatformStartIdentity {
        PlatformStartIdentity::MacOs {
            unique_id: 7,
            id_version: 3,
            seconds,
            microseconds: u32::try_from(subsecond).unwrap(),
        }
    }

    #[cfg(target_os = "linux")]
    fn platform_identity(_seconds: u64, subsecond: u64) -> PlatformStartIdentity {
        PlatformStartIdentity::Linux {
            boot_id: 0x0123456789abcdef0123456789abcdef,
            ticks: subsecond,
        }
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    fn platform_marker(seconds: u64, subsecond: u64) -> String {
        format!("macos-proc-unique-v3:7:{seconds}:{subsecond}")
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn macos_unique_marker_survives_exec_id_version_change() {
        let expected = ProcessDescriptor {
            process_id: 42,
            start_marker: "macos-proc-unique-v3:7:1700000000:123000".into(),
        };
        let mut after_exec = observation(1_700_000_000_123);
        after_exec.platform_start_identity = PlatformStartIdentity::MacOs {
            unique_id: 7,
            id_version: 4,
            seconds: 1_700_000_000,
            microseconds: 123_000,
        };

        assert_eq!(verify_process(&expected, after_exec).unwrap(), after_exec);
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn macos_v2_unique_marker_remains_live_after_exec_id_version_change() {
        let expected = ProcessDescriptor {
            process_id: 42,
            start_marker: "macos-proc-unique-v2:7:3:1700000000:123000".into(),
        };
        let mut after_exec = observation(1_700_000_000_123);
        after_exec.platform_start_identity = PlatformStartIdentity::MacOs {
            unique_id: 7,
            id_version: 4,
            seconds: 1_700_000_000,
            microseconds: 123_000,
        };

        assert_eq!(verify_process(&expected, after_exec).unwrap(), after_exec);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_exact_signal_never_targets_a_different_unique_generation() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let observed = observe_process(child.id()).unwrap();
        let PlatformStartIdentity::MacOs { unique_id, .. } = observed.platform_start_identity;

        assert!(!signal_process_generation(child.id(), unique_id + 1, libc::SIGTERM).unwrap());
        assert!(child.try_wait().unwrap().is_none());
        assert!(signal_process_generation(child.id(), unique_id, libc::SIGTERM).unwrap());
        assert!(!child.wait().unwrap().success());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_lineage_admission_is_fixed_point_order_independent_and_reuse_safe() {
        let leader = MacProcessLineage {
            generation: MacProcessGeneration {
                process_id: 10,
                unique_id: 100,
            },
            parent_unique_id: 1,
        };
        let child = MacProcessLineage {
            generation: MacProcessGeneration {
                process_id: 20,
                unique_id: 200,
            },
            parent_unique_id: 100,
        };
        let privileged_grandchild = MacProcessLineage {
            generation: MacProcessGeneration {
                process_id: 30,
                unique_id: 300,
            },
            parent_unique_id: 200,
        };
        let unrelated = MacProcessLineage {
            generation: MacProcessGeneration {
                process_id: 40,
                unique_id: 400,
            },
            parent_unique_id: 999,
        };

        let admitted = macos_admit_lineage(
            &[unrelated, privileged_grandchild, child, leader],
            BTreeSet::from([100]),
        );
        assert_eq!(admitted, BTreeSet::from([100, 200, 300]));

        let reused_child_pid = MacProcessLineage {
            generation: MacProcessGeneration {
                process_id: 20,
                unique_id: 201,
            },
            parent_unique_id: 999,
        };
        let after_reuse = macos_admit_lineage(&[reused_child_pid], BTreeSet::from([100, 200, 300]));
        assert!(!after_reuse.contains(&201));
        assert!(after_reuse.contains(&300));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_post_leader_census_never_promotes_reused_numeric_session() {
        let old_leader = MacProcessGeneration {
            process_id: 10,
            unique_id: 100,
        };
        let old_child = MacProcessGeneration {
            process_id: 20,
            unique_id: 200,
        };
        let known = BTreeSet::from([old_leader, old_child]);
        let reused_leader = MacProcessGeneration {
            process_id: 10,
            unique_id: 900,
        };
        let reused_child = MacProcessGeneration {
            process_id: 40,
            unique_id: 901,
        };
        let reused_lineage = [
            MacProcessLineage {
                generation: reused_leader,
                parent_unique_id: 999,
            },
            MacProcessLineage {
                generation: reused_child,
                parent_unique_id: 900,
            },
        ];
        let reused_session = BTreeSet::from([reused_leader, reused_child]);
        assert!(
            macos_owned_unique_ids(&reused_lineage, &known, &reused_session, 100, false).is_err(),
            "a reused numeric SID is ambiguous after its exact leader retired"
        );

        let late_owned_child = MacProcessGeneration {
            process_id: 50,
            unique_id: 300,
        };
        let owned = macos_owned_unique_ids(
            &[MacProcessLineage {
                generation: late_owned_child,
                parent_unique_id: 100,
            }],
            &known,
            &BTreeSet::from([late_owned_child]),
            100,
            false,
        )
        .unwrap();
        assert!(owned.contains(&300));
        assert!(!owned.contains(&900));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_freeze_projection_keeps_the_exact_leader_running() {
        let leader = MacProcessGeneration {
            process_id: 10,
            unique_id: 100,
        };
        let child = MacProcessGeneration {
            process_id: 20,
            unique_id: 200,
        };
        let reused_child_pid = MacProcessGeneration {
            process_id: 20,
            unique_id: 201,
        };

        let captured = BTreeSet::from([leader, child, reused_child_pid]);
        assert_eq!(
            macos_provider_descendants(&captured, leader),
            BTreeSet::from([child, reused_child_pid]),
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_exact_signal_failures_do_not_short_circuit_stop_thaw_or_kill() {
        let generations = BTreeSet::from([
            MacProcessGeneration {
                process_id: 10,
                unique_id: 100,
            },
            MacProcessGeneration {
                process_id: 20,
                unique_id: 200,
            },
            MacProcessGeneration {
                process_id: 30,
                unique_id: 300,
            },
        ]);
        let mut stopped = BTreeSet::new();
        let mut stop_calls = Vec::new();
        let stop_error =
            stop_macos_generations_with(&generations, &mut stopped, |generation, signal| {
                stop_calls.push((generation, signal));
                if generation.process_id == 30 {
                    Err(io::Error::other("injected third stop failure"))
                } else {
                    Ok(true)
                }
            });
        assert!(stop_error.is_some());
        assert_eq!(stop_calls.len(), 3);
        assert_eq!(stopped.len(), 2);

        let mut thaw_calls = Vec::new();
        let thaw_error = signal_macos_generations_best_effort_with(
            &generations,
            libc::SIGCONT,
            |generation, signal| {
                thaw_calls.push((generation, signal));
                if generation.process_id == 20 {
                    Err(io::Error::other("injected second thaw failure"))
                } else {
                    Ok(true)
                }
            },
        );
        assert!(thaw_error.is_some());
        assert_eq!(thaw_calls.len(), 3);

        let mut kill_calls = Vec::new();
        let kill_error = signal_macos_generations_best_effort_with(
            &generations,
            libc::SIGKILL,
            |generation, signal| {
                kill_calls.push((generation, signal));
                if generation.process_id == 20 {
                    Err(io::Error::other("injected second kill failure"))
                } else {
                    Ok(true)
                }
            },
        );
        assert!(kill_error.is_some());
        assert_eq!(kill_calls.len(), 3);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_final_frozen_cut_rejects_resume_child_and_pid_reuse() {
        let leader = MacProcessGeneration {
            process_id: 10,
            unique_id: 100,
        };
        let child = MacProcessGeneration {
            process_id: 20,
            unique_id: 200,
        };
        let injected = MacProcessGeneration {
            process_id: 30,
            unique_id: 300,
        };
        let reused = MacProcessGeneration {
            process_id: 20,
            unique_id: 201,
        };
        let captured = BTreeSet::from([leader, child]);

        assert!(macos_frozen_cut_is_stable(&captured, true, &captured));
        assert!(!macos_frozen_cut_is_stable(&captured, false, &captured));
        assert!(!macos_frozen_cut_is_stable(
            &captured,
            true,
            &BTreeSet::from([leader, child, injected]),
        ));
        assert!(!macos_frozen_cut_is_stable(
            &captured,
            true,
            &BTreeSet::from([leader, reused]),
        ));
    }

    #[cfg(target_os = "linux")]
    fn platform_marker(_seconds: u64, subsecond: u64) -> String {
        format!(
            "linux-proc-start-v2:{:032x}:{subsecond}",
            0x0123456789abcdef0123456789abcdef_u128
        )
    }

    #[test]
    fn legacy_marker_accepts_matching_process_generation() {
        let expected = ProcessDescriptor {
            process_id: 42,
            start_marker: "42-1700000000123".into(),
        };
        assert_eq!(
            verify_process(&expected, observation(1_700_000_000_000)).unwrap(),
            observation(1_700_000_000_000)
        );
    }

    #[test]
    fn legacy_marker_rejects_pid_reuse_and_malformed_identity() {
        let reused = ProcessDescriptor {
            process_id: 42,
            start_marker: "42-1700000000123".into(),
        };
        assert!(verify_process(&reused, observation(1_700_000_100_000)).is_err());

        let wrong_pid = ProcessDescriptor {
            process_id: 42,
            start_marker: "41-1700000000123".into(),
        };
        assert!(verify_process(&wrong_pid, observation(1_700_000_000_000)).is_err());
        assert!(validate_process_marker(&wrong_pid).is_err());

        let malformed = ProcessDescriptor {
            process_id: 42,
            start_marker: "host-start".into(),
        };
        assert!(verify_process(&malformed, observation(1_700_000_000_000)).is_err());
        assert!(validate_process_marker(&malformed).is_err());

        let zero_timestamp = ProcessDescriptor {
            process_id: 42,
            start_marker: "42-0".into(),
        };
        assert!(validate_process_marker(&zero_timestamp).is_err());
    }

    #[test]
    fn legacy_marker_requires_proof_created_after_os_process_start() {
        let stale = ProcessDescriptor {
            process_id: 42,
            start_marker: "42-1699999999000".into(),
        };
        assert!(verify_process(&stale, observation(1_700_000_000_000)).is_err());
    }

    #[test]
    fn legacy_platform_marker_requires_an_exact_os_identity() {
        let observed = observation(1_700_000_000_000);
        let marker = platform_marker(1_700_000_000, 123_000);
        if parse_platform_start_marker(&marker).is_none() {
            return;
        }
        let expected = ProcessDescriptor {
            process_id: 42,
            start_marker: marker,
        };
        assert_eq!(verify_process(&expected, observed).unwrap(), observed);

        let changed = ProcessDescriptor {
            start_marker: platform_marker(1_700_000_000, 124_000),
            ..expected
        };
        assert!(verify_process(&changed, observed).is_err());

        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            let legacy = ProcessDescriptor {
                process_id: 42,
                start_marker: "macos-proc-start:1700000000:123000".to_string(),
            };
            assert!(verify_process(&legacy, observed).is_ok());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_platform_marker_rejects_a_matching_tick_from_another_boot() {
        let observed = observation(1_700_000_000_000);
        let expected = ProcessDescriptor {
            process_id: 42,
            start_marker: platform_marker(1_700_000_000, 123_000),
        };
        assert!(verify_process(&expected, observed).is_ok());

        let another_boot = ProcessDescriptor {
            process_id: 42,
            start_marker: format!(
                "linux-proc-start-v2:{:032x}:123000",
                0xfedcba9876543210fedcba9876543210_u128
            ),
        };
        assert!(verify_process(&another_boot, observed).is_err());
        assert!(parse_platform_start_marker("linux-proc-start:123000").is_none());
    }

    #[test]
    fn local_process_probe_distinguishes_the_exact_generation_from_pid_reuse() {
        let process_id = std::process::id();
        let observed = observe_process(process_id).unwrap();
        let live = ProcessDescriptor {
            process_id,
            start_marker: format!("{process_id}-{}", observed.start_unix_ms),
        };
        assert_eq!(
            probe_local_process_generation(&live).unwrap(),
            LocalProcessGenerationStatus::Live
        );

        let reused = ProcessDescriptor {
            process_id,
            start_marker: format!("{process_id}-1"),
        };
        assert_eq!(
            probe_local_process_generation(&reused).unwrap(),
            LocalProcessGenerationStatus::Absent
        );
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn local_process_probe_retires_an_exact_generation_already_in_exit() {
        let exact = exact_local_process_generation(std::process::id()).unwrap();

        assert_eq!(
            probe_local_process_generation_with(&exact, |_process_id, _marker| {
                Ok(Some(ProcessGenerationPreflight::ExitInProgress))
            })
            .unwrap(),
            LocalProcessGenerationStatus::Absent
        );
    }

    /// Kills a direct child and waits for its exit without reaping it, so it
    /// stays in the process table as a zombie until the caller waits.
    fn hold_exit_unreaped(child: &mut std::process::Child) {
        child.kill().unwrap();
        // SAFETY: siginfo_t is plain C data that waitid fills in; WNOWAIT
        // waits for this child's exit and leaves it unreaped.
        let mut exit = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
        assert_eq!(
            unsafe {
                libc::waitid(
                    libc::P_PID,
                    child.id(),
                    &mut exit,
                    libc::WEXITED | libc::WNOWAIT,
                )
            },
            0
        );
    }

    /// Nothing reaps a killed child until its parent waits for it, so its
    /// exact generation stays in the process table as a zombie. That is an
    /// exit already finished, not a process that can still act (#1556).
    #[test]
    fn an_exact_generation_that_exited_but_was_not_reaped_is_absent() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let exact = exact_local_process_generation(child.id()).unwrap();
        assert_eq!(
            probe_local_process_generation(&exact).unwrap(),
            LocalProcessGenerationStatus::Live
        );
        assert!(!wait_until_process_exited(&exact, Duration::ZERO).unwrap());
        assert!(local_process_generation_retained(&exact).unwrap());

        hold_exit_unreaped(&mut child);
        let held = probe_local_process_generation(&exact).unwrap();
        let exited = wait_until_process_exited(&exact, Duration::ZERO).unwrap();
        let provider_terminated = require_provider_terminated(&exact);
        let retained = local_process_generation_retained(&exact);
        child.wait().unwrap();

        assert_eq!(held, LocalProcessGenerationStatus::Absent);
        assert!(exited);
        assert!(provider_terminated.is_ok(), "{provider_terminated:?}");
        // Unreaped, it still pins its session for a caller that terminates
        // it. macOS hides a zombie from the process-info calls, so there an
        // exited generation can no longer be told from a reaped one.
        assert_eq!(retained.unwrap(), cfg!(target_os = "linux"));
        assert_eq!(
            probe_local_process_generation(&exact).unwrap(),
            LocalProcessGenerationStatus::Absent
        );
        assert!(!local_process_generation_retained(&exact).unwrap());
    }

    /// A session leader that exited unreaped is still a member of its
    /// session, but it can no longer act, so the session is empty (#1556).
    #[test]
    fn a_session_whose_only_member_exited_unreaped_is_stably_empty() {
        use std::os::unix::process::CommandExt;
        let mut command = std::process::Command::new("/bin/sleep");
        command.arg("30");
        // SAFETY: pre_exec runs only the async-signal-safe setsid syscall.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        let mut child = command.spawn().unwrap();
        let exact = exact_local_process_generation(child.id()).unwrap();
        let running = local_process_session_is_stably_empty(&exact);

        hold_exit_unreaped(&mut child);
        let held = local_process_session_is_stably_empty(&exact);
        child.wait().unwrap();

        assert!(!running.unwrap());
        assert!(held.unwrap());
    }

    #[test]
    fn exact_generation_remains_live_after_legacy_startup_tolerance() {
        let process_id = std::process::id();
        let observed = observe_process(process_id).unwrap();
        let delayed_by = u64::try_from(PROCESS_START_TOLERANCE.as_millis()).unwrap() + 1;
        let delayed_legacy = ProcessDescriptor {
            process_id,
            start_marker: format!(
                "{process_id}-{}",
                observed.start_unix_ms.saturating_add(delayed_by)
            ),
        };
        assert_eq!(
            probe_local_process_generation(&delayed_legacy).unwrap(),
            LocalProcessGenerationStatus::Absent
        );

        let exact = exact_local_process_generation(process_id).unwrap();
        assert!(parse_platform_start_marker(&exact.start_marker).is_some());
        assert_eq!(
            probe_local_process_generation(&exact).unwrap(),
            LocalProcessGenerationStatus::Live
        );
    }
}
