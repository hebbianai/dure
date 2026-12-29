use std::os::unix::fs::MetadataExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::ExitStatusExt as _;

use crate::fixture_executable::write_fixture_executable;
use crate::relay::*;
use serde_json::{Map, Value, json};
use std::fs;
use std::io::Write;
use std::process::ExitStatus;
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

fn identity() -> RelayIdentity {
    RelayIdentity::new("runtime-1".into(), "query-1".into(), "relay-1".into()).unwrap()
}

#[test]
fn a_launch_shows_its_environment_by_name_alone() {
    let launch: LaunchSpecification = serde_json::from_value(json!({
        "command": "/opt/claude/bin/claude",
        "commandIdentity": {
            "changedNanoseconds": "0",
            "changedSeconds": "0",
            "device": "0",
            "inode": "0",
            "modifiedNanoseconds": "0",
            "modifiedSeconds": "0",
            "sha256": format!("sha256:{}", "0".repeat(64)),
            "size": "0",
        },
        "args": [],
        "cwd": "/",
        "env": { "CLAUDE_CODE_OAUTH_TOKEN": "fixture-secret-token" },
    }))
    .unwrap();
    for shown in [format!("{launch:?}"), format!("{launch:#?}")] {
        assert!(shown.contains("CLAUDE_CODE_OAUTH_TOKEN"), "{shown}");
        assert!(!shown.contains("fixture-secret-token"), "{shown}");
    }
}

#[test]
fn frame_round_trip_preserves_binary_payload_and_authoritative_identity() {
    let mut metadata = metadata_map(json!({
        "runtimeGeneration": "stale",
        "ackSequence": 7,
    }));
    let bytes = Frame::encode(
        FrameKind::Stdout,
        9,
        &identity(),
        std::mem::take(&mut metadata),
        &[0, 1, 2, 255],
    )
    .unwrap();
    let root = tempfile::tempdir().unwrap();
    let socket = root.path().join("pair.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let writer = UnixStream::connect(&socket).unwrap();
    let (mut reader, _) = listener.accept().unwrap();
    (&writer).write_all(&bytes).unwrap();
    let ReadFrame::Frame(frame) = read_frame(&mut reader).unwrap() else {
        panic!("frame unexpectedly closed");
    };
    assert_eq!(frame.kind, FrameKind::Stdout);
    assert_eq!(frame.sequence, 9);
    assert_eq!(frame.identity, identity());
    assert_eq!(frame.payload, [0, 1, 2, 255]);
    assert_eq!(
        metadata_sequence(&frame.metadata, "ackSequence").unwrap(),
        7
    );
}

#[test]
fn stderr_tail_is_bounded_to_the_latest_bytes() {
    let mut tail = Vec::new();
    let mut truncated = false;
    append_stderr(&mut tail, &[b'a'; STDERR_TAIL_BYTES], &mut truncated);
    append_stderr(&mut tail, &[b'b'; 16], &mut truncated);
    assert_eq!(tail.len(), STDERR_TAIL_BYTES);
    assert!(truncated);
    assert!(
        tail[..STDERR_TAIL_BYTES - 16]
            .iter()
            .all(|byte| *byte == b'a')
    );
    assert!(
        tail[STDERR_TAIL_BYTES - 16..]
            .iter()
            .all(|byte| *byte == b'b')
    );
}

#[test]
fn post_exit_signal_is_acknowledged_without_retargeting_a_pid() {
    let (mut reader, mut writer) = UnixStream::pair().unwrap();
    let identity = identity();
    let mut state = RelaySessionState {
        expected_host_sequence: 1,
        relay_sequence: 1,
        child_stdin: None,
        pending_stdout: None,
        child_exited: true,
        stop: None,
    };
    let frame = Frame {
        kind: FrameKind::Signal,
        sequence: 2,
        identity: identity.clone(),
        metadata: metadata_map(json!({ "signal": "SIGTERM" })),
        payload: Vec::new(),
    };

    process_host_frame(frame, &mut state, &identity, &mut writer, &1_000_000_000).unwrap();

    let ReadFrame::Frame(ack) = read_frame(&mut reader).unwrap() else {
        panic!("signal acknowledgement unexpectedly closed");
    };
    assert_eq!(ack.kind, FrameKind::SignalAck);
    assert_eq!(metadata_sequence(&ack.metadata, "ackSequence").unwrap(), 2);
    assert_eq!(
        state.stop, None,
        "a signal that reaches an exited child did not end it"
    );
}

fn live_session_state() -> RelaySessionState {
    RelaySessionState {
        expected_host_sequence: 1,
        relay_sequence: 1,
        child_stdin: None,
        pending_stdout: None,
        child_exited: false,
        stop: None,
    }
}

#[test]
fn a_later_stop_frame_can_name_the_host_failure_while_the_child_runs() {
    let mut state = live_session_state();
    state.record_stop_request(StopRequest::InputClosed, None);
    state.record_stop_request(StopRequest::Abort, Some("host_server_closed".into()));
    assert_eq!(
        state.stop,
        failed(StopRequest::InputClosed, "host_server_closed"),
        "the first request stays; the failure is added"
    );
    state.record_stop_request(StopRequest::Abort, Some("sdk_stream_failed:other".into()));
    assert_eq!(
        state.stop,
        failed(StopRequest::InputClosed, "host_server_closed"),
        "the first failure named stays"
    );

    let mut exited = live_session_state();
    exited.record_stop_request(StopRequest::InputClosed, None);
    exited.child_exited = true;
    exited.record_stop_request(StopRequest::Abort, Some("host_server_closed".into()));
    assert_eq!(
        exited.stop,
        requested(StopRequest::InputClosed),
        "a failure named after the child exited did not end it"
    );
}

#[test]
fn a_stop_frame_naming_a_malformed_host_failure_is_refused() {
    for failure in [
        json!(""),
        json!("has space"),
        json!(7),
        json!("x".repeat(129)),
    ] {
        let (_reader, mut writer) = UnixStream::pair().unwrap();
        let identity = identity();
        let mut state = live_session_state();
        let frame = Frame {
            kind: FrameKind::Abort,
            sequence: 2,
            identity: identity.clone(),
            metadata: metadata_map(json!({ "failure": failure })),
            payload: Vec::new(),
        };
        let error = process_host_frame(frame, &mut state, &identity, &mut writer, &1_000_000_000)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "dure_claude_process_relay_metadata_failure_invalid"
        );
        assert_eq!(state.stop, None);
    }
}

fn exited(code: i32) -> ExitStatus {
    ExitStatus::from_raw(code << 8)
}

fn signaled(signal: libc::c_int) -> ExitStatus {
    ExitStatus::from_raw(signal)
}

fn requested(request: StopRequest) -> Option<HostStop> {
    Some(HostStop {
        request,
        failure: None,
    })
}

fn failed(request: StopRequest, failure: &str) -> Option<HostStop> {
    Some(HostStop {
        request,
        failure: Some(failure.into()),
    })
}

#[test]
fn only_a_stop_the_host_planned_leaves_a_normal_relay_status() {
    for (status, stop, exit_code) in [
        (exited(0), requested(StopRequest::InputClosed), 0),
        (exited(23), requested(StopRequest::InputClosed), 0),
        (signaled(libc::SIGTERM), requested(StopRequest::Abort), 0),
        (
            signaled(libc::SIGINT),
            requested(StopRequest::Signal(libc::SIGINT)),
            0,
        ),
        (
            exited(0),
            failed(
                StopRequest::InputClosed,
                "sdk_stream_failed:result_without_turn",
            ),
            HOST_FAILURE_EXIT_STATUS,
        ),
        (
            signaled(libc::SIGTERM),
            failed(StopRequest::Abort, "host_server_closed"),
            HOST_FAILURE_EXIT_STATUS,
        ),
        (exited(0), None, UNREQUESTED_CLEAN_EXIT_STATUS),
        (exited(23), None, 23),
        (signaled(libc::SIGKILL), None, 128 + libc::SIGKILL),
        (signaled(libc::SIGHUP), None, 128 + libc::SIGHUP),
    ] {
        let completion = RelayCompletion {
            status,
            stop,
            stderr: StderrTail::default(),
        };
        assert_eq!(completion.exit_code(), exit_code, "{completion}");
    }
}

#[test]
fn the_completion_line_names_how_claude_ended_and_who_asked() {
    let line = |status, stop| {
        RelayCompletion {
            status,
            stop,
            stderr: StderrTail::default(),
        }
        .to_string()
    };
    assert_eq!(
        line(exited(0), None),
        "Claude exited with code 0 without a stop request from its host"
    );
    assert_eq!(
        line(signaled(libc::SIGKILL), None),
        "Claude was ended by SIGKILL without a stop request from its host"
    );
    assert_eq!(
        line(exited(0), requested(StopRequest::InputClosed)),
        "Claude exited with code 0 after its host closed its input"
    );
    assert_eq!(
        line(signaled(libc::SIGTERM), requested(StopRequest::Abort)),
        "Claude was ended by SIGTERM after its host aborted the session"
    );
    assert_eq!(
        line(
            signaled(libc::SIGTERM),
            requested(StopRequest::Signal(libc::SIGTERM))
        ),
        "Claude was ended by SIGTERM after its host sent SIGTERM"
    );
    assert_eq!(
        line(
            exited(0),
            failed(
                StopRequest::InputClosed,
                "sdk_stream_failed:result_without_turn"
            )
        ),
        "Claude exited with code 0 after its host closed its input on a host failure: \
         sdk_stream_failed:result_without_turn"
    );
}

/// How long a test waits for something it expects before it fails.
const EXPECTED_WITHIN: Duration = Duration::from_secs(10);

fn wait_until(what: &str, mut reached: impl FnMut() -> bool) {
    let deadline = Instant::now() + EXPECTED_WITHIN;
    while !reached() {
        assert!(Instant::now() < deadline, "{what} never happened");
        thread::sleep(POLL_INTERVAL);
    }
}

fn process_exists(process_id: libc::pid_t) -> bool {
    // SAFETY: signal 0 only asks whether the process exists.
    unsafe { libc::kill(process_id, 0) == 0 }
}

/// One relay session against a real `/bin/sh` child, whose test acts for
/// the SDK host after Ready. The child runs in `root`.
struct LiveSession {
    host: UnixStream,
    from_relay: Receiver<HostEvent>,
    host_sequence: u64,
    claude: libc::pid_t,
    relay: thread::JoinHandle<Result<RelayCompletion, RelayError>>,
    root: tempfile::TempDir,
}

impl LiveSession {
    fn start(child_script: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let command = root.path().join("claude");
        write_fixture_executable(&command, format!("#!/bin/sh\n{child_script}\n"));
        let metadata = fs::symlink_metadata(&command).unwrap();
        let launch = serde_json::to_vec(&json!({
            "command": command,
            "commandIdentity": {
                "changedNanoseconds": metadata.ctime_nsec().to_string(),
                "changedSeconds": metadata.ctime().to_string(),
                "device": metadata.dev().to_string(),
                "inode": metadata.ino().to_string(),
                "modifiedNanoseconds": metadata.mtime_nsec().to_string(),
                "modifiedSeconds": metadata.mtime().to_string(),
                "sha256": format!("sha256:{}", "0".repeat(64)),
                "size": metadata.len().to_string(),
            },
            "args": [],
            "cwd": root.path(),
            "env": {},
        }))
        .unwrap();
        let capability = "relay-session-capability-0123456789";
        let capability_file = root.path().join("relay-capability");
        fs::write(&capability_file, capability).unwrap();
        let (relay_stream, mut host) = UnixStream::pair().unwrap();
        let relay = thread::spawn(move || {
            run_session(
                relay_stream.try_clone().unwrap(),
                relay_stream,
                &identity(),
                capability,
                &capability_file,
            )
        });
        host.write_all(
            &Frame::encode(
                FrameKind::Hello,
                1,
                &identity(),
                metadata_map(json!({ "launchCapability": capability })),
                &launch,
            )
            .unwrap(),
        )
        .unwrap();
        let from_relay = spawn_host_reader(host.try_clone().unwrap());
        let mut session = Self {
            host,
            from_relay,
            host_sequence: 1,
            claude: 0,
            relay,
            root,
        };
        let ready = session.frame();
        assert_eq!(ready.kind, FrameKind::Ready);
        let claude = ready.metadata["pid"].as_i64().unwrap();
        session.claude = claude.try_into().unwrap();
        session
    }

    fn send(&mut self, kind: FrameKind, metadata: Value) {
        self.host_sequence += 1;
        let frame = Frame::encode(
            kind,
            self.host_sequence,
            &identity(),
            metadata_map(metadata),
            &[],
        );
        self.host.write_all(&frame.unwrap()).unwrap();
    }

    fn frame(&mut self) -> Frame {
        match self.from_relay.recv_timeout(EXPECTED_WITHIN) {
            Ok(HostEvent::Frame(frame)) => frame,
            Ok(HostEvent::Closed) => panic!("relay closed before Exit"),
            Ok(HostEvent::Failed(error)) => panic!("{error}"),
            Err(_) => panic!("the relay sent nothing more"),
        }
    }

    /// Takes Claude's output into `output` until Exit, which it returns.
    /// `before_ack` runs with what has arrived before each chunk is
    /// acknowledged.
    fn output_until_exit(
        &mut self,
        output: &mut Vec<u8>,
        mut before_ack: impl FnMut(&mut Self, &[u8]),
    ) -> Frame {
        let deadline = Instant::now() + EXPECTED_WITHIN;
        loop {
            let frame = self.frame();
            assert!(Instant::now() < deadline, "the exit never came");
            match frame.kind {
                FrameKind::Stdout => {
                    output.extend_from_slice(&frame.payload);
                    before_ack(self, output);
                    self.send(
                        FrameKind::StdoutAck,
                        json!({ "ackSequence": frame.sequence }),
                    );
                }
                FrameKind::Exit => {
                    assert!(frame.payload.is_empty(), "Claude's stderr reached its host");
                    return frame;
                }
                _ => {}
            }
        }
    }

    /// Waits until the relay has reaped Claude.
    fn wait_for_claudes_end(&self) {
        wait_until("Claude's end", || !process_exists(self.claude));
    }

    fn completion(self) -> RelayCompletion {
        self.relay.join().unwrap().unwrap()
    }
}

/// A process Claude started that outlives it. It ends with its test.
struct Leftover(libc::pid_t);

impl Leftover {
    /// The process a child script started last, once `LEFTOVER_STARTED`
    /// has named it.
    fn of(session: &LiveSession) -> Self {
        let named = session.root.path().join("leftover");
        wait_until("the leftover process", || named.exists());
        Self(fs::read_to_string(named).unwrap().trim().parse().unwrap())
    }
}

impl Drop for Leftover {
    fn drop(&mut self) {
        // SAFETY: the test started this process, and it runs until here.
        unsafe { libc::kill(self.0, libc::SIGKILL) };
    }
}

const LEFTOVER_STARTED: &str = "echo $! >leftover.new; mv leftover.new leftover";

/// Runs one relay session against a real `/bin/sh` child. `host` acts for
/// the SDK host after Ready; the session's completion is returned once
/// the relay reports Exit.
fn relay_session(child_script: &str, host: impl FnOnce(&mut UnixStream)) -> RelayCompletion {
    let mut session = LiveSession::start(child_script);
    host(&mut session.host);
    session.output_until_exit(&mut Vec::new(), |_, _| {});
    session.completion()
}

#[test]
fn the_exit_diagnostic_keeps_claudes_status_and_last_stderr_lines_without_secrets() {
    let completion = relay_session(
        "printf 'starting\\nAuthorization: Bearer a1b2c3d4e5f6g7h8\\nANTHROPIC_API_KEY=sk-ant-a1B2c3D4e5F6g7H8i9J0k1L2\\nkey \\033[1msk-ant-b1C2d3E4f5G6h7I8j9K0l1M2\\033[0m\\nfatal: \\033[31mgone\\033[0m\\n' >&2\nexit 0",
        |_| {},
    );
    let diagnostic = completion.exit_diagnostic();
    assert_eq!(diagnostic.exit_code, Some(0));
    assert_eq!(diagnostic.signal, None);
    assert_eq!(
        diagnostic.stderr_tail,
        "starting\nAuthorization: Bearer [redacted]\nANTHROPIC_API_KEY=[redacted]\nkey [redacted]\nfatal: gone"
    );
    assert!(!diagnostic.stderr_truncated);
}

#[test]
fn the_exit_diagnostic_names_the_signal_and_keeps_only_whole_lines_of_a_cut_tail() {
    let completion = relay_session(
        "awk 'BEGIN { for (i = 1; i <= 2000; i++) printf \"line %d of a long stderr\\n\", i > \"/dev/stderr\" }'\nkill -9 $$",
        |_| {},
    );
    let diagnostic = completion.exit_diagnostic();
    assert_eq!(diagnostic.exit_code, None);
    assert_eq!(diagnostic.signal.as_deref(), Some("SIGKILL"));
    assert!(diagnostic.stderr_truncated);
    let lines = diagnostic.stderr_tail.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 32);
    assert_eq!(lines[0], "line 1969 of a long stderr");
    assert_eq!(lines[31], "line 2000 of a long stderr");
}

#[test]
fn a_child_that_exits_cleanly_on_its_own_is_not_a_normal_relay_end() {
    let completion = relay_session("exit 0", |_| {});
    assert_eq!(completion.stop, None);
    assert_eq!(completion.exit_code(), UNREQUESTED_CLEAN_EXIT_STATUS);
}

#[test]
fn a_child_killed_outside_the_host_reports_its_signal() {
    let completion = relay_session("kill -9 $$", |_| {});
    assert_eq!(completion.stop, None);
    assert_eq!(completion.exit_code(), 128 + libc::SIGKILL);
}

#[test]
fn a_child_that_ends_after_its_host_closes_input_is_a_normal_relay_end() {
    let completion = relay_session("read line\nexit 3", |host| {
        host.write_all(
            &Frame::encode(FrameKind::StdinEof, 2, &identity(), Map::new(), &[]).unwrap(),
        )
        .unwrap();
    });
    assert_eq!(completion.stop, requested(StopRequest::InputClosed));
    assert_eq!(completion.status.code(), Some(3));
    assert_eq!(completion.exit_code(), 0);
}

#[test]
fn a_child_its_host_stops_on_a_host_failure_leaves_the_failure_status() {
    let completion = relay_session("read line\nexit 0", |host| {
        host.write_all(
            &Frame::encode(
                FrameKind::StdinEof,
                2,
                &identity(),
                metadata_map(json!({ "failure": "sdk_stream_failed:result_without_turn" })),
                &[],
            )
            .unwrap(),
        )
        .unwrap();
    });
    assert_eq!(
        completion.stop,
        failed(
            StopRequest::InputClosed,
            "sdk_stream_failed:result_without_turn"
        )
    );
    assert_eq!(completion.status.code(), Some(0));
    assert_eq!(completion.exit_code(), HOST_FAILURE_EXIT_STATUS);
}

#[test]
fn the_host_hears_of_claudes_exit_while_a_process_it_started_keeps_its_output_open() {
    for (shared, elsewhere, write_to) in [
        ("stdout", "2>/dev/null", ""),
        ("stderr", ">/dev/null", ">&2"),
    ] {
        // The leftover writes more than a pipe holds, and says so only if
        // every byte was taken.
        let mut session = LiveSession::start(&format!(
            "mkfifo gate\n\
             sh -c 'read go <gate; head -c 200000 /dev/zero {write_to} && : >written; \
             exec sleep 600' </dev/null {elsewhere} &\n\
             {LEFTOVER_STARTED}\n\
             printf 'last words'\nprintf 'last error' >&2\nexit 3"
        ));
        let leftover = Leftover::of(&session);
        let mut output = Vec::new();
        let exit = session.output_until_exit(&mut output, |_, _| {});
        assert_eq!(output, b"last words", "shared {shared}");
        assert_eq!(exit.metadata["code"], 3, "shared {shared}");
        assert!(
            matches!(
                session.from_relay.recv_timeout(EXPECTED_WITHIN),
                Ok(HostEvent::Closed)
            ),
            "the relay is done with its host after Exit"
        );

        assert!(process_exists(leftover.0), "shared {shared}");
        fs::write(session.root.path().join("gate"), "go\n").unwrap();
        let written = session.root.path().join("written");
        wait_until("the leftover's whole write", || written.exists());
        assert!(process_exists(leftover.0), "shared {shared}");
        assert!(
            !session.relay.is_finished(),
            "the relay's end would end what runs in its Hmux session"
        );

        drop(leftover);
        let completion = session.completion();
        assert_eq!(completion.status.code(), Some(3));
        assert_eq!(
            completion.stderr.bytes, b"last error",
            "what the leftover wrote is not Claude's last error"
        );
    }
}

#[test]
fn a_process_that_never_stops_writing_does_not_hold_claudes_exit_back() {
    for to in ["2>/dev/null", ">&2"] {
        let mut session = LiveSession::start(&format!(
            "yes leftover </dev/null {to} &\n{LEFTOVER_STARTED}\nprintf 'last words'\nexit 0"
        ));
        let leftover = Leftover::of(&session);
        let mut output = Vec::new();
        session.output_until_exit(&mut output, |_, _| {});
        assert!(
            output.windows(10).any(|bytes| bytes == b"last words"),
            "yes {to}"
        );
        assert!(process_exists(leftover.0), "yes {to}");
        drop(leftover);
        session.completion();
    }
}

#[test]
fn a_slow_host_gets_every_byte_claude_wrote_and_none_written_after_its_exit() {
    let mut session = LiveSession::start(&format!(
        "mkfifo gate\n\
         sh -c 'read go <gate; echo leftover && : >written; exec sleep 600' \
         </dev/null 2>/dev/null &\n\
         {LEFTOVER_STARTED}\n\
         printf 'first'\nhead -c 12000 /dev/zero\nprintf 'last'"
    ));
    let leftover = Leftover::of(&session);
    let mut output = Vec::new();
    let mut held = false;
    session.output_until_exit(&mut output, |session, _| {
        if std::mem::replace(&mut held, true) {
            return;
        }
        session.wait_for_claudes_end();
        // The relay answers this only after it took note of the exit it
        // reaped, and signals nobody.
        session.send(FrameKind::Signal, json!({ "signal": "SIGTERM" }));
        assert_eq!(session.frame().kind, FrameKind::SignalAck);
        fs::write(session.root.path().join("gate"), "go\n").unwrap();
        let written = session.root.path().join("written");
        wait_until("the leftover's write", || written.exists());
    });
    let expected = [&b"first"[..], &[0; 12000], b"last"].concat();
    assert!(output == expected, "{} bytes arrived", output.len());
    drop(leftover);
    assert_eq!(session.completion().stop, None);
}

#[test]
fn a_claude_that_writes_a_lot_and_exits_at_once_reaches_a_slow_host_whole() {
    const LINES: usize = 125_000;
    let mut session = LiveSession::start(&format!(
        "awk 'BEGIN {{ for (i = 1; i <= {LINES}; i++) printf \"%07d\\n\", i }}'"
    ));
    let mut output = Vec::new();
    session.output_until_exit(&mut output, |session, arrived| {
        // What is left fits in the pipe, so Claude ends before its host
        // takes any of it.
        if LINES * 8 - arrived.len() <= 8 * 1024 {
            session.wait_for_claudes_end();
        }
    });
    let expected = (1..=LINES).fold(String::new(), |mut lines, line| {
        use std::fmt::Write;
        writeln!(lines, "{line:07}").unwrap();
        lines
    });
    assert!(
        output == expected.as_bytes(),
        "{} bytes arrived",
        output.len()
    );
    session.completion();
}

#[test]
fn relay_passes_its_own_host_service_launch_socket_to_claude_and_blocks_foreign_ones() {
    let make_spec = || -> LaunchSpecification {
        serde_json::from_value(json!({
            "command": "/usr/bin/true",
            "commandIdentity": {
                "changedNanoseconds": "0",
                "changedSeconds": "0",
                "device": "0",
                "inode": "0",
                "modifiedNanoseconds": "0",
                "modifiedSeconds": "0",
                "sha256": format!("sha256:{}", "0".repeat(64)),
                "size": "0",
            },
            "args": [],
            "cwd": "/tmp",
            "env": {
                hmux_runtime_contract::HMUX_SERVICE_LAUNCH_SOCKET_ENV: "/foreign/svc.sock",
            },
        }))
        .unwrap()
    };
    let key = std::ffi::OsStr::new(hmux_runtime_contract::HMUX_SERVICE_LAUNCH_SOCKET_ENV);

    let forwarded = make_spec().build_command(Some(std::ffi::OsStr::new("/own/host-svc.sock")));
    assert_eq!(
        forwarded.get_envs().find(|(k, _)| *k == key),
        Some((key, Some(std::ffi::OsStr::new("/own/host-svc.sock"))))
    );

    let stripped = make_spec().build_command(None);
    assert!(
        matches!(
            stripped.get_envs().find(|(k, _)| *k == key),
            None | Some((_, None))
        ),
        "foreign HMUX_SERVICE_LAUNCH_SOCKET must never pass through when relay has none"
    );
}
