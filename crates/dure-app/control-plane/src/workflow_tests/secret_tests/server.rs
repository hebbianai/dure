use super::*;
use dure_backend_client::SERVER_ONCE;

async fn preview(state: &ServiceState) -> Value {
    let card = asked(state).await;
    let messages = timeline(state, &card["conversation"]).await;
    let message = messages.iter().find(|it| it["seq"] == card["seq"]).unwrap();
    let response = &message["ask"]["response"];
    json!({
        "schemaVersion":1, "generation":state.descriptor.generation,
        "card":{
            "conversation":card["conversation"], "seq":card["seq"], "agent":LEAD,
            "message":message["id"], "command":response["command"], "folder":response["folder"],
            "name":response["name"], "label":response["label"]
        }, "action":{"inspect":{}}
    })
}

async fn send(state: &ServiceState, request: &Value) -> Result<Value, BackendDispatchError> {
    personal_secret::dispatch(state, None, request, "request", &[SERVER_ONCE.to_owned()]).await
}

#[tokio::test(flavor = "multi_thread")]
async fn server_once_checks_the_whole_card_and_releases_only_to_its_session() {
    let (root, state) = setup().await;
    let inspect = preview(&state).await;
    assert_eq!(send(&state, &inspect).await.unwrap()["ready"], true);
    let mut give = inspect.clone();
    give["action"] =
        json!({"give":{"value":MARKER, "submissionId":"first","latestStartMs":NOW_MS}});
    for path in [
        "/generation",
        "/card/message",
        "/card/agent",
        "/card/name",
        "/card/command",
        "/card/folder",
        "/card/label",
        "/card/conversation",
        "/card/seq",
    ] {
        let mut other = give.clone();
        *other.pointer_mut(path).unwrap() = if path == "/card/seq" {
            json!(87)
        } else {
            json!("other")
        };
        assert!(send(&state, &other).await.is_err(), "{path}");
    }
    for field in ["until", "kept", "profile", "sendFirst"] {
        let mut other = give.clone();
        other["action"]["give"][field] = json!(true);
        assert!(send(&state, &other).await.is_err());
    }
    assert!(secret(&state, None, give.clone()).await.is_err());
    let mut late = give.clone();
    late["action"]["give"]["latestStartMs"] = json!(NOW_MS - 1);
    assert!(send(&state, &late).await.is_err());
    let receipt = send(&state, &give).await.unwrap();
    assert_eq!(receipt["held"]["state"], "held");
    assert_eq!(receipt["held"]["untilMs"], NOW_MS + 3_600_000);
    assert!(!receipt.to_string().contains(MARKER));
    assert_eq!(send(&state, &inspect).await.unwrap(), receipt);
    assert_eq!(send(&state, &give).await.unwrap(), receipt);
    give["action"]["give"]["value"] = json!("different");
    assert!(send(&state, &give).await.is_err());
    assert!(secret(&state, Some(600), lead_run()).await.is_err());
    assert_eq!(
        secret(&state, Some(300), lead_run()).await.unwrap()["value"],
        MARKER
    );
    let used = send(&state, &inspect).await.unwrap();
    assert_eq!(used["ready"], false);
    assert_eq!(used["held"]["state"], "used");
    assert_eq!(used["held"]["endedAtMs"], NOW_MS);
    assert!(
        secret(&state, Some(300), lead_run())
            .await
            .unwrap()
            .get("value")
            .is_none()
    );
    check_files(root.path(), MARKER.as_bytes());
}

#[tokio::test(flavor = "multi_thread")]
async fn server_take_back_is_bound_to_the_card_and_safe_to_repeat() {
    let (_root, state) = setup().await;
    let mut request = preview(&state).await;
    request["action"] =
        json!({"give":{"value":MARKER,"submissionId":"first","latestStartMs":NOW_MS}});
    send(&state, &request).await.unwrap();
    request["action"] = json!({"takeBack":{}});
    let mut other = request.clone();
    other["card"]["agent"] = json!(OTHER);
    assert!(send(&state, &other).await.is_err());
    for _ in 0..2 {
        assert_eq!(
            send(&state, &request).await.unwrap()["held"]["state"],
            "taken_back"
        );
    }
    assert!(
        secret(&state, Some(300), lead_run())
            .await
            .unwrap()
            .get("value")
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_inspection_during_installation_never_reports_an_empty_card() {
    let (_root, state) = setup().await;
    let inspect = preview(&state).await;
    let gate = Arc::new(tokio::sync::Barrier::new(2));
    state.phone_hub.secrets.test().pause_install = Some(gate.clone());
    let mut give = inspect.clone();
    give["action"] =
        json!({"give":{"value":MARKER, "submissionId":"first","latestStartMs":NOW_MS}});
    let worker = state.clone();
    let attempt = tokio::spawn(async move { send(&worker, &give).await });
    tokio::time::timeout(HANG_DEADLINE, gate.wait())
        .await
        .unwrap();
    assert!(send(&state, &inspect).await.is_err());
    gate.wait().await;
    let receipt = attempt.await.unwrap().unwrap();
    assert_eq!(receipt["held"]["state"], "held");
    assert_eq!(send(&state, &inspect).await.unwrap(), receipt);
    later(&state, 3_600_001);
    assert_eq!(
        send(&state, &inspect).await.unwrap()["held"]["state"],
        "time_up"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_preview_and_give_share_the_holders_capacity() {
    let (_root, state) = setup().await;
    let mut request = preview(&state).await;
    let target = offers::direct(&state, LEAD).await;
    for n in 0..8 {
        let label = format!("key-{n}");
        let receipt = offers::send(&state, &label, offers::offer(&target, &label), None)
            .await
            .unwrap();
        assert!(receipt["accepted"]["seq"].is_u64());
    }
    assert_eq!(
        send(&state, &request).await.unwrap()["refused"]["refused"],
        "secret.no_room"
    );
    request["action"] =
        json!({"give":{"value":MARKER, "submissionId":"first","latestStartMs":NOW_MS}});
    assert_eq!(
        send(&state, &request).await.unwrap()["refused"]["refused"],
        "secret.no_room"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn take_back_before_a_delayed_give_is_never_confirmed_and_the_cutoff_holds() {
    let (_root, state) = setup().await;
    let inspect = preview(&state).await;
    let gate = Arc::new(tokio::sync::Barrier::new(2));
    state.phone_hub.secrets.test().pause_give = Some(gate.clone());
    let mut give = inspect.clone();
    give["action"] = json!({"give":{"submissionId":"one","latestStartMs":NOW_MS,"value":MARKER}});
    let worker = state.clone();
    let attempt = tokio::spawn(async move { send(&worker, &give).await });
    tokio::time::timeout(HANG_DEADLINE, gate.wait())
        .await
        .unwrap();
    let mut cancel = inspect.clone();
    cancel["action"] = json!({"takeBack":{}});
    assert!(send(&state, &cancel).await.is_err());
    later(&state, 1);
    gate.wait().await;
    assert!(attempt.await.unwrap().is_err());
    assert_eq!(send(&state, &inspect).await.unwrap()["ready"], true);
}

#[cfg(target_os = "linux")]
mod ssh;
