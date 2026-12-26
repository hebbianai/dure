use super::*;

pub(super) async fn send(
    state: &ServiceState,
    id: &str,
    body: Value,
    process: Option<u32>,
) -> Result<Value, BackendDispatchError> {
    let peer = process.map(made_up);
    personal_secret::dispatch(
        state,
        peer.as_ref(),
        &body,
        id,
        &[
            personal_secret::SEND_FIRST.to_owned(),
            personal_secret::RELEASE_ONCE.to_owned(),
        ],
    )
    .await
}

pub(super) async fn direct(state: &ServiceState, agent: &str) -> Value {
    let opened = personal(
        state,
        "team.personal_open",
        json!({"schemaVersion":1,"agentId":agent}),
    )
    .await
    .unwrap();
    json!({"conversation":opened["conversation"],"agentId":agent})
}

pub(super) fn offer(target: &Value, label: &str) -> Value {
    json!({"schemaVersion":1,"sendFirst":{"target":target,"label":label,"value":MARKER}})
}

fn inspect(target: &Value, seq: &Value) -> Value {
    json!({"schemaVersion":1,"offer":{"conversation":target["conversation"],"seq":seq}})
}

#[tokio::test(flavor = "multi_thread")]
async fn the_person_sends_first_and_only_the_named_agent_can_choose_one_command() {
    let (_root, state) = setup().await;
    let target = direct(&state, LEAD).await;
    let other = direct(&state, OTHER).await;
    let preview = json!({"schemaVersion":1,"preview":target});
    assert!(secret(&state, None, preview.clone()).await.is_err());
    assert!(send(&state, "check", preview, None).await.unwrap()["ready"] == true);
    let mut wrong = target.clone();
    wrong["agentId"] = json!(OTHER);
    for body in [
        json!({"schemaVersion":1,"preview":wrong}),
        offer(&wrong, "npm token"),
    ] {
        assert!(
            send(&state, "wrong", body, None).await.unwrap()["refused"]["refused"]
                == "secret.target_unavailable"
        );
    }
    let body = offer(&target, "npm token");
    assert!(secret(&state, None, body.clone()).await.is_err());
    let receipt = send(&state, "one", body.clone(), None).await.unwrap();
    let seq = &receipt["accepted"]["seq"];
    assert!(seq.is_u64() && receipt["accepted"]["submissionId"] == "one");
    assert!(send(&state, "one", body.clone(), None).await.unwrap() == receipt);
    let mut changed = body.clone();
    changed["sendFirst"]["value"] = json!("different");
    for (id, request) in [
        ("one", changed),
        ("one", offer(&target, "other")),
        ("two", body.clone()),
    ] {
        assert!(send(&state, id, request, None).await.unwrap()["refused"].is_object());
    }
    let read = inspect(&target, seq);
    assert!(
        send(&state, "read", inspect(&other, seq), None)
            .await
            .is_err()
    );
    let held = send(&state, "read", read.clone(), None).await.unwrap();
    assert!(held["cards"][0]["state"] == "held" && held["offer"]["source"] == "computer");
    assert!(held["offer"]["command"].is_null() && !held.to_string().contains(MARKER));
    assert!(secret(&state, Some(300), lead_run()).await.is_err());
    assert!(
        send(&state, "outside", lead_run(), Some(600))
            .await
            .is_err()
    );
    for command in ["bad\ncommand", "invisible\u{202e}", MARKER] {
        assert!(
            send(
                &state,
                "invalid",
                run(LEAD, "KEY", command, "/work"),
                Some(300)
            )
            .await
            .is_err()
        );
    }
    later(&state, 42);
    let released = send(&state, "run", lead_run(), Some(300)).await.unwrap();
    assert!(released["value"] == MARKER && released["card"]["seq"] == *seq);
    let retry = send(&state, "one", body.clone(), None).await.unwrap();
    assert!(retry["unconfirmed"] == json!({"conversation":target["conversation"],"seq":seq}));
    assert!(retry.get("accepted").is_none());
    assert!(send(&state, "again", lead_run(), Some(300)).await.unwrap()["asked"].is_object());
    let messages = timeline(&state, &target["conversation"]).await;
    assert!(!messages.iter().any(|it| it.to_string().contains(MARKER)));
    let card = messages
        .iter()
        .find(|it| it["seq"] == *seq)
        .unwrap()
        .to_string();
    assert!(!card.contains("npm publish") && !card.contains("secretOffer"));
    let mut state = Arc::try_unwrap(state).ok().unwrap();
    state.phone_hub.secrets = Default::default();
    let record = send(&state, "read", read, None).await.unwrap();
    assert!(
        record["offer"]["command"] == "npm publish"
            && record["cards"][0]["endedAtMs"] == NOW_MS + 42
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_offer_leaves_a_choice_open_and_keeps_its_receipt() {
    use super::super::kept_notice_tests::{asking, notify};

    for count in [1, 2] {
        let (_root, state) = setup().await;
        let target = direct(&state, LEAD).await;
        let conversation = &target["conversation"];
        let mut questions = Vec::new();
        for text in ["Which way?", "Which day?"].into_iter().take(count) {
            let answer = notify(&state, asking(LEAD, text)).await;
            let question = &answer["result"]["kept"];
            assert_eq!(question["conversation"], *conversation);
            questions.push(question["seq"].as_u64().unwrap());
        }

        let request = offer(&target, "Publish");
        let receipt = send(&state, "first", request.clone(), None).await.unwrap();
        let seq = receipt["accepted"]["seq"].as_u64().unwrap();
        let page = timeline(&state, conversation).await;
        let row = |seq: u64| page.iter().find(|it| it["seq"] == seq).unwrap();
        for &question in &questions {
            assert_eq!(row(question)["ask"]["state"], "open");
        }
        assert!(row(seq)["answers"].is_null());
        assert!(send(&state, "first", request, None).await.unwrap() == receipt);

        // Plain words answer just one open question. With two, nothing is guessed.
        let words = json!({"schemaVersion":1,"command":{
            "do":"post", "conversation":conversation, "clientId":"words", "body":"Keep going"
        }});
        let reply = personal(&state, "team.personal_command", words)
            .await
            .unwrap();
        assert!(reply["reply"]["seq"].is_u64());
        let page = timeline(&state, conversation).await;
        for question in questions {
            let row = page.iter().find(|it| it["seq"] == question).unwrap();
            assert_eq!(
                row["ask"]["state"],
                if count == 1 { "answered" } else { "open" }
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_offer_does_not_answer_a_question_and_shares_its_capacity() {
    let (_root, state) = setup().await;
    let card = asked(&state).await;
    let target = direct(&state, LEAD).await;
    for label in [MARKER, "", "npm token", "\u{200b}", " leading"] {
        assert!(
            send(&state, "collision", offer(&target, label), None)
                .await
                .unwrap()["refused"]
                .is_object()
        );
    }
    secret(&state, None, give(&card, MARKER)).await.unwrap();
    let mut last = Value::Null;
    for number in 1..8 {
        let label = format!("key-{number}");
        last = send(&state, &label, offer(&target, &label), None)
            .await
            .unwrap();
        assert!(last["accepted"]["seq"].is_u64());
    }
    let check = json!({"schemaVersion":1,"preview":target});
    for body in [check.clone(), offer(&target, "full")] {
        assert!(
            send(&state, "full", body, None).await.unwrap()["refused"]["refused"]
                == "secret.no_room"
        );
    }
    let seq = &last["accepted"]["seq"];
    let remove = json!({"schemaVersion":1,"command":{"do":"delete","conversation":target["conversation"],"seq":seq}});
    let deleted = personal(&state, "team.personal_command", remove)
        .await
        .unwrap();
    assert!(deleted["refused"].is_null());
    let erased = send(&state, "key-7", offer(&target, "key-7"), None)
        .await
        .unwrap();
    assert!(erased["unconfirmed"]["seq"] == *seq);
    let replacement = send(&state, "replace", offer(&target, "key-7"), None)
        .await
        .unwrap();
    let seq = &replacement["accepted"]["seq"];
    assert!(seq.is_u64());
    let back =
        json!({"schemaVersion":1,"takeBack":{"conversation":target["conversation"],"seq":seq}});
    assert!(secret(&state, None, back).await.unwrap()["takenBack"] == true);
    let retry = send(&state, "replace", offer(&target, "key-7"), None)
        .await
        .unwrap();
    assert!(retry["unconfirmed"]["seq"] == *seq);
    assert!(
        send(&state, "read", inspect(&target, seq), None)
            .await
            .unwrap()["cards"][0]["state"]
            == "taken_back"
    );
    assert!(send(&state, "check", check, None).await.unwrap()["ready"] == true);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_simultaneous_retry_creates_one_card_and_a_restart_never_reinstalls_the_value() {
    let (_root, state) = setup().await;
    let target = direct(&state, LEAD).await;
    let request = offer(&target, "npm token");
    let id = "app-6a3dd9f8344eec9da37a745edbb06c98";
    let (first, second) = tokio::join!(
        send(&state, id, request.clone(), None),
        send(&state, id, request.clone(), None)
    );
    let replies = [first.unwrap(), second.unwrap()];
    let receipt = replies.iter().find_map(|r| r.get("accepted")).unwrap();
    let seq = &receipt["seq"];
    assert!(
        replies
            .iter()
            .all(|r| r["accepted"] == *receipt || r["unconfirmed"]["seq"] == *seq)
    );
    let messages = timeline(&state, &target["conversation"]).await;
    assert_eq!(messages.len(), 1);
    assert!(!messages[0].to_string().contains(id));
    let mut state = Arc::try_unwrap(state).ok().unwrap();
    state.phone_hub.secrets = Default::default();
    let retry = send(&state, id, request, None).await.unwrap();
    assert!(retry["unconfirmed"]["seq"] == *seq);
    assert!(
        send(&state, "read", inspect(&target, seq), None)
            .await
            .unwrap()["cards"]
            == json!([])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_current_root_of_the_same_agent_can_use_an_offer_after_a_session_change() {
    let (_root, state) = setup().await;
    let target = direct(&state, LEAD).await;
    state.phone_hub.secrets.test().roots.remove(LEAD);
    let check = json!({"schemaVersion":1,"preview":target});
    assert!(
        send(&state, "check", check, None).await.unwrap()["refused"]["refused"]
            == "secret.target_unavailable"
    );
    let request = offer(&target, "npm token");
    assert!(send(&state, "early", request.clone(), None).await.unwrap()["refused"].is_object());
    computer(&state);
    let receipt = send(&state, "send", request, None).await.unwrap();
    assert!(receipt["accepted"]["seq"].is_u64());
    state
        .phone_hub
        .secrets
        .test()
        .roots
        .insert(LEAD.into(), made_up(700).0);
    assert!(send(&state, "old", lead_run(), Some(300)).await.is_err());
    let other = run(OTHER, "NPM_TOKEN", "npm publish", "/work/site");
    assert!(
        send(&state, "another", other, Some(600))
            .await
            .unwrap()
            .get("value")
            .is_none()
    );
    let released = send(&state, "new", lead_run(), Some(700)).await.unwrap();
    assert!(released["value"] == MARKER);
}

#[tokio::test(flavor = "multi_thread")]
async fn removal_between_resolution_and_reservation_leaves_nothing_held() {
    let (_root, state) = setup().await;
    let chat = agent_to_remove(&state).await;
    let target = direct(&state, GONE).await;
    let pause = Arc::new(tokio::sync::Barrier::new(2));
    state.phone_hub.secrets.test().pause_give = Some(pause.clone());
    let remove = async {
        pause.wait().await;
        chat.stop(&state).await;
        let body = crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: chat.binding.agent_id.clone(),
        };
        crate::agent_runtime_remove_apply::apply(&state, "remove-gone", body)
            .await
            .unwrap();
        pause.wait().await;
    };
    let (result, ()) = tokio::join!(
        send(&state, "offer", offer(&target, "npm token"), None),
        remove
    );
    let receipt = result.unwrap();
    let seq = &receipt["unconfirmed"]["seq"];
    assert!(seq.is_u64() && receipt.get("accepted").is_none());
    let card = send(&state, "read", inspect(&target, seq), None)
        .await
        .unwrap();
    assert!(card["cards"] == json!([]));
}
