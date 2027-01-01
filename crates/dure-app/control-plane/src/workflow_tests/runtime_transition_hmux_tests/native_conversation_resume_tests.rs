//! `dure runs resume --conversation` by the real CLI, against a served backend
//! and real Hmux: a lead whose session ended goes on as the same Agent, with
//! its worker and the results it had not read (#2385).

use super::native_account_recovery_tests::{
    Adopted, NativeRecovery, current_generation, native_recovery_adopted, record_full_window,
};
use super::native_publication_tests::{
    PublicationServer, publication_state, publish_fixture_descriptor, record_in_session_settings,
    run_cli,
};
use super::*;
use crate::child_result_delivery::{self, ChildParent, ChildResultDeliveries};
use crate::workflow_tests::child_result_delivery_tests::{
    parent_message, register_child_project, spawn_child_linked_to, spawn_registered_child,
};
use hmux_client::{AgentRuntimeActivity, AgentRuntimeAttention, AgentTurnFailure};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum End {
    /// Its provider exited, at its account's usage limit.
    Exited,
    /// Its Host and provider are gone, as after a reboot.
    Rebooted,
}

#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn an_exited_lead_at_its_limit_goes_on_with_its_worker_on_another_account() {
    the_same_lead_goes_on("exited-to-b", End::Exited, Some(1)).await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn an_exited_lead_goes_on_with_its_worker_on_its_own_account() {
    the_same_lead_goes_on("exited-on-a", End::Exited, None).await;
}

#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_lead_gone_after_a_reboot_goes_on_with_its_worker_on_another_account() {
    the_same_lead_goes_on("rebooted-to-b", End::Rebooted, Some(1)).await;
}

/// `account` is the one asked for, of the two the fixture registers.
async fn the_same_lead_goes_on(key: &str, end: End, account: Option<usize>) {
    let NativeRecovery {
        hmux,
        mut state,
        agent_id: lead,
        source,
        accounts,
        ..
    } = native_recovery_adopted(key, Adopted::ByFirstBinding).await;
    let wakes = FakePromptDeliverer::new(vec![DeliveryOutcome::Succeed, DeliveryOutcome::Succeed]);
    state.workflow_prompt_deliverer = Arc::new(wakes.clone());
    publish_fixture_descriptor(&mut state);
    let state = publication_state(state);
    let mut run = existing_session_run_body();
    run["session"] = serde_json::to_value(&source).unwrap();
    invoke_orchestration(&state, "lead-inbox", "run.create", run).await;
    let (child, _repository) = spawn_child_linked_to(
        &state,
        json!({ "parentAgent": { "agentId": lead.as_str() } }),
    )
    .await;
    let worker = current_generation(&state, &child.plan.agent_id).await;
    let finished_turn = |turn: u32| {
        child_result_delivery::interaction_id(
            &child.operation_id,
            &ChildParent::Agent {
                agent_id: lead.clone(),
                session: None,
            },
            &format!("turn_completed:{}:{turn}", worker.terminal_epoch),
        )
    };
    let finishes_a_turn = || {
        state_reporter::report(
            &hmux,
            &worker,
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
        );
    };
    let mut deliveries = ChildResultDeliveries::new(&state);

    // One result reached the lead, which never read it. The next one comes
    // once the lead's session has ended.
    finishes_a_turn();
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 1);
    let before = hmux.session(&source);
    if end == End::Exited {
        state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::RateLimit));
        record_full_window(&state, now_ms().unwrap() + 60 * 60 * 1000);
        kill(&before.provider_process);
    } else {
        kill_with_its_host(&before);
    }
    RealHmux::assert_exited(&before).await;
    let lifecycle = match end {
        End::Exited => hmux_client::SessionLifecycle::Exited,
        End::Rebooted => hmux_client::SessionLifecycle::Ready,
    };
    assert_eq!(hmux.session(&source).lifecycle, lifecycle);
    finishes_a_turn();
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 1);

    let server = PublicationServer::start(Arc::clone(&state));
    let runtime = state.hmux_identity.runtime_executable_path.clone();
    let mut command = vec![
        "runs",
        "resume",
        "--conversation",
        CONVERSATION,
        "--provider",
        "codex",
        "--backend",
        "fixture",
        "--json",
    ];
    let target = account.map(|index| &accounts[index]);
    if let Some(target) = target {
        command.extend(["--account", target.name.as_str()]);
    }
    let (ok, preview) = run_cli(
        &state,
        &hmux.root,
        &command,
        None,
        Some(std::path::Path::new(&runtime)),
    )
    .await;
    assert!(ok, "{preview}");
    let resume = &preview["conversationResume"];
    assert_eq!(resume["state"], "preview", "{preview}");
    assert_eq!(resume["agentId"], lead.as_str());
    assert_eq!(
        current_generation(&state, &lead).await,
        source,
        "a preview changes nothing"
    );
    let apply = resume["continuation"]["apply"].as_array().unwrap();
    let apply: Vec<&str> = apply.iter().map(|word| word.as_str().unwrap()).collect();
    // A restored session moves once it is idle, as its provider reports it.
    let idle = async {
        if end == End::Rebooted {
            let restored = loop {
                let current = current_generation(&state, &lead).await;
                if current != source {
                    break current;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            };
            state_reporter::report_conversation(
                &hmux,
                &restored,
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
                false,
                Some(CONVERSATION),
            );
        }
    };
    let ((ok, applied), ()) = tokio::join!(
        run_cli(
            &state,
            &hmux.root,
            &apply,
            None,
            Some(std::path::Path::new(&runtime)),
        ),
        idle,
    );
    assert!(ok, "{applied}");
    assert_eq!(
        applied["conversationResume"]["state"], "completed",
        "{applied}"
    );
    drop(server);

    let current = current_generation(&state, &lead).await;
    assert_ne!(current.session_id, source.session_id);
    assert_eq!(
        hmux.session(&current).lifecycle,
        hmux_client::SessionLifecycle::Ready
    );
    let selection = inspect(&state, &lead).await["receipt"].clone();
    assert_eq!(selection["providerConversationRef"], CONVERSATION);
    assert_eq!(
        selection["executionProfile"],
        serde_json::to_value(target.unwrap_or(&accounts[0]).execution_profile()).unwrap()
    );

    // The result that waited arrives once, and the unread one is still there.
    let context = serde_json::to_value(
        crate::exact_orchestration_context(&state, &current)
            .await
            .unwrap(),
    )
    .unwrap();
    for _ in 0..2 {
        child_result_delivery::tick(&state, &mut deliveries)
            .await
            .unwrap();
    }
    for turn in [1, 2] {
        assert_eq!(
            parent_message(&state, &context, &finished_turn(turn)).await["common"]["title"],
            "fix-12 finished a turn"
        );
    }
    let queued_for: Vec<_> = state
        .store
        .queued_orchestration_wakes(
            &[agent_orchestration::contract::UNREAD_WAKE_REASON],
            i64::MAX,
            0,
            16,
        )
        .await
        .unwrap()
        .into_iter()
        .map(|queued| queued.session)
        .collect();
    let inbox = super::super::inbox_digest_tests::worker_read(
        &state,
        &context,
        "inbox",
        &json!(0),
        128,
        None,
    )
    .await;
    let opened = inbox["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"]["kind"] == "interaction_opened")
        .count();
    assert_eq!(opened, 2, "{inbox}");
    // Moving the inbox to the resumed session re-queues the old session's
    // unread wake so it no longer blocks the new session (#2429); the new
    // result wakes `current` right away.
    assert_eq!(wakes.requests().len(), 2);
    assert_eq!(wakes.requests()[0].session, source);
    assert_eq!(wakes.requests()[1].session, current);
    assert!(queued_for.is_empty());

    hmux.stop(&current);
    hmux.stop(&worker);
}

/// A lead started with `dure run` that no app ever showed: its backend was
/// never told its conversation, which only its Host knows.
struct UnseenLead {
    hmux: RealHmux,
    state: Arc<ServiceState>,
    lead: AgentIdV1,
    session: WorkflowSessionGenerationV1,
    _repository: TempDir,
}

impl UnseenLead {
    async fn start() -> Self {
        let (root, mut state, _, _) = fixture(Vec::new()).await;
        write_fixture_executable(
            root.path().join("codex-fixture"),
            "#!/bin/sh\nexec sleep 300\n",
        );
        make_fixture_mutation_authority(&mut state);
        let hmux = RealHmux::install(root, &mut state);
        state.workflow_prompt_deliverer =
            Arc::new(FakePromptDeliverer::new(vec![DeliveryOutcome::Succeed]));
        publish_fixture_descriptor(&mut state);
        let state = publication_state(state);
        let repository = register_child_project(&state).await;
        let started = spawn_registered_child(
            &state,
            json!({ "idempotencyKey": "unseen-lead", "agentName": "lead" }),
        )
        .await;
        let lead = started.plan.agent_id;
        let session = current_generation(&state, &lead).await;
        Self {
            hmux,
            state,
            lead,
            session,
            _repository: repository,
        }
    }

    /// Its provider tells the Host which conversation it runs.
    fn names_its_conversation(&self) {
        state_reporter::report_conversation(
            &self.hmux,
            &self.session,
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
            true,
            Some(CONVERSATION),
        );
    }

    /// Its Host and provider die at once, as in a reboot.
    async fn is_lost(&self) {
        let before = self.hmux.session(&self.session);
        kill_with_its_host(&before);
        RealHmux::assert_exited(&before).await;
    }

    /// It goes on as itself: the same Agent, in a new Session, on the
    /// conversation, which the backend knows now.
    async fn went_on(&self, resumed: &Value) {
        let resumed = &resumed["conversationResume"];
        assert_eq!(resumed["state"], "completed", "{resumed}");
        assert_eq!(resumed["agentId"], self.lead.as_str());
        assert_eq!(self.recorded().await.as_deref(), Some(CONVERSATION));
        let current = current_generation(&self.state, &self.lead).await;
        assert_ne!(current.session_id, self.session.session_id);
        self.hmux.stop(&current);
    }

    async fn recorded(&self) -> Option<String> {
        self.state
            .store
            .agent_checkpoint_binding_authority(&self.lead)
            .await
            .unwrap()
            .unwrap()
            .binding
            .provider_conversation_id
    }

    async fn exits(&self) {
        let before = self.hmux.session(&self.session);
        kill(&before.provider_process);
        RealHmux::assert_exited(&before).await;
    }

    /// What an agent or a script runs: it reads no preview.
    async fn resume(&self, options: &[&str]) -> (bool, Value) {
        let mut command = vec![
            "runs",
            "resume",
            "--conversation",
            CONVERSATION,
            "--provider",
            "codex",
            "--project",
            "child-result-project",
            "--confirm-restart",
            "--backend",
            "fixture",
            "--json",
        ];
        command.extend(options);
        run_cli(
            &self.state,
            &self.hmux.root,
            &command,
            None,
            Some(std::path::Path::new(
                &self.state.hmux_identity.runtime_executable_path,
            )),
        )
        .await
    }
}

#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_lead_no_app_showed_is_known_once_it_heard_one_worker() {
    let unseen = UnseenLead::start().await;
    let UnseenLead {
        hmux, state, lead, ..
    } = &unseen;
    let mut run = existing_session_run_body();
    run["session"] = serde_json::to_value(&unseen.session).unwrap();
    invoke_orchestration(state, "lead-inbox", "run.create", run).await;
    unseen.names_its_conversation();
    assert_eq!(unseen.recorded().await, None);
    let child = spawn_registered_child(
        state,
        json!({ "parentAgent": { "agentId": lead.as_str() } }),
    )
    .await;
    let worker = current_generation(state, &child.plan.agent_id).await;
    state_reporter::report(
        hmux,
        &worker,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
    );
    child_result_delivery::tick(state, &mut ChildResultDeliveries::new(state))
        .await
        .unwrap();
    assert_eq!(unseen.recorded().await.as_deref(), Some(CONVERSATION));

    unseen.exits().await;
    let server = PublicationServer::start(Arc::clone(state));
    let (ok, resumed) = unseen.resume(&[]).await;
    drop(server);
    assert!(ok, "{resumed}");
    let resumed = &resumed["conversationResume"];
    assert_eq!(resumed["state"], "completed", "{resumed}");
    assert_eq!(resumed["agentId"], lead.as_str());
    let current = current_generation(state, lead).await;
    assert_ne!(current.session_id, unseen.session.session_id);
    hmux.stop(&current);
    hmux.stop(&worker);
}

/// `dure stop` (#2424): a plain stop ends only the lead's session and leaves
/// the Agent ended with its manager, worker, goal and unread Messages (`--keep`
/// is accepted and does the same). Its worker goes on, the result it reports
/// arrives once `dure runs resume --confirm-restart` starts the same lead
/// again, and `dure remove` still removes an Agent.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_stopped_lead_keeps_its_worker_and_hears_it_once_it_is_started_again() {
    use dure_app::AgentGoalStore;
    let unseen = UnseenLead::start().await;
    let UnseenLead {
        hmux, state, lead, ..
    } = &unseen;
    let mut run = existing_session_run_body();
    run["session"] = serde_json::to_value(&unseen.session).unwrap();
    invoke_orchestration(state, "lead-inbox", "run.create", run).await;
    unseen.names_its_conversation();
    let director = spawn_registered_child(
        state,
        json!({ "idempotencyKey": "director-run", "agentName": "director" }),
    )
    .await;
    let director_session = current_generation(state, &director.plan.agent_id).await;
    crate::workflow_tests::agent_manager_fixture::choose(
        state,
        &[lead.as_str()],
        json!({ "agentId": director.plan.agent_id.as_str() }),
    )
    .await
    .unwrap();
    state
        .store
        .put_agent_goal(
            &dure_app::AgentGoalPutRequestV1 {
                schema_version: 1,
                agent_id: lead.clone(),
                expected_revision: 0,
                idempotency_key: "lead-stop-goal".into(),
                objective: "Finish #2424".into(),
                status: dure_app::AgentGoalStatusV1::Active,
                detail: None,
            },
            dure_app::AgentGoalWriter::Person,
            20,
        )
        .await
        .unwrap();
    let child = spawn_registered_child(
        state,
        json!({ "parentAgent": { "agentId": lead.as_str() } }),
    )
    .await;
    let worker = current_generation(state, &child.plan.agent_id).await;
    let server = PublicationServer::start(Arc::clone(state));
    let dure = async |args: &[&str]| {
        run_cli(
            state,
            &hmux.root,
            &[args, &["--backend", "fixture", "--json"]].concat(),
            None,
            Some(std::path::Path::new(
                &state.hmux_identity.runtime_executable_path,
            )),
        )
        .await
    };

    let (ok, stopped) = dure(&["stop", lead.as_str()]).await;
    assert!(ok, "{stopped}");
    assert_eq!(stopped["kept"], true, "{stopped}");
    assert!(stopped.get("notice").is_none(), "{stopped}");
    assert_eq!(
        hmux.session(&unseen.session).lifecycle,
        hmux_client::SessionLifecycle::Exited
    );
    assert!(matches!(
        crate::agent_runtime_projection::read_from(&state.store, lead)
            .await
            .unwrap(),
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Closed {
            owner: dure_app::AgentRuntimeCloseOwnerV1::RuntimeStop,
            ..
        }
    ));
    assert_eq!(
        crate::agent_manager::manager_of(&state.store, lead)
            .await
            .unwrap()
            .as_ref(),
        Some(&director.plan.agent_id)
    );
    let kept_stake = crate::agent_runtime_stake::read(state, lead).await.unwrap();
    assert_eq!(kept_stake.manages, 1);
    assert_eq!(kept_stake.goal, Some(dure_app::AgentGoalStatusV1::Active));

    // `--keep` is still accepted and returns the same answer.
    let (ok, stopped_again) = dure(&["stop", lead.as_str(), "--keep"]).await;
    assert!(ok, "{stopped_again}");
    assert_eq!(stopped_again["kept"], true, "{stopped_again}");
    assert_eq!(
        hmux.session(&worker).lifecycle,
        hmux_client::SessionLifecycle::Ready
    );
    state_reporter::report(
        hmux,
        &worker,
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
        true,
    );
    let mut deliveries = ChildResultDeliveries::new(state);
    let unread = async || state.store.unread_agent_messages(lead).await.unwrap();
    child_result_delivery::tick(state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(unread().await, 0);

    let (ok, resumed) = dure(&["runs", "resume", lead.as_str(), "--confirm-restart"]).await;
    assert!(ok, "{resumed}");
    let current = current_generation(state, lead).await;
    assert_ne!(current.session_id, unseen.session.session_id);
    assert_eq!(unseen.recorded().await.as_deref(), Some(CONVERSATION));
    child_result_delivery::tick(state, &mut deliveries)
        .await
        .unwrap();
    assert_eq!(unread().await, 1);

    // Stopping the lead again keeps its manager, worker, goal and unread result.
    let (ok, stopped_with_unread) = dure(&["stop", lead.as_str()]).await;
    assert!(ok, "{stopped_with_unread}");
    assert_eq!(stopped_with_unread["kept"], true, "{stopped_with_unread}");
    assert!(stopped_with_unread.get("notice").is_none(), "{stopped_with_unread}");
    assert_eq!(
        hmux.session(&current).lifecycle,
        hmux_client::SessionLifecycle::Exited
    );
    assert_eq!(
        crate::agent_manager::manager_of(&state.store, lead)
            .await
            .unwrap()
            .as_ref(),
        Some(&director.plan.agent_id)
    );
    let after_second_stop = crate::agent_runtime_stake::read(state, lead).await.unwrap();
    assert_eq!(after_second_stop.manages, 1);
    assert_eq!(
        after_second_stop.goal,
        Some(dure_app::AgentGoalStatusV1::Active)
    );
    assert_eq!(after_second_stop.unread_messages, 1);

    // `dure remove` is unchanged and removes the worker.
    let (ok, removed) = dure(&["remove", child.plan.agent_id.as_str(), "--yes"]).await;
    drop(server);
    assert!(ok, "{removed}");
    assert_eq!(
        hmux.session(&worker).lifecycle,
        hmux_client::SessionLifecycle::Exited
    );
    assert!(matches!(
        crate::agent_runtime_projection::read_from(&state.store, &child.plan.agent_id)
            .await
            .unwrap(),
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Closed {
            owner: dure_app::AgentRuntimeCloseOwnerV1::AgentRemoval,
            ..
        }
    ));
    hmux.stop(&director_session);
}

/// Nothing looked at its Host after it named the conversation. The Host says
/// so while it runs, and its record once it exited.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_lead_whose_conversation_was_never_recorded_is_known_by_its_session() {
    let unseen = UnseenLead::start().await;
    unseen.names_its_conversation();
    let launched = unseen.hmux.requests().len();
    let server = PublicationServer::start(Arc::clone(&unseen.state));
    let (ok, refused) = unseen.resume(&[]).await;
    assert!(!ok, "{refused}");
    assert_eq!(refused["error"]["code"], "rehost_source_running");
    assert_eq!(
        refused["conversationResume"]["agentId"],
        unseen.lead.as_str()
    );
    assert_eq!(unseen.hmux.requests().len(), launched);
    assert_eq!(unseen.recorded().await, None);

    unseen.exits().await;
    let (ok, resumed) = unseen.resume(&[]).await;
    drop(server);
    assert!(ok, "{resumed}");
    unseen.went_on(&resumed).await;
}

/// After a reboot nothing knows which conversation it ran.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_lead_lost_in_a_reboot_before_its_conversation_was_recorded_is_named_not_replaced() {
    let unseen = UnseenLead::start().await;
    unseen.names_its_conversation();
    unseen.is_lost().await;
    assert_eq!(unseen.recorded().await, None);
    let launched = unseen.hmux.requests().len();
    let server = PublicationServer::start(Arc::clone(&unseen.state));
    let (ok, refused) = unseen.resume(&[]).await;
    assert!(!ok, "{refused}");
    assert_eq!(refused["error"]["code"], "conversation_agent_unrecorded");
    let candidates = refused["conversationResume"]["candidates"]
        .as_array()
        .unwrap();
    assert_eq!(candidates.len(), 1, "{refused}");
    assert_eq!(candidates[0]["agentId"], unseen.lead.as_str());
    assert_eq!(unseen.hmux.requests().len(), launched);

    // The command it prints names the Agent, and that Agent goes on.
    let (ok, resumed) = unseen.resume(&["--agent", unseen.lead.as_str()]).await;
    drop(server);
    assert!(ok, "{resumed}");
    unseen.went_on(&resumed).await;
}

/// Hmux replays the command it recorded at the launch, which named no model
/// (#4180). The CLI asks the control plane for the one to replay instead, so
/// this needs its program too.
#[tokio::test]
#[ignore = "requires isolated real Hmux and DURE_QA_CONTROL_PLANE_BIN; use scripts/qa/hmux-control-plane-smoke.mjs --all"]
async fn a_lead_lost_in_a_reboot_goes_on_with_the_model_it_last_used() {
    std::env::var_os("DURE_QA_CONTROL_PLANE_BIN").expect("a built control plane");
    let unseen = UnseenLead::start().await;
    unseen.names_its_conversation();
    let root = &unseen.hmux.root;
    let (model, effort) = record_in_session_settings(root, "codex");
    let launched = root.join("resumed-arguments");
    write_fixture_executable(
        root.join("codex-fixture"),
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nexec sleep 300\n",
            launched.display()
        ),
    );
    unseen.is_lost().await;
    let server = PublicationServer::start(Arc::clone(&unseen.state));
    let (ok, resumed) = unseen.resume(&["--agent", unseen.lead.as_str()]).await;
    drop(server);
    assert!(ok, "{resumed}");
    unseen.went_on(&resumed).await;
    let arguments = fs::read_to_string(launched).unwrap();
    let arguments: Vec<&str> = arguments.lines().collect();
    for expected in [["--model", model], effort, ["resume", CONVERSATION]] {
        assert!(
            arguments.windows(2).any(|pair| pair == expected),
            "{expected:?} is not in {arguments:?}"
        );
    }
}

#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn someone_who_means_another_agent_gets_one_beside_a_lost_lead() {
    let unseen = UnseenLead::start().await;
    unseen.names_its_conversation();
    unseen.is_lost().await;
    let launched = unseen.hmux.requests().len();
    let server = PublicationServer::start(Arc::clone(&unseen.state));
    let (ok, started) = unseen.resume(&["--new-agent"]).await;
    drop(server);
    assert!(ok, "{started}");
    let started = &started["conversationResume"];
    assert_eq!(started["state"], "completed", "{started}");
    assert_ne!(started["agentId"], unseen.lead.as_str());
    assert_eq!(unseen.hmux.requests().len(), launched + 1);
    let another = AgentIdV1::new(started["agentId"].as_str().unwrap()).unwrap();
    unseen
        .hmux
        .stop(&current_generation(&unseen.state, &another).await);
}

/// Ends one process this fixture's own Host recorded.
pub(super) fn kill(process: &hmux_client::ProcessDescriptor) {
    assert!(!is_gone(process));
    assert!(sends_kill(process));
}

/// Ends a Host and its provider, which can end by itself once its Host is gone.
fn kill_with_its_host(session: &hmux_client::SessionDescriptor) {
    kill(&session.host_process);
    let provider = &session.provider_process;
    assert!(is_gone(provider) || sends_kill(provider) || is_gone(provider));
}

fn is_gone(process: &hmux_client::ProcessDescriptor) -> bool {
    hmux_client::probe_local_process_generation(process).unwrap()
        == hmux_client::LocalProcessGenerationStatus::Absent
}

fn sends_kill(process: &hmux_client::ProcessDescriptor) -> bool {
    let pid = libc::pid_t::try_from(process.process_id).unwrap();
    assert!(pid > 1);
    // SAFETY: `kill` takes no pointers, and the caller just saw the exact
    // generation the fixture started.
    unsafe { libc::kill(pid, libc::SIGKILL) == 0 }
}
