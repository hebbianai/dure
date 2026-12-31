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
    give["action"] = json!({"give":{"value":MARKER, "submissionId":"first"}});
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
    assert_eq!(send(&state, &inspect).await.unwrap()["ready"], false);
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
    request["action"] = json!({"give":{"value":MARKER,"submissionId":"first"}});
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
