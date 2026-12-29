//! Normal-priority detached backend launcher owned by one managed Unix Host.
//!
//! A managed provider runs at lowered CPU and I/O priority (#4860), so on
//! macOS and Linux a `dure-control-plane serve` process spawned directly from
//! an agent's shell would inherit that lowered priority (and pass it to every
//! standalone terminal it starts) because non-root processes cannot raise
//! `nice` or leave macOS utility QoS.
//!
//! The Host itself keeps normal priority. For `SessionClass::Managed`, it
//! exposes a private owner-only Unix socket in its runtime directory via
//! [`HMUX_SERVICE_LAUNCH_SOCKET_ENV`]. Same-user callers may ask it to spawn
//! `dure-control-plane serve` detached in its own session (`setsid`), returning
//! the new PID immediately and reporting early exits while the CLI remains
//! connected. Once the CLI disconnects (or the short startup watch expires),
//! the worker releases its admission slot and client socket immediately and
//! hands the still-running child to a single shared background reaper so
//! long-lived backends never pin threads, slots, or socket descriptors and
//! still outlive this Host when it shuts down.

use hmux_local_platform::local_peer_identity::verify_pathname_socket_same_user;
use hmux_runtime_contract::{
    HMUX_PROVIDER_EXIT_DIAGNOSTIC_FILE_ENV, HMUX_SERVICE_LAUNCH_SOCKET_ENV,
    SERVICE_LAUNCH_SCHEMA_VERSION, ServiceLaunchExitNotice, ServiceLaunchReply,
    ServiceLaunchRequest,
};
use portable_pty::CommandBuilder;
use serde::Serialize;
use std::ffi::{CString, OsStr};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;

const ALLOWED_PROGRAM_NAME: &str = "dure-control-plane";
const ALLOWED_SUBCOMMAND: &str = "serve";
const MAX_REQUEST_BYTES: usize = 512 * 1024;
const MAX_ARGS: usize = 64;
const MAX_ENV_ENTRIES: usize = 1024;
const MAX_CONCURRENT_REQUESTS: usize = 16;
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(5);
const RESPONSE_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
/// Upper bound for reporting early startup exits back to a connected CLI
/// (the CLI's own `untilServiceReady` wait caps at 15 s on Unix).
const EARLY_EXIT_WATCH_LIMIT: Duration = Duration::from_secs(20);
const EARLY_EXIT_POLL_INTERVAL: Duration = Duration::from_millis(25);
const REAPER_SWEEP_INTERVAL: Duration = Duration::from_secs(1);

struct SharedState {
    stopped: Mutex<bool>,
    stopped_changed: Condvar,
    active_requests: AtomicUsize,
    detached_children: Mutex<Vec<Child>>,
    reaper_wake: Condvar,
}

impl SharedState {
    fn new() -> Self {
        Self {
            stopped: Mutex::new(false),
            stopped_changed: Condvar::new(),
            active_requests: AtomicUsize::new(0),
            detached_children: Mutex::new(Vec::new()),
            reaper_wake: Condvar::new(),
        }
    }

    fn is_stopped(&self) -> bool {
        self.stopped.lock().map_or(true, |stopped| *stopped)
    }

    fn sleep_unless_stopped(&self, duration: Duration) -> bool {
        let Ok(guard) = self.stopped.lock() else {
            return true;
        };
        if *guard {
            return true;
        }
        let (guard, _) = self
            .stopped_changed
            .wait_timeout_while(guard, duration, |stopped| !*stopped)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard
    }

    fn hand_to_reaper(&self, child: Child) {
        if let Ok(mut children) = self.detached_children.lock() {
            children.retain_mut(|existing| !matches!(existing.try_wait(), Ok(Some(_)) | Err(_)));
            children.push(child);
            self.reaper_wake.notify_one();
        }
    }
}

struct ActiveRequestGuard(Arc<SharedState>);

impl ActiveRequestGuard {
    fn try_acquire(state: &Arc<SharedState>) -> Option<Self> {
        let mut current = state.active_requests.load(Ordering::Acquire);
        loop {
            if current >= MAX_CONCURRENT_REQUESTS {
                return None;
            }
            match state.active_requests.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self(Arc::clone(state))),
                Err(observed) => current = observed,
            }
        }
    }
}

impl Drop for ActiveRequestGuard {
    fn drop(&mut self) {
        self.0.active_requests.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(crate) struct DetachedServiceLauncher {
    socket_path: PathBuf,
    state: Arc<SharedState>,
    accept_thread: Option<thread::JoinHandle<()>>,
    reaper_thread: Option<thread::JoinHandle<()>>,
}

impl DetachedServiceLauncher {
    pub(crate) fn start(runtime_directory: &Path) -> io::Result<Self> {
        let nonce = Uuid::new_v4().simple().to_string();
        // Same 29-byte name budget as the Host's primary `{nonce[..24]}.sock`.
        let socket_path = runtime_directory.join(format!("{}-svc.sock", &nonce[..20]));
        let listener = UnixListener::bind(&socket_path)?;
        if let Err(error) = fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600)) {
            let _ = fs::remove_file(&socket_path);
            return Err(error);
        }
        let state = Arc::new(SharedState::new());
        let reaper_state = Arc::clone(&state);
        let reaper_thread = thread::Builder::new()
            .name("hmux-svc-reap".into())
            .spawn(move || reaper_loop(reaper_state))
            .inspect_err(|_| {
                let _ = fs::remove_file(&socket_path);
            })?;
        let accept_state = Arc::clone(&state);
        let accept_thread = match thread::Builder::new()
            .name("hmux-svc-accept".into())
            .spawn(move || accept_loop(listener, accept_state))
        {
            Ok(thread) => thread,
            Err(error) => {
                if let Ok(mut stopped) = state.stopped.lock() {
                    *stopped = true;
                }
                state.reaper_wake.notify_all();
                let _ = reaper_thread.join();
                let _ = fs::remove_file(&socket_path);
                return Err(error);
            }
        };
        Ok(Self {
            socket_path,
            state,
            accept_thread: Some(accept_thread),
            reaper_thread: Some(reaper_thread),
        })
    }

    pub(crate) fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Stops accepting new launch requests, stops the shared reaper thread
    /// without waiting for or signalling live detached backends, and removes
    /// the socket file.
    pub(crate) fn shutdown(&mut self) {
        if let Ok(mut stopped) = self.state.stopped.lock() {
            *stopped = true;
        }
        self.state.stopped_changed.notify_all();
        self.state.reaper_wake.notify_all();
        if let Some(thread) = self.accept_thread.take() {
            let _ = UnixStream::connect(&self.socket_path);
            let _ = thread.join();
        }
        if let Some(thread) = self.reaper_thread.take() {
            let _ = thread.join();
        }
        let _ = fs::remove_file(&self.socket_path);
    }
}

impl Drop for DetachedServiceLauncher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Exposes this Host's normal-priority backend launcher socket to a managed
/// provider, and strips any enclosing session's socket from standalone ones.
pub(crate) fn offer(launcher: Option<&DetachedServiceLauncher>, command: &mut CommandBuilder) {
    match launcher {
        Some(launcher) => command.env(HMUX_SERVICE_LAUNCH_SOCKET_ENV, launcher.socket_path()),
        None => command.env_remove(HMUX_SERVICE_LAUNCH_SOCKET_ENV),
    }
}

fn reaper_loop(state: Arc<SharedState>) {
    let mut children = match state.detached_children.lock() {
        Ok(children) => children,
        Err(_) => return,
    };
    loop {
        children.retain_mut(|child| !matches!(child.try_wait(), Ok(Some(_)) | Err(_)));
        if state.is_stopped() {
            break;
        }
        children = if children.is_empty() {
            match state.reaper_wake.wait(children) {
                Ok(guard) => guard,
                Err(_) => break,
            }
        } else {
            match state
                .reaper_wake
                .wait_timeout(children, REAPER_SWEEP_INTERVAL)
            {
                Ok((guard, _)) => guard,
                Err(_) => break,
            }
        };
    }
}

fn accept_loop(listener: UnixListener, state: Arc<SharedState>) {
    let mut retry_delay = Duration::ZERO;
    loop {
        if state.is_stopped() {
            break;
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if state.is_stopped() {
                    break;
                }
                retry_delay = Duration::ZERO;
                if verify_pathname_socket_same_user(&stream).is_err() {
                    continue;
                }
                let Some(guard) = ActiveRequestGuard::try_acquire(&state) else {
                    let mut stream = stream;
                    let _ = stream.set_write_timeout(Some(RESPONSE_WRITE_TIMEOUT));
                    write_json_line(
                        &mut stream,
                        &ServiceLaunchReply::refused("launcher is busy"),
                    );
                    continue;
                };
                let worker_state = Arc::clone(&state);
                let _ = thread::Builder::new()
                    .name("hmux-svc-launch".into())
                    .spawn(move || {
                        let _guard = guard;
                        handle_connection(stream, worker_state);
                    });
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error)
                if matches!(error.raw_os_error(), Some(libc::EBADF) | Some(libc::EINVAL)) =>
            {
                break;
            }
            Err(_) => {
                // Keep serving through transient accept errors (ECONNABORTED,
                // EMFILE, ENFILE, ENOBUFS, ENOMEM), matching `connection_accept.rs`.
                retry_delay =
                    (retry_delay * 2).clamp(Duration::from_millis(50), Duration::from_secs(1));
                if state.sleep_unless_stopped(retry_delay) {
                    break;
                }
            }
        }
    }
}

fn handle_connection(mut stream: UnixStream, state: Arc<SharedState>) {
    if stream.set_read_timeout(Some(REQUEST_READ_TIMEOUT)).is_err()
        || stream
            .set_write_timeout(Some(RESPONSE_WRITE_TIMEOUT))
            .is_err()
    {
        return;
    }
    let request = match read_request(&stream) {
        Ok(request) => request,
        Err(reason) => {
            write_json_line(&mut stream, &ServiceLaunchReply::refused(reason));
            return;
        }
    };
    let mut child = match spawn_validated_service(request) {
        Ok(child) => child,
        Err(reason) => {
            write_json_line(&mut stream, &ServiceLaunchReply::refused(reason));
            return;
        }
    };
    let pid = child.id();
    write_json_line(&mut stream, &ServiceLaunchReply::started(pid));

    // Watch for an early exit while the CLI is still connected (up to
    // `EARLY_EXIT_WATCH_LIMIT`). As soon as the CLI disconnects (once the
    // backend answers ping) or the watch window elapses, release this worker
    // slot and socket immediately and hand the live backend to the shared
    // reaper so long-lived services never pin slots, threads, or FDs.
    let _ = stream.set_nonblocking(true);
    let deadline = Instant::now() + EARLY_EXIT_WATCH_LIMIT;
    let mut probe = [0_u8; 1];
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_write_timeout(Some(RESPONSE_WRITE_TIMEOUT));
                write_json_line(&mut stream, &ServiceLaunchExitNotice::new(status.code()));
                return;
            }
            Err(_) => return,
            Ok(None) => {}
        }
        if state.is_stopped() || Instant::now() >= deadline {
            break;
        }
        match stream.read(&mut probe) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
        if state.sleep_unless_stopped(EARLY_EXIT_POLL_INTERVAL) {
            break;
        }
    }
    drop(stream);
    state.hand_to_reaper(child);
}

fn read_request(stream: &UnixStream) -> Result<ServiceLaunchRequest, String> {
    let mut line = Vec::new();
    let mut reader = BufReader::new(stream.take((MAX_REQUEST_BYTES + 1) as u64));
    reader
        .read_until(b'\n', &mut line)
        .map_err(|_| "could not read service launch request".to_string())?;
    if line.is_empty() || line.len() > MAX_REQUEST_BYTES || !line.ends_with(b"\n") {
        return Err("service launch request is empty or exceeds size limit".into());
    }
    let request: ServiceLaunchRequest = serde_json::from_slice(&line)
        .map_err(|_| "service launch request is malformed".to_string())?;
    if request.schema_version != SERVICE_LAUNCH_SCHEMA_VERSION {
        return Err("unsupported service launch schema version".into());
    }
    Ok(request)
}

fn spawn_validated_service(request: ServiceLaunchRequest) -> Result<Child, String> {
    let executable = validate_executable(&request.executable)?;
    validate_argv(&request.argv)?;
    let cwd = request.cwd.as_deref().map(validate_cwd).transpose()?;
    if request.env.len() > MAX_ENV_ENTRIES {
        return Err("service launch environment exceeds limit".into());
    }
    let stderr_file = request
        .stderr_path
        .as_deref()
        .map(open_validated_stderr)
        .transpose()?;

    let mut command = Command::new(&executable);
    command.args(&request.argv);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command.env_clear();
    for (key, value) in request.env {
        if key.is_empty()
            || key.contains('=')
            || key.contains('\0')
            || value.contains('\0')
            || key == HMUX_SERVICE_LAUNCH_SOCKET_ENV
            || key == HMUX_PROVIDER_EXIT_DIAGNOSTIC_FILE_ENV
        {
            continue;
        }
        command.env(key, value);
    }
    command.stdin(Stdio::null());
    command.stdout(Stdio::null());
    match stderr_file {
        Some(file) => command.stderr(Stdio::from(file)),
        None => command.stderr(Stdio::null()),
    };
    // SAFETY: `setsid` is async-signal-safe and detaches the spawned service
    // into its own session so it outlives both the calling CLI and this Host.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command
        .spawn()
        .map_err(|error| format!("service launch failed: {error}"))
}

fn validate_executable(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() || raw.contains('\0') {
        return Err("service executable path is invalid".into());
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err("service executable path must be absolute".into());
    }
    if path.file_name() != Some(OsStr::new(ALLOWED_PROGRAM_NAME)) {
        return Err("service launcher only starts dure-control-plane".into());
    }
    let metadata =
        fs::symlink_metadata(path).map_err(|_| "service executable does not exist".to_string())?;
    if !metadata.file_type().is_file() {
        return Err("service executable must be a regular file".into());
    }
    // SAFETY: `geteuid` has no arguments and cannot fail.
    let euid = unsafe { libc::geteuid() };
    let mode = metadata.permissions().mode();
    if (metadata.uid() != euid && metadata.uid() != 0) || (mode & 0o002) != 0 || (mode & 0o111) == 0
    {
        return Err("service executable permissions are not trusted".into());
    }
    let cpath = CString::new(raw.as_bytes())
        .map_err(|_| "service executable path contains NUL".to_string())?;
    // SAFETY: `cpath` is a NUL-terminated path string that outlives `access`.
    if unsafe { libc::access(cpath.as_ptr(), libc::X_OK) } != 0 {
        return Err("service executable is not runnable".into());
    }
    Ok(path.to_path_buf())
}

fn validate_argv(argv: &[String]) -> Result<(), String> {
    if argv.is_empty() || argv.len() > MAX_ARGS {
        return Err("service launch arguments are out of bounds".into());
    }
    if argv[0] != ALLOWED_SUBCOMMAND {
        return Err("service launcher only starts `dure-control-plane serve`".into());
    }
    if argv.iter().any(|arg| arg.contains('\0')) {
        return Err("service launch arguments contain NUL".into());
    }
    Ok(())
}

fn validate_cwd(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() || raw.contains('\0') {
        return Err("service working directory is invalid".into());
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err("service working directory must be absolute".into());
    }
    if !fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
        return Err("service working directory does not exist".into());
    }
    Ok(path.to_path_buf())
}

fn open_validated_stderr(raw: &str) -> Result<File, String> {
    if raw.is_empty() || raw.contains('\0') {
        return Err("service stderr path is invalid".into());
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err("service stderr path must be absolute".into());
    }
    // `O_NONBLOCK` ensures opening a FIFO without a reader fails immediately
    // with ENXIO instead of blocking a Host worker thread indefinitely.
    let file = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "service stderr file could not be opened".to_string())?;
    let metadata = file
        .metadata()
        .map_err(|_| "service stderr file metadata is unavailable".to_string())?;
    // SAFETY: `geteuid` has no arguments and cannot fail.
    let euid = unsafe { libc::geteuid() };
    if !metadata.file_type().is_file()
        || metadata.uid() != euid
        || (metadata.permissions().mode() & 0o077) != 0
        || metadata.nlink() != 1
    {
        return Err("service stderr file must be a private owner-only regular file".into());
    }
    // Clear `O_NONBLOCK` now that `fstat` proved this is a regular file.
    let fd = file.as_raw_fd();
    // SAFETY: `fd` is an open file descriptor owned by `file`.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags >= 0 {
        // SAFETY: `fd` is an open file descriptor owned by `file`.
        unsafe {
            libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK);
        }
    }
    Ok(file)
}

fn write_json_line<T: Serialize>(stream: &mut UnixStream, value: &T) {
    if let Ok(mut payload) = serde_json::to_vec(value) {
        payload.push(b'\n');
        let _ = stream.write_all(&payload);
        let _ = stream.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn send_request(socket: &Path, request: &serde_json::Value) -> Vec<serde_json::Value> {
        let mut stream = UnixStream::connect(socket).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut payload = serde_json::to_vec(request).unwrap();
        payload.push(b'\n');
        stream.write_all(&payload).unwrap();
        stream.flush().unwrap();
        let reader = BufReader::new(stream);
        reader
            .lines()
            .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
            .collect()
    }

    fn write_fixture_backend(dir: &Path, name: &str, script: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn offers_socket_to_managed_and_strips_it_from_standalone() {
        let runtime = tempfile::tempdir().unwrap();
        let mut launcher = DetachedServiceLauncher::start(runtime.path()).unwrap();
        let mut command = CommandBuilder::new("/bin/true");
        offer(Some(&launcher), &mut command);
        assert_eq!(
            command.get_env(HMUX_SERVICE_LAUNCH_SOCKET_ENV),
            Some(launcher.socket_path().as_os_str())
        );
        offer(None, &mut command);
        assert_eq!(command.get_env(HMUX_SERVICE_LAUNCH_SOCKET_ENV), None);
        let socket_path = launcher.socket_path().to_path_buf();
        assert!(socket_path.exists());
        launcher.shutdown();
        assert!(!socket_path.exists());
    }

    #[test]
    fn refuses_non_control_plane_programs_non_serve_subcommands_and_unsafe_stderr() {
        let dir = tempfile::tempdir().unwrap();
        let mut launcher = DetachedServiceLauncher::start(dir.path()).unwrap();
        let other = write_fixture_backend(dir.path(), "other-program", "#!/bin/sh\nexit 0\n");
        let backend =
            write_fixture_backend(dir.path(), "dure-control-plane", "#!/bin/sh\nexit 0\n");
        let symlinked = dir.path().join("linked-dir");
        fs::create_dir(&symlinked).unwrap();
        let linked_backend = symlinked.join("dure-control-plane");
        symlink(&backend, &linked_backend).unwrap();

        let bad_stderr = dir.path().join("world-readable.log");
        fs::write(&bad_stderr, "").unwrap();
        fs::set_permissions(&bad_stderr, fs::Permissions::from_mode(0o644)).unwrap();

        let linked_stderr = dir.path().join("linked.log");
        let private_stderr = dir.path().join("private.log");
        fs::write(&private_stderr, "").unwrap();
        fs::set_permissions(&private_stderr, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&private_stderr, &linked_stderr).unwrap();

        // A FIFO without a reader must be refused immediately without blocking.
        let fifo_stderr = dir.path().join("blocked.fifo");
        let cfifo = CString::new(fifo_stderr.to_string_lossy().as_bytes()).unwrap();
        // SAFETY: `cfifo` is a NUL-terminated path string in our tempdir.
        assert_eq!(unsafe { libc::mkfifo(cfifo.as_ptr(), 0o600) }, 0);

        for request in [
            serde_json::json!({
                "schemaVersion": 99,
                "executable": backend,
                "argv": ["serve"],
                "env": {},
            }),
            serde_json::json!({
                "schemaVersion": SERVICE_LAUNCH_SCHEMA_VERSION,
                "executable": other,
                "argv": ["serve"],
                "env": {},
            }),
            serde_json::json!({
                "schemaVersion": SERVICE_LAUNCH_SCHEMA_VERSION,
                "executable": backend,
                "argv": ["preflight"],
                "env": {},
            }),
            serde_json::json!({
                "schemaVersion": SERVICE_LAUNCH_SCHEMA_VERSION,
                "executable": linked_backend,
                "argv": ["serve"],
                "env": {},
            }),
            serde_json::json!({
                "schemaVersion": SERVICE_LAUNCH_SCHEMA_VERSION,
                "executable": backend,
                "argv": ["serve"],
                "env": {},
                "stderrPath": bad_stderr,
            }),
            serde_json::json!({
                "schemaVersion": SERVICE_LAUNCH_SCHEMA_VERSION,
                "executable": backend,
                "argv": ["serve"],
                "env": {},
                "stderrPath": linked_stderr,
            }),
            serde_json::json!({
                "schemaVersion": SERVICE_LAUNCH_SCHEMA_VERSION,
                "executable": backend,
                "argv": ["serve"],
                "env": {},
                "stderrPath": fifo_stderr,
            }),
        ] {
            let replies = send_request(launcher.socket_path(), &request);
            assert_eq!(replies.len(), 1, "{replies:?}");
            assert_eq!(replies[0]["schemaVersion"], SERVICE_LAUNCH_SCHEMA_VERSION);
            assert_eq!(replies[0]["ok"], false, "{replies:?}");
        }
        launcher.shutdown();
    }

    #[test]
    fn spawns_detached_control_plane_serve_streams_exit_and_strips_socket_env() {
        let dir = tempfile::tempdir().unwrap();
        let mut launcher = DetachedServiceLauncher::start(dir.path()).unwrap();
        let observed = dir.path().join("observed.txt");
        let stderr_path = dir.path().join("start-report.log");
        fs::write(&stderr_path, "").unwrap();
        fs::set_permissions(&stderr_path, fs::Permissions::from_mode(0o600)).unwrap();

        let backend = write_fixture_backend(
            dir.path(),
            "dure-control-plane",
            &format!(
                "#!/bin/sh\nprintf 'sock=%s\\nmarker=%s\\n' \"${{{HMUX_SERVICE_LAUNCH_SOCKET_ENV}:-}}\" \"${{TEST_MARKER:-}}\" > \"{}\"\nprintf 'dure-control-plane: simulated exit\\n' >&2\nexit 4\n",
                observed.display()
            ),
        );

        let replies = send_request(
            launcher.socket_path(),
            &serde_json::json!({
                "schemaVersion": SERVICE_LAUNCH_SCHEMA_VERSION,
                "executable": backend,
                "argv": ["serve", "--home", dir.path()],
                "cwd": dir.path(),
                "env": {
                    "PATH": "/usr/bin:/bin",
                    "TEST_MARKER": "ok",
                    HMUX_SERVICE_LAUNCH_SOCKET_ENV: launcher.socket_path(),
                },
                "stderrPath": stderr_path,
            }),
        );
        assert_eq!(replies.len(), 2, "{replies:?}");
        assert_eq!(replies[0]["schemaVersion"], SERVICE_LAUNCH_SCHEMA_VERSION);
        assert_eq!(replies[0]["ok"], true);
        assert!(replies[0]["pid"].as_u64().is_some_and(|pid| pid > 0));
        assert_eq!(replies[1]["schemaVersion"], SERVICE_LAUNCH_SCHEMA_VERSION);
        assert_eq!(replies[1]["exited"], 4);
        assert_eq!(fs::read_to_string(&observed).unwrap(), "sock=\nmarker=ok\n");
        assert_eq!(
            fs::read_to_string(&stderr_path).unwrap(),
            "dure-control-plane: simulated exit\n"
        );
        launcher.shutdown();
    }

    #[test]
    fn long_lived_backends_release_request_slots_once_the_cli_disconnects() {
        let dir = tempfile::tempdir().unwrap();
        let mut launcher = DetachedServiceLauncher::start(dir.path()).unwrap();
        let backend =
            write_fixture_backend(dir.path(), "dure-control-plane", "#!/bin/sh\nsleep 30\n");
        let mut pids = Vec::new();
        // Launch more long-lived backends than MAX_CONCURRENT_REQUESTS, closing
        // each client socket immediately after receiving the started reply (as
        // the CLI does once `untilServiceReady` completes).
        for _ in 0..(MAX_CONCURRENT_REQUESTS + 4) {
            let mut stream = UnixStream::connect(launcher.socket_path()).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let payload = serde_json::json!({
                "schemaVersion": SERVICE_LAUNCH_SCHEMA_VERSION,
                "executable": backend,
                "argv": ["serve"],
                "cwd": dir.path(),
                "env": { "PATH": "/usr/bin:/bin" },
            });
            writeln!(stream, "{payload}").unwrap();
            stream.flush().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let reply: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(reply["ok"], true, "slot exhausted prematurely: {reply:?}");
            pids.push(reply["pid"].as_u64().unwrap() as libc::pid_t);
            drop(stream);
            // Wait briefly for the worker to observe peer EOF and free its slot.
            let deadline = Instant::now() + Duration::from_secs(2);
            while launcher.state.active_requests.load(Ordering::Acquire) > 0 {
                assert!(
                    Instant::now() < deadline,
                    "worker slot was not released after EOF"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
        launcher.shutdown();
        for pid in pids {
            // SAFETY: terminating our own fixture sleep processes during test cleanup.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
}
