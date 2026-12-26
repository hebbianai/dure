//! Which backend hosts the phone hub: the mutation authority, while it is
//! and while it holds the host lock (#1750).

use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::task::JoinHandle;

/// How often these services look: often, so that a test sees many looks soon.
const PACE: Duration = Duration::from_millis(200);

/// A service that does not host yet, and follows at [`PACE`].
fn to_host(dure_home: &Path) -> PhoneHubService {
    let mut service = unhosted(dure_home, PushService::new(None));
    service.follow_pace = PACE;
    service
}

/// Whether `service` hosts now.
async fn hosts_now(service: &PhoneHubService) -> bool {
    service.hosting.lock().await.is_some()
}

/// Until `reached`, giving each step a hub takes on its own several of the
/// product's paces, also on a loaded machine.
async fn until_followed(what: &str, mut reached: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + 15 * FOLLOW_PACE;
    while tokio::time::Instant::now() < deadline {
        if reached().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("never: {what}");
}

/// `service`'s hub as `host_when_active` runs it, in a backend that is the
/// mutation authority while `current` is set. It ends once the service is
/// closed.
fn following(service: &Arc<PhoneHubService>, current: &Arc<AtomicBool>) -> JoinHandle<()> {
    let service = Arc::clone(service);
    let current = Arc::clone(current);
    tokio::spawn(async move {
        service
            .host_while(Weak::new(), || current.load(Ordering::SeqCst))
            .await;
    })
}

/// A backend that is the authority from the start.
fn current() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(true))
}

/// The backend ends: its hub lets go and its task returns.
async fn closed(service: &PhoneHubService, following: JoinHandle<()>) {
    service.close();
    following.await.unwrap();
    assert!(!hosts_now(service).await);
}

/// A backend another one replaced lets go of the phones as soon as it is no
/// longer the authority, although its process goes on running, and the new
/// one takes the relay route with the same identity. Before, the hub went
/// only with the process: the new backend waited behind it for good, and the
/// app, which attaches through the new backend, had no hub to be the screen
/// of, so the phones saw no agent's state.
#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_backend_that_goes_on_running_lets_go_of_the_phones() {
    let dure_home = tempfile::tempdir().unwrap();
    let replaced = Arc::new(to_host(dure_home.path()));
    let replaced_is_current = current();
    let replaced_follows = following(&replaced, &replaced_is_current);
    until_followed("the first backend hosts", async || {
        hosts_now(&replaced).await
    })
    .await;
    let registered = turn_on(&replaced, &relay()).await;
    Phone::pair(&replaced).await;

    // Staged: the replacement is not the authority yet.
    let replacement = Arc::new(to_host(dure_home.path()));
    let replacement_is_current = Arc::new(AtomicBool::new(false));
    let replacement_follows = following(&replacement, &replacement_is_current);
    tokio::time::sleep(2 * PACE).await;
    assert!(!hosts_now(&replacement).await, "a staged backend hosted");
    assert!(hosts_now(&replaced).await);

    // Activated: the replacement is the authority, and the backend it
    // replaced goes on running.
    replaced_is_current.store(false, Ordering::SeqCst);
    replacement_is_current.store(true, Ordering::SeqCst);
    until_followed("the replaced backend lets go", async || {
        !hosts_now(&replaced).await
    })
    .await;
    until_followed("the replacement hosts", async || {
        hosts_now(&replacement).await
    })
    .await;
    let status = wait_registered(&replacement).await;
    assert_eq!(status["serverId"], registered["serverId"]);
    assert_eq!(status["fingerprint"], registered["fingerprint"]);

    tokio::time::sleep(2 * PACE).await;
    assert!(
        !hosts_now(&replaced).await,
        "the replaced backend took the hub back"
    );
    assert!(!replaced_follows.is_finished());

    closed(&replaced, replaced_follows).await;
    closed(&replacement, replacement_follows).await;
}

/// One look that says another backend is the authority does not drop the
/// phones: it may be a descriptor that could not be read. Two in a row let go.
#[tokio::test(flavor = "multi_thread")]
async fn one_doubtful_look_keeps_the_phones_and_two_let_go() {
    let dure_home = tempfile::tempdir().unwrap();
    let service = Arc::new(to_host(dure_home.path()));
    // How many of the next looks say another backend is the authority.
    let doubts = Arc::new(AtomicUsize::new(0));
    let follows = tokio::spawn({
        let service = Arc::clone(&service);
        let doubts = Arc::clone(&doubts);
        async move {
            service
                .host_while(Weak::new(), || {
                    doubts
                        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                            left.checked_sub(1)
                        })
                        .is_err()
                })
                .await;
        }
    });
    until_followed("it hosts", async || hosts_now(&service).await).await;

    doubts.store(1, Ordering::SeqCst);
    until_followed("the doubtful look", async || {
        doubts.load(Ordering::SeqCst) == 0
    })
    .await;
    tokio::time::sleep(2 * PACE).await;
    assert!(
        hosts_now(&service).await,
        "one doubtful look dropped the phones"
    );

    doubts.store(2, Ordering::SeqCst);
    until_followed("it lets go", async || !hosts_now(&service).await).await;
    closed(&service, follows).await;
}

/// A backend whose hub waits for another process to let go of the host lock
/// still ends: nothing waits for the lock where its runtime cannot cancel the
/// wait. Before, the wait sat in a blocking thread, and a replaced backend
/// that had recorded its shutdown went on running.
#[test]
fn a_backend_waiting_for_the_host_lock_still_ends() {
    let dure_home = tempfile::tempdir().unwrap();
    let _held_elsewhere = crate::phone_hub::test_support::host_lock(dure_home.path());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let service = Arc::new(to_host(dure_home.path()));
        let follows = following(&service, &current());
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!hosts_now(&service).await);
        assert!(!follows.is_finished());
    });
    let (ended, end) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(runtime);
        let _ = ended.send(());
    });
    end.recv_timeout(Duration::from_secs(30))
        .expect("the backend's runtime never ended: its wait for the host lock held it");
}

/// A replacement backend waits for the host lock, which the first lets go
/// only after its relay link has stopped and been joined. It then restores
/// the relay from the home's record and takes the route.
#[tokio::test]
async fn a_replacement_takes_the_relay_route_when_the_first_lets_go() {
    let dure_home = tempfile::tempdir().unwrap();
    let first = hosting(dure_home.path()).await;
    let registered = turn_on(&first, &relay()).await;
    Phone::pair(&first).await;

    let next = Arc::new(to_host(dure_home.path()));
    let next_follows = following(&next, &current());
    tokio::time::sleep(2 * PACE).await;
    assert!(
        !hosts_now(&next).await,
        "two backends hosted one identity at once"
    );

    first.shutdown().await;
    until_followed("the replacement hosts", async || hosts_now(&next).await).await;
    let status = wait_registered(&next).await;
    assert_eq!(status["serverId"], registered["serverId"]);
    assert_eq!(status["fingerprint"], registered["fingerprint"]);
    closed(&next, next_follows).await;
}

#[tokio::test]
async fn shutdown_releases_the_backend_even_when_the_personal_route_stalls() {
    let (_root, mut state) = crate::workflow_tests::goal_runtime_fixture().await;
    state.phone_hub.stall_route = Some(tokio::sync::Notify::new());
    let state = Arc::new(state);
    let hub = &state.phone_hub;
    hub.host(Arc::downgrade(&state)).await.unwrap();
    let started = hub.stall_route.as_ref().unwrap();
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .expect("the personal route did not start");
    assert_eq!(Arc::strong_count(&state), 2);
    assert!(state.agent_runtime_changes.followed());
    let workspace = Arc::clone(&hub.hosting.lock().await.as_ref().unwrap().personal);

    // A stuck pass must neither prevent handover nor survive it.
    tokio::time::pause();
    tokio::time::timeout(Duration::from_secs(5), hub.shutdown())
        .await
        .expect("shutdown waited indefinitely for the personal route");
    assert_eq!(Arc::strong_count(&state), 1);
    assert!(!state.agent_runtime_changes.followed());
    assert_eq!(Arc::weak_count(&workspace), 0, "file sweep still running");
}

/// The team organizations are held by whichever backend holds the host
/// lock: the first closes them before it lets the lock go, and the
/// replacement opens them as it takes it.
#[tokio::test]
async fn a_replacement_holds_the_team_organizations_the_first_let_go() {
    use dure_team::host::{FEATURES, Route};
    use dure_team::memory::{NoKeys, PlainCursors};
    use dure_team_sqlite::{Ports, StoreError, TeamStore};

    let dure_home = tempfile::tempdir().unwrap();
    let relay = relay();
    let first = hosting_teams(dure_home.path()).await;
    turn_on(&first, &relay).await;
    let created = operation(&first, team_ops::CREATE, create_request("c-harbor")).await;
    let organization = created["organizationId"].as_str().unwrap();
    let organization = dure_team::id::OrgId::new(organization).unwrap();
    let directory = dure_home
        .path()
        .join("team/hosted")
        .join(organization.as_str());
    let try_open = || {
        let ports = Ports {
            stored: Box::new(|_| {}),
            keys: Box::new(NoKeys),
            cursors: Box::new(PlainCursors),
            route: Route {
                server_id: "test".to_string(),
                relay: relay.clone(),
            },
            features: FEATURES,
            test_keys: false,
        };
        TeamStore::open(&directory, organization.clone(), ports)
    };
    assert!(matches!(try_open().await, Err(StoreError::InUse)));

    let next = Arc::new(to_host(dure_home.path()));
    let next_follows = following(&next, &current());
    first.shutdown().await;
    until_followed("the replacement hosts", async || hosts_now(&next).await).await;
    assert!(
        matches!(try_open().await, Err(StoreError::InUse)),
        "the replacement does not hold the organization"
    );

    closed(&next, next_follows).await;
    try_open().await.unwrap().close().await.unwrap();
}

/// A backend that cannot host at first keeps trying: the app has nothing to
/// attach to until it does.
#[tokio::test]
async fn a_backend_that_cannot_host_yet_tries_again() {
    let dure_home = tempfile::tempdir().unwrap();
    let in_the_way = dure_home.path().join("phone-hub.lock");
    std::fs::create_dir(&in_the_way).unwrap();
    let service = Arc::new(to_host(dure_home.path()));
    let follows = following(&service, &current());
    // Meanwhile whoever asks the hub is told what keeps it.
    let refusal = async || {
        let asked = service
            .dispatch(STATUS, &json!({ "schemaVersion": 1 }))
            .await;
        let refused = asked.unwrap_err();
        assert_eq!(refused.code, "phone_hub_not_hosted");
        CannotHost::from_details(&refused.details.unwrap_or_default())
    };
    until_followed("it says why", async || refusal().await.is_some()).await;
    assert!(matches!(
        refusal().await,
        Some(CannotHost::Lock { file, reason })
            if file == in_the_way.to_string_lossy() && !reason.is_empty()
    ));
    // No other operation's refusal carries that.
    let asked = json!({ "schemaVersion": 1 });
    let other = service.dispatch(DEVICES, &asked).await.unwrap_err();
    assert_eq!(other.code, "phone_hub_not_hosted");
    assert!(other.details.is_none());
    assert!(!hosts_now(&service).await);
    std::fs::remove_dir(&in_the_way).unwrap();
    until_followed("it hosts", async || hosts_now(&service).await).await;
    operation(&service, STATUS, json!({ "schemaVersion": 1 })).await;
    closed(&service, follows).await;
}

/// A system's words can be long or span lines. The refusal takes one line.
#[test]
fn a_reason_is_one_bounded_line() {
    let reason = one_line(&format!("first\nsecond {}", "é".repeat(600)));
    assert!(reason.starts_with("first second é"));
    assert!(reason.len() <= 512);
}
