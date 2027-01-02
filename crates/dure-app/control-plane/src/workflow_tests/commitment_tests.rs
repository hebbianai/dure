use super::*;

#[tokio::test]
async fn commitments_run_loop_does_not_consume_service_shutdown_signal() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let task = tokio::spawn(crate::commitments::run_loop(Arc::clone(&state)));
    // Give the loop time to settle on `commitments_wakeup.notified().await`.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let accept_wait = state.shutdown.notified();
    tokio::pin!(accept_wait);
    accept_wait.as_mut().enable();
    state.shutdown.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(1), accept_wait)
        .await
        .expect("accept loop must receive state.shutdown.notify_one() without interference");
    task.abort();
    let _ = task.await;
}

#[cfg(unix)]
mod unix_tests {
    use super::super::child_result_delivery_tests::{
        ChatConversation, RecordingCommands, chat_agent,
    };
    use super::super::native_session_lookup_tests::seed_native_owner;
    use super::super::*;
    use dure_app::{
        AgentTimelineLifecycleStateV1, COMMITMENT_CAPABILITY_V1, CommitmentPartyKindV1,
        MAX_OPEN_COMMITMENTS_PER_AGENT_V1, NewCommitmentV1,
    };

    async fn commitment_request(state: &Arc<ServiceState>, operation: &str, body: Value) -> Value {
        request_over_test_connection(Arc::clone(state), operation, COMMITMENT_CAPABILITY_V1, body)
            .await
    }

    struct ChatAgentFixture {
        conversation: ChatConversation,
        provider: Arc<RecordingCommands>,
    }

    async fn chat_agents_fixture(
        agents: &[(&str, &str)],
    ) -> (
        TempDir,
        Arc<ServiceState>,
        BTreeMap<String, ChatAgentFixture>,
    ) {
        let (root, mut state, _, _) = fixture(Vec::new()).await;
        make_fixture_mutation_authority(&mut state);
        let mut chats = BTreeMap::new();
        for (id, display_name) in agents {
            let (conversation, provider) = chat_agent(
                &state,
                id,
                display_name,
                &format!("provider-{id}"),
                &format!("interaction-{id}"),
            )
            .await;
            chats.insert(
                (*id).to_owned(),
                ChatAgentFixture {
                    conversation,
                    provider,
                },
            );
        }
        (root, Arc::new(state), chats)
    }

    async fn drain_delivered(state: &ServiceState, chat: &ChatAgentFixture) -> Vec<String> {
        let _ = state
            .agent_conversations
            .start_queued_turn(&chat.conversation.binding)
            .await;
        let mut all = chat.provider.inputs();
        all.extend(chat.provider.steered());
        all
    }

    #[tokio::test]
    async fn commitments_add_list_show_move_done_and_cancel_over_the_backend_wire() {
        assert!(control_plane_capabilities().contains(&COMMITMENT_CAPABILITY_V1.to_owned()));
        let (_root, state, _chats) =
            chat_agents_fixture(&[("agent-scout", "scout"), ("agent-lead", "lead")]).await;

        // Agent adds a commitment to another agent; counterpart resolves by durable AgentId.
        let first = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "to": "lead",
                "dueAtMs": 2_000_000_000_000i64,
                "text": "Deliver release checklist\r\nwith notes",
                "idempotencyKey": "owe-key-1",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        assert_eq!(first["kind"], BACKEND_RESPONSE_KIND, "{first}");
        assert_eq!(first["result"]["created"], true);
        let first_id = first["result"]["commitment"]["commitmentId"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(first_id.starts_with("owe-"), "{first_id}");
        assert_eq!(first["result"]["commitment"]["owner"], "scout");
        assert_eq!(first["result"]["commitment"]["ownerAgentId"], "agent-scout");
        assert_eq!(first["result"]["commitment"]["counterpart"], "lead");
        assert_eq!(first["result"]["commitment"]["counterpartKind"], "agent");
        assert_eq!(
            first["result"]["commitment"]["counterpartAgentId"],
            "agent-lead"
        );
        assert_eq!(
            first["result"]["commitment"]["text"],
            "Deliver release checklist\nwith notes"
        );

        // Same idempotency key replays safely without creating a second commitment.
        let replay = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "to": "lead",
                "dueAtMs": 2_000_000_000_000i64,
                "text": "Deliver release checklist\nwith notes",
                "idempotencyKey": "owe-key-1",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        assert_eq!(replay["result"]["created"], false);
        assert_eq!(replay["result"]["commitment"]["commitmentId"], first_id);

        // Empty idempotencyKey is rejected instead of silently ignored.
        let empty_key = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "to": "lead",
                "dueAtMs": 2_000_000_000_000i64,
                "text": "Something",
                "idempotencyKey": "   ",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        assert_eq!(empty_key["kind"], BACKEND_ERROR_KIND, "{empty_key}");
        assert_eq!(empty_key["error"]["code"], "backend_request_invalid");

        // --to me inside an agent session resolves to that agent.
        let self_owe = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "to": "me",
                "dueAtMs": 2_500_000_000_000i64,
                "text": "Check nightly logs",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        assert_eq!(self_owe["kind"], BACKEND_RESPONSE_KIND, "{self_owe}");
        assert_eq!(
            self_owe["result"]["commitment"]["counterpartAgentId"],
            "agent-scout"
        );
        assert_eq!(self_owe["result"]["commitment"]["counterpartKind"], "agent");
        let self_id = self_owe["result"]["commitment"]["commitmentId"]
            .as_str()
            .unwrap()
            .to_owned();

        // Earlier commitment to a person sorts ahead of the later ones.
        let second = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "to": "person",
                "dueAtMs": 1_900_000_000_000i64,
                "text": "Send morning report",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        let second_id = second["result"]["commitment"]["commitmentId"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(second["result"]["commitment"]["counterpartKind"], "person");
        assert!(second["result"]["commitment"]["counterpartAgentId"].is_null());

        // Counterpart ("agent-lead") sees commitments owed to it by default.
        let lead_view = commitment_request(
            &state,
            "commitment.list",
            json!({ "schemaVersion": 1, "caller": { "agentId": "agent-lead" } }),
        )
        .await;
        assert_eq!(
            lead_view["result"]["commitments"].as_array().unwrap().len(),
            1
        );
        assert_eq!(
            lead_view["result"]["commitments"][0]["commitmentId"],
            first_id
        );

        // Owner ("agent-scout") sees all three, ordered by dueAtMs ascending.
        let scout_view = commitment_request(
            &state,
            "commitment.list",
            json!({ "schemaVersion": 1, "caller": { "agentId": "agent-scout" } }),
        )
        .await;
        let ids: Vec<&str> = scout_view["result"]["commitments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["commitmentId"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            vec![second_id.as_str(), first_id.as_str(), self_id.as_str()]
        );

        // Show fetches one commitment in full.
        let shown = commitment_request(
            &state,
            "commitment.show",
            json!({ "schemaVersion": 1, "commitmentId": first_id }),
        )
        .await;
        assert_eq!(shown["result"]["commitment"]["commitmentId"], first_id);

        // Move updates dueAtMs and note (by owning agent).
        let moved = commitment_request(
            &state,
            "commitment.move",
            json!({
                "schemaVersion": 1,
                "commitmentId": second_id,
                "dueAtMs": 2_100_000_000_000i64,
                "note": "Waiting on nightly run",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        assert_eq!(moved["result"]["changed"], true);
        assert_eq!(
            moved["result"]["commitment"]["dueAtMs"],
            2_100_000_000_000i64
        );
        assert_eq!(
            moved["result"]["commitment"]["note"],
            "Waiting on nightly run"
        );

        // Done marks first commitment done; cancel marks second and self cancelled.
        let done = commitment_request(
            &state,
            "commitment.done",
            json!({
                "schemaVersion": 1,
                "commitmentId": first_id,
                "note": "Published",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        assert_eq!(done["result"]["commitment"]["status"], "done");
        assert_eq!(done["result"]["commitment"]["note"], "Published");

        // Person (no caller) can also cancel any agent's commitment.
        let cancelled = commitment_request(
            &state,
            "commitment.cancel",
            json!({ "schemaVersion": 1, "commitmentId": second_id, "note": "Superseded" }),
        )
        .await;
        assert_eq!(cancelled["result"]["commitment"]["status"], "cancelled");

        let cancelled_self = commitment_request(
            &state,
            "commitment.cancel",
            json!({
                "schemaVersion": 1,
                "commitmentId": self_id,
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        assert_eq!(
            cancelled_self["result"]["commitment"]["status"],
            "cancelled"
        );

        // Open list is now empty; status=all returns all three closed commitments.
        let open_after = commitment_request(
            &state,
            "commitment.list",
            json!({ "schemaVersion": 1, "all": true }),
        )
        .await;
        assert_eq!(open_after["result"]["commitments"], json!([]));
        let all_after = commitment_request(
            &state,
            "commitment.list",
            json!({ "schemaVersion": 1, "all": true, "status": "all" }),
        )
        .await;
        assert_eq!(
            all_after["result"]["commitments"].as_array().unwrap().len(),
            3
        );
    }

    #[tokio::test]
    async fn agents_cannot_create_or_mutate_commitments_owned_by_another_agent() {
        let (_root, state, _chats) =
            chat_agents_fixture(&[("agent-scout", "scout"), ("agent-lead", "lead")]).await;

        // An agent cannot record a commitment owned by another agent (--by lead).
        let spoofed_add = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "owner": "lead",
                "to": "person",
                "dueAtMs": 2_000_000_000_000i64,
                "text": "Injected reminder",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        assert_eq!(spoofed_add["kind"], BACKEND_ERROR_KIND, "{spoofed_add}");
        assert_eq!(spoofed_add["error"]["code"], "not_the_agent");

        // Record a legitimate commitment owned by agent-lead (by person).
        let legit = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "owner": "lead",
                "to": "person",
                "dueAtMs": 2_000_000_000_000i64,
                "text": "Lead deliverable",
            }),
        )
        .await;
        assert_eq!(legit["kind"], BACKEND_RESPONSE_KIND, "{legit}");
        let id = legit["result"]["commitment"]["commitmentId"]
            .as_str()
            .unwrap()
            .to_owned();

        // agent-scout cannot move, done, or cancel agent-lead's commitment.
        for (op, body) in [
            (
                "commitment.move",
                json!({
                    "schemaVersion": 1,
                    "commitmentId": id,
                    "dueAtMs": 2_100_000_000_000i64,
                    "caller": { "agentId": "agent-scout" },
                }),
            ),
            (
                "commitment.done",
                json!({
                    "schemaVersion": 1,
                    "commitmentId": id,
                    "caller": { "agentId": "agent-scout" },
                }),
            ),
            (
                "commitment.cancel",
                json!({
                    "schemaVersion": 1,
                    "commitmentId": id,
                    "caller": { "agentId": "agent-scout" },
                }),
            ),
        ] {
            let refused = commitment_request(&state, op, body).await;
            assert_eq!(refused["kind"], BACKEND_ERROR_KIND, "{op}: {refused}");
            assert_eq!(refused["error"]["code"], "not_the_agent", "{op}: {refused}");
        }

        // agent-lead CAN complete its own commitment.
        let ok = commitment_request(
            &state,
            "commitment.done",
            json!({
                "schemaVersion": 1,
                "commitmentId": id,
                "caller": { "agentId": "agent-lead" },
            }),
        )
        .await;
        assert_eq!(ok["kind"], BACKEND_RESPONSE_KIND, "{ok}");
        assert_eq!(ok["result"]["commitment"]["status"], "done");
    }

    #[tokio::test]
    async fn gateway_peer_refuses_commitment_writes_with_and_without_caller_claim() {
        let (_root, state, _chats) =
            chat_agents_fixture(&[("agent-scout", "scout"), ("agent-lead", "lead")]).await;

        let created = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "to": "lead",
                "dueAtMs": 2_000_000_000_000i64,
                "text": "Protected promise",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        assert_eq!(created["kind"], BACKEND_RESPONSE_KIND, "{created}");
        let id = created["result"]["commitment"]["commitmentId"]
            .as_str()
            .unwrap()
            .to_owned();

        let own_peer = agent_process::Peer(
            hmux_client::exact_local_process_generation(std::process::id()).unwrap(),
        );

        // add, move, done, and cancel are all refused from an SSH gateway peer,
        // both with a caller claim and without one.
        for with_claim in [false, true] {
            let add_body = if with_claim {
                json!({
                    "schemaVersion": 1,
                    "to": "person",
                    "dueAtMs": 2_000_000_000_000i64,
                    "text": "Gateway injection",
                    "caller": { "agentId": "agent-scout" },
                })
            } else {
                json!({
                    "schemaVersion": 1,
                    "owner": "scout",
                    "to": "person",
                    "dueAtMs": 2_000_000_000_000i64,
                    "text": "Gateway injection without claim",
                })
            };
            let move_body = if with_claim {
                json!({
                    "schemaVersion": 1,
                    "commitmentId": id,
                    "dueAtMs": 2_500_000_000_000i64,
                    "caller": { "agentId": "agent-scout" },
                })
            } else {
                json!({
                    "schemaVersion": 1,
                    "commitmentId": id,
                    "dueAtMs": 2_500_000_000_000i64,
                })
            };
            let close_body = if with_claim {
                json!({
                    "schemaVersion": 1,
                    "commitmentId": id,
                    "caller": { "agentId": "agent-scout" },
                })
            } else {
                json!({
                    "schemaVersion": 1,
                    "commitmentId": id,
                })
            };
            for (op, body) in [
                ("commitment.add", add_body),
                ("commitment.move", move_body),
                ("commitment.done", close_body.clone()),
                ("commitment.cancel", close_body),
            ] {
                let err = crate::commitments::invoke(&state, op, &body, Some(&own_peer), true)
                    .await
                    .expect_err(&format!(
                        "{op} (with_claim={with_claim}) must be refused via gateway"
                    ));
                assert_eq!(
                    err.code, "not_the_agent",
                    "{op} with_claim={with_claim}: {err:?}"
                );
            }
        }

        // Reading (list and show) remains allowed even when relayed via gateway.
        let listed = crate::commitments::invoke(
            &state,
            "commitment.list",
            &json!({ "schemaVersion": 1, "all": true }),
            Some(&own_peer),
            true,
        )
        .await
        .expect("list via gateway should stay allowed");
        assert_eq!(listed["commitments"].as_array().unwrap().len(), 1);
        assert_eq!(listed["commitments"][0]["commitmentId"], id);
        assert_eq!(listed["commitments"][0]["status"], "open");
        assert_eq!(listed["commitments"][0]["dueAtMs"], 2_000_000_000_000i64);

        let shown = crate::commitments::invoke(
            &state,
            "commitment.show",
            &json!({ "schemaVersion": 1, "commitmentId": id }),
            Some(&own_peer),
            true,
        )
        .await
        .expect("show via gateway should stay allowed");
        assert_eq!(shown["commitment"]["commitmentId"], id);
    }

    #[tokio::test]
    async fn open_commitment_limit_per_agent_is_enforced_over_the_wire() {
        let (_root, state, _chats) = chat_agents_fixture(&[("agent-scout", "scout")]).await;

        for i in 0..MAX_OPEN_COMMITMENTS_PER_AGENT_V1 {
            state
                .store
                .add_commitment(
                    &NewCommitmentV1 {
                        commitment_id: format!("owe-lim{i:07x}"),
                        owner: "scout".into(),
                        owner_agent_id: Some(AgentIdV1::new("agent-scout").unwrap()),
                        counterpart: "person".into(),
                        counterpart_kind: CommitmentPartyKindV1::Person,
                        counterpart_agent_id: None,
                        text: format!("Open commitment {i}"),
                        due_at_ms: 2_000_000_000_000i64 + i as i64,
                        idempotency_key: None,
                    },
                    1_000,
                )
                .await
                .unwrap();
        }

        // The 257th open commitment for agent-scout is refused with a clear code.
        let refused = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "to": "person",
                "dueAtMs": 2_000_000_100_000i64,
                "text": "One too many",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        assert_eq!(refused["kind"], BACKEND_ERROR_KIND, "{refused}");
        assert_eq!(refused["error"]["code"], "commitment_open_limit");

        // Completing one commitment frees space for a new one.
        let done = commitment_request(
            &state,
            "commitment.done",
            json!({
                "schemaVersion": 1,
                "commitmentId": "owe-lim0000000",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        assert_eq!(done["kind"], BACKEND_RESPONSE_KIND, "{done}");

        let admitted = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "to": "person",
                "dueAtMs": 2_000_000_100_000i64,
                "text": "Now fits",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        assert_eq!(admitted["kind"], BACKEND_RESPONSE_KIND, "{admitted}");
        assert_eq!(admitted["result"]["created"], true);
    }

    #[tokio::test]
    async fn due_commitments_wake_owner_once_and_rearm_when_moved() {
        let (_root, state, chats) = chat_agents_fixture(&[("agent-scout", "scout")]).await;
        let scout = &chats["agent-scout"];

        let added = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "to": "person",
                "dueAtMs": 5_000,
                "text": "Send 09:00 summary",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        let id = added["result"]["commitment"]["commitmentId"]
            .as_str()
            .unwrap()
            .to_owned();

        // Before due time: no wake delivered, next wake points to 5_000.
        let next = crate::commitments::process_due_once(&state, 4_000).await;
        assert_eq!(next, Some(5_000));
        assert!(drain_delivered(&state, scout).await.is_empty());

        // At due time: queues a wake turn for the idle agent once with commitment details.
        let next = crate::commitments::process_due_once(&state, 5_000).await;
        assert_eq!(next, None);
        let first_delivery = drain_delivered(&state, scout).await;
        assert_eq!(first_delivery.len(), 1);
        assert!(first_delivery[0].contains(&id), "{}", first_delivery[0]);
        assert!(
            first_delivery[0].contains("Send 09:00 summary"),
            "{}",
            first_delivery[0]
        );
        let shown = commitment_request(
            &state,
            "commitment.show",
            json!({ "schemaVersion": 1, "commitmentId": id }),
        )
        .await;
        assert_eq!(shown["result"]["commitment"]["wakeOutcome"], "sent");
        assert_eq!(shown["result"]["commitment"]["wokenForDueAtMs"], 5_000);

        // Running again after already waking sends nothing duplicate.
        assert_eq!(
            crate::commitments::process_due_once(&state, 6_000).await,
            None
        );
        assert_eq!(drain_delivered(&state, scout).await.len(), 1);

        // Moving to a new due time clears wake state and wakes again at the new time.
        let moved = commitment_request(
            &state,
            "commitment.move",
            json!({ "schemaVersion": 1, "commitmentId": id, "dueAtMs": 9_000 }),
        )
        .await;
        assert!(moved["result"]["commitment"]["wokenForDueAtMs"].is_null());
        assert_eq!(
            crate::commitments::process_due_once(&state, 8_000).await,
            Some(9_000)
        );
        assert_eq!(drain_delivered(&state, scout).await.len(), 1);

        assert_eq!(
            crate::commitments::process_due_once(&state, 9_500).await,
            None
        );
        assert_eq!(drain_delivered(&state, scout).await.len(), 2);
    }

    #[tokio::test]
    async fn compaction_reminder_steers_active_turns_without_waking_idle_agents_and_successor_appendix_stays_bounded()
     {
        let (_root, state, mut chats) = chat_agents_fixture(&[("agent-scout", "scout")]).await;
        let scout_id = AgentIdV1::new("agent-scout").unwrap();

        // Without open commitments, successor appendix is None and compaction reminder is a no-op.
        assert!(
            crate::commitments::successor_appendix(&state, &scout_id, 10_000, 1_536)
                .await
                .is_none()
        );
        crate::commitments::remind_after_compaction(&state, &scout_id, "conv-1", 10_000, 10_500)
            .await;
        assert!(
            drain_delivered(&state, &chats["agent-scout"])
                .await
                .is_empty()
        );

        let added = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "to": "person",
                "dueAtMs": 9_000_000_000_000i64,
                "text": "Decision on migration",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        let created_at_ms = added["result"]["commitment"]["createdAtMs"]
            .as_i64()
            .unwrap();
        let id = added["result"]["commitment"]["commitmentId"]
            .as_str()
            .unwrap()
            .to_owned();

        // Successor appendix carries the open commitment and stays within its byte budget.
        let appendix =
            crate::commitments::successor_appendix(&state, &scout_id, created_at_ms + 1_000, 1_536)
                .await
                .expect("open commitments appendix");
        assert!(appendix.contains(&id), "{appendix}");
        assert!(appendix.contains("Decision on migration"), "{appendix}");
        assert!(appendix.len() <= 1_536);

        // A tight budget falls back to the compact one-line summary, and zero fits nothing.
        let compact =
            crate::commitments::successor_appendix(&state, &scout_id, created_at_ms + 1_000, 80)
                .await
                .expect("compact fallback");
        assert!(compact.contains("1 open commitment"), "{compact}");
        assert!(compact.len() <= 80);
        assert!(
            crate::commitments::successor_appendix(&state, &scout_id, created_at_ms + 1_000, 10)
                .await
                .is_none()
        );

        // Compaction before the commitment existed does not remind.
        crate::commitments::remind_after_compaction(
            &state,
            &scout_id,
            "conv-1",
            created_at_ms - 1,
            created_at_ms + 1_000,
        )
        .await;
        assert!(
            drain_delivered(&state, &chats["agent-scout"])
                .await
                .is_empty()
        );

        // While the agent is idle, compaction reminder uses AgentInbox::advise and does NOT start an
        // unprompted turn or queue work.
        let stop_end = created_at_ms + 500;
        crate::commitments::remind_after_compaction(
            &state,
            &scout_id,
            "conv-1",
            stop_end,
            stop_end + 100,
        )
        .await;
        assert!(
            drain_delivered(&state, &chats["agent-scout"])
                .await
                .is_empty()
        );

        // Start an active turn on the Chat agent: because Advice::Wait does not
        // apply a 5-minute backoff, the reminder steers immediately into the active
        // turn once for this compaction stop.
        {
            let scout = chats.get_mut("agent-scout").unwrap();
            let started = scout.conversation.lifecycle(
                "scout-turn-start",
                AgentTimelineLifecycleStateV1::TurnStarted,
            );
            scout.conversation.commit(&state, vec![started]).await;
        }
        crate::commitments::remind_after_compaction(
            &state,
            &scout_id,
            "conv-1",
            stop_end,
            stop_end + 200,
        )
        .await;
        crate::commitments::remind_after_compaction(
            &state,
            &scout_id,
            "conv-1",
            stop_end,
            stop_end + 400_000,
        )
        .await;
        let steered = chats["agent-scout"].provider.steered();
        assert_eq!(steered.len(), 1, "{steered:?}");
        assert!(steered[0].contains(&id), "{}", steered[0]);
        assert!(
            steered[0].contains("Decision on migration"),
            "{}",
            steered[0]
        );
    }

    #[tokio::test]
    async fn unavailable_terminal_agent_keeps_retry_and_does_not_starve_other_agents() {
        let (_root, state, chats) = chat_agents_fixture(&[("agent-scout", "scout")]).await;
        let scout = &chats["agent-scout"];

        // Two app-started terminal agents with checkpoint bindings and no managed selection.
        seed_native_owner(&state, "agent-terminal-1", "sess-term-1", "ws-term-1").await;
        seed_native_owner(&state, "agent-terminal-2", "sess-term-2", "ws-term-2").await;

        // Seed 270 overdue commitments (140 + 130, exceeding MAX_DUE_ITEMS_PER_PASS=256 while
        // staying within the 256-per-agent limit) ahead of one overdue commitment for agent-scout.
        for i in 0..270i64 {
            let owner_id = if i < 140 {
                "agent-terminal-1"
            } else {
                "agent-terminal-2"
            };
            state
                .store
                .add_commitment(
                    &NewCommitmentV1 {
                        commitment_id: format!("owe-term{i:06x}"),
                        owner: owner_id.into(),
                        owner_agent_id: Some(AgentIdV1::new(owner_id).unwrap()),
                        counterpart: "person".into(),
                        counterpart_kind: CommitmentPartyKindV1::Person,
                        counterpart_agent_id: None,
                        text: format!("Terminal item {i}"),
                        due_at_ms: 1_000 + i,
                        idempotency_key: None,
                    },
                    500,
                )
                .await
                .unwrap();
        }
        let scout_added = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "to": "person",
                "dueAtMs": 2_000,
                "text": "Scout wake behind unavailable terminal",
                "caller": { "agentId": "agent-scout" },
            }),
        )
        .await;
        let scout_id = scout_added["result"]["commitment"]["commitmentId"]
            .as_str()
            .unwrap()
            .to_owned();

        // One pass deduplicates unavailable agents, paginates past all 270 stuck rows,
        // and wakes agent-scout in a single pass.
        let next = crate::commitments::process_due_once(&state, 5_000).await;
        assert_eq!(next, Some(5_000 + 60_000));

        // The live Chat agent received its wake despite 270 unavailable rows ahead of it.
        let delivered = drain_delivered(&state, scout).await;
        assert_eq!(delivered.len(), 1, "{delivered:?}");
        assert!(delivered[0].contains(&scout_id), "{}", delivered[0]);

        // A subsequent pass with zero progress schedules LOOK_AGAIN_MS (60s), never 500ms spin.
        let next_idle = crate::commitments::process_due_once(&state, 6_000).await;
        assert_eq!(next_idle, Some(6_000 + 60_000));

        // The app-started terminal agent was NOT falsely settled as agent_gone.
        let terminal_item = commitment_request(
            &state,
            "commitment.show",
            json!({ "schemaVersion": 1, "commitmentId": "owe-term000000" }),
        )
        .await;
        assert!(
            terminal_item["result"]["commitment"]["wakeOutcome"].is_null(),
            "{terminal_item}"
        );
    }

    #[tokio::test]
    async fn mutations_refuse_missing_peer_and_project_slash_name_disambiguates_agents() {
        let (_root, mut state, _, _) = fixture(Vec::new()).await;
        make_fixture_mutation_authority(&mut state);
        for (proj_id, proj_name, ws_id, agent_id) in [
            ("proj-alpha", "Alpha", "ws-alpha", "agent-alpha"),
            ("proj-beta", "Beta", "ws-beta", "agent-beta"),
        ] {
            let project_id = ProjectIdV1::new(proj_id).unwrap();
            let workspace_id = WorkspaceIdV1::new(ws_id).unwrap();
            state
                .store
                .upsert_project(&ProjectRecordV1 {
                    project_id: project_id.clone(),
                    root_path: format!("/work/{proj_id}"),
                    display_name: proj_name.into(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })
                .await
                .unwrap();
            state
                .store
                .upsert_workspace(&WorkspaceRecordV1 {
                    workspace_id: workspace_id.clone(),
                    project_id,
                    root_path: format!("/work/{proj_id}"),
                    base_commit_sha: None,
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })
                .await
                .unwrap();
            state
                .store
                .upsert_agent(&AgentRecordV1 {
                    agent_id: AgentIdV1::new(agent_id).unwrap(),
                    workspace_id,
                    provider_id: ProviderIdV1::new("claude").unwrap(),
                    display_name: "worker".into(),
                    created_at_ms: 2,
                    updated_at_ms: 2,
                })
                .await
                .unwrap();
        }
        let state = Arc::new(state);

        // Every mutating commitment operation fails closed with not_the_agent when peer is None
        // (e.g. persistent connection or exited local client).
        for (op, body) in [
            (
                "commitment.add",
                json!({
                    "schemaVersion": 1,
                    "to": "person",
                    "dueAtMs": 2_000_000_000_000i64,
                    "text": "Unauthenticated write",
                }),
            ),
            (
                "commitment.move",
                json!({
                    "schemaVersion": 1,
                    "commitmentId": "owe-1234567890",
                    "dueAtMs": 2_000_000_000_000i64,
                }),
            ),
            (
                "commitment.done",
                json!({
                    "schemaVersion": 1,
                    "commitmentId": "owe-1234567890",
                }),
            ),
            (
                "commitment.cancel",
                json!({
                    "schemaVersion": 1,
                    "commitmentId": "owe-1234567890",
                }),
            ),
        ] {
            let mut wire = orchestration_backend_request(&state, "no-peer", "", Value::Null);
            wire.operation = op.into();
            wire.expected.required_capabilities = vec![COMMITMENT_CAPABILITY_V1.into()];
            wire.body = body;
            let authority = BackendRequestAuthority {
                backend_id: state.descriptor.backend_id.clone(),
                generation: state.descriptor.generation.clone(),
            };
            let err = dispatch_authorized(&state, authority, &wire, None)
                .await
                .expect_err(&format!("{op} must fail without peer"));
            assert_eq!(err.code, "not_the_agent", "{op}");
        }

        // Disambiguate two agents named "worker" in different projects via "Alpha/worker".
        let ambiguous = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "to": "worker",
                "dueAtMs": 2_000_000_000_000i64,
                "text": "Check build",
            }),
        )
        .await;
        assert_eq!(ambiguous["kind"], BACKEND_ERROR_KIND, "{ambiguous}");
        assert_eq!(ambiguous["error"]["code"], "commitment_multiple_agents");

        let qualified = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "to": "Alpha/worker",
                "dueAtMs": 2_000_000_000_000i64,
                "text": "Check Alpha build",
            }),
        )
        .await;
        assert_eq!(qualified["kind"], BACKEND_RESPONSE_KIND, "{qualified}");
        assert_eq!(
            qualified["result"]["commitment"]["counterpartAgentId"],
            "agent-alpha"
        );
        assert_eq!(
            qualified["result"]["commitment"]["counterpartKind"],
            "agent"
        );
    }

    #[tokio::test]
    async fn ambiguous_agent_name_is_refused_and_gone_owner_settles_wake() {
        let (_root, state, _chats) =
            chat_agents_fixture(&[("agent-alpha", "worker"), ("agent-beta", "worker")]).await;

        let ambiguous = commitment_request(
            &state,
            "commitment.add",
            json!({
                "schemaVersion": 1,
                "to": "worker",
                "dueAtMs": 2_000_000_000_000i64,
                "text": "Send diff",
            }),
        )
        .await;
        assert_eq!(ambiguous["kind"], BACKEND_ERROR_KIND, "{ambiguous}");
        assert_eq!(ambiguous["error"]["code"], "commitment_multiple_agents");

        let ambiguous_list = commitment_request(
            &state,
            "commitment.list",
            json!({
                "schemaVersion": 1,
                "to": "worker",
            }),
        )
        .await;
        assert_eq!(
            ambiguous_list["kind"], BACKEND_ERROR_KIND,
            "{ambiguous_list}"
        );
        assert_eq!(
            ambiguous_list["error"]["code"],
            "commitment_multiple_agents"
        );

        // A commitment owned by a non-existent/unmanaged agent settles wake cleanly as agent_gone.
        state
            .store
            .add_commitment(
                &NewCommitmentV1 {
                    commitment_id: "owe-deadbeef00".into(),
                    owner: "ghost".into(),
                    owner_agent_id: Some(AgentIdV1::new("agent-ghost").unwrap()),
                    counterpart: "person".into(),
                    counterpart_kind: CommitmentPartyKindV1::Person,
                    counterpart_agent_id: None,
                    text: "Old promise".into(),
                    due_at_ms: 1_000,
                    idempotency_key: None,
                },
                500,
            )
            .await
            .unwrap();
        assert_eq!(
            crate::commitments::process_due_once(&state, 2_000).await,
            None
        );
        let shown = commitment_request(
            &state,
            "commitment.show",
            json!({ "schemaVersion": 1, "commitmentId": "owe-deadbeef00" }),
        )
        .await;
        assert_eq!(shown["result"]["commitment"]["wakeOutcome"], "agent_gone");
    }
}

#[cfg(windows)]
mod windows_tests {
    use super::super::*;
    use dure_app::COMMITMENT_CAPABILITY_V1;

    #[tokio::test]
    async fn windows_does_not_advertise_commitments_and_refuses_writes_without_peer() {
        assert!(!control_plane_capabilities().contains(&COMMITMENT_CAPABILITY_V1.to_owned()));
        let (_root, mut state, _, _) = fixture(Vec::new()).await;
        make_fixture_mutation_authority(&mut state);
        for (op, body) in [
            (
                "commitment.add",
                json!({
                    "schemaVersion": 1,
                    "to": "person",
                    "dueAtMs": 2_000_000_000_000i64,
                    "text": "Windows write",
                }),
            ),
            (
                "commitment.move",
                json!({
                    "schemaVersion": 1,
                    "commitmentId": "owe-1234567890",
                    "dueAtMs": 2_000_000_000_000i64,
                }),
            ),
            (
                "commitment.done",
                json!({
                    "schemaVersion": 1,
                    "commitmentId": "owe-1234567890",
                }),
            ),
            (
                "commitment.cancel",
                json!({
                    "schemaVersion": 1,
                    "commitmentId": "owe-1234567890",
                }),
            ),
        ] {
            let err = crate::commitments::invoke(&state, op, &body, None, false)
                .await
                .expect_err(&format!("{op} must fail without peer on Windows"));
            assert_eq!(err.code, "not_the_agent", "{op}");
        }
    }
}
