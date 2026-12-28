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
mod process_group_tests {
    use super::QUERY_TIMEOUT;
    use crate::fixture_executable::write_fixture_executable;
    use crate::{
        HmuxSessionInspectionFailure, HmuxStopFence, HmuxToolchainIdentity, query_hmux_with_lifecycle,
    };
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::os::unix::fs::MetadataExt;
    use std::time::{Duration, Instant, UNIX_EPOCH};

    fn unix_process_alive(pid: u32) -> bool {
        let Ok(raw) = i32::try_from(pid) else {
            return false;
        };
        if raw <= 0 {
            return false;
        }
        // SAFETY: kill with signal 0 only checks process existence.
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
                // SAFETY: best-effort cleanup of fixture descendant.
                unsafe {
                    libc::kill(raw, libc::SIGKILL);
                }
            }
        }
    }

    /// Timing out an `hmux` query must tear down `hmux` AND its child discovery
    /// worker process group rather than leaving the descendant orphaned (#4912).
    #[tokio::test]
    async fn hmux_query_timeout_kills_grandchild_process_group() {
        let directory = tempfile::tempdir().unwrap();
        let discovery = directory.path().join("discovery");
        fs::create_dir_all(&discovery).unwrap();
        let fake_hmux = directory.path().join("fake-hmux");
        let gc_pid_file = directory.path().join("gc.pid");
        let gc_pid_tmp = directory.path().join("gc.pid.tmp");
        write_fixture_executable(
            &fake_hmux,
            format!(
                r#"#!/usr/bin/env python3
import os, subprocess, sys, time
gc = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(30)"])
with open({tmp}, "w") as f:
    f.write(str(gc.pid))
os.replace({tmp}, {pid})
time.sleep(30)
"#,
                tmp = serde_json::to_string(&gc_pid_tmp).unwrap(),
                pid = serde_json::to_string(&gc_pid_file).unwrap(),
            ),
        );
        let bytes = fs::read(&fake_hmux).unwrap();
        let sha256 = format!("{:x}", Sha256::digest(&bytes));
        let meta = fs::metadata(&fake_hmux).unwrap();
        let modified = meta.modified().unwrap().duration_since(UNIX_EPOCH).unwrap();
        let disc_meta = fs::metadata(&discovery).unwrap();
        let identity = HmuxToolchainIdentity {
            executable_path: fake_hmux.to_string_lossy().into_owned(),
            executable_device: meta.dev().to_string(),
            executable_inode: meta.ino().to_string(),
            executable_size: meta.len().to_string(),
            executable_modified: format!("{}:{}", modified.as_secs(), modified.subsec_nanos()),
            executable_sha256: sha256.clone(),
            runtime_executable_path: fake_hmux.to_string_lossy().into_owned(),
            runtime_executable_device: meta.dev().to_string(),
            runtime_executable_inode: meta.ino().to_string(),
            runtime_executable_size: meta.len().to_string(),
            runtime_executable_modified: format!(
                "{}:{}",
                modified.as_secs(),
                modified.subsec_nanos()
            ),
            runtime_executable_sha256: sha256,
            discovery_root: discovery.to_string_lossy().into_owned(),
            discovery_device: disc_meta.dev().to_string(),
            discovery_inode: disc_meta.ino().to_string(),
        };
        let fence = HmuxStopFence {
            runner_principal: "p".into(),
            runner_instance: "i".into(),
            channel_epoch: 1,
            host_instance_id: "h".into(),
            terminal_epoch: "t".into(),
        };
        let outcome = QUERY_TIMEOUT
            .scope(
                Duration::from_millis(800),
                query_hmux_with_lifecycle(&identity, "s1", "w1", &fence, false),
            )
            .await;
        assert_eq!(outcome, Err(HmuxSessionInspectionFailure::DescriptorTimeout));
        let wait_until = Instant::now() + Duration::from_secs(2);
        while !gc_pid_file.exists() && Instant::now() < wait_until {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let gc_pid: u32 = fs::read_to_string(&gc_pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let _guard = KillOnDrop(gc_pid);
        let exit_deadline = Instant::now() + Duration::from_secs(2);
        while unix_process_alive(gc_pid) && Instant::now() < exit_deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            !unix_process_alive(gc_pid),
            "timed-out hmux query left grandchild pid {gc_pid} alive"
        );
    }
}
