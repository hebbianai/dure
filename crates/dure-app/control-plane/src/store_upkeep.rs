//! What a running backend clears from its store: the upgrade backup once it is
//! spent, the names of starts that will register no Agent, and the write
//! receipts nothing asks for again.
//!
//! The storage loop calls this at each of its readings
//! ([`crate::storage_warning`]). Receipts go a batch at a time with a rest in
//! between, for a bounded part of the pass, so the store's writers and the
//! loop's own readings go on. A trim that isn't through goes on at the next
//! pass, and one that is starts again a day later.

use std::time::{Duration, Instant};

use dure_app_sqlite::{WriteReceiptTrim, WriteReceiptTrimStep};

use crate::{ServiceState, now_ms};

const TRIM_AGAIN_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
/// The part of one pass spent on receipts.
const TRIM_FOR: Duration = Duration::from_secs(60);
const BATCH_REST: Duration = Duration::from_millis(50);

#[derive(Default)]
pub(crate) struct StoreUpkeep {
    trim: WriteReceiptTrim,
    trimmed_at: Option<Instant>,
}

impl StoreUpkeep {
    pub(crate) async fn pass(&mut self, state: &ServiceState) {
        // What fails is left to the next pass.
        let _ = state.store.remove_spent_migration_backups().await;
        let _ = state.store.forget_abandoned_start_names().await;
        if self
            .trimmed_at
            .is_some_and(|trimmed_at| trimmed_at.elapsed() < TRIM_AGAIN_AFTER)
        {
            return;
        }
        let Ok(now_ms) = now_ms() else {
            return;
        };
        let started = Instant::now();
        // An update or handover takes the authority away between two batches.
        while started.elapsed() < TRIM_FOR && state.is_mutation_authority() {
            match state
                .store
                .trim_write_receipts(&mut self.trim, now_ms)
                .await
            {
                Ok(WriteReceiptTrimStep::More) => tokio::time::sleep(BATCH_REST).await,
                Ok(WriteReceiptTrimStep::Done) => {
                    let _ = state.store.optimize().await;
                    self.trim = WriteReceiptTrim::default();
                    self.trimmed_at = Some(Instant::now());
                    return;
                }
                Ok(WriteReceiptTrimStep::Paused) | Err(_) => return,
            }
        }
    }
}
