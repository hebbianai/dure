#![cfg(any(target_os = "linux", target_os = "macos"))]

#[path = "../../hmux-client/src/state_wait.rs"]
mod state_wait;

use hmux_client::{
    LocalSessionCatalog, ManagedCreateAdvanceResolution, ManagedCreateFailureDisposition,
    ManagedCreateRequest, ManagedSessionCreator, ManagedSessionStopper, ManagedStopRequest,
    PermissionMode, SessionDescriptor, SessionLifecycle, StandaloneCreateRequest,
    StandaloneSessionCreator,
};
use state_wait::STATE_WAIT;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
#[cfg(target_os = "macos")]
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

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
        .filter(|descriptor| descriptor.lifecycle == SessionLifecycle::Ready)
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

/// The priority macOS shows for a process the test starts itself, asleep as
/// the sessions' processes are when they are read. `ps` shows the scheduler's
/// current priority, which differs between a running and a sleeping process
/// and between machines: a sleeping process at default QoS shows 31 on a Mac,
/// while every process on GitHub's hosted Mac shows 20. So a session's process
/// is compared with this, never with the running test process.
#[cfg(target_os = "macos")]
fn sleeping_control_pri() -> i32 {
    let mut control = Command::new("/bin/sleep")
        .arg("120")
        .spawn()
        .expect("the control sleep must start");
    let pid = control.id();
    let deadline = Instant::now() + STATE_WAIT;
    loop {
        let state = Command::new("ps")
            .args(["-o", "state=", "-p", &pid.to_string()])
            .output()
            .expect("ps -o state= must run");
        if String::from_utf8_lossy(&state.stdout)
            .trim_start()
            .starts_with('S')
        {
            break;
        }
        assert!(Instant::now() < deadline, "the control sleep never slept");
        thread::sleep(Duration::from_millis(20));
    }
    let (pri, _) = process_macos_pri_and_nice(pid);
    let _ = control.kill();
    let _ = control.wait();
    pri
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

    #[cfg(target_os = "macos")]
    let baseline_pri = sleeping_control_pri();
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
