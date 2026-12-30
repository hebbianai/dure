//! Only queries polled by the operation under test count. A spawned route
//! may wait on the very same lock in the background.
use std::cell::RefCell;
use std::future::poll_fn;
use std::panic::Location;
use std::time::Duration;

use tokio::sync::{Mutex, MutexGuard, oneshot};

#[cfg(unix)]
use super::HANG_DEADLINE;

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
pub(crate) mod blocked_worker;

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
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
