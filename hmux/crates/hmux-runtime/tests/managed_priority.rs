#![cfg(any(target_os = "linux", target_os = "macos"))]

#[path = "../../hmux-client/src/state_wait.rs"]
mod state_wait;

use hmux_client::{
    LocalSessionCatalog, ManagedCreateAdvanceResolution, ManagedCreateFailureDisposition,
    ManagedCreateRequest, ManagedSessionCreator, ManagedSessionStopper, ManagedStopRequest,
    PermissionMode, SessionDescriptor, SessionLifecycle, StandaloneCreateRequest,
    StandaloneSessionCreator,
};
use hmux_runtime_contract::HMUX_SERVICE_LAUNCH_SOCKET_ENV;
use state_wait::STATE_WAIT;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

const PRIORITY_FIXTURE_CONFIG_FILE: &str = "priority-fixture-config.json";
const PRIORITY_TEST_CWD_ENV: &str = "HMUX_PRIORITY_TEST_CWD";
const PRIORITY_TEST_BIN_ENV: &str = "HMUX_PRIORITY_TEST_BIN";

fn write_atomic(path: &Path, contents: &str) {
    let temp = path.with_extension("tmp");
    fs::write(&temp, contents).unwrap();
    fs::rename(&temp, path).unwrap();
}

fn wait_for_path(path: &Path) {
    let deadline = Instant::now() + STATE_WAIT;
    while !path.exists() {
        assert!(Instant::now() < deadline, "timed out waiting for {path:?}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn exact_managed_stop_request(
    stop_id: impl Into<String>,
    descriptor: &SessionDescriptor,
) -> ManagedStopRequest {
    ManagedStopRequest::new(stop_id, &descriptor.session_id, &descriptor.workspace_id)
        .and_then(|request| {
            request.with_expected_fence(
                &descriptor.runner_principal,
                &descriptor.runner_instance,
                descriptor.channel_epoch.parse().unwrap(),
                &descriptor.host_instance_id,
                &descriptor.terminal_epoch,
            )
        })
        .unwrap()
}

fn stop_ready_managed_sessions(discovery_root: &Path, cwd: &Path) {
    let ready = LocalSessionCatalog::new(discovery_root)
        .list()
        .unwrap()
        .into_iter()
        .filter(|descriptor| {
            descriptor.lifecycle == SessionLifecycle::Ready
                && descriptor.session_class == hmux_client::SessionClass::Managed
        })
        .collect::<Vec<_>>();
    let stopper = ManagedSessionStopper::new(env!("CARGO_BIN_EXE_hmux-runtime"), cwd)
        .with_discovery_root(discovery_root);
    for descriptor in ready {
        stopper
            .stop(exact_managed_stop_request(
                format!("priority-cleanup-{}", descriptor.session_id),
                &descriptor,
            ))
            .unwrap();
    }
}

fn process_nice(pid: u32) -> libc::c_int {
    // POSIX `getpriority` can legitimately return -1, so clear errno first.
    #[cfg(target_os = "linux")]
    let errno_ptr = unsafe { libc::__errno_location() };
    #[cfg(target_os = "macos")]
    let errno_ptr = unsafe { libc::__error() };
    unsafe {
        *errno_ptr = 0;
        let nice = libc::getpriority(libc::PRIO_PROCESS as _, pid as libc::id_t);
        assert_eq!(
            *errno_ptr,
            0,
            "getpriority({pid}) failed: {}",
            std::io::Error::from_raw_os_error(*errno_ptr)
        );
        nice
    }
}

#[cfg(target_os = "linux")]
fn process_ioprio(pid: u32) -> libc::c_long {
    const IOPRIO_WHO_PROCESS: libc::c_long = 1;
    unsafe {
        libc::syscall(
            libc::SYS_ioprio_get,
            IOPRIO_WHO_PROCESS,
            pid as libc::c_long,
        )
    }
}

#[cfg(target_os = "macos")]
fn process_macos_pri_and_nice(pid: u32) -> (i32, i32) {
    let output = Command::new("ps")
        .args(["-o", "pri=,nice=", "-p", &pid.to_string()])
        .output()
        .expect("ps -o pri=,nice= must run");
    assert!(output.status.success(), "ps failed for pid {pid}");
    let text = String::from_utf8_lossy(&output.stdout);
    let mut parts = text.split_whitespace();
    let pri: i32 = parts.next().expect("ps pri").parse().expect("numeric pri");
    let nice: i32 = parts
        .next()
        .expect("ps nice")
        .parse()
        .expect("numeric nice");
    (pri, nice)
}

fn read_two_pids(path: &Path) -> (u32, u32) {
    let text = fs::read_to_string(path).unwrap();
    let mut lines = text.lines();
    let first: u32 = lines.next().expect("provider pid").trim().parse().unwrap();
    let second: u32 = lines.next().expect("child pid").trim().parse().unwrap();
    (first, second)
}

#[test]
fn managed_sessions_lower_priority_for_provider_and_children_while_standalone_stays_normal() {
    let state = tempfile::tempdir().unwrap();
    let root = state.path().join("discovery");
    let cwd = state.path().canonicalize().unwrap();
    let baseline_nice = process_nice(0);
    #[cfg(target_os = "linux")]
    let baseline_ioprio = process_ioprio(0);
    #[cfg(target_os = "macos")]
    let (baseline_pri, _) = process_macos_pri_and_nice(std::process::id());

    let managed_creator =
        ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime")).with_discovery_root(&root);
    let managed_request = ManagedCreateRequest::new(
        "priority-managed-create",
        "priority-managed-session",
        "priority-workspace",
        "fixture",
        PermissionMode::Default,
        &cwd,
        vec![
            "/bin/sh".into(),
            "-c".into(),
            "sleep 120 & child=$!; printf '%s\\n%s\\n' \"$$\" \"$child\" > managed.pids.tmp; mv managed.pids.tmp managed.pids; wait".into(),
        ],
        24,
        80,
    )
    .unwrap();
    let _managed = match managed_creator
        .create_or_reconcile_and_advance(managed_request)
        .unwrap()
    {
        ManagedCreateAdvanceResolution::Current(created) => created,
        other => panic!("unexpected managed priority launch resolution: {other:?}"),
    };
    wait_for_path(&cwd.join("managed.pids"));
    let (managed_provider_pid, managed_child_pid) = read_two_pids(&cwd.join("managed.pids"));

    let expected_managed_nice = baseline_nice.max(10);
    for pid in [managed_provider_pid, managed_child_pid] {
        assert_eq!(
            process_nice(pid),
            expected_managed_nice,
            "managed process {pid} must run at nice {expected_managed_nice}"
        );
        #[cfg(target_os = "linux")]
        {
            const EXPECTED_IO_BE7: libc::c_long = (2 << 13) | 7;
            assert_eq!(
                process_ioprio(pid),
                EXPECTED_IO_BE7,
                "managed process {pid} must run at best-effort I/O priority 7"
            );
        }
        #[cfg(target_os = "macos")]
        {
            let (pri, nice) = process_macos_pri_and_nice(pid);
            assert_eq!(
                nice, expected_managed_nice,
                "managed process {pid} must report nice {expected_managed_nice}"
            );
            assert_eq!(
                pri, 20,
                "managed process {pid} must run at macOS utility QoS (pri 20, never DARWIN_BG pri 4)"
            );
        }
    }
    stop_ready_managed_sessions(&root, &cwd);

    let standalone_creator = StandaloneSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(&root);
    let standalone_request = StandaloneCreateRequest::new(
        cwd.clone(),
        Some("priority-standalone-session".into()),
        vec![
            "/bin/sh".into(),
            "-c".into(),
            "sleep 120 & child=$!; printf '%s\\n%s\\n' \"$$\" \"$child\" > standalone.pids.tmp; mv standalone.pids.tmp standalone.pids; wait".into(),
        ],
        24,
        80,
    )
    .unwrap();
    let standalone = standalone_creator.create(standalone_request).unwrap();
    wait_for_path(&cwd.join("standalone.pids"));
    let (standalone_provider_pid, standalone_child_pid) =
        read_two_pids(&cwd.join("standalone.pids"));

    for pid in [standalone_provider_pid, standalone_child_pid] {
        assert_eq!(
            process_nice(pid),
            baseline_nice,
            "standalone process {pid} must keep normal nice {baseline_nice}"
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            process_ioprio(pid),
            baseline_ioprio,
            "standalone process {pid} must keep normal I/O priority"
        );
        #[cfg(target_os = "macos")]
        {
            let (pri, nice) = process_macos_pri_and_nice(pid);
            assert_eq!(nice, baseline_nice);
            assert_eq!(
                pri, baseline_pri,
                "standalone process {pid} must keep default macOS priority {baseline_pri}"
            );
        }
    }
    standalone
        .session()
        .terminate_standalone(&LocalSessionCatalog::new(&root), STATE_WAIT)
        .unwrap();
}

#[test]
fn managed_launch_gate_still_reports_exec_failure_for_broken_executable_script() {
    let state = tempfile::tempdir().unwrap();
    let root = state.path().join("discovery");
    let cwd = state.path().canonicalize().unwrap();
    let broken = cwd.join("broken-provider");
    fs::write(&broken, b"#!/nonexistent/dure-missing-interpreter\n").unwrap();
    fs::set_permissions(&broken, fs::Permissions::from_mode(0o700)).unwrap();

    let creator =
        ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime")).with_discovery_root(&root);
    let request = ManagedCreateRequest::new(
        "priority-broken-exec",
        "priority-broken-session",
        "priority-broken-workspace",
        "fixture",
        PermissionMode::Default,
        &cwd,
        vec![broken.to_string_lossy().into_owned()],
        24,
        80,
    )
    .unwrap();
    let failure = creator
        .create_with_disposition(request)
        .expect_err("a +x script whose exec fails must fail at the launch gate, not publish Ready");
    assert_eq!(
        failure.disposition(),
        ManagedCreateFailureDisposition::Retryable,
        "{failure}"
    );
    assert!(
        failure
            .to_string()
            .contains("managed session did not become ready in time"),
        "{failure}"
    );
    let published = LocalSessionCatalog::new(&root)
        .list()
        .unwrap()
        .into_iter()
        .filter(|descriptor| descriptor.session_id == "priority-broken-session")
        .collect::<Vec<_>>();
    assert!(
        published.is_empty(),
        "failed launch-gate exec must not publish Ready or Exited sessions: {published:?}"
    );
}

#[test]
#[ignore = "launched by backend_started_from_managed_session_and_its_standalone_terminal_run_at_normal_priority"]
fn managed_session_starts_backend_fixture() {
    let Ok(config_text) = fs::read_to_string(PRIORITY_FIXTURE_CONFIG_FILE) else {
        return;
    };
    let config: serde_json::Value = serde_json::from_str(&config_text).unwrap();
    let cwd = PathBuf::from(config["cwd"].as_str().unwrap());
    let test_bin = config["testBin"].as_str().unwrap().to_string();
    let backend_bin = config["backendBin"].as_str().unwrap().to_string();

    write_atomic(
        &cwd.join("managed.pid"),
        &format!("{}\n", std::process::id()),
    );

    let socket = std::env::var(HMUX_SERVICE_LAUNCH_SOCKET_ENV)
        .expect("managed session must receive HMUX_SERVICE_LAUNCH_SOCKET");

    // Non-control-plane launches from inside the managed session must be refused.
    {
        let mut stream = UnixStream::connect(&socket).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let payload = serde_json::json!({
            "schemaVersion": hmux_runtime_contract::SERVICE_LAUNCH_SCHEMA_VERSION,
            "executable": "/bin/sh",
            "argv": ["serve"],
            "env": {},
        });
        writeln!(stream, "{payload}").unwrap();
        stream.flush().unwrap();
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(parsed["ok"], false, "expected refusal, got {parsed:?}");
    }

    let stderr_path = cwd.join("backend.stderr");
    fs::write(&stderr_path, "").unwrap();
    fs::set_permissions(&stderr_path, fs::Permissions::from_mode(0o600)).unwrap();

    let mut stream = UnixStream::connect(&socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let launch_request = serde_json::json!({
        "schemaVersion": hmux_runtime_contract::SERVICE_LAUNCH_SCHEMA_VERSION,
        "executable": backend_bin,
        "argv": ["serve", "--home", cwd],
        "cwd": cwd,
        "env": {
            "PATH": std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()),
            PRIORITY_TEST_CWD_ENV: cwd,
            PRIORITY_TEST_BIN_ENV: test_bin,
            HMUX_SERVICE_LAUNCH_SOCKET_ENV: socket,
        },
        "stderrPath": stderr_path,
    });
    writeln!(stream, "{launch_request}").unwrap();
    stream.flush().unwrap();
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(parsed["ok"], true, "Host service launch failed: {parsed:?}");
    let launched_pid = parsed["pid"].as_u64().expect("numeric backend pid");
    write_atomic(&cwd.join("launched.pid"), &format!("{launched_pid}\n"));

    // Stay alive until the test stops this managed session.
    for _ in 0..600 {
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "launched by backend_started_from_managed_session_and_its_standalone_terminal_run_at_normal_priority"]
fn backend_priority_fixture_server() {
    let Some(cwd) = std::env::var_os(PRIORITY_TEST_CWD_ENV) else {
        return;
    };
    let cwd = PathBuf::from(cwd);
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(cwd.join(PRIORITY_FIXTURE_CONFIG_FILE)).unwrap())
            .unwrap();
    let root = PathBuf::from(config["root"].as_str().unwrap());
    let runtime_bin = PathBuf::from(config["runtimeBin"].as_str().unwrap());

    assert_eq!(
        std::env::var_os(HMUX_SERVICE_LAUNCH_SOCKET_ENV),
        None,
        "launched backend must not inherit HMUX_SERVICE_LAUNCH_SOCKET"
    );
    write_atomic(
        &cwd.join("backend.pid"),
        &format!("{}\n", std::process::id()),
    );

    let standalone = StandaloneSessionCreator::new(&runtime_bin)
        .with_discovery_root(&root)
        .create(
            StandaloneCreateRequest::new(
                cwd.clone(),
                Some("backend-started-standalone".into()),
                vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    "sleep 120 & child=$!; printf '%s\\n%s\\n%s\\n' \"$$\" \"$child\" \"${HMUX_SERVICE_LAUNCH_SOCKET:-}\" > standalone-from-backend.info.tmp; mv standalone-from-backend.info.tmp standalone-from-backend.info; wait".into(),
                ],
                24,
                80,
            )
            .unwrap(),
        )
        .unwrap();

    let stop_file = cwd.join("backend.stop");
    let deadline = Instant::now() + Duration::from_secs(60);
    while !stop_file.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(25));
    }
    let _ = standalone
        .session()
        .terminate_standalone(&LocalSessionCatalog::new(&root), STATE_WAIT);
}

#[test]
fn backend_started_from_managed_session_and_its_standalone_terminal_run_at_normal_priority() {
    let state = tempfile::tempdir().unwrap();
    let root = state.path().join("discovery");
    let cwd = state.path().canonicalize().unwrap();
    let test_bin = std::env::current_exe().unwrap();
    let runtime_bin = PathBuf::from(env!("CARGO_BIN_EXE_hmux-runtime"));

    let baseline_nice = process_nice(0);
    #[cfg(target_os = "linux")]
    let baseline_ioprio = process_ioprio(0);
    #[cfg(target_os = "macos")]
    let (baseline_pri, _) = process_macos_pri_and_nice(std::process::id());

    let backend_bin = cwd.join("dure-control-plane");
    fs::write(
        &backend_bin,
        format!(
            "#!/bin/sh\nexec \"${PRIORITY_TEST_BIN_ENV}\" --exact backend_priority_fixture_server --ignored --test-threads=1 --nocapture\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&backend_bin, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        cwd.join(PRIORITY_FIXTURE_CONFIG_FILE),
        serde_json::json!({
            "cwd": cwd,
            "root": root,
            "testBin": test_bin,
            "runtimeBin": runtime_bin,
            "backendBin": backend_bin,
        })
        .to_string(),
    )
    .unwrap();

    struct CleanupGuard {
        root: PathBuf,
        cwd: PathBuf,
        backend_pid: Option<u32>,
    }
    impl Drop for CleanupGuard {
        fn drop(&mut self) {
            let _ = fs::write(self.cwd.join("backend.stop"), b"stop");
            stop_ready_managed_sessions(&self.root, &self.cwd);
            let catalog = LocalSessionCatalog::new(&self.root);
            if let Ok(sessions) = catalog.list() {
                for descriptor in sessions {
                    if descriptor.lifecycle == SessionLifecycle::Ready
                        && descriptor.session_class == hmux_client::SessionClass::Standalone
                        && let Ok(session) = catalog.resolve(&descriptor.session_id)
                    {
                        let _ = session.terminate_standalone(&catalog, STATE_WAIT);
                    }
                }
            }
            if let Some(pid) = self.backend_pid {
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline {
                    // SAFETY: `kill(pid, 0)` only probes process existence.
                    if unsafe { libc::kill(pid as libc::pid_t, 0) } != 0 {
                        return;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                // SAFETY: terminating our own test fixture process on cleanup timeout.
                unsafe {
                    libc::kill(pid as libc::pid_t, libc::SIGKILL);
                }
            }
        }
    }
    let mut guard = CleanupGuard {
        root: root.clone(),
        cwd: cwd.clone(),
        backend_pid: None,
    };

    let managed_request = ManagedCreateRequest::new(
        "priority-backend-managed-create",
        "priority-backend-managed-session",
        "priority-backend-workspace",
        "fixture",
        PermissionMode::Default,
        &cwd,
        vec![
            test_bin.to_string_lossy().into_owned(),
            "--exact".into(),
            "managed_session_starts_backend_fixture".into(),
            "--ignored".into(),
            "--test-threads=1".into(),
            "--nocapture".into(),
        ],
        24,
        80,
    )
    .unwrap();

    let managed_creator = ManagedSessionCreator::new(&runtime_bin).with_discovery_root(&root);
    let _managed = match managed_creator
        .create_or_reconcile_and_advance(managed_request)
        .unwrap()
    {
        ManagedCreateAdvanceResolution::Current(created) => created,
        other => panic!("unexpected managed priority launch resolution: {other:?}"),
    };

    wait_for_path(&cwd.join("managed.pid"));
    wait_for_path(&cwd.join("launched.pid"));
    wait_for_path(&cwd.join("backend.pid"));
    wait_for_path(&cwd.join("standalone-from-backend.info"));

    let managed_pid: u32 = fs::read_to_string(cwd.join("managed.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let launched_pid: u32 = fs::read_to_string(cwd.join("launched.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let backend_pid: u32 = fs::read_to_string(cwd.join("backend.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(
        launched_pid, backend_pid,
        "Host launcher must return the detached backend's PID"
    );
    guard.backend_pid = Some(backend_pid);

    let standalone_info = fs::read_to_string(cwd.join("standalone-from-backend.info")).unwrap();
    let mut lines = standalone_info.lines();
    let standalone_provider_pid: u32 = lines
        .next()
        .expect("standalone pid")
        .trim()
        .parse()
        .unwrap();
    let standalone_child_pid: u32 = lines
        .next()
        .expect("standalone child pid")
        .trim()
        .parse()
        .unwrap();
    let standalone_socket_env = lines.next().unwrap_or("");
    assert_eq!(
        standalone_socket_env, "",
        "standalone terminal started by the backend must not receive HMUX_SERVICE_LAUNCH_SOCKET"
    );

    // 1. Confirm the launching managed session itself is lowered.
    let expected_managed_nice = baseline_nice.max(10);
    assert_eq!(process_nice(managed_pid), expected_managed_nice);
    #[cfg(target_os = "linux")]
    assert_eq!(process_ioprio(managed_pid), (2 << 13) | 7);
    #[cfg(target_os = "macos")]
    assert_eq!(
        process_macos_pri_and_nice(managed_pid),
        (20, expected_managed_nice)
    );

    // 2. Confirm the backend started from inside that managed session AND the
    //    standalone terminal it launched both run at normal priority.
    for (label, pid) in [
        ("backend", backend_pid),
        ("standalone provider", standalone_provider_pid),
        ("standalone child", standalone_child_pid),
    ] {
        assert_eq!(
            process_nice(pid),
            baseline_nice,
            "{label} (pid {pid}) must run at normal nice {baseline_nice}"
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            process_ioprio(pid),
            baseline_ioprio,
            "{label} (pid {pid}) must keep normal I/O priority"
        );
        #[cfg(target_os = "macos")]
        {
            let (pri, nice) = process_macos_pri_and_nice(pid);
            assert_eq!(nice, baseline_nice, "{label} (pid {pid}) nice");
            assert_eq!(
                pri, baseline_pri,
                "{label} (pid {pid}) must keep default macOS priority {baseline_pri}"
            );
        }
    }

    // 3. Stopping the managed session and its Host must leave the detached
    //    backend alive.
    stop_ready_managed_sessions(&root, &cwd);
    thread::sleep(Duration::from_millis(150));
    // SAFETY: `kill(pid, 0)` only checks process liveness.
    assert_eq!(
        unsafe { libc::kill(backend_pid as libc::pid_t, 0) },
        0,
        "detached backend (pid {backend_pid}) must outlive the managed session that started it"
    );

    drop(guard);
}
