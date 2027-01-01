use super::*;
use dure_backend_client::{SERVER_KEPT, SERVER_ONCE};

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

const ENTRY: &str = "0123456789abcdef0123456789abcdef";
const PROJECT: &str = "/work/lookup";

async fn remote(state: &ServiceState, mut body: Value) -> Result<Value, BackendDispatchError> {
    body["schemaVersion"] = json!(1);
    body["generation"] = json!(state.descriptor.generation);
    personal_secret::dispatch(
        state,
        None,
        &body,
        "request",
        &[SERVER_ONCE.to_owned(), SERVER_KEPT.to_owned()],
    )
    .await
}

fn ahead(target: &Value, once: bool) -> Value {
    let mut body = offers::offer(target, "npm token");
    if !once {
        body["sendFirst"]["deadlineMs"] = json!(NOW_MS + 7_200_000);
    }
    body["latestStartMs"] = json!(NOW_MS);
    body["submissionId"] = json!("ahead");
    body["kept"] = json!({"entry":ENTRY, "project":PROJECT});
    body
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_entry_covers_its_card_and_timed_offer_and_ends_both() {
    let (root, state) = setup().await;
    let mut request = preview(&state).await;
    assert!(
        send(&state, &request)
            .await
            .unwrap()
            .get("project")
            .is_none()
    );
    assert_eq!(
        remote(&state, request.clone()).await.unwrap()["project"],
        PROJECT
    );
    request["action"] =
        json!({"give":{"value":MARKER,"submissionId":"first","latestStartMs":NOW_MS}});
    request["kept"] = json!({"project":PROJECT, "entry":ENTRY});
    assert!(send(&state, &request).await.is_err());
    let result = remote(&state, request.clone()).await.unwrap();
    assert_eq!(result["held"]["state"], "held");
    assert!(!result.to_string().contains(ENTRY));
    let card = &request["card"];
    let reference = json!({"conversation":card["conversation"],"seq":card["seq"]});
    assert!(remote(&state, json!({"offer":reference})).await.is_err());
    assert!(remote(&state, json!({"takeBack":reference})).await.is_err());
    let other = offers::direct(&state, OTHER).await;
    let preview = remote(&state, json!({"preview":other})).await.unwrap();
    assert_eq!(preview["project"], PROJECT);
    assert!(preview["agent"].is_string());
    let result = remote(&state, ahead(&other, false)).await.unwrap();
    let seq = &result["accepted"]["seq"];
    assert!(seq.is_u64());
    let read = json!({"offer":{"conversation":other["conversation"], "seq":seq, "until":true}});
    assert_eq!(
        remote(&state, read.clone()).await.unwrap()["cards"][0]["state"],
        "held"
    );
    for _ in 0..2 {
        assert_eq!(
            remote(&state, json!({"endKept":ENTRY})).await.unwrap()["ended"],
            true
        );
    }
    assert_eq!(
        remote(&state, read).await.unwrap()["cards"][0]["state"],
        "taken_back"
    );
    request["action"] = json!({"inspect":{}});
    request.as_object_mut().unwrap().remove("kept");
    assert_eq!(
        remote(&state, request).await.unwrap()["held"]["state"],
        "taken_back"
    );
    assert!(secret(&state, Some(300), lead_run()).await.unwrap()["value"].is_null());
    check_files(root.path(), MARKER.as_bytes());
    check_files(root.path(), ENTRY.as_bytes());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_move_blocks_both_new_and_outstanding_gives() {
    for card in [true, false] {
        let (_root, state) = setup().await;
        let body = if card {
            let mut request = preview(&state).await;
            request["action"] =
                json!({"give":{"value":MARKER,"submissionId":"first","latestStartMs":NOW_MS}});
            request["kept"] = json!({"project":PROJECT, "entry":ENTRY});
            request
        } else {
            ahead(&offers::direct(&state, LEAD).await, false)
        };
        let mut changed = body.clone();
        changed["kept"]["project"] = json!("/work/site");
        assert!(
            !remote(&state, changed)
                .await
                .is_ok_and(|reply| reply["refused"].is_null())
        );
        let receipt = remote(&state, body).await.unwrap();
        assert!(receipt["held"].is_object() || receipt["accepted"].is_object());
        let id = ProjectIdV1::new("lookup-project").unwrap();
        let mut project = state.store.project(&id).await.unwrap().unwrap();
        project.root_path = "/work/site".into();
        project.updated_at_ms += 1;
        state.store.upsert_project(&project).await.unwrap();
        assert!(timed_offers::attempt(&state, "npm publish").await.is_err());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn revocation_blocks_a_delayed_offer_and_a_pending_release() {
    for pause_release in [false, true] {
        let (_root, state) = setup().await;
        let target = offers::direct(&state, LEAD).await;
        let gate = Arc::new(tokio::sync::Barrier::new(2));
        let end = async {
            tokio::time::timeout(HANG_DEADLINE, gate.wait())
                .await
                .unwrap();
            assert_eq!(
                remote(&state, json!({"endKept":ENTRY})).await.unwrap()["ended"],
                true
            );
            gate.wait().await;
        };
        let post = ahead(&target, false);
        if pause_release {
            assert!(remote(&state, post).await.unwrap()["accepted"].is_object());
            state.phone_hub.secrets.test().pause_use = Some(gate.clone());
            let (release, ()) = tokio::join!(timed_offers::attempt(&state, "npm publish"), end);
            assert!(release.is_err());
        } else {
            state.phone_hub.secrets.test().pause_give = Some(gate.clone());
            let (give, ()) = tokio::join!(remote(&state, post), end);
            assert!(give.unwrap()["refused"].is_object());
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_offer_checks_admission_and_allows_only_one_use_for_once() {
    let (_root, state) = setup().await;
    let target = offers::direct(&state, LEAD).await;
    let post = ahead(&target, true);
    let mut late = post.clone();
    late["latestStartMs"] = json!(NOW_MS - 1);
    assert!(remote(&state, late).await.unwrap()["refused"].is_object());
    let first = remote(&state, post.clone()).await.unwrap();
    assert!(first["accepted"]["seq"].is_u64());
    let messages = timeline(&state, &target["conversation"]).await;
    let offer = messages
        .iter()
        .find(|message| message["seq"] == first["accepted"]["seq"])
        .unwrap();
    let id = offer["clientId"]
        .as_str()
        .unwrap()
        .strip_prefix("offer-")
        .unwrap();
    assert!(
        id.len() == 32
            && id
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    );
    let reference = json!({"conversation":target["conversation"], "seq":first["accepted"]["seq"]});
    let read = remote(&state, json!({"offer":reference})).await.unwrap();
    assert_eq!(read["nowMs"], NOW_MS);
    assert!(read["offer"].get("uses").is_none());
    assert!(read["offer"].get("earlier").is_none());
    let take = json!({"takeBack":reference});
    assert_eq!(remote(&state, post).await.unwrap(), first);
    assert_eq!(
        timed_offers::attempt(&state, "first").await.unwrap()["value"],
        MARKER
    );
    assert!(remote(&state, take).await.is_err());
    assert!(timed_offers::attempt(&state, "second").await.unwrap()["value"].is_null());
}

#[tokio::test(flavor = "multi_thread")]
async fn checking_a_lost_offer_only_finds_the_committed_submission_in_its_conversation() {
    let (_root, state) = setup().await;
    let target = offers::direct(&state, LEAD).await;
    let check = json!({"checkOffer":{"target":target,"submissionId":"ahead"}});
    assert_eq!(
        remote(&state, check.clone()).await.unwrap(),
        json!({"schemaVersion":1,"seq":null,"nowMs":NOW_MS})
    );
    let sent = remote(&state, ahead(&target, true)).await.unwrap();
    let seq = &sent["accepted"]["seq"];
    assert!(seq.is_u64());
    assert_eq!(remote(&state, check.clone()).await.unwrap()["seq"], *seq);
    for field in [
        "/checkOffer/submissionId",
        "/checkOffer/target/agentId",
        "/checkOffer/target/conversation",
    ] {
        let mut wrong = check.clone();
        *wrong.pointer_mut(field).unwrap() = json!(OTHER);
        assert!(remote(&state, wrong).await.unwrap()["seq"].is_null());
    }
    assert_eq!(
        timed_offers::attempt(&state, "one").await.unwrap()["value"],
        MARKER
    );
    assert_eq!(remote(&state, check).await.unwrap()["seq"], *seq);
    assert!(timed_offers::attempt(&state, "two").await.unwrap()["value"].is_null());
}
