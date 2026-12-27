//! Desktop answers with a deadline, through the same local holder as Once.
use super::*;

pub(super) async fn request(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    personal_secret::dispatch(
        state,
        None,
        body,
        "one-answer",
        &[personal_secret::UNTIL.to_owned()],
    )
    .await
}

pub(super) fn answer(card: &Value, deadline: i64) -> Value {
    let mut body = give(card, MARKER);
    body["give"]["deadlineMs"] = json!(deadline);
    body
}

async fn read(state: &ServiceState, card: &Value) -> Value {
    let body = json!({"schemaVersion":1,"held":{"conversation":card["conversation"],"seq":card["seq"],"until":true}});
    request(state, &body).await.unwrap()["cards"][0].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn until_releases_once_for_the_command_beyond_the_first_hour() {
    let (_root, state) = setup().await;
    let card = asked(&state).await;
    let deadline = NOW_MS + 2 * 3600000;
    let body = answer(&card, deadline);
    assert!(secret(&state, None, body.clone()).await.is_err());
    for at in [NOW_MS, NOW_MS + 7 * 24 * 3600000 + 1] {
        assert!(request(&state, &answer(&card, at)).await.unwrap()["refused"].is_object());
    }
    let receipt = request(&state, &body).await.unwrap();
    assert_eq!(receipt["given"]["untilMs"], deadline);
    assert!(request(&state, &body).await.unwrap() == receipt);
    assert!(request(&state, &answer(&card, deadline + 1)).await.is_err());
    assert!(request(&state, &give(&card, MARKER)).await.is_err());
    later(&state, 3600001);
    assert_eq!(read(&state, &card).await["state"], "held");
    let changed = run(LEAD, "NPM_TOKEN", "npm whoami", "/work/site");
    assert!(
        secret(&state, Some(300), changed)
            .await
            .unwrap()
            .get("value")
            .is_none()
    );
    assert!(secret(&state, Some(300), lead_run()).await.unwrap()["value"] == MARKER);
    let used = read(&state, &card).await;
    assert_eq!(used["state"], "used");
    assert_eq!(used["untilMs"], deadline);
    assert!(
        secret(&state, Some(300), lead_run())
            .await
            .unwrap()
            .get("value")
            .is_none()
    );
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workspace_reopens_with_a_live_wait_and_take_back_then_survives_a_restart() {
    let (_root, state) = setup().await;
    let card = asked(&state).await;
    let deadline = system_now() + 3600000;
    state.phone_hub.secrets.test().now_ms = Some(system_now());
    request(&state, &answer(&card, deadline)).await.unwrap();
    state.phone_hub.shutdown().await;
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    assert_eq!(read(&state, &card).await["state"], "held");
    let back = json!({"schemaVersion":1,"takeBack":{"conversation":card["conversation"],"seq":card["seq"]}});
    assert_eq!(request(&state, &back).await.unwrap()["takenBack"], true);
    let state = restart(state).await;
    assert_eq!(read(&state, &card).await["state"], "taken_back");
    assert_eq!(notices(&state).await, json!([]));
    state.phone_hub.shutdown().await;
}

pub(super) fn system_now() -> i64 {
    (crate::team::system_clock())()
}

pub(super) async fn restart(state: Arc<ServiceState>) -> Arc<ServiceState> {
    state.phone_hub.shutdown().await;
    let mut state = Arc::try_unwrap(state).unwrap_or_else(|state| {
        panic!(
            "secret restart expected sole ownership after phone hub shutdown, found {} references",
            Arc::strong_count(&state)
        )
    });
    state.phone_hub.secrets = Default::default();
    let state = Arc::new(state);
    state.phone_hub.host(Arc::downgrade(&state)).await.unwrap();
    state
}

pub(super) async fn notices(state: &ServiceState) -> Value {
    let body = json!({"schemaVersion":1,"notices":true});
    assert!(secret(state, None, body.clone()).await.is_err());
    request(state, &body).await.unwrap()["notices"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_early_stop_leaves_a_notice_until_seen() {
    for early in [true, false] {
        let (_root, state) = setup().await;
        let card = asked(&state).await;
        let now = system_now() - if early { 0 } else { 7200000 };
        state.phone_hub.secrets.test().now_ms = Some(now);
        request(&state, &answer(&card, now + 3600000))
            .await
            .unwrap();
        let state = restart(state).await;
        assert_eq!(
            read(&state, &card).await["state"],
            if early { "stopped" } else { "time_up" }
        );
        let list = notices(&state).await;
        if early {
            assert_eq!(list.as_array().unwrap().len(), 1);
            assert_eq!(list[0]["seq"], card["seq"]);
            assert!(list[0]["agent"].is_string());
            assert!(!list.to_string().contains("npm token") && !list.to_string().contains(MARKER));
            let state = restart(state).await;
            assert_eq!(notices(&state).await, list);
            let told = json!({"schemaVersion":1,"told":{"conversation":card["conversation"],"seq":card["seq"]}});
            request(&state, &told).await.unwrap();
            assert_eq!(notices(&state).await, json!([]));
            assert_eq!(read(&state, &card).await["state"], "stopped");
            state.phone_hub.shutdown().await;
        } else {
            assert_eq!(list, json!([]));
            state.phone_hub.shutdown().await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_week_old_notice_is_retired_even_if_the_clock_then_moves_back() {
    let (_root, state) = setup().await;
    let card = asked(&state).await;
    let now = system_now();
    state.phone_hub.secrets.test().now_ms = Some(now);
    request(&state, &answer(&card, now + 3600000))
        .await
        .unwrap();
    let state = restart(state).await;
    assert_eq!(read(&state, &card).await["state"], "stopped");
    state.phone_hub.secrets.test().now_ms = Some(system_now() + 7 * 24 * 3600000 + 1);
    assert_eq!(notices(&state).await, json!([]));
    state.phone_hub.secrets.test().now_ms = Some(now);
    assert_eq!(notices(&state).await, json!([]));
    assert_eq!(read(&state, &card).await["state"], "stopped");
    state.phone_hub.shutdown().await;
}

/// The store owns an exclusive connection while the workspace is open.
pub(super) async fn closed_workspace_db(state: &ServiceState) -> sqlx::SqlitePool {
    let (opened, _) = crate::phone_hub::personal_ops::opened(state, None)
        .await
        .unwrap();
    let file = opened.received.parent().unwrap().join("team.sqlite3");
    drop(opened);
    state.phone_hub.shutdown().await;
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(file);
    sqlx::SqlitePool::connect_with(options).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bad_deadline_does_not_block_work_or_a_neighbouring_card() {
    let (_root, state) = setup().await;
    let bad = asked(&state).await;
    let good = secret(&state, Some(600), run(OTHER, "KEY", "publish", "/work"))
        .await
        .unwrap()["asked"]
        .clone();
    let now = system_now();
    state.phone_hub.secrets.test().now_ms = Some(now);
    for card in [&bad, &good] {
        request(&state, &answer(card, now + 3600000)).await.unwrap();
    }
    let db = closed_workspace_db(&state).await;
    let changed = sqlx::query(
        "UPDATE message SET secret_wait = '{}' WHERE conversation = ?1 AND secret_wait IS NOT NULL",
    )
    .bind(bad["conversation"].as_str().unwrap())
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 1);
    db.close().await;
    let state = restart(state).await;
    assert_eq!(read(&state, &good).await["state"], "stopped");
    assert_eq!(
        notices(&state).await[0]["conversation"],
        good["conversation"]
    );
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_take_back_whose_write_failed_is_recovered_without_a_restart_notice() {
    let (_root, state) = setup().await;
    let card = asked(&state).await;
    let now = system_now();
    state.phone_hub.secrets.test().now_ms = Some(now);
    request(&state, &answer(&card, now + 3600000))
        .await
        .unwrap();
    let db = closed_workspace_db(&state).await;
    sqlx::query("CREATE TRIGGER refuse_end BEFORE UPDATE OF secret_wait ON message BEGIN SELECT raise(ABORT, 'busy'); END")
        .execute(&db).await.unwrap();
    db.close().await;
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    let back = json!({"schemaVersion":1,"takeBack":{"conversation":card["conversation"],"seq":card["seq"]}});
    assert!(request(&state, &back).await.is_err());
    let db = closed_workspace_db(&state).await;
    sqlx::query("DROP TRIGGER refuse_end")
        .execute(&db)
        .await
        .unwrap();
    db.close().await;
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    assert_eq!(notices(&state).await, json!([]));
    let state = restart(state).await;
    let recovered = read(&state, &card).await;
    assert_eq!(recovered["state"], "taken_back");
    assert_eq!(recovered["endedAtMs"], now);
    assert_eq!(notices(&state).await, json!([]));
    state.phone_hub.shutdown().await;
}
