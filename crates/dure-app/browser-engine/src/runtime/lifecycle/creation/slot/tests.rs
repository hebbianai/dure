use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

static REPORTED: AtomicUsize = AtomicUsize::new(0);

#[tokio::test]
async fn a_failed_start_is_reported_only_when_its_browser_is_not_confirmed_closed() {
    let root = tempfile::tempdir().unwrap();
    let identity = BrowserResourceIdentity {
        resource_id: BrowserResourceId::new("browser:not-closed").unwrap(),
        generation: BrowserResourceGeneration::new("generation:1").unwrap(),
        workspace_id: BrowserWorkspaceId::new("workspace:1").unwrap(),
    };
    let runtime = BrowserRuntime::new(identity.clone(), root.path(), || {
        REPORTED.fetch_add(1, Ordering::SeqCst);
    });
    let instance = OwnedChromium::new_instance_id().unwrap();
    let (_, finished) = watch::channel(true);
    let slot = BindingSlot {
        ready: Default::default(),
        profile: None,
        pending: Mutex::new(None),
        finished,
        start_not_closed: runtime.start_not_closed,
        retirement: HostBindingRetirement::new(
            &identity,
            &runtime.host,
            &instance,
            &runtime.uploads,
            &runtime.changed,
        ),
    };

    // The Host doesn't know this instance, so it can't confirm it closed.
    let unconfirmed = slot
        .retire_failed_construction(Err("browser_start_failed".into()))
        .await;
    assert!(matches!(
        unconfirmed,
        Err(BrowserRuntimeError::Engine(error))
            if error.code == "browser_instance_retirement_unconfirmed"
    ));
    assert_eq!(REPORTED.load(Ordering::SeqCst), 1);

    runtime
        .host
        .lock()
        .await
        .register_instance_binding(&identity, instance.clone())
        .unwrap();
    slot.retirement.begin().await.unwrap();
    let confirmed = slot
        .retire_failed_construction(Err("browser_start_failed".into()))
        .await;
    assert!(matches!(
        confirmed,
        Err(BrowserRuntimeError::Observation("browser_start_failed"))
    ));
    assert_eq!(REPORTED.load(Ordering::SeqCst), 1);
}
