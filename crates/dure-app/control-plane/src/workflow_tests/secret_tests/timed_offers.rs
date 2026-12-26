use super::offers::{direct, offer, send};
use super::until::{closed_workspace_db, notices, restart, system_now};
use super::*;
use std::time::Duration;

async fn desktop(state: &ServiceState, body: &Value) -> Value {
    personal_secret::dispatch(
        state,
        None,
        body,
        "one-offer",
        &[personal_secret::SEND_FIRST_UNTIL.to_owned()],
    )
    .await
    .unwrap()
}

async fn timed(state: &ServiceState) -> (Value, Value) {
    let target = direct(state, LEAD).await;
    let mut body = offer(&target, "npm token");
    let now = system_now();
    state.phone_hub.secrets.test().now_ms = Some(now);
    state.phone_hub.secrets.test().elapsed = Some(Duration::from_secs(10));
    body["sendFirst"]["deadlineMs"] = json!(now + 3600000);
    assert!(send(state, "before", body.clone(), None).await.is_err());
    let receipt = desktop(state, &body).await;
    assert!(receipt["accepted"]["seq"].is_u64());
    assert!(desktop(state, &body).await == receipt);
    body["sendFirst"]["deadlineMs"] = json!(now + 3600001);
    assert!(desktop(state, &body).await["refused"].is_object());
    let card = json!({"conversation":target["conversation"],"seq":receipt["accepted"]["seq"]});
    let mut read = json!({"schemaVersion":1,"offer":card});
    assert!(
        send(state, "older", read.clone(), None)
            .await
            .unwrap()
            .get("offer")
            .is_none()
    );
    read["offer"]["until"] = json!(true);
    assert!(send(state, "before", read.clone(), None).await.is_err());
    (read, card)
}

pub(super) async fn attempt(
    state: &ServiceState,
    command: &str,
) -> Result<Value, BackendDispatchError> {
    let request = run(LEAD, "NPM_TOKEN", command, "/work/site");
    personal_secret::dispatch(
        state,
        Some(&made_up(300)),
        &request,
        "use",
        &[
            personal_secret::SEND_FIRST.to_owned(),
            personal_secret::RELEASE_ONCE.to_owned(),
            personal_secret::SEND_FIRST_UNTIL.to_owned(),
        ],
    )
    .await
}

pub(super) async fn release(state: &ServiceState, command: &str) -> bool {
    attempt(state, command).await.is_ok_and(|answer| {
        assert!(answer["card"]["untilMs"].is_i64());
        assert!(answer["value"] == MARKER);
        true
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_uses_share_one_history_and_keep_the_latest_32() {
    let (_root, state) = setup().await;
    let (read, _) = timed(&state).await;
    for old in [
        secret(&state, Some(300), lead_run()).await,
        send(&state, "old-cli", lead_run(), Some(300)).await,
    ] {
        assert!(old.is_err());
        assert_eq!(reason(old).1, "dure_cli_too_old_update_dure");
    }
    assert!(!release(&state, MARKER).await);
    assert_eq!(desktop(&state, &read).await["offer"]["uses"], json!([]));
    let (a, b) = tokio::join!(release(&state, "first"), release(&state, "second"));
    assert!(a && b);
    let both = desktop(&state, &read).await;
    let uses = both["offer"]["uses"].as_array().unwrap();
    assert_eq!(uses.len(), 2);
    assert_ne!(uses[0]["command"], uses[1]["command"]);
    for i in 3..=33 {
        assert!(release(&state, &format!("publish {i}")).await);
    }
    let view = desktop(&state, &read).await;
    assert_eq!(view["cards"][0]["state"], "held");
    assert_eq!(view["offer"]["earlier"], 1);
    assert_eq!(view["offer"]["uses"].as_array().unwrap().len(), 32);
    assert_eq!(view["offer"]["uses"][31]["command"], "publish 33");
    assert!(!view.to_string().contains(MARKER));
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn each_use_rechecks_the_session_and_card_after_recording() {
    for stop in ["take_back", "expiry", "delete", "session"] {
        let (_root, state) = setup().await;
        let (read, card) = timed(&state).await;
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        state.phone_hub.secrets.test().pause_use = Some(barrier.clone());
        let during = async {
            barrier.wait().await;
            match stop {
                "take_back" => {
                    let back = json!({"schemaVersion":1,"takeBack":card});
                    assert_eq!(secret(&state, None, back).await.unwrap()["takenBack"], true);
                }
                "expiry" => {
                    state.phone_hub.secrets.test().elapsed = Some(Duration::from_secs(3610))
                }
                "delete" => {
                    let remove = json!({"schemaVersion":1,"command":{"do":"delete","conversation":card["conversation"],"seq":card["seq"]}});
                    assert!(
                        personal(&state, "team.personal_command", remove)
                            .await
                            .unwrap()["refused"]
                            .is_null()
                    );
                }
                _ => {
                    state
                        .phone_hub
                        .secrets
                        .test()
                        .roots
                        .insert(LEAD.into(), made_up(200).0);
                }
            }
            barrier.wait().await;
        };
        let (used, ()) = tokio::time::timeout(Duration::from_secs(15), async {
            tokio::join!(release(&state, "publish"), during)
        })
        .await
        .unwrap();
        assert!(!used, "{stop}");
        if stop != "delete" {
            assert_eq!(
                desktop(&state, &read).await["offer"]["uses"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
        }
        state.phone_hub.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_history_write_leaves_the_offer_available() {
    let (_root, state) = setup().await;
    let (read, _) = timed(&state).await;
    let db = closed_workspace_db(&state).await;
    sqlx::query("CREATE TRIGGER refuse_use BEFORE UPDATE OF secret_offer ON message BEGIN SELECT raise(ABORT, 'busy'); END")
        .execute(&db).await.unwrap();
    db.close().await;
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    assert!(!release(&state, "publish").await);
    assert_eq!(desktop(&state, &read).await["offer"]["uses"], json!([]));
    let db = closed_workspace_db(&state).await;
    sqlx::query("DROP TRIGGER refuse_use")
        .execute(&db)
        .await
        .unwrap();
    db.close().await;
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    assert!(release(&state, "publish").await);
    state.phone_hub.secrets.test().now_ms = Some(system_now() - 3600000);
    state.phone_hub.secrets.test().elapsed = Some(Duration::from_secs(3610));
    let expired = attempt(&state, "publish").await.unwrap();
    assert!(expired.get("value").is_none());
    assert!(expired["asked"]["seq"].is_u64());
    assert_eq!(desktop(&state, &read).await["cards"][0]["state"], "time_up");
    state.phone_hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_ends_a_reusable_offer_with_one_agent_notice() {
    let (_root, state) = setup().await;
    let (read, card) = timed(&state).await;
    assert!(release(&state, "publish").await);
    let state = restart(state).await;
    let view = desktop(&state, &read).await;
    assert_eq!(view["cards"][0]["state"], "stopped");
    assert_eq!(view["offer"]["uses"][0]["command"], "publish");
    let list = notices(&state).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["agent"], LEAD);
    assert!(!list.to_string().contains("npm token") && !list.to_string().contains(MARKER));
    let told = json!({"schemaVersion":1,"told":card});
    personal_secret::dispatch(
        &state,
        None,
        &told,
        "seen",
        &[personal_secret::UNTIL.to_owned()],
    )
    .await
    .unwrap();
    assert_eq!(notices(&state).await, json!([]));
    state.phone_hub.shutdown().await;
}
