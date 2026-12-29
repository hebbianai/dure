//! The real Run journal and Work store, with a completed native turn fixture.
use super::*;
use crate::agent_final_response::turn::Completed;
use crate::phone_hub::personal_replies::answer;
use crate::phone_hub::personal_route::{Route, Runtimes, pass};
use crate::phone_hub::{personal_ops, personal_replies};
use crate::service_fixture::rehost::ready_hmux_session_json;
use crate::workflow_tests::{
    child_result_delivery_tests as children, kept_notice_tests,
    team_personal_tests::{self, watch},
};
use dure_team::conversation::DeliveryState;
use workflow_launch::LaunchPromptObservation;

struct TerminalStart {
    root: TempDir,
    transcript_at_ms: i64,
    state: Arc<ServiceState>,
    deliverer: FakePromptDeliverer,
    sent: Value,
    session: WorkflowSessionGenerationV1,
    cursor: Value,
}

async fn terminal_start(outcome: DeliveryOutcome) -> TerminalStart {
    start_with("claude", outcome, LaunchPromptObservation::TakenUp, 1).await
}

async fn start_with(
    provider: &str,
    outcome: DeliveryOutcome,
    observation: LaunchPromptObservation,
    count: usize,
) -> TerminalStart {
    let (root, mut state, launcher, deliverer) =
        backend_launching((0..count).map(|_| LaunchOutcome::Succeed).collect()).await;
    state.phone_hub.notices = crate::phone_hub::notices::Notices::new(root.path(), true);
    state.credential_aware_workflow_launcher = Arc::new(StartedLauncher(launcher, observation));
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        provider,
        root.path().join("codex-fixture").to_str().unwrap(),
        false,
    ));
    *deliverer.outcomes.lock().unwrap() = VecDeque::from(vec![outcome; count]);
    let cursor = watch(&state, None).await["cursor"].clone();
    let accounts = root.path().join("accounts");
    let directory = format!("{provider}-start");
    let profile = accounts.join(&directory);
    dure_private_files::create_private_folders(&profile).unwrap();
    let registration = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: provider.into(),
                reference_id: "start-account".into(),
                profile_directory_name: directory,
            },
        )
        .await
        .unwrap();
    if provider == "codex" {
        trust_in_codex(root.path(), root.path());
        fs::copy(
            root.path().join(".codex/config.toml"),
            profile.join("config.toml"),
        )
        .unwrap();
    } else {
        trust_in_claude(&profile, root.path());
    }
    let mut request = note(
        "terminal-start",
        json!({"kind":"folder","path":root.path()}),
    );
    request["providerId"] = json!(provider);
    request["executionProfile"] = json!({
        "kind": "credential_reference",
        "reference_id": registration.reference_id,
        "credential_generation": registration.credential_generation
    });
    let sent = start(&state, request.clone()).await.unwrap();
    let receipt = recorded(&state, "terminal-start").await;
    let session = receipt
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            dure_app::AgentSpawnStageEvidenceV1::RuntimeLaunch { session, .. } => {
                Some(session.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing terminal session: {sent}"));
    for i in 1..count {
        request["idempotencyKey"] = json!(format!("terminal-start-{i}"));
        let next = start(&state, request.clone()).await.unwrap();
        assert_eq!(
            next["receipt"]["state"], "prompt_delivery_uncertain",
            "{next}"
        );
    }
    TerminalStart {
        root,
        transcript_at_ms: crate::now_ms().unwrap(),
        state: Arc::new(state),
        deliverer,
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

    async fn delivery(&self) -> DeliveryState {
        let (opened, _) = crate::phone_hub::personal_ops::opened(&self.state, None)
            .await
            .unwrap();
        let conversation =
            serde_json::from_value(self.sent["conversation"]["conversation"].clone()).unwrap();
        opened
            .message_deliveries(conversation, vec![1])
            .await
            .unwrap()[0]
            .state
    }

    async fn posted(&self) -> Value {
        let feed = watch(&self.state, Some(&self.cursor)).await;
        feed["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|event| event["event"] == "posted")
            .unwrap()
            .clone()
    }

    async fn pass(&self) -> crate::phone_hub::personal_route::Passed {
        self.pass_with(&mut Route::default()).await
    }

    async fn pass_with(&self, route: &mut Route) -> crate::phone_hub::personal_route::Passed {
        let opened = personal_ops::opened_at_home(&self.state).await;
        pass(&self.state, &opened, route, &Runtimes).await.unwrap()
    }

    async fn restart(&mut self) {
        self.state.phone_hub.shutdown().await;
        let (mut next, _) =
            reopen_fixture_service_state(&self.state, &self.root.path().join("domain.sqlite"))
                .await;
        make_fixture_mutation_authority(&mut next);
        next.phone_hub.host(Weak::new()).await.unwrap();
        self.state = Arc::new(next);
    }

    fn history(&self, prompts: &[&str]) {
        self.turns(&prompts.iter().map(|p| (*p, None)).collect::<Vec<_>>());
    }

    fn path(&self) -> std::path::PathBuf {
        self.root
            .path()
            .join("accounts")
            .join(if self.session.provider_id.as_str() == "codex" {
                "codex-start/sessions/rollout-first-conversation.jsonl"
            } else {
                "claude-start/projects/project/first-conversation.jsonl"
            })
    }

    fn turns(&self, turns: &[(&str, Option<&str>)]) {
        let codex = self.session.provider_id.as_str() == "codex";
        let path = self.path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut history = String::new();
        if codex {
            history.push_str(&format!(
                "{}\n",
                json!({"type":"session_meta","payload":{"id":"first-conversation"}})
            ));
        }
        for (index, (prompt, reply)) in turns.iter().enumerate() {
            // Stable, ordered provider times before any live notice.
            let time = |second: i64| {
                chrono::DateTime::from_timestamp_millis(
                    self.transcript_at_ms + 3 * index as i64 + second,
                )
                .unwrap()
                .to_rfc3339()
            };
            if prompt.starts_with("<command-name>") {
                let caveat = json!({"type":"user","isMeta":true,"message":{"role":"user",
                    "content":"<local-command-caveat>Run directly.</local-command-caveat>"}});
                history.push_str(&format!("{caveat}\n"));
            }
            let mut record = if codex {
                let task = json!({"timestamp":time(0),"type":"event_msg",
                    "payload":{"type":"task_started","turn_id":format!("turn-{index}")}});
                history.push_str(&format!("{task}\n"));
                let context = json!({"type":"response_item","payload":{"type":"message",
                    "role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for /project"}]}});
                history.push_str(&format!("{context}\n"));
                json!({"type":"response_item","payload":{"type":"message","role":"user",
                    "content":[{"type":"input_text","text":prompt}]}})
            } else {
                json!({"type":"user","uuid":format!("prompt-{index}"),
                    "message":{"role":"user","content":prompt}})
            };
            record["timestamp"] = json!(time(1));
            history.push_str(&format!("{record}\n"));
            if let Some(reply) = reply {
                let end = if codex {
                    json!({"timestamp":time(2),"type":"event_msg",
                        "payload":{"type":"task_complete","last_agent_message":reply}})
                } else {
                    json!({"timestamp":time(2),"type":"assistant",
                        "message":{"content":reply,"stop_reason":"end_turn"}})
                };
                history.push_str(&format!("{end}\n"));
            }
        }
        fs::write(path, history).unwrap();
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
async fn a_held_launch_wakes_the_route_that_already_checked_the_note() {
    use dure_team::id::{AgentRef, ClientId};
    use futures_util::FutureExt as _;

    let (_root, mut state, launcher, _) = backend().await;
    state.credential_aware_workflow_launcher = Arc::new(StartedLauncher(
        launcher,
        LaunchPromptObservation::InputRequired(None),
    ));
    let request = note("held-launch", json!({"kind":"no_project"}));
    let mut preview = request.clone();
    preview["prepareOnly"] = json!(true);
    start(&state, preview).await.unwrap();
    let run = recorded(&state, "held-launch").await;
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let kept = opened
        .keep_start_note(
            &home,
            AgentRef::new(run.plan.agent_id.as_str()).unwrap(),
            run.plan.request.agent_name.clone(),
            "Write release notes".into(),
            Vec::new(),
            ClientId::new(format!("start-{}", run.operation_id.as_str())).unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(kept, crate::team::Decided::Done(_)));
    let wake = state.phone_hub.personal_route_wake().await.unwrap();
    assert!(wake.notified().now_or_never().is_some());
    let mut route = Route::default();
    let checked = pass(&state, &opened, &mut route, &Runtimes).await.unwrap();
    assert!(!checked.waiting);
    assert!(wake.notified().now_or_never().is_none());
    let sent = start(&state, request).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "prompt_delivery_uncertain");
    assert!(wake.notified().now_or_never().is_some());
}

#[tokio::test]
async fn a_held_launch_returns_its_receipt_when_hosting_stops_during_delivery() {
    struct StopHosting(Weak<ServiceState>);

    impl WorkflowPromptDeliverer for StopHosting {
        fn deliver(&self, _: WorkflowPromptDeliveryRequestV1) -> WorkflowPromptDeliveryFutureV1 {
            let state = self.0.upgrade().unwrap();
            Box::pin(async move {
                state.phone_hub.shutdown().await;
                Err(WorkflowPromptDeliveryFailureV1::new(
                    workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START,
                    true,
                )
                .unwrap())
            })
        }
    }

    let (_root, mut state, _, _) = backend().await;
    state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
        "claude",
        crate::fixture_programs::shell().to_str().unwrap(),
        false,
    ));
    let state = Arc::new_cyclic(|weak| {
        state.workflow_prompt_deliverer = Arc::new(StopHosting(weak.clone()));
        state
    });
    let mut request = note("host-stopped", json!({"kind":"no_project"}));
    request["providerId"] = json!("claude");
    let result = start(&state, request).await;
    let run = recorded(&state, "host-stopped").await;
    assert_eq!(
        run.state,
        dure_app::AgentSpawnJournalStateV1::PromptDeliveryUncertain
    );
    assert!(state.phone_hub.personal_route_wake().await.is_err());
    assert_eq!(result.unwrap()["receipt"], json!(run));
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_held_answer_arrives_once_with_unread_and_alert_before_any_read() {
    let start = TerminalStart::held().await;
    let notices = &start.state.phone_hub.notices;
    let (subscriber, mut alerts) = notices.join().unwrap();
    start.turns(&[("Write release notes", Some("First answer"))]);
    start.report("waiting", "none", 1);
    start.pass().await;
    assert_eq!(start.delivery().await, DeliveryState::Taken);
    let event = alerts.try_recv().unwrap();
    assert_eq!(event.text, "First answer");
    assert_eq!(event.kept.unwrap().seq, 2);
    start.pass().await;
    assert!(matches!(
        alerts.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    notices.leave(&subscriber);
    let recent = kept_notice_tests::recent(&start.state).await;
    assert_eq!(recent["items"][0]["unread"], 1);
    let page = start.page().await;
    assert_eq!(page.len(), 2);
    assert_eq!(page[1]["body"], "First answer");
}

#[path = "personal_reply_recovery_tests.rs"]
mod recovery;

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_terminal_wait_preserves_the_refused_first_message_on_the_same_page() {
    use team_personal_tests::{command, post};
    let start = TerminalStart::held().await;
    start.report("working", "none", 0);
    let state = &start.state;
    let run = recorded(state, "terminal-start").await;
    let dm = serde_json::from_value(start.sent["conversation"]["conversation"].clone()).unwrap();
    command(state, None, &post(&dm, "What changed?", "follow-up"))
        .await
        .unwrap();
    let (opened, _) = personal_ops::opened(state, None).await.unwrap();
    let deliveries = opened.message_deliveries(dm, vec![1, 2]).await.unwrap();
    let first = deliveries.iter().find(|d| d.seq == 1).unwrap();
    let second = deliveries.iter().find(|d| d.seq == 2).unwrap();
    // The earlier structured prompt already has a final outcome.
    let mut waits = vec![(first, "delivery.failed", None)];
    crate::phone_hub::personal_delivery::waiting(
        state,
        &opened,
        run.plan.agent_id,
        vec![second],
        false,
        &mut waits,
    )
    .await;
    assert_eq!(waits[1].1, "agent.step");
    assert_eq!(waits[0].1, "delivery.failed");
}

async fn follow_up(start: &mut TerminalStart) -> String {
    use team_personal_tests::{command, post};

    let state = &start.state;
    start.report("working", "none", 0);
    let mut body = existing_session_run_body();
    body["session"] = json!(start.session);
    let run = recorded(state, "terminal-start").await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&run.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .converge_agent_checkpoint_provider_conversation(&authority, "first-conversation")
        .await
        .unwrap();
    let created = invoke_orchestration(state, "start-inbox", "run.create", body).await;
    assert_eq!(created["method"], "run.create", "{created}");
    let dm = serde_json::from_value(start.sent["conversation"]["conversation"].clone()).unwrap();
    command(state, None, &post(&dm, "What changed?", "follow-up"))
        .await
        .unwrap();
    start
        .deliverer
        .outcomes
        .lock()
        .unwrap()
        .push_back(DeliveryOutcome::Succeed);
    start.pass().await;
    start.transcript_at_ms = crate::now_ms().unwrap();
    let requests = start.deliverer.requests();
    if start.session.provider_id.as_str() == "codex" {
        // The Codex launch supplied its prompt on the command line.
        assert_eq!(requests.len(), 1);
        return requests[0].handoff.clone();
    }
    assert_eq!(requests.len(), 2);
    requests[1].handoff.clone()
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn two_turns_finish_between_checks_and_answer_in_order() {
    let mut start = TerminalStart::held().await;
    let wake = follow_up(&mut start).await;
    start.turns(&[
        ("Write release notes", Some("First answer")),
        (&wake, Some("Second answer")),
    ]);
    start.report("waiting", "none", 2);
    for _ in 0..3 {
        start.pass().await;
    }
    let page = start.page().await;
    assert_eq!(page.len(), 4, "{page:?}");
    assert_eq!(page[2]["body"], "First answer");
    assert_eq!(page[3]["body"], "Second answer");
    assert_eq!(start.delivery().await, DeliveryState::Taken);
}

#[tokio::test]
async fn codex_context_before_a_committed_note_keeps_its_first_answer() {
    let start = start_with(
        "codex",
        DeliveryOutcome::Succeed,
        LaunchPromptObservation::TakenUp,
        1,
    )
    .await;
    assert_eq!(start.delivery().await, DeliveryState::Taken);
    start.turns(&[("Write release notes", Some("Done"))]);
    start.report("waiting", "none", 1);
    start.pass().await;
    start.pass().await;
    let page = start.page().await;
    assert_eq!(page.len(), 2);
    assert_eq!(page[1]["body"], "Done");
}

#[tokio::test]
async fn a_missing_first_completion_never_borrows_a_later_answer() {
    let start = start_with(
        "codex",
        DeliveryOutcome::Fail("agent_spawn_prompt_behind_hook_review", true),
        LaunchPromptObservation::InputRequired(None),
        1,
    )
    .await;
    start.turns(&[
        ("Write release notes", None),
        ("Write release notes", Some("Private answer")),
    ]);
    start.report("waiting", "none", 2);
    start.pass().await;
    assert_eq!(start.delivery().await, DeliveryState::Taken);
    assert_eq!(start.page().await.len(), 1);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn replacement_recovers_a_held_answer_before_or_after_completion_and_settlement() {
    for boundary in 0..3 {
        let mut start = TerminalStart::held().await;
        start.history(&["Write release notes"]);
        start.report("working", "none", 0);
        if boundary == 0 {
            start.restart().await;
        }
        start.turns(&[
            ("Write release notes", Some("First answer")),
            ("Unrelated", Some("Private answer")),
        ]);
        start.report("waiting", "none", 2);
        if boundary == 2 {
            // The backend stopped after settling the delivery, before posting.
            let run = recorded(&start.state, "terminal-start").await;
            agent_start::finish_note(&start.state, &run).await.unwrap();
        }
        if boundary != 0 {
            start.restart().await;
        }
        start.pass().await;
        start.restart().await;
        start.pass().await;
        assert_eq!(start.delivery().await, DeliveryState::Taken);
        let page = start.page().await;
        assert_eq!(page.len(), 2, "boundary {boundary}: {page:?}");
        assert_eq!(page[1]["body"], "First answer");
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_page_and_feed_hide_a_taken_prompt_without_settling_it() {
    let start = TerminalStart::held().await;
    start.report("working", "none", 0);
    start.history(&["Write release notes"]);
    assert!(start.page().await[0].get("notDelivered").is_none());
    assert_eq!(start.delivery().await, DeliveryState::Held);
    assert!(start.posted().await.get("notDelivered").is_none());
    assert_eq!(start.delivery().await, DeliveryState::Held);
    start.pass().await;
    assert_eq!(start.delivery().await, DeliveryState::Taken);
    // /clear removes the proof before the next pass.
    start.history(&[]);
    start.pass().await;
    let page = start.page().await;
    assert_eq!(page.len(), 1);
    assert!(page[0].get("notDelivered").is_none());
    assert!(start.posted().await.get("notDelivered").is_none());
    assert_eq!(start.delivery().await, DeliveryState::Taken);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_held_turn_finished_just_before_stop_answers_from_the_closed_runtime() {
    let start = TerminalStart::held().await;
    let run = recorded(&start.state, "terminal-start").await;
    let agent = &run.plan.agent_id;
    let authority = start
        .state
        .store
        .agent_checkpoint_binding_authority(agent)
        .await
        .unwrap()
        .unwrap();
    start
        .state
        .store
        .converge_agent_checkpoint_provider_conversation(&authority, "first-conversation")
        .await
        .unwrap();
    start.turns(&[("Write release notes", Some("Done"))]);
    start.report("waiting", "none", 1);
    crate::workflow_tests::agent_stake_tests::stop_and_keep(&start.state, agent).await;
    let completed = crate::agent_final_response::turn::read(&start.state, agent)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(completed.response.as_deref(), Some("Done"));
    start.pass().await;
    start.pass().await;
    assert_eq!(start.delivery().await, DeliveryState::Taken);
    let page = start.page().await;
    assert_eq!(page.len(), 2);
    assert_eq!(page[1]["body"], "Done");
}

/// A message that waits for a stopped agent doesn't end the search for the
/// answer it gave before it stopped, when one read of that answer fails.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_stopped_agents_answer_is_read_again_while_a_message_waits_for_it() {
    let start = TerminalStart::held().await;
    let run = recorded(&start.state, "terminal-start").await;
    let agent = &run.plan.agent_id;
    let authority = start
        .state
        .store
        .agent_checkpoint_binding_authority(agent)
        .await
        .unwrap()
        .unwrap();
    start
        .state
        .store
        .converge_agent_checkpoint_provider_conversation(&authority, "first-conversation")
        .await
        .unwrap();
    let mut route = Route::default();
    start.report("working", "none", 0);
    start.history(&["Write release notes"]);
    start.pass_with(&mut route).await;
    start.pass_with(&mut route).await;
    assert_eq!(start.delivery().await, DeliveryState::Taken);

    crate::workflow_tests::agent_stake_tests::stop_and_keep(&start.state, agent).await;
    let told = start.state.phone_hub.personal_progress.changes();
    let conversation =
        serde_json::from_value(start.sent["conversation"]["conversation"].clone()).unwrap();
    let next = dure_team::host::Command::Post {
        conversation,
        thread: None,
        body: "And the changelog".into(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: dure_team::id::ClientId::new("next-message").unwrap(),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    team_personal_tests::command(&start.state, None, &next)
        .await
        .unwrap();
    // The transcript can't be read in this pass.
    let project = start
        .root
        .path()
        .join("accounts/claude-start/projects/project");
    fs::remove_file(project.join("first-conversation.jsonl")).unwrap();
    assert!(!told.has_changed().unwrap());
    assert!(start.pass_with(&mut route).await.waiting);
    // An open Work list reads its row again now that the agent has ended.
    assert!(told.has_changed().unwrap());

    start.turns(&[("Write release notes", Some("Done"))]);
    start.pass_with(&mut route).await;
    let page = start.page().await;
    assert!(
        page.iter().any(|message| message["body"] == "Done"),
        "{page:?}"
    );
    // The new message waits for the agent to run again, and the route rests.
    start.pass_with(&mut route).await;
    assert!(!start.pass_with(&mut route).await.waiting);
    let row = &kept_notice_tests::recent(&start.state).await["items"][0];
    assert!(row.get("messagesReceived").is_none(), "{row}");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_stopped_or_chat_agent_has_no_terminal_wait_or_late_handoff() {
    for chat in [false, true] {
        let start = TerminalStart::held().await;
        let run = recorded(&start.state, "terminal-start").await;
        let agent = &run.plan.agent_id;
        start.turns(&[("Write release notes", Some("Old answer"))]);
        start.report("waiting", "none", 1);
        if chat {
            children::move_child_to_chat(&start.state, agent).await;
        } else {
            crate::workflow_tests::agent_stake_tests::stop_and_keep(&start.state, agent).await;
        }
        start.pass().await;
        assert_eq!(start.delivery().await, DeliveryState::Held);
        let page = start.page().await;
        assert_eq!(page.len(), 1);
        assert!(page[0].get("notDelivered").is_none());
        // The list asks no Host. A close made here by hand names no
        // conversation, as a real stop's does: the list can't know what the
        // page reads from the Host. An agent moved to Chat waits.
        assert_eq!(start.row().await, (false, !chat));
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_new_process_on_the_same_conversation_can_finish_the_held_note() {
    use crate::agent_change_feed::AgentChangeEvent;
    use crate::phone_hub::personal_route::{AgentTurns, TurnReader};

    for proof_before_exit in [false, true] {
        let mut start = TerminalStart::held().await;
        let run = recorded(&start.state, "terminal-start").await;
        let mut route = Route::default();
        start.report("working", "none", 0);
        start.pass_with(&mut route).await;
        start.history(&["Write release notes"]);
        if proof_before_exit {
            start.pass_with(&mut route).await;
        }
        // The exited terminal can no longer say which conversation it ran.
        let mut exited = ready_hmux_session_json(&start.session, "first-conversation", None, None);
        exited["lifecycle"] = json!("exited");
        exited["health"] = json!("exited");
        exited["providerConversationIdentity"] = Value::Null;
        fs::write(
            start
                .state
                .hmux_identity
                .discovery_root
                .join("current-session.json"),
            exited.to_string(),
        )
        .unwrap();
        assert!(matches!(
            Runtimes.read(&start.state, &run.plan.agent_id).await,
            AgentTurns::Ended
        ));
        assert!(!start.pass_with(&mut route).await.waiting);
        let expected = if proof_before_exit {
            DeliveryState::Taken
        } else {
            DeliveryState::Held
        };
        assert_eq!(start.delivery().await, expected);
        let mut next = start
            .state
            .store
            .agent_checkpoint_binding_authority(&run.plan.agent_id)
            .await
            .unwrap()
            .unwrap();
        next.binding.binding_generation += 1;
        next.terminal_epoch = "replacement".into();
        start
            .session
            .terminal_epoch
            .clone_from(&next.terminal_epoch);
        start
            .state
            .store
            .upsert_agent_checkpoint_binding_authority(&next)
            .await
            .unwrap();
        start.report("waiting", "none", 1);
        start.turns(&[("Write release notes", Some("Done"))]);
        let changed = AgentChangeEvent::Changed(vec![run.plan.agent_id]);
        let resumed = route.runtime_changed(&changed);
        start.pass_with(&mut route).await;
        start.pass_with(&mut route).await;
        assert_eq!(start.delivery().await, DeliveryState::Taken);
        assert!(resumed);
        assert_eq!(start.page().await.len(), 2);
        assert_eq!(start.page().await[1]["body"], "Done");
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn the_person_spent_the_held_attempt_by_typing_a_different_prompt() {
    let start = TerminalStart::held().await;
    start.report("waiting", "none", 2);
    start.turns(&[
        ("My own words", Some("Private answer")),
        ("Write release notes", Some("Repeated words")),
    ]);
    start.pass().await;
    assert_eq!(start.page().await.len(), 1);
    for message in [start.page().await.remove(0), start.posted().await] {
        assert_eq!(message["notDelivered"][0]["limit"], "delivery.waiting");
    }
    assert_eq!(start.delivery().await, DeliveryState::Held);
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_taken_note_survives_reopening_without_the_original_terminal() {
    let start = TerminalStart::held().await;
    start.report("waiting", "none", 1);
    start.turns(&[
        ("Write release notes", Some("Done")),
        ("Another request", None),
    ]);
    start.pass().await;
    assert_eq!(start.delivery().await, DeliveryState::Taken);
    assert!(start.posted().await.get("notDelivered").is_none());
    assert_eq!(start.delivery().await, DeliveryState::Taken);
    start.state.phone_hub.shutdown().await;
    start.state.phone_hub.host(Weak::new()).await.unwrap();
    start.history(&[]);
    fs::remove_file(
        start
            .state
            .hmux_identity
            .discovery_root
            .join("current-session.json"),
    )
    .unwrap();
    crate::HMUX_TEST_QUERY_LOCK
        .while_blocked(
            0,
            Duration::ZERO,
            "a settled start queried its Host again",
            async {
                assert!(start.page().await[0].get("notDelivered").is_none());
                assert!(start.posted().await.get("notDelivered").is_none());
                assert_eq!(start.delivery().await, DeliveryState::Taken);
            },
        )
        .await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_startup_question_only_settles_a_prompt_the_provider_submitted() {
    let login = LaunchPromptObservation::InputRequired(Some(hmux_client::AgentStartupGate::Login));
    let ready = LaunchPromptObservation::TakenUp;
    for (provider, observation, code, taken) in [
        (
            "codex",
            LaunchPromptObservation::InputRequired(None),
            "agent_spawn_prompt_behind_hook_review",
            true,
        ),
        ("codex", login, "agent_spawn_prompt_behind_login", true),
        (
            "claude",
            ready,
            "agent_spawn_prompt_behind_workspace_trust",
            true,
        ),
        ("claude", ready, "agent_spawn_prompt_behind_code_mode", true),
        ("claude", ready, "agent_spawn_prompt_behind_login", false),
    ] {
        let start = start_with(provider, DeliveryOutcome::Fail(code, true), observation, 1).await;
        let receipt = &start.sent["receipt"];
        assert_eq!(receipt["state"], "prompt_delivery_uncertain", "{receipt}");
        assert_eq!(receipt["recovery"]["error_code"], code);
        start.report("waiting", "none", 1);
        assert_eq!(
            start.page().await[0]["notDelivered"][0]["limit"],
            "delivery.waiting"
        );
        start.turns(&[("Write release notes", Some("Done"))]);
        start.pass().await;
        assert_eq!(
            start.page().await.len(),
            if taken { 2 } else { 1 },
            "{provider} {code}"
        );
        assert_eq!(
            start.page().await[0].get("notDelivered").is_none(),
            taken,
            "{provider} {code}"
        );
        assert_eq!(
            start.delivery().await,
            if taken {
                DeliveryState::Taken
            } else {
                DeliveryState::Held
            }
        );
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_watch_has_one_budget_for_four_unresponsive_hosts() {
    let start = start_with(
        "claude",
        DeliveryOutcome::Fail(workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START, true),
        LaunchPromptObservation::TakenUp,
        4,
    )
    .await;
    let (opened, home) = crate::phone_hub::personal_ops::opened(&start.state, None)
        .await
        .unwrap();
    let cursor = serde_json::from_value(start.cursor.clone()).unwrap();
    let crate::team::Decided::Done(mut answer) = opened
        .watch(&home, Some(cursor), 50, Duration::ZERO, 0)
        .await
        .unwrap()
    else {
        panic!("watch refused")
    };
    let budget = Duration::from_millis(150);
    crate::HMUX_TEST_QUERY_LOCK
        .while_blocked(
            4,
            budget,
            "four blocked Hosts must share one budget",
            crate::phone_hub::personal_delivery::annotate(
                &start.state,
                &opened,
                &mut answer,
                budget,
            ),
        )
        .await;
    let feed = &json!(answer)["with"];
    let posted: Vec<_> = feed["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["event"] == "posted")
        .collect();
    assert_eq!(posted.len(), 4);
    for message in posted {
        assert_eq!(message["notDelivered"][0]["limit"], "delivery.waiting");
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_unreadable_start_receipt_does_not_lose_the_page_or_watch() {
    let start = TerminalStart::held().await;
    start.report("waiting", "input_required", 0);
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(start.root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    assert_eq!(
        sqlx::query("UPDATE agent_spawn_receipts SET receipt_json = '{}'")
            .execute(&pool)
            .await
            .unwrap()
            .rows_affected(),
        1
    );
    for message in [start.page().await.remove(0), start.posted().await] {
        assert_eq!(message["body"], "Write release notes");
        assert!(message.get("notDelivered").is_none());
    }
}

impl TerminalStart {
    /// The Host of the start says `said` of the note it held.
    fn host_says(&self, said: Value) {
        self.report("waiting", "none", 0);
        let shown = self
            .state
            .hmux_identity
            .discovery_root
            .join("current-session.json");
        let mut session: Value =
            serde_json::from_str(&fs::read_to_string(&shown).unwrap()).unwrap();
        session["agentRuntimeState"]["fresh_prompt"] = said;
        fs::write(shown, session.to_string()).unwrap();
    }

    async fn line(&self) -> Value {
        let line = self.page().await[0]["notDelivered"][0]["limit"].clone();
        assert_eq!(self.posted().await["notDelivered"][0]["limit"], line);
        line
    }

    /// What the Work list's row says of the note: that its agent has it, and
    /// that nobody knows whether it does.
    async fn row(&self) -> (bool, bool) {
        let row = &kept_notice_tests::recent(&self.state).await["items"][0];
        let says = |fact: &str| row.get(fact).is_some();
        (says("messagesReceived"), says("messagesUnconfirmed"))
    }

    /// What a client that asks reads of the note beside its receipt.
    async fn first_prompt(&self) -> Value {
        let mut wire = orchestration_backend_request(&self.state, "first-prompt", "", Value::Null);
        wire.operation = "agent_spawn.status".into();
        wire.expected.required_capabilities = vec![
            "agent_spawn.status".into(),
            "agent_spawn.first_prompt.v1".into(),
        ];
        wire.body = json!({
            "schemaVersion": 1,
            "operationId": self.sent["receipt"]["operationId"],
            "observeFirstPrompt": true,
        });
        let shown = dispatch(&self.state, &wire).await.unwrap();
        assert_eq!(shown["receipt"], self.sent["receipt"], "the receipt stays");
        assert!(shown.get("settlement").is_none());
        let mut prompt = shown.get("firstPrompt").cloned().unwrap_or_default();
        if let Some(fields) = prompt.as_object_mut() {
            assert!(fields.remove("settlement").unwrap()["state"].is_string());
        }
        prompt
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_held_note_says_what_its_host_says_became_of_it() {
    let start = TerminalStart::held().await;
    for (said, line) in [
        (json!({"state": "held"}), json!("delivery.waiting")),
        (
            json!({"state": "let_go", "reason": "person_prompt"}),
            json!("delivery.person_prompt"),
        ),
        (
            json!({"state": "let_go", "reason": "agent_exited"}),
            json!("delivery.agent_exited"),
        ),
        (
            json!({"state": "let_go", "reason": "write_failed"}),
            json!("delivery.write_failed"),
        ),
        (json!({"state": "written"}), Value::Null),
    ] {
        start.host_says(said.clone());
        assert_eq!(start.line().await, line, "{said}");
        assert_eq!(start.first_prompt().await, said);
    }
    // An older Host, and what this backend doesn't know, read as before.
    for said in [
        Value::Null,
        json!({"state": "let_go", "reason": "moon_phase"}),
        json!(7),
    ] {
        start.host_says(said.clone());
        assert_eq!(start.line().await, "delivery.waiting", "{said}");
        assert_eq!(start.first_prompt().await, Value::Null);
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_note_whose_host_stopped_may_not_have_been_received() {
    use crate::first_prompt::{FirstPrompt, settle_all};
    use hmux_session_protocol::FreshPromptLetGoReason::AgentExited;

    let start = TerminalStart::held().await;
    start.report("waiting", "none", 0);
    let shown = start
        .state
        .hmux_identity
        .discovery_root
        .join("current-session.json");
    let mut session: Value = serde_json::from_str(&fs::read_to_string(&shown).unwrap()).unwrap();
    session["lifecycle"] = json!("exited");
    session["health"] = json!("exited");
    session.as_object_mut().unwrap().remove("agentRuntimeState");
    fs::write(shown, session.to_string()).unwrap();
    assert_eq!(start.line().await, "delivery.unconfirmed");
    assert_eq!(start.first_prompt().await, json!({"state": "unknown"}));
    // The list asks no Host: it says so once a Host pass has read this one
    // gone.
    assert_eq!(start.row().await, (false, false));
    let run = recorded(&start.state, "terminal-start").await;
    let authority = start
        .state
        .store
        .agent_checkpoint_binding_authority(&run.plan.agent_id);
    let authority = authority.await.unwrap().unwrap();
    start.state.host_absences.record(&authority);
    assert_eq!(start.row().await, (false, true));
    // This backend heard the Host's last word before it stopped.
    let gone = FirstPrompt::LetGo(AgentExited);
    assert_eq!(settle_all(&start.state, gone).await, 1);
    assert_eq!(start.row().await, (false, false));
    assert_eq!(start.line().await, "delivery.agent_exited");
    assert_eq!(
        start.first_prompt().await,
        json!({"state": "let_go", "reason": "agent_exited"})
    );
}

/// Nothing of the note is in the conversation of an agent that was stopped.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_note_whose_agent_was_stopped_may_not_have_been_received() {
    let start = TerminalStart::held().await;
    let run = recorded(&start.state, "terminal-start").await;
    assert_eq!(start.row().await, (false, false));
    crate::workflow_tests::agent_stake_tests::stop_and_keep(&start.state, &run.plan.agent_id).await;
    assert_eq!(start.line().await, "delivery.unconfirmed");
    assert_eq!(start.first_prompt().await, json!({"state": "unknown"}));
    assert_eq!(start.row().await, (false, true));
}

/// The Work list asks no Host. It says of a held note what this backend heard
/// its Host say for good, as the conversation does under the note.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn the_work_list_says_what_this_backend_heard_of_a_held_note() {
    use crate::first_prompt::{FirstPrompt, settle_all};
    use hmux_session_protocol::FreshPromptLetGoReason::AgentExited;

    const WAITS: (bool, bool) = (false, false);
    for (heard, line, row) in [
        (FirstPrompt::Written, Value::Null, (true, false)),
        // Its agent never got it, and nothing sends it again: it waits.
        (
            FirstPrompt::LetGo(AgentExited),
            json!("delivery.agent_exited"),
            WAITS,
        ),
    ] {
        // Also where the Host can't be asked by now.
        for answers in [true, false] {
            let start = TerminalStart::held().await;
            if answers {
                start.report("waiting", "none", 0);
            }
            assert_eq!(start.row().await, WAITS);
            let told = start.state.phone_hub.personal_progress.changes();
            assert_eq!(settle_all(&start.state, heard).await, 1);
            // An open list reads its row again.
            assert!(told.has_changed().unwrap(), "{heard:?}");
            assert_eq!(start.line().await, line, "{heard:?} {answers}");
            assert_eq!(start.row().await, row, "{heard:?} {answers}");
        }
    }
}

/// While the start's own terminal runs, only its Host can tell the rest, and
/// the list asks none: the row waits.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn the_work_list_asks_no_host_of_a_held_note() {
    use crate::first_prompt::{FirstPrompt, settle_all};

    const WAITS: (bool, bool) = (false, false);
    // The Host typed the note, and this backend has not heard so yet.
    let start = TerminalStart::held().await;
    start.host_says(json!({"state": "written"}));
    assert_eq!(start.line().await, Value::Null);
    assert_eq!(start.row().await, WAITS);

    // The watch of a Host that still holds the note was lost.
    let start = TerminalStart::held().await;
    start.host_says(json!({"state": "held"}));
    assert_eq!(settle_all(&start.state, FirstPrompt::Unknown).await, 1);
    assert_eq!(start.line().await, "delivery.waiting");
    assert_eq!(start.row().await, WAITS);
}

/// The agent runs in another terminal now, as after a move to another
/// account or a Resume: the start's Host is gone, and nobody knows more of a
/// note it held than that it was typed. A stop changes nothing of that.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn the_work_list_says_that_nobody_knows_of_a_held_note_whose_agent_moved() {
    use crate::first_prompt::{FirstPrompt, settle_all};
    use hmux_session_protocol::FreshPromptLetGoReason::PersonPrompt;

    for heard in [
        None,
        Some(FirstPrompt::LetGo(PersonPrompt)),
        Some(FirstPrompt::Written),
    ] {
        let start = TerminalStart::held().await;
        if let Some(heard) = heard {
            assert_eq!(settle_all(&start.state, heard).await, 1);
        }
        let run = recorded(&start.state, "terminal-start").await;
        let agent = &run.plan.agent_id;
        crate::workflow_tests::first_prompt_tests::runs_elsewhere_now(&start.state, agent).await;
        let written = heard == Some(FirstPrompt::Written);
        let line = if written {
            Value::Null
        } else {
            json!("delivery.unconfirmed")
        };
        for stopped in [false, true] {
            if stopped {
                crate::workflow_tests::agent_stake_tests::stop_and_keep(&start.state, agent).await;
            }
            assert_eq!(start.line().await, line, "{heard:?} {stopped}");
            assert_eq!(
                start.row().await,
                (written, !written),
                "{heard:?} {stopped}"
            );
        }
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_held_note_waits_without_a_host() {
    let start = TerminalStart::held().await;
    assert_eq!(
        start.page().await[0]["notDelivered"][0]["limit"],
        "delivery.waiting"
    );
    assert_eq!(
        start.posted().await["notDelivered"][0]["limit"],
        "delivery.waiting"
    );
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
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
    assert_eq!(
        start.page().await[0]["notDelivered"][0]["limit"],
        "agent.step"
    );
    start.history(&["Write release notes"]);
    assert!(start.page().await[0].get("notDelivered").is_none());
    start.turns(&[("Write release notes", Some("The release notes are ready."))]);
    start.report("waiting", "none", 1);
    let kept = start.page().await;
    assert_eq!(kept[0]["body"], "Write release notes");
    assert!(kept[0].get("notDelivered").is_none(), "{kept:?}");
    assert_eq!(start.delivery().await, DeliveryState::Held);
    assert!(start.pass().await.moved);

    let receipt = recorded(&start.state, "terminal-start").await;
    assert_eq!(json!(receipt), sent["receipt"]);
    assert_eq!(
        start.page().await[1]["body"],
        "The release notes are ready."
    );
}

#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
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
        if turns > 0 {
            start.history(&["Write release notes"]);
        }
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
        assert_eq!(start.delivery().await, DeliveryState::Held);

        let phones = crate::phone_hub::test_support::personal_phones(&start.state).await;
        let query = PersonalQuery::Timeline {
            conversation: conversation.as_str().unwrap().to_owned(),
            range: PersonalRange::Latest,
            limit: 50,
            reads: Vec::new(),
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
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn only_the_agents_own_history_confirms_an_uncertain_prompt_write() {
    let start = terminal_start(DeliveryOutcome::Fail("write_uncertain", true)).await;
    let sent = &start.sent;
    assert_eq!(sent["receipt"]["state"], "prompt_delivery_uncertain");
    assert_eq!(sent["receipt"]["recovery"]["error_code"], "write_uncertain");
    start.report("waiting", "none", 1);
    let kept = start.page().await;
    assert_eq!(kept[0]["notDelivered"][0]["limit"], "delivery.waiting");
    start.turns(&[("Write release notes", Some("Done"))]);
    start.pass().await;
    assert!(start.page().await[0].get("notDelivered").is_none());
    assert_eq!(start.delivery().await, DeliveryState::Taken);
}

const MODEL: &str = "<command-name>/model</command-name>\n<command-message>model</command-message>\n<command-args></command-args>";

async fn first_answer_after(inputs: &[&str]) {
    for start in [
        terminal_start(DeliveryOutcome::Succeed).await,
        TerminalStart::held().await,
    ] {
        let mut turn = vec![("Write release notes", None)];
        turn.extend(inputs.iter().map(|input| (*input, None)));
        turn.last_mut().unwrap().1 = Some("Done");
        start.turns(&turn);
        start.report("waiting", "none", 1);
        start.pass().await;
        start.pass().await;
        let page = start.page().await;
        assert_eq!(page.len(), 2, "launch: {}", start.sent["receipt"]["state"]);
        assert_eq!(page[1]["body"], "Done");
        assert_eq!(start.delivery().await, DeliveryState::Taken);
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_local_command_during_the_first_turn_keeps_its_answer() {
    first_answer_after(&[MODEL]).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn continuing_an_interrupted_first_turn_keeps_its_answer() {
    first_answer_after(&["[Request interrupted by user]", "continue"]).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_command_that_starts_no_turn_is_not_the_first_prompt() {
    let start = TerminalStart::held().await;
    start.report("waiting", "none", 1);
    start.history(&[MODEL]);
    assert_eq!(
        start.page().await[0]["notDelivered"][0]["limit"],
        "delivery.waiting"
    );
    start.turns(&[(MODEL, None), ("Write release notes", Some("Done"))]);
    assert!(start.page().await[0].get("notDelivered").is_none());
    start.pass().await;
    assert_eq!(start.delivery().await, DeliveryState::Taken);
    assert_eq!(start.page().await[1]["body"], "Done");
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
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

fn first_turn(run: &dure_app::AgentSpawnJournalReceiptV1) -> Completed {
    Completed {
        key: "native:first-provider-prompt-id".into(),
        started_at_ms: Some(run.created_at_ms),
        finished_at_ms: Some(run.updated_at_ms + 1),
        inputs: Vec::new(),
        inputs_complete: true,
        earlier: Vec::new(),
        response: Some("The release notes are ready.".into()),
        chat_turn_id: None,
        initial_prompt_digest: run.plan.request.prompt_digest.clone(),
    }
}

pub(in crate::workflow_tests) async fn assert_personal_start(state: &ServiceState, sent: &Value) {
    assert_eq!(sent["receipt"]["state"], "succeeded", "{sent}");
    let run: dure_app::AgentSpawnJournalReceiptV1 =
        serde_json::from_value(sent["receipt"].clone()).unwrap();
    assert!(run.plan.request.parent_agent.is_some());
    assert!(
        !state
            .store
            .agent_spawn_started_by_agent(&run.operation_id)
            .await
            .unwrap()
    );
    // No separate initial rename here. The start itself must protect the person's name.
    let agent = &run.plan.agent_id;
    let names = state
        .store
        .given_agent_names(std::slice::from_ref(agent))
        .await
        .unwrap();
    assert_eq!(names[0].1.as_deref(), Some("Release notes"));
    let other = dure_app::AgentNameInputV1::new("Other").unwrap();
    assert_eq!(
        state
            .store
            .rename_agent(agent, Some(&other), dure_app::AgentNamedByV1::Agent, false)
            .await
            .unwrap(),
        dure_app::AgentRenameV1::NamedByPerson
    );

    let kept = &sent["conversation"];
    assert_eq!(kept["seq"], 1, "{sent}");
    let conversation = &kept["conversation"];
    let (opened, home) = personal_ops::opened(state, None).await.unwrap();
    assert!(
        answer(state, &opened, &home, agent, &first_turn(&run))
            .await
            .unwrap()
    );
    let page = kept_notice_tests::recent(state).await;
    let row = &page["items"][0];
    assert_eq!(row["conversation"], *conversation);
    assert_eq!(row["unread"], 1);
    let kept = messages(state, conversation.clone()).await;
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0]["author"], json!(opened.person));
    assert_eq!(kept[0]["body"], "Write release notes");
    assert_eq!(kept[1]["body"], "The release notes are ready.");
}

/// The person finds `words`, sent to this start's agent, in the newest
/// conversation of their Work list.
#[cfg(unix)]
pub(in crate::workflow_tests) async fn assert_words_kept(
    state: &ServiceState,
    sent: &Value,
    words: &str,
) {
    let page = kept_notice_tests::recent(state).await;
    let row = &page["items"][0];
    let conversation = &sent["conversation"]["conversation"];
    assert!(conversation.is_string(), "{sent}");
    assert_eq!(row["conversation"], *conversation);
    assert_eq!(
        row["with"][0]["agentId"],
        sent["receipt"]["plan"]["agentId"]
    );
    let kept = messages(state, conversation.clone()).await;
    assert_eq!(kept[0]["body"], words);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_in_work_keeps_their_note_and_reply_when_they_choose_reports_to() {
    let folder = tempfile::tempdir().unwrap();
    for place in [
        json!({"kind":"folder","path":folder.path()}),
        json!({"kind":"no_project"}),
    ] {
        let (_root, state, _, _) = backend().await;
        trust_in_codex(&state.home, folder.path());
        let mut request = note("00000000-1234-4567-89ab-000000000001", place);
        request["parentClaim"] = json!({"agentId":"agent-lead"});
        request["name"] = json!("Release notes");
        let sent = start(&state, request).await.unwrap();
        assert_personal_start(&state, &sent).await;
        assert_eq!(phone_row(&Arc::new(state)).await["unread"], 1);
    }
}

#[tokio::test]
async fn a_replay_uses_its_own_place_until_the_person_has_a_note() {
    let (_root, state, launcher, _) = backend().await;
    let repo = children::register_child_project(&state).await;
    let mut request = note(
        "00000000-1234-4567-89ab-000000000002",
        json!({"kind":"project","projectId":"child-result-project"}),
    );
    request["parentClaim"] = json!({"agentId":"agent-lead"});
    request["name"] = json!("Release notes");
    let mut preview = request.clone();
    preview["prepareOnly"] = json!(true);
    let planned = start(&state, preview).await.unwrap();
    assert!(planned["conversation"].is_null());
    let mut desktop = request.clone();
    desktop["place"] = json!({"kind":"folder","path":repo.path()});
    let sent = start(&state, desktop).await.unwrap();
    assert_eq!(planned["receipt"]["plan"], sent["receipt"]["plan"]);
    assert_personal_start(&state, &sent).await;
    let again = start(&state, request).await.unwrap();
    assert_eq!(again["conversation"], sent["conversation"]);
    assert_eq!(launcher.requests().len(), 1);
}

#[tokio::test]
async fn a_child_reports_to_its_parent_without_a_work_message_or_alert() {
    use crate::child_result_delivery::{self, ChildParent, ChildResultDeliveries};
    use children::{PARENT_SESSION, PARENT_WORKSPACE};

    let (root, mut state, _, wakes) = backend().await;
    state.phone_hub.notices = crate::phone_hub::notices::Notices::new(root.path(), true);
    let (_subscriber, mut alerts) = state.phone_hub.notices.join().unwrap();
    let (context, _) = prepare_exact_session_run(&state).await;
    // Only the recorded plan knows the agent in this pane.
    let mut request = cli_note("from-pane", &root);
    request["parentClaim"] =
        json!({"session":{"sessionId":PARENT_SESSION,"workspaceId":PARENT_WORKSPACE}});
    let sent = start(&state, request).await.unwrap();
    assert_eq!(sent["receipt"]["state"], "succeeded");
    let run = recorded(&state, "from-pane").await;
    let coordinator = AgentIdV1::new("coordinator-1").unwrap();
    assert_eq!(
        run.plan.request.parent_agent.as_ref().unwrap().agent_id,
        coordinator
    );
    let parent = ChildParent::Agent {
        agent_id: coordinator,
        session: run.plan.request.parent.clone(),
    };
    let agent = &run.plan.agent_id;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(agent)
        .await
        .unwrap()
        .unwrap();
    children::report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    let id = child_result_delivery::interaction_id(
        &run.operation_id,
        &parent,
        &format!("turn_completed:{}:1", authority.terminal_epoch),
    );
    let report = children::parent_message(&state, &context, &id).await;
    assert_eq!(
        report["common"]["title"],
        "write-release-notes finished a turn"
    );
    assert_eq!(wakes.requests()[0].session.session_id, PARENT_SESSION);

    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let turn = first_turn(&run);
    let finished = personal_replies::finish(&state, &opened, &home, agent, true)
        .await
        .unwrap();
    assert!(!finished.posted && !finished.waiting);
    assert!(!answer(&state, &opened, &home, agent, &turn).await.unwrap());
    assert!(matches!(
        alerts.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    assert!(
        !personal_replies::answers_a_work_message(&state, agent, &turn)
            .await
            .unwrap()
    );
    assert!(
        personal_replies::discover(&opened, &home)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        personal_replies::recent_agents(&opened, &home)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(!agent_start::note_exists(&state, &run).await.unwrap());
    assert_eq!(sent.get("conversation"), Some(&Value::Null));
    assert!(is_here(&state, &run).await);
}

#[tokio::test]
async fn a_session_only_order_has_no_personal_note_when_the_session_has_an_agent() {
    let (root, state, _, _) = backend().await;
    let _parent = prepare_exact_session_run(&state).await;
    let mut request = cli_note("session-only", &root);
    request["parent"] =
        json!({"sessionId":children::PARENT_SESSION,"workspaceId":children::PARENT_WORKSPACE});
    let sent = start(&state, request).await.unwrap();
    let run = recorded(&state, "session-only").await;
    assert!(run.plan.request.parent.is_some());
    assert!(run.plan.request.parent_agent.is_none());
    assert!(!agent_start::note_exists(&state, &run).await.unwrap());
    assert_eq!(sent["conversation"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_order_stays_out_of_personal_messages_even_while_the_link_is_off() {
    use crate::child_result_delivery::{self, ChildResultDeliveries};
    use crate::workflow_tests::client_outbox_tests::{outbox_request, read_body_accepting};

    for linked in [true, false] {
        let (root, mut state, _, _) = backend().await;
        state.phone_hub.notices = crate::phone_hub::notices::Notices::new(root.path(), true);
        let state = Arc::new(state);
        let (_subscriber, mut alerts) = state.phone_hub.notices.join().unwrap();
        let read = || {
            outbox_request(
                &state,
                "client_outbox.read",
                read_body_accepting(0, &["message", "child_result"]),
            )
        };
        if linked {
            read().await.unwrap();
        }
        let request = client_note("remote", cli_note("remote", &root)["place"].clone());
        let sent = start(&state, request).await.unwrap();
        let run = recorded(&state, "remote").await;
        let agent = &run.plan.agent_id;
        let authority = state
            .store
            .agent_checkpoint_binding_authority(agent)
            .await
            .unwrap()
            .unwrap();
        children::report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
        child_result_delivery::tick(&state, &mut ChildResultDeliveries::new(&state))
            .await
            .unwrap();
        if linked {
            let entry = &read().await.unwrap()["entries"][0];
            assert_eq!(
                entry["recipient"],
                json!({"agentId":"agent-on-the-computer"})
            );
            assert_eq!(entry["content"]["operationId"], json!(run.operation_id));
            assert_eq!(entry["content"]["outcome"], "turn_completed");
        }
        let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
        assert!(
            !answer(&state, &opened, &home, agent, &first_turn(&run))
                .await
                .unwrap()
        );
        assert!(!agent_start::note_exists(&state, &run).await.unwrap());
        assert_eq!(sent["conversation"], Value::Null);
        assert!(is_here(&state, &run).await);
        assert_eq!(kept_notice_tests::recent(&state).await["items"], json!([]));
        assert_eq!(phone_items(&state).await, json!([]));
        assert!(matches!(
            alerts.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
    }
}

fn unlinked_note(key: &str, root: &TempDir) -> Value {
    let mut request = cli_note(key, root);
    request["startedByAgent"] = json!(true);
    request
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unlinked_agent_order_keeps_the_worker_without_a_personal_report_or_alert() {
    let (root, mut state, _, _) = backend().await;
    state.phone_hub.notices = crate::phone_hub::notices::Notices::new(root.path(), true);
    let state = Arc::new(state);
    let (_subscriber, mut alerts) = state.phone_hub.notices.join().unwrap();
    let sent = start(&state, unlinked_note("unlinked", &root))
        .await
        .unwrap();
    let run = recorded(&state, "unlinked").await;
    let request = &run.plan.request;
    assert!(request.parent.is_none());
    assert!(request.parent_agent.is_none());
    assert!(request.parent_client.is_none());
    assert!(
        state
            .store
            .agent_spawn_started_by_agent(&run.operation_id)
            .await
            .unwrap()
    );
    assert_eq!(sent["receipt"]["state"], "succeeded");
    assert_eq!(sent["conversation"], Value::Null);
    assert!(!agent_start::note_exists(&state, &run).await.unwrap());
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    assert!(
        !answer(
            &state,
            &opened,
            &home,
            &run.plan.agent_id,
            &first_turn(&run)
        )
        .await
        .unwrap()
    );
    assert!(is_here(&state, &run).await);
    assert!(
        personal_replies::discover(&opened, &home)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(kept_notice_tests::recent(&state).await["items"], json!([]));
    assert_eq!(phone_items(&state).await, json!([]));
    assert!(matches!(
        alerts.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));

    // A deliberate dure notify is still the first personal message.
    let notice =
        json!({"schemaVersion":1, "text":"Please review", "sender":{"agentId":run.plan.agent_id}});
    let sent = kept_notice_tests::notify(&state, notice).await;
    let kept = &sent["result"]["kept"];
    assert_eq!(kept["seq"], 1);
    let page = messages(&state, kept["conversation"].clone()).await;
    assert_eq!(page[0]["body"], "Please review");
    assert_eq!(phone_row(&state).await["unread"], 1);
    assert_eq!(
        kept_notice_tests::recent(&state).await["items"][0]["unread"],
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_plan_keeps_its_origin_across_a_command_update_in_either_direction() {
    for marked in [true, false] {
        let (root, state, launcher, _) = backend().await;
        let state = Arc::new(state);
        let request = |agent: bool| {
            if agent {
                unlinked_note("update", &root)
            } else {
                cli_note("update", &root)
            }
        };
        let mut prepare = request(marked);
        prepare["prepareOnly"] = json!(true);
        let planned = start(&state, prepare).await.unwrap();
        let sent = start(&state, request(!marked)).await.unwrap();
        let retry = start(&state, request(marked)).await.unwrap();
        assert_eq!(sent["receipt"]["plan"], planned["receipt"]["plan"]);
        assert_eq!(retry["conversation"], sent["conversation"]);
        assert_eq!(launcher.requests().len(), 1);
        let run = recorded(&state, "update").await;
        assert_eq!(
            agent_start::note_exists(&state, &run).await.unwrap(),
            !marked
        );
        let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
        assert_eq!(
            answer(
                &state,
                &opened,
                &home,
                &run.plan.agent_id,
                &first_turn(&run)
            )
            .await
            .unwrap(),
            !marked
        );
        if marked {
            assert_eq!(phone_items(&state).await, json!([]));
        } else {
            assert_eq!(
                messages(&state, sent["conversation"]["conversation"].clone())
                    .await
                    .len(),
                2
            );
            assert_eq!(phone_row(&state).await["unread"], 1);
            assert_eq!(
                kept_notice_tests::recent(&state).await["items"][0]["unread"],
                1
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_answers_the_person_only_once_it_takes_their_message() {
    check_first_message(true, child_note).await;
    check_first_message(false, child_note).await;
    check_first_message(false, |key, root| {
        client_note(key, cli_note(key, root)["place"].clone())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unlinked_worker_answers_the_person_after_their_own_message() {
    check_first_message(false, unlinked_note).await;
}

async fn check_first_message(during_first_turn: bool, order: fn(&str, &TempDir) -> Value) {
    use crate::agent_final_response::turn::Input;
    use crate::phone_hub::personal_route::{Route, Runtimes, pass};
    use dure_provider_profile::transcript::{final_turn::InputOrigin, inbox_wake::InboxWake};
    use team_personal_tests::{command, post, request};

    let (root, state, _, wakes) = backend().await;
    let state = Arc::new(state);
    start(&state, order("during", &root)).await.unwrap();
    let run = recorded(&state, "during").await;
    let agent = &run.plan.agent_id;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(agent)
        .await
        .unwrap()
        .unwrap();
    // Register the child's exact terminal inbox as the provider integration does.
    let mut body = existing_session_run_body();
    let session = run
        .completed
        .iter()
        .find_map(|stage| match &stage.evidence {
            dure_app::AgentSpawnStageEvidenceV1::RuntimeLaunch { session, .. } => Some(session),
            _ => None,
        })
        .unwrap();
    body["session"] = json!(session);
    state
        .store
        .converge_agent_checkpoint_provider_conversation(&authority, "child-conversation")
        .await
        .unwrap();
    let (activity, count) = if during_first_turn {
        ("working", "0")
    } else {
        ("waiting", "1")
    };
    children::report_child(&state, &authority, "ready", activity, ("none", None), count);
    let created = invoke_orchestration(&state, "child-inbox", "run.create", body).await;
    assert_eq!(created["method"], "run.create", "{created}");
    let opened_dm = request(
        &state,
        "team.personal_open",
        json!({"schemaVersion":1,"agentId":agent}),
    )
    .await
    .unwrap();
    let dm = opened_dm["conversation"].clone();
    let conversation = serde_json::from_value(dm.clone()).unwrap();
    command(
        &state,
        None,
        &post(&conversation, "What changed?", "question"),
    )
    .await
    .unwrap();
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let mut turn = first_turn(&run);
    assert!(!answer(&state, &opened, &home, agent, &turn).await.unwrap());
    let passed = pass(&state, &opened, &mut Route::default(), &Runtimes)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 1, "{passed:?}");
    let wake = InboxWake::read(&wakes.requests()[0].handoff).unwrap();
    assert!(!answer(&state, &opened, &home, agent, &turn).await.unwrap());
    if !during_first_turn {
        turn.key = "native:next-turn".into();
        turn.initial_prompt_digest = None;
    }
    turn.finished_at_ms = Some(crate::now_ms().unwrap());
    turn.inputs.push(Input {
        taken: true,
        client_message_id: None,
        origin: InputOrigin::InboxWake(wake),
        by_person: false,
    });
    assert!(answer(&state, &opened, &home, agent, &turn).await.unwrap());
    let kept = messages(&state, dm).await;
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0]["author"], json!(opened.person));
    assert_eq!(kept[0]["body"], "What changed?");
    assert_eq!(kept[1]["body"], "The release notes are ready.");
    assert_eq!(
        kept_notice_tests::recent(&state).await["items"][0]["unread"],
        1
    );
    assert_eq!(phone_row(&state).await["unread"], 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_can_open_work_with_a_question() {
    check_question(child_note).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unlinked_worker_can_still_notify_the_person_with_a_question() {
    check_question(unlinked_note).await;
}

async fn check_question(order: fn(&str, &TempDir) -> Value) {
    let (root, mut state, _, _) = backend().await;
    state.phone_hub.notices = crate::phone_hub::notices::Notices::new(root.path(), true);
    let state = Arc::new(state);
    start(&state, order("asks", &root)).await.unwrap();
    let run = recorded(&state, "asks").await;
    let ask = kept_notice_tests::asking(run.plan.agent_id.as_str(), "Which way?");
    let reply = kept_notice_tests::notify(&state, ask).await;
    let kept = &reply["result"]["kept"];
    assert_eq!(kept["seq"], 1, "{reply}");
    let page = messages(&state, kept["conversation"].clone()).await;
    assert_eq!(page[0]["body"], "Which way?");
    assert_eq!(page[0]["ask"]["state"], "open");
    assert_eq!(
        kept_notice_tests::recent(&state).await["items"][0]["unread"],
        1
    );
    assert_eq!(phone_row(&state).await["unread"], 1);
}

#[tokio::test]
async fn replay_settles_a_childs_first_note_kept_before_the_update() {
    use dure_team::id::{AgentRef, ClientId};

    let (root, state, _, _) = backend().await;
    let mut request = child_note("old-key", &root);
    request["name"] = json!("Release notes");
    let mut plan = request.clone();
    plan["prepareOnly"] = json!(true);
    start(&state, plan).await.unwrap();
    let run = recorded(&state, "old-key").await;
    let agent = &run.plan.agent_id;
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let kept = opened
        .keep_start_note(
            &home,
            AgentRef::new(agent.as_str()).unwrap(),
            run.plan.request.agent_name.clone(),
            request["note"].as_str().unwrap().into(),
            Vec::new(),
            ClientId::new(format!("start-{}", run.operation_id.as_str())).unwrap(),
        )
        .await
        .unwrap();
    let crate::team::Decided::Done((conversation, seq)) = kept else {
        panic!("note refused")
    };
    let sent = start(&state, request).await.unwrap();
    assert_eq!(
        sent["conversation"],
        json!({"conversation":conversation,"seq":seq})
    );
    let applied = recorded(&state, "old-key").await;
    let names = state
        .store
        .given_agent_names(std::slice::from_ref(agent))
        .await
        .unwrap();
    assert_eq!(names[0].1.as_deref(), Some("Release notes"));
    // An old note doesn't make this a name given by the person.
    let other = dure_app::AgentNameInputV1::new("Other").unwrap();
    assert_eq!(
        state
            .store
            .rename_agent(agent, Some(&other), dure_app::AgentNamedByV1::Agent, false)
            .await
            .unwrap(),
        dure_app::AgentRenameV1::Renamed { changed: true }
    );
    assert!(
        answer(&state, &opened, &home, agent, &first_turn(&applied))
            .await
            .unwrap()
    );
    assert_eq!(messages(&state, json!(conversation)).await.len(), 2);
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

fn first_response(receipt: &dure_app::AgentSpawnJournalReceiptV1) -> Completed {
    Completed {
        initial_prompt_digest: None,
        ..first_turn(receipt)
    }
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
    let mut turn = first_response(&receipt);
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

/// Store the order just as agent_spawn.start did before #4086, then let
/// the real Run settle its delivery and the completed turn post its answer.
async fn old_order(
    state: &ServiceState,
    request: Value,
) -> (
    dure_app::AgentSpawnJournalReceiptV1,
    dure_team::id::ResourceId,
) {
    let key = request["idempotencyKey"].as_str().unwrap().to_owned();
    let dm = held_order(state, &request).await;
    assert_eq!(
        start(state, request).await.unwrap()["receipt"]["state"],
        "succeeded"
    );
    (recorded(state, &key).await, dm)
}

async fn held_order(state: &ServiceState, request: &Value) -> dure_team::id::ResourceId {
    use dure_team::id::{AgentRef, ClientId};
    let key = request["idempotencyKey"].as_str().unwrap();
    let mut plan = request.clone();
    plan["prepareOnly"] = json!(true);
    start(state, plan).await.unwrap();
    let run = recorded(state, key).await;
    let (opened, home) = personal_ops::opened(state, None).await.unwrap();
    let kept = opened
        .keep_start_note(
            &home,
            AgentRef::new(run.plan.agent_id.as_str()).unwrap(),
            run.plan.request.agent_name,
            request["note"].as_str().unwrap().into(),
            Vec::new(),
            ClientId::new(format!("start-{}", run.operation_id.as_str())).unwrap(),
        )
        .await
        .unwrap();
    let crate::team::Decided::Done((dm, 1)) = kept else {
        panic!("note refused")
    };
    dm
}

/// The desktop identifies the only DM target by the whole party list. An
/// order its agent never got isn't the person's waiting message either.
#[tokio::test]
async fn old_order_on_desktop_is_never_the_persons_and_keeps_its_retry() {
    let (root, state, _, _) = backend_launching(vec![
        LaunchOutcome::Fail("launch_failed"),
        LaunchOutcome::Succeed,
    ])
    .await;
    let request = child_note("run-000011112222", &root);
    let dm = held_order(&state, &request).await;
    let failed = start(&state, request).await.unwrap();
    assert_eq!(failed["receipt"]["state"], "retry_required");
    let (opened, _) = personal_ops::opened(&state, None).await.unwrap();
    let recent = kept_notice_tests::recent(&state).await;
    let waiting = &recent["items"][0];
    assert_eq!(waiting["with"].as_array().unwrap().len(), 1);
    assert_eq!(waiting["newest"]["author"], waiting["with"][0]["principal"]);
    assert_eq!(waiting["with"][0]["here"], true);
    let (again, conversation) = again_from_work(&state, &failed).await;
    assert_eq!(conversation, json!(dm));
    assert_eq!(again["receipt"]["state"], "succeeded");
    let delivered = &kept_notice_tests::recent(&state).await["items"][0];
    assert_eq!(delivered["with"].as_array().unwrap().len(), 1);
    assert_eq!(
        delivered["with"][0]["principal"],
        waiting["with"][0]["principal"]
    );
    assert_eq!(
        delivered["newest"]["author"],
        delivered["with"][0]["principal"]
    );
    let lead = &messages(&state, json!(dm)).await[0]["author"];
    assert_ne!(lead, &delivered["newest"]["author"]);
    assert_ne!(lead, &json!(opened.person));
}

#[tokio::test]
async fn a_held_old_order_names_the_lead_as_its_author() {
    use dure_team::id::AgentRef;
    let (root, state, _, _) = backend().await;
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let crate::team::Decided::Done((_, lead)) = opened
        .open_with(&home, AgentRef::new("agent-lead").unwrap(), "Lead".into())
        .await
        .unwrap()
    else {
        panic!("lead missing")
    };
    let key = "run-333344445555";
    let dm = held_order(&state, &child_note(key, &root)).await;
    let run = recorded(&state, key).await;
    assert_eq!(messages(&state, json!(dm)).await[0]["author"], json!(lead));

    discard(&state, &json!(run.operation_id)).await.unwrap();
    let row = &kept_notice_tests::recent(&state).await["items"][0];
    assert_eq!(row["newest"]["author"], row["with"][0]["principal"]);
    assert_eq!(row["unread"], 0);
    assert_eq!(messages(&state, json!(dm)).await[0]["author"], json!(lead));
}

#[tokio::test]
async fn a_held_old_order_stays_the_agents_on_desktop_after_rehosting() {
    let (root, state, _, _) = backend_launching(vec![LaunchOutcome::Fail("launch_failed")]).await;
    let request = child_note("run-666677778888", &root);
    let dm = held_order(&state, &request).await;
    let failed = start(&state, request).await.unwrap();
    assert_eq!(failed["receipt"]["state"], "retry_required");
    let before = kept_notice_tests::recent(&state).await;

    state.phone_hub.shutdown().await;
    state.phone_hub.host(Weak::new()).await.unwrap();
    let recent = kept_notice_tests::recent(&state).await;
    let row = &recent["items"][0];
    assert_eq!(row["conversation"], json!(dm));
    assert_eq!(row["with"].as_array().unwrap().len(), 1);
    assert_eq!(row["with"][0]["here"], true);
    assert_eq!(row["newest"]["author"], row["with"][0]["principal"]);
    assert_eq!(recent, before);
}

async fn phone_row(state: &Arc<ServiceState>) -> Value {
    phone_items(state).await[0].clone()
}

async fn phone_items(state: &Arc<ServiceState>) -> Value {
    use dure_hub_protocol::personal::{PersonalKind, PersonalOutcome, PersonalQuery};
    let phones = crate::phone_hub::test_support::personal_phones(state).await;
    tokio::task::spawn_blocking(move || {
        let query = PersonalQuery::Recent {
            kinds: vec![PersonalKind::Dm],
            limit: 50,
            after: None,
        };
        let PersonalOutcome::Result(result) =
            dure_phone_hub::personal::answer_query(Ok(&phones), Ok(query)).outcome
        else {
            panic!("no phone answer")
        };
        result["answer"]["with"]["items"].clone()
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn old_order_on_phone_follows_the_leads_live_name() {
    let (root, state, _, _) = backend().await;
    let state = Arc::new(state);
    known_agent(&state, "agent-lead", "lead-project").await;
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    opened
        .open_with(
            &home,
            dure_team::id::AgentRef::new("agent-lead").unwrap(),
            "Stale".into(),
        )
        .await
        .unwrap();
    let (run, _) = old_order(&state, child_note("run-aabbccddeeff", &root)).await;
    // This lead's registered display name is its raw agent ID.
    assert!(phone_row(&state).await["with"][1].get("name").is_none());
    for name in ["Lead", "Renamed"] {
        crate::workflow_tests::agent_name_tests::rename(&state, "agent-lead", name, None)
            .await
            .unwrap();
        let row = phone_row(&state).await;
        assert_eq!(row["with"][0]["agentId"], json!(run.plan.agent_id));
        assert_eq!(row["with"][1]["principal"], row["newest"]["author"]);
        assert_eq!(row["with"][1]["name"], name);
        assert!(row["with"][1].get("agentId").is_none());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn old_order_on_phone_never_uses_an_id_for_an_unknown_lead() {
    for remote in [true, false] {
        let (root, state, _, _) = backend().await;
        let state = Arc::new(state);
        let request = if remote {
            client_note("custom", json!({"kind":"no_project"}))
        } else {
            child_note("run-0123456789ab", &root)
        };
        old_order(&state, request).await;
        let row = phone_row(&state).await;
        assert_eq!(row["with"][1]["principal"], row["newest"]["author"]);
        assert!(row["with"][1].get("name").is_none(), "{row}");
    }
}

#[tokio::test]
async fn old_order_scan_failure_logs_once_per_attempt_and_backs_off() {
    use dure_team::host::Query;
    use tokio::time::{Duration, advance, pause};
    let (_root, state, _, _) = backend().await;
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let crate::team::Decided::Done(mut page) = opened
        .ask(
            &home,
            crate::team::Who::Person {
                present: Default::default(),
            },
            Query::Conversations {
                after: None,
                limit: 50,
            },
        )
        .await
        .unwrap()
    else {
        panic!("no page")
    };
    state.store.close().await;
    pause();
    let _ = crate::backend_log::take_recorded();
    for delay in [1, 2, 4, 8, 16, 32, 60, 60] {
        opened.project_orders(&state, &home, &mut page, false).await;
        let events = crate::backend_log::take_recorded();
        let failures: Vec<_> = events
            .iter()
            .filter(|event| event.field("step") == Some(&json!("read_orders")))
            .collect();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].field("reason"), Some(&json!("unavailable")));
        advance(Duration::from_millis(delay * 1000 - 1)).await;
        opened.project_orders(&state, &home, &mut page, true).await;
        assert!(
            crate::backend_log::take_recorded()
                .iter()
                .all(|event| event.field("step") != Some(&json!("read_orders")))
        );
        advance(Duration::from_millis(1)).await;
    }
}

#[tokio::test]
async fn an_old_order_and_its_report_offer_no_choices() {
    let (root, state, _, _) = backend().await;
    let mut request = child_note("run-abcdef012345", &root);
    let text = "Which?\n- One\n- Two";
    request["note"] = json!(text);
    let (run, dm) = old_order(&state, request).await;
    let page = messages(&state, json!(dm)).await;
    assert_eq!(page[0]["body"], text);
    assert_eq!(page[0].get("choices"), None);
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let mut turn = first_turn(&run);
    turn.response = Some(text.into());
    assert!(
        answer(&state, &opened, &home, &run.plan.agent_id, &turn)
            .await
            .unwrap()
    );
    let page = messages(&state, json!(dm)).await;
    assert_eq!(page[1]["body"], text);
    assert_eq!(page[1].get("choices"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn old_order_and_report_are_the_agents_on_desktop_and_phone() {
    use dure_hub_protocol::personal::{
        PersonalKind, PersonalOutcome, PersonalQuery, PersonalRange,
    };
    use dure_phone_hub::personal::answer_query;
    use dure_team::host::Query;
    use dure_team::id::AgentRef;

    let (root, mut state, _, _) = backend().await;
    state.phone_hub.notices = crate::phone_hub::notices::Notices::new(root.path(), true);
    let state = Arc::new(state);
    let (_subscriber, mut alerts) = state.phone_hub.notices.join().unwrap();
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let crate::team::Decided::Done((_, lead)) = opened
        .open_with(&home, AgentRef::new("agent-lead").unwrap(), "Lead".into())
        .await
        .unwrap()
    else {
        panic!("lead missing")
    };
    let cursor = watch(&state, None).await["cursor"].clone();
    let (run, dm) = old_order(&state, child_note("run-abcdef012345", &root)).await;
    let agent = &run.plan.agent_id;
    let turn = first_turn(&run);
    assert!(answer(&state, &opened, &home, agent, &turn).await.unwrap());
    assert!(!answer(&state, &opened, &home, agent, &turn).await.unwrap());
    assert!(matches!(
        alerts.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    let feed = watch(&state, Some(&cursor)).await;
    assert_eq!(feed["gap"], true);
    let page = messages(&state, json!(dm)).await;
    assert_eq!(page.len(), 2);
    assert_eq!(page[0]["author"], json!(lead));
    assert_eq!(page[0]["body"], "Write release notes");
    assert_eq!(page[1]["body"], "The release notes are ready.");
    assert!(
        feed["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["id"] == page[0]["id"] && event["author"] == json!(lead))
    );
    let recent = kept_notice_tests::recent(&state).await;
    let row = &recent["items"][0];
    assert_eq!(row["newest"]["author"], page[1]["author"]);
    assert_eq!(row["unread"], 0);
    assert_eq!(row["lastReadSeq"], 1);
    assert_eq!(row["asking"], 0);
    let list = team_personal_tests::query(
        &state,
        None,
        &Query::Conversations {
            after: None,
            limit: 50,
        },
    )
    .await
    .unwrap();
    let listed = list["answer"]["with"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["conversation"]["id"] == json!(dm))
        .unwrap();
    assert_eq!(listed["unread"], 0);
    assert_eq!(listed["lastReadSeq"], 1);

    let phones = crate::phone_hub::test_support::personal_phones(&state).await;
    let conversation = dm.to_string();
    let (phone, timeline) = tokio::task::spawn_blocking(move || {
        let read = |query| {
            let PersonalOutcome::Result(result) = answer_query(Ok(&phones), Ok(query)).outcome
            else {
                panic!("no phone answer")
            };
            result["answer"]["with"].clone()
        };
        (
            read(PersonalQuery::Recent {
                kinds: vec![PersonalKind::Dm],
                limit: 50,
                after: None,
            }),
            read(PersonalQuery::Timeline {
                conversation,
                range: PersonalRange::Latest,
                limit: 50,
                reads: Vec::new(),
            }),
        )
    })
    .await
    .unwrap();
    assert_eq!(phone["items"][0]["unread"], 0);
    assert_eq!(phone["items"][0]["lastReadSeq"], 1);
    assert_eq!(timeline["messages"], json!(page));
    // The phone identifies all non-person authors by this list.
    assert!(
        phone["items"][0]["with"]
            .as_array()
            .unwrap()
            .iter()
            .any(|party| party["principal"] == json!(lead))
    );
    assert_eq!(
        opened
            .authored_message(dm.clone(), 1)
            .await
            .unwrap()
            .unwrap()
            .author,
        opened.person
    );
    state.phone_hub.shutdown().await;
    state.phone_hub.host(Weak::new()).await.unwrap();
    assert_eq!(kept_notice_tests::recent(&state).await, recent);
    assert_eq!(messages(&state, json!(dm)).await, page);
}

#[tokio::test]
async fn an_old_order_report_after_a_notice_does_not_alert_the_person() {
    recovered_order(false).await;
}

#[tokio::test]
async fn an_old_order_report_after_a_notice_leaves_only_the_notice_unread() {
    recovered_order(true).await;
}

async fn recovered_order(check_unread: bool) {
    let (root, mut state, _, _) = backend().await;
    state.phone_hub.notices = crate::phone_hub::notices::Notices::new(root.path(), true);
    let state = Arc::new(state);
    let (run, dm) = old_order(&state, child_note("run-abcdef012345", &root)).await;
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let agent = &run.plan.agent_id;
    let mut first = first_turn(&run);
    let next = crate::now_ms().unwrap();
    first.finished_at_ms = Some(next);
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let sent = kept_notice_tests::notify(
        &state,
        json!({
            "schemaVersion": 1, "text":"Agent notice", "sender":{"agentId":agent}
        }),
    )
    .await;
    assert_eq!(sent["result"]["kept"]["seq"], 2, "{sent}");
    assert_eq!(
        kept_notice_tests::recent(&state).await["items"][0]["unread"],
        1
    );
    let (_subscriber, mut alerts) = state.phone_hub.notices.join().unwrap();
    assert_eq!(
        personal_replies::conclude(&state, &opened, &home, agent, &first, (Some(next), None))
            .await
            .unwrap(),
        personal_replies::TurnAnswer::Posted
    );
    let page = messages(&state, json!(dm)).await;
    assert_eq!(page.len(), 3);
    assert_eq!(page[2]["body"], "The release notes are ready.");
    if check_unread {
        for _ in 0..2 {
            let row = &kept_notice_tests::recent(&state).await["items"][0];
            assert_eq!(row["unread"], 1);
            assert_eq!(row["lastReadSeq"], 1);
            state.phone_hub.shutdown().await;
            state.phone_hub.host(Weak::new()).await.unwrap();
        }
    } else {
        assert!(matches!(
            alerts.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
    }
}

#[tokio::test]
async fn old_order_reverts_to_the_original_conversation_when_the_person_writes() {
    use team_personal_tests::{command, post};
    let (root, state, _, _) = backend().await;
    let (run, dm) = old_order(&state, child_note("run-123456789abc", &root)).await;
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    assert!(
        answer(
            &state,
            &opened,
            &home,
            &run.plan.agent_id,
            &first_turn(&run)
        )
        .await
        .unwrap()
    );
    let row = &kept_notice_tests::recent(&state).await["items"][0];
    assert_eq!(row["unread"], 0);
    assert_eq!(row["lastReadSeq"], 1);
    assert_eq!(row["newest"]["seq"], 2);
    command(
        &state,
        None,
        &dure_team::host::Command::MarkRead {
            conversation: dm.clone(),
            seq: 2,
        },
    )
    .await
    .unwrap();
    let cursor = watch(&state, None).await["cursor"].clone();
    command(&state, None, &post(&dm, "My own question", "mine"))
        .await
        .unwrap();
    // Other open windows must refresh the first message too.
    assert_eq!(watch(&state, Some(&cursor)).await["gap"], true);
    for _ in 0..2 {
        let row = &kept_notice_tests::recent(&state).await["items"][0];
        assert_eq!(row["unread"], 0);
        assert_eq!(row["lastReadSeq"], 3);
        assert_eq!(
            messages(&state, json!(dm)).await[0]["author"],
            json!(opened.person)
        );
        state.phone_hub.shutdown().await;
        state.phone_hub.host(Weak::new()).await.unwrap();
    }
}

#[tokio::test]
async fn posting_without_opening_an_old_order_keeps_the_original_unread_count() {
    use team_personal_tests::{command, post};
    let (root, state, _, _) = backend().await;
    let (run, dm) = old_order(&state, child_note("run-9999aaaabbbb", &root)).await;
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let agent = &run.plan.agent_id;
    assert!(
        answer(&state, &opened, &home, agent, &first_turn(&run))
            .await
            .unwrap()
    );
    let before = kept_notice_tests::recent(&state).await;
    assert_eq!(before["items"][0]["unread"], 0);
    assert_eq!(before["items"][0]["lastReadSeq"], 1);

    command(&state, None, &post(&dm, "My own question", "mine"))
        .await
        .unwrap();
    let row = &kept_notice_tests::recent(&state).await["items"][0];
    assert_eq!(row["lastReadSeq"], 1);
    assert_eq!(row["unread"], 2);
    assert_eq!(
        messages(&state, json!(dm)).await[0]["author"],
        json!(opened.person)
    );
}

#[tokio::test]
async fn old_order_without_its_receipt_stays_personal() {
    let (root, state, _, _) = backend().await;
    let (run, dm) = old_order(&state, child_note("run-112233445566", &root)).await;
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let agent = &run.plan.agent_id;
    assert!(
        answer(&state, &opened, &home, agent, &first_turn(&run))
            .await
            .unwrap()
    );
    state.phone_hub.shutdown().await;
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(root.path().join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("DELETE FROM agent_spawn_receipts WHERE operation_id = ?1")
        .bind(run.operation_id.as_str())
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    state.phone_hub.host(Weak::new()).await.unwrap();
    assert_eq!(
        messages(&state, json!(dm)).await[0]["author"],
        json!(opened.person)
    );
    assert_eq!(
        kept_notice_tests::recent(&state).await["items"][0]["unread"],
        1
    );
}

#[tokio::test]
async fn old_order_with_a_retry_key_of_its_own_is_the_agents() {
    // `dure run --idempotency-key` takes any key, as scripts pass one.
    for key in ["run-custom", "nightly-build-7", "press"] {
        let (_root, state, _, _) = backend().await;
        let mut request = note(key, json!({"kind":"no_project"}));
        request["parentClaim"] = json!({"agentId":"agent-lead"});
        let (_, dm) = old_order(&state, request).await;
        let (opened, _) = personal_ops::opened(&state, None).await.unwrap();
        let row = &kept_notice_tests::recent(&state).await["items"][0];
        assert_eq!(
            row["newest"]["author"], row["with"][0]["principal"],
            "{key}"
        );
        assert_eq!(row["unread"], 0, "{key}");
        assert_ne!(
            messages(&state, json!(dm)).await[0]["author"],
            json!(opened.person),
            "{key}"
        );
    }
}

#[tokio::test]
async fn old_order_does_not_hide_reports_to() {
    for key in ["00000000-1234-4567-89ab-000000000000", "press-123"] {
        let (_root, state, _, _) = backend().await;
        let mut request = note(key, json!({"kind":"no_project"}));
        request["parentClaim"] = json!({"agentId":"agent-lead"});
        let (run, dm) = old_order(&state, request).await;
        let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
        assert!(
            answer(
                &state,
                &opened,
                &home,
                &run.plan.agent_id,
                &first_turn(&run)
            )
            .await
            .unwrap()
        );
        assert_eq!(
            kept_notice_tests::recent(&state).await["items"][0]["unread"],
            1
        );
        assert_eq!(
            messages(&state, json!(dm)).await[0]["author"],
            json!(opened.person)
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn old_order_from_another_computer_leaves_notices_and_questions_unread() {
    let (root, mut state, _, _) = backend().await;
    state.phone_hub.notices = crate::phone_hub::notices::Notices::new(root.path(), true);
    let state = Arc::new(state);
    let request = client_note("custom", json!({"kind":"no_project"}));
    let (run, dm) = old_order(&state, request).await;
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let row = &kept_notice_tests::recent(&state).await["items"][0];
    assert_ne!(row["newest"]["author"], json!(opened.person));
    assert_eq!(row["with"].as_array().unwrap().len(), 1);
    assert!(
        row["with"]
            .as_array()
            .unwrap()
            .iter()
            .any(|party| party["principal"] == row["newest"]["author"])
    );
    let agent = &run.plan.agent_id;
    assert!(
        answer(&state, &opened, &home, agent, &first_turn(&run))
            .await
            .unwrap()
    );
    assert_eq!(
        kept_notice_tests::recent(&state).await["items"][0]["unread"],
        0
    );
    for (seq, text) in [(3, "A separate notice"), (4, "Approve?")] {
        let mut notice = kept_notice_tests::asking(agent.as_str(), text);
        if seq == 3 {
            notice.as_object_mut().unwrap().remove("ask");
        }
        let sent = kept_notice_tests::notify(&state, notice).await;
        assert_eq!(sent["result"]["kept"]["seq"], seq, "{sent}");
        let row = &kept_notice_tests::recent(&state).await["items"][0];
        assert_eq!(row["unread"], seq - 2);
        assert_eq!(row["asking"], seq - 3);
    }
    team_personal_tests::command(
        &state,
        None,
        &dure_team::host::Command::MarkRead {
            conversation: dm,
            seq: 4,
        },
    )
    .await
    .unwrap();
    let row = &kept_notice_tests::recent(&state).await["items"][0];
    assert_eq!(row["unread"], 0);
    assert_eq!(row["lastReadSeq"], 4);
    assert_eq!(row["asking"], 1);
}

async fn late_work_start(accepted: bool, lost: bool) {
    use dure_app::{
        AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1, AgentTimelineMutationV1,
        AgentTurnEffectStateV1,
    };
    let (_root, mut state, _, _) = backend().await;
    let provider = crate::workflow_tests::schedule_runtime_tests::late_prompt::install(&mut state);
    let state = Arc::new(state);
    let mut request = note("late", json!({"kind":"no_project"}));
    request
        .as_object_mut()
        .unwrap()
        .remove("interactionPreference");
    let task = tokio::spawn({
        let state = state.clone();
        async move { start(&state, request).await.unwrap() }
    });
    tokio::time::timeout(HANG_DEADLINE, provider.first.notified())
        .await
        .unwrap();
    clock_advances(Duration::from_secs(31)).await;
    let sent = task.await.unwrap();
    let run = recorded(&state, "late").await;
    let agent = &run.plan.agent_id;
    let (turn, id) = dure_app::structured_prompt_identity(&run.operation_id).unwrap();
    let conversation = sent["conversation"]["conversation"].clone();
    let (opened, home) = personal_ops::opened(&state, None).await.unwrap();
    let page = || messages(&state, conversation.clone());
    let finish = || personal_replies::finish(&state, &opened, &home, agent, true);
    assert_eq!(sent["receipt"]["state"], "prompt_delivery_uncertain");
    assert!(!finish().await.unwrap().posted);
    assert_eq!(
        page().await[0]["notDelivered"][0]["limit"],
        "delivery.waiting"
    );
    let binding = state
        .store
        .agent_interaction_for_agent(agent)
        .await
        .unwrap()
        .unwrap();
    team_personal_tests::check_prepared_wait(&state, &binding, &id, async || {
        page().await[0]["notDelivered"][0]["limit"].clone()
    })
    .await;
    provider.lost.store(lost, Ordering::SeqCst);
    provider.accept.store(accepted, Ordering::SeqCst);
    provider.closed.notify_one();
    eventually(async || {
        state
            .store
            .agent_input_effect(&binding.interaction_session_id, &id)
            .await
            .unwrap()
            .unwrap()
            .state
            != AgentTurnEffectStateV1::Prepared
    })
    .await
    .unwrap();
    assert!(!finish().await.unwrap().posted);
    let deliveries = opened
        .message_deliveries(
            serde_json::from_value(conversation.clone()).unwrap(),
            vec![1],
        )
        .await
        .unwrap();
    assert_eq!(
        deliveries[0].state,
        if lost {
            DeliveryState::Held
        } else if accepted {
            DeliveryState::Taken
        } else {
            DeliveryState::Dropped
        }
    );
    assert_eq!(recorded(&state, "late").await.state, run.state);
    if !accepted {
        assert_eq!(
            page().await[0]["notDelivered"][0]["limit"],
            if lost {
                "delivery.unconfirmed"
            } else {
                "delivery.failed"
            }
        );
        // The Work list's row says the same of it (#4301).
        let row = &kept_notice_tests::recent(&state).await["items"][0];
        assert_eq!(row.get("messagesUnconfirmed").is_some(), lost, "{row}");
        return;
    }
    let mut chat = children::ChatConversation {
        binding,
        sequence: 0,
    };
    let row = |mut row: AgentTimelineMutationV1| {
        let AgentTimelineMutationV1::Append { item } = &mut row else {
            unreachable!()
        };
        item.turn_id = Some(turn.clone());
        item.client_message_id = Some(id.clone());
        item.created_at_ms = now_ms().unwrap();
        row
    };
    // Claude answers the first message while another already waits in its turn.
    let mut result = chat.message("result", AgentTimelineMessageRoleV1::Assistant, "");
    let AgentTimelineMutationV1::Append { item } = &mut result else {
        unreachable!()
    };
    item.body = dure_app::AgentTimelineItemBodyV1::ProviderEvidence {
        namespace: "provider.claude".into(),
        kind: "provider_event".into(),
        value: json!({"type": "result", "answered": [&id], "failed": false}),
    };
    let first = "The release notes are ready.";
    let first = chat.message("first", AgentTimelineMessageRoleV1::Assistant, first);
    chat.commit(&state, vec![row(first), row(result)]).await;
    chat.commit(
        &state,
        vec![row(chat.message(
            "reply",
            AgentTimelineMessageRoleV1::Assistant,
            "For somebody else",
        ))],
    )
    .await;
    let progress = personal_ops::dispatch(
        &state,
        "team.personal_query",
        &json!({
            "schemaVersion":1,
            "query":{"read":"timeline","conversation":conversation,"range":"latest","limit":50}
        }),
    )
    .await
    .unwrap();
    assert!(
        progress["answer"]["with"]["progress"].is_object(),
        "{progress}"
    );
    chat.commit(
        &state,
        vec![row(chat.lifecycle(
            "end",
            AgentTimelineLifecycleStateV1::TurnCompleted,
        ))],
    )
    .await;
    assert!(finish().await.unwrap().posted);
    assert!(!finish().await.unwrap().posted);
    assert_eq!(page().await[1]["body"], "The release notes are ready.");
}

#[tokio::test]
async fn late_work_start_acceptance() {
    late_work_start(true, false).await;
}
#[tokio::test]
async fn late_work_start_refusal() {
    late_work_start(false, false).await;
}

#[tokio::test]
async fn late_work_start_lost() {
    late_work_start(false, true).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn revising_a_launched_first_prompt_uses_the_route_and_rejects_its_old_answer() {
    use dure_team::host::Command;
    for delete in [false, true] {
        let start = TerminalStart::held().await;
        let (opened, home) = personal_ops::opened(&start.state, None).await.unwrap();
        let conversation: dure_team::id::ResourceId =
            serde_json::from_value(start.sent["conversation"]["conversation"].clone()).unwrap();
        team_personal_tests::command(
            &start.state,
            None,
            &Command::Edit {
                conversation: conversation.clone(),
                seq: 1,
                body: "Write  release notes".into(),
                signed: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(start.delivery().await, DeliveryState::Held);
        let change = if delete {
            Command::Delete {
                conversation: conversation.clone(),
                seq: 1,
                signed: None,
            }
        } else {
            Command::Edit {
                conversation: conversation.clone(),
                seq: 1,
                body: "Write new notes".into(),
                signed: None,
            }
        };
        team_personal_tests::command(&start.state, None, &change)
            .await
            .unwrap();
        let current = opened
            .message_deliveries(conversation, vec![1])
            .await
            .unwrap();
        assert_eq!(current[0].state, DeliveryState::Pending);
        assert_eq!(current[0].retracted(), delete);
        assert!(crate::agent_start::is_note_delivery(
            current[0]
                .update
                .as_ref()
                .unwrap()
                .previous
                .as_ref()
                .unwrap()
        ));
        let run = recorded(&start.state, "terminal-start").await;
        let before = start.deliverer.requests().len();
        *start.deliverer.outcomes.lock().unwrap() = [DeliveryOutcome::Succeed].into();
        start.turns(&[("Write release notes", Some("Old answer"))]);
        start.report("waiting", "none", 1);
        start.pass().await;
        start.pass().await;
        assert_eq!(start.deliverer.requests().len(), before + 1);
        assert_eq!(start.delivery().await, DeliveryState::Taken);
        assert!(
            !answer(
                &start.state,
                &opened,
                &home,
                &run.plan.agent_id,
                &first_turn(&run)
            )
            .await
            .unwrap()
        );
        assert_eq!(start.page().await.len(), 1);
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_refused_first_prompt_edit_does_not_settle_the_launch() {
    let start = TerminalStart::held().await;
    let conversation =
        serde_json::from_value(start.sent["conversation"]["conversation"].clone()).unwrap();
    let result = team_personal_tests::command(
        &start.state,
        None,
        &dure_team::host::Command::Edit {
            conversation,
            seq: 1,
            body: String::new(),
            signed: None,
        },
    )
    .await
    .unwrap();
    assert!(result.get("reply").is_none(), "{result}");
    assert_eq!(start.delivery().await, DeliveryState::Held);
}
