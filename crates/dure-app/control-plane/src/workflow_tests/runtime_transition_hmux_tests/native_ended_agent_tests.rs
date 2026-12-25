//! Only an explicit start brings an ended Agent back (#3249). Each thing that
//! could start one by itself runs here on real Hmux, after `dure stop --keep`
//! by the real CLI: account recovery, a message, a deadline, a schedule and a
//! restart left unfinished before the stop.

use super::native_account_recovery_tests::{
    Adopted, NativeRecovery, current_generation, native_recovery_adopted, record_full_window,
};
use super::native_publication_tests::{
    PublicationServer, publication_state, publish_fixture_descriptor, run_cli,
};
use super::*;
use crate::managed_rehost_recovery::{CompletedRehosts, RuntimeResumer, sweep};
use crate::workflow_tests::schedule_runtime_tests::prepare_schedule;
use dure_app::AgentSpawnJournalStore;
use hmux_client::recovery_journal::pending_managed_rehost_operations;
use hmux_client::{
    AgentTurnFailure, MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER, ManagedRehostRecipe,
    ManagedRehostReplacement, ManagedRehostRequest, ManagedSessionRehoster, PermissionMode,
    TerminalEnvironment,
};
use std::time::Duration;

/// Every session this machine's Hmux knows, ended ones too.
fn sessions(hmux: &RealHmux) -> usize {
    hmux_client::LocalSessionCatalog::new(&hmux.discovery)
        .list()
        .unwrap()
        .len()
}

/// The Agent has no runtime, and nothing was started for it.
async fn assert_still_ended(
    state: &ServiceState,
    hmux: &RealHmux,
    agent_id: &AgentIdV1,
    source: &WorkflowSessionGenerationV1,
    after: &str,
) {
    let close = state
        .store
        .effective_agent_runtime_close(agent_id)
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("{after} started the Agent"));
    assert_eq!(close.state, AgentRuntimeCloseStateV1::Stopped, "{after}");
    assert_eq!(
        current_generation(state, agent_id).await,
        *source,
        "{after}"
    );
    assert_eq!(
        hmux.session(source).lifecycle,
        hmux_client::SessionLifecycle::Exited,
        "{after}"
    );
    assert_eq!(sessions(hmux), 1, "{after} started a session");
}

/// A client's restart of `source` dies at `point`.
fn leave_a_restart_unfinished(
    state: &ServiceState,
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    point: &str,
) {
    let dying = hmux.root.join("dying-runtime");
    write_fixture_executable(
        &dying,
        format!(
            "#!/bin/sh\nHMUX_TEST_MANAGED_REHOST_FAULT={point} exec '{}' \"$@\"\n",
            state.hmux_identity.runtime_executable_path.display()
        ),
    );
    let request = ManagedRehostRequest::new(
        format!("restart-of-{}", source.session_id),
        &source.session_id,
        &source.workspace_id,
        &source.runner_principal,
        &source.runner_instance,
        source.channel_epoch.parse().unwrap(),
        &source.host_instance_id,
        &source.terminal_epoch,
        true,
    )
    .unwrap()
    .with_replacement(
        ManagedRehostReplacement::new(
            "codex",
            PermissionMode::Default,
            &hmux.root,
            24,
            80,
            TerminalEnvironment::default(),
            None,
            ProviderStateEnvironment::default(),
            ManagedRehostRecipe::new(
                vec![
                    hmux.root.join("codex-fixture").to_str().unwrap().into(),
                    "resume".into(),
                    MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER.into(),
                ],
                None,
            )
            .unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    ManagedSessionRehoster::new(&dying, &hmux.root)
        .with_discovery_root(&hmux.discovery)
        .rehost(request)
        .unwrap_err();
    assert_eq!(
        pending_managed_rehost_operations(&hmux.discovery)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn an_ended_agent_starts_only_when_it_is_asked_to_uses_real_hmux() {
    let NativeRecovery {
        hmux,
        mut state,
        agent_id,
        source,
        ..
    } = native_recovery_adopted("ended", Adopted::ByFirstBinding).await;
    publish_fixture_descriptor(&mut state);
    let state = publication_state(state);
    let mut run = existing_session_run_body();
    run["session"] = serde_json::to_value(&source).unwrap();
    let created = invoke_orchestration(&state, "ended-inbox", "run.create", run).await;
    let context = &created["receipt"]["context"];
    let now = now_ms().unwrap();
    invoke_orchestration(
        &state,
        "ended-deadline",
        "dispatch.deadline.set",
        json!({
            "schemaVersion": 1,
            "target": context["target"],
            "writeCapability": context["interactionCapability"],
            "expectedDispatchRevision": context["dispatchRevision"],
            "idempotencyKey": "ended-deadline",
            "dueAtMs": now + 60_000,
            "changedAtMs": now,
        }),
    )
    .await;
    let message = |id: &str| {
        json!({
            "schemaVersion": 1,
            "session": source,
            "expectedEndpointRef": context["endpointFence"]["endpointRef"],
            "idempotencyKey": id,
            "interactionId": id,
            "title": "Go on",
            "descriptionMarkdown": "Please go on.",
            "openedAtMs": now_ms().unwrap(),
        })
    };
    let open = "interaction.message.open.exact-session";
    invoke_orchestration(&state, "waiting-message", open, message("waiting-message")).await;
    leave_a_restart_unfinished(&state, &hmux, &source, "after_payload_journaled");
    // Its turn stopped at its account's limit, which recovery would move.
    state_reporter::report_turn_failure(&hmux, &source, Some(AgentTurnFailure::RateLimit));
    record_full_window(&state, now + 60 * 60 * 1000);

    let server = PublicationServer::start(Arc::clone(&state));
    let runtime = state.hmux_identity.runtime_executable_path.clone();
    let dure = async |args: &[&str]| {
        run_cli(
            &state,
            &hmux.root,
            &[args, &["--backend", "fixture", "--json"]].concat(),
            None,
            Some(std::path::Path::new(&runtime)),
        )
        .await
    };
    let (ok, stopped) = dure(&["stop", agent_id.as_str(), "--keep"]).await;
    assert!(ok, "{stopped}");
    assert_eq!(stopped["kept"], true, "{stopped}");
    assert_still_ended(&state, &hmux, &agent_id, &source, "the stop").await;

    assert!(
        !agent_recovery::advance(&state, &agent_id)
            .await
            .unwrap()
            .owns()
    );
    assert_still_ended(&state, &hmux, &agent_id, &source, "account recovery").await;

    // One that waited in its inbox, and one sent now, which is refused.
    interaction_wake::retry_queued_wakes(&state, now + 60 * 60 * 1000, &mut Default::default())
        .await;
    assert_still_ended(&state, &hmux, &agent_id, &source, "a waiting message").await;
    let refused = dispatch(
        &state,
        &orchestration_backend_request(&state, "ended-message", open, message("ended-message")),
    )
    .await
    .unwrap_err();
    assert_eq!(
        refused.details,
        Some(json!({"reasonCode": "hmux_session_exited"}))
    );
    assert_still_ended(&state, &hmux, &agent_id, &source, "a message").await;

    assert_eq!(
        state
            .store
            .expire_dispatch_deadlines(now + 60_000)
            .await
            .unwrap(),
        1
    );
    interaction_wake::retry_queued_wakes(&state, now + 60 * 60 * 1000, &mut Default::default())
        .await;
    assert_still_ended(&state, &hmux, &agent_id, &source, "a deadline").await;

    let publisher: &ServiceState = &state;
    let report = sweep(
        hmux.discovery.clone(),
        Arc::new(RuntimeResumer::new(&state.hmux_identity)),
        state.store.as_ref(),
        publisher,
        &mut CompletedRehosts::default(),
        Duration::ZERO,
    )
    .await
    .unwrap();
    assert_still_ended(&state, &hmux, &agent_id, &source, "an unfinished restart").await;
    assert_eq!((report.resumed, report.ended), (0, 1));

    // A restart asked for since then, which the person's next stop ends too.
    leave_a_restart_unfinished(&state, &hmux, &source, "after_payload_journaled");
    let (ok, stopped) = dure(&["stop", agent_id.as_str(), "--keep"]).await;
    assert!(ok, "{stopped}");
    assert!(
        pending_managed_rehost_operations(&hmux.discovery)
            .unwrap()
            .is_empty()
    );
    assert_still_ended(&state, &hmux, &agent_id, &source, "a second stop").await;

    let (ok, resumed) = dure(&["runs", "resume", agent_id.as_str(), "--confirm-restart"]).await;
    drop(server);
    assert!(ok, "{resumed}");
    let current = current_generation(&state, &agent_id).await;
    assert_ne!(current.session_id, source.session_id);
    assert_eq!(
        hmux.session(&current).lifecycle,
        hmux_client::SessionLifecycle::Ready
    );
    hmux.stop(&current);
}

/// The restart died once its new session ran: the Agent is still bound to the
/// one that ended. The stop ends the new one, and the Agent starts again.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_stop_ends_the_session_an_unfinished_restart_started_uses_real_hmux() {
    let NativeRecovery {
        hmux,
        mut state,
        agent_id,
        source,
        ..
    } = native_recovery_adopted("restarted", Adopted::ByFirstBinding).await;
    publish_fixture_descriptor(&mut state);
    let state = publication_state(state);
    leave_a_restart_unfinished(&state, &hmux, &source, "after_replacement_create");
    let running = || {
        hmux_client::LocalSessionCatalog::new(&hmux.discovery)
            .list()
            .unwrap()
            .into_iter()
            .filter(|session| session.lifecycle == hmux_client::SessionLifecycle::Ready)
            .count()
    };
    assert_eq!((sessions(&hmux), running()), (2, 1));
    let server = PublicationServer::start(Arc::clone(&state));
    let runtime = state.hmux_identity.runtime_executable_path.clone();
    let dure = async |args: &[&str]| {
        run_cli(
            &state,
            &hmux.root,
            &[args, &["--backend", "fixture", "--json"]].concat(),
            None,
            Some(std::path::Path::new(&runtime)),
        )
        .await
    };

    let (ok, stopped) = dure(&["stop", agent_id.as_str(), "--keep"]).await;
    assert!(ok, "{stopped}");
    assert_eq!((sessions(&hmux), running()), (2, 0));
    assert!(
        state
            .store
            .effective_agent_runtime_close(&agent_id)
            .await
            .unwrap()
            .is_some()
    );

    // The same again for an Agent that is ended already: a restart of its
    // session was asked for since, and died once its new session ran.
    let ended = current_generation(&state, &agent_id).await;
    assert_ne!(ended.session_id, source.session_id);
    leave_a_restart_unfinished(&state, &hmux, &ended, "after_replacement_create");
    assert_eq!(running(), 1);
    let (ok, stopped) = dure(&["stop", agent_id.as_str(), "--keep"]).await;
    assert!(ok, "{stopped}");
    assert_eq!((sessions(&hmux), running()), (3, 0));

    let (ok, resumed) = dure(&["runs", "resume", agent_id.as_str(), "--confirm-restart"]).await;
    drop(server);
    assert!(ok, "{resumed}");
    assert_eq!(running(), 1);
    hmux.stop(&current_generation(&state, &agent_id).await);
}

/// A schedule starts a new Agent at each of its times and never names one
/// that exists. What it could start again is the Agent of a run whose own end
/// it did not record.
#[tokio::test]
#[ignore = "requires isolated real Hmux; use scripts/qa/hmux-control-plane-smoke.mjs"]
async fn a_schedule_does_not_start_its_ended_agent_again_uses_real_hmux() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    prepare_schedule(&root, &state).await;
    make_fixture_mutation_authority(&mut state);
    let hmux = RealHmux::install(root, &mut state);
    write_fixture_executable(
        hmux.root.join("codex-fixture"),
        "#!/bin/sh\nexec sleep 300\n",
    );
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(hmux.root.join("domain.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query(
        r#"CREATE TRIGGER lose_schedule_finish BEFORE UPDATE OF state ON schedule_occurrences
        WHEN NEW.state = 'started' BEGIN SELECT RAISE(ABORT, 'injected lost finish'); END"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    schedule_runtime::tick(&state, 120_000).await.unwrap();
    sqlx::query("DROP TRIGGER lose_schedule_finish")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let pending = state.store.pending_schedule_occurrences(10).await.unwrap();
    let operation = OperationIdV1::new(pending[0].0.operation_id.clone().unwrap()).unwrap();
    let spawn = state
        .store
        .agent_spawn_receipt(&operation)
        .await
        .unwrap()
        .unwrap();
    let agent_id = spawn.plan.agent_id;
    let source = current_generation(&state, &agent_id).await;
    agent_runtime_close_apply::apply(
        &state,
        "stop-scheduled",
        agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
        },
    )
    .await
    .unwrap();

    schedule_runtime::tick(&state, 120_000).await.unwrap();

    assert!(
        state
            .store
            .pending_schedule_occurrences(10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_still_ended(&state, &hmux, &agent_id, &source, "a schedule").await;
}
