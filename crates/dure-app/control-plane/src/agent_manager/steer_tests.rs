//! A Chat steer can still be dropped after a worker moves.
use super::super::child_result_delivery_tests::{StopFrom, chat_agent, interrupt_lead};
use super::*;
use dure_app::AgentQueuedTurnStore;

enum Case {
    Moved,
    RestartBeforeStop,
    RestartAfterStop,
    Read,
    Newer,
    Question,
    FailedQuestion,
    Removed,
    Chat,
}

#[tokio::test]
async fn dropped_result_follows_the_worker_once() {
    dropped(Case::Moved).await;
}

#[tokio::test]
async fn dropped_result_survives_restart_before_stop() {
    dropped(Case::RestartBeforeStop).await;
}

#[tokio::test]
async fn dropped_result_survives_restart_after_stop() {
    dropped(Case::RestartAfterStop).await;
}

#[tokio::test]
async fn dropped_result_reaches_chat_after_two_moves() {
    dropped(Case::Chat).await;
}

#[tokio::test]
async fn read_result_stays_heard_after_the_move_and_stop() {
    dropped(Case::Read).await;
}

#[tokio::test]
async fn newer_terminal_result_replaces_the_dropped_one() {
    dropped(Case::Newer).await;
}

#[tokio::test]
async fn a_newer_terminal_question_also_replaces_the_dropped_result() {
    dropped(Case::Question).await;
}

#[tokio::test]
async fn a_failed_question_write_keeps_the_unread_result() {
    dropped(Case::FailedQuestion).await;
}

#[tokio::test]
async fn dropped_result_survives_removal_of_the_old_parent() {
    dropped(Case::Removed).await;
}

async fn restart(state: &ServiceState) -> (ServiceState, FakePromptDeliverer) {
    state.phone_hub.shutdown().await;
    state.store.close().await;
    let (next, _, wakes, _) =
        reopen_fixture_service_state_with_prompt_observation(state, state.store.database_path())
            .await;
    (next, wakes)
}

async fn dropped(case: Case) {
    let (_root, mut state, _, mut wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let busy = BusyLead::start(&state, &["scout"]).await;
    let binding = &busy.lead.binding;
    let run = &busy.runs[0];
    let worker = &run.plan.agent_id;
    let mut deliveries = ChildResultDeliveries::new(&state);
    busy.provider.drop_steers_on_stop();
    busy.report(&state, 0, "waiting", ("none", None), "1");
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(busy.provider.steered().len(), 1);
    if matches!(case, Case::Read) {
        busy.provider.read_steers();
    }
    change(&state, worker, json!({"agentId":terminal}), Value::Null)
        .await
        .unwrap();
    let chat = if matches!(case, Case::Chat) {
        let (chat, commands) = chat_agent(&state, "sam", "Sam", "sam-chat", "sam-session").await;
        change(&state, worker, json!({"agentId":"sam"}), Value::Null)
            .await
            .unwrap();
        Some((chat, commands))
    } else {
        None
    };
    if matches!(case, Case::Newer) {
        busy.report(&state, 0, "waiting", ("none", None), "2");
    } else if matches!(case, Case::Question | Case::FailedQuestion) {
        if matches!(case, Case::FailedQuestion) {
            sqlx::query(
                "CREATE TRIGGER fail_question BEFORE INSERT ON workflow_interactions
                BEGIN SELECT RAISE(ABORT, 'injected question failure'); END",
            )
            .execute(&sql(&state).await)
            .await
            .unwrap();
        }
        busy.report(
            &state,
            0,
            "working",
            ("approval_required", Some("ask")),
            "1",
        );
    }
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(
        wakes.requests().len(),
        usize::from(matches!(case, Case::Newer | Case::Question))
    );
    if matches!(case, Case::FailedQuestion) {
        assert!(
            messages(&state, &context, "failed-question")
                .await
                .is_empty()
        );
        // The question goes away before it can be retried.
        sqlx::query("DROP TRIGGER fail_question")
            .execute(&sql(&state).await)
            .await
            .unwrap();
        busy.report(&state, 0, "waiting", ("none", None), "1");
    }
    if matches!(case, Case::RestartBeforeStop) {
        (state, wakes) = restart(&state).await;
        state
            .agent_conversation_runtimes
            .register(binding.clone(), busy.provider.clone())
            .unwrap();
        deliveries = ChildResultDeliveries::new(&state);
    }
    make_fixture_mutation_authority(&mut state);
    let mut state = Arc::new(state);
    interrupt_lead(&state, binding, StopFrom::Connection).await;
    if matches!(case, Case::Removed) {
        remove_record(&state, &binding.agent_id).await;
    }
    if matches!(case, Case::RestartAfterStop) {
        let (next, next_wakes) = restart(&state).await;
        state = Arc::new(next);
        wakes = next_wakes;
        deliveries = ChildResultDeliveries::new(&state);
    }
    tick(&state, &mut deliveries).await.unwrap();
    tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert!(
        state
            .store
            .read_queued_agent_turns(&binding.interaction_session_id, 0)
            .await
            .unwrap()
            .inputs
            .is_empty()
    );
    assert_eq!(busy.provider.steered().len(), 1);
    if let Some((chat, commands)) = chat {
        crate::agent_conversation::continuation::advance(&state, &chat.binding.agent_id, None)
            .await
            .unwrap();
        assert_eq!(commands.inputs().len(), 1);
        assert!(commands.inputs()[0].contains("scout"));
        assert!(wakes.requests().is_empty());
    } else {
        let count = usize::from(!matches!(case, Case::Read));
        assert_eq!(wakes.requests().len(), count);
        let got = messages(&state, &context, "after-stop").await;
        assert_eq!(got.len(), count, "{got:?}");
        if matches!(case, Case::Question) {
            assert_eq!(got[0]["title"], "scout needs approval");
        }
        if count == 1 {
            assert!(
                got[0]["descriptionMarkdown"]
                    .as_str()
                    .unwrap()
                    .contains("scout")
            );
        }
    }
}

#[tokio::test]
async fn removal_releases_a_prepared_result_after_restart() {
    remove_prepared(false).await;
}

#[tokio::test]
async fn dispatch_stop_releases_a_prepared_result_after_restart() {
    remove_prepared(true).await;
}

async fn remove_prepared(dispatch: bool) {
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 2]).await;
    let (context, busy, worker) = moved_to_busy_chat(&state).await;
    busy.provider
        .delayed
        .get_or_init(Default::default)
        .attach(busy.provider.clone());
    let host = state
        .store
        .agent_checkpoint_binding_authority(&worker.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &host, "ready", "waiting", ("none", None), "1");
    tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    let part = state
        .store
        .child_result_notice(&worker.operation_id)
        .await
        .unwrap()
        .unwrap();
    let input = part.pending.unwrap().input_id;
    let close = busy.lead.stop(&state).await;
    if !dispatch {
        sqlx::query("UPDATE agent_runtime_closes SET removal_json='{}' WHERE operation_id=?1")
            .bind(close.as_str())
            .execute(&sql(&state).await)
            .await
            .unwrap();
    }
    let (next, wakes) = restart(&state).await;
    let effect: String =
        sqlx::query_scalar("SELECT state FROM agent_turn_effects WHERE client_message_id=?1")
            .bind(input.as_str())
            .fetch_one(&sql(&next).await)
            .await
            .unwrap();
    assert_eq!(effect, "prepared");
    if dispatch {
        next.store
            .finish_dispatch_stop_links(&close, now_ms().unwrap())
            .await
            .unwrap();
    } else {
        next.store
            .finish_agent_runtime_removal(&close, now_ms().unwrap())
            .await
            .unwrap();
    }
    assert!(next.store.notice_parents().await.unwrap().is_empty());
    next.store
        .complete_agent_background_steer(&dure_app::AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: busy.lead.binding.interaction_session_id.clone(),
            runtime: busy.lead.binding.runtime.clone(),
            client_message_id: input,
            state: dure_app::AgentTurnEffectStateV1::Accepted,
            provider_receipt: Some(json!({"accepted":true})),
            updated_at_ms: now_ms().unwrap(),
        })
        .await
        .unwrap();
    assert!(
        next.store
            .child_result_notice(&worker.operation_id)
            .await
            .unwrap()
            .unwrap()
            .heard
            .is_none()
    );
    for _ in 0..2 {
        tick(&next, &mut ChildResultDeliveries::new(&next))
            .await
            .unwrap();
    }
    assert_eq!(wakes.requests().len(), 1);
    let got = messages(&next, &context, "after-removal").await;
    assert_eq!(got.len(), 1);
    assert!(
        got[0]["descriptionMarkdown"]
            .as_str()
            .unwrap()
            .contains("first")
    );
}

#[tokio::test]
async fn dropped_result_returns_to_the_starting_terminal() {
    return_to_terminal(false).await;
}

#[tokio::test]
async fn dropped_result_returns_to_a_parent_recorded_only_by_session() {
    return_to_terminal(true).await;
}

async fn return_to_terminal(session: bool) {
    let (_root, mut state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 3],
    )
    .await;
    let (context, busy, worker) = move_from_terminal(&state, session).await;
    busy.provider.drop_steers_on_stop();
    let host = state
        .store
        .agent_checkpoint_binding_authority(&worker.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &host, "ready", "waiting", ("none", None), "1");
    let mut deliveries = ChildResultDeliveries::new(&state);
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(busy.provider.steered().len(), 1);
    change(
        &state,
        &worker.plan.agent_id,
        json!({"runParent":true}),
        Value::Null,
    )
    .await
    .unwrap();
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    interrupt_lead(&state, &busy.lead.binding, StopFrom::Connection).await;
    tick(&state, &mut deliveries).await.unwrap();
    tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    assert_eq!(wakes.requests().len(), 1);
    assert_eq!(messages(&state, &context, "returned").await.len(), 1);
}

#[tokio::test]
async fn stopping_the_agent_transfers_an_unread_steer_without_resume() {
    stop_agent(Stop::Keep).await;
}

#[tokio::test]
async fn removing_the_agent_transfers_an_unread_steer_without_resume() {
    stop_agent(Stop::Remove).await;
}

#[tokio::test]
async fn a_dispatch_stop_transfers_an_unread_steer_without_resume() {
    stop_agent(Stop::Dispatch).await;
}

#[tokio::test]
async fn stopping_the_agent_without_exit_evidence_repeats_nothing() {
    stop_agent(Stop::NoExit).await;
}

#[tokio::test]
async fn stopping_the_agent_after_provider_activity_repeats_nothing() {
    stop_agent(Stop::Activity).await;
}

#[tokio::test]
async fn an_exit_recorded_after_agent_stop_also_releases_the_steer() {
    stop_agent(Stop::LateExit).await;
}

#[tokio::test]
async fn an_unreadable_turn_does_not_keep_the_agent_from_stopping() {
    stop_agent(Stop::Unreadable(
        "agent_timeline_rows",
        "body_json",
        "json_extract(body_json,'$.role')='user'",
    ))
    .await;
}

#[tokio::test]
async fn an_unreadable_notice_does_not_keep_the_agent_from_stopping() {
    stop_agent(Stop::Unreadable(
        "child_result_notices",
        "record_json",
        "1=1",
    ))
    .await;
}

#[tokio::test]
async fn an_unreadable_start_does_not_keep_the_agent_from_stopping() {
    stop_agent(Stop::Unreadable(
        "agent_spawn_receipts",
        "receipt_json",
        "receipt_json LIKE '%\"scout\"%'",
    ))
    .await;
}

enum Stop {
    /// A table, its JSON column and the row a newer version wrote there.
    Unreadable(&'static str, &'static str, &'static str),
    LateExit,
    Keep,
    Remove,
    Dispatch,
    NoExit,
    Activity,
}

async fn stop_agent(stop: Stop) {
    use dure_app::{AgentTimelineLifecycleStateV1 as Life, AgentTimelineMessageRoleV1 as Role};
    let (_root, state, _, wakes) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 3],
    )
    .await;
    let (context, _) = prepare_exact_session_run(&state).await;
    let terminal = manage_coordinator(&state).await;
    let (mut lead, provider) = chat_coordinator(&state).await;
    let _project = register_child_project(&state).await;
    let worker = spawn_registered_child(
        &state,
        json!({
            "agentName":"scout", "parentAgent":{"agentId":lead.binding.agent_id}
        }),
    )
    .await;
    let host = state
        .store
        .agent_checkpoint_binding_authority(&worker.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    lead.commit(
        &state,
        vec![
            lead.lifecycle("start", Life::TurnStarted),
            lead.message("input", Role::User, "Check on the worker"),
        ],
    )
    .await;
    report_child(&state, &host, "ready", "waiting", ("none", None), "1");
    let mut deliveries = ChildResultDeliveries::new(&state);
    tick(&state, &mut deliveries).await.unwrap();
    assert_eq!(provider.steered().len(), 1);
    change(
        &state,
        &worker.plan.agent_id,
        json!({"agentId":terminal}),
        Value::Null,
    )
    .await
    .unwrap();
    if matches!(stop, Stop::Activity) {
        lead.commit(
            &state,
            vec![lead.message("reply", Role::Assistant, "I saw the result.")],
        )
        .await;
    }
    if !matches!(stop, Stop::NoExit | Stop::LateExit) {
        lead.commit(
            &state,
            vec![lead.session_ended("exit", json!({"code":null,"signal":"SIGKILL"}))],
        )
        .await;
    }
    let set = async |table: &str, column: &str, row: &str, value: &str| {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET {column}=?1 WHERE {row}"
        )))
        .bind(value)
        .execute(&sql(&state).await)
        .await
        .unwrap()
        .rows_affected()
    };
    let mut readable = None;
    if let Stop::Unreadable(table, column, row) = stop {
        let (id, value): (i64, String) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT rowid,{column} FROM {table} WHERE {row}"
        )))
        .fetch_one(&sql(&state).await)
        .await
        .unwrap();
        let row = format!("rowid={id}");
        assert_eq!(set(table, column, &row, r#"{"newer":true}"#).await, 1);
        readable = Some((table, column, row, value));
    }
    let close = lead.stop(&state).await;
    if let Some((table, column, row, value)) = readable {
        assert_eq!(set(table, column, &row, &value).await, 1);
    }
    match stop {
        Stop::LateExit => {
            lead.write_unannounced(
                &state,
                vec![lead.session_ended("exit", json!({"code":null,"signal":"SIGKILL"}))],
            )
            .await;
        }
        Stop::Remove => {
            sqlx::query("UPDATE agent_runtime_closes SET removal_json='{}' WHERE operation_id=?1")
                .bind(close.as_str())
                .execute(&sql(&state).await)
                .await
                .unwrap();
            state
                .store
                .finish_agent_runtime_removal(&close, now_ms().unwrap())
                .await
                .unwrap();
        }
        Stop::Dispatch => state
            .store
            .finish_dispatch_stop_links(&close, now_ms().unwrap())
            .await
            .unwrap(),
        _ => {}
    }
    tick(&state, &mut deliveries).await.unwrap();
    tick(&state, &mut ChildResultDeliveries::new(&state))
        .await
        .unwrap();
    let expected = usize::from(!matches!(
        stop,
        Stop::NoExit | Stop::Activity | Stop::Unreadable(..)
    ));
    assert_eq!(wakes.requests().len(), expected);
    assert_eq!(
        messages(&state, &context, "agent-stop").await.len(),
        expected
    );
    assert!(
        state
            .store
            .read_queued_agent_turns(&lead.binding.interaction_session_id, 0)
            .await
            .unwrap()
            .inputs
            .is_empty()
    );
}
