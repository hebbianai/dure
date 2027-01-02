//! Automatic unread-past-limit alert to sending agents (#5711).

use super::child_result_delivery_tests::{chat_coordinator, parent_message};
use super::native_session_lookup_tests::seed_native_owner;
use super::*;
use crate::interaction_wake::unread_alert::{
    UNREAD_ALERT_THRESHOLD_MS, UnreadAlertTracker, alert_ids, check_due, run_loop,
};
use std::collections::HashMap;

const OPEN: &str = "interaction.message.open.exact-session";

/// Writes an Hmux descriptor for `session` with the given `lifecycle` and `health`.
fn write_descriptor(
    state: &ServiceState,
    session: &WorkflowSessionGenerationV1,
    lifecycle: &str,
    health: &str,
) {
    fs::write(
        state
            .hmux_identity
            .discovery_root
            .join(format!("session-{}.json", session.session_id)),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "session_id": session.session_id,
            "workspace_id": session.workspace_id,
            "session_class": "managed",
            "lifecycle": lifecycle,
            "provider_id": session.provider_id.as_str(),
            "runner_principal": session.runner_principal,
            "runner_instance": session.runner_instance,
            "channel_epoch": session.channel_epoch,
            "host_instance_id": session.host_instance_id,
            "terminal_epoch": session.terminal_epoch,
            "output_seq": "1",
            "health": health,
        }))
        .unwrap(),
    )
    .unwrap();
}

/// Registers a managed live terminal agent with its own Hmux descriptor and
/// orchestration Dispatch inbox, returning `(agent_id, session, context)`.
async fn live_terminal_agent(
    state: &ServiceState,
    agent: &str,
    session_id: &str,
    workspace_id: &str,
) -> (AgentIdV1, WorkflowSessionGenerationV1, Value) {
    seed_native_owner(state, agent, session_id, workspace_id).await;
    let agent_id = AgentIdV1::new(agent).unwrap();
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: agent_id.clone(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    let session = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &authority,
        &ProviderIdV1::new("claude").unwrap(),
    );
    write_descriptor(state, &session, "ready", "healthy");
    let mut run = existing_session_run_body();
    run["session"] = json!(session);
    run["idempotencyKey"] = json!(format!("run-{agent}"));
    let created = invoke_orchestration(state, &format!("create-{agent}"), "run.create", run).await;
    (agent_id, session, created["receipt"]["context"].clone())
}

/// Opens a durable terminal message from `sender_session` to `recipient_session`.
async fn send_message(
    state: &ServiceState,
    recipient_session: &WorkflowSessionGenerationV1,
    recipient_context: &Value,
    sender_session: Option<&WorkflowSessionGenerationV1>,
    interaction_id: &str,
    opened_at_ms: i64,
    extra: Value,
) {
    let mut body = json!({
        "schemaVersion": 1,
        "idempotencyKey": interaction_id,
        "interactionId": interaction_id,
        "session": recipient_session,
        "expectedEndpointRef": recipient_context["endpointFence"]["endpointRef"],
        "title": "Status ping",
        "descriptionMarkdown": "Are you done?",
        "openedAtMs": opened_at_ms,
    });
    if let Some(sender) = sender_session {
        body["sender"] = json!({
            "session": {
                "sessionId": sender.session_id,
                "workspaceId": sender.workspace_id,
            }
        });
    }
    if let Some(map) = extra.as_object() {
        for (k, v) in map {
            if k == "sender"
                && let (Some(target), Some(patch)) = (body["sender"].as_object_mut(), v.as_object())
            {
                for (sk, sv) in patch {
                    target.insert(sk.clone(), sv.clone());
                }
                continue;
            }
            body[k] = v.clone();
        }
    }
    invoke_orchestration(state, interaction_id, OPEN, body).await;
}

/// Records a session binding for a Chat agent's CLI environment while its
/// live runtime selection stays StructuredProtocol.
async fn bind_chat_sender_session(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    session_id: &str,
) -> WorkflowSessionGenerationV1 {
    let session = WorkflowSessionGenerationV1 {
        session_id: session_id.into(),
        workspace_id: "workspace-1".into(),
        provider_id: ProviderIdV1::new("codex").unwrap(),
        runner_principal: "runner".into(),
        runner_instance: "instance".into(),
        channel_epoch: "1".into(),
        host_instance_id: "host".into(),
        terminal_epoch: format!("terminal-{session_id}"),
    };
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&AgentCheckpointBindingAuthorityV1 {
            schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: SessionBindingRecordV1 {
                agent_id: agent_id.clone(),
                runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                session_id: session.session_id.clone(),
                provider_conversation_id: None,
                credential_reference_id: None,
                binding_generation: 1,
                bound_at_ms: 1,
            },
            runtime_workspace_id: session.workspace_id.clone(),
            runner_principal: session.runner_principal.clone(),
            runner_instance: session.runner_instance.clone(),
            channel_epoch: session.channel_epoch.clone(),
            host_instance_id: session.host_instance_id.clone(),
            terminal_epoch: session.terminal_epoch.clone(),
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    session
}

#[tokio::test]
async fn alerts_terminal_sender_once_across_restarts_partial_reads_and_never_loops() {
    let (_root, state, _launcher, _deliverer) = fixture_with_delivery(
        Vec::new(),
        vec![
            DeliveryOutcome::Fail("hmux_input_draft_pending", false),
            DeliveryOutcome::Succeed,
            DeliveryOutcome::Fail("hmux_input_draft_pending", false),
        ],
    )
    .await;
    let (sender_id, sender_session, sender_ctx) =
        live_terminal_agent(&state, "agent-sender", "session-sender", "ws-sender").await;
    let (recipient_id, recipient_session, recipient_ctx) =
        live_terminal_agent(&state, "agent-worker", "session-worker", "ws-worker").await;

    let sent_at = crate::now_ms().unwrap();
    send_message(
        &state,
        &recipient_session,
        &recipient_ctx,
        Some(&sender_session),
        "message.unread-1",
        sent_at,
        json!({}),
    )
    .await;
    let expected_ids = alert_ids(&sender_id, &recipient_id, "message.unread-1");

    // Before the 15m limit, nothing is sent.
    let mut tracker = UnreadAlertTracker::default();
    check_due(
        &state,
        sent_at + UNREAD_ALERT_THRESHOLD_MS - 1_000,
        &mut tracker,
    )
    .await;
    assert!(
        state
            .store
            .orchestration_message_progress(&expected_ids.interaction_id)
            .await
            .unwrap()
            .is_empty()
    );

    // Once 15m elapses, the sender receives one durable alert explaining the wake reason.
    let overdue_at = sent_at + UNREAD_ALERT_THRESHOLD_MS;
    check_due(&state, overdue_at, &mut tracker).await;
    let alert_progress = state
        .store
        .orchestration_message_progress(&expected_ids.interaction_id)
        .await
        .unwrap();
    assert_eq!(alert_progress.len(), 1);
    let alert_record = parent_message(&state, &sender_ctx, &expected_ids.interaction_id).await;
    let body = alert_record["common"]["descriptionMarkdown"]
        .as_str()
        .unwrap();
    assert!(body.contains("agent-worker"), "{body}");
    assert!(body.contains("15m"), "{body}");
    assert!(
        body.contains("wake waiting (hmux_input_draft_pending)"),
        "{body}"
    );
    assert!(body.contains("dure status"), "{body}");
    assert!(body.contains("dure inspect agent-worker"), "{body}");

    // A second unread message arriving + a simulated backend restart (fresh tracker)
    // do not send a second alert for the same pile, and leaving the alert itself
    // unread never triggers a recursive alert-on-alert.
    send_message(
        &state,
        &recipient_session,
        &recipient_ctx,
        Some(&sender_session),
        "message.unread-2",
        sent_at + 60_000,
        json!({ "descriptionMarkdown": "Second ping" }),
    )
    .await;
    let second_ids = alert_ids(&sender_id, &recipient_id, "message.unread-2");
    let mut restarted_tracker = UnreadAlertTracker::default();
    check_due(&state, overdue_at + 20 * 60_000, &mut restarted_tracker).await;
    assert!(
        state
            .store
            .orchestration_message_progress(&second_ids.interaction_id)
            .await
            .unwrap()
            .is_empty()
    );

    // A partial read (limit: 2 covers cursor 1 RunCreated + cursor 2 message.unread-1)
    // leaves message.unread-2 unread in the same pile and must not immediately re-alert.
    invoke_orchestration(
        &state,
        "partial-read-1",
        "events.read",
        json!({
            "schemaVersion": 1,
            "authority": recipient_ctx["target"]["authority"],
            "target": recipient_ctx["target"],
            "participant": recipient_ctx["participant"],
            "deliveryCapability": recipient_ctx["deliveryCapability"],
            "endpointFence": recipient_ctx["endpointFence"],
            "after": 0,
            "limit": 2,
        }),
    )
    .await;
    assert!(
        state
            .store
            .orchestration_message_read("message.unread-1")
            .await
            .unwrap()
    );
    assert!(
        !state
            .store
            .orchestration_message_read("message.unread-2")
            .await
            .unwrap()
    );
    check_due(&state, overdue_at + 21 * 60_000, &mut restarted_tracker).await;
    assert!(
        state
            .store
            .orchestration_message_progress(&second_ids.interaction_id)
            .await
            .unwrap()
            .is_empty()
    );

    let all_piles = state
        .store
        .unread_agent_deliveries(0, overdue_at + 60 * 60_000, 64)
        .await
        .unwrap();
    assert!(
        all_piles
            .iter()
            .all(|row| !row.interaction_id.starts_with("message.unread-alert-")),
        "alerts must never appear as eligible unread agent messages: {all_piles:?}"
    );
}

#[tokio::test]
async fn alerts_for_triggered_unread_wake_and_skips_read_quiet_superseded_child_request_and_self() {
    let (_root, state, _launcher, _deliverer) =
        fixture_with_delivery(Vec::new(), vec![DeliveryOutcome::Succeed; 12]).await;
    let (sender_id, sender_session, sender_ctx) =
        live_terminal_agent(&state, "agent-lead", "session-lead", "ws-lead").await;
    let (worker_a, worker_a_session, worker_a_ctx) =
        live_terminal_agent(&state, "agent-worker-a", "session-wa", "ws-wa").await;
    let (worker_b, worker_b_session, worker_b_ctx) =
        live_terminal_agent(&state, "agent-worker-b", "session-wb", "ws-wb").await;

    let sent_at = crate::now_ms().unwrap();
    // 1. Triggered wake that goes unread -> SHOULD alert.
    send_message(
        &state,
        &worker_a_session,
        &worker_a_ctx,
        Some(&sender_session),
        "message.triggered-unread",
        sent_at,
        json!({}),
    )
    .await;
    // 2. Read message -> MUST NOT alert.
    send_message(
        &state,
        &worker_b_session,
        &worker_b_ctx,
        Some(&sender_session),
        "message.already-read",
        sent_at,
        json!({}),
    )
    .await;
    invoke_orchestration(
        &state,
        "read-worker-b",
        "events.read",
        json!({
            "schemaVersion": 1,
            "authority": worker_b_ctx["target"]["authority"],
            "target": worker_b_ctx["target"],
            "participant": worker_b_ctx["participant"],
            "deliveryCapability": worker_b_ctx["deliveryCapability"],
            "endpointFence": worker_b_ctx["endpointFence"],
            "after": 0,
            "limit": 128,
        }),
    )
    .await;
    // 3. Quiet message -> MUST NOT alert.
    send_message(
        &state,
        &worker_b_session,
        &worker_b_ctx,
        Some(&sender_session),
        "message.quiet-skip",
        sent_at,
        json!({ "wakeUrgency": "quiet" }),
    )
    .await;
    // 4. Child-result attention notice attributed to a child -> MUST NOT alert.
    send_message(
        &state,
        &worker_b_session,
        &worker_b_ctx,
        Some(&sender_session),
        "message.child-result.abc123",
        sent_at,
        json!({ "sender": { "replaceKey": "dure.child-request.run-1" } }),
    )
    .await;
    // 5. Superseded replacement: older message is superseded by newer copy with same replaceKey.
    send_message(
        &state,
        &worker_b_session,
        &worker_b_ctx,
        Some(&sender_session),
        "message.replaced-old",
        sent_at,
        json!({ "sender": { "replaceKey": "progress" }, "descriptionMarkdown": "v1" }),
    )
    .await;
    send_message(
        &state,
        &worker_b_session,
        &worker_b_ctx,
        Some(&sender_session),
        "message.replaced-new",
        sent_at + 10 * 60_000,
        json!({ "sender": { "replaceKey": "progress" }, "descriptionMarkdown": "v2" }),
    )
    .await;
    // 6. Self-send -> MUST NOT alert.
    send_message(
        &state,
        &sender_session,
        &sender_ctx,
        Some(&sender_session),
        "message.self-send",
        sent_at,
        json!({}),
    )
    .await;

    let mut tracker = UnreadAlertTracker::default();
    // At sent_at + 16m, message.replaced-old is superseded (skipped), and
    // message.replaced-new is only 6m old (not overdue yet).
    check_due(
        &state,
        sent_at + UNREAD_ALERT_THRESHOLD_MS + 60_000,
        &mut tracker,
    )
    .await;

    let triggered_alert = alert_ids(&sender_id, &worker_a, "message.triggered-unread");
    let record = parent_message(&state, &sender_ctx, &triggered_alert.interaction_id).await;
    let body = record["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(
        body.contains("wake prompt written"),
        "triggered unread wake should say wake prompt was written: {body}"
    );
    assert!(body.contains("still unread"), "{body}");

    for skipped in [
        alert_ids(&sender_id, &worker_b, "message.already-read"),
        alert_ids(&sender_id, &worker_b, "message.quiet-skip"),
        alert_ids(&sender_id, &worker_b, "message.child-result.abc123"),
        alert_ids(&sender_id, &worker_b, "message.replaced-old"),
        alert_ids(&sender_id, &worker_b, "message.replaced-new"),
        alert_ids(&sender_id, &sender_id, "message.self-send"),
    ] {
        assert!(
            state
                .store
                .orchestration_message_progress(&skipped.interaction_id)
                .await
                .unwrap()
                .is_empty(),
            "unexpected alert {}",
            skipped.interaction_id
        );
    }
}

#[tokio::test]
async fn respects_batch_digest_window_before_and_after_flush_while_urgent_alerts_at_15m() {
    let (_root, state, _launcher, _deliverer) =
        fixture_with_delivery(Vec::new(), vec![DeliveryOutcome::Succeed; 6]).await;
    let (sender_id, sender_session, _sender_ctx) =
        live_terminal_agent(&state, "agent-batch-sender", "session-bs", "ws-bs").await;
    let (recipient_id, recipient_session, recipient_ctx) =
        live_terminal_agent(&state, "agent-batch-recv", "session-br", "ws-br").await;
    let (urgent_recv_id, urgent_recv_session, urgent_recv_ctx) =
        live_terminal_agent(&state, "agent-urgent-recv", "session-ur", "ws-ur").await;
    let batch_ms = 20 * 60_000;
    state
        .store
        .put_wake_batch(&recipient_id, Some(batch_ms))
        .await
        .unwrap();
    state
        .store
        .put_wake_batch(&urgent_recv_id, Some(batch_ms))
        .await
        .unwrap();

    // Open batched message at `now - batch_ms` so that when `retry_queued_wakes`
    // flushes it at real wall clock `now`, `wake.updatedAtMs` equals `batched_sent_at + batch_ms`.
    // Open urgent message at real wall clock `now` so its immediate wake has `wake.updatedAtMs ~= now`.
    let now = crate::now_ms().unwrap();
    let batched_sent_at = now - batch_ms;
    send_message(
        &state,
        &recipient_session,
        &recipient_ctx,
        Some(&sender_session),
        "message.batched-1",
        batched_sent_at,
        json!({}),
    )
    .await;
    send_message(
        &state,
        &urgent_recv_session,
        &urgent_recv_ctx,
        Some(&sender_session),
        "message.urgent-1",
        now,
        json!({ "wakeUrgency": "urgent" }),
    )
    .await;
    let after_send = crate::now_ms().unwrap();
    let batched_alert = alert_ids(&sender_id, &recipient_id, "message.batched-1");
    let urgent_alert = alert_ids(&sender_id, &urgent_recv_id, "message.urgent-1");

    // At batched_sent_at + 15m (before batch digest due): batched does NOT alert.
    let mut tracker = UnreadAlertTracker::default();
    check_due(
        &state,
        batched_sent_at + UNREAD_ALERT_THRESHOLD_MS,
        &mut tracker,
    )
    .await;
    assert!(
        state
            .store
            .orchestration_message_progress(&batched_alert.interaction_id)
            .await
            .unwrap()
            .is_empty()
    );

    // Release the digest at `after_send` (>= batched_sent_at + batch_ms) via
    // retry_queued_wakes, which triggers TriggeredBatch and clears reasonCode.
    // Immediately afterward, the batched message STILL gets its full 15m unread
    // grace period.
    let mut attempted = HashMap::new();
    crate::interaction_wake::retry_queued_wakes(&state, after_send, &mut attempted).await;
    check_due(&state, after_send + 60_000, &mut tracker).await;
    assert!(
        state
            .store
            .orchestration_message_progress(&batched_alert.interaction_id)
            .await
            .unwrap()
            .is_empty(),
        "digest release must not immediately alert before 15m grace elapses"
    );

    // At after_send + 15m + 5s: BOTH the flushed batched message (15m after
    // digest release) AND the urgent message (15m after send, NOT waiting 20m
    // batch_ms) alert once.
    check_due(
        &state,
        after_send + UNREAD_ALERT_THRESHOLD_MS + 5_000,
        &mut tracker,
    )
    .await;
    assert_eq!(
        state
            .store
            .orchestration_message_progress(&batched_alert.interaction_id)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        state
            .store
            .orchestration_message_progress(&urgent_alert.interaction_id)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn alerts_live_chat_sender_and_skips_disconnected_chat_exited_terminal_and_unmanaged() {
    let (_root, state, _launcher, _deliverer) = fixture_with_delivery(
        Vec::new(),
        vec![DeliveryOutcome::Fail("hmux_input_draft_pending", false); 6],
    )
    .await;
    // 1. Live connected Chat sender -> SHOULD alert once.
    let (live_chat, provider) = chat_coordinator(&state).await;
    let live_chat_id = live_chat.binding.agent_id.clone();
    let live_chat_session = bind_chat_sender_session(&state, &live_chat_id, "chat-live-sess").await;

    // 2. Disconnected Stable Chat sender (no live runtime connection registered) -> MUST NOT alert or queue.
    let disc_chat_id = AgentIdV1::new("chat-disconnected").unwrap();
    state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: disc_chat_id.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            display_name: "Disconnected Chat".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let (_, disc_binding) = initialize_structured_source_as(
        &state,
        disc_chat_id.clone(),
        ProviderIdV1::new("codex").unwrap(),
        Some("disc-conv"),
        None,
        AgentExecutionProfileV1::ProviderDefault,
        "disc-interaction",
    )
    .await;
    let disc_chat_session = bind_chat_sender_session(&state, &disc_chat_id, "chat-disc-sess").await;

    // 3. Exited terminal sender -> MUST NOT alert.
    let (exited_id, exited_session, _exited_ctx) =
        live_terminal_agent(&state, "agent-exited", "session-exited", "ws-exited").await;
    write_descriptor(&state, &exited_session, "exited", "exited");

    // 4. Live terminal sender WITHOUT an inbox Dispatch (AgentInbox::Terminal) -> MUST NOT type.
    seed_native_owner(&state, "agent-no-inbox", "session-no-inbox", "ws-no-inbox").await;
    let no_inbox_id = AgentIdV1::new("agent-no-inbox").unwrap();
    state
        .store
        .initialize_agent_runtime_selection(&AgentRuntimeSelectionV1 {
            schema_version: 1,
            agent_id: no_inbox_id.clone(),
            provider_id: ProviderIdV1::new("claude").unwrap(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    let no_inbox_auth = state
        .store
        .agent_checkpoint_binding_authority(&no_inbox_id)
        .await
        .unwrap()
        .unwrap();
    let no_inbox_session = WorkflowSessionGenerationV1::from_checkpoint_authority(
        &no_inbox_auth,
        &ProviderIdV1::new("claude").unwrap(),
    );
    write_descriptor(&state, &no_inbox_session, "ready", "healthy");

    let (recipient_id, recipient_session, recipient_ctx) =
        live_terminal_agent(&state, "agent-recv-chat", "session-rc", "ws-rc").await;

    let sent_at = crate::now_ms().unwrap();
    send_message(
        &state,
        &recipient_session,
        &recipient_ctx,
        Some(&live_chat_session),
        "message.from-live-chat",
        sent_at,
        json!({}),
    )
    .await;
    send_message(
        &state,
        &recipient_session,
        &recipient_ctx,
        Some(&disc_chat_session),
        "message.from-disc-chat",
        sent_at,
        json!({}),
    )
    .await;
    send_message(
        &state,
        &recipient_session,
        &recipient_ctx,
        Some(&exited_session),
        "message.from-exited",
        sent_at,
        json!({}),
    )
    .await;
    send_message(
        &state,
        &recipient_session,
        &recipient_ctx,
        Some(&no_inbox_session),
        "message.from-no-inbox",
        sent_at,
        json!({}),
    )
    .await;

    let mut tracker = UnreadAlertTracker::default();
    check_due(&state, sent_at + UNREAD_ALERT_THRESHOLD_MS, &mut tracker).await;

    // Live Chat sender received the alert in its conversation.
    let live_ids = alert_ids(&live_chat_id, &recipient_id, "message.from-live-chat");
    let kept = state
        .agent_conversations
        .kept(
            &live_chat.binding.interaction_session_id,
            &dure_app::AgentClientMessageIdV1::new(live_ids.input_id.clone()).unwrap(),
        )
        .await
        .unwrap();
    assert!(kept.is_some(), "live Chat sender should receive alert");
    let _ = crate::agent_conversation::continuation::advance(&state, &live_chat_id, None).await;
    let first_inputs = provider.inputs();
    assert_eq!(first_inputs.len(), 1);
    assert!(
        first_inputs[0].contains("agent-recv-chat"),
        "{first_inputs:?}"
    );
    assert!(
        first_inputs[0].contains("wake waiting (hmux_input_draft_pending)"),
        "{first_inputs:?}"
    );

    // Restarted tracker must not re-deliver to the Chat sender.
    let mut restarted = UnreadAlertTracker::default();
    check_due(
        &state,
        sent_at + 2 * UNREAD_ALERT_THRESHOLD_MS,
        &mut restarted,
    )
    .await;
    let _ = crate::agent_conversation::continuation::advance(&state, &live_chat_id, None).await;
    assert_eq!(provider.inputs().len(), 1);

    // Disconnected Chat sender got nothing queued (no relaunch triggered).
    let disc_ids = alert_ids(&disc_chat_id, &recipient_id, "message.from-disc-chat");
    assert!(
        state
            .agent_conversations
            .kept(
                &disc_binding.interaction_session_id,
                &dure_app::AgentClientMessageIdV1::new(disc_ids.input_id).unwrap(),
            )
            .await
            .unwrap()
            .is_none()
    );

    // Exited sender got no inbox alert.
    let exited_ids = alert_ids(&exited_id, &recipient_id, "message.from-exited");
    assert!(
        state
            .store
            .orchestration_message_progress(&exited_ids.interaction_id)
            .await
            .unwrap()
            .is_empty()
    );

    // No-inbox terminal sender got no typed message.
    let no_inbox_ids = alert_ids(&no_inbox_id, &recipient_id, "message.from-no-inbox");
    assert_eq!(
        state.typed_messages.attempt(&no_inbox_ids.input_id),
        crate::agent_inbox::Attempt::Unknown
    );
}

#[tokio::test]
async fn skips_ambiguous_multi_agent_session_history() {
    let (_root, state, _launcher, _deliverer) = fixture_with_delivery(
        Vec::new(),
        vec![DeliveryOutcome::Fail("hmux_input_draft_pending", false)],
    )
    .await;
    let (sender_id, sender_session, _sender_ctx) =
        live_terminal_agent(&state, "agent-ambig-sender", "session-as", "ws-as").await;
    let (recv_a, recv_session, recv_ctx) =
        live_terminal_agent(&state, "agent-ambig-a", "session-shared", "ws-shared").await;
    // Bind a second distinct agent to the same historical (session_id, workspace_id).
    seed_native_owner(&state, "agent-ambig-b", "session-shared", "ws-shared").await;

    let sent_at = crate::now_ms().unwrap();
    send_message(
        &state,
        &recv_session,
        &recv_ctx,
        Some(&sender_session),
        "message.ambig-1",
        sent_at,
        json!({}),
    )
    .await;

    let mut tracker = UnreadAlertTracker::default();
    check_due(&state, sent_at + UNREAD_ALERT_THRESHOLD_MS, &mut tracker).await;
    for recipient in [&recv_a, &AgentIdV1::new("agent-ambig-b").unwrap()] {
        let ids = alert_ids(&sender_id, recipient, "message.ambig-1");
        assert!(
            state
                .store
                .orchestration_message_progress(&ids.interaction_id)
                .await
                .unwrap()
                .is_empty(),
            "ambiguous session history must not emit misattributed alert for {recipient}"
        );
    }
}

#[tokio::test]
async fn run_loop_alerts_only_while_mutation_authority() {
    let (_root, state, _launcher, _deliverer) = fixture_with_delivery(
        Vec::new(),
        vec![DeliveryOutcome::Fail("hmux_input_draft_pending", false)],
    )
    .await;
    assert!(!state.is_mutation_authority());
    let (sender_id, sender_session, _sender_ctx) =
        live_terminal_agent(&state, "agent-loop-sender-noauth", "session-lsn", "ws-lsn").await;
    let (recipient_id, recipient_session, recipient_ctx) =
        live_terminal_agent(&state, "agent-loop-worker-noauth", "session-lwn", "ws-lwn").await;
    let sent_at = crate::now_ms().unwrap() - UNREAD_ALERT_THRESHOLD_MS - 60_000;
    send_message(
        &state,
        &recipient_session,
        &recipient_ctx,
        Some(&sender_session),
        "message.loop-noauth",
        sent_at,
        json!({}),
    )
    .await;
    let noauth_ids = alert_ids(&sender_id, &recipient_id, "message.loop-noauth");
    let state = std::sync::Arc::new(state);
    tokio::select! {
        () = run_loop(std::sync::Arc::clone(&state)) => unreachable!(),
        () = tokio::time::sleep(std::time::Duration::from_millis(50)) => {}
    }
    assert!(
        state
            .store
            .orchestration_message_progress(&noauth_ids.interaction_id)
            .await
            .unwrap()
            .is_empty(),
        "run_loop must stay silent without mutation authority"
    );

    let (_root2, mut auth_state, _launcher2, _deliverer2) = fixture_with_delivery(
        Vec::new(),
        vec![
            DeliveryOutcome::Fail("hmux_input_draft_pending", false),
            DeliveryOutcome::Succeed,
        ],
    )
    .await;
    make_fixture_mutation_authority(&mut auth_state);
    let (auth_sender_id, auth_sender_session, _auth_sender_ctx) =
        live_terminal_agent(&auth_state, "agent-loop-sender", "session-ls", "ws-ls").await;
    let (auth_recipient_id, auth_recipient_session, auth_recipient_ctx) =
        live_terminal_agent(&auth_state, "agent-loop-worker", "session-lw", "ws-lw").await;
    send_message(
        &auth_state,
        &auth_recipient_session,
        &auth_recipient_ctx,
        Some(&auth_sender_session),
        "message.loop-auth",
        sent_at,
        json!({}),
    )
    .await;
    let auth_ids = alert_ids(&auth_sender_id, &auth_recipient_id, "message.loop-auth");
    let auth_state = std::sync::Arc::new(auth_state);
    let delivered = async {
        loop {
            let progress = auth_state
                .store
                .orchestration_message_progress(&auth_ids.interaction_id)
                .await
                .unwrap();
            if progress.iter().any(|item| {
                item.receipt.wake.as_ref().is_some_and(|w| {
                    w.state == agent_orchestration::contract::DeliveryWakeState::Triggered
                })
            }) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        () = run_loop(std::sync::Arc::clone(&auth_state)) => unreachable!(),
        outcome = tokio::time::timeout(std::time::Duration::from_secs(30), delivered) => {
            outcome.expect("run_loop should deliver overdue alert on its first pass");
        }
    }
}

#[tokio::test]
async fn pluralizes_pile_realerts_after_drain_and_excludes_label_only_unattributed_and_withdrawn() {
    let (_root, state, _launcher, _deliverer) =
        fixture_with_delivery(Vec::new(), vec![DeliveryOutcome::Succeed; 10]).await;
    let (sender_id, sender_session, sender_ctx) =
        live_terminal_agent(&state, "agent-pl-sender", "session-ps", "ws-ps").await;
    let (recipient_id, recipient_session, recipient_ctx) =
        live_terminal_agent(&state, "agent-pl-worker", "session-pw", "ws-pw").await;
    state
        .store
        .rename_agent(
            &recipient_id,
            Some(&dure_app::AgentNameInputV1::new("worker-alpha").unwrap()),
            dure_app::AgentNamedByV1::Person,
            false,
        )
        .await
        .unwrap();

    let sent_at = crate::now_ms().unwrap();
    // Two unread local messages from the same sender -> one pluralized alert.
    send_message(
        &state,
        &recipient_session,
        &recipient_ctx,
        Some(&sender_session),
        "message.pl-1",
        sent_at,
        json!({}),
    )
    .await;
    send_message(
        &state,
        &recipient_session,
        &recipient_ctx,
        Some(&sender_session),
        "message.pl-2",
        sent_at + 1_000,
        json!({ "descriptionMarkdown": "Second distinct ping" }),
    )
    .await;
    // Label-only and unattributed messages must never alert.
    send_message(
        &state,
        &recipient_session,
        &recipient_ctx,
        None,
        "message.pl-label",
        sent_at,
        json!({ "sender": { "label": "external-script" } }),
    )
    .await;
    send_message(
        &state,
        &recipient_session,
        &recipient_ctx,
        None,
        "message.pl-unattributed",
        sent_at,
        json!({}),
    )
    .await;
    // Withdrawn message must never alert.
    state
        .store
        .put_wake_batch(&recipient_id, Some(20 * 60_000))
        .await
        .unwrap();
    send_message(
        &state,
        &recipient_session,
        &recipient_ctx,
        Some(&sender_session),
        "message.pl-withdrawn",
        sent_at,
        json!({ "descriptionMarkdown": "Withdrawn ping" }),
    )
    .await;
    assert!(
        state
            .store
            .withdraw_inbox_hold(&recipient_id, "message.pl-withdrawn")
            .await
            .unwrap()
    );
    state
        .store
        .put_wake_batch(&recipient_id, None)
        .await
        .unwrap();

    let mut tracker = UnreadAlertTracker::default();
    let overdue_at = sent_at + UNREAD_ALERT_THRESHOLD_MS + 2_000;
    check_due(&state, overdue_at, &mut tracker).await;

    let first_alert = alert_ids(&sender_id, &recipient_id, "message.pl-1");
    let record = parent_message(&state, &sender_ctx, &first_alert.interaction_id).await;
    assert_eq!(
        record["common"]["title"],
        "Dure · unread messages to worker-alpha"
    );
    let body = record["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(
        body.contains("2 of your messages to worker-alpha (agent-pl-worker)"),
        "{body}"
    );
    assert!(body.contains("while these messages stay unread"), "{body}");
    for skipped in [
        "message.pl-label",
        "message.pl-unattributed",
        "message.pl-withdrawn",
    ] {
        let skipped_ids = alert_ids(&sender_id, &recipient_id, skipped);
        assert!(
            state
                .store
                .orchestration_message_progress(&skipped_ids.interaction_id)
                .await
                .unwrap()
                .is_empty(),
            "{skipped} must not produce an alert"
        );
    }

    // Drain the pile by reading all unread messages, run one clean check to
    // reset tracker state, then open a fresh unread message and verify it
    // alerts once overdue.
    invoke_orchestration(
        &state,
        "read-pl-drain",
        "events.read",
        json!({
            "schemaVersion": 1,
            "authority": recipient_ctx["target"]["authority"],
            "target": recipient_ctx["target"],
            "participant": recipient_ctx["participant"],
            "deliveryCapability": recipient_ctx["deliveryCapability"],
            "endpointFence": recipient_ctx["endpointFence"],
            "after": 0,
            "limit": 128,
        }),
    )
    .await;
    check_due(&state, overdue_at + 60_000, &mut tracker).await;

    let fresh_at = overdue_at + 120_000;
    send_message(
        &state,
        &recipient_session,
        &recipient_ctx,
        Some(&sender_session),
        "message.pl-3",
        fresh_at,
        json!({ "descriptionMarkdown": "Fresh ping after drain" }),
    )
    .await;
    check_due(&state, fresh_at + UNREAD_ALERT_THRESHOLD_MS, &mut tracker).await;
    let third_alert = alert_ids(&sender_id, &recipient_id, "message.pl-3");
    assert_eq!(
        state
            .store
            .orchestration_message_progress(&third_alert.interaction_id)
            .await
            .unwrap()
            .len(),
        1,
        "a new unread pile after draining must alert again"
    );
}
