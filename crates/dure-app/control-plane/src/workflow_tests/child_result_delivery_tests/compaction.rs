//! Compaction notices and recovery through the real conversation journal.
use super::*;
use crate::agent_compaction::{manager_stops_for_test, read, report_current_for_test};
use crate::agent_inbox::input_intent;

async fn busy_coordinator() -> (TempDir, ServiceState, BusyCoordinator) {
    let (root, state, _, _) = fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![]).await;
    let busy = BusyCoordinator::start(&state).await;
    (root, state, busy)
}

async fn deliver(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    id: String,
    text: &str,
) {
    let intent = input_intent(binding, id, text.into()).unwrap();
    state
        .agent_conversations
        .deliver_input(&intent, None)
        .await
        .unwrap();
}

async fn deliver_load_batch(state: &ServiceState, busy: &BusyCoordinator, batch: usize) -> Value {
    let binding = &busy.coordinator.binding;
    for n in 0..46 {
        deliver(
            state,
            binding,
            format!("dure-send-{batch}-{n}"),
            "[dure send · from ops] work",
        )
        .await;
    }
    json!({"schemaVersion":1,"agentId":binding.agent_id,"dayStartMs":crate::now_ms().unwrap()-60_000})
}

async fn next_turn(state: &ServiceState, busy: &mut BusyCoordinator) {
    busy.end_turn(state).await;
    let intent = input_intent(
        &busy.coordinator.binding,
        "next-turn".into(),
        "again".into(),
    )
    .unwrap();
    state
        .agent_conversations
        .start_turn_intent(&intent, None)
        .await
        .unwrap();
}

pub(super) async fn database(state: &ServiceState) -> sqlx::SqlitePool {
    sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap()
}

async fn age_inputs(db: &sqlx::SqlitePool, ms: i64) {
    sqlx::query("UPDATE agent_turn_effects SET updated_at_ms=updated_at_ms-?")
        .bind(ms)
        .execute(db)
        .await
        .unwrap();
}

async fn facts(state: &ServiceState, body: &Value) -> Value {
    read(state, body).await.unwrap()["load"].take()
}

async fn assert_told(state: &ServiceState, body: &Value, expected: bool) {
    assert_eq!(facts(state, body).await["toldAgent"], expected);
}

#[tokio::test]
async fn a_running_manager_hears_the_compaction_and_command_once() {
    let (_root, state, busy) = busy_coordinator().await;
    let id = &busy.child.plan.agent_id;
    let now = crate::now_ms().unwrap();
    let ends = [now - 1_800_000, now];
    for _ in 0..2 {
        for subject in [id, &busy.coordinator.binding.agent_id] {
            manager_stops_for_test(&state, subject, &ends, now).await;
        }
    }
    let steers = busy.provider.steered();
    assert_eq!(steers.len(), 1);
    assert!(steers[0].contains("This agent spent 1 h 30 min of the last 3 hours compacting its conversation instead of working."));
    for action in ["handover", "compact"] {
        assert!(steers[0].contains(&format!("dure runs {action} {}", id.as_str())));
    }
}

#[tokio::test]
async fn agent_load_counts_accepted_codex_inputs_and_recovers_the_notice_after_restart() {
    let (_root, mut state, busy) = busy_coordinator().await;
    let binding = &busy.coordinator.binding;
    let request = json!({"schemaVersion":1, "agentId":binding.agent_id, "dayStartMs":crate::now_ms().unwrap() - 60_000});
    for n in 0..=47 {
        let (id, text) = if n == 0 {
            ("storage-warning".into(), "Dure: storage is low.")
        } else {
            (
                format!("dure-send-{n}"),
                "[dure send · from roadmap-2662 · label mine] hello",
            )
        };
        deliver(&state, binding, id, text).await;
        if n >= 44 {
            let value = facts(&state, &request).await;
            assert_eq!(value["messageCount"], n);
            assert_eq!(value["line"].as_str(), (n > 45).then_some("messages"));
            assert!(value.get("compactionCount").is_none());
        }
        if n == 46 {
            report_current_for_test(&state, &binding.agent_id).await;
            assert_told(&state, &request, true).await;
            state.compactions = Default::default();
        }
    }
    report_current_for_test(&state, &binding.agent_id).await;
    let fact = facts(&state, &request).await;
    assert_eq!(fact["toldAgent"], true);
    assert_eq!(
        fact["senders"],
        json!([{"kind":"agent","name":"roadmap-2662","count":47}])
    );
    assert!(fact.get("compactionCount").is_none());
    let steers = busy.provider.steered();
    let warnings: Vec<_> = steers
        .iter()
        .filter(|s| s.starts_with("Dure: you may"))
        .collect();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("In the last 3 hours you got 46 messages: 46 from roadmap-2662."));
    assert!(busy.queue(&state).await.is_empty());
}

#[tokio::test]
async fn agent_load_counts_person_and_child_but_never_wakes_an_idle_conversation() {
    let (_root, state, mut busy) = busy_coordinator().await;
    let binding = busy.coordinator.binding.clone();
    report_child(
        &state,
        &busy.authority,
        "ready",
        "waiting",
        ("none", None),
        "1",
    );
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    for i in 0..45 {
        let intent = input_intent(
            &binding,
            format!("own-{i}"),
            "[dure send · from pasted] hello".into(),
        )
        .unwrap();
        state
            .agent_conversations
            .steer_input(&intent, Some(dure_app::AgentInputOriginV1::Person))
            .await
            .unwrap();
    }
    busy.end_turn(&state).await;
    let body = json!({"schemaVersion":1,"agentId":binding.agent_id,"dayStartMs":crate::now_ms().unwrap()-60_000});
    let fact = facts(&state, &body).await;
    assert_eq!(
        fact["senders"],
        json!([{"kind":"person","count":45},{"kind":"agent","name":"fix-12","count":1}])
    );
    assert_eq!(fact["line"], "messages");
    report_current_for_test(&state, &binding.agent_id).await;
    assert_eq!(busy.provider.steered().len(), 46);
    assert!(busy.provider.inputs().is_empty());
    assert!(busy.queue(&state).await.is_empty());
    assert_told(&state, &body, false).await;
}

#[tokio::test]
async fn agent_load_worker_hears_deliveries_without_a_view_or_another_turn() {
    let (_root, mut state, _launcher, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let busy = BusyCoordinator::start(&state).await;
    let mut feed = state.agent_runtime_changes.feed();
    let worker = tokio::spawn(crate::agent_compaction::run_loop(state.clone()));
    deliver_load_batch(&state, &busy, 0).await;
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        while busy.provider.steered().len() < 47 {
            feed.next().await.unwrap();
        }
    })
    .await
    .unwrap();
    worker.abort();
    assert!(busy.queue(&state).await.is_empty());
    assert_eq!(busy.provider.steered().len(), 47);
    assert!(busy.provider.steered()[46].starts_with(
        "Dure: you may have too much to do. In the last 3 hours you got 46 messages: 46 from ops."
    ));
}

#[tokio::test]
async fn agent_load_start_pass_waits_for_the_replaced_generation() {
    let (_root, mut state, busy) = busy_coordinator().await;
    deliver_load_batch(&state, &busy, 0).await;
    make_fixture_mutation_authority(&mut state);
    let source = "local-v1-22222222222222222222222222222222";
    let running =
        generation_lock::acquire(state.canonical_descriptor_path.parent().unwrap(), source)
            .unwrap();
    state.descriptor.activation_source_generation = Some(source.into());
    write_descriptor(&state.canonical_descriptor_path, &state.descriptor).unwrap();
    assert!(!state.is_mutation_authority());
    let state = Arc::new(state);
    let mut feed = state.agent_runtime_changes.feed();
    let worker = tokio::spawn(crate::agent_compaction::run_loop(state.clone()));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(busy.provider.steered().len(), 46);
    drop(running);
    tokio::time::timeout(Duration::from_secs(10), async {
        while busy.provider.steered().len() < 47 {
            feed.next().await.unwrap();
        }
    })
    .await
    .unwrap();
    worker.abort();
    assert_eq!(busy.provider.steered().len(), 47);
}

#[tokio::test]
async fn agent_load_restart_five_hours_later_replays_crossings_from_the_accepted_notice() {
    let (_root, mut state, busy) = busy_coordinator().await;
    let id = &busy.coordinator.binding.agent_id;
    let body = deliver_load_batch(&state, &busy, 0).await;
    facts(&state, &body).await;
    report_current_for_test(&state, id).await;
    let first = facts(&state, &body).await;
    assert_eq!(first["toldAgent"], true);
    let db = database(&state).await;
    for batch in 1..=3 {
        age_inputs(&db, 100 * 60_000).await;
        deliver_load_batch(&state, &busy, batch).await;
    }
    state.compactions = Default::default();
    let restarted = facts(&state, &body).await;
    report_current_for_test(&state, id).await;
    assert_eq!(busy.provider.steered().len(), 4 * 46 + 1);
    assert_eq!(restarted["toldAgent"], true);
    assert_eq!(restarted["messageCount"], 92);
    assert_eq!(restarted["episode"], first["episode"]);
    age_inputs(&db, 6 * 3_600_000).await;
    deliver_load_batch(&state, &busy, 4).await;
    state.compactions = Default::default();
    assert_told(&state, &body, false).await;
    report_current_for_test(&state, id).await;
    assert_eq!(busy.provider.steered().len(), 5 * 46 + 2);
}

#[tokio::test]
async fn agent_load_refusal_waits_for_a_new_turn_and_uses_another_id() {
    let (_root, state, mut busy) = busy_coordinator().await;
    let body = deliver_load_batch(&state, &busy, 0).await;
    facts(&state, &body).await;
    busy.provider.refuse_steers("turn_not_running");
    let binding = busy.coordinator.binding.clone();
    let id = &binding.agent_id;
    report_current_for_test(&state, id).await;
    *busy.provider.steer_refusal.lock().unwrap() = None;
    report_current_for_test(&state, id).await;
    assert_told(&state, &body, false).await;
    next_turn(&state, &mut busy).await;
    report_current_for_test(&state, id).await;
    assert_told(&state, &body, true).await;
    assert_eq!(busy.provider.steered().len(), 47);
    assert!(
        busy.provider
            .steer_ids
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .ends_with("-2")
    );
}

#[tokio::test]
async fn agent_load_uses_current_child_names_and_counts_one_delivery_per_batch() {
    use dure_app::{AgentNoticeKindV1, AgentNoticePartV1, AgentNoticeV1, ChildOutcomeV1};
    let (_root, state, busy) = busy_coordinator().await;
    let binding = &busy.coordinator.binding;
    let child = &busy.child.plan.agent_id;
    crate::agent_name::set(
        &state,
        &json!({"schemaVersion":1,"agentId":child,"name":"editor"}),
    )
    .await
    .unwrap();
    for n in [1, 5] {
        let notice = AgentNoticeV1 {
            kind: AgentNoticeKindV1::ChildResults,
            parts: (0..n)
                .map(|i| AgentNoticePartV1 {
                    agent_id: Some(if i == 0 {
                        child.clone()
                    } else {
                        AgentIdV1::new(format!("helper-{i}")).unwrap()
                    }),
                    name: format!("original-{i}"),
                    outcome: ChildOutcomeV1::TurnCompleted,
                })
                .collect(),
            revision: "3f2a".into(),
            sender: None,
            stopped_by: None,
            provider: None,
            from_provider: None,
            summary: None,
        };
        let intent = input_intent(binding, format!("children-{n}"), "done".into()).unwrap();
        state
            .agent_conversations
            .deliver_input(&intent, Some(&notice))
            .await
            .unwrap();
    }
    for (sender, header) in [("editor", "from editor"), ("unregistered", "unregistered")] {
        deliver(
            &state,
            binding,
            format!("dure-send-{sender}"),
            &format!("[dure send · {header}] work"),
        )
        .await;
    }
    let body =
        json!({"schemaVersion":1,"agentId":binding.agent_id,"dayStartMs":crate::now_ms().unwrap()});
    let answer = facts(&state, &body).await;
    assert_eq!(answer["messageCount"], 4);
    assert_eq!(
        answer["senders"],
        json!([{"kind":"agent","name":"editor","count":2}])
    );
}

#[tokio::test]
async fn compaction_recovers_the_managers_notice_after_the_first_stop_ages_out() {
    let (_root, mut state, busy) = busy_coordinator().await;
    let id = &busy.child.plan.agent_id;
    let now = crate::now_ms().unwrap();
    manager_stops_for_test(&state, id, &[now - 14_400_000], now - 14_400_000).await;
    assert_eq!(busy.provider.steered().len(), 1);
    let db = database(&state).await;
    age_inputs(&db, 4 * 3_600_000).await;
    state.compactions = Default::default();
    manager_stops_for_test(&state, id, &[now - 14_400_000, now - 7_200_000, now], now).await;
    assert_eq!(busy.provider.steered().len(), 1);
}

#[tokio::test]
async fn an_unanswered_background_steer_is_settled_even_after_restart() {
    let (_root, mut state, mut busy) = busy_coordinator().await;
    let body = deliver_load_batch(&state, &busy, 0).await;
    let binding = busy.coordinator.binding.clone();
    let id = &binding.agent_id;
    facts(&state, &body).await;
    busy.provider
        .refuse_steers(crate::agent_conversation::STEER_UNANSWERED);
    report_current_for_test(&state, id).await;
    *busy.provider.steer_refusal.lock().unwrap() = None;
    next_turn(&state, &mut busy).await;
    for _ in 0..2 {
        facts(&state, &body).await;
        report_current_for_test(&state, id).await;
        assert_eq!(busy.provider.steered().len(), 46);
        assert_told(&state, &body, false).await;
        state.compactions = Default::default();
    }
}

async fn restart_with_suffix(suffix: &str) -> Value {
    let (_root, mut state, busy) = busy_coordinator().await;
    let body = deliver_load_batch(&state, &busy, 0).await;
    let binding = &busy.coordinator.binding;
    facts(&state, &body).await;
    report_current_for_test(&state, &binding.agent_id).await;
    let key = busy
        .provider
        .steer_ids
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    deliver(&state, binding, format!("{key}{suffix}"), "advice").await;
    state.compactions = Default::default();
    facts(&state, &body).await
}

#[tokio::test]
async fn a_requeued_attempt_recovers_the_original_episode() {
    for suffix in ["-queued", "-2-queued"] {
        let fact = restart_with_suffix(suffix).await;
        assert_eq!(fact["line"], "messages");
        assert_eq!(fact["toldAgent"], true);
    }
}

#[tokio::test]
async fn an_unreadable_attempt_cannot_disable_subsequent_updates() {
    assert_eq!(
        restart_with_suffix("-not-an-attempt").await["messageCount"],
        46
    );
}

#[tokio::test]
async fn an_ancient_receipt_does_not_pull_old_deliveries_into_a_cold_read() {
    let (_root, mut state, busy) = busy_coordinator().await;
    let id = &busy.coordinator.binding.agent_id;
    let body = deliver_load_batch(&state, &busy, 0).await;
    facts(&state, &body).await;
    report_current_for_test(&state, id).await;
    let db = database(&state).await;
    age_inputs(&db, 30 * 3_600_000).await;
    // Backfill more than two pages so filtering after a full scan fails.
    sqlx::query("UPDATE agent_timeline_rows SET created_at_ms=max(0,created_at_ms-30*3600000)")
        .execute(&db)
        .await
        .unwrap();
    deliver_load_batch(&state, &busy, 1).await;
    sqlx::query("UPDATE agent_timeline_rows SET sequence=sequence+600")
        .execute(&db)
        .await
        .unwrap();
    // Make the backfill point to an old pending input. The cursor stops
    // immediately before the oldest pending row the reader actually saw.
    sqlx::query(
        "UPDATE agent_turn_effects SET state='prepared' WHERE client_message_id='dure-send-0-0'",
    )
    .execute(&db)
    .await
    .unwrap();
    sqlx::query("WITH RECURSIVE history(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM history WHERE n<600)
        INSERT INTO agent_timeline_rows(interaction_session_id,timeline_epoch,sequence,item_id,client_message_id,body_json,created_at_ms)
        SELECT ?,?,n,'user-message-old-'||n,'dure-send-0-0','{}',? FROM history")
        .bind(busy.coordinator.binding.interaction_session_id.as_str())
        .bind(busy.coordinator.binding.timeline_epoch.as_str())
        .bind(crate::now_ms().unwrap()-30*3_600_000)
        .execute(&db).await.unwrap();
    state.compactions = Default::default();
    let fact = facts(&state, &body).await;
    assert_eq!(fact["messageCount"], 46);
    let cursor = crate::agent_compaction::checks::input_cursor(&state, id).await;
    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_timeline_rows WHERE interaction_session_id=? AND timeline_epoch=? AND sequence>?",
    )
        .bind(busy.coordinator.binding.interaction_session_id.as_str())
        .bind(busy.coordinator.binding.timeline_epoch.as_str())
        .bind(cursor).fetch_one(&db).await.unwrap();
    assert_eq!(rows, 3 * 32); // Two pages for 46 inputs, then one entirely old page.
    assert_eq!(fact["toldAgent"], false);
}

#[tokio::test]
async fn a_resting_manager_cannot_delay_the_sixth_compaction_notice_to_the_agent() {
    let (_root, state, _, prompts) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed]).await;
    let manager = manage_coordinator(&state).await;
    let (child, _repository) =
        spawn_child_linked_to(&state, json!({"parentAgent": {"agentId": manager}})).await;
    let id = &child.plan.agent_id;
    let resting = state
        .store
        .agent_checkpoint_binding_authority(&manager)
        .await
        .unwrap()
        .unwrap();
    let working = state
        .store
        .agent_checkpoint_binding_authority(id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &resting, "ready", "waiting", ("none", None), "1");
    super::super::terminal_inbox_tests::report(&state, &working, "working", ("none", None));
    let now = crate::now_ms().unwrap();
    let ends = [now - 5, now - 4, now - 3, now - 2, now - 1, now];
    manager_stops_for_test(&state, id, &ends[..5], now).await;
    assert!(prompts.requests().is_empty());
    assert_eq!(
        crate::agent_compaction::checks::waiting_for(&state, id),
        Some(manager)
    );
    for _ in 0..2 {
        manager_stops_for_test(&state, id, &ends, now).await;
    }
    let sent = prompts.requests();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].session.session_id, working.binding.session_id);
    assert!(sent[0].handoff.contains("you compacted 6 times"));
    assert_eq!(
        crate::agent_compaction::checks::waiting_for(&state, id),
        None
    );
}

#[tokio::test]
async fn a_terminal_inbox_remembers_the_notice_after_the_first_crossing_expires() {
    let (_root, mut state, _, _) = fixture(vec![]).await;
    prepare_exact_session_run(&state).await;
    let id = manage_coordinator(&state).await;
    let host = state.store.agent_checkpoint_binding_authority(&id).await;
    let host = host.unwrap().unwrap();
    report_child(&state, &host, "ready", "working", ("none", None), "1");
    let now = crate::now_ms().unwrap();
    let mut ends = Vec::new();
    for at in [now, now + 7_200_000, now + 14_400_000] {
        ends.extend([at; 6]);
        manager_stops_for_test(&state, &id, &ends, at).await;
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM workflow_interactions WHERE interaction_id GLOB 'message.compaction-*'")
            .fetch_one(&database(&state).await).await.unwrap();
        assert_eq!(count, 1, "at {at}");
        state.compactions = Default::default();
    }
}

#[tokio::test]
async fn hand_off_survives_a_five_hour_restart_without_a_notice_and_shows_only_confirmed_work() {
    let (_root, mut state, _launcher, _deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed, LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed],
    )
    .await;
    let busy = BusyCoordinator::start(&state).await;
    let body = deliver_load_batch(&state, &busy, 0).await;
    let agent = &busy.coordinator.binding.agent_id;
    let mut request = json!({"schemaVersion":1,"caller":{"agentId":agent},"retryKey":"key1",
        "reporters":[],"brief":"Review the tests\nPrivate details"});
    let prepare = crate::agent_compaction::hand_off::apply;
    let first = prepare(&state, &request).await.unwrap();
    assert_eq!(first["state"], "start", "{first}");
    assert!(read(&state, &body).await.unwrap()["load"]["handOff"].is_null());
    request["retryKey"] = json!("key2");
    assert_eq!(prepare(&state, &request).await.unwrap(), first);
    let brief = "Review the tests\nPrivate details";
    let child = apply_registered_child(
        &state,
        json!({
            "parentAgent":{"agentId":agent},"agentName":"review-tests",
            "idempotencyKey":first["key"],"permissionOverride":"require_approvals"
        }),
        Some(brief),
    )
    .await;
    assert_eq!(child.state, dure_app::AgentSpawnJournalStateV1::Succeeded);
    // The first CLI disappeared before finish. Preparing the original brief
    // again must discover the completed Run without a second start.
    request["brief"] = json!(brief);
    let recovered = prepare(&state, &request).await.unwrap();
    assert_eq!(recovered["state"], "handed", "{recovered}");
    request["brief"] = json!("Different");
    let result = prepare(&state, &request).await.unwrap();
    assert_eq!(result["state"], "already");
    assert_eq!(result["agentId"], child.plan.agent_id.as_str());
    let load = read(&state, &body).await.unwrap();
    assert_eq!(load["load"]["handOff"]["work"], "Review the tests");
    assert_eq!(load["load"]["toldAgent"], false);

    // This crossing stays active, but its first inputs fall out of the
    // three-hour reader. The handoff is the only record of its original key.
    let db = database(&state).await;
    for batch in 1..=3 {
        let elapsed = 100 * 60_000;
        age_inputs(&db, elapsed).await;
        sqlx::query("UPDATE agent_hand_offs SET completed_at_ms=completed_at_ms-?1, reserved_at_ms=reserved_at_ms-?1")
            .bind(elapsed).execute(&db).await.unwrap();
        deliver_load_batch(&state, &busy, batch).await;
    }
    state.compactions = Default::default();
    let replay = prepare(&state, &request).await.unwrap();
    assert_eq!(replay["state"], "already", "{replay}");
    assert_eq!(replay["agentId"], child.plan.agent_id.as_str());
    let restored = facts(&state, &body).await;
    assert_eq!(restored["episode"], load["load"]["episode"]);
    assert_eq!(restored["toldAgent"], false);
    assert!(restored["handOff"].is_null());
    request["reporters"] = json!([agent]);
    assert_eq!(
        prepare(&state, &request).await.unwrap()["state"],
        "unrelated"
    );
}

#[tokio::test]
async fn hand_off_can_correct_an_unstarted_or_definitively_failed_run() {
    let (_root, state, _launcher, _deliverer) = fixture_with_delivery(
        vec![
            LaunchOutcome::Succeed,
            LaunchOutcome::Reject("hmux_managed_create_refused"),
            LaunchOutcome::Succeed,
        ],
        vec![DeliveryOutcome::Succeed],
    )
    .await;
    let busy = BusyCoordinator::start(&state).await;
    let body = deliver_load_batch(&state, &busy, 0).await;
    let agent = &busy.coordinator.binding.agent_id;
    let mut request = json!({"schemaVersion":1,"caller":{"agentId":agent},"retryKey":"initial",
        "reporters":[],"brief":"First draft"});
    let prepare = crate::agent_compaction::hand_off::apply;
    let first = prepare(&state, &request).await.unwrap();
    request["brief"] = json!("Try this");
    let corrected = prepare(&state, &request).await.unwrap();
    assert_eq!(corrected["state"], "start");
    assert_eq!(corrected["key"], first["key"]);
    let fields = |plan: &Value, name: &str| {
        json!({
            "parentAgent":{"agentId":agent},"agentName":name,
            "idempotencyKey":plan["key"],"permissionOverride":"require_approvals"
        })
    };
    let retryable =
        apply_registered_child(&state, fields(&corrected, "blocked"), Some("Try this")).await;
    assert_eq!(
        retryable.state,
        dure_app::AgentSpawnJournalStateV1::RetryRequired
    );
    assert!(facts(&state, &body).await["handOff"].is_null());
    request["brief"] = json!("Check the release tests");
    request["retryKey"] = json!("retry");
    // A rejected launch can still be retried. Only its terminal journal
    // entry permits the corrected command to start a different Run.
    let pending = prepare(&state, &request).await.unwrap();
    assert_eq!(pending["state"], "pending");
    assert_eq!(pending["key"], first["key"]);
    let failed = crate::agent_spawn_discard::end(
        &state.store,
        retryable,
        crate::agent_spawn_discard::DISCARDED,
    )
    .await
    .unwrap();
    assert_eq!(failed.state, dure_app::AgentSpawnJournalStateV1::Failed);
    let retry = prepare(&state, &request).await.unwrap();
    assert_eq!(retry["state"], "start");
    assert_ne!(retry["key"], first["key"]);
    assert_eq!(prepare(&state, &request).await.unwrap(), retry);
    let child = apply_registered_child(
        &state,
        fields(&retry, "review"),
        Some("Check the release tests"),
    )
    .await;
    assert_eq!(child.state, dure_app::AgentSpawnJournalStateV1::Succeeded);
    request["finish"] = retry["key"].clone();
    assert_eq!(prepare(&state, &request).await.unwrap()["state"], "handed");
    request.as_object_mut().unwrap().remove("finish");
    request["brief"] = json!("A different task");
    let again = prepare(&state, &request).await.unwrap();
    assert_eq!(again["state"], "already");
    assert_eq!(again["agentId"], child.plan.agent_id.as_str());
}
