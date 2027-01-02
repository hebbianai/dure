use super::admission::day_file;
use super::*;

const CANARY: &str = "canary-6f1b";

// Exercise the relay's choice of budget and duplicate claim without waiting
// for the short-term budgets to refill between requests.
async fn relay_notice(state: &ServiceState, server: &str, id: u32, key: Option<&str>) -> Value {
    state
        .phone_hub
        .notices
        .admission
        .lock()
        .unwrap()
        .refill_pace();
    notify(
        state,
        &json!({
            "schemaVersion": 1, "text": CANARY,
            "origin": {"server": server, "notice": format!("n.{id}"), "key": key}
        }),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn commands_leave_ten_for_agents_and_a_copy_charges_only_the_first_name() {
    let (root, mut state) = crate::service_fixture::goal_runtime_fixture().await;
    state.phone_hub.notices = notices(root.path());
    let ignored = relay_notice(&state, "box", 0, None).await;
    assert_eq!(ignored["phone"]["reason"], "no_phone");
    state.phone_hub.notices.let_a_phone_take_relays();
    let first = relay_notice(&state, "box", 1, None).await;
    assert!(first["notice"].is_string());
    assert_eq!(relay_notice(&state, "alias", 1, None).await, first);
    for id in 2..=25 {
        assert!(relay_notice(&state, "box", id, None).await["notice"].is_string());
    }
    let held = relay_notice(&state, "box", 26, None).await;
    assert_eq!(held["status"], "rate_limited");
    assert_eq!(held["phone"]["reason"], "rate_limited");
    assert!(held["retryAfterMs"].as_u64().unwrap() > 0);
    assert_eq!(day_file(root.path())["count"], 25);
    for id in 26..=35 {
        assert!(relay_notice(&state, "box", id, Some("agent")).await["notice"].is_string());
    }
    assert_eq!(
        relay_notice(&state, "box", 36, Some("agent")).await["status"],
        "rate_limited"
    );
    assert_eq!(day_file(root.path())["count"], 35);
    for id in 40..65 {
        assert!(relay_notice(&state, "alias", id, None).await["notice"].is_string());
    }
    assert_eq!(day_file(root.path())["count"], 60);
}

#[tokio::test]
async fn an_agents_messages_count_toward_the_command_cutoff_too() {
    let (root, mut state) = crate::service_fixture::goal_runtime_fixture().await;
    state.phone_hub.notices = notices(root.path());
    state.phone_hub.notices.let_a_phone_take_relays();
    for id in 1..=24 {
        assert!(relay_notice(&state, "box", id, Some("agent")).await["notice"].is_string());
    }
    assert!(relay_notice(&state, "box", 25, None).await["notice"].is_string());
    assert_eq!(
        relay_notice(&state, "box", 26, None).await["status"],
        "rate_limited"
    );
    assert!(relay_notice(&state, "box", 27, Some("other")).await["notice"].is_string());
    assert_eq!(day_file(root.path())["count"], 26);
}

#[test]
fn an_apps_receipt_is_read_in_a_closed_set() {
    let receipt = |status: &str, reason: Option<&str>| DesktopReceipt {
        status: status.into(),
        reason: reason.map(str::to_string),
    };
    let failed = receipt("failed", Some("dispatch-failed"));
    for kept in [
        receipt("shown", None),
        receipt("disabled", None),
        receipt("not_sent", Some("muted")),
        receipt("permission_denied", Some("permission-denied")),
        receipt("failed", Some("dispatch-failed")),
    ] {
        assert_eq!(kept.clone().closed(), kept);
    }
    for unknown in [
        receipt("shown", Some(CANARY)),
        receipt("failed", Some(CANARY)),
        receipt("not_sent", None),
        receipt(CANARY, None),
    ] {
        assert_eq!(unknown.closed(), failed);
    }
}

fn notices(home: &Path) -> Notices {
    Notices::new(home, true)
}

fn event(id: &str) -> FeedEvent {
    FeedEvent {
        limit: None,
        id: id.into(),
        summary_count: None,
        text: CANARY.into(),
        sender: None,
        kept: None,
        turn: None,
    }
}

#[test]
fn feed_event_body_includes_turn_only_when_present() {
    let without = feed_event_body("req-1", "s.1", event("n.1"));
    assert!(without["notice"].get("turn").is_none());

    let mut answer = event("t.1");
    answer.turn = Some(AnswerTurn {
        terminal_epoch: "epoch-1".into(),
        turns: 3,
    });
    let with_turn = feed_event_body("req-2", "s.1", answer);
    assert_eq!(
        with_turn["notice"]["turn"],
        json!({ "terminalEpoch": "epoch-1", "turns": 3 })
    );
}

fn answered(notices: &Notices, notice: &str, subscriber: &str, status: &str, reason: Option<&str>) {
    notices.receipt(ReceiptRequest {
        schema_version: 1,
        notice: notice.into(),
        subscriber: subscriber.into(),
        desktop: DesktopReceipt {
            status: status.into(),
            reason: reason.map(str::to_string),
        },
    });
}

/// Each app is told once and waited for until it answers or leaves; the
/// answer that showed the notice wins.
#[tokio::test]
async fn every_app_is_told_once_and_the_one_that_showed_it_is_the_answer() {
    let home = crate::fixture_files::private_root();
    let notices = notices(home.path());
    assert_eq!(
        notices.desktop(notices.tell(&event("n.0"))).await,
        DesktopReceipt::not_sent("no_app"),
        "nobody to tell, and no wait"
    );
    let (first, mut first_events) = notices.join().unwrap();
    let (second, mut second_events) = notices.join().unwrap();
    let told = notices.tell(&event("n.1"));
    assert_eq!(first_events.recv().await.unwrap().id, "n.1");
    assert_eq!(second_events.recv().await.unwrap().id, "n.1");
    assert!(first_events.try_recv().is_err());
    answered(&notices, "n.1", &first, "not_sent", Some("visible"));
    // A late or repeated answer, or one for another notice, changes nothing.
    answered(&notices, "n.1", &first, "shown", None);
    answered(&notices, "n.unknown", &second, "shown", None);
    answered(&notices, "n.1", &second, "shown", None);
    assert_eq!(
        notices.desktop(told).await,
        DesktopReceipt {
            status: "shown".into(),
            reason: None
        }
    );

    let told = notices.tell(&event("n.2"));
    notices.leave(&second);
    answered(&notices, "n.2", &first, "disabled", None);
    let started = Instant::now();
    assert_eq!(
        notices.desktop(told).await.status,
        "disabled",
        "the app that left is not waited for"
    );
    assert!(started.elapsed() < RECEIPT_WAIT);
}

#[tokio::test(start_paused = true)]
async fn an_app_that_never_answers_costs_three_seconds_and_is_named_so() {
    let home = crate::fixture_files::private_root();
    let notices = notices(home.path());
    let (_silent, _events) = notices.join().unwrap();
    let started = tokio::time::Instant::now();
    let told = notices.tell(&event("n.1"));
    assert_eq!(notices.desktop(told).await, DesktopReceipt::unconfirmed());
    assert_eq!(started.elapsed(), RECEIPT_WAIT);
}

/// One app that did not show it does not speak for another that has not
/// answered: that one may have shown it.
#[tokio::test(start_paused = true)]
async fn a_silent_app_leaves_what_another_did_not_show_unconfirmed() {
    let home = crate::fixture_files::private_root();
    let notices = notices(home.path());
    let (muted, _muted_events) = notices.join().unwrap();
    let (_silent, _silent_events) = notices.join().unwrap();
    let told = notices.tell(&event("n.1"));
    answered(&notices, "n.1", &muted, "not_sent", Some("muted"));
    assert_eq!(notices.desktop(told).await, DesktopReceipt::unconfirmed());
}

/// The notify request never waits on an app's socket: one that does not read
/// its queue is sent nothing more, and nothing waits for it.
#[tokio::test]
async fn an_app_that_does_not_read_is_sent_nothing_more_and_not_waited_for() {
    let home = crate::fixture_files::private_root();
    let notices = notices(home.path());
    let (stalled, _unread) = notices.join().unwrap();
    for id in 0..QUEUE {
        let told = notices.tell(&event(&format!("n.{id}")));
        assert!(told.is_some());
        answered(&notices, &format!("n.{id}"), &stalled, "shown", None);
        notices.desktop(told).await;
    }
    assert!(notices.tell(&event("n.full")).is_none());
    assert!(notices.feed().waits.is_empty());
}

#[test]
fn no_more_than_eight_apps_read_the_notices() {
    let home = crate::fixture_files::private_root();
    let notices = notices(home.path());
    let joined: Vec<_> = (0..MAX_SUBSCRIBERS)
        .map(|_| notices.join().unwrap())
        .collect();
    assert_eq!(
        notices.join().unwrap_err().code,
        "backend_subscription_capacity"
    );
    notices.leave(&joined[0].0);
    assert!(notices.join().is_ok());
}

/// What holds a notice's text prints none of it.
#[test]
fn nothing_that_holds_a_notice_prints_its_text() {
    let request: BackendRequest = serde_json::from_value(json!({
        "schemaVersion": 1,
        "apiVersion": "dure.backend.v1",
        "kind": "dure.backend.request",
        "requestId": "request-1",
        "operation": NOTIFY,
        "expected": {
            "backendId": "backend-1",
            "generation": "generation-1",
            "protocol": {
                "minimum": { "major": 1, "minor": 0 },
                "maximum": { "major": 1, "minor": 0 }
            },
            "requiredCapabilities": ["phone_hub.v1"]
        },
        "body": { "schemaVersion": 1, "text": CANARY },
    }))
    .unwrap();
    let notify: NotifyRequest = serde_json::from_value(json!({
        "schemaVersion": 1,
        "text": CANARY,
        "origin": { "server": CANARY, "notice": "n.1" },
    }))
    .unwrap();
    let home = crate::fixture_files::private_root();
    let notices = notices(home.path());
    notices.store.keep(
        "n.1",
        CANARY,
        Some(CANARY),
        "managed_1",
        vec!["device-1".into()],
        Instant::now(),
    );
    for printed in [
        format!("{request:?}"),
        format!("{notify:?}"),
        format!("{:?}", event("n.1")),
        format!("{:?}", notices.store),
        format!("{:?}", invalid("format_character")),
    ] {
        assert!(!printed.contains(CANARY), "{printed}");
    }
}

/// A subscriber whose feed closed without leaving, such as one whose
/// subscription never opened, does not keep the next one out.
#[test]
fn a_feed_that_closed_without_leaving_counts_no_longer() {
    let home = crate::fixture_files::private_root();
    let notices = notices(home.path());
    for _ in 0..MAX_SUBSCRIBERS * 2 {
        let (_subscriber, events) = notices.join().unwrap();
        drop(events);
    }
    let kept: Vec<_> = (0..MAX_SUBSCRIBERS)
        .map(|_| notices.join().unwrap())
        .collect();
    assert!(notices.join().is_err());
    drop(kept);
}

/// A request that ends while it waits for its receipts leaves no wait behind.
#[tokio::test]
async fn a_wait_is_forgotten_however_the_request_ends() {
    let home = crate::fixture_files::private_root();
    let notices = notices(home.path());
    let (_subscriber, _events) = notices.join().unwrap();
    let told = notices.tell(&event("n.1"));
    assert_eq!(notices.feed().waits.len(), 1);
    let waiting = notices.desktop(told);
    // Cancelled before any receipt, as a request past its deadline is.
    let _ = tokio::time::timeout(Duration::from_millis(10), waiting).await;
    assert!(notices.feed().waits.is_empty());
}

/// A copy of a relayed notice that is being sent now is told to try again,
/// and charged nothing; one whose request ended without an answer is
/// forgotten, so a retry sends it.
#[test]
fn a_relayed_notice_is_sent_once_also_when_its_copies_overlap() {
    let home = crate::fixture_files::private_root();
    let notices = notices(home.path());
    let now = Instant::now();
    let first = notices.claim_relayed(Some("box"), "n.r1", now).unwrap();
    let copy = notices
        .claim_relayed(Some("box"), "n.r1", now)
        .err()
        .unwrap();
    assert_eq!(copy["status"], "rate_limited");
    assert_eq!(copy["retryAfterMs"], 1000);
    drop(first);
    let again = notices.claim_relayed(Some("box"), "n.r1", now).unwrap();
    again.answered(&json!({ "status": "delivered" }));
    assert_eq!(
        notices
            .claim_relayed(Some("box"), "n.r1", now)
            .err()
            .unwrap(),
        json!({ "status": "delivered" })
    );
    assert!(
        notices
            .claim_relayed(Some("other box"), "n.r1", now)
            .is_ok()
    );
}

/// A command's relayed notice names no server of its own: whatever names an
/// app hands it on under, it is one notice. An agent's of the same id is its
/// server's, and this computer's own command's is never sent again (#1297).
#[test]
fn a_commands_relayed_notice_is_claimed_by_its_id_alone() {
    let home = crate::fixture_files::private_root();
    let notices = notices(home.path());
    let now = Instant::now();
    let first = notices.claim_relayed(None, "n.c1", now).unwrap();
    let copy = notices.claim_relayed(None, "n.c1", now).err().unwrap();
    assert_eq!(copy["status"], "rate_limited");
    first.answered(&json!({ "status": "delivered" }));
    assert_eq!(
        notices.claim_relayed(None, "n.c1", now).err().unwrap(),
        json!({ "status": "delivered" })
    );
    assert!(notices.claim_relayed(Some("box"), "n.c1", now).is_ok());

    notices.sent_here("n.own", now);
    let back = notices.claim_relayed(None, "n.own", now).err().unwrap();
    assert_eq!(back["status"], "not_delivered");
    assert_eq!(
        back["phone"],
        json!({ "status": "not_sent", "reason": "told_by_host" })
    );
    assert!(back.get("notice").is_none(), "nothing was minted");
}
