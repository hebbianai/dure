//! Long waits through the conversation queue and the manager's real inbox.
use super::*;
use dure_app::{AgentCancelQueuedTurnV1, AgentQueuedInputRouteV1};

const TWO_HOURS: i64 = 7_200_000;

async fn enqueue(state: &ServiceState, chat: &ChatConversation, key: &str, since: i64) {
    let mut intent =
        crate::agent_inbox::input_intent(&chat.binding, key.into(), "private".into()).unwrap();
    intent.requested_at_ms = since;
    state
        .agent_conversations
        .service()
        .enqueue_turn(&intent, None, AgentQueuedInputRouteV1::Sent)
        .await
        .unwrap();
}

async fn withdraw(state: &ServiceState, chat: &ChatConversation, key: &str) {
    state
        .agent_conversations
        .cancel_queued(&AgentCancelQueuedTurnV1 {
            schema_version: 1,
            interaction_session_id: chat.binding.interaction_session_id.clone(),
            client_message_id: AgentClientMessageIdV1::new(key).unwrap(),
            notice_revision: None,
        })
        .await
        .unwrap();
}

async fn child_chat(state: &ServiceState, busy: &BusyCoordinator) -> ChatConversation {
    ChatConversation {
        binding: move_child_to_chat(state, &busy.child.plan.agent_id).await,
        sequence: 0,
    }
}

#[tokio::test]
async fn worker_seeds_old_queues_and_hears_new_piles_without_another_turn() {
    let (_root, mut state, busy, chat) = setup().await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let since = crate::now_ms().unwrap() - TWO_HOURS;
    enqueue(&state, &chat, "first", since).await;
    let worker = tokio::spawn(crate::agent_compaction::run_loop(state.clone()));
    let wait = async |n| {
        eventually(async || busy.provider.steered().len() >= n)
            .await
            .unwrap();
        assert_eq!(busy.provider.steered().len(), n);
    };
    wait(1).await;
    withdraw(&state, &chat, "first").await;
    // The new queue crosses the threshold in silence.
    let due = crate::now_ms().unwrap() + 1_000;
    enqueue(&state, &chat, "second", due - TWO_HOURS).await;
    wait(2).await;
    assert!(crate::now_ms().unwrap() >= due);
    worker.abort();
    assert!(busy.provider.inputs().is_empty());
    assert!(busy.queue(&state).await.is_empty());
}

async fn setup() -> (TempDir, ServiceState, BusyCoordinator, ChatConversation) {
    let (root, state, _, _) = fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![]).await;
    let busy = BusyCoordinator::start(&state).await;
    let chat = child_chat(&state, &busy).await;
    (root, state, busy, chat)
}

async fn check(state: &ServiceState, chat: &ChatConversation, now: i64) {
    crate::agent_compaction::queue_wait::check(state, &chat.binding.agent_id, now).await;
}

#[tokio::test]
async fn one_notice_per_pile_survives_partial_drains_restart_and_backdated_inputs() {
    let (_root, mut state, busy, mut chat) = setup().await;
    let id = chat.binding.agent_id.clone();
    let now = crate::now_ms().unwrap();
    let since = now - TWO_HOURS;
    enqueue(&state, &chat, "first", since).await;
    enqueue(&state, &chat, "second", since).await;
    check(&state, &chat, now - 1).await;
    assert!(busy.provider.steered().is_empty());
    check(&state, &chat, now).await;
    let instructions = format!(
        "Dure tells you this once, until every waiting message has gone through. To look: `dure inspect {id}` shows the waiting messages, and `dure transcript {id}` the conversation."
    );
    assert_eq!(
        busy.provider.steered(),
        [format!(
            "fix-12 ({id}) has had 2 messages waiting, the oldest for 2 h. It hasn't finished a turn since the oldest one arrived.\n\n{instructions}"
        )]
    );
    check(&state, &chat, now).await;
    withdraw(&state, &chat, "first").await;
    check(&state, &chat, now).await;
    state.compactions = Default::default();
    enqueue(&state, &chat, "third", since).await;
    check(&state, &chat, now).await;
    assert_eq!(busy.provider.steered().len(), 1);

    // The pile grew after the notice. Even when its original inputs are
    // gone the queue has never been empty.
    withdraw(&state, &chat, "second").await;
    enqueue(&state, &chat, "fourth", since).await;
    check(&state, &chat, now).await;
    assert_eq!(busy.provider.steered().len(), 1);
    withdraw(&state, &chat, "third").await;
    withdraw(&state, &chat, "fourth").await;
    check(&state, &chat, now).await;
    enqueue(&state, &chat, "new", since - 60_000).await;
    chat.commit(
        &state,
        vec![chat.lifecycle("done", AgentTimelineLifecycleStateV1::TurnCompleted)],
    )
    .await;
    state.compactions = Default::default();
    check(&state, &chat, now).await;
    check(&state, &chat, now).await;
    let sent = busy.provider.steered();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[1],
        format!(
            "fix-12 ({id}) has had 1 message waiting for 2 h 1 min. It has finished a turn since the oldest one arrived.\n\n{instructions}"
        )
    );
    assert!(busy.provider.inputs().is_empty());
    assert!(busy.queue(&state).await.is_empty());
    assert_eq!(
        held(&state, &chat.binding, "new").await,
        Some(Held::Queued(AgentQueuedTurnStateV1::Queued))
    );
}

async fn replace_chat(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    conversation: Option<&str>,
) -> AgentInteractionBindingV1 {
    state
        .store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id.clone(),
            expected_binding_revision: binding.binding_revision,
            source: binding.runtime.clone(),
            source_execution_profile: binding.execution_profile.clone(),
            target: AgentProviderRuntimeFenceV1 {
                runtime_generation: "new-runtime".into(),
                provider_epoch: "new-provider".into(),
            },
            target_execution_profile: binding.execution_profile.clone(),
            provider_conversation_ref: conversation.map(str::to_owned),
            replaced_at_ms: binding.updated_at_ms + 1,
            target_provider_id: None,
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn a_new_timeline_can_start_a_pile_at_a_lower_sequence_in_the_same_session() {
    for restart in [false, true] {
        let (_root, mut state, busy, mut chat) = setup().await;
        let now = crate::now_ms().unwrap();
        let since = now - TWO_HOURS;
        enqueue(&state, &chat, "first", since).await;
        enqueue(&state, &chat, "second", since).await;
        check(&state, &chat, now).await;
        assert_eq!(busy.provider.steered().len(), 1);
        let binding = &chat.binding;
        let session = &binding.interaction_session_id;
        let old = state
            .store
            .read_queued_agent_turns(session, 0)
            .await
            .unwrap();
        let next = replace_chat(&state, binding, Some("another-conversation")).await;
        assert_ne!(next.timeline_epoch, binding.timeline_epoch);
        assert_eq!(&next.interaction_session_id, session);
        chat.binding = next;
        enqueue(&state, &chat, "new", since).await;
        let new = state
            .store
            .read_queued_agent_turns(&chat.binding.interaction_session_id, 0)
            .await
            .unwrap();
        assert_eq!(new.inputs.len(), 1);
        assert!(new.inputs[0].sequence < old.inputs[1].sequence);
        if restart {
            state.compactions = Default::default();
        }
        check(&state, &chat, now).await;
        assert_eq!(busy.provider.steered().len(), 2, "restart={restart}");
        state.compactions = Default::default();
        check(&state, &chat, now).await;
        assert_eq!(busy.provider.steered().len(), 2, "restart={restart}");
    }
}

#[tokio::test]
async fn a_young_refill_forgets_the_settled_pile_even_when_the_drain_was_missed() {
    let (_root, state, busy, chat) = setup().await;
    let id = &chat.binding.agent_id;
    let now = crate::now_ms().unwrap();
    enqueue(&state, &chat, "first", now - TWO_HOURS).await;
    check(&state, &chat, now).await;
    assert!(state.compactions.queue_is_settled(id));
    withdraw(&state, &chat, "first").await;
    enqueue(&state, &chat, "new", now).await;
    check(&state, &chat, now).await;
    assert!(!state.compactions.queue_is_settled(id));
    assert_eq!(busy.provider.steered().len(), 1);
    check(&state, &chat, now + TWO_HOURS).await;
    assert_eq!(busy.provider.steered().len(), 2);
}

async fn waiting(
    state: &ServiceState,
    chat: &ChatConversation,
) -> Vec<dure_app::AgentQueuedInputV1> {
    state
        .store
        .read_queued_agent_turns(&chat.binding.interaction_session_id, 0)
        .await
        .unwrap()
        .inputs
}

async fn before_handover(
    since: i64,
) -> (TempDir, ServiceState, ChatConversation, ChatConversation) {
    let (root, state, _, _) = fixture(vec![]).await;
    let (manager, _) = chat_coordinator(&state).await;
    let (mut chat, _) = chat_agent(&state, "worker", "Worker", "child", "worker-session").await;
    choose(&state, &chat, json!({"agentId": manager.binding.agent_id})).await;
    // Give the carried input a much higher sequence than the next timeline's first few rows.
    let history = (0..50)
        .map(|i| {
            chat.message(
                &format!("old-{i}"),
                AgentTimelineMessageRoleV1::Assistant,
                "Earlier",
            )
        })
        .collect();
    chat.commit(&state, history).await;
    enqueue(&state, &chat, "carried", since).await;
    (root, state, manager, chat)
}

async fn begin_handover(state: &ServiceState, chat: &mut ChatConversation, now: i64) {
    hold_for_handover(state, chat, now).await;
    let next = replace_chat(state, &chat.binding, None).await;
    assert_ne!(next.timeline_epoch, chat.binding.timeline_epoch);
    chat.binding = next;
    chat.sequence = 0;
}

async fn hand_over(state: &ServiceState, chat: &mut ChatConversation, now: i64) {
    begin_handover(state, chat, now).await;
    chat.commit(
        state,
        vec![chat.lifecycle("done", AgentTimelineLifecycleStateV1::TurnCompleted)],
    )
    .await;
    enqueue(state, chat, "current", now - TWO_HOURS).await;
    state
        .store
        .finish_context_action(&chat.binding.agent_id)
        .await
        .unwrap();
    let queue = waiting(state, chat).await;
    assert_eq!(queue.len(), 2);
    assert_eq!(queue[0].client_message_id.as_str(), "current");
    assert_eq!(queue[1].client_message_id.as_str(), "carried");
    assert!(queue[0].sequence < queue[1].sequence);
}

#[tokio::test]
async fn mixed_epochs_extend_a_reported_pile_through_handover_and_partial_drain() {
    for restart in [false, true] {
        let now = crate::now_ms().unwrap();
        let (_root, mut state, manager, mut chat) = before_handover(now - TWO_HOURS - 60_000).await;
        check(&state, &chat, now).await;
        assert_eq!(waiting(&state, &manager).await.len(), 1);
        hand_over(&state, &mut chat, now).await;
        if restart {
            state.compactions = Default::default();
        }
        check(&state, &chat, now).await;
        assert_eq!(
            waiting(&state, &manager).await.len(),
            1,
            "restart={restart}"
        );
        withdraw(&state, &chat, "carried").await;
        check(&state, &chat, now).await;
        assert_eq!(
            waiting(&state, &manager).await.len(),
            1,
            "restart={restart}"
        );
    }
}

#[tokio::test]
async fn mixed_epochs_report_the_turn_since_the_oldest_request_even_when_it_sorts_last() {
    let now = crate::now_ms().unwrap();
    let (_root, state, manager, mut chat) = before_handover(now - TWO_HOURS - 60_000).await;
    hand_over(&state, &mut chat, now).await;
    check(&state, &chat, now).await;
    let notices = waiting(&state, &manager).await;
    assert_eq!(notices.len(), 1);
    assert!(notices[0].preview.starts_with(
        "Worker (worker) has had 2 messages waiting, the oldest for 2 h 1 min. It has finished a turn since the oldest one arrived."
    ));
    withdraw(&state, &chat, "current").await;
    check(&state, &chat, now).await;
    assert_eq!(waiting(&state, &manager).await, notices);
}

#[tokio::test]
async fn mixed_epochs_do_not_suppress_a_fresh_pile_below_the_carried_sequence() {
    let now = crate::now_ms().unwrap();
    let (_root, mut state, manager, mut chat) = before_handover(now - TWO_HOURS - 60_000).await;
    hand_over(&state, &mut chat, now).await;
    let mixed = waiting(&state, &chat).await;
    check(&state, &chat, now).await;
    assert_eq!(waiting(&state, &manager).await.len(), 1);
    withdraw(&state, &chat, "carried").await;
    // The mixed notice is recoverable by the current epoch alone.
    state.compactions = Default::default();
    check(&state, &chat, now).await;
    assert_eq!(waiting(&state, &manager).await.len(), 1);
    withdraw(&state, &chat, "current").await;
    check(&state, &chat, now).await;
    enqueue(&state, &chat, "fresh", now - TWO_HOURS).await;
    let fresh = waiting(&state, &chat).await;
    assert!(mixed[0].sequence < fresh[0].sequence && fresh[0].sequence < mixed[1].sequence);
    state.compactions = Default::default();
    check(&state, &chat, now).await;
    check(&state, &chat, now).await;
    assert_eq!(waiting(&state, &manager).await.len(), 2);
}

#[tokio::test]
async fn handover_first_does_not_suppress_a_fresh_pile_at_a_lower_queue_position() {
    for restart in [false, true] {
        let now = crate::now_ms().unwrap();
        let since = now - TWO_HOURS;
        let (_root, mut state, manager, mut chat) = before_handover(since).await;
        begin_handover(&state, &mut chat, now).await;
        let mut intent = crate::agent_inbox::input_intent(
            &chat.binding,
            "priority".into(),
            "Repeat the answer".into(),
        )
        .unwrap();
        intent.requested_at_ms = since;
        let first = state
            .agent_conversations
            .service()
            .enqueue_turn(
                &intent,
                None,
                AgentQueuedInputRouteV1::First(&dure_app::AgentNoticeV1::lost_answer()),
            )
            .await
            .unwrap();
        state
            .store
            .finish_context_action(&chat.binding.agent_id)
            .await
            .unwrap();
        let mixed = waiting(&state, &chat).await;
        assert_eq!(mixed[0].client_message_id, intent.client_message_id);
        assert_eq!(mixed[0].sequence + 1, mixed[1].sequence);
        assert!(first.timeline_cursor.sequence < mixed[0].sequence);
        check(&state, &chat, now).await;
        assert_eq!(waiting(&state, &manager).await.len(), 1);

        // A drain and refill can reach the worker as one change.
        withdraw(&state, &chat, "priority").await;
        withdraw(&state, &chat, "carried").await;
        assert!(waiting(&state, &chat).await.is_empty());
        enqueue(&state, &chat, "fresh", since).await;
        let fresh = waiting(&state, &chat).await;
        assert!(
            first.timeline_cursor.sequence < fresh[0].sequence
                && fresh[0].sequence < mixed[0].sequence
        );
        if restart {
            state.compactions = Default::default();
        }
        check(&state, &chat, now).await;
        check(&state, &chat, now).await;
        assert_eq!(
            waiting(&state, &manager).await.len(),
            2,
            "restart={restart}"
        );
    }
}

#[tokio::test]
async fn handover_restart_recovers_the_notice_after_the_current_head_drains() {
    let now = crate::now_ms().unwrap();
    let (_root, mut state, manager, mut chat) = before_handover(now - TWO_HOURS - 60_000).await;
    hand_over(&state, &mut chat, now).await;
    check(&state, &chat, now).await;
    let notices = waiting(&state, &manager).await;
    assert_eq!(notices.len(), 1);
    withdraw(&state, &chat, "current").await;
    state.compactions = Default::default();
    check(&state, &chat, now).await;
    assert_eq!(waiting(&state, &manager).await, notices);

    enqueue(&state, &chat, "later", now).await;
    state.compactions = Default::default();
    check(&state, &chat, now).await;
    assert_eq!(waiting(&state, &manager).await, notices);
}

#[tokio::test]
async fn handover_prefers_the_carried_input_when_request_times_tie() {
    let now = crate::now_ms().unwrap();
    let (_root, state, manager, mut chat) = before_handover(now - TWO_HOURS).await;
    hand_over(&state, &mut chat, now).await;
    check(&state, &chat, now).await;
    let notices = waiting(&state, &manager).await;
    assert_eq!(notices.len(), 1);
    assert!(
        notices[0]
            .preview
            .contains("It has finished a turn since the oldest one arrived.")
    );
}

#[tokio::test]
async fn colons_in_agent_and_session_ids_cannot_alias_another_queue_notice() {
    let (_root, state, _, _) = fixture(vec![]).await;
    let (manager, _) = chat_coordinator(&state).await;
    let now = crate::now_ms().unwrap();
    for (agent, session) in [("worker:a", "session"), ("worker", "a:session")] {
        let (chat, _) = chat_agent(&state, agent, "Worker", "child", session).await;
        choose(&state, &chat, json!({"agentId": manager.binding.agent_id})).await;
        enqueue(&state, &chat, "first", now - TWO_HOURS).await;
        check(&state, &chat, now).await;
    }
    let notices = waiting(&state, &manager).await;
    assert_eq!(notices.len(), 2);
    assert_ne!(notices[0].client_message_id, notices[1].client_message_id);
}

#[tokio::test]
async fn a_large_queue_uses_the_last_page_for_restart_and_the_first_for_the_age() {
    let (_root, mut state, busy, chat) = setup().await;
    let now = crate::now_ms().unwrap();
    for i in 0..66 {
        enqueue(&state, &chat, &format!("queued-{i}"), now - TWO_HOURS).await;
    }
    check(&state, &chat, now).await;
    assert!(busy.provider.steered()[0].starts_with(&format!(
        "fix-12 ({}) has had 66 messages waiting",
        chat.binding.agent_id
    )));
    for i in 0..64 {
        withdraw(&state, &chat, &format!("queued-{i}")).await;
    }
    state.compactions = Default::default();
    enqueue(&state, &chat, "additional", now - TWO_HOURS).await;
    check(&state, &chat, now).await;
    assert_eq!(busy.provider.steered().len(), 1);
}

#[tokio::test]
async fn a_refused_steer_waits_once_in_the_managers_queue_even_after_restart() {
    let (_root, mut state, busy, chat) = setup().await;
    busy.provider.refuse_steers("turn_not_running");
    let now = crate::now_ms().unwrap();
    enqueue(&state, &chat, "first", now - TWO_HOURS).await;
    check(&state, &chat, now).await;
    let waiting = busy.queue(&state).await;
    assert_eq!(waiting.len(), 1);
    assert!(
        waiting[0]
            .client_message_id
            .as_str()
            .starts_with("queue-wait-")
    );
    state.compactions = Default::default();
    enqueue(&state, &chat, "second", now - TWO_HOURS).await;
    check(&state, &chat, now).await;
    assert_eq!(busy.queue(&state).await, waiting);
    assert!(busy.provider.inputs().is_empty());
}

async fn choose(state: &ServiceState, chat: &ChatConversation, choice: Value) {
    crate::agent_manager::choose(
        state,
        &json!({"schemaVersion":1, "agentIds":[chat.binding.agent_id], "managerChoice": choice}),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn only_an_explicit_manager_hears_about_an_app_created_agent_and_idle_chat_starts() {
    let (_root, state, _, _) = fixture(vec![]).await;
    let (manager, provider) = chat_coordinator(&state).await;
    let (mut chat, _) = chat_agent(&state, "worker", "Worker", "work", "worker-session").await;
    let now = crate::now_ms().unwrap();
    chat.commit(
        &state,
        vec![chat.lifecycle("earlier", AgentTimelineLifecycleStateV1::TurnCompleted)],
    )
    .await;
    enqueue(&state, &chat, "first", now - TWO_HOURS).await;
    check(&state, &chat, now).await;
    choose(&state, &chat, json!({"topLevel":true})).await;
    check(&state, &chat, now).await;
    assert!(
        !state
            .store
            .has_queued_agent_turns(&manager.binding.interaction_session_id)
            .await
            .unwrap()
    );
    assert!(provider.inputs().is_empty());
    choose(&state, &chat, json!({"agentId":manager.binding.agent_id})).await;
    check(&state, &chat, now).await;
    check(&state, &chat, now).await;
    crate::agent_conversation::continuation::advance(&state, &manager.binding.agent_id, None)
        .await
        .unwrap();
    assert_eq!(provider.inputs().len(), 1);
    assert!(
        provider.inputs()[0].contains("It hasn't finished a turn since the oldest one arrived.")
    );
    assert!(provider.steered().is_empty());
}

#[tokio::test]
async fn a_terminal_inbox_keeps_the_titled_notice_across_restart() {
    let (_root, mut state, _, _) = fixture(vec![]).await;
    prepare_exact_session_run(&state).await;
    let manager = manage_coordinator(&state).await;
    let host = state
        .store
        .agent_checkpoint_binding_authority(&manager)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &host, "ready", "waiting", ("none", None), "1");
    let (chat, _) = chat_agent(&state, "worker", "Worker", "work", "worker-session").await;
    choose(&state, &chat, json!({"agentId":manager})).await;
    let now = crate::now_ms().unwrap();
    for key in ["first", "second"] {
        enqueue(&state, &chat, key, now - TWO_HOURS).await;
        check(&state, &chat, now).await;
        state.compactions = Default::default();
    }
    let db = super::compaction::database(&state).await;
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT json_extract(record_json,'$.common.title'), json_extract(record_json,'$.common.descriptionMarkdown') FROM workflow_interactions WHERE interaction_id GLOB 'message.queue-wait-*'").fetch_all(&db).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, "Dure · Worker");
    assert!(
        rows[0]
            .1
            .starts_with("Worker (worker) has had 1 message waiting for 2 h.")
    );
}

#[tokio::test]
async fn an_unnamed_or_renamed_agent_uses_the_right_title_and_subject() {
    let (_root, state, _, _) = fixture(vec![]).await;
    prepare_exact_session_run(&state).await;
    let manager = manage_coordinator(&state).await;
    let host = state
        .store
        .agent_checkpoint_binding_authority(&manager)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &host, "ready", "waiting", ("none", None), "1");
    let (unnamed, _) = chat_agent(
        &state,
        "worker-id",
        "worker-id",
        "work-1",
        "worker-session-1",
    )
    .await;
    let (renamed, _) =
        chat_agent(&state, "worker-2", "Old Name", "work-2", "worker-session-2").await;
    let db = super::compaction::database(&state).await;
    sqlx::query("UPDATE agents SET given_name = 'New Name' WHERE agent_id = 'worker-2'")
        .execute(&db)
        .await
        .unwrap();
    for chat in [&unnamed, &renamed] {
        choose(&state, chat, json!({"agentId":manager})).await;
        enqueue(&state, chat, "first", crate::now_ms().unwrap() - TWO_HOURS).await;
        check(&state, chat, crate::now_ms().unwrap()).await;
    }
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT json_extract(record_json,'$.common.title'), json_extract(record_json,'$.common.descriptionMarkdown') FROM workflow_interactions WHERE interaction_id GLOB 'message.queue-wait-*' ORDER BY rowid",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0, "Dure · worker-id");
    assert!(
        rows[0]
            .1
            .starts_with("worker-id has had 1 message waiting for 2 h.")
    );
    assert_eq!(rows[1].0, "Dure · New Name");
    assert!(
        rows[1]
            .1
            .starts_with("New Name (worker-2) has had 1 message waiting for 2 h.")
    );
}

#[tokio::test]
async fn an_app_started_terminal_manager_receives_the_notice_in_its_checkpoint_inbox() {
    let (_root, state, _, _) = fixture(vec![]).await;
    prepare_exact_session_run(&state).await;
    let manager = AgentIdV1::new("coordinator-1").unwrap();
    assert!(
        state
            .store
            .agent_runtime_selection(&manager)
            .await
            .unwrap()
            .is_none()
    );
    let host = state
        .store
        .agent_checkpoint_binding_authority(&manager)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &host, "ready", "waiting", ("none", None), "1");
    let (chat, _) = chat_agent(&state, "worker", "Worker", "work", "worker-session").await;
    choose(&state, &chat, json!({"agentId":manager})).await;
    let now = crate::now_ms().unwrap();
    enqueue(&state, &chat, "first", now - TWO_HOURS).await;
    check(&state, &chat, now).await;
    assert!(
        state
            .store
            .last_notice("message.queue-wait-")
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn a_question_or_approval_defers_the_notice_until_answered() {
    for kind in [
        AgentPendingRequestKindV1::Question,
        AgentPendingRequestKindV1::Permission,
    ] {
        let (_root, state, busy, mut chat) = setup().await;
        let now = crate::now_ms().unwrap();
        chat.commit(&state, vec![chat.ask("ask", kind)]).await;
        enqueue(&state, &chat, "first", now - TWO_HOURS).await;
        check(&state, &chat, now).await;
        assert!(busy.provider.steered().is_empty());
        chat.commit(&state, vec![chat.answer("ask")]).await;
        check(&state, &chat, now).await;
        assert_eq!(busy.provider.steered().len(), 1);
    }
}

#[tokio::test]
async fn queued_input_behind_a_login_or_closed_runtime_stays_quiet() {
    let (_root, state, busy, chat) = setup().await;
    let now = crate::now_ms().unwrap();
    enqueue(&state, &chat, "first", now - TWO_HOURS).await;
    assert!(state.agent_conversation_runtimes.keep_login_failure(
        &chat.binding,
        "claude_conversation_credential_unavailable",
        None
    ));
    check(&state, &chat, now).await;
    assert!(busy.provider.steered().is_empty());
    state
        .agent_conversation_runtimes
        .register(chat.binding.clone(), Arc::new(RecordingCommands::default()))
        .unwrap();
    assert!(
        state
            .agent_conversation_runtimes
            .reattach_failure(&chat.binding)
            .is_none()
    );
    chat.stop(&state).await;
    check(&state, &chat, now).await;
    assert!(busy.provider.steered().is_empty());
}

#[tokio::test]
async fn a_chat_manager_left_ended_by_a_backend_restart_receives_one_input() {
    let (_root, state, mut busy, chat) = setup().await;
    busy.end_turn(&state).await;
    let ended = busy.coordinator.session_ended(
        "left",
        json!({
            "reason": crate::agent_conversation_outcome::LEFT_ENDED
        }),
    );
    busy.coordinator.commit(&state, vec![ended]).await;
    let now = crate::now_ms().unwrap();
    enqueue(&state, &chat, "first", now - TWO_HOURS).await;
    check(&state, &chat, now).await;
    check(&state, &chat, now).await;
    let waiting = busy.queue(&state).await;
    assert_eq!(waiting.len(), 1);
    assert!(waiting[0].preview.starts_with(&format!(
        "fix-12 ({}) has had 1 message waiting",
        chat.binding.agent_id
    )));
}

#[tokio::test]
async fn an_exited_manager_is_never_started() {
    let (_root, state, mut busy, chat) = setup().await;
    busy.end_turn(&state).await;
    busy.coordinator
        .commit(
            &state,
            vec![busy.coordinator.session_ended("exited", json!({"code":1}))],
        )
        .await;
    let now = crate::now_ms().unwrap();
    enqueue(&state, &chat, "first", now - TWO_HOURS).await;
    check(&state, &chat, now).await;
    assert!(busy.queue(&state).await.is_empty());
    assert!(busy.provider.inputs().is_empty());
    assert!(busy.provider.steered().is_empty());
}

async fn hold_for_handover(state: &ServiceState, chat: &ChatConversation, now: i64) {
    use dure_app_sqlite::{ContextAction, ContextStep};
    let job = ContextAction {
        agent: chat.binding.agent_id.clone(),
        asked_at_ms: now,
        progress_at_ms: now,
        attempts: 0,
        waiting: true,
        revision: 1,
        conversation: "child".into(),
        chat: Some(chat.binding.interaction_session_id.clone()),
        terminal: None,
        key: "handover".into(),
        compact: false,
        earlier: Default::default(),
        messages: Default::default(),
        step: ContextStep::Waiting,
    };
    state.store.keep_context_action(&job, None).await.unwrap();
}

#[tokio::test]
async fn neither_an_inbox_batch_nor_a_handover_is_a_stuck_queue() {
    let (_root, state, busy, chat) = setup().await;
    let now = crate::now_ms().unwrap();
    let id = &chat.binding.agent_id;
    enqueue(&state, &chat, "first", now - TWO_HOURS).await;
    state.store.put_wake_batch(id, Some(30_000)).await.unwrap();
    check(&state, &chat, now).await;
    assert!(busy.provider.steered().is_empty());
    state.store.put_wake_batch(id, None).await.unwrap();
    hold_for_handover(&state, &chat, now).await;
    check(&state, &chat, now).await;
    assert!(busy.provider.steered().is_empty());
    state.store.finish_context_action(id).await.unwrap();
    check(&state, &chat, now).await;
    assert_eq!(busy.provider.steered().len(), 1);
}

#[tokio::test]
async fn queued_work_does_not_mask_a_limit_or_an_unfinished_recovery() {
    use super::super::child_limit_stop_tests::limited_turn;
    use dure_app::{
        AgentRecoveryStore as _, ProviderRecoveryPolicyPutV1, ProviderRecoveryStore as _,
    };
    let (_root, state, busy, mut chat) = setup().await;
    let now = crate::now_ms().unwrap();
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: chat.binding.provider_id.clone(),
                expected_revision: 0,
                idempotency_key: "continue-after-reset".into(),
                enabled: false,
                accounts: Vec::new(),
                continue_after_reset: true,
                groups: Vec::new(),
                go_on_with: None,
                terminals_go_on_with: None,
            },
            1,
        )
        .await
        .unwrap();
    chat.commit(
        &state,
        limited_turn(&chat, "1", "usage_limit", Some(now + TWO_HOURS)),
    )
    .await;
    enqueue(&state, &chat, "first", now - TWO_HOURS).await;
    check(&state, &chat, now).await;
    assert!(busy.provider.steered().is_empty());
    let attempt = state
        .store
        .prepare_agent_recovery(&chat.binding.agent_id, now, None)
        .await
        .unwrap()
        .unwrap();
    assert!(attempt.stopped().is_none());
    check(&state, &chat, now).await;
    assert!(busy.provider.steered().is_empty());
}

#[tokio::test]
async fn a_chat_parked_for_repair_is_not_a_stuck_queue() {
    let (_root, state, _, _) = fixture(vec![]).await;
    let (id, _, _) = park_structured_credential_transition(&state).await;
    let chat = ChatConversation {
        binding: state
            .store
            .agent_interaction_for_agent(&id)
            .await
            .unwrap()
            .unwrap(),
        sequence: 0,
    };
    let (manager, provider) = chat_agent(&state, "lead", "Lead", "lead-chat", "lead-session").await;
    choose(&state, &chat, json!({"agentId":manager.binding.agent_id})).await;
    let now = crate::now_ms().unwrap();
    enqueue(&state, &chat, "first", now - TWO_HOURS).await;
    check(&state, &chat, now).await;
    assert!(
        !state
            .store
            .has_queued_agent_turns(&manager.binding.interaction_session_id)
            .await
            .unwrap()
    );
    assert!(provider.inputs().is_empty());
}

async fn rest(state: &ServiceState, chat: &ChatConversation, limited: bool) {
    let binding = &chat.binding;
    let source = state
        .store
        .agent_runtime_selection(&binding.agent_id)
        .await
        .unwrap()
        .unwrap();
    let at = source.updated_at_ms + 1;
    let operation_id = OperationIdV1::new("hibernate").unwrap();
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id: operation_id.clone(),
        idempotency_key: "hibernate-key".into(),
        target_execution_profile: source.execution_profile.clone(),
        source,
        source_authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol {
            binding: binding.clone(),
        },
        source_stop_policy: dure_app::AgentRuntimeSourceStopPolicyV1::Preserve,
        provider_conversation_ref: dure_app::AgentProviderConversationPlanV1::from_option(
            binding.provider_conversation_ref.clone(),
        )
        .unwrap(),
        target_interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
        target_launch_selection: None,
        workspace_move: None,
        requested_at_ms: at,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
    };
    let admitted = state
        .store
        .admit_agent_runtime_transition_with_start_folder(
            &intent,
            Some(dure_app::AgentRuntimeDeferredTargetV1::Waiting),
            None,
            limited.then_some(dure_app::AgentRestAfterFailureV1 {
                reason: Some(dure_app::AgentTurnFailureReasonV1::UsageLimit),
            }),
            None,
        )
        .await
        .unwrap();
    let dormant = state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id,
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: at + 1,
        })
        .await
        .unwrap();
    assert!(dormant.is_resting());
}

#[tokio::test]
async fn only_a_wakeable_resting_chat_that_did_not_hit_a_limit_is_overdue() {
    for limited in [false, true] {
        let (_root, mut state, busy, chat) = setup().await;
        rest(&state, &chat, limited).await;
        let now = crate::now_ms().unwrap();
        enqueue(&state, &chat, "first", now - TWO_HOURS).await;
        for available in [false, true] {
            let mut runtimes =
                structured_provider_runtime::StructuredProviderRuntimeRegistry::default();
            runtimes
                .register(
                    chat.binding.provider_id.clone(),
                    Arc::new(CountingStructuredRuntime {
                        supports_new_sessions: available,
                        attach_count: Arc::new(AtomicUsize::new(0)),
                        attach_error: None,
                    }),
                )
                .unwrap();
            state.structured_runtimes = Arc::new(runtimes);
            check(&state, &chat, now).await;
            assert_eq!(
                busy.provider.steered().len(),
                usize::from(available && !limited)
            );
        }
    }
}

#[tokio::test]
async fn transient_terminal_host_errors_retry_after_backoff_without_a_manager_change() {
    use super::super::terminal_inbox_tests::report;
    // A silent Host fails inbox resolution. A healthy but still starting Host
    // fails the subsequent prompt check.
    for (field, value) in [("health", "unreachable"), ("lifecycle", "starting")] {
        let (_root, state, _, prompts) =
            fixture_with_delivery(vec![LaunchOutcome::Succeed], vec![DeliveryOutcome::Succeed])
                .await;
        let (manager, _repo) = spawn_linked_child(&state).await;
        let id = &manager.plan.agent_id;
        let host = state
            .store
            .agent_checkpoint_binding_authority(id)
            .await
            .unwrap()
            .unwrap();
        report(&state, &host, "waiting", ("none", None));
        let path = state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", host.binding.session_id));
        let mut session: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        session[field] = json!(value);
        fs::write(path, session.to_string()).unwrap();
        let (chat, _) = chat_agent(&state, "worker", "Worker", "work", "worker-session").await;
        choose(&state, &chat, json!({"agentId":id})).await;
        let now = crate::now_ms().unwrap() - 300_001;
        enqueue(&state, &chat, "first", now - TWO_HOURS).await;
        check(&state, &chat, now).await;
        report(&state, &host, "waiting", ("none", None));
        check(&state, &chat, now + 1).await;
        assert!(prompts.requests().is_empty());
        state.compactions.retry_actions();
        check(&state, &chat, now + 300_001).await;
        assert_eq!(prompts.requests().len(), 1);
    }
}

#[tokio::test]
async fn a_resting_plain_terminal_without_an_inbox_is_left_asleep() {
    let (_root, mut state, launcher, asleep, _worktree) =
        super::super::runtime_transition_deferred_tests::hibernated_native("sleeping", "codex")
            .await;
    make_fixture_mutation_authority(&mut state);
    let id = &asleep.intent.source.agent_id;
    let target = ChildParent::Agent {
        agent_id: id.clone(),
        session: None,
    };
    assert!(matches!(AgentInbox::waking(&state, &target).await.unwrap(),
        Some(AgentInbox::Resting(resting)) if !resting.has_inbox));
    let (chat, _) = chat_agent(&state, "worker", "Worker", "work", "worker-session").await;
    choose(&state, &chat, json!({"agentId":id})).await;
    let now = crate::now_ms().unwrap();
    enqueue(&state, &chat, "first", now - TWO_HOURS).await;
    check(&state, &chat, now).await;
    assert!(launcher.requests().is_empty());
    assert_eq!(
        state
            .store
            .agent_runtime_transition(&asleep.intent.operation_id)
            .await
            .unwrap()
            .unwrap(),
        asleep
    );
}

#[tokio::test]
async fn a_plain_terminal_retries_a_refusal_but_never_repeats_uncertain_typing() {
    let (_root, state, _, prompts) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![
            DeliveryOutcome::Fail("hmux_input_draft_pending", false),
            DeliveryOutcome::Fail("hmux_write_failed", true),
        ],
    )
    .await;
    let (manager, _repo) = spawn_linked_child(&state).await;
    let id = &manager.plan.agent_id;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(id)
        .await
        .unwrap()
        .unwrap();
    super::super::terminal_inbox_tests::report(&state, &authority, "waiting", ("none", None));
    let (chat, _) = chat_agent(&state, "worker", "Worker", "work", "worker-session").await;
    choose(&state, &chat, json!({"agentId": id})).await;
    let now = crate::now_ms().unwrap() - 300_001;
    enqueue(&state, &chat, "first", now - TWO_HOURS).await;
    check(&state, &chat, now).await;
    check(&state, &chat, now + 1).await;
    assert_eq!(prompts.requests().len(), 1);
    state.compactions.retry_actions();
    check(&state, &chat, now + 300_001).await;
    assert_eq!(prompts.requests().len(), 2);
    assert_eq!(
        prompts.requests()[0].delivery_idempotency_key,
        prompts.requests()[1].delivery_idempotency_key
    );
    enqueue(&state, &chat, "extra", now - TWO_HOURS).await;
    state.compactions.runtime_changed(id);
    check(&state, &chat, now + 600_001).await;
    assert_eq!(prompts.requests().len(), 2);
}

#[tokio::test]
async fn a_busy_requeue_preserves_the_wait_across_a_completed_turn() {
    let (_root, state, busy, mut chat) = setup().await;
    let now = crate::now_ms().unwrap();
    let since = now - TWO_HOURS;
    enqueue(&state, &chat, "first", since).await;
    chat.commit(
        &state,
        vec![chat.lifecycle("done", AgentTimelineLifecycleStateV1::TurnCompleted)],
    )
    .await;
    let session = &chat.binding.interaction_session_id;
    let runtime = &chat.binding.runtime;
    state
        .store
        .prepare_queued_agent_turn_with_admission(session, runtime, since + 1, true, None)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .complete_agent_turn_effect_with_admission(
            &dure_app::AgentCompleteTurnEffectV1 {
                schema_version: 1,
                interaction_session_id: session.clone(),
                runtime: runtime.clone(),
                client_message_id: AgentClientMessageIdV1::new("first").unwrap(),
                state: AgentTurnEffectStateV1::Failed,
                provider_receipt: Some(json!({"errorCode":"cloud_thread_busy"})),
                updated_at_ms: since + 2,
            },
            Some(dure_app::AgentTurnAdmission {
                retry: true,
                rows: Vec::new(),
            }),
        )
        .await
        .unwrap();
    let queue = state
        .store
        .read_queued_agent_turns(session, 0)
        .await
        .unwrap();
    assert_eq!(
        queue.inputs[0].client_message_id.as_str(),
        dure_app::refused_steer_queue_id("first")
    );
    check(&state, &chat, now + 2).await;
    assert_eq!(busy.provider.steered().len(), 1);
    assert!(
        busy.provider.steered()[0].contains("It has finished a turn since the oldest one arrived.")
    );
}

#[tokio::test]
async fn an_earlier_epoch_precedes_even_a_low_completed_sequence() {
    let (_root, state, busy, mut chat) = setup().await;
    let now = crate::now_ms().unwrap();
    enqueue(&state, &chat, "first", now - TWO_HOURS).await;
    let db = super::compaction::database(&state).await;
    sqlx::query("UPDATE agent_queued_turns SET record_json=json_set(record_json, '$.timelineCursor.epoch', 'older', '$.timelineCursor.sequence', 999) WHERE client_message_id='first'")
        .execute(&db).await.unwrap();
    chat.commit(
        &state,
        vec![chat.lifecycle("done", AgentTimelineLifecycleStateV1::TurnCompleted)],
    )
    .await;
    check(&state, &chat, now).await;
    assert!(
        busy.provider.steered()[0].contains("It has finished a turn since the oldest one arrived.")
    );
}

#[tokio::test]
async fn a_resting_chat_manager_gets_one_input_to_wake_for() {
    let (_root, mut state, mut busy, chat) = setup().await;
    busy.end_turn(&state).await;
    rest(&state, &busy.coordinator, false).await;
    let now = crate::now_ms().unwrap();
    enqueue(&state, &chat, "first", now - TWO_HOURS).await;
    check(&state, &chat, now).await;
    state.compactions = Default::default();
    enqueue(&state, &chat, "second", now - TWO_HOURS).await;
    check(&state, &chat, now).await;
    let queued = busy.queue(&state).await;
    assert_eq!(queued.len(), 1);
    assert!(queued[0].preview.starts_with(&format!(
        "fix-12 ({}) has had 1 message waiting",
        chat.binding.agent_id
    )));
}
