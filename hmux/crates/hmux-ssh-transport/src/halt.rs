//! A one-way stop signal an async task can wait on from any thread.

use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::Notify;

#[derive(Debug, Default)]
pub(crate) struct Halt {
    halted: AtomicBool,
    notify: Notify,
}

impl Halt {
    /// Stops every waiter, present and future.
    pub(crate) fn halt(&self) {
        self.halted.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub(crate) fn is_halted(&self) -> bool {
        self.halted.load(Ordering::SeqCst)
    }

    /// Returns once [`Halt::halt`] has been called, including before this.
    pub(crate) async fn halted(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            // Registered before the flag is read, so a halt between the two
            // still wakes this waiter.
            notified.as_mut().enable();
            if self.is_halted() {
                return;
            }
            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn a_waiter_returns_for_a_halt_before_or_while_it_waits() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let early = Halt::default();
        early.halt();
        runtime.block_on(early.halted());

        let late = Arc::new(Halt::default());
        let halter = Arc::clone(&late);
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            halter.halt();
        });
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), late.halted())
                .await
                .expect("the halt wakes the waiter");
        });
        thread.join().unwrap();
    }
}
