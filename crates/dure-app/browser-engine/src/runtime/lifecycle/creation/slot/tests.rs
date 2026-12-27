use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

static REPORTED: AtomicUsize = AtomicUsize::new(0);

fn identity(resource: &str) -> BrowserResourceIdentity {
    BrowserResourceIdentity {
        resource_id: BrowserResourceId::new(resource).unwrap(),
        generation: BrowserResourceGeneration::new("generation:1").unwrap(),
        workspace_id: BrowserWorkspaceId::new("workspace:1").unwrap(),
    }
}

#[tokio::test]
async fn a_failed_start_is_reported_only_when_its_browser_is_not_confirmed_closed() {
    let root = tempfile::tempdir().unwrap();
    let own = identity("browser:own");
    let runtime = BrowserRuntime::new(own.clone(), root.path(), || {
        REPORTED.fetch_add(1, Ordering::SeqCst);
    });
    let instance = OwnedChromium::new_instance_id().unwrap();
    let fail_start = async |resource: &BrowserResourceIdentity| {
        BindingSlot {
            ready: Default::default(),
            profile: None,
            pending: Mutex::new(None),
            finished: watch::channel(true).1,
            start_not_closed: runtime.start_not_closed,
            retirement: HostBindingRetirement::new(
                resource,
                &runtime.host,
                &instance,
                &runtime.uploads,
                &runtime.changed,
            ),
        }
        .retire_failed_construction(Err("browser_start_failed".into()))
        .await
    };

    let confirmed = fail_start(&own).await;
    assert!(
        matches!(
            confirmed,
            Err(BrowserRuntimeError::Observation("browser_start_failed"))
        ),
        "{confirmed:?}"
    );
    assert_eq!(REPORTED.load(Ordering::SeqCst), 0);

    // The Host confirms nothing for a resource that isn't its own.
    let unconfirmed = fail_start(&identity("browser:other")).await;
    assert!(
        matches!(
            &unconfirmed,
            Err(BrowserRuntimeError::Engine(error))
                if error.code == "browser_instance_retirement_unconfirmed"
        ),
        "{unconfirmed:?}"
    );
    assert_eq!(REPORTED.load(Ordering::SeqCst), 1);
}
