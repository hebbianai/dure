//! Each Refresh claims the folder it launches in. A failed one leaves no claim
//! behind once nothing of it can still launch.

use super::corrected::{
    assert_refresh_fails, unregistered_root, with_counted_provider, with_missing_provider,
};
use super::legacy::root;
use super::*;
use dure_git_checkout::{
    GitCheckoutReclaimHold, GitCheckoutReclaimOutcome, prepare_git_checkout_creation,
    read_working_directory_claims, reclaim_checkout, release_git_checkout_registration,
    scan_reclaimable_checkouts,
};
use hmux_client::{ManagedSessionCreator, ProviderConversationIdentitySeed};
use std::os::unix::fs::PermissionsExt;

/// The broker stops here once the target or successor is prepared.
const BROKER_DIES: &str = "after_create_reservation_before_absence_checkpoint";

fn in_folder(request: &ManagedCreateRequest, folder: &Path) -> ManagedCreateRequest {
    let mut request = serde_json::to_value(request).unwrap();
    request["providerCwd"] = serde_json::json!(folder);
    serde_json::from_value(request).unwrap()
}

fn sibling(fixture: &Fixture, name: &str) -> PathBuf {
    fixture.checkout.parent().unwrap().join(name)
}

fn add_worktree(fixture: &Fixture, folder: &Path) -> GitCheckoutRegistrationV1 {
    git(
        &sibling(fixture, "repository"),
        &[
            "worktree",
            "add",
            "--detach",
            folder.to_str().unwrap(),
            "HEAD",
        ],
    );
    capture_git_checkout_registration(folder).unwrap().unwrap()
}

fn claims_of(registration: &GitCheckoutRegistrationV1) -> usize {
    read_git_checkout_claims(registration).unwrap().len()
}

fn removal_of(registration: &GitCheckoutRegistrationV1, name: &str) -> Result<(), &'static str> {
    let request = GitCheckoutRemovalRequestV1 {
        repository_path: registration.repository_path.clone(),
        instance: registration.instance.clone(),
        policy: GitCheckoutRemovalPolicyV1::RequireClean,
    };
    GitCheckoutRemovalOperation::new(&request, &operation(name))
        .unwrap()
        .admit()
        .map_err(|error| error.code)?
        .abort()
        .unwrap();
    Ok(())
}

/// The runtime under test, with a broker that dies at `BROKER_DIES`.
fn dying_broker(fixture: &Fixture) -> PathBuf {
    let runtime = std::env::var("DURE_QA_HMUX_RUNTIME").unwrap();
    let executable = sibling(fixture, "dying-broker");
    std::fs::write(
        &executable,
        format!(
            "#!/bin/sh\nHMUX_TEST_MANAGED_CREATE_FAULT={BROKER_DIES} exec '{runtime}' \"$@\"\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    executable
}

fn with_dying_broker(fixture: &Fixture) -> CheckoutSessionRuntime {
    CheckoutSessionRuntime::at_root(
        fixture.store.clone(),
        dying_broker(fixture),
        fixture.runtime.discovery_root.clone(),
    )
    .unwrap()
}

/// Dure itself dies with its broker, so no failed-create cleanup runs.
async fn broker_and_product_die(fixture: &Fixture, request: ManagedCreateRequest) {
    let creator = ManagedSessionCreator::new(dying_broker(fixture))
        .with_discovery_root(fixture.runtime.discovery_root.clone());
    tokio::task::spawn_blocking(move || creator.replace_current_and_advance(request))
        .await
        .unwrap()
        .expect_err("the broker died");
}

/// The target is recorded and claims its folder, but no broker can be started
/// to launch it, nor to settle it afterwards.
async fn refresh_prepares_a_target(fixture: &Fixture, request: &ManagedCreateRequest) {
    CheckoutSessionRuntime::at_root(
        fixture.store.clone(),
        sibling(fixture, "no-runtime"),
        fixture.runtime.discovery_root.clone(),
    )
    .unwrap()
    .replace_current_and_advance(request.clone())
    .await
    .expect_err("no runtime to launch with");
}

async fn reconcile_users(fixture: &Fixture) {
    crate::reconcile_checkout_users(
        fixture.store.clone(),
        PathBuf::from(std::env::var_os("DURE_QA_HMUX_RUNTIME").unwrap()),
        fixture.runtime.discovery_root.clone(),
        fixture.registration.clone(),
    )
    .await
    .unwrap();
}

async fn starts(fixture: &Fixture, request: ManagedCreateRequest) -> CreatedManagedSession {
    ready(
        fixture
            .runtime
            .replace_current_and_advance(request)
            .await
            .expect("the corrected Refresh must start"),
    )
}

/// The Refresh of an agent whose source ran stops it, then fails. The runtime
/// answers without an error, so the target stays open and keeps its claim.
async fn live_agent_refresh_fails(fixture: &Fixture, request: &ManagedCreateRequest) {
    ready(fixture.runtime.advance(request.clone()).await.unwrap());
    assert_refresh_fails(fixture, with_missing_provider(request, "live-source")).await;
}

#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn a_failed_refresh_leaves_the_worktree_dure_made_reclaimable() {
    let fixture = Fixture::new(true).await;
    let repository = sibling(&fixture, "repository");
    let folder = sibling(&fixture, "made-by-dure");
    let creation =
        prepare_git_checkout_creation(&repository, &folder, &operation("spawn"), &["HEAD"])
            .unwrap()
            .expect("a fresh path admits creation")
            .admit()
            .unwrap();
    let target = folder.to_str().unwrap();
    git(
        &repository,
        &["worktree", "add", "-b", "made-by-dure", target, "HEAD"],
    );
    creation.activate().unwrap();
    let registration = capture_git_checkout_registration(&folder).unwrap().unwrap();
    release_git_checkout_registration(&registration, &operation("spawn"), &operation("finished"))
        .unwrap();
    let hold = || {
        let scan = scan_reclaimable_checkouts(&repository, &[]).unwrap();
        let [candidate] = scan.checkouts.as_slice() else {
            panic!("Dure made one worktree: {:?}", scan.checkouts);
        };
        candidate.hold
    };
    let request = in_folder(&fixture.request(&unregistered_root()), &folder);

    let agent = starts(&fixture, request.clone()).await;
    assert_eq!(hold(), Some(GitCheckoutReclaimHold::InUse));
    fixture.runtime.close(root(&agent)).await.unwrap();
    assert_eq!(hold(), None);

    let request = in_folder(
        &fixture.request(
            &ManagedCreateReconcileRequest::new("second-create", "second-session", "workspace")
                .unwrap(),
        ),
        &folder,
    );
    assert_refresh_fails(&fixture, with_missing_provider(&request, "once")).await;
    assert_eq!(
        hold(),
        None,
        "one failed Refresh must not hold the worktree"
    );
    let outcome = reclaim_checkout(&repository, &registration.instance, &[], &[]);
    assert!(
        matches!(outcome, GitCheckoutReclaimOutcome::Removed { .. }),
        "{outcome:?}"
    );
    assert!(!folder.exists());
    fixture.store.close().await;
}

#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn a_refresh_that_failed_in_one_worktree_claims_the_one_it_starts_in() {
    for live_source in [false, true] {
        let fixture = Fixture::new(true).await;
        let other = sibling(&fixture, "other");
        let registration = add_worktree(&fixture, &other);
        let request = fixture.request(&unregistered_root());
        if live_source {
            live_agent_refresh_fails(&fixture, &request).await;
        } else {
            assert_refresh_fails(&fixture, with_missing_provider(&request, "gone")).await;
        }
        let (corrected, runs) = with_counted_provider(&fixture, &in_folder(&request, &other));
        let started = starts(&fixture, corrected.clone()).await;
        let claims = (fixture.claims(), claims_of(&registration));
        let removals = (fixture.removal("left"), removal_of(&registration, "used"));
        let repeated = starts(&fixture, corrected).await;
        fixture.runtime.close(root(&started)).await.unwrap();
        assert_eq!(claims, (0, 1), "live source: {live_source}");
        assert_eq!(removals, (Ok(()), Err("checkout_use_in_use")));
        assert_eq!(root(&started), root(&repeated));
        assert_eq!(std::fs::read_to_string(runs).unwrap(), "run\n");
        assert_eq!(claims_of(&registration), 0);
        fixture.store.close().await;
    }
}

/// Git is optional: the next target then claims the directory itself.
#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn a_corrected_refresh_in_the_same_folder_does_not_require_git_metadata() {
    let fixture = Fixture::new(true).await;
    let request = fixture.request(&unregistered_root());
    live_agent_refresh_fails(&fixture, &request).await;
    let git_file = fixture.checkout.join(".git");
    let saved = std::fs::read(&git_file).unwrap();
    std::fs::write(&git_file, b"invalid git directory pointer\n").unwrap();
    let refreshed = fixture.runtime.replace_current_and_advance(request).await;
    std::fs::write(&git_file, saved).unwrap();
    let started = ready(refreshed.expect("the corrected Refresh must start"));
    let removal = fixture.removal("while-running");
    fixture.runtime.close(root(&started)).await.unwrap();
    assert_eq!(removal, Err("checkout_use_in_use"));
    assert_eq!(fixture.removal("after-close"), Ok(()));
    fixture.store.close().await;
}

#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn a_repeated_refresh_answers_with_its_agent_after_the_folder_is_gone() {
    let fixture = Fixture::new(true).await;
    let request = fixture.request(&unregistered_root());
    let started = starts(&fixture, request.clone()).await;
    let hidden = sibling(&fixture, "hidden");
    std::fs::rename(&fixture.checkout, &hidden).unwrap();
    let repeated = fixture.runtime.replace_current_and_advance(request).await;
    std::fs::rename(&hidden, &fixture.checkout).unwrap();
    fixture.runtime.close(root(&started)).await.unwrap();
    assert_eq!(root(&ready(repeated.unwrap())), root(&started));
    fixture.store.close().await;
}

/// Only one session may write a conversation. Failed targets must hand it on,
/// in the same folder and to another one.
#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn a_corrected_refresh_takes_the_conversation_over_from_its_failed_targets() {
    for (live_source, moves) in [(false, false), (false, true), (true, false), (true, true)] {
        let fixture = Fixture::new(true).await;
        let other = sibling(&fixture, "other");
        add_worktree(&fixture, &other);
        let request = fixture
            .request(&unregistered_root())
            .with_conversation_identity(
                ProviderConversationIdentitySeed::new("local-shell", "conversation").unwrap(),
            )
            .unwrap();
        if live_source {
            live_agent_refresh_fails(&fixture, &request).await;
        }
        assert_refresh_fails(&fixture, with_missing_provider(&request, "again")).await;
        assert_refresh_fails(&fixture, with_missing_provider(&request, "and-again")).await;
        let folder = if moves { &other } else { &fixture.checkout };
        let started = starts(&fixture, in_folder(&request, folder)).await;
        fixture.runtime.close(root(&started)).await.unwrap();
        assert_eq!(fixture.claims(), 0, "{live_source} {moves}");
        fixture.store.close().await;
    }
}

/// A worktree inside the one that failed is a checkout of its own.
#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn a_refresh_claims_the_worktree_nested_in_the_one_it_failed_in() {
    let fixture = Fixture::new(true).await;
    let nested = fixture.checkout.join("nested");
    let registration = add_worktree(&fixture, &nested);
    let request = fixture.request(&unregistered_root());
    live_agent_refresh_fails(&fixture, &request).await;
    let started = starts(&fixture, in_folder(&request, &nested)).await;
    let claims = (fixture.claims(), claims_of(&registration));
    fixture.runtime.close(root(&started)).await.unwrap();
    assert_eq!(claims, (0, 1));
    fixture.store.close().await;
}

/// While the folder is missing the launch falls back to the primary checkout.
#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn a_refresh_starts_in_the_restored_folder_after_failing_in_the_primary_checkout() {
    for live_source in [false, true] {
        let fixture = Fixture::new(true).await;
        let primary = sibling(&fixture, "repository");
        let request = fixture.request(&unregistered_root());
        let fallback = in_folder(&request, &primary);
        if live_source {
            live_agent_refresh_fails(&fixture, &fallback).await;
        } else {
            assert_refresh_fails(&fixture, with_missing_provider(&fallback, "gone")).await;
        }
        let started = starts(&fixture, request).await;
        let claims = fixture.claims();
        let left = read_working_directory_claims(&primary).unwrap().len();
        fixture.runtime.close(root(&started)).await.unwrap();
        assert_eq!((left, claims), (0, 1), "live source: {live_source}");
        assert_eq!(fixture.claims(), 0);
        fixture.store.close().await;
    }
}

#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn an_agent_returns_to_its_registered_checkout_after_failing_elsewhere() {
    let fixture = Fixture::new(true).await;
    let registered = fixture.register("refresh-elsewhere").await.unwrap();
    let other = sibling(&fixture, "other");
    let registration = add_worktree(&fixture, &other);
    let request = fixture.request(&registered.root);
    let elsewhere = with_missing_provider(&in_folder(&request, &other), "elsewhere");
    assert_refresh_fails(&fixture, elsewhere).await;
    assert_eq!(claims_of(&registration), 0);
    starts(&fixture, request).await;
    let claims = (fixture.claims(), claims_of(&registration));
    fixture
        .runtime
        .close_agent_registration(registered.binding)
        .await
        .unwrap();
    assert_eq!(claims, (1, 0));
    assert_eq!(fixture.claims(), 0);
    fixture.store.close().await;
}

#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn a_refresh_whose_broker_died_before_launch_releases_its_claim() {
    for live_source in [false, true] {
        let fixture = Fixture::new(true).await;
        let request = fixture.request(&unregistered_root());
        if live_source {
            // Its target is abandoned, so the dead broker prepared a successor.
            live_agent_refresh_fails(&fixture, &request).await;
        } else {
            assert_refresh_fails(&fixture, with_missing_provider(&request, "gone")).await;
        }
        with_dying_broker(&fixture)
            .replace_current_and_advance(request.clone())
            .await
            .expect_err("the broker died");
        // A source that ran keeps its own claim until a Refresh starts or its
        // checkout is removed.
        assert_eq!(fixture.claims(), usize::from(live_source));
        reconcile_users(&fixture).await;
        assert_eq!(fixture.claims(), 0);
        assert_eq!(fixture.removal("after-dead-broker"), Ok(()));
        let started = starts(&fixture, request).await;
        let claims = fixture.claims();
        fixture.runtime.close(root(&started)).await.unwrap();
        assert_eq!(claims, 1);
        fixture.store.close().await;
    }
}

#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn removal_settles_a_successor_that_was_only_prepared() {
    let fixture = Fixture::new(true).await;
    let request = fixture.request(&unregistered_root());
    live_agent_refresh_fails(&fixture, &request).await;
    broker_and_product_die(&fixture, request.clone()).await;
    assert_eq!(fixture.removal("before"), Err("checkout_use_in_use"));
    reconcile_users(&fixture).await;
    assert_eq!(fixture.claims(), 0);
    assert_eq!(fixture.removal("after"), Ok(()));
    let started = starts(&fixture, request).await;
    let claims = fixture.claims();
    fixture.runtime.close(root(&started)).await.unwrap();
    assert_eq!(claims, 1);
    fixture.store.close().await;
}

/// A target recorded and claimed by a Refresh that got no further does not
/// hold the next one to its folder.
#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn a_target_that_never_launched_leaves_its_folder_to_the_next_one() {
    let fixture = Fixture::new(true).await;
    let other = sibling(&fixture, "other");
    let registration = add_worktree(&fixture, &other);
    let request = fixture.request(&unregistered_root());
    refresh_prepares_a_target(&fixture, &request).await;
    assert_eq!(fixture.claims(), 1);
    let started = starts(&fixture, in_folder(&request, &other)).await;
    let claims = (fixture.claims(), claims_of(&registration));
    fixture.runtime.close(root(&started)).await.unwrap();
    assert_eq!(claims, (0, 1));
    fixture.store.close().await;
}

/// The source still runs, so nothing proves the prepared target can be left.
/// It keeps its folder, and no agent starts in one it does not hold.
#[tokio::test]
#[ignore = "requires DURE_QA_HMUX_RUNTIME and the isolated Hmux process guardian"]
async fn a_refresh_never_starts_in_a_folder_its_target_does_not_hold() {
    let fixture = Fixture::new(true).await;
    let other = sibling(&fixture, "other");
    let registration = add_worktree(&fixture, &other);
    let request = fixture.request(&unregistered_root());
    let source = ready(fixture.runtime.advance(request.clone()).await.unwrap());
    refresh_prepares_a_target(&fixture, &request).await;
    assert_eq!(fixture.claims(), 2, "the source's and the target's");
    let (elsewhere, runs) = with_counted_provider(&fixture, &in_folder(&request, &other));
    let refused = fixture.runtime.replace_current_and_advance(elsewhere).await;
    let ran_elsewhere = runs.exists();
    let held = (fixture.claims(), claims_of(&registration));
    let source_runs = fixture.runtime.advance(request.clone()).await;
    let started = starts(&fixture, request).await;
    fixture.runtime.close(root(&started)).await.unwrap();
    assert!(
        matches!(&refused, Err(SessionCheckoutError::Checkout(error)) if error.code == "worktree_identity_changed"),
        "{refused:?}"
    );
    assert!(!ran_elsewhere);
    assert_eq!(held, (2, 0));
    assert_eq!(
        ready(source_runs.unwrap())
            .session()
            .descriptor()
            .host_instance_id,
        source.session().descriptor().host_instance_id
    );
    assert_eq!(fixture.claims(), 0);
    fixture.store.close().await;
}
