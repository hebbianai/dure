use super::HANG_DEADLINE;
use crate::fixture_executable::write_fixture_executable;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::net::unix::pipe;
use tokio::time::timeout;

/// The worker announces itself, then waits for the test to close its input.
/// Only a survivor can reply. A killed worker leaves EOF even as a zombie.
pub(crate) struct Worker {
    release: pipe::Sender,
    status: BufReader<pipe::Receiver>,
    // Hold the opposite ends open until the shell has opened both FIFOs.
    ends: (pipe::Receiver, pipe::Sender),
}

impl Worker {
    pub(crate) fn fixture(program: &Path, script: &str) -> Self {
        let root = program.parent().unwrap();
        let release = root.join("release");
        let status = root.join("status");
        assert!(
            std::process::Command::new("mkfifo")
                .args([&release, &status])
                .status()
                .unwrap()
                .success()
        );
        write_fixture_executable(
            program,
            format!(
                r#"#!/bin/sh
dir=${{0%/*}}
worker() {{
    # Keep stdout open and silent for the real response reader.
    exec /bin/sh -c 'echo $$ >&3; read -r line || printf survived >&3' <"$dir/release" 3>"$dir/status"
}}
{script}
"#
            ),
        );
        let pipes = pipe::OpenOptions::new();
        let reader = pipes.open_receiver(&release).unwrap();
        let status_reader = pipes.open_receiver(&status).unwrap();
        Self {
            release: pipes.open_sender(release).unwrap(),
            status: BufReader::new(status_reader),
            ends: (reader, pipes.open_sender(status).unwrap()),
        }
    }

    pub(crate) async fn ready(&mut self) -> u32 {
        let mut pid = String::new();
        timeout(HANG_DEADLINE, self.status.read_line(&mut pid))
            .await
            .expect("fixture worker did not start")
            .unwrap();
        pid.trim().parse().unwrap()
    }

    // Bound the operation too. If its timeout breaks, unwinding drops
    // the release pipe so the worker can still finish.
    pub(crate) async fn wait<T>(operation: impl Future<Output = T>) -> T {
        timeout(HANG_DEADLINE, operation)
            .await
            .expect("operation hung after its deadline")
    }

    pub(crate) async fn assert_stopped(mut self, pid: u32) {
        // Snapshot before releasing a survivor. The PID is only diagnostic.
        #[cfg(target_os = "linux")]
        let state = linux_state(pid);
        #[cfg(not(target_os = "linux"))]
        let state = "";
        drop(self.ends);
        drop(self.release);
        let reply = timeout(Duration::from_secs(2), self.status.read(&mut [0])).await;
        assert!(
            matches!(reply, Ok(Ok(0))),
            "expected EOF from timed-out worker {pid}, got {reply:?}. {state}"
        );
    }
}

#[cfg(target_os = "linux")]
fn linux_state(pid: u32) -> String {
    const PF_EXITING: u64 = 0x4;
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).map(|status| {
        let pending = status
            .lines()
            .filter_map(|line| {
                line.strip_prefix("SigPnd:")
                    .or_else(|| line.strip_prefix("ShdPnd:"))
            })
            .filter_map(|mask| u64::from_str_radix(mask.trim(), 16).ok())
            .any(|mask| mask & (1 << (libc::SIGKILL - 1)) != 0);
        format!("SIGKILL pending={pending}")
    });
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).map(|stat| {
        let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
        let state = fields.next()?;
        let group = fields.nth(1)?;
        let flags = fields.nth(3)?.parse::<u64>().ok()?;
        Some(format!(
            "state={state} group={group} PF_EXITING={}",
            flags & PF_EXITING != 0
        ))
    });
    format!("stat={stat:?} status={status:?}")
}
