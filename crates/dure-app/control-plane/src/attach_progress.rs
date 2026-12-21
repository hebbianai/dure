//! How far a Chat runtime's attach came, for the backend's log when it fails
//! (#3099). The attach runs inside [`tracked`] and names each step it starts
//! with [`reached`]; a step named outside [`tracked`] is not kept.

use std::cell::Cell;
use std::future::Future;

use crate::backend_log::event::AttachStep;

tokio::task_local! {
    static STEP: Cell<AttachStep>;
}

/// Runs `attach` from step `start`, and gives the last step it reached with
/// its result.
pub(crate) async fn tracked<T>(
    start: AttachStep,
    attach: impl Future<Output = T>,
) -> (T, AttachStep) {
    STEP.scope(Cell::new(start), async move {
        let result = attach.await;
        (result, STEP.with(Cell::get))
    })
    .await
}

/// The attach now starts `step`.
pub(crate) fn reached(step: AttachStep) {
    let _ = STEP.try_with(|current| current.set(step));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_last_step_named_inside_is_the_one_given() {
        let ((), step) = tracked(AttachStep::Socket, async {
            reached(AttachStep::Connect);
            tokio::task::yield_now().await;
            reached(AttachStep::Thread);
        })
        .await;
        assert_eq!(step, AttachStep::Thread);
        let ((), untouched) = tracked(AttachStep::Attach, async {}).await;
        assert_eq!(untouched, AttachStep::Attach);
        // Outside an attach a step is nobody's.
        reached(AttachStep::Ready);
    }
}
