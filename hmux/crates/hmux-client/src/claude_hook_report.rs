//! The Host broker decides a Claude Code hook event (#1277).
//!
//! Claude's hook hands each event to the managed runtime's state-report
//! broker as Claude delivered it. The broker decides what the event reports
//! with the provider-owned rules (`dure-provider-hooks`) and delivers it to
//! the exact Host generation, so one owner decides Claude's state on every
//! platform, whether or not the desktop app runs. The hook of a question then
//! goes on as the broker that waits for the person's answers (#2359).

use crate::runtime_broker::RuntimeBroker;
use crate::{AgentStateReportOutcome, ClientError, SessionFence};
use hmux_runtime_contract::{
    ClaudeHookObservation, MANAGED_AGENT_STATE_REPORT_BROKER_SUBCOMMAND,
    ManagedAgentStateReportBrokerResponse, ManagedAgentStateReportRequest,
};
#[cfg(unix)]
use hmux_runtime_contract::{
    MANAGED_QUESTION_WAIT_BROKER_SUBCOMMAND, ManagedQuestionWaitRequest, write_json_frame,
};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

/// Small reap floor after a valid response has already arrived so a report the
/// Host applied right at the deadline is not falsely discarded as a timeout.
const FINALIZE_REAP_FLOOR: Duration = Duration::from_millis(100);

/// Reports Claude hook events through one `hmux-runtime`.
#[derive(Clone, Debug)]
pub struct ManagedClaudeHookReporter {
    runtime_executable: PathBuf,
    runtime_working_directory: PathBuf,
    discovery_root: Option<PathBuf>,
}

/// What the Host made of one event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeHookReceipt {
    pub outcome: AgentStateReportOutcome,
    /// The conversation the report named, when it named one.
    pub reported_conversation_id: Option<String>,
}

impl ManagedClaudeHookReporter {
    #[must_use]
    pub fn new(
        runtime_executable: impl Into<PathBuf>,
        runtime_working_directory: impl Into<PathBuf>,
    ) -> Self {
        Self {
            runtime_executable: runtime_executable.into(),
            runtime_working_directory: runtime_working_directory.into(),
            discovery_root: None,
        }
    }

    #[must_use]
    pub fn with_discovery_root(mut self, discovery_root: impl Into<PathBuf>) -> Self {
        self.discovery_root = Some(discovery_root.into());
        self
    }

    /// Hand `event` to the broker for the session `expected_fence` names.
    /// `source_sequence` is the event's place in the source order, captured
    /// before the hook read it; `announced_by_process` is the Claude process
    /// that ran the hook, when the hook knows it.
    pub fn report(
        &self,
        expected_fence: SessionFence,
        event: serde_json::Value,
        source_sequence: u64,
        announced_by_process: Option<u32>,
    ) -> Result<ClaudeHookReceipt, ClientError> {
        self.report_with_deadline(
            expected_fence,
            event,
            source_sequence,
            announced_by_process,
            None,
        )
    }

    /// Bounded variant of [`Self::report`]: kills and reaps the `hmux-runtime`
    /// broker child if it does not answer and exit before `deadline`.
    pub fn report_before(
        &self,
        expected_fence: SessionFence,
        event: serde_json::Value,
        source_sequence: u64,
        announced_by_process: Option<u32>,
        deadline: Instant,
    ) -> Result<ClaudeHookReceipt, ClientError> {
        self.report_with_deadline(
            expected_fence,
            event,
            source_sequence,
            announced_by_process,
            Some(deadline),
        )
    }

    fn report_with_deadline(
        &self,
        expected_fence: SessionFence,
        event: serde_json::Value,
        source_sequence: u64,
        announced_by_process: Option<u32>,
        deadline: Option<Instant>,
    ) -> Result<ClaudeHookReceipt, ClientError> {
        if deadline.is_some_and(|limit| Instant::now() >= limit) {
            return Err(ClientError::Io {
                operation: "runtime broker",
                source: std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "managed Claude hook report deadline expired before starting runtime",
                ),
            });
        }
        let mut command = self.broker(MANAGED_AGENT_STATE_REPORT_BROKER_SUBCOMMAND)?;
        let request = ManagedAgentStateReportRequest::claude_hook(
            expected_fence,
            ClaudeHookObservation {
                event,
                source_sequence,
            },
            announced_by_process,
        )
        .map_err(|error| {
            ClientError::transport("hmux_claude_hook_report_invalid", error.to_string())
        })?;
        let mut broker = RuntimeBroker::<ManagedAgentStateReportBrokerResponse>::spawn(
            &mut command,
            "managed Claude hook report",
            "hmux_managed_runtime_failed",
        )?;
        match deadline {
            Some(limit) => broker.write_and_close_before(&request, limit)?,
            None => {
                broker.write(&request)?;
                broker.close_input();
            }
        }
        let response = match deadline {
            Some(limit) => broker.read_response_before(limit)?,
            None => broker.read_response()?,
        };
        match deadline {
            Some(limit) => broker.finish_before(limit.max(Instant::now() + FINALIZE_REAP_FLOOR))?,
            None => broker.finish()?,
        }
        match response.outcome() {
            Ok(outcome) => Ok(ClaudeHookReceipt {
                outcome: outcome.into(),
                reported_conversation_id: response.reported_conversation_id().map(str::to_owned),
            }),
            Err(failure) => Err(ClientError::transport(
                "hmux_claude_hook_report_refused",
                format!("{}: {}", failure.code, failure.message),
            )),
        }
    }

    /// Best effort only. Claude must be able to consume PreCompact's own
    /// output even if the broker never reads its input or replies.
    pub fn report_pre_compact(
        &self,
        expected_fence: SessionFence,
        event: serde_json::Value,
        source_sequence: u64,
    ) {
        use std::{io::Write, process::Stdio};
        let Ok(request) = ManagedAgentStateReportRequest::claude_hook(
            expected_fence,
            ClaudeHookObservation {
                event,
                source_sequence,
            },
            None,
        ) else {
            return;
        };
        let mut frame = Vec::new();
        if hmux_runtime_contract::write_json_frame(&mut frame, &request).is_err()
            || frame.len() > 4096
        {
            return;
        }
        let Ok(mut command) = self.broker(MANAGED_AGENT_STATE_REPORT_BROKER_SUBCOMMAND) else {
            return;
        };
        // A single small frame fits an empty pipe. Neither output stream
        // nor the lifetime of the broker belongs to the exiting hook.
        if let Ok(mut child) = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut input) = child.stdin.take() {
                let _ = input.write_all(&frame);
            }
            let _ = child.try_wait();
        }
    }

    /// Replaces this process, the hook of a reported question, with the
    /// broker that waits for the person's answers and prints the hook's output
    /// for Claude. So one process waits, and Claude is the parent it follows.
    /// `source_sequence` is the one of exactly that report. Returns only when
    /// the broker could not take over.
    #[cfg(unix)]
    #[must_use]
    pub fn become_question_wait(
        &self,
        expected_fence: SessionFence,
        event: serde_json::Value,
        source_sequence: u64,
    ) -> ClientError {
        let hook = ClaudeHookObservation {
            event,
            source_sequence,
        };
        let command = ManagedQuestionWaitRequest::claude_hook(expected_fence, hook)
            .map_err(|error| runtime_error(&error.to_string()))
            .and_then(|request| {
                let mut command = self.broker(MANAGED_QUESTION_WAIT_BROKER_SUBCOMMAND)?;
                let input = held_input(&request)
                    .map_err(|error| runtime_error(&format!("could not hand over: {error}")))?;
                command.stdin(input);
                Ok(command)
            });
        match command {
            Ok(mut command) => {
                let error = std::os::unix::process::CommandExt::exec(&mut command);
                runtime_error(&format!("could not become the question wait: {error}"))
            }
            Err(error) => error,
        }
    }

    fn broker(&self, subcommand: &str) -> Result<Command, ClientError> {
        if !self.runtime_executable.is_absolute() {
            return Err(runtime_error("managed Hmux runtime path must be absolute"));
        }
        if !self.runtime_working_directory.is_absolute() || !self.runtime_working_directory.is_dir()
        {
            return Err(runtime_error(
                "managed Hmux runtime working directory must be an existing absolute directory",
            ));
        }
        let mut command = Command::new(&self.runtime_executable);
        command
            .arg("--no-autostart")
            .arg(subcommand)
            .current_dir(&self.runtime_working_directory);
        if let Some(discovery_root) = &self.discovery_root {
            command.env(crate::DISCOVERY_ROOT_ENV, discovery_root);
        }
        Ok(command)
    }
}

/// A standard input that holds the whole of `request`, because nobody is left
/// to write it once this process is replaced. Fails, rather than waits, if
/// the system takes less than all of it.
#[cfg(unix)]
fn held_input(request: &ManagedQuestionWaitRequest) -> std::io::Result<std::process::Stdio> {
    use std::fs::File;
    use std::io::Error;
    use std::os::fd::{AsRawFd, FromRawFd};

    let mut pair = [-1; 2];
    // SAFETY: pipe initializes both slots on success.
    if unsafe { libc::pipe(pair.as_mut_ptr()) } != 0 {
        return Err(Error::last_os_error());
    }
    // SAFETY: each new descriptor is owned by exactly one File.
    let (reader, mut writer) = unsafe { (File::from_raw_fd(pair[0]), File::from_raw_fd(pair[1])) };
    // SAFETY: the descriptor is the new pipe's write end.
    if unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
        return Err(Error::last_os_error());
    }
    write_json_frame(&mut writer, request).map_err(Error::other)?;
    // A clone closes on exec, and the broker has it as its input alone.
    reader.try_clone().map(Into::into)
}

fn runtime_error(message: &str) -> ClientError {
    ClientError::transport("hmux_managed_runtime_failed", message.to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;

    fn unix_process_alive(pid: u32) -> bool {
        let Ok(raw) = i32::try_from(pid) else {
            return false;
        };
        if raw <= 0 {
            return false;
        }
        // SAFETY: signal 0 only probes process existence.
        if unsafe { libc::kill(raw, 0) } != 0 {
            return false;
        }
        #[cfg(target_os = "linux")]
        if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat"))
            && let Some(end) = stat.rfind(')')
            && stat.as_bytes().get(end + 2) == Some(&b'Z')
        {
            return false;
        }
        true
    }

    struct KillOnDrop(u32);

    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            if let Ok(raw) = i32::try_from(self.0)
                && raw > 0
            {
                // SAFETY: best-effort cleanup of fixture process.
                unsafe {
                    libc::kill(raw, libc::SIGKILL);
                }
            }
        }
    }

    #[test]
    fn report_before_kills_silent_runtime_child_at_deadline() {
        let temp = tempfile::tempdir().unwrap();
        let runtime = temp.path().join("fake-hmux-runtime");
        let pid_file = temp.path().join("runtime.pid");
        let pid_tmp = temp.path().join("runtime.pid.tmp");
        crate::fixture_executable::write_fixture_executable(
            &runtime,
            format!(
                r#"#!/usr/bin/env python3
import os, sys, time
size = int.from_bytes(sys.stdin.buffer.read(4), "big")
sys.stdin.buffer.read(size)
with open({tmp}, "w") as f:
    f.write(str(os.getpid()))
os.replace({tmp}, {pid})
time.sleep(30)
"#,
                tmp = serde_json::to_string(&pid_tmp).unwrap(),
                pid = serde_json::to_string(&pid_file).unwrap(),
            ),
        );
        let fence = SessionFence {
            workspace_id: "w1".into(),
            session_id: "s1".into(),
            runner_principal: "p1".into(),
            runner_instance: "i1".into(),
            channel_epoch: 1,
            host_instance_id: "h1".into(),
            terminal_epoch: "t1".into(),
        };
        let reporter = ManagedClaudeHookReporter::new(&runtime, temp.path());
        let deadline = Instant::now() + Duration::from_secs(2);
        let err = reporter
            .report_before(
                fence,
                serde_json::json!({ "hook_event_name": "Stop", "session_id": "c1" }),
                1,
                None,
                deadline,
            )
            .unwrap_err();
        assert!(err.missed_deadline(), "{err:?}");
        let wait_until = Instant::now() + Duration::from_secs(2);
        while !pid_file.exists() && Instant::now() < wait_until {
            std::thread::sleep(Duration::from_millis(20));
        }
        let pid: u32 = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let _guard = KillOnDrop(pid);
        assert!(
            !unix_process_alive(pid),
            "report_before returned while runtime pid {pid} was still alive"
        );
    }

    #[test]
    fn report_before_with_expired_deadline_spawns_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join("spawned");
        let runtime = temp.path().join("fake-hmux-runtime");
        crate::fixture_executable::write_fixture_executable(
            &runtime,
            format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
        );
        let fence = SessionFence {
            workspace_id: "w1".into(),
            session_id: "s1".into(),
            runner_principal: "p1".into(),
            runner_instance: "i1".into(),
            channel_epoch: 1,
            host_instance_id: "h1".into(),
            terminal_epoch: "t1".into(),
        };
        let reporter = ManagedClaudeHookReporter::new(&runtime, temp.path());
        let err = reporter
            .report_before(
                fence,
                serde_json::json!({ "hook_event_name": "Stop", "session_id": "c1" }),
                1,
                None,
                Instant::now(),
            )
            .unwrap_err();
        assert!(err.missed_deadline(), "{err:?}");
        assert!(
            !marker.exists(),
            "expired deadline should not spawn runtime"
        );
    }
}
