mod private_input;

use fs2::FileExt;
use hmux_client::{
    LocalProcessGenerationStatus, ProcessDescriptor, probe_local_process_generation,
};
use hmux_runtime_contract::PrivateLaunchInput;
use portable_pty::{Child, CommandBuilder};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;

pub(crate) const SUBCOMMAND: &str = "internal-managed-provider-launch-gate";

/// Lower scheduling priority for managed agent sessions so the person's own
/// apps and standalone terminals stay responsive (#4860).
const MANAGED_AGENT_NICE: libc::c_int = 10;

#[cfg(target_os = "macos")]
const MACOS_TASKPOLICY: &str = "/usr/sbin/taskpolicy";

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn setiopolicy_np(iotype: libc::c_int, scope: libc::c_int, policy: libc::c_int) -> libc::c_int;
}

const POLL_INTERVAL: Duration = Duration::from_millis(10);
#[cfg(debug_assertions)]
const RELEASE_OBSERVED_MARKER_ENV: &str =
    "HMUX_RUNTIME_TEST_PROVIDER_GATE_RELEASE_OBSERVED_MARKER";
#[cfg(debug_assertions)]
const RELEASE_CONTINUE_MARKER_ENV: &str =
    "HMUX_RUNTIME_TEST_PROVIDER_GATE_RELEASE_CONTINUE_MARKER";

/// A one-shot effect barrier owned by one managed Host launch. The wrapper is
/// already the provider's POSIX session leader, but it cannot exec the caller's
/// program until `release_after_checkpoint` creates its private marker.
pub(crate) struct ManagedProviderLaunchGate {
    status_path: PathBuf,
    release_path: PathBuf,
    status: Option<File>,
    input: Option<PrivateLaunchInput>,
}

impl ManagedProviderLaunchGate {
    pub(crate) fn prepare(runtime_directory: &Path, input: Option<PrivateLaunchInput>) -> Self {
        let nonce = Uuid::new_v4().simple().to_string();
        let status_path = runtime_directory.join(format!("provider-gate-{nonce}.status"));
        let release_path = runtime_directory.join(format!("provider-gate-{nonce}.release"));
        Self {
            status_path,
            release_path,
            status: None,
            input,
        }
    }

    pub(crate) fn command(
        &self,
        host_process: &ProcessDescriptor,
        provider_program: &Path,
        provider_args: &[String],
    ) -> io::Result<CommandBuilder> {
        let current_exe = std::env::current_exe()?;
        let mut command = gate_command(&current_exe);
        command.arg(SUBCOMMAND);
        command.arg(host_process.process_id.to_string());
        command.arg(&host_process.start_marker);
        command.arg(&self.status_path);
        command.arg(&self.release_path);
        command.arg(match &self.input {
            Some(input) => input.as_bytes().len().to_string(),
            None => "none".into(),
        });
        command.arg(provider_program);
        command.args(provider_args);
        Ok(command)
    }

    pub(crate) fn wait_until_armed(
        &mut self,
        child: &mut (dyn Child + Send + Sync),
        timeout: Duration,
    ) -> io::Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.status.is_none() {
                match OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&self.status_path)
                {
                    Ok(status) => self.status = Some(status),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            if let Some(status) = self.status.as_ref() {
                match status.try_lock_exclusive() {
                    Ok(()) => {
                        FileExt::unlock(status)?;
                    }
                    Err(error) if lock_is_contended(&error) => return Ok(()),
                    Err(error) => return Err(error),
                }
            }
            if let Some(status) = child.try_wait()? {
                return Err(io::Error::other(format!(
                    "managed provider launch gate exited before arming: {status:?}"
                )));
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "managed provider launch gate did not arm before the deadline",
                ));
            }
            thread::sleep(POLL_INTERVAL);
        }
    }

    pub(crate) fn release_after_checkpoint(
        &mut self,
        timeout: Duration,
    ) -> io::Result<()> {
        let deadline = Instant::now() + timeout;
        if let Some(input) = self.input.take() {
            private_input::send(&self.status_path.with_extension("input"), &input, deadline)?;
        }
        let mut release = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&self.release_path)?;
        release.write_all(b"release")?;
        release.sync_all()?;

        let status = self.status.as_mut().ok_or_else(|| {
            io::Error::other("managed provider launch gate was released before arming")
        })?;
        loop {
            match status.try_lock_exclusive() {
                Ok(()) => break,
                Err(error) if lock_is_contended(&error) => {}
                Err(error) => return Err(error),
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "managed provider did not cross its exec boundary before the deadline",
                ));
            }
            thread::sleep(POLL_INTERVAL);
        }
        status.seek(SeekFrom::Start(0))?;
        let mut failure = String::new();
        status.read_to_string(&mut failure)?;
        if !failure.is_empty() {
            return Err(io::Error::other(failure));
        }
        // The wrapper owns this lock until its exec attempt. An empty payload
        // after the lock transfers proves exec succeeded. From this boundary
        // onward, even an immediate exit is ordinary provider lifecycle state
        // for the Host to publish as Ready -> Exited, not a launch-gate error.
        Ok(())
    }
}

impl Drop for ManagedProviderLaunchGate {
    fn drop(&mut self) {
        if let Some(status) = self.status.as_ref() {
            let _ = FileExt::unlock(status);
        }
        for path in [
            &self.release_path,
            &self.status_path,
            &self.status_path.with_extension("input"),
        ] {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => {}
            }
        }
    }
}

pub(crate) fn run(arguments: &[String]) -> io::Result<()> {
    let [
        host_process_id,
        host_start_marker,
        status_path,
        release_path,
        input_mode,
        provider_program,
        provider_args @ ..,
    ] = arguments
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "managed provider launch gate arguments are incomplete",
        ));
    };
    let host_process = ProcessDescriptor {
        process_id: host_process_id.parse().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "managed provider launch gate Host PID is invalid",
            )
        })?,
        start_marker: host_start_marker.clone(),
    };
    let status_path = Path::new(status_path);
    let release_path = Path::new(release_path);
    if !status_path.is_absolute()
        || !release_path.is_absolute()
        || Path::new(provider_program).as_os_str().is_empty()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "managed provider launch gate paths are invalid",
        ));
    }
    let artifacts = ProviderGateArtifacts {
        status_path,
        release_path,
    };
    // The gate is the PTY session leader. Keep the terminal's ordinary SIGHUP
    // containment active across the complete release-to-exec boundary: an
    // exact Host-generation poll cannot close the race after the durable
    // release marker exists, while the PTY master closing kills either this
    // wrapper or the provider image reached by exec.
    default_sighup()?;
    let input = match input_mode.as_str() {
        "none" => None,
        size => Some(private_input::Receiver::open(
            &status_path.with_extension("input"),
            size.parse().map_err(|_| io::Error::other("invalid managed provider input size"))?,
        )?),
    };
    let mut status = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(artifacts.status_path)?;
    status.lock_exclusive()?;

    let mut provider = Command::new(provider_program);
    provider.args(provider_args);
    let Err(error) = await_release_and_exec(&artifacts, &host_process, input, provider) else {
        return Ok(());
    };
    status.set_len(0)?;
    status.seek(SeekFrom::Start(0))?;
    write!(status, "managed provider exec failed: {error}")?;
    status.sync_all()?;
    Err(error)
}

fn await_release_and_exec(
    artifacts: &ProviderGateArtifacts<'_>,
    host_process: &ProcessDescriptor,
    mut input: Option<private_input::Receiver>,
    mut provider: Command,
) -> io::Result<()> {
    loop {
        match fs::symlink_metadata(artifacts.release_path) {
            Ok(metadata) if metadata.file_type().is_file() => break,
            Ok(_) => {
                return Err(io::Error::other(
                    "managed provider release marker is not a regular file",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        if let Some(receiver) = &mut input {
            receiver.drain()?;
        }
        match probe_local_process_generation(host_process) {
            Ok(LocalProcessGenerationStatus::Live) => {}
            Ok(LocalProcessGenerationStatus::Absent) => return Ok(()),
            Err(error) => {
                return Err(io::Error::other(format!(
                    "managed provider launch gate cannot observe its Host: {error}"
                )));
            }
        }
        thread::sleep(POLL_INTERVAL);
    }

    pause_after_release_observed_for_test()?;
    artifacts.remove();
    let _pipe = input.map(private_input::Receiver::finish).transpose()?;
    lower_managed_priority();
    Err(provider.exec())
}

/// Starts the managed launch gate through macOS `taskpolicy` utility CPU and
/// disk QoS (never `PRIO_DARWIN_BG`, which pins to efficiency cores and
/// throttles idle CPU). Because `taskpolicy` execs `hmux-runtime` in place
/// before the gate arms, the direct `provider.exec()` after release inherits
/// utility QoS without wrapping the provider or breaking exec-failure reporting.
fn gate_command(current_exe: &Path) -> CommandBuilder {
    #[cfg(target_os = "macos")]
    if is_executable_regular_file(Path::new(MACOS_TASKPOLICY)) {
        let mut command = CommandBuilder::new(MACOS_TASKPOLICY);
        command.args(["-c", "utility", "-d", "utility", "--"]);
        command.arg(current_exe);
        return command;
    }
    CommandBuilder::new(current_exe)
}

#[cfg(target_os = "macos")]
fn is_executable_regular_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        // SAFETY: `cpath` is a NUL-terminated path string that outlives `access`.
        .is_ok_and(|cpath| unsafe { libc::access(cpath.as_ptr(), libc::X_OK) } == 0)
}

fn lowered_nice_target(current: libc::c_int) -> Option<libc::c_int> {
    (current < MANAGED_AGENT_NICE).then_some(MANAGED_AGENT_NICE)
}

fn current_process_nice() -> Option<libc::c_int> {
    #[cfg(target_os = "linux")]
    let errno_ptr = unsafe { libc::__errno_location() };
    #[cfg(target_os = "macos")]
    let errno_ptr = unsafe { libc::__error() };
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    // SAFETY: `errno_ptr` points to this thread's errno slot; `getpriority`
    // queries only the calling process (who = 0).
    unsafe {
        *errno_ptr = 0;
        let nice = libc::getpriority(libc::PRIO_PROCESS as _, 0);
        (*errno_ptr == 0).then_some(nice)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    None
}

/// Lowers a managed agent's CPU and disk priority before exec so the person's
/// own apps and standalone terminals come first (#4860). Never raises an
/// already-lowered nice value, and treats OS refusals as non-fatal.
fn lower_managed_priority() {
    let target_nice = match current_process_nice() {
        Some(current) => lowered_nice_target(current),
        None => Some(MANAGED_AGENT_NICE),
    };
    if let Some(nice) = target_nice {
        // SAFETY: `setpriority` targets only this single-threaded child process.
        unsafe {
            libc::setpriority(libc::PRIO_PROCESS as _, 0, nice);
        }
    }
    #[cfg(target_os = "linux")]
    // Best-effort I/O class, lowest priority (7): yields disk bandwidth to
    // normal-priority (4) apps without starving on an active disk.
    // SAFETY: `ioprio_set` targets only this process (who = 0).
    unsafe {
        const IOPRIO_WHO_PROCESS: libc::c_long = 1;
        const IOPRIO_CLASS_BE: libc::c_long = 2;
        const IOPRIO_CLASS_SHIFT: libc::c_long = 13;
        const IOPRIO_BEST_EFFORT_LOWEST: libc::c_long = 7;
        libc::syscall(
            libc::SYS_ioprio_set,
            IOPRIO_WHO_PROCESS,
            0 as libc::c_long,
            (IOPRIO_CLASS_BE << IOPRIO_CLASS_SHIFT) | IOPRIO_BEST_EFFORT_LOWEST,
        );
    }
    #[cfg(target_os = "macos")]
    // Disk I/O utility tier fallback in case `/usr/sbin/taskpolicy` was absent.
    // SAFETY: `setiopolicy_np` targets only this process.
    unsafe {
        const IOPOL_TYPE_DISK: libc::c_int = 0;
        const IOPOL_SCOPE_PROCESS: libc::c_int = 0;
        const IOPOL_UTILITY: libc::c_int = 4;
        setiopolicy_np(IOPOL_TYPE_DISK, IOPOL_SCOPE_PROCESS, IOPOL_UTILITY);
    }
}

fn default_sighup() -> io::Result<()> {
    // SAFETY: `signal` receives a valid signal number and the predefined
    // default disposition before this single-threaded wrapper starts provider
    // code. The default remains active across exec as the PTY lifetime fence.
    if unsafe { libc::signal(libc::SIGHUP, libc::SIG_DFL) } == libc::SIG_ERR {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(debug_assertions)]
fn pause_after_release_observed_for_test() -> io::Result<()> {
    let (Some(observed), Some(continue_marker)) = (
        std::env::var_os(RELEASE_OBSERVED_MARKER_ENV),
        std::env::var_os(RELEASE_CONTINUE_MARKER_ENV),
    ) else {
        return Ok(());
    };
    let mut marker = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(observed)?;
    marker.write_all(b"release-observed")?;
    marker.sync_all()?;
    while !Path::new(&continue_marker).try_exists()? {
        thread::sleep(POLL_INTERVAL);
    }
    Ok(())
}

#[cfg(not(debug_assertions))]
fn pause_after_release_observed_for_test() -> io::Result<()> {
    Ok(())
}

struct ProviderGateArtifacts<'a> {
    status_path: &'a Path,
    release_path: &'a Path,
}

impl ProviderGateArtifacts<'_> {
    fn remove(&self) {
        for path in [self.release_path, self.status_path] {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => {}
            }
        }
    }
}

impl Drop for ProviderGateArtifacts<'_> {
    fn drop(&mut self) {
        self.remove();
    }
}

fn lock_is_contended(error: &io::Error) -> bool {
    let expected = fs2::lock_contended_error();
    match (error.raw_os_error(), expected.raw_os_error()) {
        (Some(actual), Some(expected)) => actual == expected,
        _ => error.kind() == expected.kind(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_exec_status_completes_without_a_provider_liveness_guard() {
        let runtime = tempfile::tempdir().unwrap();
        let mut gate = ManagedProviderLaunchGate::prepare(runtime.path(), None);
        let status = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&gate.status_path)
            .unwrap();
        gate.status = Some(status);

        gate.release_after_checkpoint(Duration::from_millis(50))
            .expect("an empty status proves exec succeeded without a second liveness authority");
    }

    #[test]
    fn lowered_nice_never_raises_an_already_lowered_process() {
        assert_eq!(lowered_nice_target(-5), Some(MANAGED_AGENT_NICE));
        assert_eq!(lowered_nice_target(0), Some(MANAGED_AGENT_NICE));
        assert_eq!(lowered_nice_target(9), Some(MANAGED_AGENT_NICE));
        assert_eq!(lowered_nice_target(10), None);
        assert_eq!(lowered_nice_target(15), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_launch_gate_wraps_itself_with_taskpolicy_utility() {
        let command = gate_command(Path::new("/fixture/hmux-runtime"));
        let argv: Vec<&std::ffi::OsStr> = command.get_argv().iter().map(|s| s.as_os_str()).collect();
        if is_executable_regular_file(Path::new(MACOS_TASKPOLICY)) {
            assert_eq!(
                argv,
                [
                    std::ffi::OsStr::new(MACOS_TASKPOLICY),
                    std::ffi::OsStr::new("-c"),
                    std::ffi::OsStr::new("utility"),
                    std::ffi::OsStr::new("-d"),
                    std::ffi::OsStr::new("utility"),
                    std::ffi::OsStr::new("--"),
                    std::ffi::OsStr::new("/fixture/hmux-runtime"),
                ]
            );
        } else {
            assert_eq!(argv, [std::ffi::OsStr::new("/fixture/hmux-runtime")]);
        }
    }
}
