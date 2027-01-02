#![cfg(windows)]

#[path = "windows_native_runtime/managed_stop_transport.rs"]
mod managed_stop_transport;
#[path = "windows_native_runtime/session_files.rs"]
mod session_files;

use hmux_client::recovery_journal::managed_create_ledger::{
    ManagedCreateLedgerState, ManagedStartingGeneration, ManagedStartingProviderContainment,
};
use hmux_client::recovery_journal::{managed_create_ledger, request_fingerprint};
use hmux_client::{
    AGENT_PROMPT_WHILE_WORKING_CAPABILITY, CreatedManagedSession,
    PROCESS_OBSERVED_AGENT_PROMPT_CAPABILITY, ProviderConversationIdentity, SessionFence,
    TerminalSurfaceAccess, TerminalSurfaceAttachment,
};
use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentStateReport, AgentStateReportOutcome,
    ControllerReceiptState, EndpointKind, LocalProcessGenerationStatus, LocalSessionCatalog,
    LocalSessionObserver, ManagedAgentStateReporter, ManagedCreateFailureDisposition,
    ManagedSessionAttacher, ManagedSessionCreator, ManagedSessionStopper,
    ManagedStopQuiescenceFence, ObserverAttachOptions, ProcessDescriptor, ProgramStatusState,
    ProviderStateEnvironment, ReportWait, SessionLifecycle, SessionSelector,
    StandaloneSessionCreator, probe_local_process_generation,
};
use hmux_client::{FreshAgentPromptDelivery, TerminalAgentPromptError};
use hmux_host::local_discovery::{DiscoveryRoot, LocalEndpoint, LocalEndpointKind};
use hmux_runtime_contract::{
    MANAGED_CREATE_BROKER_SUBCOMMAND, MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION,
    ManagedAttachRequest, ManagedCreateGenerationFence, ManagedCreateOutcome,
    ManagedCreateReconcileRequest, ManagedCreateRequest, ManagedStopConversationFence,
    ManagedStopOutcome, ManagedStopRequest, PermissionMode, ProviderConversationIdentitySeed,
    StandaloneCreateRequest, write_json_frame,
};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, Write};
use std::mem::size_of;
use std::process::{Command, Stdio};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE, STILL_ACTIVE};
use windows_sys::Win32::System::Console::{
    CONSOLE_MODE, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
    ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle, STD_HANDLE, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE, SetConsoleMode,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetExitCodeProcess, GetPriorityClass,
    GetProcessTimes, NORMAL_PRIORITY_CLASS, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE, TerminateProcess,
};

const READY_MARKER: &[u8] = b"WINDOWS_PROVIDER_READY";
const INPUT_MARKER: &[u8] = b"WINDOWS_PROVIDER_ECHO:hello-from-controller";
const PROGRAM_STATUS_WRITTEN: &[u8] = b"PROGRAM_STATUS_WRITTEN";
const WINDOWS_FIXTURE_STATE_DIR_ENV: &str = "WINDOWS_NATIVE_TEST_STATE_DIR";
const ATOMIC_JOB_EXIT_MARKER_ENV: &str = "HMUX_RUNTIME_TEST_CONPTY_ATOMIC_JOB_EXIT_MARKER";
const AGENT_PROMPT_CAPTURE_FILE: &str = "received-prompt.txt";
const AGENT_PROMPT_POST_WAIT_MARKER_ENV: &str = "HMUX_RUNTIME_TEST_AGENT_PROMPT_POST_WAIT_MARKER";
const AGENT_PROMPT_POST_WAIT_RELEASE_ENV: &str = "HMUX_RUNTIME_TEST_AGENT_PROMPT_POST_WAIT_RELEASE";
const WINDOWS_PRIORITY_CONFIG_FILE: &str = "priority-fixture-config.json";

#[test]
#[ignore = "launched as a direct Codex-shaped ConPTY provider fixture"]
fn process_observed_agent_prompt_fixture_provider() {
    let state = std::env::var_os(WINDOWS_FIXTURE_STATE_DIR_ENV)
        .expect("the direct provider fixture requires its state directory");
    let capture = std::path::Path::new(&state).join(AGENT_PROMPT_CAPTURE_FILE);
    let mut input = std::io::BufReader::new(std::io::stdin().lock());
    loop {
        let mut line = String::new();
        if input.read_line(&mut line).unwrap() == 0 {
            return;
        }
        let mut output = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&capture)
            .unwrap();
        output.write_all(line.as_bytes()).unwrap();
        output.flush().unwrap();
    }
}

/// Draws Codex 0.180.0's model migration menu without reporting OSC 7501
/// `blocked`, keeps the existing model on `2` (then opens a prompt), and
/// records an accidental Enter on option 1 (#5173).
#[test]
#[ignore = "launched as a ConPTY provider that shows Codex's model migration menu"]
fn codex_model_migration_fixture_provider() {
    use std::io::Read;

    set_console_mode(STD_OUTPUT_HANDLE, |mode| {
        mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING
    });
    set_console_mode(STD_INPUT_HANDLE, |mode| {
        mode & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT)
    });
    let state = std::env::var_os(WINDOWS_FIXTURE_STATE_DIR_ENV).unwrap();
    let capture = std::path::Path::new(&state).join(AGENT_PROMPT_CAPTURE_FILE);
    let record = |entry: &str| {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&capture)
            .unwrap()
            .write_all(format!("{entry}\n").as_bytes())
            .unwrap();
    };
    {
        let mut output = std::io::stdout().lock();
        output
            .write_all(
                "\x1b[2J\x1b[H\r\n  Meet GPT-6 Sol\r\n\r\n  Our latest Sol is more intelligent.\r\n\r\n› 1. Try new model\r\n  2. Use existing model\r\n\r\n  enter/esc confirm · ctrl+c quit"
                    .as_bytes(),
            )
            .unwrap();
        output.flush().unwrap();
    }
    let mut answered = false;
    let mut line = String::new();
    for byte in std::io::stdin().lock().bytes() {
        let byte = byte.unwrap();
        if !answered {
            if byte == b'2' {
                answered = true;
                record("KEPT_EXISTING_MODEL");
                // Intentionally omit OSC 7501 `idle` to prove screen-only
                // dismissal works even when Windows ConPTY drops OSC 7501.
                let mut output = std::io::stdout().lock();
                output
                    .write_all("\x1b[2J\x1b[H\r\n› Ask Codex to do anything\r\n".as_bytes())
                    .unwrap();
                output.flush().unwrap();
            } else if byte == b'\r' || byte == b'\n' {
                record("SWITCHED_MODEL_WITHOUT_CONSENT");
            }
            continue;
        }
        match byte {
            b'\r' | b'\n' => {
                if !line.is_empty() {
                    record(&line);
                    line.clear();
                }
            }
            byte => line.push(char::from(byte)),
        }
    }
}

/// Reports a dialog of its own open (OSC 7501 `blocked`), as Claude Code does
/// at its folder-trust question, then writes plain text after it.
#[test]
#[ignore = "launched as a ConPTY provider that reports its program status"]
fn program_status_fixture_provider() {
    // Without it the console prints the sequence instead of reading it.
    set_console_mode(STD_OUTPUT_HANDLE, |mode| {
        mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING
    });
    let mut output = std::io::stdout().lock();
    output
        .write_all(b"\x1b]7501;state=blocked:kind=question:app=fixture\x07")
        .unwrap();
    output.write_all(PROGRAM_STATUS_WRITTEN).unwrap();
    output.write_all(b"\r\n").unwrap();
    output.flush().unwrap();
    // Runs until the session stops it.
    let mut line = String::new();
    while std::io::stdin().read_line(&mut line).unwrap() != 0 {}
}

/// Draws a prompt between two rules, as Claude Code does, and drops the first
/// Enter it reads, as Claude Code drops one that arrives while it reads the
/// pictures a message names (#4487). It writes each message it takes to the
/// capture file. As Claude Code behind a ConPTY, it reports no program status,
/// and it hides the cursor unless its environment asks for the terminal's own;
/// ConPTY then keeps the cursor's position to itself (#4750).
#[test]
#[ignore = "launched as a ConPTY provider that drops a message's Enter"]
fn dropped_enter_fixture_provider() {
    use std::io::Read;

    set_console_mode(STD_OUTPUT_HANDLE, |mode| {
        mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING
    });
    // Each key as it comes, neither echoed nor held until Enter.
    set_console_mode(STD_INPUT_HANDLE, |mode| {
        mode & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT)
    });
    let state = std::env::var_os(WINDOWS_FIXTURE_STATE_DIR_ENV).unwrap();
    let capture = std::path::Path::new(&state).join(AGENT_PROMPT_CAPTURE_FILE);
    let shows_cursor = std::env::var_os("CLAUDE_CODE_NATIVE_CURSOR").is_some();
    let draw = |line: &str| {
        let rule = "─".repeat(80);
        let cursor = if shows_cursor { "\x1b[?25h" } else { "" };
        let mut output = std::io::stdout().lock();
        write!(
            output,
            "\x1b[?25l\x1b[H\x1b[2J\x1b[20;1H{rule}\x1b[21;1H❯ {line}\x1b[22;1H{rule}\x1b[21;{}H{cursor}",
            3 + line.len()
        )
        .unwrap();
        output.flush().unwrap();
    };
    draw("");
    let mut line = String::new();
    let mut dropped = false;
    for byte in std::io::stdin().lock().bytes() {
        match byte.unwrap() {
            b'\r' if dropped => {
                fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&capture)
                    .unwrap()
                    .write_all(format!("{line}\n").as_bytes())
                    .unwrap();
                line.clear();
            }
            b'\r' => dropped = true,
            byte => line.push(char::from(byte)),
        }
        draw(&line);
    }
}

fn set_console_mode(handle: STD_HANDLE, change: impl FnOnce(CONSOLE_MODE) -> CONSOLE_MODE) {
    let console = unsafe { GetStdHandle(handle) };
    let mut mode = 0;
    assert_ne!(unsafe { GetConsoleMode(console, &mut mode) }, 0);
    assert_ne!(unsafe { SetConsoleMode(console, change(mode)) }, 0);
}

#[test]
#[ignore = "launched as the deterministic provider by the pre-checkpoint recovery test"]
fn managed_windows_precheckpoint_fixture_provider() {
    if let Some(state) = std::env::var_os(WINDOWS_FIXTURE_STATE_DIR_ENV) {
        fs::write(std::path::Path::new(&state).join("provider-spawns"), b"x").unwrap();
        std::thread::sleep(Duration::from_secs(5));
    }
}

fn precheckpoint_fixture_provider_command() -> Vec<String> {
    vec![
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        "--ignored".into(),
        "--exact".into(),
        "managed_windows_precheckpoint_fixture_provider".into(),
        "--nocapture".into(),
    ]
}

#[test]
fn suspended_provider_enters_its_kill_on_close_job_at_process_creation() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let provider_spawns = state.path().join("provider-spawns");
    let process_marker = state.path().join("created-provider.json");
    let cwd = state.path().canonicalize().unwrap();
    let request = ManagedCreateRequest::new(
        "windows-atomic-job-create",
        "windows-atomic-job-session",
        "windows-atomic-job-workspace",
        "fixture",
        PermissionMode::Default,
        &cwd,
        precheckpoint_fixture_provider_command(),
        24,
        80,
    )
    .unwrap()
    .with_provider_state_environment(
        ProviderStateEnvironment::new(BTreeMap::from([(
            WINDOWS_FIXTURE_STATE_DIR_ENV.into(),
            state.path().to_string_lossy().into_owned(),
        )]))
        .unwrap(),
    )
    .unwrap();
    let mut broker = Command::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .arg("--no-autostart")
        .arg(MANAGED_CREATE_BROKER_SUBCOMMAND)
        .current_dir(&cwd)
        .env(hmux_client::DISCOVERY_ROOT_ENV, &discovery_root)
        .env(ATOMIC_JOB_EXIT_MARKER_ENV, &process_marker)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    write_json_frame(broker.stdin.as_mut().unwrap(), &request).unwrap();
    drop(broker.stdin.take());

    let deadline = Instant::now() + Duration::from_secs(5);
    let provider = loop {
        if let Ok(encoded) = fs::read(&process_marker) {
            if let Ok(provider) = serde_json::from_slice::<ProcessDescriptor>(&encoded) {
                break provider;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the Host did not reach the post-CreateProcess crash cut"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let provider_exited = loop {
        match probe_local_process_generation(&provider).unwrap() {
            LocalProcessGenerationStatus::Absent => break true,
            LocalProcessGenerationStatus::Live if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            LocalProcessGenerationStatus::Live => break false,
        }
    };
    if !provider_exited {
        terminate_exact_process(&provider);
    }
    if broker.try_wait().unwrap().is_none() {
        broker.kill().unwrap();
    }
    broker.wait().unwrap();
    assert!(
        provider_exited,
        "a Host exit immediately after CreateProcess orphaned its suspended provider"
    );
    assert!(
        !provider_spawns.exists(),
        "the provider must remain suspended until its durable checkpoint"
    );
}

#[test]
fn same_create_retry_waits_for_checkpointed_windows_provider_retirement() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    DiscoveryRoot::create(&discovery_root).unwrap();
    let provider_spawns = state.path().join("provider-spawns");
    let request = ManagedCreateRequest::new(
        "windows-checkpointed-retry-create",
        "windows-checkpointed-retry-session",
        "windows-checkpointed-retry-workspace",
        "fixture",
        PermissionMode::Default,
        state.path().canonicalize().unwrap(),
        precheckpoint_fixture_provider_command(),
        24,
        80,
    )
    .unwrap()
    .with_provider_state_environment(
        ProviderStateEnvironment::new(BTreeMap::from([(
            WINDOWS_FIXTURE_STATE_DIR_ENV.into(),
            state.path().to_string_lossy().into_owned(),
        )]))
        .unwrap(),
    )
    .unwrap();
    let canonical = request.canonical_create_identity_json().unwrap();
    let digest = request_fingerprint(&[&canonical]);
    let ManagedCreateLedgerState::Prepared(mut reservation) = managed_create_ledger::reserve(
        &discovery_root,
        request.workspace_id(),
        request.session_id(),
        request.idempotency_key(),
        &digest,
    )
    .unwrap() else {
        panic!("the isolated create identity must reserve once")
    };
    reservation.checkpoint_pre_spawn_absence().unwrap();

    let process_id = std::process::id();
    let provider_start = process_creation_filetime(process_id).unwrap();
    let provider_process = ProcessDescriptor {
        process_id,
        start_marker: format!("windows-proc-start-v1:{provider_start}"),
    };
    let host_process = ProcessDescriptor {
        process_id,
        start_marker: format!("windows-proc-start-v1:{}", provider_start + 1),
    };
    reservation
        .mark_spawn_reserved(host_process.clone())
        .unwrap();
    reservation.release_with_barrier_proof().unwrap();
    let generation = ManagedStartingGeneration::new(
        request.idempotency_key(),
        host_process,
        provider_process,
        ManagedCreateGenerationFence::new(
            "windows-test-principal",
            "windows-test-runner",
            1,
            "windows-test-host",
            "windows-test-terminal",
        )
        .unwrap(),
        LocalEndpoint {
            kind: LocalEndpointKind::WindowsNamedPipe,
            address: r"\\.\pipe\hmux-checkpointed-retry".into(),
        },
        "windows-test-capability",
        None,
    )
    .unwrap()
    .with_provider_containment(ManagedStartingProviderContainment::WindowsKillOnJobCloseV1)
    .unwrap();
    managed_create_ledger::checkpoint_starting_generation_exact(
        &discovery_root,
        request.workspace_id(),
        request.session_id(),
        request.idempotency_key(),
        generation,
    )
    .unwrap();
    drop(reservation);

    let error = ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(&discovery_root)
        .create_with_disposition(request)
        .expect_err("a live checkpointed provider must keep exact retry pending");
    assert_eq!(
        error.disposition(),
        ManagedCreateFailureDisposition::Retryable
    );
    assert!(
        !provider_spawns.exists(),
        "same-create retry must not spawn before exact Job containment retirement"
    );
}

#[test]
fn standalone_windows_native_runtime_round_trips_resizes_replays_and_retires_job() {
    eprintln!("windows-native-stage standalone:fixture");
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let runtime = env!("CARGO_BIN_EXE_hmux-runtime");
    let request = StandaloneCreateRequest::new(
        state.path().canonicalize().unwrap(),
        Some("windows-native-smoke".into()),
        Vec::new(),
        24,
        80,
    )
    .unwrap();
    eprintln!("windows-native-stage standalone:create");
    let mut created = StandaloneSessionCreator::new(runtime)
        .with_discovery_root(&discovery_root)
        .create(request)
        .expect("Windows native Hmux creation must publish a ready named-pipe Host");
    eprintln!("windows-native-stage standalone:created");
    let session = created.session().clone();
    let descriptor = session.descriptor().clone();
    assert_eq!(descriptor.endpoint.kind, EndpointKind::WindowsNamedPipe);
    assert_eq!(
        probe_local_process_generation(&descriptor.host_process).unwrap(),
        LocalProcessGenerationStatus::Live
    );
    assert_eq!(
        probe_local_process_generation(&descriptor.provider_process).unwrap(),
        LocalProcessGenerationStatus::Live
    );

    let mut controller = created.connect_controller().unwrap_or_else(|error| {
        panic!(
            "connect to created standalone Host: {error}; discovery observation: {:?}",
            LocalSessionCatalog::new(&discovery_root).find(&SessionSelector::new(
                descriptor.session_id.clone(),
                Some(descriptor.workspace_id.clone()),
            ))
        )
    });
    eprintln!("windows-native-stage standalone:first-input");
    send_shell_command(&mut controller, b"echo WINDOWS_PROVIDER_READY\r\n");
    wait_for_snapshot(&session, READY_MARKER, (24, 80));
    eprintln!("windows-native-stage standalone:first-snapshot-ready");
    let input = controller
        .send_input_confirmed(
            b"echo WINDOWS_PROVIDER_ECHO:hello-from-controller\r\n".to_vec(),
            Duration::from_secs(3),
        )
        .unwrap();
    assert_eq!(input.state, ControllerReceiptState::WrittenToPty);

    let resize_id = controller.mutation_handle().resize(31, 101).unwrap();
    controller
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    loop {
        match controller.read_event().unwrap() {
            Some(hmux_client::ControllerEvent::ResizeReceipt(receipt))
                if receipt.request_id == resize_id =>
            {
                assert_eq!(receipt.state, ControllerReceiptState::AppliedToTerminal);
                assert_eq!((receipt.rows, receipt.columns), (Some(31), Some(101)));
                break;
            }
            Some(_) => {}
            None => panic!("Windows controller detached before its resize receipt"),
        }
    }
    send_shell_command(&mut controller, b"ping.exe -t 127.0.0.1 >nul\r\n");
    let descendant = wait_for_child_process(descriptor.provider_process.process_id, "ping.exe");
    controller.detach().unwrap();

    // A fresh attach must reconstruct both prior output and the latest PTY
    // dimensions from Host-owned replay state.
    wait_for_snapshot(&session, INPUT_MARKER, (31, 101));

    let catalog = LocalSessionCatalog::new(&discovery_root);
    let selector = SessionSelector::new(
        descriptor.session_id.clone(),
        Some(descriptor.workspace_id.clone()),
    );
    session
        .terminate_standalone(&catalog, Duration::from_secs(5))
        .expect("Host-owned termination must close the complete provider Job");
    assert_eq!(
        catalog
            .find(&selector)
            .expect("termination must publish its authoritative Exited generation")
            .lifecycle,
        SessionLifecycle::Exited,
    );
    wait_for_process_generation_exit(descendant);
    let retirement_deadline = Instant::now() + Duration::from_secs(5);
    while catalog.find(&selector).is_ok() {
        assert!(
            Instant::now() < retirement_deadline,
            "terminated standalone generation remained in discovery after its exit grace"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn managed_windows_native_runtime_is_idempotent_attachable_and_stoppable() {
    eprintln!("windows-native-stage managed:fixture");
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let runtime = env!("CARGO_BIN_EXE_hmux-runtime");
    let request = ManagedCreateRequest::new(
        "windows-managed-create-1",
        "windows-managed-session-1",
        "windows-managed-workspace-1",
        "local-shell",
        PermissionMode::Default,
        state.path().canonicalize().unwrap(),
        windows_shell_command(),
        25,
        90,
    )
    .unwrap()
    .with_required_managed_stop_request_version(MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION)
    .unwrap()
    .with_conversation_identity(
        ProviderConversationIdentitySeed::new("local-shell", "windows-conversation-1").unwrap(),
    )
    .unwrap();
    let creator = ManagedSessionCreator::new(runtime).with_discovery_root(&discovery_root);
    eprintln!("windows-native-stage managed:create");
    let created = creator.create(request.clone()).unwrap();
    eprintln!("windows-native-stage managed:created");
    assert_eq!(created.receipt().outcome(), ManagedCreateOutcome::Created);
    let generation = created.receipt().generation_fence().unwrap().clone();
    let descriptor = created.session().descriptor().clone();
    assert_eq!(descriptor.endpoint.kind, EndpointKind::WindowsNamedPipe);
    assert!(
        descriptor
            .capabilities
            .iter()
            .any(|capability| { capability == "managed_provider_conversation_fenced_stop_v1" })
    );
    assert!(
        descriptor
            .capabilities
            .iter()
            .any(|capability| capability == "managed_provider_quiescent_stop_v1")
    );
    assert!(
        descriptor
            .capabilities
            .iter()
            .any(|capability| capability == "agent_state_report_v1")
    );
    eprintln!("windows-native-stage managed:first-input");
    let mut initial_controller = ManagedSessionAttacher::new(runtime, state.path())
        .with_discovery_root(&discovery_root)
        .attach(
            ManagedAttachRequest::new(
                descriptor.session_id.clone(),
                descriptor.workspace_id.clone(),
            )
            .unwrap(),
        )
        .unwrap_or_else(|error| {
            panic!(
                "attach to created managed Host: {error}; discovery observation: {:?}",
                LocalSessionCatalog::new(&discovery_root).find(&SessionSelector::new(
                    descriptor.session_id.clone(),
                    Some(descriptor.workspace_id.clone()),
                ))
            )
        });
    send_shell_command(&mut initial_controller, b"echo WINDOWS_PROVIDER_READY\r\n");
    initial_controller.detach().unwrap();
    wait_for_snapshot(created.session(), READY_MARKER, (25, 90));
    eprintln!("windows-native-stage managed:first-snapshot-ready");

    let reused = creator.create(request).unwrap();
    assert_eq!(reused.receipt().outcome(), ManagedCreateOutcome::Reused);
    assert_eq!(
        reused.receipt().generation_fence(),
        Some(&generation),
        "an idempotent managed create must retain the exact Host generation"
    );

    let mut controller = ManagedSessionAttacher::new(runtime, state.path())
        .with_discovery_root(&discovery_root)
        .attach(
            ManagedAttachRequest::new(
                descriptor.session_id.clone(),
                descriptor.workspace_id.clone(),
            )
            .unwrap(),
        )
        .unwrap();
    let input = controller
        .send_input_confirmed(
            b"echo WINDOWS_PROVIDER_ECHO:hello-from-controller\r\n".to_vec(),
            Duration::from_secs(3),
        )
        .unwrap();
    assert_eq!(input.state, ControllerReceiptState::WrittenToPty);
    controller.detach().unwrap();
    wait_for_snapshot(reused.session(), INPUT_MARKER, (25, 90));

    let reporter = ManagedAgentStateReporter::new(runtime, state.path(), ReportWait::Patient)
        .with_discovery_root(&discovery_root);
    let report_waiting = || AgentStateReport {
        progress: None,
        identity_only: false,
        activity: AgentRuntimeActivity::Waiting,
        attention: AgentRuntimeAttention::None,
        turn_completed: false,
        turn_completion_id: None,
        causality: None,
        working_ttl_ms: None,
        conversation_identity: None,
        expected_observation: None,
        background_work: false,
        scheduled_only: false,
        startup_gate: None,
        approval_request: None,
        question_request: None,
        turn_failure: None,
        resolved_startup_gate: None,
        compaction: None,
    };
    assert!(matches!(
        reporter
            .report_agent_state(
                ManagedAttachRequest::new(
                    descriptor.session_id.clone(),
                    descriptor.workspace_id.clone(),
                )
                .unwrap(),
                report_waiting(),
            )
            .unwrap(),
        AgentStateReportOutcome::Applied | AgentStateReportOutcome::NoOp
    ));
    let stale_quiescence = observe_quiescence(&discovery_root, &descriptor);

    let mut changed_controller = ManagedSessionAttacher::new(runtime, state.path())
        .with_discovery_root(&discovery_root)
        .attach(
            ManagedAttachRequest::new(
                descriptor.session_id.clone(),
                descriptor.workspace_id.clone(),
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(
        changed_controller
            .send_input_confirmed(
                b"echo WINDOWS_STOP_FENCE_CHANGED\r\n".to_vec(),
                Duration::from_secs(3),
            )
            .unwrap()
            .state,
        ControllerReceiptState::WrittenToPty,
    );
    changed_controller.detach().unwrap();

    let stop = ManagedStopRequest::new(
        "windows-managed-stop-1",
        descriptor.session_id.clone(),
        descriptor.workspace_id.clone(),
    )
    .unwrap()
    .with_expected_fence(
        generation.runner_principal(),
        generation.runner_instance(),
        generation.channel_epoch(),
        generation.host_instance_id(),
        generation.terminal_epoch(),
    )
    .unwrap()
    .with_expected_conversation(
        ManagedStopConversationFence::new("local-shell", Some("windows-conversation-1".into()))
            .unwrap(),
    )
    .unwrap();
    let stopper =
        ManagedSessionStopper::new(runtime, state.path()).with_discovery_root(&discovery_root);
    let stale = ManagedStopRequest::new(
        "windows-managed-stop-stale-quiescence",
        descriptor.session_id.clone(),
        descriptor.workspace_id.clone(),
    )
    .unwrap()
    .with_expected_fence(
        generation.runner_principal(),
        generation.runner_instance(),
        generation.channel_epoch(),
        generation.host_instance_id(),
        generation.terminal_epoch(),
    )
    .unwrap()
    .with_expected_conversation(
        ManagedStopConversationFence::new("local-shell", Some("windows-conversation-1".into()))
            .unwrap(),
    )
    .unwrap()
    .with_expected_quiescence(stale_quiescence)
    .unwrap();
    let refused = stopper.stop(stale).unwrap_err();
    assert_eq!(refused.code(), "hmux_managed_stop_refused");
    assert_eq!(
        LocalSessionCatalog::new(&discovery_root)
            .find(&SessionSelector::new(
                descriptor.session_id.clone(),
                Some(descriptor.workspace_id.clone()),
            ))
            .unwrap()
            .lifecycle,
        SessionLifecycle::Ready,
        "input that wins the Host lock must invalidate the quiescence fence without stopping",
    );

    let changed = ManagedStopRequest::new(
        "windows-managed-stop-changed",
        descriptor.session_id.clone(),
        descriptor.workspace_id.clone(),
    )
    .unwrap()
    .with_expected_fence(
        generation.runner_principal(),
        generation.runner_instance(),
        generation.channel_epoch(),
        generation.host_instance_id(),
        generation.terminal_epoch(),
    )
    .unwrap()
    .with_expected_conversation(
        ManagedStopConversationFence::new("local-shell", Some("windows-conversation-other".into()))
            .unwrap(),
    )
    .unwrap();
    let refused = stopper.stop(changed).unwrap_err();
    assert_eq!(refused.code(), "hmux_managed_stop_refused");
    assert_eq!(
        LocalSessionCatalog::new(&discovery_root)
            .find(&SessionSelector::new(
                descriptor.session_id.clone(),
                Some(descriptor.workspace_id.clone()),
            ))
            .unwrap()
            .lifecycle,
        SessionLifecycle::Ready,
        "an exact conversation race is a definitive pre-effect refusal on Windows"
    );
    assert_eq!(
        reporter
            .report_agent_state(
                ManagedAttachRequest::new(
                    descriptor.session_id.clone(),
                    descriptor.workspace_id.clone(),
                )
                .unwrap(),
                report_waiting(),
            )
            .unwrap(),
        AgentStateReportOutcome::Applied,
    );
    let fresh_quiescence = observe_quiescence(&discovery_root, &descriptor);
    let stop = stop.with_expected_quiescence(fresh_quiescence).unwrap();
    let mut losing_controller = ManagedSessionAttacher::new(runtime, state.path())
        .with_discovery_root(&discovery_root)
        .attach(
            ManagedAttachRequest::new(
                descriptor.session_id.clone(),
                descriptor.workspace_id.clone(),
            )
            .unwrap(),
        )
        .unwrap();
    let stopped = stopper.stop(stop.clone()).unwrap();
    assert_eq!(stopped.outcome(), ManagedStopOutcome::Stopped);
    assert!(
        losing_controller
            .send_input_confirmed(
                b"echo MUST_NOT_REACH_PTY\r\n".to_vec(),
                Duration::from_secs(3)
            )
            .is_err(),
        "stop that wins the Host lock must prevent a later controller write",
    );
    let replayed = stopper.stop(stop).unwrap();
    assert_eq!(
        replayed, stopped,
        "managed stop must replay its durable receipt"
    );
    assert_eq!(
        LocalSessionCatalog::new(&discovery_root)
            .find(&SessionSelector::new(
                descriptor.session_id,
                Some(descriptor.workspace_id),
            ))
            .unwrap()
            .lifecycle,
        SessionLifecycle::Exited,
    );
}

struct WindowsAgentPromptFixture {
    _state: tempfile::TempDir,
    created: CreatedManagedSession,
    cwd: std::path::PathBuf,
    discovery_root: std::path::PathBuf,
    expected_fence: SessionFence,
    received_prompt: std::path::PathBuf,
    runtime: &'static str,
    provider_id: &'static str,
}

fn windows_agent_prompt_capture_command(line: &str) -> String {
    let capture = format!("%{WINDOWS_FIXTURE_STATE_DIR_ENV}%\\{AGENT_PROMPT_CAPTURE_FILE}");
    format!("echo {line}>>\"{capture}\"")
}

impl WindowsAgentPromptFixture {
    fn new(label: &str) -> Self {
        Self::with_command(
            label,
            "codex",
            tempfile::tempdir().unwrap(),
            windows_shell_command(),
        )
    }

    fn process_observed(label: &str) -> Self {
        Self::running(
            label,
            "codex",
            "process_observed_agent_prompt_fixture_provider",
        )
    }

    /// Runs `provider_test`, one of this program's own ignored tests, directly
    /// as the session's agent, the program of `provider_id`.
    fn running(label: &str, provider_id: &'static str, provider_test: &str) -> Self {
        let state = tempfile::tempdir().unwrap();
        // Windows takes a program's name in any case.
        let provider = state
            .path()
            .join(format!("{}.EXE", provider_id.to_uppercase()));
        fs::copy(std::env::current_exe().unwrap(), &provider).unwrap();
        Self::with_command(
            label,
            provider_id,
            state,
            vec![
                provider.to_string_lossy().into_owned(),
                "--ignored".into(),
                "--exact".into(),
                provider_test.into(),
                "--nocapture".into(),
            ],
        )
    }

    fn with_command(
        label: &str,
        provider_id: &'static str,
        state: tempfile::TempDir,
        command: Vec<String>,
    ) -> Self {
        let discovery_root = state.path().join("discovery");
        let received_prompt = state.path().join(AGENT_PROMPT_CAPTURE_FILE);
        let runtime = env!("CARGO_BIN_EXE_hmux-runtime");
        let cwd = state.path().canonicalize().unwrap();
        let session_id = format!("windows-{label}");
        let workspace_id = format!("windows-workspace-{label}");
        let create_id = format!("windows-{label}-create");
        let provider_state_environment = ProviderStateEnvironment::new(BTreeMap::from([(
            WINDOWS_FIXTURE_STATE_DIR_ENV.into(),
            state.path().to_string_lossy().into_owned(),
        )]))
        .unwrap();
        let created = ManagedSessionCreator::new(runtime)
            .with_discovery_root(&discovery_root)
            .create(
                ManagedCreateRequest::new(
                    create_id,
                    session_id,
                    workspace_id,
                    provider_id,
                    PermissionMode::Default,
                    &cwd,
                    command,
                    24,
                    80,
                )
                .unwrap()
                .with_provider_state_environment(provider_state_environment)
                .unwrap(),
            )
            .unwrap();
        let descriptor = created.session().descriptor();
        let expected_fence = SessionFence {
            workspace_id: descriptor.workspace_id.clone(),
            session_id: descriptor.session_id.clone(),
            runner_principal: descriptor.runner_principal.clone(),
            runner_instance: descriptor.runner_instance.clone(),
            channel_epoch: descriptor.channel_epoch.parse().unwrap(),
            host_instance_id: descriptor.host_instance_id.clone(),
            terminal_epoch: descriptor.terminal_epoch.clone(),
        };
        Self {
            _state: state,
            created,
            cwd,
            discovery_root,
            expected_fence,
            received_prompt,
            runtime,
            provider_id,
        }
    }

    fn surface(&self) -> TerminalSurfaceAttachment {
        TerminalSurfaceAttachment::connect_local_agent_prompt(
            &LocalSessionCatalog::new(&self.discovery_root),
            &self.expected_fence,
        )
        .unwrap()
    }

    fn report_waiting(&self, conversation_id: &str) {
        self.report(conversation_id, AgentRuntimeActivity::Waiting);
    }

    fn report(&self, conversation_id: &str, activity: AgentRuntimeActivity) {
        let descriptor = self.created.session().descriptor();
        let reported = ManagedAgentStateReporter::new(self.runtime, &self.cwd, ReportWait::Patient)
            .with_discovery_root(&self.discovery_root)
            .report_agent_state(
                ManagedAttachRequest::new(&descriptor.session_id, &descriptor.workspace_id)
                    .unwrap(),
                AgentStateReport {
                    progress: None,
                    identity_only: false,
                    activity,
                    attention: AgentRuntimeAttention::None,
                    turn_completed: false,
                    turn_completion_id: None,
                    causality: None,
                    working_ttl_ms: (activity == AgentRuntimeActivity::Working)
                        .then_some(hmux_client::AGENT_STATE_REPORT_MAX_WORKING_TTL_MS),
                    conversation_identity: Some(ProviderConversationIdentity {
                        provider_id: self.provider_id.into(),
                        conversation_id: conversation_id.into(),
                        previous_conversation_id: None,
                        expected_fence: Some(self.expected_fence.clone()),
                    }),
                    expected_observation: None,
                    background_work: false,
                    scheduled_only: false,
                    startup_gate: None,
                    approval_request: None,
                    question_request: None,
                    turn_failure: None,
                    resolved_startup_gate: None,
                    compaction: None,
                },
            )
            .unwrap();
        assert_eq!(reported, AgentStateReportOutcome::Applied);
    }

    fn wait_for_captured_prompt_lines(&self, expected_line_count: usize) -> String {
        // ConPTY can echo submitted command text before cmd.exe executes it, so
        // the capture file is the completion authority rather than screen text.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let received = match fs::read_to_string(&self.received_prompt) {
                Ok(received) => received,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(error) => panic!("failed to read captured Windows prompts: {error}"),
            };
            if received.ends_with('\n') && received.lines().count() >= expected_line_count {
                return received;
            }
            assert!(
                Instant::now() < deadline,
                "Windows provider captured fewer than {expected_line_count} prompt lines: {received:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn stop(&self, label: &str) {
        let descriptor = self.created.session().descriptor();
        let stop = ManagedStopRequest::new(
            format!("windows-{label}-stop"),
            &descriptor.session_id,
            &descriptor.workspace_id,
        )
        .and_then(|request| {
            request.with_expected_fence(
                &descriptor.runner_principal,
                &descriptor.runner_instance,
                descriptor.channel_epoch.parse().unwrap(),
                &descriptor.host_instance_id,
                &descriptor.terminal_epoch,
            )
        })
        .unwrap();
        let stopped = ManagedSessionStopper::new(self.runtime, &self.cwd)
            .with_discovery_root(&self.discovery_root)
            .stop(stop)
            .unwrap();
        assert_eq!(stopped.outcome(), ManagedStopOutcome::Stopped);
    }
}

/// The nested process blocks on an empty pipe. A line in the provider's
/// console releases it so the same turn can print a result.
#[test]
#[ignore = "launched as a ConPTY provider waiting for a command"]
fn quiet_pipe_fixture_provider() {
    let mut reader = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "process_observed_agent_prompt_fixture_provider",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    println!("PIPE_READY");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    reader
        .stdin
        .take()
        .unwrap()
        .write_all(line.as_bytes())
        .unwrap();
    assert!(reader.wait().unwrap().success());
    println!("PIPE_FINISHED");
    std::io::stdin().read_line(&mut line).unwrap();
}

#[test]
fn a_windows_host_measures_a_quiet_command_and_its_return() {
    let fixture =
        WindowsAgentPromptFixture::running("quiet-pipe", "codex", "quiet_pipe_fixture_provider");
    let session = fixture.created.session();
    wait_for_snapshot(session, b"PIPE_READY", (24, 80));
    fixture.report("windows-quiet-pipe", AgentRuntimeActivity::Working);
    let until = Instant::now() + Duration::from_secs(15);
    let blocked = loop {
        let snapshot = session.read_screen(None).unwrap();
        if snapshot
            .process_load
            .is_some_and(|load| load.process_count == 2 && load.cpu_percent < 3)
        {
            break Some(snapshot);
        }
        if Instant::now() >= until {
            break None;
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    person_types(&fixture, "release\r");
    wait_for_snapshot(session, b"PIPE_FINISHED", (24, 80));
    let received = fixture.wait_for_captured_prompt_lines(1);
    let resumed = published_state(&fixture).unwrap();
    fixture.stop("quiet-pipe");
    let blocked = blocked.expect("the Host never measured the blocked command");
    assert_eq!(
        blocked.agent_runtime_state.unwrap().quiet_since_unix_ms,
        None
    );
    assert_eq!(received.trim(), "release");
    assert_eq!(resumed.quiet_since_unix_ms, None);
    assert_eq!(resumed.turn_completed_count, "0");
}

#[test]
fn shell_wrapped_provider_uses_the_rolling_fresh_prompt_wire_shape_on_windows() {
    let fixture = WindowsAgentPromptFixture::new("shell-wrapped-fresh");
    assert!(
        !fixture
            .created
            .session()
            .descriptor()
            .capabilities
            .iter()
            .any(|capability| capability == PROCESS_OBSERVED_AGENT_PROMPT_CAPABILITY),
        "a shell wrapper must not advertise direct process identity"
    );
    fixture.report_waiting("shell-wrapped-conversation");

    let mut surface = fixture.surface();
    surface
        .send_process_observed_fresh_agent_prompt_confirmed(
            windows_agent_prompt_capture_command("SHELL_WRAPPED_FRESH"),
            Duration::from_secs(3),
        )
        .expect("the client must use the Host's older provider-event fresh target");
    surface.detach().unwrap();

    let deadline = Instant::now() + Duration::from_secs(3);
    while !fixture.received_prompt.exists() {
        assert!(
            Instant::now() < deadline,
            "shell-wrapped provider did not receive the compatible fresh prompt"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        fs::read_to_string(&fixture.received_prompt)
            .unwrap()
            .contains("SHELL_WRAPPED_FRESH")
    );
    fixture.stop("shell-wrapped-fresh");
}

#[test]
fn process_observed_fresh_agent_prompt_writes_once_on_native_windows() {
    let fixture = WindowsAgentPromptFixture::process_observed("process-observed-fresh");
    assert!(
        fixture
            .created
            .session()
            .descriptor()
            .capabilities
            .iter()
            .any(|capability| capability == PROCESS_OBSERVED_AGENT_PROMPT_CAPABILITY),
        "a direct provider executable must advertise process-observed prompt authority"
    );
    assert!(
        fixture
            .created
            .session()
            .descriptor()
            .capabilities
            .iter()
            .any(|capability| capability == AGENT_PROMPT_WHILE_WORKING_CAPABILITY),
        "a managed Host must advertise the prompt while working"
    );

    let mut strict = fixture.surface();
    let strict_error = strict
        .send_fresh_agent_prompt_confirmed(
            "STRICT_MUST_NOT_WRITE".into(),
            Duration::from_millis(150),
        )
        .expect_err("ordinary FreshAgent must still require provider-event identity");
    assert_eq!(strict_error.delivery_state(), "not_written");
    strict.detach().unwrap();
    assert!(!fixture.received_prompt.exists());

    let first = fixture.surface();
    let second = fixture.surface();
    let barrier = Arc::new(Barrier::new(2));
    let send = |mut surface: TerminalSurfaceAttachment,
                barrier: Arc<Barrier>,
                prompt: &'static str| {
        std::thread::spawn(move || {
            barrier.wait();
            let result = surface
                .send_process_observed_fresh_agent_prompt_confirmed(
                    prompt.into(),
                    Duration::from_secs(3),
                )
                .map(|receipt| receipt.input().in_reply_to_record_id)
                .map_err(|error| (error.code().to_string(), error.delivery_state().to_string()));
            surface.detach().unwrap();
            result
        })
    };
    let first = send(first, Arc::clone(&barrier), "PROCESS_FIRST");
    let second = send(second, barrier, "PROCESS_SECOND");
    let outcomes = [first.join().unwrap(), second.join().unwrap()];

    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
    let refusal = outcomes
        .iter()
        .find_map(|outcome| outcome.as_ref().err())
        .expect("one concurrent initial prompt must be refused before writing");
    assert_eq!(refusal.0, "hmux_agent_prompt_runtime_changed");
    assert_eq!(refusal.1, "not_written");

    let deadline = Instant::now() + Duration::from_secs(3);
    while !fixture.received_prompt.exists() {
        assert!(
            Instant::now() < deadline,
            "direct provider received no prompt"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let received = fs::read_to_string(&fixture.received_prompt).unwrap();
    let lines = received.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 1, "unexpected direct ConPTY writes: {lines:?}");
    assert!(matches!(lines[0], "PROCESS_FIRST" | "PROCESS_SECOND"));

    fixture.stop("process-observed-fresh");
}

#[test]
fn concurrent_managed_fresh_agent_prompts_produce_one_windows_conpty_write() {
    let fixture = WindowsAgentPromptFixture::new("atomic-fresh-agent-prompt");
    let descriptor = fixture.created.session().descriptor();
    let first = fixture.surface();
    let second = fixture.surface();
    let barrier = Arc::new(Barrier::new(2));
    let send = |mut surface: TerminalSurfaceAttachment, barrier: Arc<Barrier>, prompt: String| {
        std::thread::spawn(move || {
            barrier.wait();
            let outcome = surface.send_fresh_agent_prompt_confirmed(prompt, Duration::from_secs(3));
            let projected = match outcome {
                Ok(receipt) => Ok((
                    receipt.input().in_reply_to_record_id,
                    receipt
                        .admitted_agent_runtime_revision()
                        .expect("targeted prompt receipt must carry its runtime revision"),
                )),
                Err(error) => Err((error.code().to_string(), error.delivery_state().to_string())),
            };
            surface.detach().unwrap();
            projected
        })
    };
    let first = send(
        first,
        Arc::clone(&barrier),
        windows_agent_prompt_capture_command("FIRST"),
    );
    let second = send(
        second,
        barrier,
        windows_agent_prompt_capture_command("SECOND"),
    );
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !fixture.received_prompt.exists(),
        "the Windows Host must not write before provider-event startup authority"
    );
    fixture.report_waiting("windows-conversation-atomic-fresh-agent-prompt");
    let outcomes = [first.join().unwrap(), second.join().unwrap()];

    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
    let refusal = outcomes
        .iter()
        .find_map(|outcome| outcome.as_ref().err())
        .expect("one concurrent initial prompt must be refused before writing");
    assert_eq!(refusal.0, "hmux_agent_prompt_runtime_changed");
    assert_eq!(refusal.1, "not_written");

    let mut drain = ManagedSessionAttacher::new(fixture.runtime, &fixture.cwd)
        .with_discovery_root(&fixture.discovery_root)
        .attach(
            ManagedAttachRequest::new(&descriptor.session_id, &descriptor.workspace_id).unwrap(),
        )
        .unwrap();
    let drain_command = format!("{}\r\n", windows_agent_prompt_capture_command("DRAIN"));
    send_shell_command(&mut drain, drain_command.as_bytes());
    drain.detach().unwrap();
    let received = fixture.wait_for_captured_prompt_lines(2);
    let received = received.lines().collect::<Vec<_>>();
    assert_eq!(received.len(), 2, "unexpected ConPTY writes: {received:?}");
    assert!(matches!(received[0], "FIRST" | "SECOND"));
    assert_eq!(received[1], "DRAIN");

    fixture.stop("atomic-fresh-agent-prompt");
}

/// The brief sent with its hold, as a new agent's launch sends it, giving the
/// start one second.
fn send_or_hold(
    fixture: &WindowsAgentPromptFixture,
    line: &str,
) -> Result<FreshAgentPromptDelivery, TerminalAgentPromptError> {
    let mut surface = fixture.surface();
    let delivery = surface.send_or_hold_fresh_agent_prompt_confirmed(
        windows_agent_prompt_capture_command(line),
        Duration::from_secs(1),
    );
    surface.detach().unwrap();
    delivery
}

/// The state of the session's agent, as the Host gives it to a new observer.
/// A terminal surface gets none of its own on Windows.
fn published_state(
    fixture: &WindowsAgentPromptFixture,
) -> Option<Box<hmux_client::AgentRuntimeStateDescriptor>> {
    let descriptor = fixture.created.session().descriptor();
    let observer = LocalSessionObserver::connect(
        &LocalSessionCatalog::new(&fixture.discovery_root),
        &SessionSelector::new(
            descriptor.session_id.clone(),
            Some(descriptor.workspace_id.clone()),
        ),
        ObserverAttachOptions::default(),
    )
    .unwrap();
    let state = observer
        .attachment()
        .initial_snapshot
        .agent_runtime_state
        .clone();
    observer.detach().unwrap();
    state
}

/// Waits until the Host tells a new reader `expected` of the brief left with
/// it.
fn wait_for_fresh_prompt(
    fixture: &WindowsAgentPromptFixture,
    expected: hmux_client::FreshPromptProjection,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let said = published_state(fixture).and_then(|state| state.fresh_prompt);
        if said == Some(expected) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the Host says {said:?} of the brief instead of {expected:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What the person types in the session's terminal, written as its own input.
fn person_types(fixture: &WindowsAgentPromptFixture, keys: &str) {
    let descriptor = fixture.created.session().descriptor();
    let mut person = ManagedSessionAttacher::new(fixture.runtime, &fixture.cwd)
        .with_discovery_root(&fixture.discovery_root)
        .attach(
            ManagedAttachRequest::new(&descriptor.session_id, &descriptor.workspace_id).unwrap(),
        )
        .unwrap();
    send_shell_command(&mut person, keys.as_bytes());
    person.detach().unwrap();
}

/// A provider that has not reported itself ready, as Claude Code behind its
/// folder-trust question: the Host holds the brief past the sender's wait,
/// answers a repeat of it as held and refuses another brief. The person's
/// Down and Enter answer the question, and the first report has the held
/// brief typed, once.
#[test]
fn a_held_brief_outlasts_its_wait_and_is_typed_once_after_the_dialog_on_windows() {
    let fixture = WindowsAgentPromptFixture::new("held-dialog");
    assert!(matches!(
        send_or_hold(&fixture, "BRIEF").unwrap(),
        FreshAgentPromptDelivery::Held(_)
    ));
    assert!(
        matches!(
            send_or_hold(&fixture, "BRIEF").unwrap(),
            FreshAgentPromptDelivery::Held(_)
        ),
        "the same brief sent again is the held one"
    );
    let other = send_or_hold(&fixture, "ANOTHER_BRIEF")
        .expect_err("another brief cannot take the held one's place");
    assert_eq!(other.code(), "hmux_agent_prompt_runtime_changed");
    assert_eq!(other.delivery_state(), "not_written");
    // This program is no agent the Host knows by its process. Until it
    // reports, there is no state that could say what became of the brief.
    assert!(published_state(&fixture).is_none());

    person_types(&fixture, "\x1b[B");
    person_types(&fixture, "\r");
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        !fixture.received_prompt.exists(),
        "nothing is typed into the dialog"
    );

    fixture.report_waiting("windows-conversation-held-dialog");
    assert_eq!(
        fixture
            .wait_for_captured_prompt_lines(1)
            .lines()
            .collect::<Vec<_>>(),
        ["BRIEF"]
    );
    // Longer than a held brief's writer goes without looking at the Host.
    std::thread::sleep(Duration::from_secs(1));
    person_types(
        &fixture,
        &format!("{}\r\n", windows_agent_prompt_capture_command("DRAIN")),
    );
    assert_eq!(
        fixture
            .wait_for_captured_prompt_lines(2)
            .lines()
            .collect::<Vec<_>>(),
        ["BRIEF", "DRAIN"],
        "the brief is typed once"
    );
    wait_for_fresh_prompt(&fixture, hmux_client::FreshPromptProjection::WRITTEN);
    fixture.stop("held-dialog");
}

/// A prompt the person submits before the agent reported anything takes the
/// agent's first turn: the held brief is dropped, never typed after it.
#[test]
fn the_persons_own_prompt_ends_a_held_brief_untyped_on_windows() {
    let fixture = WindowsAgentPromptFixture::new("held-person");
    assert!(matches!(
        send_or_hold(&fixture, "BRIEF").unwrap(),
        FreshAgentPromptDelivery::Held(_)
    ));
    person_types(
        &fixture,
        &format!("{}\r\n", windows_agent_prompt_capture_command("MY_OWN")),
    );
    fixture.wait_for_captured_prompt_lines(1);

    fixture.report_waiting("windows-conversation-held-person");
    std::thread::sleep(Duration::from_secs(1));
    let again = send_or_hold(&fixture, "BRIEF").expect_err("the brief's one attempt is over");
    assert_eq!(again.code(), "hmux_agent_prompt_runtime_changed");
    assert_eq!(again.delivery_state(), "not_written");
    person_types(
        &fixture,
        &format!("{}\r\n", windows_agent_prompt_capture_command("DRAIN")),
    );
    assert_eq!(
        fixture
            .wait_for_captured_prompt_lines(2)
            .lines()
            .collect::<Vec<_>>(),
        ["MY_OWN", "DRAIN"]
    );
    wait_for_fresh_prompt(
        &fixture,
        hmux_client::FreshPromptProjection::let_go(
            hmux_client::FreshPromptLetGoReason::PersonPrompt,
        ),
    );
    fixture.stop("held-person");
}

/// Codex 0.180.0 opens a startup model migration menu on Windows without
/// emitting OSC 7501 `blocked` (#5173). The Host must raise `input_required`
/// and refuse `dure send` (normal and `--ignore-draft`) so nothing confirms
/// option 1; once the person presses `2`, sends deliver cleanly without `2`
/// sticking as a draft.
#[test]
fn a_codex_model_migration_menu_is_guarded_on_windows() {
    let fixture = WindowsAgentPromptFixture::running(
        "codex-migration",
        "codex",
        "codex_model_migration_fixture_provider",
    );
    wait_for_snapshot(fixture.created.session(), b"Use existing model", (24, 80));

    let deadline = Instant::now() + Duration::from_secs(3);
    let raised = loop {
        let runtime = published_state(&fixture)
            .expect("the Host publishes the state of the agent it launched");
        if runtime.attention == hmux_client::AgentRuntimeAttention::InputRequired
            || Instant::now() >= deadline
        {
            break runtime;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(
        raised.attention,
        hmux_client::AgentRuntimeAttention::InputRequired
    );
    assert_eq!(
        raised.input_reason,
        Some(hmux_client::AgentInputReason::TerminalDialog)
    );

    let mut sender = TerminalSurfaceAttachment::from_connection(
        fixture
            .created
            .session()
            .connect_with_options(TerminalSurfaceAttachment::connection_options(
                TerminalSurfaceAccess::Writer,
                None,
            ))
            .unwrap(),
    )
    .unwrap();
    let refused = sender
        .send_draft_guarded_command_input_confirmed(
            "into migration".into(),
            true,
            Duration::ZERO,
            Duration::from_secs(5),
        )
        .expect_err("draft-guarded send must refuse while migration menu is open");
    assert_eq!(refused.code(), "hmux_input_draft_pending");
    assert_eq!(refused.delivery_state(), "not_written");

    let refused_over_draft = sender
        .send_over_draft_command_input_confirmed(
            "into migration".into(),
            true,
            Duration::ZERO,
            Duration::from_secs(5),
        )
        .expect_err("--ignore-draft must still refuse while migration menu is open");
    assert_eq!(refused_over_draft.code(), "hmux_input_draft_pending");
    assert_eq!(refused_over_draft.delivery_state(), "not_written");

    // Wait well past ANSWER_QUIET (250ms) so the Windows Host treats the quiet
    // migration screen as settled, then answer `2` as the person.
    std::thread::sleep(Duration::from_millis(800));
    fixture.created.session().send_input(b"2".to_vec()).unwrap();
    wait_for_snapshot(
        fixture.created.session(),
        b"Ask Codex to do anything",
        (24, 80),
    );

    // Closing the migration screen clears `input_required` without sticking in
    // `Working` (ControllerInput) even with no OSC 7501 `idle`.
    let settled_deadline = Instant::now() + Duration::from_secs(3);
    let settled = loop {
        let runtime = published_state(&fixture).unwrap();
        if runtime.attention == AgentRuntimeAttention::None || Instant::now() >= settled_deadline {
            break runtime;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(settled.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(settled.attention, AgentRuntimeAttention::None);
    assert_eq!(settled.input_reason, None);

    let sent = sender
        .send_draft_guarded_command_input_confirmed(
            "after menu".into(),
            true,
            Duration::from_secs(10),
            Duration::from_secs(15),
        )
        .expect("guarded send must deliver cleanly after answering 2");
    assert!(sent.draft_guarded());
    sender.detach().unwrap();

    assert_eq!(
        fixture
            .wait_for_captured_prompt_lines(2)
            .lines()
            .collect::<Vec<_>>(),
        ["KEPT_EXISTING_MODEL", "after menu"]
    );
    fixture.stop("codex-migration");
}

/// Whether a program's own report of an open dialog (OSC 7501) gets through
/// this Windows' ConPTY to the Host. Only then does the Host know that a key
/// answers a dialog: where ConPTY drops the report, a number typed as the
/// answer still lets a held brief go (#4363). The program's text after the
/// report shows that the Host read past the place where the report was.
#[test]
fn a_programs_own_dialog_report_reaches_the_host_through_conpty() {
    let fixture = WindowsAgentPromptFixture::running(
        "program-status",
        "codex",
        "program_status_fixture_provider",
    );
    wait_for_snapshot(fixture.created.session(), PROGRAM_STATUS_WRITTEN, (24, 80));

    let deadline = Instant::now() + Duration::from_secs(2);
    let reported = loop {
        let runtime = published_state(&fixture)
            .expect("the Host publishes the state of the agent it launched");
        let reported = runtime.program_status.map(|status| status.state);
        if reported.is_some() || Instant::now() >= deadline {
            break reported;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    fixture.stop("program-status");
    assert_eq!(
        reported,
        Some(ProgramStatusState::Blocked),
        "ConPTY dropped the program's dialog report (OSC 7501) and passed the text after it"
    );
}

/// The program drops the Enter of a sender's message (#4546). The Host presses
/// it again, with nobody at the terminal, and a second message sent meanwhile
/// waits for that instead of joining the first.
#[test]
fn a_message_whose_enter_was_dropped_is_submitted_by_the_host_on_windows() {
    let fixture = WindowsAgentPromptFixture::running(
        "dropped-enter",
        "claude",
        "dropped_enter_fixture_provider",
    );
    wait_for_snapshot(fixture.created.session(), "❯".as_bytes(), (24, 80));
    fixture.report_waiting("windows-conversation-dropped-enter");
    for message in ["FIRST", "SECOND"] {
        let mut sender = TerminalSurfaceAttachment::from_connection(
            fixture
                .created
                .session()
                .connect_with_options(TerminalSurfaceAttachment::connection_options(
                    TerminalSurfaceAccess::Writer,
                    None,
                ))
                .unwrap(),
        )
        .unwrap();
        let sent = sender
            .send_draft_guarded_command_input_confirmed(
                message.into(),
                true,
                Duration::from_secs(30),
                Duration::from_secs(40),
            )
            .unwrap();
        assert!(sent.draft_guarded());
        sender.detach().unwrap();
    }
    assert_eq!(
        fixture
            .wait_for_captured_prompt_lines(2)
            .lines()
            .collect::<Vec<_>>(),
        ["FIRST", "SECOND"]
    );
    fixture.stop("dropped-enter");
}

/// The session's end lets the held brief go: its writer does not keep the
/// Host from stopping, and nothing is typed on the way out.
#[test]
fn a_held_brief_goes_untyped_when_its_session_ends_on_windows() {
    let fixture = WindowsAgentPromptFixture::new("held-stop");
    assert!(matches!(
        send_or_hold(&fixture, "BRIEF").unwrap(),
        FreshAgentPromptDelivery::Held(_)
    ));
    fixture.stop("held-stop");
    assert!(!fixture.received_prompt.exists());
}

#[test]
fn existing_conversation_agent_prompt_requires_exact_idle_identity_and_rearms_on_windows() {
    let fixture = WindowsAgentPromptFixture::new("existing-conversation");
    let conversation_id = "windows-conversation-existing";
    fixture.report_waiting(conversation_id);

    let mut mismatched = fixture.surface();
    let wrong =
        ProviderConversationIdentitySeed::new("codex", "windows-conversation-other").unwrap();
    let error = mismatched
        .send_existing_idle_agent_prompt_confirmed(
            windows_agent_prompt_capture_command("MUST_NOT_WRITE"),
            &wrong,
            Duration::from_secs(3),
        )
        .expect_err("a mismatched Windows conversation must be refused before ConPTY mutation");
    assert_eq!(error.code(), "hmux_agent_prompt_runtime_changed");
    assert_eq!(error.delivery_state(), "not_written");
    mismatched.detach().unwrap();
    assert!(!fixture.received_prompt.exists());

    let expected = ProviderConversationIdentitySeed::new("codex", conversation_id).unwrap();
    let first = fixture.surface();
    let second = fixture.surface();
    let barrier = Arc::new(Barrier::new(2));
    let send = |mut surface: TerminalSurfaceAttachment,
                barrier: Arc<Barrier>,
                expected: ProviderConversationIdentitySeed,
                prompt: String,
                label: &'static str| {
        std::thread::spawn(move || {
            barrier.wait();
            let outcome = surface
                .send_existing_idle_agent_prompt_confirmed(
                    prompt,
                    &expected,
                    Duration::from_secs(3),
                )
                .map(|receipt| {
                    (
                        label,
                        receipt
                            .admitted_agent_runtime_revision()
                            .expect("targeted prompt receipt must carry its runtime revision"),
                    )
                })
                .map_err(|error| (error.code().to_string(), error.delivery_state().to_string()));
            surface.detach().unwrap();
            outcome
        })
    };
    let first = send(
        first,
        Arc::clone(&barrier),
        expected.clone(),
        windows_agent_prompt_capture_command("EXISTING_FIRST"),
        "EXISTING_FIRST",
    );
    let second = send(
        second,
        barrier,
        expected.clone(),
        windows_agent_prompt_capture_command("EXISTING_SECOND"),
        "EXISTING_SECOND",
    );
    let outcomes = [first.join().unwrap(), second.join().unwrap()];
    let (written_label, first_revision) = outcomes
        .iter()
        .find_map(|outcome| outcome.as_ref().ok())
        .expect("one exact Windows prompt must reserve the idle runtime");
    let refused = outcomes
        .iter()
        .find_map(|outcome| outcome.as_ref().err())
        .expect("the competing exact Windows prompt must be refused before ConPTY mutation");
    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
    assert_eq!(refused.0, "hmux_agent_prompt_runtime_changed");
    assert_eq!(refused.1, "not_written");
    assert_eq!(
        fixture
            .wait_for_captured_prompt_lines(1)
            .lines()
            .collect::<Vec<_>>(),
        [*written_label]
    );

    let mut repeated = fixture.surface();
    let error = repeated
        .send_existing_idle_agent_prompt_confirmed(
            windows_agent_prompt_capture_command("MUST_REMAIN_ONE_SHOT"),
            &expected,
            Duration::from_secs(3),
        )
        .expect_err("controller-owned working state must consume the Windows idle admission");
    assert_eq!(error.code(), "hmux_agent_prompt_runtime_changed");
    assert_eq!(error.delivery_state(), "not_written");
    repeated.detach().unwrap();

    fixture.report_waiting(conversation_id);
    let mut rearmed = fixture.surface();
    let second_receipt = rearmed
        .send_existing_idle_agent_prompt_confirmed(
            windows_agent_prompt_capture_command("AFTER_REARM"),
            &expected,
            Duration::from_secs(3),
        )
        .unwrap();
    assert!(
        second_receipt
            .admitted_agent_runtime_revision()
            .expect("targeted prompt receipt must carry its runtime revision")
            > *first_revision
    );
    rearmed.detach().unwrap();
    assert_eq!(
        fixture
            .wait_for_captured_prompt_lines(2)
            .lines()
            .collect::<Vec<_>>(),
        [*written_label, "AFTER_REARM"]
    );

    fixture.stop("existing-conversation");
}

#[test]
#[ignore = "launched with an isolated post-wait pause by the parent regression test"]
fn fresh_agent_prompt_timeout_stays_not_written_after_runtime_becomes_ready_fixture() {
    let marker = std::env::var_os(AGENT_PROMPT_POST_WAIT_MARKER_ENV)
        .map(std::path::PathBuf::from)
        .expect("post-wait marker is required");
    let release = std::env::var_os(AGENT_PROMPT_POST_WAIT_RELEASE_ENV)
        .map(std::path::PathBuf::from)
        .expect("post-wait release is required");
    let fixture = WindowsAgentPromptFixture::new("post-wait-runtime-change");
    let descriptor = fixture.created.session().descriptor();
    let mut surface = fixture.surface();
    let prompt_timeout = Duration::from_secs(5);
    let sender = std::thread::spawn(move || {
        let outcome = surface.send_fresh_agent_prompt_confirmed(
            windows_agent_prompt_capture_command("LATE"),
            prompt_timeout,
        );
        surface.detach().unwrap();
        outcome
    });

    let deadline = Instant::now() + prompt_timeout + Duration::from_secs(2);
    while !marker.exists() {
        assert!(
            Instant::now() < deadline,
            "the Windows Host did not reach the post-wait publication boundary"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(fs::read_to_string(&marker).unwrap(), "TimedOut");
    assert!(
        !fixture.received_prompt.exists(),
        "a timed-out initial prompt reached ConPTY before publication"
    );

    fixture.report_waiting("windows-conversation-post-wait-runtime-change");
    fs::write(&release, b"release").unwrap();

    let error = sender
        .join()
        .unwrap()
        .expect_err("the final timeout outcome must remain not-written");
    assert_eq!(error.code(), "hmux_agent_prompt_runtime_changed");
    assert_eq!(error.delivery_state(), "not_written");

    let mut drain = ManagedSessionAttacher::new(fixture.runtime, &fixture.cwd)
        .with_discovery_root(&fixture.discovery_root)
        .attach(
            ManagedAttachRequest::new(&descriptor.session_id, &descriptor.workspace_id).unwrap(),
        )
        .unwrap();
    let drain_command = format!("{}\r\n", windows_agent_prompt_capture_command("DRAIN"));
    send_shell_command(&mut drain, drain_command.as_bytes());
    drain.detach().unwrap();
    assert_eq!(
        fixture
            .wait_for_captured_prompt_lines(1)
            .lines()
            .collect::<Vec<_>>(),
        ["DRAIN"],
        "only the later ordinary command may reach ConPTY"
    );

    fixture.stop("post-wait-runtime-change");
}

#[test]
fn fresh_agent_prompt_timeout_stays_not_written_after_runtime_becomes_ready() {
    let state = tempfile::tempdir().unwrap();
    let marker = state.path().join("post-wait.marker");
    let release = state.path().join("post-wait.release");
    let status = Command::new(std::env::current_exe().unwrap())
        .arg("--ignored")
        .arg("--exact")
        .arg("fresh_agent_prompt_timeout_stays_not_written_after_runtime_becomes_ready_fixture")
        .arg("--nocapture")
        .env(AGENT_PROMPT_POST_WAIT_MARKER_ENV, &marker)
        .env(AGENT_PROMPT_POST_WAIT_RELEASE_ENV, &release)
        .status()
        .unwrap();

    assert!(
        status.success(),
        "post-wait Windows agent-prompt fixture failed with {status}"
    );
}

#[test]
fn managed_windows_chain_stop_closes_and_replays_the_create_root() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let runtime = env!("CARGO_BIN_EXE_hmux-runtime");
    let root = ManagedCreateReconcileRequest::new(
        "windows-managed-chain-create-1",
        "windows-managed-chain-session-1",
        "windows-managed-chain-workspace-1",
    )
    .unwrap();
    let create = ManagedCreateRequest::new(
        root.idempotency_key(),
        root.session_id(),
        root.workspace_id(),
        "local-shell",
        PermissionMode::Default,
        state.path().canonicalize().unwrap(),
        windows_shell_command(),
        25,
        90,
    )
    .unwrap()
    .with_required_managed_stop_request_version(MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION)
    .unwrap()
    .with_conversation_identity(
        ProviderConversationIdentitySeed::new("local-shell", "windows-chain-conversation-1")
            .unwrap(),
    )
    .unwrap();
    ManagedSessionCreator::new(runtime)
        .with_discovery_root(&discovery_root)
        .create(create)
        .expect("Windows managed generation must start");
    let stopper =
        ManagedSessionStopper::new(runtime, state.path()).with_discovery_root(&discovery_root);

    let stopped = stopper
        .stop_create_chain(root.clone())
        .expect("Windows runtime must close and stop the create chain");
    assert_eq!(stopped.root(), &root);
    assert_eq!(stopped.effective(), &root);
    assert_eq!(
        stopped
            .stop_receipt()
            .expect("the completed generation must have a stop receipt")
            .outcome(),
        ManagedStopOutcome::Stopped,
    );
    assert_eq!(
        stopper.stop_create_chain(root).unwrap(),
        stopped,
        "Windows chain-stop retry must replay the durable final receipt",
    );
}

#[test]
fn managed_windows_chain_stop_converges_every_precheckpoint_host_cut() {
    for (phase, suffix) in [
        ("host_starting_published", "starting"),
        ("before_provider_spawn", "before-provider"),
        ("provider_spawned_before_checkpoint", "provider-suspended"),
    ] {
        let state = tempfile::tempdir().unwrap();
        let discovery_root = state.path().join("discovery");
        let provider_spawns = state.path().join("provider-spawns");
        let cut_marker = state.path().join(format!("{suffix}-cut"));
        let cwd = state.path().canonicalize().unwrap();
        let request = ManagedCreateRequest::new(
            format!("windows-precheckpoint-create-{suffix}"),
            format!("windows-precheckpoint-session-{suffix}"),
            "windows-precheckpoint-workspace",
            "fixture",
            PermissionMode::Default,
            &cwd,
            precheckpoint_fixture_provider_command(),
            24,
            80,
        )
        .unwrap()
        .with_provider_state_environment(
            ProviderStateEnvironment::new(BTreeMap::from([(
                WINDOWS_FIXTURE_STATE_DIR_ENV.into(),
                state.path().to_string_lossy().into_owned(),
            )]))
            .unwrap(),
        )
        .unwrap();
        let mut broker = Command::new(env!("CARGO_BIN_EXE_hmux-runtime"))
            .arg("--no-autostart")
            .arg(MANAGED_CREATE_BROKER_SUBCOMMAND)
            .current_dir(&cwd)
            .env(hmux_client::DISCOVERY_ROOT_ENV, &discovery_root)
            .env("HMUX_RUNTIME_TEST_GUARDIAN_CUT_PHASE", phase)
            .env("HMUX_RUNTIME_TEST_GUARDIAN_CUT_MARKER", &cut_marker)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        write_json_frame(broker.stdin.as_mut().unwrap(), &request).unwrap();
        drop(broker.stdin.take());

        let deadline = Instant::now() + Duration::from_secs(5);
        while !cut_marker.exists() {
            assert!(
                Instant::now() < deadline,
                "managed Host did not reach {phase}"
            );
            assert!(
                broker.try_wait().unwrap().is_none(),
                "managed create broker exited before {phase}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            broker.wait().unwrap().success(),
            "the broker must durably report the abrupt Host failure"
        );
        assert!(
            managed_create_ledger::starting_generation(
                &discovery_root,
                request.workspace_id(),
                request.session_id(),
            )
            .unwrap()
            .is_none(),
            "{phase} must precede the exact provider checkpoint"
        );
        assert!(
            !provider_spawns.exists(),
            "the Windows provider executed before its durable checkpoint"
        );

        let root = ManagedCreateReconcileRequest::new(
            request.idempotency_key(),
            request.session_id(),
            request.workspace_id(),
        )
        .unwrap();
        let stopper = ManagedSessionStopper::new(env!("CARGO_BIN_EXE_hmux-runtime"), &cwd)
            .with_discovery_root(&discovery_root);
        let closed = stopper
            .stop_create_chain_v2(root.clone())
            .expect("Windows chain-stop must retire provider-unreleased Starting");
        assert_eq!(closed.chain(), std::slice::from_ref(&root));
        assert!(closed.stop_receipt().is_none());
        assert_eq!(stopper.stop_create_chain_v2(root).unwrap(), closed);
        assert!(
            !provider_spawns.exists(),
            "Windows reconciliation must not release the suspended provider"
        );
    }
}

/// Each of them may take the Host's whole patience, three seconds, and there
/// are more than it lets wait at once.
#[test]
fn clients_that_say_nothing_keep_no_other_client_waiting_on_windows() {
    use hmux_local_platform::transport::windows_named_pipe::open_client_end;

    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let runtime = env!("CARGO_BIN_EXE_hmux-runtime");
    let created = ManagedSessionCreator::new(runtime)
        .with_discovery_root(&discovery_root)
        .create(
            ManagedCreateRequest::new(
                "windows-silent-clients-create",
                "windows-silent-clients-session",
                "windows-silent-clients-workspace",
                "local-shell",
                PermissionMode::Default,
                state.path().canonicalize().unwrap(),
                windows_shell_command(),
                24,
                80,
            )
            .unwrap(),
        )
        .unwrap();
    let descriptor = created.session().descriptor().clone();
    let generation = created.receipt().generation_fence().unwrap();
    let address = std::path::Path::new(&descriptor.endpoint.address);
    let connect = || {
        let from = Instant::now();
        loop {
            // The next end is there a moment after the last one is taken.
            match open_client_end(address) {
                Ok(end) => return end,
                Err(error) => assert!(from.elapsed() < Duration::from_secs(2), "{error}"),
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let silent = [(); 20].map(|()| connect());

    let from = Instant::now();
    let observer = observe(&discovery_root, &descriptor);
    let waited = from.elapsed();
    observer.detach().unwrap();

    ManagedSessionStopper::new(runtime, state.path())
        .with_discovery_root(&discovery_root)
        .stop(
            ManagedStopRequest::new(
                "windows-silent-clients-stop",
                descriptor.session_id.clone(),
                descriptor.workspace_id.clone(),
            )
            .unwrap()
            .with_expected_fence(
                generation.runner_principal(),
                generation.runner_instance(),
                generation.channel_epoch(),
                generation.host_instance_id(),
                generation.terminal_epoch(),
            )
            .unwrap(),
        )
        .unwrap();
    drop(silent);
    assert!(waited < Duration::from_secs(3), "waited {waited:?}");
}

#[test]
fn managed_windows_stop_refuses_wrong_provider_for_fresh_conversation() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let runtime = env!("CARGO_BIN_EXE_hmux-runtime");
    let created = ManagedSessionCreator::new(runtime)
        .with_discovery_root(&discovery_root)
        .create(
            ManagedCreateRequest::new(
                "windows-provider-fence-create",
                "windows-provider-fence-session",
                "windows-provider-fence-workspace",
                "local-shell",
                PermissionMode::Default,
                state.path().canonicalize().unwrap(),
                windows_shell_command(),
                24,
                80,
            )
            .unwrap()
            .with_required_managed_stop_request_version(
                MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION,
            )
            .unwrap(),
        )
        .unwrap();
    let descriptor = created.session().descriptor().clone();
    let generation = created.receipt().generation_fence().unwrap();
    let request = |stop_id: &str, provider_id: &str| {
        ManagedStopRequest::new(
            stop_id,
            descriptor.session_id.clone(),
            descriptor.workspace_id.clone(),
        )
        .unwrap()
        .with_expected_fence(
            generation.runner_principal(),
            generation.runner_instance(),
            generation.channel_epoch(),
            generation.host_instance_id(),
            generation.terminal_epoch(),
        )
        .unwrap()
        .with_expected_conversation(ManagedStopConversationFence::new(provider_id, None).unwrap())
        .unwrap()
    };
    let stopper =
        ManagedSessionStopper::new(runtime, state.path()).with_discovery_root(&discovery_root);

    let refused = stopper
        .stop(request("windows-provider-fence-wrong", "other-provider"))
        .unwrap_err();
    assert_eq!(refused.code(), "hmux_managed_stop_refused");
    assert_eq!(
        LocalSessionCatalog::new(&discovery_root)
            .find(&SessionSelector::new(
                descriptor.session_id.clone(),
                Some(descriptor.workspace_id.clone()),
            ))
            .unwrap()
            .lifecycle,
        SessionLifecycle::Ready,
        "exact conversation absence must not authorize a stop for another provider",
    );

    let stopped = stopper
        .stop(request("windows-provider-fence-matching", "local-shell"))
        .unwrap();
    assert_eq!(stopped.outcome(), ManagedStopOutcome::Stopped);
}

fn observe(
    discovery_root: &std::path::Path,
    descriptor: &hmux_client::SessionDescriptor,
) -> LocalSessionObserver {
    LocalSessionObserver::connect(
        &LocalSessionCatalog::new(discovery_root),
        &SessionSelector::new(
            descriptor.session_id.clone(),
            Some(descriptor.workspace_id.clone()),
        ),
        ObserverAttachOptions::default(),
    )
    .unwrap()
}

fn observe_quiescence(
    discovery_root: &std::path::Path,
    descriptor: &hmux_client::SessionDescriptor,
) -> ManagedStopQuiescenceFence {
    let observer = observe(discovery_root, descriptor);
    let snapshot = &observer.attachment().initial_snapshot;
    let runtime = snapshot.agent_runtime_state.as_ref().unwrap();
    assert_eq!(runtime.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(runtime.attention, AgentRuntimeAttention::None);
    let fence = ManagedStopQuiescenceFence::new(
        runtime.terminal_epoch.clone(),
        runtime.revision.parse().unwrap(),
        snapshot.sequence_through.parse().unwrap(),
    )
    .unwrap();
    observer.detach().unwrap();
    fence
}

fn send_shell_command(controller: &mut hmux_client::LocalSessionController, command: &[u8]) {
    let receipt = controller
        .send_input_confirmed(command.to_vec(), Duration::from_secs(3))
        .unwrap();
    assert_eq!(receipt.state, ControllerReceiptState::WrittenToPty);
}

fn windows_shell_command() -> Vec<String> {
    vec![
        std::env::var("COMSPEC").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into()),
        "/D".into(),
        "/Q".into(),
        "/K".into(),
    ]
}

fn wait_for_snapshot(
    session: &hmux_client::LocalSession,
    marker: &[u8],
    expected_geometry: (u16, u16),
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        eprintln!("windows-native-stage snapshot:request");
        let snapshot = session.read_screen(None).unwrap();
        eprintln!("windows-native-stage snapshot:received");
        let contains_marker = snapshot
            .repaint_bytes
            .windows(marker.len())
            .any(|window| window == marker);
        if contains_marker && (snapshot.rows, snapshot.columns) == expected_geometry {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "Windows Host did not replay marker {:?} at {:?}; snapshot was {}x{} at sequence {} with {} repaint bytes: {:?}",
            String::from_utf8_lossy(marker),
            expected_geometry,
            snapshot.columns,
            snapshot.rows,
            snapshot.sequence_through,
            snapshot.repaint_bytes.len(),
            String::from_utf8_lossy(&snapshot.repaint_bytes),
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[derive(Clone, Copy)]
struct ProcessGeneration {
    process_id: u32,
    creation_filetime: u64,
}

fn wait_for_child_process(parent_process_id: u32, executable: &str) -> ProcessGeneration {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(process_id) = child_process(parent_process_id, executable) {
            if let Some(creation_filetime) = process_creation_filetime(process_id) {
                return ProcessGeneration {
                    process_id,
                    creation_filetime,
                };
            }
        }
        assert!(
            Instant::now() < deadline,
            "provider did not launch a live {executable} child process generation"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn child_process(parent_process_id: u32, executable: &str) -> Option<u32> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap(),
        ..Default::default()
    };
    let mut found = None;
    if unsafe { Process32FirstW(snapshot, &raw mut entry) } != 0 {
        loop {
            let name_end = entry
                .szExeFile
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..name_end]);
            if entry.th32ParentProcessID == parent_process_id
                && name.eq_ignore_ascii_case(executable)
            {
                found = Some(entry.th32ProcessID);
                break;
            }
            if unsafe { Process32NextW(snapshot, &raw mut entry) } == 0 {
                break;
            }
        }
    }
    unsafe {
        CloseHandle(snapshot);
    }
    found
}

fn wait_for_process_generation_exit(expected: ProcessGeneration) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while process_creation_filetime(expected.process_id) == Some(expected.creation_filetime) {
        assert!(
            Instant::now() < deadline,
            "provider descendant remained alive after the Host closed its Job"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn terminate_exact_process(expected: &ProcessDescriptor) {
    let Some(expected_creation_time) = expected
        .start_marker
        .strip_prefix("windows-proc-start-v1:")
        .and_then(|value| value.parse::<u64>().ok())
    else {
        return;
    };
    let process = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
            0,
            expected.process_id,
        )
    };
    if process.is_null() {
        return;
    }
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let exact = unsafe {
        GetProcessTimes(
            process,
            &raw mut creation,
            &raw mut exit,
            &raw mut kernel,
            &raw mut user,
        ) != 0
    } && ((u64::from(creation.dwHighDateTime) << 32)
        | u64::from(creation.dwLowDateTime))
        == expected_creation_time;
    if exact {
        unsafe {
            TerminateProcess(process, 1);
        }
    }
    unsafe {
        CloseHandle(process);
    }
}

fn process_creation_filetime(process_id: u32) -> Option<u64> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process.is_null() {
        return None;
    }
    let mut exit_code = 0_u32;
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let observed = unsafe {
        GetExitCodeProcess(process, &raw mut exit_code) != 0
            && exit_code == STILL_ACTIVE as u32
            && GetProcessTimes(
                process,
                &raw mut creation,
                &raw mut exit,
                &raw mut kernel,
                &raw mut user,
            ) != 0
    };
    unsafe {
        CloseHandle(process);
    }
    observed.then(|| (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
}

fn write_atomic_priority_file(path: &std::path::Path, contents: &str) {
    let temp = path.with_extension("tmp");
    fs::write(&temp, contents).unwrap();
    fs::rename(&temp, path).unwrap();
}

#[test]
#[ignore = "launched as a managed provider fixture by backend_started_from_managed_session_and_its_standalone_terminal_run_at_normal_priority"]
fn windows_managed_starts_backend_fixture() {
    let Some(state) = std::env::var_os(WINDOWS_FIXTURE_STATE_DIR_ENV) else {
        return;
    };
    let state = std::path::PathBuf::from(state);
    let class = unsafe { GetPriorityClass(GetCurrentProcess()) };
    write_atomic_priority_file(&state.join("managed-class.txt"), &format!("{class}\n"));
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "windows_backend_rerun_fixture",
            "--exact",
            "--ignored",
            "--test-threads=1",
            "--nocapture",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "backend rerun fixture failed: {status:?}");
    let mut line = String::new();
    while std::io::stdin().read_line(&mut line).unwrap() != 0 {}
}

#[test]
#[ignore = "launched as a backend fixture by backend_started_from_managed_session_and_its_standalone_terminal_run_at_normal_priority"]
fn windows_backend_rerun_fixture() {
    let Some(state) = std::env::var_os(WINDOWS_FIXTURE_STATE_DIR_ENV) else {
        return;
    };
    let state = std::path::PathBuf::from(state);
    let config: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(state.join(WINDOWS_PRIORITY_CONFIG_FILE)).unwrap(),
    )
    .unwrap();
    let runtime = std::path::PathBuf::from(config["runtimeBin"].as_str().unwrap());
    let discovery_root = std::path::PathBuf::from(config["discoveryRoot"].as_str().unwrap());

    // Simulate `dure-control-plane serve` moving out of the managed agent's Job
    // and restoring normal scheduling priority.
    // SAFETY: invoked with `--test-threads=1` and one matched test.
    unsafe { hmux_local_platform::user_scope::rerun_in_own_scope() }.unwrap();

    let backend_class = unsafe { GetPriorityClass(GetCurrentProcess()) };
    write_atomic_priority_file(
        &state.join("backend-class.txt"),
        &format!("{backend_class}\n"),
    );

    let test_exe = std::env::current_exe().unwrap();
    let created = StandaloneSessionCreator::new(&runtime)
        .with_discovery_root(&discovery_root)
        .create(
            StandaloneCreateRequest::new(
                state.clone(),
                Some("windows-backend-started-standalone".into()),
                vec![
                    test_exe.to_string_lossy().into_owned(),
                    "windows_standalone_priority_fixture".into(),
                    "--exact".into(),
                    "--ignored".into(),
                    "--test-threads=1".into(),
                    "--nocapture".into(),
                ],
                24,
                80,
            )
            .unwrap(),
        )
        .unwrap();

    let standalone_report = state.join("standalone-class.txt");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !standalone_report.exists() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for standalone terminal priority report"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = created.session().terminate_standalone(
        &LocalSessionCatalog::new(&discovery_root),
        Duration::from_secs(10),
    );
}

#[test]
#[ignore = "launched as a standalone terminal fixture by backend_started_from_managed_session_and_its_standalone_terminal_run_at_normal_priority"]
fn windows_standalone_priority_fixture() {
    let Some(state) = std::env::var_os(WINDOWS_FIXTURE_STATE_DIR_ENV) else {
        return;
    };
    let class = unsafe { GetPriorityClass(GetCurrentProcess()) };
    write_atomic_priority_file(
        &std::path::Path::new(&state).join("standalone-class.txt"),
        &format!("{class}\n"),
    );
    // Keep alive until `terminate_standalone` stops this session so
    // `StandaloneSessionCreator::create` reliably observes `Ready`.
    let mut line = String::new();
    while std::io::stdin().read_line(&mut line).unwrap() != 0 {}
}

#[test]
fn backend_started_from_managed_session_and_its_standalone_terminal_run_at_normal_priority() {
    let state = tempfile::tempdir().unwrap();
    let cwd = state.path().canonicalize().unwrap();
    let discovery_root = cwd.join("discovery");
    let runtime = env!("CARGO_BIN_EXE_hmux-runtime");
    let test_exe = std::env::current_exe().unwrap();

    fs::write(
        cwd.join(WINDOWS_PRIORITY_CONFIG_FILE),
        serde_json::json!({
            "runtimeBin": runtime,
            "discoveryRoot": discovery_root,
        })
        .to_string(),
    )
    .unwrap();

    let request = ManagedCreateRequest::new(
        "windows-priority-backend-create",
        "windows-priority-backend-session",
        "windows-priority-backend-workspace",
        "local-shell",
        PermissionMode::Default,
        cwd.clone(),
        vec![
            test_exe.to_string_lossy().into_owned(),
            "windows_managed_starts_backend_fixture".into(),
            "--exact".into(),
            "--ignored".into(),
            "--test-threads=1".into(),
            "--nocapture".into(),
        ],
        24,
        80,
    )
    .unwrap()
    .with_provider_state_environment(
        ProviderStateEnvironment::new(BTreeMap::from([(
            WINDOWS_FIXTURE_STATE_DIR_ENV.into(),
            cwd.to_string_lossy().into_owned(),
        )]))
        .unwrap(),
    )
    .unwrap();

    let created = ManagedSessionCreator::new(runtime)
        .with_discovery_root(&discovery_root)
        .create(request)
        .unwrap();
    let descriptor = created.session().descriptor().clone();

    struct ManagedStopGuard {
        runtime: &'static str,
        cwd: std::path::PathBuf,
        discovery_root: std::path::PathBuf,
        descriptor: hmux_client::SessionDescriptor,
    }
    impl Drop for ManagedStopGuard {
        fn drop(&mut self) {
            if let Ok(stop) = ManagedStopRequest::new(
                "windows-priority-backend-stop",
                &self.descriptor.session_id,
                &self.descriptor.workspace_id,
            )
            .and_then(|request| {
                request.with_expected_fence(
                    &self.descriptor.runner_principal,
                    &self.descriptor.runner_instance,
                    self.descriptor.channel_epoch.parse().unwrap_or(1),
                    &self.descriptor.host_instance_id,
                    &self.descriptor.terminal_epoch,
                )
            }) {
                let _ = ManagedSessionStopper::new(self.runtime, &self.cwd)
                    .with_discovery_root(&self.discovery_root)
                    .stop(stop);
            }
        }
    }
    let _stop_guard = ManagedStopGuard {
        runtime,
        cwd: cwd.clone(),
        discovery_root: discovery_root.clone(),
        descriptor,
    };

    let wait_class = |name: &str| -> u32 {
        let path = cwd.join(name);
        let deadline = Instant::now() + Duration::from_secs(30);
        while !path.exists() {
            assert!(Instant::now() < deadline, "timed out waiting for {name}");
            std::thread::sleep(Duration::from_millis(25));
        }
        fs::read_to_string(&path).unwrap().trim().parse().unwrap()
    };

    let managed_class = wait_class("managed-class.txt");
    let backend_class = wait_class("backend-class.txt");
    let standalone_class = wait_class("standalone-class.txt");

    drop(_stop_guard);

    assert_eq!(
        managed_class, BELOW_NORMAL_PRIORITY_CLASS,
        "managed session must run at BELOW_NORMAL_PRIORITY_CLASS"
    );
    assert_eq!(
        backend_class, NORMAL_PRIORITY_CLASS,
        "backend started from managed session must run at NORMAL_PRIORITY_CLASS"
    );
    assert_eq!(
        standalone_class, NORMAL_PRIORITY_CLASS,
        "standalone terminal started by that backend must run at NORMAL_PRIORITY_CLASS"
    );
}
