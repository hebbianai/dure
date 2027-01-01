//! Automatic replies use real personal stores; completed provider turns
//! are fixtures here. Provider execution is covered by the runtime smoke.
use super::*;
use crate::agent_final_response::turn::{Completed, Input};
use crate::phone_hub::personal_replies::answer;
use dure_app::{
    AgentClientMessageIdV1, AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1,
    AgentTimelineMutationV1, AgentTurnIdV1,
};
use dure_provider_profile::transcript::final_turn::InputOrigin;
use dure_team::conversation::Range;
use dure_team::host::Query;

#[path = "claude_chat_reply_tests.rs"]
mod claude;

async fn direct(mentioned: &Mentioned) -> ResourceId {
    let reply = command(
        &mentioned.state,
        None,
        &Command::OpenDm {
            with: mentioned.agent.clone(),
            via: None,
        },
    )
    .await
    .unwrap();
    serde_json::from_value(reply["reply"]["id"].clone()).unwrap()
}

async fn post(
    mentioned: &Mentioned,
    conversation: &ResourceId,
    agent: Option<&str>,
    id: &str,
    body: &str,
) -> u64 {
    command(
        &mentioned.state,
        agent,
        &Command::Post {
            conversation: conversation.clone(),
            thread: None,
            body: body.to_owned(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            client_id: client(id),
            ask: None,
            answers: None,
            replaces: None,
            signed: None,
        },
    )
    .await
    .unwrap()["reply"]["seq"]
        .as_u64()
        .unwrap()
}

async fn completed(
    mentioned: &Mentioned,
    conversation: &ResourceId,
    seqs: Vec<u64>,
    key: &str,
) -> Completed {
    let opened = mentioned.opened().await;
    let deliveries = opened
        .message_deliveries(conversation.clone(), seqs)
        .await
        .unwrap();
    let inputs = deliveries
        .into_iter()
        .map(|delivery| Input {
            taken: true,
            client_message_id: Some(mention_ids(&opened.organization, &delivery.id).input_id),
            origin: InputOrigin::Unattributed,
            by_person: false,
        })
        .collect();
    Completed {
        key: key.into(),
        started_at_ms: Some(0),
        finished_at_ms: None,
        inputs,
        inputs_complete: true,
        earlier: Vec::new(),
        response: Some("The final answer".into()),
        chat_turn_id: Some(dure_app::AgentTurnIdV1::new(key).unwrap()),
        initial_prompt_digest: None,
    }
}

async fn reply(mentioned: &Mentioned, turn: &Completed) -> bool {
    answer(
        &mentioned.state,
        &mentioned.opened().await,
        &mentioned.home(),
        &AgentIdV1::new(AGENT).unwrap(),
        turn,
    )
    .await
    .unwrap()
}

async fn messages(mentioned: &Mentioned, conversation: &ResourceId) -> Value {
    super::super::team_personal_tests::query(
        &mentioned.state,
        None,
        &Query::Messages {
            conversation: conversation.clone(),
            range: Range::Latest,
            limit: 200,
        },
    )
    .await
    .unwrap()["answer"]["with"]["messages"]
        .clone()
}

async fn read_marks(mentioned: &Mentioned, conversation: &ResourceId) -> (u64, u64) {
    let mut marks = Vec::new();
    for agent in [Some(AGENT), None] {
        let read = super::super::team_personal_tests::query(
            &mentioned.state,
            agent,
            &Query::Recent {
                kinds: vec![dure_team::conversation::ConversationKind::Dm],
                after: None,
                limit: 50,
            },
        )
        .await
        .unwrap();
        let item = read["answer"]["with"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["conversation"] == conversation.as_str())
            .unwrap();
        marks.push(item["lastReadSeq"].as_u64().unwrap());
    }
    (marks[0], marks[1])
}

#[tokio::test]
async fn old_order_scan_failure_does_not_lose_the_persons_first_alert() {
    let mut mentioned = Mentioned::start().await;
    mentioned.state.phone_hub.notices =
        crate::phone_hub::notices::Notices::new(mentioned._root.path(), true);
    let (_subscriber, mut alerts) = mentioned.state.phone_hub.notices.join().unwrap();
    let conversation = direct(&mentioned).await;
    let first = post(&mentioned, &conversation, None, "first", "One thought").await;
    let turn = completed(&mentioned, &conversation, vec![first], "provider-turn-1").await;
    // Break just the optional receipt lookup in this fixture, leaving the
    // agent, its binding and the separate personal store available.
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(mentioned._root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("ALTER TABLE agent_spawn_receipts RENAME COLUMN plan_token TO missing_token")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    assert!(reply(&mentioned, &turn).await);
    assert!(alerts.try_recv().is_ok());
    assert!(!reply(&mentioned, &turn).await);
    assert!(alerts.try_recv().is_err());
    assert_eq!(
        messages(&mentioned, &conversation)
            .await
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn a_restarted_turn_answers_its_received_stretch_once_and_leaves_a_late_message() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let first = post(&mentioned, &conversation, None, "first", "One thought").await;
    let second = post(&mentioned, &conversation, None, "second", "Its second line").await;
    let turn = completed(
        &mentioned,
        &conversation,
        vec![first, second],
        "provider-turn-1",
    )
    .await;
    let late = post(&mentioned, &conversation, None, "late", "A later thought").await;
    // Hosting is restarted while the same provider turn is still in flight.
    mentioned.restart().await;
    assert!(reply(&mentioned, &turn).await);
    mentioned.restart().await;
    assert!(!reply(&mentioned, &turn).await);
    let kept = messages(&mentioned, &conversation).await;
    let kept = kept.as_array().expect("a message page");
    assert_eq!(kept.len(), 4);
    assert_eq!(kept[3]["body"], "The final answer");
    assert!(
        kept[3]["clientId"]
            .as_str()
            .unwrap()
            .ends_with(&format!("-{second}"))
    );
    let waiting = mentioned
        .opened()
        .await
        .reply_candidates(mentioned.home(), AgentRef::new(AGENT).unwrap())
        .await
        .unwrap();
    assert_eq!(
        waiting
            .iter()
            .map(|message| message.seq)
            .collect::<Vec<_>>(),
        [late]
    );
    let opened = mentioned.opened().await;
    assert!(
        opened
            .person_message(conversation.clone(), first)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        opened
            .person_message(conversation.clone(), late)
            .await
            .unwrap()
            .is_some()
    );
    let page = super::super::team_personal_tests::query(
        &mentioned.state,
        None,
        &Query::Messages {
            conversation,
            range: Range::Latest,
            limit: 200,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        page["answer"]["with"]["receipts"],
        json!([
            { "seq": first, "status": "answered" },
            { "seq": second, "status": "answered" },
            { "seq": late, "status": "sent" },
        ])
    );
}

#[tokio::test]
async fn an_agents_own_word_after_received_message_suppresses_its_automatic_reply() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let first = post(&mentioned, &conversation, None, "first", "A question").await;
    let turn = completed(&mentioned, &conversation, vec![first], "provider-turn-1").await;
    post(
        &mentioned,
        &conversation,
        Some(AGENT),
        "said",
        "I have answered",
    )
    .await;
    assert!(!reply(&mentioned, &turn).await);
    assert_eq!(
        messages(&mentioned, &conversation)
            .await
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

/// The person took the message back from the queue, edited it and sent it
/// again: its answer still returns to the conversation it was written in.
#[tokio::test]
async fn an_edited_queued_message_is_answered_in_its_conversation() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let seq = post(&mentioned, &conversation, None, "edited", "A question").await;
    let mut turn = completed(&mentioned, &conversation, vec![seq], "turn-edited").await;
    let original = turn.inputs[0].client_message_id.clone().unwrap();

    turn.inputs[0].client_message_id = Some(format!("{original}-other"));
    assert!(!reply(&mentioned, &turn).await);
    turn.inputs[0].client_message_id = Some(format!("{original}-edited-1"));
    assert!(reply(&mentioned, &turn).await);
}

#[tokio::test]
async fn a_later_message_after_an_earlier_agent_post_still_gets_its_automatic_reply() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let first = post(&mentioned, &conversation, None, "first", "A question").await;
    let mut turn = completed(&mentioned, &conversation, vec![first], "provider-turn-1").await;
    post(
        &mentioned,
        &conversation,
        Some(AGENT),
        "interim",
        "Checking the first part",
    )
    .await;
    let later = post(&mentioned, &conversation, None, "later", "One more part").await;
    let later_turn = completed(&mentioned, &conversation, vec![later], "provider-turn-1").await;
    turn.inputs.extend(later_turn.inputs);
    assert!(reply(&mentioned, &turn).await);
    let posted = messages(&mentioned, &conversation).await;
    let list = posted.as_array().unwrap();
    assert_eq!(list.len(), 4);
    assert_eq!(list[3]["body"], "The final answer");
}

/// Another agent's `dure send` that joined the person's turn changes neither
/// where its answer goes nor how often (#4189).
#[tokio::test]
async fn a_turn_an_agents_send_joined_still_answers_the_person_once() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let seq = post(&mentioned, &conversation, None, "first", "A question").await;
    let mut turn = completed(&mentioned, &conversation, vec![seq], "provider-turn-1").await;
    turn.inputs.push(Input {
        taken: true,
        client_message_id: Some("dure-send-1".into()),
        origin: InputOrigin::Unattributed,
        by_person: false,
    });
    assert!(reply(&mentioned, &turn).await);
    assert!(!reply(&mentioned, &turn).await);
    let posted = messages(&mentioned, &conversation).await;
    let posted = posted.as_array().unwrap();
    assert_eq!(posted.len(), 2);
    assert_eq!(posted[1]["body"], "The final answer");
}

#[tokio::test]
async fn a_final_response_that_ends_with_a_question_asks_it_with_a_card() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let asked = post(&mentioned, &conversation, None, "p1", "Make the chart").await;
    let mut turn = completed(&mentioned, &conversation, vec![asked], "turn-1").await;
    turn.response = Some(
        "It is ready.\n\n```dure\nquestion: Which one goes in?\n- The chart\n- A table\n```".into(),
    );
    assert!(reply(&mentioned, &turn).await);
    // Read again, as after a restart: asked once.
    assert!(!reply(&mentioned, &turn).await);
    let kept = messages(&mentioned, &conversation).await;
    assert_eq!(kept.as_array().unwrap().len(), 2);
    assert_eq!(kept[1]["body"], "It is ready.\n\nWhich one goes in?");
    assert_eq!(kept[1]["ask"]["state"], "open");
    assert_eq!(kept[1]["ask"]["response"]["options"][1]["label"], "A table");
}

/// Waits for the files of `turn`, which are read beside the route.
async fn until_posted(mentioned: &Mentioned, turn: &Completed) {
    for _ in 0..200 {
        if reply(mentioned, turn).await {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the answer was not posted");
}

/// An agent with a chart in its working folder, and their conversation.
async fn with_a_chart() -> (Mentioned, tempfile::TempDir, ResourceId) {
    // The backend is running before the turn ends.
    crate::phone_hub::answer_files::started_at_ms();
    let mut mentioned = Mentioned::start().await;
    let agent = AgentIdV1::new(AGENT).unwrap();
    let agent = mentioned.state.store.agent(&agent).await.unwrap().unwrap();
    let workspace = mentioned.state.store.workspace(&agent.workspace_id);
    let folder = PathBuf::from(workspace.await.unwrap().unwrap().root_path);
    // The fixture keeps Dure's home and the project in one folder.
    let dure_home = tempfile::tempdir().unwrap();
    mentioned.state.home = dure_home.path().to_path_buf();
    std::fs::write(folder.join("chart.txt"), "a chart").unwrap();
    let conversation = direct(&mentioned).await;
    (mentioned, dure_home, conversation)
}

#[tokio::test]
#[cfg_attr(windows, ignore = "the files an answer names aren't sent yet (#1954)")]
async fn a_file_a_final_response_names_goes_with_it_once() {
    let (mentioned, _dure_home, conversation) = with_a_chart().await;
    let response = "It is ready.\n\n```dure\nfile: chart.txt\nfile: /etc/hosts\n```";

    let asked = post(&mentioned, &conversation, None, "p1", "Make the chart").await;
    let mut turn = completed(&mentioned, &conversation, vec![asked], "turn-1").await;
    turn.response = Some(response.into());
    turn.finished_at_ms = Some(crate::now_ms().unwrap());
    until_posted(&mentioned, &turn).await;
    assert!(!reply(&mentioned, &turn).await);
    let kept = messages(&mentioned, &conversation).await;
    assert_eq!(kept.as_array().unwrap().len(), 2);
    assert_eq!(kept[1]["attachments"].as_array().unwrap().len(), 1);
    assert_eq!(kept[1]["attachments"][0]["name"], "chart.txt");
    assert_eq!(kept[1]["attachments"][0]["bytes"], 7);
    assert_eq!(
        kept[1]["body"],
        "It is ready.\n\nFile not sent: hosts (it is outside the agent's folder and its \
         temporary folders)."
    );

    // An answer from before this backend started, read after a restart.
    let asked = post(&mentioned, &conversation, None, "p2", "Again").await;
    let mut turn = completed(&mentioned, &conversation, vec![asked], "turn-2").await;
    turn.response = Some("Here.\n\n```dure\nfile: chart.txt\n```".into());
    turn.finished_at_ms = Some(1);
    until_posted(&mentioned, &turn).await;
    let kept = messages(&mentioned, &conversation).await;
    assert_eq!(kept[3]["attachments"], Value::Null);
    let body = kept[3]["body"].as_str().unwrap();
    assert!(
        body.starts_with("Here.\n\nFile not sent: chart.txt (the answer came in late"),
        "{body}"
    );
}

#[tokio::test]
#[cfg_attr(windows, ignore = "the files an answer names aren't sent yet (#1954)")]
async fn an_answer_that_is_only_files_is_alerted_by_their_names() {
    let (mut mentioned, dure_home, conversation) = with_a_chart().await;
    mentioned.state.phone_hub.notices =
        crate::phone_hub::notices::Notices::new(dure_home.path(), true);
    let (_subscriber, mut alerts) = mentioned.state.phone_hub.notices.join().unwrap();
    let asked = post(&mentioned, &conversation, None, "p1", "Make the chart").await;
    let mut turn = completed(&mentioned, &conversation, vec![asked], "turn-1").await;
    turn.response = Some("```dure\nfile: chart.txt\n```".into());
    turn.finished_at_ms = Some(crate::now_ms().unwrap());
    until_posted(&mentioned, &turn).await;
    let kept = messages(&mentioned, &conversation).await;
    assert_eq!(kept[1]["body"], "");
    assert_eq!(kept[1]["attachments"][0]["name"], "chart.txt");
    assert_eq!(alerts.try_recv().unwrap().text, "chart.txt");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "the files an answer names aren't sent yet (#1954)")]
async fn an_answer_waits_for_its_files_and_a_notice_only_so_long() {
    use crate::phone_hub::personal_replies::{TurnAnswer, conclude};
    async fn outcome(
        mentioned: &Mentioned,
        turn: &Completed,
        files_at_most: Option<std::time::Duration>,
    ) -> TurnAnswer {
        conclude(
            &mentioned.state,
            &mentioned.opened().await,
            &mentioned.home(),
            &AgentIdV1::new(AGENT).unwrap(),
            turn,
            (None, files_at_most),
        )
        .await
        .unwrap()
    }
    let (mentioned, _dure_home, conversation) = with_a_chart().await;
    let reads = &mentioned.state.phone_hub.answer_files;
    let answer = async |key: &str| {
        let asked = post(&mentioned, &conversation, None, key, "Make the chart").await;
        let mut turn = completed(&mentioned, &conversation, vec![asked], key).await;
        turn.response = Some("Here.\n\n```dure\nfile: chart.txt\n```".into());
        turn.finished_at_ms = Some(crate::now_ms().unwrap());
        turn
    };

    // The route comes back for it.
    let held = reads.hold().await;
    let turn = answer("turn-1").await;
    assert_eq!(outcome(&mentioned, &turn, None).await, TurnAnswer::Reading);
    let kept = messages(&mentioned, &conversation).await;
    assert_eq!(kept.as_array().unwrap().len(), 1);
    drop(held);
    until_posted(&mentioned, &turn).await;
    let kept = messages(&mentioned, &conversation).await;
    assert_eq!(kept[1]["attachments"][0]["name"], "chart.txt");

    // A notice behind it is not kept waiting.
    let _held = reads.hold().await;
    let turn = answer("turn-2").await;
    let soon = Some(std::time::Duration::from_millis(10));
    assert_eq!(outcome(&mentioned, &turn, soon).await, TurnAnswer::Posted);
    let kept = messages(&mentioned, &conversation).await;
    assert_eq!(kept[3]["attachments"], Value::Null);
    assert_eq!(
        kept[3]["body"],
        "Here.\n\nFile not sent: chart.txt (reading it took too long)."
    );
}

#[tokio::test]
async fn a_question_the_host_refuses_leaves_the_final_response_as_it_was_written() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let asked = post(&mentioned, &conversation, None, "p1", "Make the chart").await;
    let mut turn = completed(&mentioned, &conversation, vec![asked], "turn-1").await;
    // One choice is no choice.
    let written = "It is ready.\n\n```dure\nquestion: Which one goes in?\n- The chart\n```";
    turn.response = Some(written.into());
    assert!(reply(&mentioned, &turn).await);
    let kept = messages(&mentioned, &conversation).await;
    assert_eq!(kept.as_array().unwrap().len(), 2);
    assert_eq!(kept[1]["body"], written);
    assert_eq!(kept[1]["ask"], Value::Null);
}

#[tokio::test]
async fn an_empty_final_response_posts_nothing() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let seq = post(&mentioned, &conversation, None, "first", "A question").await;
    let mut turn = completed(&mentioned, &conversation, vec![seq], "provider-turn-1").await;
    turn.response = Some(String::new());
    assert!(!reply(&mentioned, &turn).await);
    assert_eq!(
        messages(&mentioned, &conversation)
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn an_unreadable_inbox_receipt_never_blocks_the_watch_or_page() {
    use super::super::team_personal_tests::watch;
    let mentioned = Mentioned::start().await;
    let state = &mentioned.state;
    let conversation = direct(&mentioned).await;
    let cursor = watch(state, None).await["cursor"].clone();
    post(&mentioned, &conversation, None, "unreadable", "Still here").await;
    mentioned
        .pass(&mut Route::default(), &Turns::new(counted(0, false)))
        .await;
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(mentioned._root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    assert!(sqlx::query("UPDATE workflow_interaction_deliveries SET delivery_json = json_set(delivery_json, '$.receipt', json('{}'))")
        .execute(&pool).await.unwrap().rows_affected() > 0);
    let feed = watch(state, Some(&cursor)).await;
    let posted = feed["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["event"] == "posted")
        .unwrap();
    let page = messages(&mentioned, &conversation).await;
    for message in [posted, &page[0]] {
        assert_eq!(message["body"], "Still here");
        assert!(message.get("notDelivered").is_none());
    }
}

#[tokio::test]
async fn the_feed_waits_for_inbox_evidence_before_reporting_a_held_message() {
    use super::super::team_personal_tests::watch;
    let mentioned = Mentioned::with_wakes(vec![DeliveryOutcome::Fail(
        "hmux_input_draft_pending",
        false,
    )])
    .await;
    let state = &mentioned.state;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&AgentIdV1::new(AGENT).unwrap())
        .await
        .unwrap()
        .unwrap();
    super::super::child_result_delivery_tests::report_child(
        state,
        &authority,
        "ready",
        "waiting",
        ("none", None),
        "1",
    );
    let cursor = watch(state, None).await["cursor"].clone();
    // A channel hold belongs to an existing turn. Without the claim
    // this agent would not be among those the route revisits.
    mentioned.keep(vec![gone_claim(AGENT)], Vec::new()).await;
    mentioned
        .pass(&mut Route::default(), &Turns::new(counted(0, true)))
        .await;
    let (_, id) = mentioned.mention("In transit", "in-transit").await;
    let event = || async {
        let feed = watch(state, Some(&cursor)).await;
        feed["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["event"] == "posted")
            .unwrap()
            .clone()
    };
    assert!(event().await.get("notDelivered").is_none());
    mentioned.hold(&id, false).await;
    assert!(event().await.get("notDelivered").is_none());
    mentioned
        .pass(&mut Route::default(), &Turns::new(counted(1, false)))
        .await;
    let ids = mention_ids(&mentioned.opened().await.organization, &id);
    let progress = state
        .store
        .orchestration_message_progress(&ids.interaction_id)
        .await
        .unwrap();
    assert_eq!(
        progress[0].receipt.wake.as_ref().unwrap().state,
        agent_orchestration::contract::DeliveryWakeState::QueuedUntilNextTurn
    );
    assert_eq!(
        event().await["notDelivered"][0]["limit"],
        "delivery.waiting"
    );
}

#[tokio::test]
async fn terminal_followups_wait_only_until_a_wake_is_written_or_the_inbox_is_read() {
    use super::super::inbox_digest_tests::worker_read;
    use super::super::team_personal_tests::watch;
    use agent_orchestration::contract::{DeliveryState as Inbox, DeliveryWakeState as Wake};

    for (outcome, wake) in [
        (DeliveryOutcome::Succeed, Wake::Triggered),
        (
            DeliveryOutcome::Fail("hmux_input_draft_pending", false),
            Wake::QueuedUntilNextTurn,
        ),
        (
            DeliveryOutcome::Fail("write_uncertain", true),
            Wake::Uncertain,
        ),
    ] {
        let mentioned = Mentioned::with_wakes(vec![outcome]).await;
        let state = &mentioned.state;
        let authority = state
            .store
            .agent_checkpoint_binding_authority(&AgentIdV1::new(AGENT).unwrap())
            .await
            .unwrap()
            .unwrap();
        super::super::child_result_delivery_tests::report_child(
            state,
            &authority,
            "ready",
            "waiting",
            ("none", None),
            "1",
        );
        let conversation = direct(&mentioned).await;
        let cursor = watch(state, None).await["cursor"].clone();
        let seq = post(&mentioned, &conversation, None, "start-lookalike", "Later").await;
        let opened = mentioned.opened().await;
        let deliveries = opened
            .message_deliveries(conversation.clone(), vec![seq])
            .await
            .unwrap();
        let id = &deliveries[0].id;
        let ids = mention_ids(&opened.organization, id);
        let progress = || async {
            state
                .store
                .orchestration_message_progress(&ids.interaction_id)
                .await
                .unwrap()
        };
        let wait = || async {
            messages(&mentioned, &conversation).await[0]["notDelivered"][0]["limit"].clone()
        };
        assert!(progress().await.is_empty());
        assert_eq!(wait().await, "delivery.waiting");
        mentioned.hold(id, false).await;
        assert_eq!(wait().await, "delivery.waiting");
        mentioned
            .pass(&mut Route::default(), &Turns::new(counted(0, false)))
            .await;
        let queued = &progress().await[0].receipt;
        assert_eq!(queued.state, Inbox::Queued);
        assert_eq!(queued.wake.as_ref().unwrap().state, wake);
        let feed = watch(state, Some(&cursor)).await;
        let posted = feed["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["event"] == "posted")
            .unwrap();
        // The claim is already Uncertain while the wake is being written.
        assert_eq!(
            posted["notDelivered"][0]["limit"],
            if wake == Wake::QueuedUntilNextTurn {
                json!("delivery.waiting")
            } else {
                Value::Null
            },
            "{wake:?}"
        );
        assert_eq!(
            wait().await,
            if wake == Wake::Triggered {
                Value::Null
            } else {
                json!("delivery.waiting")
            }
        );

        let read = worker_read(state, &mentioned.context, "read", &json!(0), 128, None).await;
        assert_eq!(progress().await[0].receipt.state, Inbox::Observed);
        assert!(wait().await.is_null());
        let cursor = &read["nextCursor"];
        worker_read(state, &mentioned.context, "ack", cursor, 128, Some(cursor)).await;
        assert_eq!(progress().await[0].receipt.state, Inbox::Acknowledged);
        assert!(wait().await.is_null());
    }
}

#[tokio::test]
async fn an_answer_to_old_words_cannot_answer_an_edit_on_the_same_sequence() {
    let m = Mentioned::start().await;
    let conversation = direct(&m).await;
    let seq = post(&m, &conversation, None, "original", "One thought").await;
    m.pass(&mut Route::default(), &Turns::new(counted(0, false)))
        .await;
    let old = completed(&m, &conversation, vec![seq], "old-turn").await;
    assert!(reply(&m, &old).await);
    let edit = Command::Edit {
        conversation: conversation.clone(),
        seq,
        body: "A newer thought".into(),
        signed: None,
    };
    command(&m.state, None, &edit).await.unwrap();
    assert!(!reply(&m, &old).await);
    m.pass(&mut Route::default(), &Turns::new(counted(1, false)))
        .await;
    let current = completed(&m, &conversation, vec![seq], "new-turn").await;
    assert!(reply(&m, &current).await);
    assert!(!reply(&m, &current).await);
    let page = messages(&m, &conversation).await;
    assert_eq!(page.as_array().unwrap().len(), 3);
    assert!(
        page[2]["clientId"]
            .as_str()
            .unwrap()
            .ends_with(&format!("-{seq}"))
    );
}

#[tokio::test]
async fn a_personal_receipt_is_read_only_after_the_agent_observes_its_message() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let seq = post(&mentioned, &conversation, None, "question", "A question").await;
    let receipts = || async {
        super::super::team_personal_tests::query(
            &mentioned.state,
            None,
            &Query::Messages {
                conversation: conversation.clone(),
                range: Range::Latest,
                limit: 50,
            },
        )
        .await
        .unwrap()["answer"]["with"]["receipts"]
            .clone()
    };
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "sent" }]));
    mentioned
        .pass(&mut Route::default(), &Turns::new(counted(0, false)))
        .await;
    // Handing the wake to a terminal does not claim the model read it.
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "sent" }]));
    let opened = mentioned.opened().await;
    let deliveries = opened
        .message_deliveries(conversation.clone(), vec![seq])
        .await
        .unwrap();
    let ids = mention_ids(&opened.organization, &deliveries[0].id);
    parent_message(&mentioned.state, &mentioned.context, &ids.interaction_id).await;
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "sent" }]));
    super::super::inbox_digest_tests::worker_read(
        &mentioned.state,
        &mentioned.context,
        "read-personal-input",
        &json!(0),
        128,
        None,
    )
    .await;
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "read" }]));
    let edit = |body: &str| Command::Edit {
        conversation: conversation.clone(),
        seq,
        body: body.into(),
        signed: None,
    };
    command(&mentioned.state, None, &edit(" A  question\n"))
        .await
        .unwrap();
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "read" }]));
    for body in ["first edit", "final edit"] {
        command(&mentioned.state, None, &edit(body)).await.unwrap();
    }
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "sent" }]));
    let mut route = mentioned.restart().await;
    let [(change, _)] = &mentioned.waiting().await[..] else {
        panic!("one correction")
    };
    mentioned
        .pass(&mut route, &Turns::new(counted(1, false)))
        .await;
    let text = mentioned.message_of(change).await.to_string();
    assert!(
        text.contains("final edit") && !text.contains("first edit"),
        "{text}"
    );
    super::super::inbox_digest_tests::worker_read(
        &mentioned.state,
        &mentioned.context,
        "read-correction",
        &json!(0),
        128,
        None,
    )
    .await;
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "read" }]));
    command(
        &mentioned.state,
        None,
        &Command::Delete {
            conversation,
            seq,
            signed: None,
        },
    )
    .await
    .unwrap();
    let mut route = mentioned.restart().await;
    let [(removed, _)] = &mentioned.waiting().await[..] else {
        panic!("one retraction")
    };
    mentioned
        .pass(&mut route, &Turns::new(counted(2, false)))
        .await;
    assert!(
        mentioned
            .message_of(removed)
            .await
            .to_string()
            .contains(&format!("took message {seq} back"))
    );
    assert!(mentioned.waiting().await.is_empty());
}

#[tokio::test]
async fn an_agents_conversation_read_mark_counts_as_read_but_the_persons_does_not() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let seq = post(
        &mentioned,
        &conversation,
        None,
        "read-in-cli",
        "Read this recent message",
    )
    .await;
    let mark = Command::MarkRead {
        conversation: conversation.clone(),
        seq,
    };
    let receipts = || async {
        super::super::team_personal_tests::query(
            &mentioned.state,
            None,
            &Query::Messages {
                conversation: conversation.clone(),
                range: Range::Latest,
                limit: 50,
            },
        )
        .await
        .unwrap()["answer"]["with"]["receipts"]
            .clone()
    };
    command(&mentioned.state, None, &mark).await.unwrap();
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "sent" }]));
    command(&mentioned.state, Some(AGENT), &mark).await.unwrap();
    assert_eq!(receipts().await, json!([{ "seq": seq, "status": "read" }]));
}

#[tokio::test]
async fn personal_chat_recovers_two_delayed_answers_from_accepted_turns() {
    delayed_chat_answers(ChatCase::Delayed).await;
}

#[tokio::test]
async fn personal_chat_recovers_answers_after_the_same_conversation_resumes() {
    delayed_chat_answers(ChatCase::Resume).await;
}

#[tokio::test]
async fn personal_chat_ignores_an_interleaved_late_row() {
    delayed_chat_answers(ChatCase::LateRow).await;
}

#[tokio::test]
async fn personal_chat_working_is_quiet() {
    delayed_chat_answers(ChatCase::Working).await;
}

#[tokio::test]
async fn personal_chat_working_after_a_long_history_is_quiet() {
    delayed_chat_answers(ChatCase::LongWorking).await;
}

#[tokio::test]
async fn personal_chat_keeps_a_complete_turn_at_the_page_limit() {
    delayed_chat_answers(ChatCase::Limit).await;
}

#[derive(Clone, Copy, PartialEq)]
enum ChatCase {
    Delayed,
    Resume,
    LateRow,
    Working,
    LongWorking,
    Limit,
}

async fn delayed_chat_answers(case: ChatCase) {
    let mut mentioned = Mentioned::start().await;
    let (mut chat, provider) = chat_coordinator(&mentioned.state).await;
    let agent = chat.binding.agent_id.clone();
    mentioned.agent = add(&mentioned.state, agent.as_str(), &mentioned.notes).await;
    let dm = direct(&mentioned).await;
    let opened = mentioned.opened().await;
    for (key, text) in [("one", "First answer"), ("two", "Second answer")] {
        if key == "two" && matches!(case, ChatCase::Working | ChatCase::LongWorking) {
            crate::phone_hub::personal_replies::finish(
                &mentioned.state,
                &opened,
                &mentioned.home(),
                &agent,
                true,
            )
            .await
            .unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let seq = post(&mentioned, &dm, None, key, "Question").await;
        let delivery = opened
            .message_deliveries(dm.clone(), vec![seq])
            .await
            .unwrap()
            .remove(0);
        let ids = mention_ids(&opened.organization, &delivery.id);
        mentioned
            .keep(Vec::new(), vec![(delivery.id, Settlement::Taken)])
            .await;
        let intent = dure_app::AgentStartTurnIntentV1 {
            schema_version: 1,
            interaction_session_id: chat.binding.interaction_session_id.clone(),
            runtime: chat.binding.runtime.clone(),
            turn_id: AgentTurnIdV1::new(key).unwrap(),
            client_message_id: AgentClientMessageIdV1::new(ids.input_id).unwrap(),
            input: "Question".into(),
            requested_at_ms: chat.at_ms(),
        };
        let effect = mentioned
            .state
            .agent_conversations
            .service()
            .start_turn(provider.as_ref(), &intent, None)
            .await
            .unwrap();
        assert_eq!(effect.state, dure_app::AgentTurnEffectStateV1::Accepted);
        if key == "two" && matches!(case, ChatCase::Working | ChatCase::LongWorking) {
            let _ = crate::backend_log::take_recorded();
            mentioned
                .pass(&mut Route::default(), &Turns::new(counted(1, true)))
                .await;
            let events = crate::backend_log::take_recorded();
            assert!(
                !events
                    .iter()
                    .any(|event| event.name() == "work_step_failed"),
                "{events:?}"
            );
            return;
        }
        if key == "one" && matches!(case, ChatCase::LongWorking | ChatCase::Limit) {
            let batches = if case == ChatCase::Limit { 65 } else { 2 };
            let filler = if case == ChatCase::Limit {
                "a".into()
            } else {
                "a".repeat(1024)
            };
            for batch in 0..batches {
                let mut rows = Vec::new();
                for line in 0..64 {
                    let mut row = chat.message(
                        &format!("earlier-{batch}-{line}"),
                        AgentTimelineMessageRoleV1::Assistant,
                        &filler,
                    );
                    if let AgentTimelineMutationV1::Append { item } = &mut row {
                        item.turn_id = Some(intent.turn_id.clone());
                    }
                    rows.push(row);
                }
                chat.commit(&mentioned.state, rows).await;
            }
        }
        let mut rows = vec![
            chat.message(
                &format!("answer-{key}"),
                AgentTimelineMessageRoleV1::Assistant,
                text,
            ),
            chat.lifecycle(
                &format!("done-{key}"),
                AgentTimelineLifecycleStateV1::TurnCompleted,
            ),
        ];
        for row in &mut rows {
            if let AgentTimelineMutationV1::Append { item } = row {
                item.created_at_ms = crate::now_ms().unwrap();
                item.turn_id = Some(intent.turn_id.clone());
                item.client_message_id = Some(intent.client_message_id.clone());
            }
        }
        if key == "two" && case == ChatCase::LateRow {
            let mut late = chat.message("late", AgentTimelineMessageRoleV1::Assistant, "Late row");
            if let AgentTimelineMutationV1::Append { item } = &mut late {
                item.turn_id = Some(AgentTurnIdV1::new("one").unwrap());
            }
            rows.insert(1, late);
        }
        chat.commit(&mentioned.state, rows).await;
    }
    if case == ChatCase::Resume {
        let source = &chat.binding;
        let resumed = mentioned
            .state
            .store
            .replace_agent_interaction_runtime(&dure_app::AgentRuntimeReplacementV1 {
                schema_version: 1,
                interaction_session_id: source.interaction_session_id.clone(),
                expected_binding_revision: source.binding_revision,
                source: source.runtime.clone(),
                source_execution_profile: source.execution_profile.clone(),
                target: dure_app::AgentProviderRuntimeFenceV1 {
                    runtime_generation: "resumed-runtime".into(),
                    provider_epoch: "resumed-provider".into(),
                },
                target_execution_profile: source.execution_profile.clone(),
                provider_conversation_ref: source.provider_conversation_ref.clone(),
                replaced_at_ms: crate::now_ms().unwrap(),
                target_provider_id: None,
            })
            .await
            .unwrap();
        assert_eq!(source.timeline_epoch, resumed.timeline_epoch);
    }
    for _ in 0..3 {
        crate::phone_hub::personal_replies::finish(
            &mentioned.state,
            &opened,
            &mentioned.home(),
            &agent,
            true,
        )
        .await
        .unwrap();
    }
    let page = messages(&mentioned, &dm).await;
    if case == ChatCase::Limit {
        assert_eq!(page[2]["body"], "Second answer");
        return;
    }
    assert_eq!(page.as_array().unwrap().len(), 4, "{page}");
    assert_eq!(page[2]["body"], "First answer");
    assert_eq!(page[3]["body"], "Second answer");
}

#[tokio::test]
async fn chat_acceptance_confirms_only_the_live_input_until_the_completed_turn_proves_read() {
    let mut mentioned = Mentioned::start().await;
    let (mut chat, provider) = super::super::child_result_delivery_tests::chat_agent(
        &mentioned.state,
        "receipt-agent",
        "Receipt agent",
        "receipt-conversation",
        "receipt-interaction",
    )
    .await;
    mentioned.agent = add(&mentioned.state, "receipt-agent", &mentioned.notes).await;
    let conversation = direct(&mentioned).await;
    let seq = post(
        &mentioned,
        &conversation,
        None,
        "chat-receipt",
        "A question",
    )
    .await;
    let opened = mentioned.opened().await;
    let deliveries = opened
        .message_deliveries(conversation.clone(), vec![seq])
        .await
        .unwrap();
    let ids = mention_ids(&opened.organization, &deliveries[0].id);
    let intent = dure_app::AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: chat.binding.interaction_session_id.clone(),
        runtime: chat.binding.runtime.clone(),
        turn_id: AgentTurnIdV1::new("receipt-turn").unwrap(),
        client_message_id: AgentClientMessageIdV1::new(ids.input_id).unwrap(),
        input: "A question".into(),
        requested_at_ms: chat.at_ms(),
    };
    let effect = mentioned
        .state
        .agent_conversations
        .service()
        .start_turn(provider.as_ref(), &intent, None)
        .await
        .unwrap();
    assert_eq!(effect.state, dure_app::AgentTurnEffectStateV1::Accepted);
    let receipts = || async {
        super::super::team_personal_tests::query(
            &mentioned.state,
            None,
            &Query::Messages {
                conversation: conversation.clone(),
                range: Range::Latest,
                limit: 50,
            },
        )
        .await
        .unwrap()["answer"]["with"]["receipts"]
            .clone()
    };
    assert_eq!(
        receipts().await,
        json!([{ "seq": seq, "status": "sent", "inSession": true }])
    );
    let late = post(
        &mentioned,
        &conversation,
        None,
        "chat-receipt-late",
        "Still queued",
    )
    .await;
    assert_eq!(
        receipts().await,
        json!([
            { "seq": seq, "status": "sent", "inSession": true },
            { "seq": late, "status": "sent" },
        ])
    );
    let mut done = chat.lifecycle(
        "receipt-completed",
        AgentTimelineLifecycleStateV1::TurnCompleted,
    );
    if let AgentTimelineMutationV1::Append { item } = &mut done {
        item.turn_id = Some(intent.turn_id);
        item.client_message_id = Some(intent.client_message_id);
    }
    chat.commit(&mentioned.state, vec![done]).await;
    let completed =
        crate::agent_final_response::turn::read(&mentioned.state, &chat.binding.agent_id)
            .await
            .unwrap()
            .unwrap();
    assert!(
        !answer(
            &mentioned.state,
            &opened,
            &mentioned.home(),
            &chat.binding.agent_id,
            &completed
        )
        .await
        .unwrap()
    );
    assert_eq!(
        receipts().await,
        json!([
            { "seq": seq, "status": "read" },
            { "seq": late, "status": "sent" },
        ])
    );
}

#[tokio::test]
async fn chat_receipt_becomes_read_once_provider_commits_progress_after_input() {
    let mut mentioned = Mentioned::start().await;
    let (mut chat, provider) = super::super::child_result_delivery_tests::chat_agent(
        &mentioned.state,
        "receipt-progress-agent",
        "Receipt progress agent",
        "receipt-progress-conversation",
        "receipt-progress-interaction",
    )
    .await;
    mentioned.agent = add(&mentioned.state, "receipt-progress-agent", &mentioned.notes).await;
    let conversation = direct(&mentioned).await;
    let first = post(
        &mentioned,
        &conversation,
        None,
        "chat-progress-1",
        "First question",
    )
    .await;
    let opened = mentioned.opened().await;
    let deliveries = opened
        .message_deliveries(conversation.clone(), vec![first])
        .await
        .unwrap();
    let first_ids = mention_ids(&opened.organization, &deliveries[0].id);
    let turn_id = AgentTurnIdV1::new("progress-turn").unwrap();
    let first_intent = dure_app::AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: chat.binding.interaction_session_id.clone(),
        runtime: chat.binding.runtime.clone(),
        turn_id: turn_id.clone(),
        client_message_id: AgentClientMessageIdV1::new(first_ids.input_id).unwrap(),
        input: "First question".into(),
        requested_at_ms: chat.at_ms(),
    };
    let effect = mentioned
        .state
        .agent_conversations
        .service()
        .start_turn(provider.as_ref(), &first_intent, None)
        .await
        .unwrap();
    assert_eq!(effect.state, dure_app::AgentTurnEffectStateV1::Accepted);

    let receipts = || async {
        super::super::team_personal_tests::query(
            &mentioned.state,
            None,
            &Query::Messages {
                conversation: conversation.clone(),
                range: Range::Latest,
                limit: 50,
            },
        )
        .await
        .unwrap()["answer"]["with"]["receipts"]
            .clone()
    };

    // Acceptance alone without subsequent provider model progress stays Sent.
    assert_eq!(
        receipts().await,
        json!([{ "seq": first, "status": "sent", "inSession": true }])
    );

    // A completion event for an already-running tool does not prove the model
    // stepped on the newly admitted input.
    chat.commit(
        &mentioned.state,
        vec![AgentTimelineMutationV1::Append {
            item: dure_app::AgentTimelineItemDraftV1 {
                item_id: dure_app::AgentTimelineItemIdV1::new("prior-tool-done").unwrap(),
                turn_id: Some(turn_id.clone()),
                client_message_id: Some(first_intent.client_message_id.clone()),
                provider_message_id: None,
                body: dure_app::AgentTimelineItemBodyV1::Tool {
                    tool_call_id: "tool-old".into(),
                    name: "commandExecution".into(),
                    state: dure_app::AgentTimelineToolStateV1::Completed,
                    input: None,
                    output: None,
                },
                created_at_ms: chat.at_ms(),
            },
        }],
    )
    .await;
    assert_eq!(
        receipts().await,
        json!([{ "seq": first, "status": "sent", "inSession": true }])
    );

    // Once the provider commits an assistant message in the same turn after
    // the input's timeline sequence, Work projects Read before TurnCompleted.
    chat.commit(
        &mentioned.state,
        vec![AgentTimelineMutationV1::Append {
            item: dure_app::AgentTimelineItemDraftV1 {
                item_id: dure_app::AgentTimelineItemIdV1::new("interim-reply").unwrap(),
                turn_id: Some(turn_id.clone()),
                client_message_id: Some(first_intent.client_message_id.clone()),
                provider_message_id: None,
                body: dure_app::AgentTimelineItemBodyV1::Message {
                    role: dure_app::AgentTimelineMessageRoleV1::Assistant,
                    markdown: "Looking into the first question now.".into(),
                },
                created_at_ms: chat.at_ms(),
            },
        }],
    )
    .await;
    assert_eq!(
        receipts().await,
        json!([{ "seq": first, "status": "read" }])
    );

    // A second steered message remains Sent until new provider progress lands
    // after its own timeline sequence.
    let second = post(
        &mentioned,
        &conversation,
        None,
        "chat-progress-2",
        "Second question",
    )
    .await;
    let second_deliveries = opened
        .message_deliveries(conversation.clone(), vec![second])
        .await
        .unwrap();
    let second_ids = mention_ids(&opened.organization, &second_deliveries[0].id);
    let second_intent = dure_app::AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: chat.binding.interaction_session_id.clone(),
        runtime: chat.binding.runtime.clone(),
        turn_id: turn_id.clone(),
        client_message_id: AgentClientMessageIdV1::new(second_ids.input_id).unwrap(),
        input: "Second question".into(),
        requested_at_ms: chat.at_ms(),
    };
    let steered = mentioned
        .state
        .agent_conversations
        .service()
        .steer_turn(provider.as_ref(), &second_intent, None)
        .await
        .unwrap();
    assert_eq!(steered.state, dure_app::AgentTurnEffectStateV1::Accepted);
    assert_eq!(
        receipts().await,
        json!([
            { "seq": first, "status": "read" },
            { "seq": second, "status": "sent", "inSession": true },
        ])
    );

    chat.commit(
        &mentioned.state,
        vec![AgentTimelineMutationV1::Append {
            item: dure_app::AgentTimelineItemDraftV1 {
                item_id: dure_app::AgentTimelineItemIdV1::new("after-second-step").unwrap(),
                turn_id: Some(turn_id),
                client_message_id: Some(first_intent.client_message_id),
                provider_message_id: None,
                body: dure_app::AgentTimelineItemBodyV1::Reasoning {
                    text: "Considering the second question.".into(),
                },
                created_at_ms: chat.at_ms(),
            },
        }],
    )
    .await;
    assert_eq!(
        receipts().await,
        json!([
            { "seq": first, "status": "read" },
            { "seq": second, "status": "read" },
        ])
    );
}

/// A stopped agent that something waits for is removed: its removal names
/// it, and what waited for it is refused.
#[tokio::test]
async fn a_stopped_agent_removed_has_what_waited_for_it_refused() {
    let mut mentioned = Mentioned::start().await;
    let (chat, _provider) = super::super::child_result_delivery_tests::chat_agent(
        &mentioned.state,
        "removed-agent",
        "Removed agent",
        "removed-conversation",
        "removed-interaction",
    )
    .await;
    mentioned.agent = add(&mentioned.state, "removed-agent", &mentioned.notes).await;
    chat.stop(&mentioned.state).await;
    let conversation = direct(&mentioned).await;
    let seq = post(&mentioned, &conversation, None, "removed-1", "Still there?").await;
    let opened = mentioned.opened().await;
    let delivery = || async {
        opened
            .message_deliveries(conversation.clone(), vec![seq])
            .await
            .unwrap()[0]
            .state
    };
    let mut route = Route::default();
    pass(&mentioned.state, &opened, &mut route, &Runtimes)
        .await
        .unwrap();
    assert_eq!(delivery().await, DeliveryState::Pending);

    let mut changes = mentioned
        .state
        .agent_runtime_changes
        .feed_with_coalesce(std::time::Duration::ZERO);
    let body = crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
        schema_version: 1,
        agent_id: chat.binding.agent_id.clone(),
    };
    crate::agent_runtime_remove_apply::apply(&mentioned.state, "remove-stopped", body)
        .await
        .unwrap();
    let changed = tokio::time::timeout(std::time::Duration::from_secs(5), changes.next())
        .await
        .unwrap()
        .unwrap();
    assert!(route.runtime_changed(&changed));
    pass(&mentioned.state, &opened, &mut route, &Runtimes)
        .await
        .unwrap();
    assert_eq!(delivery().await, DeliveryState::Refused);
}

/// A Chat agent whose provider exited: what the person writes to it waits,
/// and the route rests, until its relaunched provider records its start.
#[tokio::test]
async fn a_chat_agent_takes_what_waited_once_its_provider_starts_again() {
    use crate::agent_conversation::AgentConversationNotificationKindV1 as Kind;
    use crate::phone_hub::personal_route::conversation_change;
    let mut mentioned = Mentioned::start().await;
    let (mut chat, _provider) = super::super::child_result_delivery_tests::chat_agent(
        &mentioned.state,
        "relaunched-agent",
        "Relaunched agent",
        "relaunched-conversation",
        "relaunched-interaction",
    )
    .await;
    mentioned.agent = add(&mentioned.state, "relaunched-agent", &mentioned.notes).await;
    let exited = chat.lifecycle(
        "relaunched-exited",
        AgentTimelineLifecycleStateV1::SessionExited,
    );
    chat.commit(&mentioned.state, vec![exited]).await;
    let conversation = direct(&mentioned).await;
    let seq = post(
        &mentioned,
        &conversation,
        None,
        "relaunched-1",
        "Still there?",
    )
    .await;
    let opened = mentioned.opened().await;
    let delivery = || async {
        opened
            .message_deliveries(conversation.clone(), vec![seq])
            .await
            .unwrap()[0]
            .state
    };
    let mut route = Route::default();
    let passed = pass(&mentioned.state, &opened, &mut route, &Runtimes)
        .await
        .unwrap();
    assert_eq!(passed, Passed::default());
    assert_eq!(delivery().await, DeliveryState::Pending);

    // Its relaunched provider records its start, which names it.
    let mut notifications = mentioned.state.agent_conversations.notifications();
    let ready = chat.lifecycle(
        "relaunched-ready",
        AgentTimelineLifecycleStateV1::SessionReady,
    );
    chat.commit(&mentioned.state, vec![ready]).await;
    let (notification, changed) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let notification = notifications.recv().await.unwrap();
            if let Some(changed) = conversation_change(&mentioned.state, &notification).await {
                break (notification, changed);
            }
        }
    })
    .await
    .unwrap();
    let mut streamed = notification.clone();
    streamed.kinds = vec![Kind::LiveText];
    assert!(
        conversation_change(&mentioned.state, &streamed)
            .await
            .is_none()
    );
    assert!(route.runtime_changed(&changed));
    let passed = pass(&mentioned.state, &opened, &mut route, &Runtimes)
        .await
        .unwrap();
    assert!(passed.moved, "{passed:?}");
    assert_eq!(delivery().await, DeliveryState::Taken);
}

#[tokio::test]
async fn a_chat_input_the_provider_did_not_take_does_not_get_an_answer() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let seq = post(
        &mentioned,
        &conversation,
        None,
        "refused",
        "A queued question",
    )
    .await;
    let mut turn = completed(&mentioned, &conversation, vec![seq], "provider-turn-1").await;
    turn.inputs[0].taken = false;
    assert!(!reply(&mentioned, &turn).await);
    assert_eq!(
        messages(&mentioned, &conversation)
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_completed_turn_marks_only_its_received_cutoff_as_the_agent_once() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let first = post(&mentioned, &conversation, None, "read-first", "One thought").await;
    let second = post(
        &mentioned,
        &conversation,
        None,
        "read-second",
        "Its next line",
    )
    .await;
    let mut turn = completed(&mentioned, &conversation, vec![first, second], "read-turn").await;
    turn.response = None;
    let late = post(&mentioned, &conversation, None, "read-late", "Still queued").await;
    let marks = || read_marks(&mentioned, &conversation);
    let before = marks().await;
    assert_eq!(before.0, 0);
    turn.inputs_complete = false;
    assert!(!reply(&mentioned, &turn).await);
    assert_eq!(marks().await, before, "acceptance alone proves no read");
    turn.inputs_complete = true;
    assert!(
        !reply(&mentioned, &turn).await,
        "an empty answer posts nothing"
    );
    assert_eq!(marks().await, (second, before.1));
    assert!(
        second < late,
        "the queued arrival stays beyond the read mark"
    );
    mentioned.restart().await;
    assert!(!reply(&mentioned, &turn).await);
    assert_eq!(
        marks().await,
        (second, before.1),
        "a replay changes neither mark"
    );
    assert_eq!(
        messages(&mentioned, &conversation)
            .await
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[tokio::test]
async fn recovery_discovery_is_read_only_and_runs_on_start_and_wake_not_a_timed_pass() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let seq = post(&mentioned, &conversation, None, "waiting", "Still waiting").await;
    let opened = mentioned.opened().await;
    let before = messages(&mentioned, &conversation).await;
    let marks_before = read_marks(&mentioned, &conversation).await;
    let mut route = Route::default();
    assert!(
        route
            .discover_replies(&opened, &mentioned.home())
            .await
            .unwrap()
    );
    assert!(
        !route
            .discover_replies(&opened, &mentioned.home())
            .await
            .unwrap()
    );
    route.woken();
    assert!(
        route
            .discover_replies(&opened, &mentioned.home())
            .await
            .unwrap()
    );
    assert_eq!(messages(&mentioned, &conversation).await, before);
    assert_eq!(read_marks(&mentioned, &conversation).await, marks_before);
    let deliveries = opened
        .message_deliveries(conversation, vec![seq])
        .await
        .unwrap();
    let ids = mention_ids(&opened.organization, &deliveries[0].id);
    assert!(
        mentioned
            .state
            .store
            .orchestration_message_progress(&ids.interaction_id)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn recovery_discovery_stops_after_four_pages_of_fifty_conversations() {
    let mentioned = Mentioned::start().await;
    let opened = mentioned.opened().await;
    let home = mentioned.home();
    for number in 0..201 {
        let agent = AgentRef::new(format!("recovery-{number}")).unwrap();
        let crate::team::Decided::Done((conversation, _)) = opened
            .open_with(&home, agent.clone(), format!("Worker {number}"))
            .await
            .unwrap()
        else {
            panic!("a direct conversation");
        };
        let posted = opened
            .run(
                &home,
                crate::team::Who::Person {
                    present: std::collections::BTreeSet::from([agent.clone()]),
                },
                Command::Post {
                    conversation,
                    thread: None,
                    body: "A pending question".into(),
                    mentions: Vec::new(),
                    attachments: Vec::new(),
                    client_id: client(&format!("recovery-{number}")),
                    ask: None,
                    answers: None,
                    replaces: None,
                    signed: None,
                },
            )
            .await
            .unwrap();
        assert!(matches!(posted, crate::team::Decided::Done(_)));
        assert_eq!(
            opened
                .reply_candidates(home.clone(), agent)
                .await
                .unwrap()
                .len(),
            1,
            "conversation {number} has one unanswered input"
        );
    }
    let discovered = crate::phone_hub::personal_replies::discover(&opened, &home)
        .await
        .unwrap();
    assert_eq!(discovered.len(), 200);
}

#[tokio::test]
async fn an_agents_message_page_reads_only_its_own_direct_conversation() {
    let mentioned = Mentioned::start().await;
    let own = direct(&mentioned).await;
    post(&mentioned, &own, None, "own-question", "Your question").await;
    let other = mentioned.seat("other-reader").await;
    let opened = command(
        &mentioned.state,
        None,
        &Command::OpenDm {
            with: other,
            via: None,
        },
    )
    .await
    .unwrap();
    let other: ResourceId = serde_json::from_value(opened["reply"]["id"].clone()).unwrap();
    post(
        &mentioned,
        &other,
        None,
        "private-question",
        "Another agent's question",
    )
    .await;
    let read = |conversation| Query::Messages {
        conversation,
        range: Range::Latest,
        limit: 50,
    };
    let own_page =
        super::super::team_personal_tests::query(&mentioned.state, Some(AGENT), &read(own.clone()))
            .await
            .unwrap();
    assert_eq!(
        own_page["answer"]["with"]["messages"][0]["body"],
        "Your question"
    );
    let denied = super::super::team_personal_tests::query(
        &mentioned.state,
        Some(AGENT),
        &read(other.clone()),
    )
    .await
    .unwrap();
    assert!(denied.get("refused").is_some(), "{denied}");
    let listed = super::super::team_personal_tests::query(
        &mentioned.state,
        Some(AGENT),
        &Query::Conversations {
            after: None,
            limit: 50,
        },
    )
    .await
    .unwrap();
    let ids: Vec<_> = listed["answer"]["with"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["conversation"]["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&own.as_str()));
    assert!(!ids.contains(&other.as_str()));
}

#[tokio::test]
async fn chat_reads_inputs_past_a_repeated_start_and_keeps_the_completed_turn() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (mut chat, _) = chat_coordinator(&state).await;
    let identify = |mut row: AgentTimelineMutationV1, turn: &str, input: &str| {
        if let AgentTimelineMutationV1::Append { item } = &mut row {
            item.turn_id = Some(AgentTurnIdV1::new(turn).unwrap());
            item.client_message_id = Some(AgentClientMessageIdV1::new(input).unwrap());
        }
        row
    };
    chat.commit(
        &state,
        vec![
            identify(
                chat.lifecycle("start-1", AgentTimelineLifecycleStateV1::TurnStarted),
                "turn-1",
                "team-mention-one",
            ),
            identify(
                chat.message(
                    "input-1",
                    AgentTimelineMessageRoleV1::User,
                    "The first question",
                ),
                "turn-1",
                "team-mention-one",
            ),
            identify(
                chat.lifecycle(
                    "provider-start-1",
                    AgentTimelineLifecycleStateV1::TurnStarted,
                ),
                "turn-1",
                "team-mention-one",
            ),
            identify(
                chat.message("steer-1", AgentTimelineMessageRoleV1::User, "A second line"),
                "turn-1",
                "team-mention-two",
            ),
            identify(
                chat.message(
                    "answer-1",
                    AgentTimelineMessageRoleV1::Assistant,
                    "The first answer",
                ),
                "turn-1",
                "team-mention-one",
            ),
            identify(
                chat.lifecycle("done-1", AgentTimelineLifecycleStateV1::TurnCompleted),
                "turn-1",
                "team-mention-one",
            ),
            identify(
                chat.lifecycle("start-2", AgentTimelineLifecycleStateV1::TurnStarted),
                "turn-2",
                "team-mention-three",
            ),
            identify(
                chat.message(
                    "input-2",
                    AgentTimelineMessageRoleV1::User,
                    "Still working on this",
                ),
                "turn-2",
                "team-mention-three",
            ),
        ],
    )
    .await;
    let turn = crate::agent_final_response::turn::read(&state, &chat.binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(turn.chat_turn_id.unwrap().as_str(), "turn-1");
    assert!(turn.inputs_complete);
    assert!(
        turn.inputs.iter().all(|input| !input.taken),
        "timeline rows alone do not prove acceptance"
    );
    assert_eq!(turn.response.as_deref(), Some("The first answer"));
    assert_eq!(
        turn.inputs
            .iter()
            .filter_map(|input| input.client_message_id.as_deref())
            .collect::<Vec<_>>(),
        ["team-mention-one", "team-mention-two"]
    );
}

async fn nudge(mentioned: &Mentioned, now: i64) -> bool {
    crate::phone_hub::personal_nudges::give_at(
        &mentioned.state,
        &mentioned.opened().await,
        &mentioned.home(),
        &AgentIdV1::new(AGENT).unwrap(),
        now,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn only_a_completed_work_input_without_final_text_qualifies_for_a_nudge() {
    use crate::phone_hub::personal_replies::{TurnAnswer, conclude};

    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let seq = post(&mentioned, &conversation, None, "pending", "A question").await;
    command(
        &mentioned.state,
        Some(AGENT),
        &Command::MarkRead {
            conversation: conversation.clone(),
            seq,
        },
    )
    .await
    .unwrap();
    let mut turn = completed(&mentioned, &conversation, vec![seq], "empty-turn").await;
    turn.response = None;
    async fn outcome(mentioned: &Mentioned, turn: &Completed) -> TurnAnswer {
        conclude(
            &mentioned.state,
            &mentioned.opened().await,
            &mentioned.home(),
            &AgentIdV1::new(AGENT).unwrap(),
            turn,
            (None, None),
        )
        .await
        .unwrap()
    }
    let inputs = std::mem::take(&mut turn.inputs);
    assert_eq!(outcome(&mentioned, &turn).await, TurnAnswer::Skipped);
    turn.inputs = inputs;
    turn.inputs_complete = false;
    assert_eq!(outcome(&mentioned, &turn).await, TurnAnswer::Skipped);
    turn.inputs_complete = true;
    assert_eq!(outcome(&mentioned, &turn).await, TurnAnswer::NoText);
    turn.response = Some("The answer".into());
    assert_eq!(outcome(&mentioned, &turn).await, TurnAnswer::Posted);
}

#[tokio::test]
async fn one_partial_reply_cannot_answer_two_edits_covered_by_an_older_reply() {
    let m = Mentioned::start().await;
    let conversation = direct(&m).await;
    let first = post(&m, &conversation, None, "first", "First").await;
    let second = post(&m, &conversation, None, "second", "Second").await;
    m.pass(&mut Route::default(), &Turns::new(counted(0, false)))
        .await;
    let old = completed(&m, &conversation, vec![first, second], "both").await;
    assert!(reply(&m, &old).await);
    for seq in [first, second] {
        command(
            &m.state,
            None,
            &Command::Edit {
                conversation: conversation.clone(),
                seq,
                body: format!("Edited {seq}"),
                signed: None,
            },
        )
        .await
        .unwrap();
    }
    m.pass(&mut Route::default(), &Turns::new(counted(1, false)))
        .await;
    let partial = completed(&m, &conversation, vec![first], "only-first").await;
    assert!(reply(&m, &partial).await);
    let opened = m.opened().await;
    m.state.phone_hub.personal_progress.record(
        &opened.organization,
        &conversation,
        &AgentIdV1::new(AGENT).unwrap(),
        second,
        "Checking the new words".into(),
        crate::now_ms().unwrap(),
    );
    let page = super::super::team_personal_tests::query(
        &m.state,
        None,
        &Query::Messages {
            conversation: conversation.clone(),
            range: Range::Latest,
            limit: 50,
        },
    )
    .await
    .unwrap();
    let receipts = &page["answer"]["with"]["receipts"];
    assert_eq!(receipts[0]["status"], "answered");
    assert_eq!(receipts[1]["status"], "sent");
    assert_eq!(
        page["answer"]["with"]["progress"]["summary"],
        "Checking the new words"
    );
    let mut ignored = completed(&m, &conversation, vec![second], "no-answer").await;
    ignored.response = None;
    assert!(!reply(&m, &ignored).await);
    assert!(nudge(&m, i64::MAX).await);
}

#[tokio::test]
async fn a_partial_answer_and_restart_never_nudge_the_same_stretch_twice() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let first = post(
        &mentioned,
        &conversation,
        None,
        "nudge-first",
        "One thought",
    )
    .await;
    let second = post(
        &mentioned,
        &conversation,
        None,
        "nudge-second",
        "Its next line",
    )
    .await;
    let waiting = Turns::new(counted(0, false));
    let passed = mentioned.pass(&mut Route::default(), &waiting).await;
    assert!(passed.moved, "{passed:?}");
    assert!(
        !nudge(&mentioned, i64::MAX).await,
        "a delivered but unread message cannot consume its nudge"
    );
    let mut ignored = completed(&mentioned, &conversation, vec![first, second], "no-answer").await;
    ignored.response = None;
    assert!(!reply(&mentioned, &ignored).await);
    assert_eq!(read_marks(&mentioned, &conversation).await.0, second);
    let deliveries = mentioned
        .opened()
        .await
        .message_deliveries(conversation.clone(), vec![first, second])
        .await
        .unwrap();
    assert!(
        deliveries
            .iter()
            .all(|delivery| delivery.state == DeliveryState::Taken),
        "both inputs reached the inbox: {deliveries:?}"
    );
    assert!(
        !nudge(&mentioned, 0).await,
        "a new message gets time for its answer"
    );
    assert!(nudge(&mentioned, i64::MAX).await);
    mentioned.restart().await;
    assert!(!nudge(&mentioned, i64::MAX).await);
    let partial = completed(&mentioned, &conversation, vec![first], "partial-answer").await;
    assert!(reply(&mentioned, &partial).await);
    let opened = mentioned.opened().await;
    let stretch = opened
        .unanswered_stretch(mentioned.home(), AgentRef::new(AGENT).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stretch.started, first);
    assert_eq!(stretch.first, second);
    assert_eq!(
        stretch
            .messages
            .iter()
            .map(|message| message.seq)
            .collect::<Vec<_>>(),
        [second]
    );
    mentioned.restart().await;
    assert!(
        !nudge(&mentioned, i64::MAX).await,
        "moving the first unanswered sequence is not a new stretch"
    );
    post(
        &mentioned,
        &conversation,
        Some(AGENT),
        "all-answered",
        "The rest is done.",
    )
    .await;
    assert!(!nudge(&mentioned, i64::MAX).await);
    let next = post(
        &mentioned,
        &conversation,
        None,
        "new-stretch",
        "Another thought",
    )
    .await;
    mentioned.pass(&mut Route::default(), &waiting).await;
    let mut ignored = completed(&mentioned, &conversation, vec![next], "no-next-answer").await;
    ignored.response = None;
    assert!(!reply(&mentioned, &ignored).await);
    assert!(
        nudge(&mentioned, i64::MAX).await,
        "a fully answered stretch permits a later stretch"
    );
}

#[tokio::test]
async fn a_late_message_before_a_partial_reply_keeps_the_stretch_start() {
    let mentioned = Mentioned::start().await;
    let conversation = direct(&mentioned).await;
    let first = post(
        &mentioned,
        &conversation,
        None,
        "stretch-first",
        "First line",
    )
    .await;
    let turn = completed(&mentioned, &conversation, vec![first], "turn-before-late").await;
    let late = post(
        &mentioned,
        &conversation,
        None,
        "stretch-late",
        "While you worked",
    )
    .await;
    assert!(reply(&mentioned, &turn).await);
    let stretch = mentioned
        .opened()
        .await
        .unanswered_stretch(mentioned.home(), AgentRef::new(AGENT).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stretch.started, first);
    assert_eq!(stretch.first, late);
    assert_eq!(stretch.messages[0].seq, late);
}

async fn mentioned_with_provider(provider: &'static str) -> Mentioned {
    let source_authority = SourceLaunchAuthorityFixture {
        credential_reference_id: (provider == "antigravity").then(|| "test".into()),
        source_provider_id: provider,
        agent_provider_id: ProviderIdV1::new(provider).unwrap(),
        ..SourceLaunchAuthorityFixture::default()
    };
    let (root, state, _launcher, wakes, _) = fixture_with_source_launch_authority(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 6],
        vec![ActivityOutcome::Observed("9")],
        HmuxPermissionMode::Default,
        "coordinator-terminal",
        source_authority,
    )
    .await;
    // A disposable transcript root, independent of the machine's provider state.
    let execution_profile = if provider == "antigravity" {
        let accounts = root.path().join("accounts");
        let directory = accounts.join("antigravity-test");
        dure_private_files::create_private_folders(&directory).unwrap();
        let profile = state
            .credential_profiles
            .register(
                provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                    schema_version: 1,
                    provider_id: provider.into(),
                    reference_id: "test".into(),
                    profile_directory_name: "antigravity-test".into(),
                },
            )
            .await
            .unwrap();
        AgentExecutionProfileV1::CredentialReference {
            reference_id: profile.reference_id,
            credential_generation: Some(profile.credential_generation),
        }
    } else {
        AgentExecutionProfileV1::ProviderDefault
    };
    let agent_id = AgentIdV1::new(AGENT).unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .converge_agent_checkpoint_provider_conversation(&authority, "coordinator-conversation")
        .await
        .unwrap();
    let mut run_body = existing_session_run_body();
    run_body["session"]["providerId"] = json!(provider);
    let created = invoke_orchestration(
        &state,
        "assignment-create-provider-session",
        "run.create",
        run_body,
    )
    .await;
    let context = created["receipt"]["context"].clone();
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id,
            provider_id: ProviderIdV1::new(provider).unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    state.phone_hub.host(Weak::new()).await.unwrap();
    let notes = notes(&state).await;
    let agent = add(&state, AGENT, &notes).await;
    Mentioned {
        _root: root,
        state,
        context,
        wakes,
        notes,
        agent,
    }
}

async fn read_inbox_events(mentioned: &Mentioned) -> Value {
    invoke_orchestration(
        &mentioned.state,
        "read-coordinator-inbox",
        "events.read",
        json!({
            "schemaVersion": 1,
            "authority": mentioned.context["target"]["authority"],
            "target": mentioned.context["target"],
            "participant": mentioned.context["participant"],
            "deliveryCapability": mentioned.context["deliveryCapability"],
            "endpointFence": mentioned.context["endpointFence"],
            "after": 0,
            "limit": 32,
        }),
    )
    .await["receipt"]
        .clone()
}

fn assert_command_guidance(body: &str) {
    let guidance = "Give a command the person should run in a fenced code block of its own: the \
                    exact text to paste, without `$`. Say why first.";
    assert_eq!(body.matches(guidance).count(), 1, "{body}");
}

#[tokio::test]
async fn antigravity_direct_message_gets_auto_reply_guidance_and_posts_final_transcript_turn() {
    let mentioned = mentioned_with_provider("antigravity").await;
    let conversation = direct(&mentioned).await;
    let seq = post(&mentioned, &conversation, None, "agy-q", "Check status?").await;
    let pending = mentioned.waiting().await;
    let [(delivery, _)] = pending.as_slice() else {
        panic!("one delivery waits: {pending:?}");
    };
    let turns = Turns::new(counted(1, false));
    assert!(mentioned.pass(&mut Route::default(), &turns).await.moved);

    let inbox_message = mentioned.message_of(delivery).await;
    let body = inbox_message["common"]["descriptionMarkdown"]
        .as_str()
        .unwrap();
    assert!(
        body.contains("Your final response returns to this conversation automatically"),
        "{body}"
    );
    assert_command_guidance(body);

    // No Host runs here to take the wake; derive the exact wake prompt from the committed delivery receipt as interaction_wake does.
    let ids = mention_ids(&mentioned.opened().await.organization, delivery);
    let progress = mentioned
        .state
        .store
        .orchestration_message_progress(&ids.interaction_id)
        .await
        .unwrap();
    let receipt_id = progress[0].receipt.receipt_id.as_str();
    let digest = receipt_id.strip_prefix("delivery-").unwrap_or(receipt_id);
    let wake_ref = &digest[..12];
    let wake = dure_provider_profile::transcript::inbox_wake::InboxWake::with_person_messages(
        &dure_provider_profile::transcript::inbox_wake::InboxWake::for_message(wake_ref),
        &format!(
            "Message {seq} in {}:\nCheck status?\n",
            conversation.as_str()
        ),
    );

    let state_dir = tempfile::tempdir().unwrap();
    let roots =
        dure_provider_profile::transcript::TranscriptRoots::in_state_directory(state_dir.path());
    let conv_id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let log_path = roots
        .antigravity_brain
        .join(conv_id)
        .join(".system_generated/logs/transcript_full.jsonl");
    std::fs::create_dir_all(log_path.parent().unwrap()).unwrap();
    let framed_wake = format!(
        "<USER_REQUEST>\n{wake}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-22T03:14:01+09:00.\n</ADDITIONAL_METADATA>"
    );
    std::fs::write(
        &log_path,
        format!(
            "{}\n{}\n{}\n",
            json!({
                "step_index": 1211,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "status": "DONE",
                "created_at": "2026-12-21T18:14:01Z",
                "content": framed_wake,
            }),
            json!({
                "step_index": 1212,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-21T18:14:05Z",
                "tool_calls": [{ "name": "orchestration_events_read", "args": {} }],
            }),
            json!({
                "step_index": 1218,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-21T18:14:36Z",
                "content": "Status is green.",
            }),
        ),
    )
    .unwrap();

    let parsed =
        dure_provider_profile::transcript::final_turn::read(&roots, "antigravity", conv_id)
            .unwrap()
            .expect("completed antigravity turn");
    let completed_turn = Completed {
        key: format!("native:antigravity:{conv_id}:{}", parsed.key),
        started_at_ms: Some(
            chrono::DateTime::parse_from_rfc3339(parsed.started_at.as_deref().unwrap())
                .unwrap()
                .timestamp_millis(),
        ),
        finished_at_ms: Some(
            chrono::DateTime::parse_from_rfc3339(parsed.finished_at.as_deref().unwrap())
                .unwrap()
                .timestamp_millis(),
        ),
        inputs: parsed
            .inputs
            .into_iter()
            .map(|origin| Input {
                client_message_id: None,
                by_person: origin == InputOrigin::Unattributed,
                origin,
                taken: true,
            })
            .collect(),
        inputs_complete: parsed.inputs_complete,
        earlier: Vec::new(),
        response: parsed.response,
        chat_turn_id: None,
        initial_prompt_digest: None,
    };

    assert!(reply(&mentioned, &completed_turn).await);
    let kept = messages(&mentioned, &conversation).await;
    let kept = kept.as_array().expect("message page");
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[1]["body"], "Status is green.");
    let page = super::super::team_personal_tests::query(
        &mentioned.state,
        None,
        &Query::Messages {
            conversation,
            range: Range::Latest,
            limit: 50,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        page["answer"]["with"]["receipts"],
        json!([{ "seq": seq, "status": "answered" }])
    );
}

#[tokio::test]
async fn unsupported_native_provider_gets_explicit_notify_guidance_and_nudges_once_without_spinning()
 {
    let mentioned = mentioned_with_provider("cursor").await;
    let conversation = direct(&mentioned).await;
    let seq = post(&mentioned, &conversation, None, "cur-q", "Status?").await;
    let pending = mentioned.waiting().await;
    let [(delivery, _)] = pending.as_slice() else {
        panic!("one delivery waits: {pending:?}");
    };
    let turns = Turns::new(counted(1, false));
    assert!(mentioned.pass(&mut Route::default(), &turns).await.moved);

    // The initial Work DM must tell unsupported native providers not to rely on auto-reply.
    let inbox_message = mentioned.message_of(delivery).await;
    let body = inbox_message["common"]["descriptionMarkdown"]
        .as_str()
        .unwrap();
    assert!(
        body.contains("Your terminal response is not sent to this conversation automatically"),
        "{body}"
    );
    assert!(body.contains("`dure notify -- <text>`"), "{body}");
    assert_command_guidance(body);
    assert!(
        !body.contains("returns to this conversation automatically"),
        "{body}"
    );
    // A view shows the person's words alone (#3559).
    assert_eq!(
        dure_app::work_message_preview(body).as_deref(),
        Some("Status?")
    );

    let agent_id = AgentIdV1::new(AGENT).unwrap();
    let read_err = crate::agent_final_response::turn::read(&mentioned.state, &agent_id)
        .await
        .err()
        .expect("cursor has no transcript reader");
    assert_eq!(read_err.code, "agent_runtime_native_history_unsupported");

    // Before the inbox is read, finish() does not fail, does not mark Read, and does not nudge.
    let opened = mentioned.opened().await;
    let before_read = crate::phone_hub::personal_replies::finish(
        &mentioned.state,
        &opened,
        &mentioned.home(),
        &agent_id,
        true,
    )
    .await
    .unwrap();
    assert!(!before_read.posted);
    assert!(before_read.waiting);
    assert!(!before_read.unanswered);
    assert_eq!(read_marks(&mentioned, &conversation).await.0, 0);

    // Once the agent reads its inbox, finish() advances Read and qualifies for a single nudge.
    read_inbox_events(&mentioned).await;
    let after_read = crate::phone_hub::personal_replies::finish(
        &mentioned.state,
        &opened,
        &mentioned.home(),
        &agent_id,
        true,
    )
    .await
    .unwrap();
    assert!(!after_read.posted);
    assert!(after_read.waiting);
    assert!(after_read.unanswered);
    assert_eq!(read_marks(&mentioned, &conversation).await.0, seq);

    // The single nudge also tells the unsupported native provider to reply via `dure notify`.
    assert!(nudge(&mentioned, i64::MAX).await);
    let events = read_inbox_events(&mentioned).await;
    let remind_id = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|event| event["kind"]["interactionId"].as_str())
        .find(|id| id.starts_with("message.team-remind."))
        .expect("a nudge message in the inbox");
    let remind = parent_message(&mentioned.state, &mentioned.context, remind_id).await;
    let remind_body = remind["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(
        remind_body
            .contains("Your terminal response is not sent to this conversation automatically"),
        "{remind_body}"
    );
    assert!(
        !remind_body.contains("returns to the conversation automatically"),
        "{remind_body}"
    );
    assert_command_guidance(remind_body);

    // After the single nudge is recorded, finish() stops keeping the agent in the reply loop.
    let after_nudge = crate::phone_hub::personal_replies::finish(
        &mentioned.state,
        &opened,
        &mentioned.home(),
        &agent_id,
        true,
    )
    .await
    .unwrap();
    assert!(!after_nudge.posted);
    assert!(!after_nudge.waiting);
    assert!(!after_nudge.unanswered);
}

#[tokio::test]
async fn quiet_interim_progress_updates_in_place_survives_follow_up_and_reconnect_and_delivers_final_answer_once()
 {
    let mut mentioned = Mentioned::start().await;
    let (mut chat, provider) = super::super::child_result_delivery_tests::chat_agent(
        &mentioned.state,
        "quiet-progress-agent",
        "Quiet progress agent",
        "quiet-progress-conversation",
        "quiet-progress-interaction",
    )
    .await;
    mentioned.agent = add(&mentioned.state, "quiet-progress-agent", &mentioned.notes).await;
    let conversation = direct(&mentioned).await;

    let read_page = || async {
        super::super::team_personal_tests::query(
            &mentioned.state,
            None,
            &Query::Messages {
                conversation: conversation.clone(),
                range: Range::Latest,
                limit: 50,
            },
        )
        .await
        .unwrap()["answer"]["with"]
            .clone()
    };

    // Unrelated background turn never leaks assistant text into a person's Work conversation.
    let bg_turn_id = AgentTurnIdV1::new("bg-unrelated-turn").unwrap();
    let bg_intent = dure_app::AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: chat.binding.interaction_session_id.clone(),
        runtime: chat.binding.runtime.clone(),
        turn_id: bg_turn_id.clone(),
        client_message_id: AgentClientMessageIdV1::new("background-cron-1").unwrap(),
        input: "Background cron check".into(),
        requested_at_ms: chat.at_ms(),
    };
    mentioned
        .state
        .agent_conversations
        .service()
        .start_turn(provider.as_ref(), &bg_intent, None)
        .await
        .unwrap();
    chat.commit(
        &mentioned.state,
        vec![AgentTimelineMutationV1::Append {
            item: dure_app::AgentTimelineItemDraftV1 {
                item_id: dure_app::AgentTimelineItemIdV1::new("bg-finding").unwrap(),
                turn_id: Some(bg_turn_id.clone()),
                client_message_id: Some(bg_intent.client_message_id.clone()),
                provider_message_id: None,
                body: dure_app::AgentTimelineItemBodyV1::Message {
                    role: dure_app::AgentTimelineMessageRoleV1::Assistant,
                    markdown: "Private background task note".into(),
                },
                created_at_ms: chat.at_ms(),
            },
        }],
    )
    .await;

    let first = post(
        &mentioned,
        &conversation,
        None,
        "quiet-progress-m1",
        "Investigate the retry storm",
    )
    .await;
    assert!(read_page().await.get("progress").is_none());

    // Close the unrelated background turn and start a turn linked to M1.
    chat.commit(
        &mentioned.state,
        vec![AgentTimelineMutationV1::Append {
            item: dure_app::AgentTimelineItemDraftV1 {
                item_id: dure_app::AgentTimelineItemIdV1::new("bg-done").unwrap(),
                turn_id: Some(bg_turn_id),
                client_message_id: Some(bg_intent.client_message_id),
                provider_message_id: None,
                body: dure_app::AgentTimelineItemBodyV1::Lifecycle {
                    state: dure_app::AgentTimelineLifecycleStateV1::TurnCompleted,
                    detail: None,
                },
                created_at_ms: chat.at_ms(),
            },
        }],
    )
    .await;

    let opened = mentioned.opened().await;
    let deliveries = opened
        .message_deliveries(conversation.clone(), vec![first])
        .await
        .unwrap();
    let first_ids = mention_ids(&opened.organization, &deliveries[0].id);
    let turn_id = AgentTurnIdV1::new("person-long-turn").unwrap();
    let first_intent = dure_app::AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: chat.binding.interaction_session_id.clone(),
        runtime: chat.binding.runtime.clone(),
        turn_id: turn_id.clone(),
        client_message_id: AgentClientMessageIdV1::new(first_ids.input_id).unwrap(),
        input: "Investigate the retry storm".into(),
        requested_at_ms: chat.at_ms(),
    };
    mentioned
        .state
        .agent_conversations
        .service()
        .start_turn(provider.as_ref(), &first_intent, None)
        .await
        .unwrap();

    // Reasoning and tool activity surface only a verified activity timestamp,
    // never reasoning prose, raw commands, or tool output.
    let tool_at_ms = chat.at_ms();
    chat.commit(
        &mentioned.state,
        vec![
            AgentTimelineMutationV1::Append {
                item: dure_app::AgentTimelineItemDraftV1 {
                    item_id: dure_app::AgentTimelineItemIdV1::new("step-reason").unwrap(),
                    turn_id: Some(turn_id.clone()),
                    client_message_id: Some(first_intent.client_message_id.clone()),
                    provider_message_id: None,
                    body: dure_app::AgentTimelineItemBodyV1::Reasoning {
                        text: "Secret internal chain of thought".into(),
                    },
                    created_at_ms: tool_at_ms,
                },
            },
            AgentTimelineMutationV1::Append {
                item: dure_app::AgentTimelineItemDraftV1 {
                    item_id: dure_app::AgentTimelineItemIdV1::new("step-tool").unwrap(),
                    turn_id: Some(turn_id.clone()),
                    client_message_id: Some(first_intent.client_message_id.clone()),
                    provider_message_id: None,
                    body: dure_app::AgentTimelineItemBodyV1::Tool {
                        tool_call_id: "call-1".into(),
                        name: "Bash".into(),
                        state: dure_app::AgentTimelineToolStateV1::Running,
                        input: Some(json!({ "command": "grep -rn secret ." })),
                        output: Some(json!("raw tool stdout")),
                    },
                    created_at_ms: tool_at_ms,
                },
            },
        ],
    )
    .await;
    let after_tool = read_page().await;
    assert_eq!(
        after_tool["progress"],
        json!({ "activityAtMs": tool_at_ms })
    );

    // Even committed assistant text can concern other work in this turn.
    let finding_at_ms = chat.at_ms();
    chat.commit(
        &mentioned.state,
        vec![AgentTimelineMutationV1::Append {
            item: dure_app::AgentTimelineItemDraftV1 {
                item_id: dure_app::AgentTimelineItemIdV1::new("interim-finding-1").unwrap(),
                turn_id: Some(turn_id.clone()),
                client_message_id: Some(first_intent.client_message_id.clone()),
                provider_message_id: None,
                body: dure_app::AgentTimelineItemBodyV1::Message {
                    role: dure_app::AgentTimelineMessageRoleV1::Assistant,
                    markdown:
                        "Checked retry logs: backoff loop is tight.\n\n```sh\ncargo test\n```"
                            .into(),
                },
                created_at_ms: finding_at_ms,
            },
        }],
    )
    .await;
    let after_finding = read_page().await;
    assert_eq!(
        after_finding["progress"],
        json!({ "activityAtMs": finding_at_ms })
    );

    // Person sends a follow-up during the same turn; steer it into the active turn.
    let followup = post(
        &mentioned,
        &conversation,
        None,
        "quiet-progress-m2",
        "Also check the backoff cap",
    )
    .await;
    let followup_deliveries = opened
        .message_deliveries(conversation.clone(), vec![followup])
        .await
        .unwrap();
    let followup_ids = mention_ids(&opened.organization, &followup_deliveries[0].id);
    let steer_intent = dure_app::AgentStartTurnIntentV1 {
        schema_version: 1,
        interaction_session_id: chat.binding.interaction_session_id.clone(),
        runtime: chat.binding.runtime.clone(),
        turn_id: turn_id.clone(),
        client_message_id: AgentClientMessageIdV1::new(followup_ids.input_id).unwrap(),
        input: "Also check the backoff cap".into(),
        requested_at_ms: chat.at_ms(),
    };
    mentioned
        .state
        .agent_conversations
        .service()
        .steer_turn(
            provider.as_ref(),
            &steer_intent,
            Some(dure_app::AgentInputOriginV1::Person),
        )
        .await
        .unwrap();

    assert_eq!(
        read_page().await["receipts"],
        json!([
            { "seq": first, "status": "read" },
            { "seq": followup, "status": "sent", "inSession": true },
        ])
    );
    // Explicit quiet progress via phone_hub.notify updates in place with no desktop/phone
    // alert, posts no DM bubble, and leaves the request awaiting its final answer.
    let agent_id = AgentIdV1::new("quiet-progress-agent").unwrap();
    let sender = crate::phone_hub::notices::Sender {
        agent_id: agent_id.clone(),
        key: agent_id.as_str().to_owned(),
        name: "Quiet progress agent".into(),
        project: None,
        provider: None,
        workspace_id: None,
    };
    let quiet_receipt = crate::phone_hub::personal_progress::from_agent_progress(
        &mentioned.state,
        &sender,
        "Verified backoff cap is missing; applying fix now.",
    )
    .await
    .unwrap();
    assert_eq!(quiet_receipt["status"], "kept");
    assert_eq!(quiet_receipt["alerted"], false);
    assert_eq!(quiet_receipt["progress"], true);
    assert_eq!(quiet_receipt["desktop"]["reason"], "quiet_progress");
    assert_eq!(quiet_receipt["phone"]["reason"], "quiet_progress");

    // Reconnect read shows the updated progress in place and still only the person's 2 messages.
    let after_explicit = read_page().await;
    assert_eq!(after_explicit["messages"].as_array().unwrap().len(), 2);
    assert_eq!(
        after_explicit["progress"]["summary"],
        "Verified backoff cap is missing; applying fix now."
    );

    // Completing the turn delivers the final answer to Work exactly once and clears progress.
    let final_at_ms = chat.at_ms();
    chat.commit(
        &mentioned.state,
        vec![
            AgentTimelineMutationV1::Append {
                item: dure_app::AgentTimelineItemDraftV1 {
                    item_id: dure_app::AgentTimelineItemIdV1::new("final-answer").unwrap(),
                    turn_id: Some(turn_id.clone()),
                    client_message_id: Some(steer_intent.client_message_id.clone()),
                    provider_message_id: None,
                    body: dure_app::AgentTimelineItemBodyV1::Message {
                        role: dure_app::AgentTimelineMessageRoleV1::Assistant,
                        markdown: "Fixed both the retry storm and the missing backoff cap.".into(),
                    },
                    created_at_ms: final_at_ms,
                },
            },
            AgentTimelineMutationV1::Append {
                item: dure_app::AgentTimelineItemDraftV1 {
                    item_id: dure_app::AgentTimelineItemIdV1::new("turn-done").unwrap(),
                    turn_id: Some(turn_id),
                    client_message_id: Some(steer_intent.client_message_id),
                    provider_message_id: None,
                    body: dure_app::AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::TurnCompleted,
                        detail: None,
                    },
                    created_at_ms: final_at_ms + 1,
                },
            },
        ],
    )
    .await;

    let completed = crate::agent_final_response::turn::read(&mentioned.state, &agent_id)
        .await
        .unwrap()
        .expect("completed Chat turn");
    assert!(
        answer(
            &mentioned.state,
            &opened,
            &mentioned.home(),
            &agent_id,
            &completed,
        )
        .await
        .unwrap()
    );

    // A second pass after reconnect posts nothing more.
    assert!(
        !answer(
            &mentioned.state,
            &opened,
            &mentioned.home(),
            &agent_id,
            &completed,
        )
        .await
        .unwrap()
    );

    let settled = read_page().await;
    assert!(settled.get("progress").is_none());
    let messages = settled["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 3);
    assert_eq!(
        messages[2]["body"],
        "Fixed both the retry storm and the missing backoff cap."
    );
}

#[path = "antigravity_delivery_tests.rs"]
mod antigravity_delivery;

#[tokio::test]
async fn a_read_through_two_edits_wakes_the_watch_even_at_the_old_cursor() {
    use super::super::team_personal_tests::{query, watch};
    let m = Mentioned::start().await;
    let conversation = direct(&m).await;
    let first = post(&m, &conversation, None, "first", "First").await;
    let second = post(&m, &conversation, None, "second", "Second").await;
    let read = Command::MarkRead {
        conversation: conversation.clone(),
        seq: second,
    };
    command(&m.state, Some(AGENT), &read).await.unwrap();
    for seq in [first, second] {
        command(
            &m.state,
            None,
            &Command::Edit {
                conversation: conversation.clone(),
                seq,
                body: format!("Revised {seq}"),
                signed: None,
            },
        )
        .await
        .unwrap();
    }
    m.pass(&mut Route::default(), &Turns::new(counted(0, false)))
        .await;
    let cursor = watch(&m.state, None).await["cursor"].clone();
    let reading = async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        command(&m.state, Some(AGENT), &read).await.unwrap();
    };
    let (heard, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(watch(&m.state, Some(&cursor)), reading)
    })
    .await
    .expect("the revised delivery wakes the watch");
    assert_eq!(heard["gap"], true);
    let page = query(
        &m.state,
        None,
        &Query::Messages {
            conversation,
            range: Range::Latest,
            limit: 50,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        page["answer"]["with"]["receipts"],
        json!([{"seq":first,"status":"read"},{"seq":second,"status":"read"}])
    );
}

#[tokio::test]
async fn a_post_read_deletion_reports_whether_the_agent_has_taken_the_retraction() {
    let m = Mentioned::start().await;
    let conversation = direct(&m).await;
    let seq = post(&m, &conversation, None, "first", "Read this").await;
    m.pass(&mut Route::default(), &Turns::new(counted(0, false)))
        .await;
    command(
        &m.state,
        Some(AGENT),
        &Command::MarkRead {
            conversation: conversation.clone(),
            seq,
        },
    )
    .await
    .unwrap();
    let page = || async {
        super::super::team_personal_tests::query(
            &m.state,
            None,
            &Query::Messages {
                conversation: conversation.clone(),
                range: Range::Latest,
                limit: 50,
            },
        )
        .await
        .unwrap()["answer"]["with"]["agentDeliveries"][0]
            .clone()
    };
    command(
        &m.state,
        None,
        &Command::Edit {
            conversation: conversation.clone(),
            seq,
            body: "Revised".into(),
            signed: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(page().await["previouslyTaken"], true);
    command(
        &m.state,
        None,
        &Command::Delete {
            conversation: conversation.clone(),
            seq,
            signed: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(page().await["retractionTaken"], false);
    let mut route = m.restart().await;
    m.pass(&mut route, &Turns::new(counted(1, false))).await;
    assert_eq!(page().await["retractionTaken"], false);
    read_inbox_events(&m).await;
    assert_eq!(page().await["retractionTaken"], true);
}

#[tokio::test]
async fn a_turn_on_a_later_message_cannot_read_or_answer_an_earlier_edit() {
    let m = Mentioned::start().await;
    let conversation = direct(&m).await;
    let first = post(&m, &conversation, None, "first", "First").await;
    m.pass(&mut Route::default(), &Turns::new(counted(0, false)))
        .await;
    let old = completed(&m, &conversation, vec![first], "first-turn").await;
    assert!(reply(&m, &old).await);
    let later = post(&m, &conversation, None, "later", "Next").await;
    assert_eq!(later, 3);
    m.pass(&mut Route::default(), &Turns::new(counted(1, false)))
        .await;
    let middle = completed(&m, &conversation, vec![later], "middle").await;
    command(
        &m.state,
        None,
        &Command::Edit {
            conversation: conversation.clone(),
            seq: first,
            body: "New first".into(),
            signed: None,
        },
    )
    .await
    .unwrap();
    m.pass(&mut Route::default(), &Turns::new(counted(2, false)))
        .await;
    assert!(reply(&m, &middle).await);
    let status = || async {
        super::super::team_personal_tests::query(
            &m.state,
            None,
            &Query::Messages {
                conversation: conversation.clone(),
                range: Range::Latest,
                limit: 50,
            },
        )
        .await
        .unwrap()["answer"]["with"]["receipts"]
            .clone()
    };
    let current = m
        .opened()
        .await
        .message_deliveries(conversation.clone(), vec![first])
        .await
        .unwrap();
    assert_eq!(current[0].state, DeliveryState::Taken);
    assert!(!current[0].update.as_ref().unwrap().read);
    assert_eq!(
        status().await,
        json!([{"seq":first,"status":"sent"},{"seq":later,"status":"answered"}])
    );
    let next = completed(&m, &conversation, vec![first], "new-first").await;
    assert!(reply(&m, &next).await);
    assert_eq!(status().await[0]["status"], "answered");
    assert_eq!(
        messages(&m, &conversation).await.as_array().unwrap().len(),
        5
    );
    assert!(!reply(&m, &next).await);
}

#[tokio::test]
async fn a_reminder_for_the_remaining_edit_keeps_its_answer() {
    let m = Mentioned::start().await;
    let conversation = direct(&m).await;
    let first = post(&m, &conversation, None, "first", "First").await;
    let second = post(&m, &conversation, None, "second", "Second").await;
    m.pass(&mut Route::default(), &Turns::new(counted(0, false)))
        .await;
    let old = completed(&m, &conversation, vec![first, second], "both").await;
    assert!(reply(&m, &old).await);
    command(
        &m.state,
        None,
        &Command::Edit {
            conversation: conversation.clone(),
            seq: second,
            body: "Changed second".into(),
            signed: None,
        },
    )
    .await
    .unwrap();
    m.pass(&mut Route::default(), &Turns::new(counted(1, false)))
        .await;
    let mut ignored = completed(&m, &conversation, vec![second], "ignored").await;
    ignored.response = None;
    assert!(!reply(&m, &ignored).await);
    let stretch = m
        .opened()
        .await
        .unanswered_stretch(m.home(), AgentRef::new(AGENT).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stretch.first, second);
    assert!(stretch.revision.is_some());
    assert!(nudge(&m, i64::MAX).await);
    let events = read_inbox_events(&m).await;
    let id = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|event| event["kind"]["interactionId"].as_str())
        .find_map(|id| id.strip_prefix("message.team-remind."))
        .unwrap();
    let mut turn = completed(&m, &conversation, vec![second], "reminded").await;
    turn.inputs[0].client_message_id = Some(format!("team-mention-remind-{id}"));
    assert!(reply(&m, &turn).await);
    assert!(!nudge(&m, i64::MAX).await);
}

#[tokio::test]
async fn a_completed_chat_input_acknowledges_only_its_own_retraction() {
    let m = Mentioned::start().await;
    let conversation = direct(&m).await;
    let seq = post(&m, &conversation, None, "first", "First").await;
    m.pass(&mut Route::default(), &Turns::new(counted(0, false)))
        .await;
    let original = completed(&m, &conversation, vec![seq], "original").await;
    assert!(reply(&m, &original).await);
    command(
        &m.state,
        None,
        &Command::Delete {
            conversation: conversation.clone(),
            seq,
            signed: None,
        },
    )
    .await
    .unwrap();
    m.pass(&mut Route::default(), &Turns::new(counted(1, false)))
        .await;
    let told = || async {
        let delivery = m
            .opened()
            .await
            .message_deliveries(conversation.clone(), vec![seq])
            .await
            .unwrap();
        delivery[0].update.as_ref().unwrap().read
    };
    assert!(!reply(&m, &original).await);
    assert!(!told().await);
    let retract = completed(&m, &conversation, vec![seq], "retracted").await;
    assert!(!reply(&m, &retract).await);
    assert!(told().await);
    assert_eq!(
        messages(&m, &conversation).await.as_array().unwrap().len(),
        2
    );
}
