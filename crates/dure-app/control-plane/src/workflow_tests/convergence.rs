use std::time::Duration;

use tokio::time::error::Elapsed;

/// How long a test waits for something that has to happen. It bounds a hang,
/// not latency: the waits end as soon as the state is reached, and a loaded
/// machine can take seconds over work that is correct (hebbianai/dure#257,
/// hebbianai/dure#1615).
pub(super) const HANG_DEADLINE: Duration = Duration::from_secs(30);

/// Moves the clock on by `by`. It runs again at once: the store works on threads
/// of its own, which a paused clock doesn't wait for.
pub(super) async fn clock_advances(by: Duration) {
    tokio::time::pause();
    tokio::time::advance(by).await;
    tokio::time::resume();
}

/// Polls until `condition` holds, for state that background work reaches by
/// itself. Needs the running clock: under `tokio::time::pause` the sleep
/// would advance virtual time.
pub(super) async fn eventually(condition: impl AsyncFn() -> bool) -> Result<(), Elapsed> {
    tokio::time::timeout(HANG_DEADLINE, async {
        while !condition().await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
}
