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
