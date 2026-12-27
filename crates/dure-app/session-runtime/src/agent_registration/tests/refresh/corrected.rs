//! A Refresh without a checkout to inherit launches a target that owns its
//! claim. When its source is already gone, a failed launch comes back as an
//! error and the failed-create cleanup closes that target. The next Refresh
//! must still be able to start.

use super::*;

/// An agent the product never registered: only its runtime identity is known.
pub(super) fn unregistered_root() -> ManagedCreateReconcileRequest {
    ManagedCreateReconcileRequest::new("plain-create", "plain-session", "workspace").unwrap()
}

fn with_command(request: &ManagedCreateRequest, command: &[&str]) -> ManagedCreateRequest {
    let mut request = serde_json::to_value(request).unwrap();
    request["command"] = serde_json::json!(command);
    serde_json::from_value(request).unwrap()
}

pub(super) fn with_missing_provider(
    request: &ManagedCreateRequest,
    name: &str,
) -> ManagedCreateRequest {
    with_command(request, &[&format!("/nonexistent/{name}")])
}

/// The launch adds a line to the returned file each time its provider starts.
pub(super) fn with_counted_provider(
    fixture: &Fixture,
    request: &ManagedCreateRequest,
) -> (ManagedCreateRequest, PathBuf) {
    let runs = fixture.checkout.parent().unwrap().join("provider-runs");
    let script = format!("echo run >> '{}'; exec sleep 120", runs.display());
    (with_command(request, &["/bin/sh", "-c", &script]), runs)
}

pub(super) async fn assert_refresh_fails(fixture: &Fixture, request: ManagedCreateRequest) {
    let failed = fixture.runtime.replace_current_and_advance(request).await;
    assert!(
        !matches!(
            failed,
            Ok(ManagedCreateAdvanceResolution::Current(_)
                | ManagedCreateAdvanceResolution::Advanced(_))
        ),
        "a provider path that does not exist must not start: {failed:?}"
    );
}

/// `corrections` further Refreshes fail before the working one, which starts
/// its provider once however often it is repeated.
async fn assert_corrected_refresh_starts(
    fixture: &Fixture,
    request: &ManagedCreateRequest,
    corrections: usize,
) {
    for attempt in 0..=corrections {
        let failing = with_missing_provider(request, &format!("attempt-{attempt}"));
        assert_refresh_fails(fixture, failing).await;
    }
    let (corrected, runs) = with_counted_provider(fixture, request);
    let started = ready(
        fixture
            .runtime
            .replace_current_and_advance(corrected.clone())
            .await
            .expect("the corrected Refresh must start"),
    );
    let repeated = ready(
        fixture
            .runtime
            .replace_current_and_advance(corrected)
            .await
            .expect("the same Refresh answers with the started agent"),
    );
    fixture
        .runtime
        .close(super::legacy::root(&started))
        .await
        .unwrap();
    assert_eq!(
        started.session().descriptor().host_instance_id,
        repeated.session().descriptor().host_instance_id
    );
    assert_eq!(std::fs::read_to_string(runs).unwrap(), "run\n");
}

async fn assert_unregistered_agent_starts(corrections: usize) {
    let fixture = Fixture::new(true).await;
    let request = fixture.request(&unregistered_root());
    // The agent's own first launch failed the same way, so it has no source.
    let first = with_missing_provider(&request, "first-launch");
    assert!(fixture.runtime.advance(first).await.is_err());
    assert_corrected_refresh_starts(&fixture, &request, corrections).await;
    assert_eq!(fixture.claims(), 0);
    fixture.store.close().await;
}

#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn a_corrected_refresh_starts_an_agent_without_a_checkout_binding() {
    assert_unregistered_agent_starts(0).await;
}

#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn a_refresh_corrected_repeatedly_starts_an_agent_without_a_checkout_binding() {
    assert_unregistered_agent_starts(3).await;
}

/// The registered checkout covers another folder, so this Refresh owns its
/// own claim too.
#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn a_corrected_refresh_starts_an_agent_in_a_changed_folder() {
    let fixture = Fixture::new(true).await;
    let registered = fixture.register("refresh-changed-folder").await.unwrap();
    let folder = fixture.checkout.parent().unwrap().join("changed-folder");
    std::fs::create_dir(&folder).unwrap();
    let mut request = serde_json::to_value(fixture.request(&registered.root)).unwrap();
    request["providerCwd"] = serde_json::json!(folder);
    let request = serde_json::from_value(request).unwrap();
    assert_corrected_refresh_starts(&fixture, &request, 1).await;
    fixture
        .runtime
        .close_agent_registration(registered.binding)
        .await
        .unwrap();
    fixture.store.close().await;
}

/// No failed target may keep its folder from being removed.
#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn a_failed_refresh_leaves_its_checkout_removable() {
    for failures in [1, 2] {
        let fixture = Fixture::new(true).await;
        let request = fixture.request(&unregistered_root());
        for attempt in 0..failures {
            let failing = with_missing_provider(&request, &format!("attempt-{attempt}"));
            assert_refresh_fails(&fixture, failing).await;
        }
        crate::reconcile_checkout_users(
            fixture.store.clone(),
            PathBuf::from(std::env::var_os("DURE_QA_HMUX_RUNTIME").unwrap()),
            fixture.runtime.discovery_root.clone(),
            fixture.registration.clone(),
        )
        .await
        .unwrap();
        assert_eq!(fixture.claims(), 0, "after {failures} failed Refreshes");
        assert_eq!(fixture.removal("after-failed-refresh"), Ok(()));
        fixture.store.close().await;
    }
}
