//! Only queries polled by the operation under test count. A spawned route
//! may wait on the very same lock in the background.
use std::cell::RefCell;
use std::future::poll_fn;
use std::panic::Location;
use std::time::Duration;

use tokio::sync::{Mutex, MutexGuard, oneshot};

pub(crate) static HMUX_TEST_QUERY_LOCK: QueryLock = QueryLock(Mutex::const_new(()));

pub(crate) struct QueryLock(Mutex<()>);

tokio::task_local! {
    pub(crate) static QUERY_TIMEOUT: Duration;
    static QUERIES: RefCell<Vec<(&'static Location<'static>, oneshot::Sender<()>)>>;
}

impl QueryLock {
    #[track_caller]
    pub(crate) fn lock(&self) -> impl Future<Output = MutexGuard<'_, ()>> {
        let caller = Location::caller();
        async move {
            // Cancelling a bounded read drops its receiver even though the
            // Host remains blocked.
            let _waiting = QUERIES.try_with(|queries| {
                let (sender, receiver) = oneshot::channel();
                queries.borrow_mut().push((caller, sender));
                receiver
            });
            self.0.lock().await
        }
    }

    pub(crate) async fn while_blocked<T>(
        &self,
        expected: usize,
        budget: Duration,
        message: &str,
        operation: impl Future<Output = T>,
    ) -> T {
        let blocked = self.lock().await;
        let mut operation = std::pin::pin!(operation);
        let result = QUERIES
            .scope(RefCell::default(), async {
                if expected != 0 {
                    // Keep virtual time still while SQLite works on its own threads.
                    tokio::time::pause();
                    let started = std::time::Instant::now();
                    while QUERIES.with(|queries| queries.borrow().len()) < expected {
                        assert!(
                            futures_util::poll!(&mut operation).is_pending(),
                            "expected {expected} blocked Host queries"
                        );
                        assert!(
                            started.elapsed() < super::HANG_DEADLINE,
                            "{message}: expected {expected} blocked Host queries"
                        );
                        tokio::task::yield_now().await;
                    }
                    // With every query pending, let just one virtual budget expire.
                    tokio::time::sleep(budget).await;
                    tokio::time::resume();
                }
                poll_fn(|cx| {
                    let result = operation.as_mut().poll(cx);
                    QUERIES.with(|queries| {
                        for (index, (caller, wait)) in queries.borrow().iter().enumerate() {
                            assert!(
                                index < expected && wait.is_closed(),
                                "{message}: blocked on HMUX_TEST_QUERY_LOCK at {caller}"
                            );
                        }
                    });
                    result
                })
                .await
            })
            .await;
        drop(blocked);
        result
    }
}

#[cfg(unix)]
pub(crate) mod blocked_worker {
    use crate::fixture_executable::write_fixture_executable;
    use crate::workflow_tests::HANG_DEADLINE;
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
}

#[cfg(unix)]
mod process_group_tests {
    use super::{QUERY_TIMEOUT, blocked_worker::Worker};
    use crate::workflow_tests::{HANG_DEADLINE, clock_advances};
    use crate::{
        HmuxSessionInspectionFailure, HmuxStopFence, query_hmux_with_lifecycle,
        resolve_hmux_toolchain_identity,
    };

    /// Timing out an Hmux query must also stop its discovery worker (#4912).
    #[tokio::test]
    async fn hmux_query_timeout_kills_grandchild_process_group() {
        let directory = tempfile::tempdir().unwrap();
        let fake_hmux = directory.path().join("fake-hmux");
        let mut worker = Worker::fixture(&fake_hmux, "worker &\nwait");
        let identity =
            resolve_hmux_toolchain_identity(&fake_hmux, &fake_hmux, directory.path()).unwrap();
        let fence = HmuxStopFence {
            runner_principal: "p".into(),
            runner_instance: "i".into(),
            channel_epoch: "1".into(),
            host_instance_id: "h".into(),
            terminal_epoch: "t".into(),
        };
        // Once the worker answers, expire the query on the virtual clock.
        let query = QUERY_TIMEOUT.scope(
            HANG_DEADLINE,
            query_hmux_with_lifecycle(&identity, "s1", "w1", &fence, false),
        );
        tokio::pin!(query);
        let pid = tokio::select! {
            _ = &mut query => panic!("query ended before the discovery worker was ready"),
            pid = worker.ready() => pid,
        };
        clock_advances(HANG_DEADLINE).await;
        assert!(matches!(
            Worker::wait(query).await,
            Err(HmuxSessionInspectionFailure::DescriptorTimeout)
        ));
        worker.assert_stopped(pid).await;
    }
}
