//! Serialize one terminal generation through the receipt check, Enter
//! and the Host's guarded wait for the provider to take the queue key.
use super::*;
use std::collections::BTreeMap;
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::time::Instant;

#[derive(Default)]
pub(in crate::interaction_wake) struct Inputs {
    sessions: std::sync::Mutex<BTreeMap<SessionWatchKey, Arc<Mutex<Pace>>>>,
}

#[derive(Default)]
pub(in crate::interaction_wake) struct Pace {
    last: Option<Instant>,
}

impl Inputs {
    pub(in crate::interaction_wake) async fn acquire(
        &self,
        session: &WorkflowSessionGenerationV1,
    ) -> Option<OwnedMutexGuard<Pace>> {
        if !queues(&session.provider_id) {
            return None;
        }
        let slot = {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            sessions.retain(|_, slot| {
                Arc::strong_count(slot) > 1
                    || slot.try_lock().is_ok_and(|pace| {
                        pace.last.is_some_and(|last| {
                            last.elapsed() < Duration::from_millis(CHECK_WINDOW_MS as u64)
                        })
                    })
            });
            Arc::clone(
                sessions
                    .entry(SessionWatchKey::of_session(session))
                    .or_default(),
            )
        };
        Some(slot.lock_owned().await)
    }
}

impl Pace {
    pub(super) fn submitted(&self) -> bool {
        self.last.is_some()
    }

    pub(in crate::interaction_wake) fn wrote(&mut self) {
        self.last = Some(Instant::now());
    }
}
