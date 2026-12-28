//! A CLI account switch can span several terminal restarts (#4681).
use super::*;
use crate::agent_runtime_transition_apply::{Look, left_work, try_at_rest_locked};
use dure_app::{AgentRuntimeAtRestStore, WorkflowPromptDeliveryIntentV1 as Intent};

/// As on the Host, typing uses up the one first prompt of this session.
struct Host {
    used: StdMutex<std::collections::HashSet<String>>,
    prompts: FakePromptDeliverer,
    hold_first: bool,
}

impl WorkflowPromptDeliverer for Host {
    fn deliver(&self, request: WorkflowPromptDeliveryRequestV1) -> WorkflowPromptDeliveryFutureV1 {
        if request.intent == Intent::FreshAgent {
            let used = !self
                .used
                .lock()
                .unwrap()
                .insert(request.session.session_id.clone());
            if used || self.hold_first {
                let code = if used {
                    "hmux_agent_prompt_refused"
                } else {
                    workflow_launch::WORKFLOW_PROMPT_HELD_FOR_START
                };
                return Box::pin(async move {
                    Err(WorkflowPromptDeliveryFailureV1::new(code, !used).unwrap())
                });
            }
        }
        self.prompts.deliver(request)
    }
}

struct Switch {
    roots: (TempDir, TempDir),
    state: ServiceState,
    host: Arc<Host>,
    agent: AgentIdV1,
    change: String,
    session: Option<OperationIdV1>,
    revision: i64,
}

impl Switch {
    async fn waiting(hold_first: bool) -> Self {
        let (root, destination, mut state, _) = setup(vec![LaunchOutcome::Succeed; 4]).await;
        make_fixture_mutation_authority(&mut state);
        let host = Arc::new(Host {
            used: StdMutex::default(),
            prompts: FakePromptDeliverer::new(vec![DeliveryOutcome::Succeed; 4]),
            hold_first,
        });
        state.workflow_prompt_deliverer = host.clone();
        write_runtime_inspection(&mut state, json!({"activity":"working"}), false);
        let body = switch_to(AgentInteractionProfileV1::NativeCli);
        let mut raw = json!(body);
        raw["atRest"] = json!({});
        let answer = agent_runtime_transition_apply::ask_at_rest(&state, "switch", &raw)
            .await
            .unwrap();
        let change = answer["atRest"]["changeId"].as_str().unwrap().to_owned();
        Self {
            roots: (root, destination),
            state,
            host,
            agent: body.agent_id,
            change,
            session: None,
            revision: 1,
        }
    }

    fn show(&mut self, provider: Option<u32>, background: bool, scheduled: bool) {
        let activity = if background { "working" } else { "waiting" };
        let mut runtime = json!({"activity":activity, "background_work":background, "target":{
            "provider_process":provider.map(|process_id| json!({"process_id":process_id})),
            "output_seq":"9", "controllerInputPending":false,
            "capabilities":[hmux_session_protocol::MANAGED_PROVIDER_SCHEDULED_WORK_STOP_CAPABILITY],
            "agentRuntimeState":{"terminal_epoch":"worker-terminal","revision":"3",
                "observed_through_output_seq":"9","lifecycle":"running","activity":activity,
                "attention":"none","source":"provider_event","turn_completed_count":"1",
                "background_work":background, "scheduled_only":scheduled}
        }});
        if self.host.hold_first {
            runtime["target"]["agentRuntimeState"]["fresh_prompt"] = json!({"state":"held"});
        }
        write_restart_inspection_of(
            &mut self.state,
            "codex",
            runtime,
            false,
            self.session.as_ref(),
            CONVERSATION,
            provider,
        );
    }

    // The fixture Host shows the provider but cannot retire it. End it here
    // and give the journal the same proof of stop as the real Host does.
    async fn finish(&mut self, old: &mut LeavingProvider) {
        let admitted = active_switch(&self.state).await.expect("admitted stop");
        old.end_provider();
        let operation = admitted.intent.operation_id;
        let stopped = self
            .state
            .store
            .advance_agent_runtime_transition(&dure_app::AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: operation.clone(),
                expected_journal_revision: admitted.journal_revision,
                advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
                advanced_at_ms: admitted.updated_at_ms,
            })
            .await
            .unwrap();
        left_work::stop_agreed(&self.state, &operation).await;
        self.session = Some(operation);
        self.revision += 1;
        self.show(None, false, false);
        let outcome = agent_runtime_transition_apply::drive_locked(&self.state, stopped, None)
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            agent_runtime_transition_apply::TransitionDriveOutcome::Committed(_)
        ));
    }

    async fn restart(&mut self, attempt: &str) -> LeavingProvider {
        let mut old = LeavingProvider::start(tempfile::tempdir().unwrap().path()).await;
        self.show(Some(old.provider.id()), true, false);
        let mut inspect = update_request(&self.state, "list", false);
        inspect.operation = "agent_runtime.at_rest.inspect".into();
        inspect.body = json!({"schemaVersion":1,"agentId":self.agent});
        let named = dispatch(&self.state, &inspect).await.unwrap();
        let first = named["backgroundProcesses"]
            .as_array()
            .unwrap()
            .iter()
            .find(|one| one["processId"] == old.survives)
            .unwrap();
        let mut drop_work = stop_background_update_request(&self.state, attempt);
        drop_work.body["expectedSourceRevision"] = json!(self.revision);
        drop_work.body["stopProcesses"] =
            json!([{"processId":old.survives,"startTime":first["startTime"]}]);
        let _ = dispatch(&self.state, &drop_work).await;
        self.finish(&mut old).await;
        assert!(hebbian_process_sampler::process_has_ended(
            old.survives.try_into().unwrap()
        ));
        old.running.retain(|pid| *pid != old.survives);
        assert!(
            self.host.prompts.requests().is_empty(),
            "the middle session hears nothing"
        );
        old
    }

    async fn restart_agent(&mut self) {
        let root = tempfile::tempdir().unwrap();
        let mut next = LeavingProvider::start(root.path()).await;
        self.show(Some(next.provider.id()), false, false);
        let mut request = update_request(&self.state, "again", false);
        request.body["expectedSourceRevision"] = json!(self.revision);
        let _ = dispatch(&self.state, &request).await;
        self.finish(&mut next).await;
    }

    fn reboot(&mut self) {
        self.state.at_rest = Default::default();
        self.state.left_work = Default::default();
        self.state.typed_messages = Default::default();
        self.state.first_prompts = Default::default();
    }

    async fn tick(&self) {
        crate::agent_runtime_at_rest::round(&self.state, true).await;
    }

    async fn refuse(&self) {
        self.state
            .store
            .end_agent_runtime_at_rest_change(&self.agent, &self.change, "login_missing")
            .await
            .unwrap();
        self.tick().await;
    }

    async fn apply(&mut self, middle: &mut LeavingProvider, schedules: bool) {
        self.show(Some(middle.provider.id()), schedules, schedules);
        try_at_rest_locked(&self.state, &self.agent, Look::AtRest).await;
        self.finish(middle).await;
        self.tick().await;
    }

    fn only(&self) -> WorkflowPromptDeliveryRequestV1 {
        let requests = self.host.prompts.requests();
        assert_eq!(requests.len(), 1, "{requests:?}");
        requests.into_iter().next().unwrap()
    }
}

#[tokio::test]
async fn a_used_terminal_without_an_inbox_hears_one_combined_message() {
    let mut switch = Switch::waiting(false).await;
    let old = switch.restart("drop").await;
    let session =
        dure_app::agent_runtime_native_launch_identity_v1(switch.session.as_ref().unwrap());
    switch.host.used.lock().unwrap().insert(session.session_id);
    switch.refuse().await;
    let message = switch.only();
    assert!(matches!(message.intent, Intent::AgentMessage { .. }));
    assert!(
        message
            .delivery_idempotency_key
            .starts_with("typed:account-switch-ended-")
    );
    assert!(message.handoff.contains("login_missing"));
    assert!(
        message
            .handoff
            .contains(&format!("sleep ({})", old.survives)),
        "{}",
        message.handoff
    );
}

#[tokio::test]
async fn an_ended_switch_is_not_repeated_after_agent_and_backend_restart() {
    let mut switch = Switch::waiting(false).await;
    let old = switch.restart("drop").await;
    switch.refuse().await;
    switch.only();
    switch.reboot();
    switch.restart_agent().await;
    switch.reboot();
    switch.tick().await;
    assert!(
        switch
            .only()
            .handoff
            .contains(&format!("sleep ({})", old.second))
    );
}

#[tokio::test]
async fn taking_back_a_switch_never_leaves_its_message_in_a_held_first_prompt() {
    let mut switch = Switch::waiting(true).await;
    let old = switch.restart("drop").await;
    let mut body = switch_to(AgentInteractionProfileV1::NativeCli);
    body.expected_source_revision = Some(2);
    body.target_execution_profile = None;
    let mut raw = json!(body);
    raw["atRest"] = json!({"replaces":switch.change});
    agent_runtime_transition_apply::ask_at_rest(&switch.state, "cancel", &raw)
        .await
        .unwrap();
    switch.reboot();
    switch.tick().await;
    let message = switch.only();
    assert!(switch.host.used.lock().unwrap().is_empty());
    assert!(matches!(message.intent, Intent::AgentMessage { .. }));
    assert!(
        message.handoff.contains("switch")
            && message.handoff.contains(&format!("sleep ({})", old.second))
    );
}

#[tokio::test]
async fn the_one_switch_prompt_includes_what_the_middle_session_started() {
    let mut switch = Switch::waiting(false).await;
    let old = switch.restart("drop").await;
    switch.reboot();
    let mut middle = LeavingProvider::start(switch.roots.0.path()).await;
    switch.apply(&mut middle, true).await;
    let prompt = switch.only();
    assert_eq!(prompt.intent, Intent::FreshAgent);
    assert!(prompt.handoff.contains("cron job"), "{}", prompt.handoff);
    for pid in [old.survives, old.second, middle.survives, middle.second] {
        assert!(
            prompt.handoff.contains(&format!("sleep ({pid})")),
            "{}",
            prompt.handoff
        );
    }
}

#[tokio::test]
async fn the_final_session_never_hears_a_stale_list() {
    let mut switch = Switch::waiting(false).await;
    let mut old = switch.restart("drop").await;
    old.end_second().await;
    switch.reboot();
    let mut middle = LeavingProvider::start(switch.roots.0.path()).await;
    switch.apply(&mut middle, false).await;
    let text = switch.only().handoff;
    assert!(text.contains("Dure stopped these background processes"));
    assert!(
        text.contains(&format!("sleep ({})", old.survives)),
        "{text}"
    );
    assert!(!text.contains(&format!("sleep ({})", old.second)), "{text}");
    assert!(
        text.contains(&format!("sleep ({})", middle.second)),
        "{text}"
    );
}

#[tokio::test]
async fn two_restarts_add_their_outcomes_before_a_switch_expires() {
    let mut switch = Switch::waiting(false).await;
    let first = switch.restart("drop").await;
    switch.reboot();
    let second = switch.restart("drop-again").await;
    switch.reboot();
    switch
        .state
        .store
        .end_agent_runtime_at_rest_change(
            &switch.agent,
            &switch.change,
            dure_app::AGENT_RUNTIME_AT_REST_DEADLINE_PASSED,
        )
        .await
        .unwrap();
    switch.tick().await;
    let text = switch.only().handoff;
    assert!(text.contains("timed out"), "{text}");
    for pid in [first.survives, second.survives, first.second, second.second] {
        assert_eq!(text.matches(&format!("sleep ({pid})")).count(), 1, "{text}");
    }
}

#[tokio::test]
async fn a_switch_prompt_let_go_after_backend_restart_reaches_the_used_terminal() {
    let mut switch = Switch::waiting(true).await;
    let mut old = switch.restart("drop").await;
    let mut middle = LeavingProvider::start(switch.roots.0.path()).await;
    switch.apply(&mut middle, true).await;
    assert_eq!(switch.host.used.lock().unwrap().len(), 1);
    switch.reboot();
    switch.tick().await;
    assert!(switch.host.prompts.requests().is_empty());
    old.end_second().await;
    write_restart_inspection(
        &mut switch.state,
        "codex",
        json!({"target":{
            "agentRuntimeState":{"terminal_epoch":"worker-terminal","revision":"4",
               "observed_through_output_seq":"0","lifecycle":"running","activity":"waiting",
               "attention":"none","source":"provider_event","turn_completed_count":"1",
               "fresh_prompt":{"state":"let_go","reason":"person_prompt"}}
        }}),
        false,
        switch.session.as_ref(),
    );
    switch.tick().await;
    switch.reboot();
    switch.tick().await;
    let message = switch.only();
    assert!(matches!(message.intent, Intent::AgentMessage { .. }));
    assert!(message.handoff.contains("cron job"), "{}", message.handoff);
    for pid in [old.survives, middle.second] {
        assert!(
            message.handoff.contains(&format!("sleep ({pid})")),
            "{}",
            message.handoff
        );
    }
    assert!(!message.handoff.contains(&format!("sleep ({})", old.second)));
}

#[tokio::test]
async fn restarting_again_before_a_held_switch_notice_settles_keeps_the_switch_result() {
    let mut switch = Switch::waiting(true).await;
    let old = switch.restart("drop").await;
    let mut middle = LeavingProvider::start(switch.roots.0.path()).await;
    switch.apply(&mut middle, true).await;
    switch.reboot();
    switch.restart_agent().await;
    switch.reboot();
    switch.tick().await;
    let message = switch.only();
    assert!(matches!(message.intent, Intent::AgentMessage { .. }));
    assert!(message.handoff.contains("cron job"), "{}", message.handoff);
    assert!(
        message
            .handoff
            .contains(&format!("sleep ({})", old.survives))
    );
}

#[tokio::test]
async fn adding_a_model_to_a_waiting_switch_carries_the_restart_silently() {
    let mut switch = Switch::waiting(false).await;
    let old = switch.restart("drop").await;
    switch.show(None, true, false);
    let mut body = switch_to(AgentInteractionProfileV1::NativeCli);
    body.expected_source_revision = Some(switch.revision);
    body.target_launch_selection = Some(dure_app::AgentRuntimeLaunchSelectionV1 {
        model: Some(dure_app::AgentSpawnModelSelectionV1::parse("gpt-6-astra").unwrap()),
        effort: None,
        permission_mode: None,
    });
    let mut raw = json!(body);
    raw["atRest"] = json!({"replaces":switch.change});
    let answer = agent_runtime_transition_apply::ask_at_rest(&switch.state, "model", &raw)
        .await
        .unwrap();
    assert!(
        answer["atRest"]["choice"]["account"].is_object(),
        "{answer}"
    );
    switch.reboot();
    switch.tick().await;
    assert!(
        switch.host.prompts.requests().is_empty(),
        "the switch still waits"
    );
    let mut middle = LeavingProvider::start(switch.roots.0.path()).await;
    switch.apply(&mut middle, false).await;
    assert!(
        switch
            .only()
            .handoff
            .contains(&format!("sleep ({})", old.survives))
    );
}

#[tokio::test]
async fn an_immediate_switch_after_a_refusal_still_reports_its_schedule_and_survivors() {
    let mut switch = Switch::waiting(false).await;
    let old = switch.restart("drop").await;
    switch.refuse().await;
    assert!(switch.only().handoff.contains("login_missing"));
    let mut next = LeavingProvider::start(switch.roots.0.path()).await;
    switch.show(Some(next.provider.id()), true, true);
    let mut body = switch_to(AgentInteractionProfileV1::NativeCli);
    body.expected_source_revision = Some(switch.revision);
    let _ = agent_runtime_transition_apply::apply(&switch.state, "now", body).await;
    switch.finish(&mut next).await;
    let messages = switch.host.prompts.requests();
    assert_eq!(messages.len(), 2);
    let text = &messages[1].handoff;
    assert!(text.contains("cron job"));
    assert!(text.contains(&format!("sleep ({})", next.survives)));
    assert!(!text.contains(&format!("sleep ({})", old.survives)));
}

#[tokio::test]
async fn an_uncertain_switch_prompt_is_not_repeated_when_the_host_says_nothing() {
    for scheduled in [false, true] {
        let mut switch = Switch::waiting(false).await;
        let _old = switch.restart("drop").await;
        switch
            .host
            .prompts
            .outcomes
            .lock()
            .unwrap()
            .push_front(DeliveryOutcome::Fail("hmux_agent_prompt_uncertain", true));
        let mut middle = LeavingProvider::start(switch.roots.0.path()).await;
        switch.apply(&mut middle, scheduled).await;
        switch.reboot();
        switch.tick().await;
        assert_eq!(switch.only().intent, Intent::FreshAgent);
        assert!(
            switch
                .state
                .store
                .settled_restart_changes()
                .await
                .unwrap()
                .is_empty()
        );
        if scheduled {
            let state = &switch.state;
            let journal = state
                .store
                .agent_runtime_transition(switch.session.as_ref().unwrap())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(schedule_notice(state, &journal).await["state"], "uncertain");
        }
    }
}

async fn age_restart(switch: &Switch) {
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(switch.state.store.database_path()),
    )
    .await
    .unwrap();
    let operation = switch.session.as_ref().unwrap();
    sqlx::query(
        "UPDATE agent_runtime_transitions SET created_at_ms = 1, updated_at_ms = 2, \
        record_json = json_set(record_json, '$.createdAtMs', 1, '$.updatedAtMs', 2, \
        '$.intent.requestedAtMs', 1, '$.deferredTarget.requestedAtMs', 2) WHERE operation_id = ?1",
    )
    .bind(operation.as_str())
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        switch
            .state
            .store
            .agent_runtime_transition(operation)
            .await
            .unwrap()
            .is_some()
    );
    pool.close().await;
}

#[tokio::test]
async fn a_day_old_restart_does_not_hide_the_end_of_the_switch() {
    let mut switch = Switch::waiting(false).await;
    let _old = switch.restart("drop").await;
    age_restart(&switch).await;
    switch.refuse().await;
    let text = switch.only().handoff;
    assert!(text.contains("login_missing"));
    assert!(!text.contains("background processes"));
    switch.reboot();
    switch.tick().await;
    switch.only();
}

#[tokio::test]
async fn a_day_old_undelivered_restart_does_not_wake_a_resumed_agent() {
    let mut switch = Switch::waiting(false).await;
    let _old = switch.restart("drop").await;
    switch
        .state
        .store
        .remove_agent_runtime_at_rest_change(&switch.agent, &switch.change)
        .await
        .unwrap();
    age_restart(&switch).await;
    switch.reboot();
    switch.tick().await;
    assert!(switch.host.prompts.requests().is_empty());
    assert!(
        switch
            .state
            .store
            .settled_restart_changes()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn an_ordinary_switch_does_not_start_a_restart_report_or_stop_processes() {
    let mut switch = Switch::waiting(false).await;
    let mut source = LeavingProvider::start(switch.roots.0.path()).await;
    switch.apply(&mut source, false).await;
    assert!(switch.host.prompts.requests().is_empty());
    assert!(
        switch
            .state
            .store
            .restart_outcomes(&switch.change)
            .await
            .unwrap()
            .is_none()
    );
    for pid in [source.survives, source.second] {
        assert!(!hebbian_process_sampler::process_has_ended(
            pid.try_into().unwrap()
        ));
    }
}
