//! The real Run journal and Work store, with a completed native turn fixture.
use super::*;
use crate::agent_final_response::turn::Completed;
use crate::phone_hub::personal_replies::answer;
use crate::workflow_tests::{
    runtime_native_rehost_tests::ready_hmux_session_json, team_personal_tests::watch,
};

struct TerminalStart {
    _root: TempDir,
    state: Arc<ServiceState>,
    sent: Value,
    session: WorkflowSessionGenerationV1,
    cursor: Value,
}

async fn terminal_start(outcome: DeliveryOutcome) -> TerminalStart {
    let (root, mut state, _, deliverer) = backend().await;
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude",
        root.path().join("codex-fixture").to_str().unwrap(),
        false,
    ));
    *deliverer.outcomes.lock().unwrap() = VecDeque::from([outcome]);
    let cursor = watch(&state, None).await["cursor"].clone();
    trust_in_claude(root.path(), root.path());
    let mut request = note(
        "terminal-start",
        json!({"kind":"folder","path":root.path()}),
    );
    request["providerId"] = json!("claude");
    let sent = start(&state, request).await.unwrap();
    let session = deliverer.requests()[0].session.clone();
    TerminalStart {
        _root: root,
        state: Arc::new(state),
        sent,
        session,
        cursor,
    }
}

impl TerminalStart {
    async fn held() -> Self {
        terminal_start(DeliveryOutcome::Fail(
            workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START,
            true,
        ))
        .await
    }

    async fn page(&self) -> Vec<Value> {
        messages(
            &self.state,
            self.sent["conversation"]["conversation"].clone(),
        )
        .await
    }

    fn report(&self, activity: &str, attention: &str, turns: u64) {
        let mut shown = ready_hmux_session_json(&self.session, "first-conversation", None, Some(3));
        let runtime = &mut shown["agentRuntimeState"];
        runtime["activity"] = json!(activity);
        runtime["turn_completed_count"] = json!(turns.to_string());
        runtime["attention"] = json!(attention);
        if attention != "none" {
            runtime["attention_id"] = json!("first-question");
        }
        fs::write(
            self.state
                .hmux_identity
                .discovery_root
                .join("current-session.json"),
            shown.to_string(),
        )
        .unwrap();
    }
}

#[tokio::test]
async fn a_held_terminal_note_stops_waiting_when_the_agent_takes_it() {
    let start = TerminalStart::held().await;
    let sent = &start.sent;
    assert_eq!(sent["receipt"]["state"], "prompt_delivery_uncertain");
    assert_eq!(
        sent["receipt"]["recovery"]["error_code"],
        "agent_spawn_prompt_held"
    );
    start.report("waiting", "input_required", 0);
    assert_eq!(
        start.page().await[0]["notDelivered"][0]["limit"],
        "agent.question"
    );
    // Answering the program's question alone does not prove it took the note.
    start.report("waiting", "none", 0);
    assert_eq!(
        start.page().await[0]["notDelivered"][0]["limit"],
        "delivery.waiting"
    );
    start.report("working", "none", 0);
    assert!(start.page().await[0].get("notDelivered").is_none());
    start.report("waiting", "none", 1);
    let kept = start.page().await;
    assert_eq!(kept[0]["body"], "Write release notes");
    assert!(kept[0].get("notDelivered").is_none(), "{kept:?}");

    let receipt = recorded(&start.state, "terminal-start").await;
    assert_eq!(json!(receipt), sent["receipt"]);
    let mut other = start.session.clone();
    other.terminal_epoch = "replacement".into();
    assert!(!crate::agent_spawn_apply::terminal_prompt_taken(
        &receipt,
        Some(&other)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_terminal_note_agrees_on_the_page_in_the_feed_and_on_the_phone() {
    use dure_hub_protocol::personal::{PersonalOutcome, PersonalQuery, PersonalRange};
    use dure_phone_hub::personal::answer_query;

    let start = TerminalStart::held().await;
    let conversation = &start.sent["conversation"]["conversation"];
    for (attention, turns, limit) in [
        ("input_required", 0, json!("agent.question")),
        ("none", 1, Value::Null),
    ] {
        start.report("waiting", attention, turns);
        let before = start.page().await;
        let feed = watch(&start.state, Some(&start.cursor)).await;
        let posted = feed["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["event"] == "posted")
            .unwrap();
        assert_eq!(posted["id"], before[0]["id"]);
        assert_eq!(before[0]["notDelivered"][0]["limit"], limit);
        assert_eq!(posted["notDelivered"], before[0]["notDelivered"]);
        assert_eq!(start.page().await, before);

        let phones = crate::phone_hub::test_support::personal_phones(&start.state).await;
        let query = PersonalQuery::Timeline {
            conversation: conversation.as_str().unwrap().to_owned(),
            range: PersonalRange::Latest,
            limit: 50,
        };
        let phone = tokio::task::spawn_blocking(move || answer_query(Ok(&phones), Ok(query)))
            .await
            .unwrap();
        let PersonalOutcome::Result(read) = phone.outcome else {
            panic!("no phone answer")
        };
        assert_eq!(read["answer"]["with"]["messages"], json!(before));
    }
}

#[tokio::test]
async fn a_terminal_turn_does_not_confirm_an_uncertain_prompt_write() {
    let start = terminal_start(DeliveryOutcome::Fail("write_uncertain", true)).await;
    let sent = &start.sent;
    assert_eq!(sent["receipt"]["state"], "prompt_delivery_uncertain");
    assert_eq!(sent["receipt"]["recovery"]["error_code"], "write_uncertain");
    start.report("waiting", "none", 1);
    let kept = start.page().await;
    assert_eq!(kept[0]["notDelivered"][0]["limit"], "delivery.waiting");
}

#[tokio::test]
async fn a_committed_terminal_prompt_clears_only_its_own_note() {
    use crate::workflow_tests::team_personal_tests::{command, post};
    let start = terminal_start(DeliveryOutcome::Succeed).await;
    assert_eq!(start.sent["receipt"]["state"], "succeeded");
    start.report("waiting", "none", 0);
    let conversation = &start.sent["conversation"]["conversation"];
    let later = post(
        &serde_json::from_value(conversation.clone()).unwrap(),
        "Write release notes",
        "start-lookalike",
    );
    command(&start.state, None, &later).await.unwrap();
    let kept = start.page().await;
    assert_eq!(kept.len(), 2);
    assert!(kept[0].get("notDelivered").is_none(), "{kept:?}");
    assert_eq!(kept[1]["notDelivered"][0]["limit"], "delivery.waiting");
}

#[tokio::test]
async fn taking_the_first_note_wakes_reply_discovery_after_launch() {
    use dure_team::id::{AgentRef, ClientId, HomeId};
    use futures_util::FutureExt as _;

    let root = tempfile::tempdir().unwrap();
    let lock = crate::phone_hub::test_support::host_lock(root.path());
    let workspace = crate::team::PersonalWorkspace::open(
        crate::team::TeamHome::personal_in(root.path()),
        &lock,
        crate::team::system_clock(),
        false,
        |_, _| crate::team::SecretState::Unknown,
        |_, _| {},
    );
    let opened = workspace.opened().await.unwrap();
    let home = HomeId::new("initial-note-home").unwrap();
    let agent = AgentRef::new("initial-note-agent").unwrap();
    let client = ClientId::new("start-initial-note").unwrap();
    let kept = opened
        .keep_start_note(
            &home,
            agent.clone(),
            "First note".into(),
            "Prepare the release".into(),
            Vec::new(),
            client.clone(),
        )
        .await
        .unwrap();
    assert!(matches!(kept, crate::team::Decided::Done(_)));
    let wake = workspace.route_wake();
    assert!(wake.notified().now_or_never().is_some());
    assert!(wake.notified().now_or_never().is_none());

    // Discovery may already have run while no runtime existed. Taking the
    // held input must wake discovery again, without another delivery.
    let before = opened.start_note(client.clone()).await.unwrap();
    opened
        .finish_start_note(&home, client.clone(), dure_team::host::Settlement::Taken)
        .await
        .unwrap();
    assert!(wake.notified().now_or_never().is_some());
    assert_eq!(opened.start_note(client).await.unwrap(), before);
    assert!(
        opened
            .pending(&home, None, 20, Default::default())
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        crate::phone_hub::personal_replies::discover(&opened, &home)
            .await
            .unwrap(),
        std::collections::BTreeSet::from([agent])
    );
    assert!(wake.notified().now_or_never().is_none());
    workspace.close().await;
}

#[tokio::test]
async fn the_first_run_answer_returns_to_its_kept_note_without_redelivering_it() {
    let (_root, state, launcher, deliverer) = backend().await;
    let sent = start(&state, note("initial-reply", json!({"kind":"no_project"})))
        .await
        .unwrap();
    let receipt: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(sent["receipt"].clone()).unwrap();
    let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None)
        .await
        .unwrap();
    let launches = launcher.requests().len();
    let deliveries = deliverer.requests().len();
    let mut turn = Completed {
        key: "native:first-provider-prompt-id".into(),
        started_at_ms: Some(receipt.created_at_ms),
        finished_at_ms: Some(receipt.updated_at_ms + 1),
        inputs: Vec::new(),
        inputs_complete: true,
        response: Some("The release notes are ready.".into()),
        chat_turn_id: None,
        initial_prompt_digest: None,
    };
    assert!(
        !answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap(),
        "a later turn cannot inherit the initial note"
    );
    turn.initial_prompt_digest = Some(dure_app::AgentSpawnPromptDigestV1::sha256("another prompt"));
    assert!(
        !answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap()
    );
    turn.initial_prompt_digest = receipt.plan.request.prompt_digest.clone();
    assert!(
        answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap()
    );
    assert!(
        crate::phone_hub::personal_replies::answers_a_work_message(
            &state,
            &receipt.plan.agent_id,
            &turn,
        )
        .await
        .unwrap(),
        "answer alerts still recognize the Work input after it was answered"
    );
    drop(opened);
    state.phone_hub.shutdown().await;
    state.phone_hub.host(Weak::new()).await.unwrap();
    let (opened, home) = crate::phone_hub::personal_ops::opened(&state, None)
        .await
        .unwrap();
    assert!(
        !answer(&state, &opened, &home, &receipt.plan.agent_id, &turn)
            .await
            .unwrap()
    );
    let kept = messages(&state, sent["conversation"]["conversation"].clone()).await;
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[1]["body"], "The release notes are ready.");
    assert_eq!(launcher.requests().len(), launches);
    assert_eq!(deliverer.requests().len(), deliveries);
}
