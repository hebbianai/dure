//! The backend's phone hub goes with the mutation authority, not with the
//! backend's process (#1750).
use super::*;
use crate::phone_hub::test_support::{Phone, relay, turn_on, wait_registered};
use std::time::Duration;

/// Whether `state`'s backend hosts the phone hub now.
async fn hosts_the_hub(state: &ServiceState) -> bool {
    state.phone_hub.kept_layout().await.is_some()
}

/// Until `reached`, giving the hub several of its paces on a loaded machine.
async fn until(what: &str, mut reached: impl AsyncFnMut() -> bool) {
    for _ in 0..1200 {
        if reached().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never: {what}");
}

/// A replaced backend whose process goes on running, the host lock still in
/// hand, lets go of the phones once the canonical descriptor names its
/// replacement, and the replacement hosts them with the same identity. Before,
/// the replaced backend kept the lock for as long as it ran, and the current
/// one waited behind it for good.
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "no phone hub yet (#1954)")]
async fn a_replaced_backend_still_holding_the_hub_lock_lets_the_current_one_host() {
    let (_root, replaced) = goal_runtime_fixture().await;
    let replaced = Arc::new(replaced);
    let replaced_hub = tokio::spawn(crate::phone_hub::host_when_active(Arc::clone(&replaced)));
    until("the first backend hosts", async || {
        hosts_the_hub(&replaced).await
    })
    .await;
    let registered = turn_on(&replaced.phone_hub, &relay()).await;
    Phone::pair(&replaced.phone_hub).await;

    // The replacement's descriptor becomes the canonical one, while the
    // backend it replaced goes on running.
    let replacement =
        Arc::new(reopen_goal_runtime_fixture(&replaced, replaced.store.database_path()).await);
    assert!(!replaced.is_mutation_authority());
    assert!(
        hosts_the_hub(&replaced).await,
        "the lock is still in the replaced backend's hand"
    );
    let replacement_hub =
        tokio::spawn(crate::phone_hub::host_when_active(Arc::clone(&replacement)));

    until("the replaced backend lets go", async || {
        !hosts_the_hub(&replaced).await
    })
    .await;
    until("the current backend hosts", async || {
        hosts_the_hub(&replacement).await
    })
    .await;
    let status = wait_registered(&replacement.phone_hub).await;
    assert_eq!(status["serverId"], registered["serverId"]);
    assert_eq!(status["fingerprint"], registered["fingerprint"]);
    assert!(
        !replaced_hub.is_finished(),
        "the replaced backend stopped by itself"
    );

    for (state, hub) in [(&replaced, replaced_hub), (&replacement, replacement_hub)] {
        state.phone_hub.close();
        hub.await.unwrap();
        assert!(!hosts_the_hub(state).await);
    }
}
