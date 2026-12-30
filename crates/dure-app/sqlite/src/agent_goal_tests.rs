use super::*;
use dure_app::{
    AgentCompleteTurnEffectV1, AgentGoalPutRequestV1, AgentGoalStatusV1, AgentGoalStore,
    AgentGoalTurnRequestV1, AgentGoalWriter,
};

#[path = "agent_person_input_tests.rs"]
mod person_inputs;

#[tokio::test]
async fn interrupted_history_check_preserves_an_active_goals_verified_history() {
    for gap in [false, true] {
        let root = TempDir::new().unwrap();
        let path = root.path().join("goal.sqlite");
        let store = provision(&path).await;
        super::history_settle::seed_large_history(&store).await;
        store
            .put_agent_goal(&goal_request(), AgentGoalWriter::Person, 140)
            .await
            .unwrap();
        let held = store.history_batches.acquire_many(2).await.unwrap();
        if gap {
            let boundary =
                super::history_settle::boundary(dure_app::PROVIDER_HISTORY_TRUNCATED_BOUNDARY_V1);
            store
                .apply_agent_provider_event(&provider_event(10, vec![boundary]))
                .await
                .unwrap();
        }
        let (done, published) = tokio::sync::oneshot::channel();
        store
            .apply_agent_provider_event_observed(
                &provider_event(
                    if gap { 11 } else { 10 },
                    vec![super::history_settle::settle()],
                ),
                Some(Box::new(move |_| done.send(()).unwrap())),
            )
            .await
            .unwrap();
        let next = continuation(&store, 1, "automatic").await;
        assert!(
            store
                .prepare_agent_goal_turn(&next)
                .await
                .unwrap()
                .is_none()
        );
        store.close().await;
        drop(held);
        assert!(published.await.is_err());
        let reopened = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(tail(&reopened).await.binding.history_complete, !gap);
        assert_eq!(
            reopened
                .prepare_agent_goal_turn(&next)
                .await
                .unwrap()
                .is_some_and(|r| r.newly_prepared),
            !gap
        );
    }
}

#[tokio::test]
async fn accepted_human_queue_precedes_an_automatic_goal_turn() {
    use dure_app::AgentQueuedTurnStore;
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("store.sqlite")).await;
    store
        .put_agent_goal(&goal_request(), AgentGoalWriter::Person, 101)
        .await
        .unwrap();
    store.enqueue_agent_turn(&start_turn(), None).await.unwrap();
    let next = continuation(&store, 1, "automatic").await;
    assert!(
        store
            .prepare_agent_goal_turn(&next)
            .await
            .unwrap()
            .is_none()
    );
    assert!(tail(&store).await.active_turn.is_none());
    assert_eq!(tail(&store).await.queued_inputs.inputs.len(), 1);
}
pub(super) fn goal_request() -> AgentGoalPutRequestV1 {
    AgentGoalPutRequestV1 {
        schema_version: 1,
        agent_id: interaction_binding().agent_id,
        expected_revision: 0,
        idempotency_key: "start-goal".into(),
        objective: "Finish the reader's task, including useful follow-up work.".into(),
        status: AgentGoalStatusV1::Active,
        detail: None,
    }
}

pub(super) async fn continuation(
    store: &SqliteDomainStore,
    revision: u64,
    turn: &str,
) -> AgentGoalTurnRequestV1 {
    let page = tail(store).await;
    AgentGoalTurnRequestV1 {
        agent_id: page.binding.agent_id,
        goal_revision: revision,
        expected_cursor: page.final_cursor,
        intent: AgentStartTurnIntentV1 {
            turn_id: AgentTurnIdV1::new(turn).unwrap(),
            client_message_id: AgentClientMessageIdV1::new(format!("input-{turn}")).unwrap(),
            ..start_turn()
        },
    }
}

fn finish(
    turn: &str,
    sequence: i64,
    state: AgentTimelineLifecycleStateV1,
) -> AgentProviderEventCommitV1 {
    provider_event(
        sequence,
        vec![AgentTimelineMutationV1::Append {
            item: AgentTimelineItemDraftV1 {
                item_id: AgentTimelineItemIdV1::new(format!("finished-{turn}")).unwrap(),
                turn_id: Some(AgentTurnIdV1::new(turn).unwrap()),
                client_message_id: Some(
                    AgentClientMessageIdV1::new(format!("input-{turn}")).unwrap(),
                ),
                provider_message_id: None,
                body: AgentTimelineItemBodyV1::Lifecycle {
                    state,
                    detail: None,
                },
                created_at_ms: 120 + sequence,
            },
        }],
    )
}

#[tokio::test]
async fn successful_segments_continue_once_and_keep_generated_input_distinct_from_people() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("store.sqlite")).await;
    let first = continuation(&store, 1, "first").await;
    assert!(
        store
            .prepare_agent_goal_turn(&first)
            .await
            .unwrap()
            .is_none(),
        "ordinary work has no implicit goal"
    );
    let goal = store
        .put_agent_goal(&goal_request(), AgentGoalWriter::Person, 110)
        .await
        .unwrap();
    let (left, right) = tokio::join!(
        store.prepare_agent_goal_turn(&first),
        store.prepare_agent_goal_turn(&first)
    );
    assert_eq!(
        usize::from(left.unwrap().is_some()) + usize::from(right.unwrap().is_some()),
        1
    );
    let page = tail(&store).await;
    assert_eq!(page.active_turn.unwrap().turn_id.as_str(), "first");
    assert!(page.rows.iter().any(|row| matches!(&row.item.body,
        AgentTimelineItemBodyV1::GoalContinuation { objective, goal_revision } if objective == &goal.objective && *goal_revision == 1)));
    assert!(!page.rows.iter().any(|row| matches!(
        &row.item.body,
        AgentTimelineItemBodyV1::Message {
            role: dure_app::AgentTimelineMessageRoleV1::User,
            ..
        }
    )));
    // A prepared action whose acceptance is unknown remains the same active
    // turn after restart; the goal loop cannot prepare a replacement action.
    store.close().await;
    let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    assert!(
        store
            .prepare_agent_goal_turn(&continuation(&store, 1, "too-early").await)
            .await
            .unwrap()
            .is_none()
    );
    store
        .apply_agent_provider_event(&finish(
            "first",
            1,
            AgentTimelineLifecycleStateV1::TurnCompleted,
        ))
        .await
        .unwrap();
    let next = continuation(&store, 1, "second").await;
    assert!(
        store
            .prepare_agent_goal_turn(&next)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .prepare_agent_goal_turn(&next)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn changed_directions_and_human_input_win_before_a_continuation_claim() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("store.sqlite")).await;
    let original = goal_request();
    store
        .put_agent_goal(&original, AgentGoalWriter::Person, 110)
        .await
        .unwrap();
    let pending = continuation(&store, 1, "old-direction").await;
    let changed = AgentGoalPutRequestV1 {
        expected_revision: 1,
        idempotency_key: "new-direction".into(),
        objective: "Use the team's revised direction".into(),
        ..original.clone()
    };
    let goal = store
        .put_agent_goal(&changed, AgentGoalWriter::Person, 111)
        .await
        .unwrap();
    assert!(
        store
            .prepare_agent_goal_turn(&pending)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .put_agent_goal(
                &AgentGoalPutRequestV1 {
                    idempotency_key: "stale-completion".into(),
                    status: AgentGoalStatusV1::Complete,
                    ..changed.clone()
                },
                AgentGoalWriter::Person,
                112
            )
            .await
            .is_err()
    );
    assert_eq!(
        store
            .put_agent_goal(&original, AgentGoalWriter::Person, 113)
            .await
            .unwrap()
            .revision,
        1,
        "replay returns its historical receipt"
    );
    assert_eq!(
        store.agent_goal(&original.agent_id).await.unwrap().unwrap(),
        goal,
        "replay does not replace newer intent"
    );
    let racing = continuation(&store, 2, "racing-input").await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    assert!(
        store
            .prepare_agent_goal_turn(&racing)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        tail(&store).await.active_turn.unwrap().turn_id.as_str(),
        "turn-1"
    );
}

#[tokio::test]
async fn canceling_a_waiting_goal_write_does_not_poison_the_next_goal_write() {
    use sqlx::Connection;
    let root = TempDir::new().unwrap();
    let file = root.path().join("store.sqlite");
    let original = provision(&file).await;
    original.close().await;
    // One pre-opened connection makes the canceled BEGIN and its successor use
    // the same SQLite worker. No provider timing or sleep controls the result.
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .test_before_acquire(false)
        .connect_with(crate::schema::writable_connect_options(&file))
        .await
        .unwrap();
    assert_eq!(pool.num_idle(), 1);
    let store = SqliteDomainStore { pool, ..original };
    let mut writer =
        sqlx::SqliteConnection::connect_with(&crate::schema::writable_connect_options(&file))
            .await
            .unwrap();
    let lock = writer.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let request = goal_request();
    let mut mutation = store.put_agent_goal(&request, AgentGoalWriter::Person, 110);
    tokio::select! {
        biased;
        result = &mut mutation => panic!("the other writer holds the transaction: {result:?}"),
        _ = async {
            while store.pool.num_idle() != 0 { tokio::task::yield_now().await; }
        } => {}
    }
    drop(mutation);
    lock.commit().await.unwrap();
    let next = AgentGoalPutRequestV1 {
        idempotency_key: "after-cancellation".into(),
        ..request
    };
    let result = store
        .put_agent_goal(&next, AgentGoalWriter::Person, 120)
        .await;
    assert!(
        result.is_ok(),
        "the canceled write left the pooled connection inside a transaction: {result:?}"
    );
    assert_eq!(result.unwrap().revision, 1);
}

/// What a goal segment's provider reports before its turn completes: a
/// request a person answered with a decision, and a tool call with its state,
/// name and output.
#[derive(Clone, Default)]
struct Segment<'a> {
    answered: Option<(AgentPendingRequestKindV1, &'a str)>,
    tool: Option<(dure_app::AgentTimelineToolStateV1, &'a str, &'a str)>,
}

/// A store holding an active goal whose first continuation, the turn
/// `segment`, is running.
async fn goal_segment_running(file: &std::path::Path) -> SqliteDomainStore {
    let store = provision(file).await;
    store
        .put_agent_goal(&goal_request(), AgentGoalWriter::Person, 110)
        .await
        .unwrap();
    store
        .prepare_agent_goal_turn(&continuation(&store, 1, "segment").await)
        .await
        .unwrap()
        .unwrap();
    store
}

/// The provider asks a person about a tool call in the turn `segment` (its
/// event `sequence`), and Dure delivers the person's `decision`.
async fn answer_in_segment(
    store: &SqliteDomainStore,
    sequence: i64,
    kind: AgentPendingRequestKindV1,
    decision: &str,
) {
    answer_in_turn(store, "segment", sequence, kind, decision).await;
}

/// [`answer_in_segment`] in the turn `turn`, whose input is `input-{turn}`.
async fn answer_in_turn(
    store: &SqliteDomainStore,
    turn: &str,
    sequence: i64,
    kind: AgentPendingRequestKindV1,
    decision: &str,
) {
    let client_message_id = AgentClientMessageIdV1::new(format!("input-{turn}")).unwrap();
    let request = AgentPendingRequestDraftV1 {
        kind,
        turn_id: Some(AgentTurnIdV1::new(turn).unwrap()),
        client_message_id: client_message_id.clone(),
        payload: json!({ "toolName": "Bash", "input": {"command": "touch qa-file"} }),
        ..pending_request()
    };
    store
        .apply_agent_provider_event(&provider_event(
            sequence,
            vec![AgentTimelineMutationV1::PutPending { request }],
        ))
        .await
        .unwrap();
    let intent = AgentPendingAnswerIntentV1 {
        client_message_id,
        answer: json!({ "decision": decision }),
        ..pending_answer_intent("permission-1", "person-answer", 130)
    };
    store.prepare_agent_pending_answer(&intent).await.unwrap();
    store
        .complete_agent_pending_answer(&AgentCompletePendingAnswerV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            idempotency_key: intent.idempotency_key,
            state: AgentPendingAnswerStateV1::Succeeded,
            provider_receipt: Some(json!({ "delivered": true })),
            updated_at_ms: 131,
        })
        .await
        .unwrap();
}

/// The result of the tool call in the turn `segment`.
fn segment_tool(
    state: dure_app::AgentTimelineToolStateV1,
    name: &str,
    output: &str,
) -> AgentTimelineMutationV1 {
    AgentTimelineMutationV1::Append {
        item: AgentTimelineItemDraftV1 {
            item_id: AgentTimelineItemIdV1::new("segment-tool").unwrap(),
            turn_id: Some(AgentTurnIdV1::new("segment").unwrap()),
            client_message_id: Some(AgentClientMessageIdV1::new("input-segment").unwrap()),
            provider_message_id: None,
            body: AgentTimelineItemBodyV1::Tool {
                tool_call_id: "segment-call".into(),
                name: name.into(),
                state,
                input: Some(json!({"command": "touch qa-file"})),
                output: Some(json!(output)),
            },
            created_at_ms: 125,
        },
    }
}

/// Runs one goal segment that completes after `segment`'s rows, reopens the
/// store and asks for the next continuation. Returns the reopened store and
/// whether that continuation started.
async fn after_completed_segment(
    root: &TempDir,
    segment: Segment<'_>,
) -> (SqliteDomainStore, bool) {
    let file = root.path().join("store.sqlite");
    let store = goal_segment_running(&file).await;
    let mut sequence = 1;
    if let Some((kind, decision)) = segment.answered {
        answer_in_segment(&store, sequence, kind, decision).await;
        sequence += 1;
    }
    let mut event = finish(
        "segment",
        sequence,
        AgentTimelineLifecycleStateV1::TurnCompleted,
    );
    if let Some((state, name, output)) = segment.tool {
        event.mutations.insert(0, segment_tool(state, name, output));
    }
    store.apply_agent_provider_event(&event).await.unwrap();
    store.close().await;
    let store = SqliteDomainStore::open(&file).await.unwrap();
    let started = store
        .prepare_agent_goal_turn(&continuation(&store, 1, "next").await)
        .await
        .unwrap()
        .is_some();
    (store, started)
}

#[tokio::test]
async fn a_deny_is_found_after_the_failed_tool_result_lands_in_the_same_turn() {
    // The order a provider reports a denied call in: the person's answer,
    // then the call's failed result, and, after the model replies to it, the
    // end of the turn. A goal step can read between any of them.
    let root = TempDir::new().unwrap();
    let store = goal_segment_running(&root.path().join("store.sqlite")).await;
    answer_in_segment(&store, 1, AgentPendingRequestKindV1::Permission, "deny").await;
    store
        .apply_agent_provider_event(&provider_event(
            2,
            vec![segment_tool(
                dure_app::AgentTimelineToolStateV1::Failed,
                "Bash",
                "Error: Denied by user",
            )],
        ))
        .await
        .unwrap();
    let order: Vec<_> = tail(&store)
        .await
        .rows
        .iter()
        .filter_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::PendingAnswer { .. } => Some("answer"),
            AgentTimelineItemBodyV1::Tool { .. } => Some("tool"),
            _ => None,
        })
        .collect();
    assert_eq!(
        order,
        ["answer", "tool"],
        "the failed result is the newer row"
    );
    let original = goal_request();
    for (turn, completed) in [("while-running", false), ("after-end", true)] {
        if completed {
            store
                .apply_agent_provider_event(&finish(
                    "segment",
                    3,
                    AgentTimelineLifecycleStateV1::TurnCompleted,
                ))
                .await
                .unwrap();
        }
        assert!(
            store
                .prepare_agent_goal_turn(&continuation(&store, 1, turn).await)
                .await
                .unwrap()
                .is_none()
        );
        let goal = store.agent_goal(&original.agent_id).await.unwrap().unwrap();
        assert_eq!(goal.status, AgentGoalStatusV1::Paused, "{turn}");
        assert_eq!(goal.detail.as_deref(), Some("permission_declined"));
        assert_eq!(goal.revision, 2, "the goal stops once");
    }
}

#[tokio::test]
async fn a_failed_tool_inside_a_completed_turn_lets_the_goal_continue() {
    for segment in [
        // A shell command that exited non-zero, as Codex names the call.
        Segment {
            tool: Some((
                dure_app::AgentTimelineToolStateV1::Failed,
                "commandExecution",
                "exit code 1",
            )),
            ..Segment::default()
        },
        // A person allowed the call, and it then failed.
        Segment {
            answered: Some((AgentPendingRequestKindV1::Permission, "allow")),
            tool: Some((
                dure_app::AgentTimelineToolStateV1::Failed,
                "Bash",
                "Error: Exit code 1",
            )),
        },
    ] {
        let root = TempDir::new().unwrap();
        let (store, started) = after_completed_segment(&root, segment).await;
        assert!(started, "the agent assesses a failed tool's result itself");
        let goal = store
            .agent_goal(&goal_request().agent_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(goal.status, AgentGoalStatusV1::Active);
        assert_eq!(goal.detail, None);
    }
}

#[tokio::test]
async fn a_canceled_tool_or_a_declined_request_pauses_the_goal_until_resumed() {
    let at_limit = "한".repeat(128);
    let past_limit = "한".repeat(129);
    let at_limit_detail = format!("tool_canceled: {at_limit}");
    let clipped = format!("tool_canceled: {at_limit}…");
    let canceled = |name| Segment {
        tool: Some((
            dure_app::AgentTimelineToolStateV1::Canceled,
            name,
            "declined",
        )),
        ..Segment::default()
    };
    for (segment, detail) in [
        // A call Codex reports declined; the detail names the kind of call,
        // never its command.
        (
            canceled("commandExecution"),
            "tool_canceled: commandExecution",
        ),
        // A name is clipped by characters, and only past the limit.
        (canceled(at_limit.as_str()), at_limit_detail.as_str()),
        (canceled(past_limit.as_str()), clipped.as_str()),
        // A person denied the call. The provider reports an ordinary failed
        // tool (Claude's error result "Denied by user"); the answer Dure
        // delivered is the person's "no".
        (
            Segment {
                answered: Some((AgentPendingRequestKindV1::Permission, "deny")),
                tool: Some((
                    dure_app::AgentTimelineToolStateV1::Failed,
                    "Bash",
                    "Error: Denied by user",
                )),
            },
            "permission_declined",
        ),
        // Codex's order: the person's deny, then the command it reports
        // declined. The newest stopping row, the tool, names the stop.
        (
            Segment {
                answered: Some((AgentPendingRequestKindV1::Permission, "deny")),
                tool: Some((
                    dure_app::AgentTimelineToolStateV1::Canceled,
                    "commandExecution",
                    "declined",
                )),
            },
            "tool_canceled: commandExecution",
        ),
        // A prompt tied to no tool call, or a question the person declined.
        (
            Segment {
                answered: Some((AgentPendingRequestKindV1::Question, "deny")),
                ..Segment::default()
            },
            "question_declined",
        ),
    ] {
        let root = TempDir::new().unwrap();
        let (store, started) = after_completed_segment(&root, segment).await;
        assert!(!started, "a completed turn must not hide a person's no");
        let original = goal_request();
        let stopped = store.agent_goal(&original.agent_id).await.unwrap().unwrap();
        assert_eq!(stopped.status, AgentGoalStatusV1::Paused);
        assert_eq!(
            stopped.detail.as_deref(),
            Some(detail),
            "the goal names the kind of stop and no tool input"
        );
        let resumed = store
            .put_agent_goal(
                &AgentGoalPutRequestV1 {
                    expected_revision: stopped.revision,
                    idempotency_key: "explicit-resume".into(),
                    ..original
                },
                AgentGoalWriter::Person,
                140,
            )
            .await
            .unwrap();
        assert!(
            store
                .prepare_agent_goal_turn(&continuation(&store, resumed.revision, "resumed").await)
                .await
                .unwrap()
                .is_some()
        );
    }
}

/// `writer` sets the goal `status` at `revision`, saying in its detail what
/// it would retry, command and all.
async fn put_goal_as(
    store: &SqliteDomainStore,
    writer: AgentGoalWriter,
    revision: u64,
    status: AgentGoalStatusV1,
) -> dure_app::AgentGoalRecordV1 {
    store
        .put_agent_goal(
            &AgentGoalPutRequestV1 {
                expected_revision: revision,
                idempotency_key: format!("{writer:?}-{revision}"),
                status,
                detail: Some("Retrying touch qa-file".into()),
                ..goal_request()
            },
            writer,
            140,
        )
        .await
        .unwrap()
}

/// A new message no client marked as the person's, delivered as the turn
/// `person`, and its end.
async fn person_message(store: &SqliteDomainStore, sequence: i64) {
    store
        .record_agent_turn_intent(
            &AgentStartTurnIntentV1 {
                turn_id: AgentTurnIdV1::new("person").unwrap(),
                client_message_id: AgentClientMessageIdV1::new("input-person").unwrap(),
                input: "Write it to the other folder instead.".into(),
                ..start_turn()
            },
            None,
        )
        .await
        .unwrap();
    store
        .apply_agent_provider_event(&finish(
            "person",
            sequence,
            AgentTimelineLifecycleStateV1::TurnCompleted,
        ))
        .await
        .unwrap();
}

#[tokio::test]
async fn no_change_of_the_agents_lifts_a_persons_decline() {
    let declined = Segment {
        answered: Some((AgentPendingRequestKindV1::Permission, "deny")),
        tool: Some((
            dure_app::AgentTimelineToolStateV1::Failed,
            "Bash",
            "Error: Denied by user",
        )),
    };
    // After the decline paused the goal, whatever the agent asks: noting
    // that it waits, finishing, or setting it active, also after one of those.
    for statuses in [
        vec![AgentGoalStatusV1::Active],
        vec![AgentGoalStatusV1::Paused, AgentGoalStatusV1::Active],
        vec![AgentGoalStatusV1::Complete, AgentGoalStatusV1::Active],
        vec![AgentGoalStatusV1::Failed, AgentGoalStatusV1::Active],
    ] {
        let root = TempDir::new().unwrap();
        let (store, started) = after_completed_segment(&root, declined.clone()).await;
        assert!(!started);
        let paused = store
            .agent_goal(&goal_request().agent_id)
            .await
            .unwrap()
            .unwrap();
        let mut revision = paused.revision;
        for status in &statuses {
            let kept = put_goal_as(&store, AgentGoalWriter::Agent, revision, *status).await;
            revision = kept.revision;
            assert_eq!(kept.status, AgentGoalStatusV1::Paused, "{statuses:?}");
            assert_eq!(
                kept.detail.as_deref(),
                Some("permission_declined"),
                "the decline names its kind, not the command the agent would retry"
            );
            assert_eq!(kept.activation_cursor, paused.activation_cursor);
        }
        assert!(
            store
                .prepare_agent_goal_turn(&continuation(&store, revision, "after-agent").await)
                .await
                .unwrap()
                .is_none()
        );
    }

    // In the turn that holds the decline, before any goal step reads it.
    let root = TempDir::new().unwrap();
    let store = goal_segment_running(&root.path().join("store.sqlite")).await;
    answer_in_segment(&store, 1, AgentPendingRequestKindV1::Permission, "deny").await;
    let kept = put_goal_as(&store, AgentGoalWriter::Agent, 1, AgentGoalStatusV1::Active).await;
    assert_eq!(kept.status, AgentGoalStatusV1::Paused);
    assert_eq!(kept.detail.as_deref(), Some("permission_declined"));
    store
        .apply_agent_provider_event(&finish(
            "segment",
            2,
            AgentTimelineLifecycleStateV1::TurnCompleted,
        ))
        .await
        .unwrap();
    assert!(
        store
            .prepare_agent_goal_turn(&continuation(&store, 2, "next").await)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn an_agents_change_without_a_governing_decline_behaves_as_before() {
    // A goal no person paused: the agent pauses and resumes it itself.
    let root = TempDir::new().unwrap();
    let (store, _) = after_completed_segment(&root, Segment::default()).await;
    let paused = put_goal_as(&store, AgentGoalWriter::Agent, 1, AgentGoalStatusV1::Paused).await;
    let resumed = put_goal_as(&store, AgentGoalWriter::Agent, 2, AgentGoalStatusV1::Active).await;
    assert_eq!(paused.status, AgentGoalStatusV1::Paused);
    assert_eq!(resumed.status, AgentGoalStatusV1::Active);
    assert_eq!(resumed.detail.as_deref(), Some("Retrying touch qa-file"));

    // A goal that was complete when the person declined: the agent's next
    // goal is a new one.
    let root = TempDir::new().unwrap();
    let store = goal_segment_running(&root.path().join("store.sqlite")).await;
    let complete = put_goal_as(
        &store,
        AgentGoalWriter::Agent,
        1,
        AgentGoalStatusV1::Complete,
    )
    .await;
    answer_in_segment(&store, 1, AgentPendingRequestKindV1::Permission, "deny").await;
    let next = put_goal_as(
        &store,
        AgentGoalWriter::Agent,
        complete.revision,
        AgentGoalStatusV1::Active,
    )
    .await;
    assert_eq!(next.status, AgentGoalStatusV1::Active);
}

#[tokio::test]
async fn only_a_persons_resume_lifts_their_decline() {
    let declined = Segment {
        answered: Some((AgentPendingRequestKindV1::Permission, "deny")),
        ..Segment::default()
    };
    let root = TempDir::new().unwrap();
    let (store, _) = after_completed_segment(&root, declined).await;
    // A new message no client marked as the person's doesn't: a teammate's,
    // a resend's or Dure's own warning's (`person_inputs`).
    person_message(&store, 3).await;
    let kept = put_goal_as(&store, AgentGoalWriter::Agent, 2, AgentGoalStatusV1::Active).await;
    assert_eq!(kept.status, AgentGoalStatusV1::Paused);
    // Resume in the app.
    let resumed = put_goal_as(
        &store,
        AgentGoalWriter::Person,
        kept.revision,
        AgentGoalStatusV1::Active,
    )
    .await;
    assert_eq!(resumed.status, AgentGoalStatusV1::Active);
    assert_eq!(resumed.detail.as_deref(), Some("Retrying touch qa-file"));
    assert!(
        store
            .prepare_agent_goal_turn(&continuation(&store, resumed.revision, "resumed").await)
            .await
            .unwrap()
            .is_some()
    );
}

/// `writer` sets the goal `status` at `revision` with no detail, as the app's
/// Pause and Resume do.
async fn set_goal(
    store: &SqliteDomainStore,
    writer: AgentGoalWriter,
    revision: u64,
    status: AgentGoalStatusV1,
) -> dure_app::AgentGoalRecordV1 {
    store
        .put_agent_goal(
            &AgentGoalPutRequestV1 {
                expected_revision: revision,
                idempotency_key: format!("set-{writer:?}-{revision}"),
                status,
                ..goal_request()
            },
            writer,
            150,
        )
        .await
        .unwrap()
}

/// The goal's pauser row: the revision it names and who paused it.
async fn pauser(store: &SqliteDomainStore) -> Option<(i64, String)> {
    sqlx::query_as("SELECT revision, paused_by FROM agent_goal_pausers WHERE agent_id = ?1")
        .bind(goal_request().agent_id.as_str())
        .fetch_optional(&store.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn an_agent_cannot_resume_a_persons_pause_and_can_resume_its_own() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("store.sqlite")).await;
    store
        .put_agent_goal(&goal_request(), AgentGoalWriter::Person, 110)
        .await
        .unwrap();
    let paused = set_goal(
        &store,
        AgentGoalWriter::Person,
        1,
        AgentGoalStatusV1::Paused,
    )
    .await;
    assert_eq!(pauser(&store).await, Some((2, "person".into())));
    // Each change of the agent's is a new revision; the person's row moves to
    // it in the same transaction, and the goal stays paused with the
    // person's detail; only the agent's objective is kept.
    let mut revision = paused.revision;
    for status in [
        AgentGoalStatusV1::Active,
        AgentGoalStatusV1::Complete,
        AgentGoalStatusV1::Failed,
        AgentGoalStatusV1::Active,
    ] {
        let objective = format!("Revised while paused: {status:?}");
        let kept = store
            .put_agent_goal(
                &AgentGoalPutRequestV1 {
                    expected_revision: revision,
                    idempotency_key: format!("revise-{revision}"),
                    objective: objective.clone(),
                    status,
                    detail: Some("Retrying touch qa-file".into()),
                    ..goal_request()
                },
                AgentGoalWriter::Agent,
                160,
            )
            .await
            .unwrap();
        revision = kept.revision;
        assert_eq!(kept.status, AgentGoalStatusV1::Paused, "{status:?}");
        assert_eq!(kept.detail, None, "the person's pause keeps its own detail");
        assert_eq!(kept.objective, objective, "the agent's objective is kept");
        assert_eq!(
            pauser(&store).await,
            Some((revision as i64, "person".into()))
        );
    }
    assert!(
        store
            .prepare_agent_goal_turn(&continuation(&store, revision, "after-agent").await)
            .await
            .unwrap()
            .is_none()
    );
    // The person resumes it.
    let resumed = set_goal(
        &store,
        AgentGoalWriter::Person,
        revision,
        AgentGoalStatusV1::Active,
    )
    .await;
    assert_eq!(resumed.status, AgentGoalStatusV1::Active);
    assert_eq!(pauser(&store).await, None);
    // A pause the agent made itself, it can resume.
    let own = set_goal(
        &store,
        AgentGoalWriter::Agent,
        resumed.revision,
        AgentGoalStatusV1::Paused,
    )
    .await;
    assert_eq!(
        pauser(&store).await,
        Some((own.revision as i64, "agent".into()))
    );
    let resumed = set_goal(
        &store,
        AgentGoalWriter::Agent,
        own.revision,
        AgentGoalStatusV1::Active,
    )
    .await;
    assert_eq!(resumed.status, AgentGoalStatusV1::Active);
    assert_eq!(pauser(&store).await, None);
    assert!(
        store
            .prepare_agent_goal_turn(&continuation(&store, resumed.revision, "own-resume").await)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn a_pauser_row_of_another_revision_holds_nothing() {
    // A goal changed without its row, by a writer that skips it: the row names an older
    // revision, so the goal reads as no one's pause, as before the table.
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("store.sqlite")).await;
    store
        .put_agent_goal(&goal_request(), AgentGoalWriter::Person, 110)
        .await
        .unwrap();
    set_goal(
        &store,
        AgentGoalWriter::Person,
        1,
        AgentGoalStatusV1::Paused,
    )
    .await;
    sqlx::query("UPDATE agent_goals SET record_json = json_set(record_json, '$.revision', 3)")
        .execute(&store.pool)
        .await
        .unwrap();
    let resumed = set_goal(&store, AgentGoalWriter::Agent, 3, AgentGoalStatusV1::Active).await;
    assert_eq!(resumed.status, AgentGoalStatusV1::Active);
    assert_eq!(pauser(&store).await, None);
}

#[tokio::test]
async fn schema_seventy_six_gains_goal_pausers_and_drops_them_with_the_goal() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let store = provision(&path).await;
    for statement in [
        "DROP TABLE agent_goal_pausers",
        "UPDATE store_metadata SET schema_version = 76",
    ] {
        sqlx::query(statement).execute(&store.pool).await.unwrap();
    }
    store.close().await;
    let store = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        store.schema_info().schema_version,
        dure_app::CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(store.schema_info().min_reader_version, 53);
    store
        .put_agent_goal(&goal_request(), AgentGoalWriter::Person, 110)
        .await
        .unwrap();
    set_goal(
        &store,
        AgentGoalWriter::Person,
        1,
        AgentGoalStatusV1::Paused,
    )
    .await;
    let kept = set_goal(&store, AgentGoalWriter::Agent, 2, AgentGoalStatusV1::Active).await;
    assert_eq!(kept.status, AgentGoalStatusV1::Paused);
    sqlx::query("DELETE FROM agent_goals WHERE agent_id = ?1")
        .bind(goal_request().agent_id.as_str())
        .execute(&store.pool)
        .await
        .unwrap();
    assert_eq!(pauser(&store).await, None);
}

#[tokio::test]
async fn failed_or_canceled_segments_require_an_explicit_resume_even_after_reopen() {
    for (state, expected, detail) in [
        (
            AgentTimelineLifecycleStateV1::TurnFailed,
            AgentGoalStatusV1::Failed,
            "turn_failed",
        ),
        (
            AgentTimelineLifecycleStateV1::TurnCanceled,
            AgentGoalStatusV1::Paused,
            "turn_canceled",
        ),
    ] {
        let root = TempDir::new().unwrap();
        let file = root.path().join("store.sqlite");
        let store = provision(&file).await;
        let original = goal_request();
        store
            .put_agent_goal(&original, AgentGoalWriter::Person, 110)
            .await
            .unwrap();
        store
            .prepare_agent_goal_turn(&continuation(&store, 1, "failed").await)
            .await
            .unwrap()
            .unwrap();
        store
            .apply_agent_provider_event(&finish("failed", 1, state))
            .await
            .unwrap();
        store.close().await;
        let store = SqliteDomainStore::open(&file).await.unwrap();
        assert!(
            store
                .prepare_agent_goal_turn(&continuation(&store, 1, "blind-retry").await)
                .await
                .unwrap()
                .is_none()
        );
        let failed = store.agent_goal(&original.agent_id).await.unwrap().unwrap();
        assert_eq!(failed.status, expected);
        assert_eq!(failed.detail.as_deref(), Some(detail));
        assert_eq!(failed.revision, 2);
        assert!(store.active_agent_goals().await.unwrap().is_empty());
        let resumed = store
            .put_agent_goal(
                &AgentGoalPutRequestV1 {
                    expected_revision: failed.revision,
                    idempotency_key: "explicit-resume".into(),
                    ..original
                },
                AgentGoalWriter::Person,
                130,
            )
            .await
            .unwrap();
        assert!(
            store
                .prepare_agent_goal_turn(&continuation(&store, resumed.revision, "resumed").await)
                .await
                .unwrap()
                .is_some()
        );
    }
}

/// The provider's own word that it has the message of the start `turn` began.
fn accepted(turn: &str, sequence: i64) -> AgentProviderEventCommitV1 {
    provider_event(
        sequence,
        vec![AgentTimelineMutationV1::AcceptInput {
            client_message_id: AgentClientMessageIdV1::new(format!("input-{turn}")).unwrap(),
            accepted_at_ms: 130,
        }],
    )
}

/// An active goal whose turn `lost` began with a start nobody answered.
async fn goal_with_a_lost_start(file: &std::path::Path) -> SqliteDomainStore {
    let store = provision(file).await;
    store
        .put_agent_goal(&goal_request(), AgentGoalWriter::Person, 110)
        .await
        .unwrap();
    let start = continuation(&store, 1, "lost").await;
    store
        .prepare_agent_goal_turn(&start)
        .await
        .unwrap()
        .unwrap();
    store
        .complete_agent_turn_effect(&AgentCompleteTurnEffectV1 {
            schema_version: 1,
            interaction_session_id: start.intent.interaction_session_id.clone(),
            runtime: start.intent.runtime.clone(),
            client_message_id: start.intent.client_message_id.clone(),
            state: AgentTurnEffectStateV1::Failed,
            provider_receipt: Some(serde_json::json!({
                "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
            })),
            updated_at_ms: 120,
        })
        .await
        .unwrap();
    store
}

/// A start its provider took after all stopped nothing (#4817): the goal goes
/// on, whether or not the lost answer had failed it already. The turn that
/// then fails, fails it.
#[tokio::test]
async fn a_start_confirmed_later_does_not_fail_its_goal() {
    let agent_id = goal_request().agent_id;
    // What failed the goal before the provider's word came, if anything did.
    for failed_by in [
        None,
        Some("turn_failed"),
        Some("agent_goal_start_unconfirmed"),
    ] {
        for end in [
            AgentTimelineLifecycleStateV1::TurnCompleted,
            AgentTimelineLifecycleStateV1::TurnFailed,
        ] {
            let case = format!("{failed_by:?}, {end:?}");
            let root = TempDir::new().unwrap();
            let store = goal_with_a_lost_start(&root.path().join("store.sqlite")).await;
            match failed_by {
                Some("turn_failed") => {
                    let stopped = store.settle_stopped_agent_goal(&agent_id, 1, 121).await;
                    let detail = stopped.unwrap().unwrap().detail;
                    assert_eq!(detail.as_deref(), Some("turn_failed"));
                }
                Some(code) => {
                    let failed = store.fail_agent_goal(&agent_id, 1, code, 121).await;
                    assert_eq!(failed.unwrap().unwrap().status, AgentGoalStatusV1::Failed);
                }
                None => {}
            }
            store
                .apply_agent_provider_event(&accepted("lost", 1))
                .await
                .unwrap();
            let goal = store.agent_goal(&agent_id).await.unwrap().unwrap();
            assert_eq!(goal.status, AgentGoalStatusV1::Active, "{case}");
            assert_eq!(goal.detail, None, "{case}");
            let revision = goal.revision;
            assert_eq!(
                store
                    .settle_stopped_agent_goal(&agent_id, revision, 131)
                    .await
                    .unwrap(),
                None,
                "{case}"
            );
            store
                .apply_agent_provider_event(&finish("lost", 2, end.clone()))
                .await
                .unwrap();
            let next = continuation(&store, revision, "next").await;
            let next = store.prepare_agent_goal_turn(&next).await.unwrap();
            let failed = end == AgentTimelineLifecycleStateV1::TurnFailed;
            assert_eq!(next.is_none(), failed, "{case}");
            let goal = store.agent_goal(&agent_id).await.unwrap().unwrap();
            assert_eq!(goal.status == AgentGoalStatusV1::Failed, failed, "{case}");
        }
    }
}

/// Only what the lost start stopped goes on: not a goal that something else
/// stopped too, one a person changed since, or one whose turn failed.
#[tokio::test]
async fn a_start_confirmed_later_leaves_a_goal_stopped_by_anything_else() {
    let agent_id = goal_request().agent_id;
    for case in ["exited", "paused", "resumed since", "ended"] {
        let root = TempDir::new().unwrap();
        let store = goal_with_a_lost_start(&root.path().join("store.sqlite")).await;
        store
            .settle_stopped_agent_goal(&agent_id, 1, 121)
            .await
            .unwrap()
            .unwrap();
        let mut said = accepted("lost", 1);
        match case {
            "exited" => said.mutations.insert(
                0,
                session_lifecycle("gone", AgentTimelineLifecycleStateV1::SessionExited, 122),
            ),
            "ended" => said.mutations.insert(
                0,
                finish("lost", 1, AgentTimelineLifecycleStateV1::TurnFailed)
                    .mutations
                    .remove(0),
            ),
            "paused" => {
                set_goal(
                    &store,
                    AgentGoalWriter::Person,
                    2,
                    AgentGoalStatusV1::Paused,
                )
                .await;
            }
            _ => {
                set_goal(
                    &store,
                    AgentGoalWriter::Person,
                    2,
                    AgentGoalStatusV1::Active,
                )
                .await;
                store
                    .fail_agent_goal(&agent_id, 3, "agent_goal_start_unconfirmed", 123)
                    .await
                    .unwrap()
                    .unwrap();
            }
        }
        let before = store.agent_goal(&agent_id).await.unwrap();
        store.apply_agent_provider_event(&said).await.unwrap();
        let after = store.agent_goal(&agent_id).await.unwrap();
        assert_eq!(after, before, "{case}");
    }
}

/// A goal whose conversation has no provider to start its next turn settles
/// on the stop the conversation recorded since it was set, as that turn's
/// preparation would, and only as the active goal at the revision asked
/// (#3306).
#[tokio::test]
async fn a_goal_settles_on_its_conversations_stop_without_preparing_a_turn() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("store.sqlite")).await;
    let original = goal_request();
    let agent_id = original.agent_id.clone();
    store
        .put_agent_goal(&original, AgentGoalWriter::Person, 110)
        .await
        .unwrap();
    assert_eq!(
        store
            .settle_stopped_agent_goal(&agent_id, 1, 120)
            .await
            .unwrap(),
        None,
        "nothing has stopped the goal yet"
    );
    store
        .apply_agent_provider_event(&provider_event(
            1,
            vec![session_lifecycle(
                "provider-exited",
                AgentTimelineLifecycleStateV1::SessionExited,
                121,
            )],
        ))
        .await
        .unwrap();
    assert_eq!(
        store
            .settle_stopped_agent_goal(&agent_id, 2, 130)
            .await
            .unwrap(),
        None,
        "a revision the goal does not have settles nothing"
    );

    let stopped = store
        .settle_stopped_agent_goal(&agent_id, 1, 130)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stopped.status, AgentGoalStatusV1::Failed);
    assert_eq!(stopped.detail.as_deref(), Some("session_exited"));
    assert_eq!(stopped.revision, 2);
    assert_eq!(store.agent_goal(&agent_id).await.unwrap(), Some(stopped));
    assert!(store.active_agent_goals().await.unwrap().is_empty());
    assert_eq!(
        store
            .settle_stopped_agent_goal(&agent_id, 2, 140)
            .await
            .unwrap(),
        None,
        "a settled goal is not settled again"
    );
}

#[tokio::test]
async fn waiting_questions_and_explicit_goal_states_do_not_start_another_turn() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("store.sqlite")).await;
    let original = goal_request();
    store
        .put_agent_goal(&original, AgentGoalWriter::Person, 110)
        .await
        .unwrap();
    store
        .reconcile_agent_pending_snapshot(&AgentPendingSnapshotV1 {
            schema_version: 1,
            interaction_session_id: interaction_binding().interaction_session_id,
            runtime: runtime(1),
            observed_through_sequence: 0,
            requests: vec![pending_request()],
            observed_at_ms: 120,
        })
        .await
        .unwrap();
    assert!(
        store
            .prepare_agent_goal_turn(&continuation(&store, 1, "waiting").await)
            .await
            .unwrap()
            .is_none()
    );
    store
        .reconcile_agent_pending_snapshot(&AgentPendingSnapshotV1 {
            schema_version: 1,
            interaction_session_id: interaction_binding().interaction_session_id,
            runtime: runtime(1),
            observed_through_sequence: 0,
            requests: vec![],
            observed_at_ms: 121,
        })
        .await
        .unwrap();
    for (revision, status) in [
        (1, AgentGoalStatusV1::Paused),
        (2, AgentGoalStatusV1::Complete),
    ] {
        let goal = store
            .put_agent_goal(
                &AgentGoalPutRequestV1 {
                    expected_revision: revision,
                    idempotency_key: format!("state-{revision}"),
                    status,
                    ..original.clone()
                },
                AgentGoalWriter::Person,
                122,
            )
            .await
            .unwrap();
        assert!(
            store
                .prepare_agent_goal_turn(&continuation(&store, goal.revision, "disabled").await)
                .await
                .unwrap()
                .is_none()
        );
    }
}

#[tokio::test]
async fn schema_47_migration_retains_the_existing_conversation_and_accepts_an_explicit_goal() {
    let root = TempDir::new().unwrap();
    let file = root.path().join("store.sqlite");
    let store = provision(&file).await;
    store
        .record_agent_turn_intent(&start_turn(), None)
        .await
        .unwrap();
    let before = tail(&store).await;
    store.close().await;
    let mut connection = SqliteConnection::connect_with(&writable_connect_options(&file))
        .await
        .unwrap();
    for statement in [
        "DROP TABLE agent_goal_pausers",
        "DROP TABLE agent_goal_mutations",
        "DROP TABLE agent_goals",
        "UPDATE store_metadata SET schema_version = 47, min_reader_version = 47, min_writer_version = 47",
    ] {
        sqlx::query(statement)
            .execute(&mut connection)
            .await
            .unwrap();
    }
    connection.close().await.unwrap();
    let store = SqliteDomainStore::open(&file).await.unwrap();
    assert_eq!(tail(&store).await, before);
    let goal = store
        .put_agent_goal(&goal_request(), AgentGoalWriter::Person, 120)
        .await
        .unwrap();
    store.close().await;
    let store = SqliteDomainStore::open(&file).await.unwrap();
    assert_eq!(
        store.agent_goal(&goal.agent_id).await.unwrap(),
        Some(goal.clone())
    );
    assert_eq!(store.active_agent_goals().await.unwrap(), vec![goal]);
}

#[tokio::test]
async fn canceling_a_goal_projection_read_does_not_poison_the_next_write() {
    let root = TempDir::new().unwrap();
    let file = root.path().join("store.sqlite");
    let original = provision(&file).await;
    original.close().await;
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .test_before_acquire(false)
        .connect_with(crate::schema::writable_connect_options(&file))
        .await
        .unwrap();
    assert_eq!(pool.num_idle(), 1);
    let store = SqliteDomainStore { pool, ..original };
    let request = AgentTimelineReadRequestV1 {
        schema_version: 1,
        interaction_session_id: interaction_binding().interaction_session_id,
        direction: AgentTimelineReadDirectionV1::Tail,
        cursor: None,
        limit: 1,
    };
    let mut read = store.read_agent_timeline(&request);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(read.as_mut().poll(&mut context).is_pending());
    assert_eq!(
        store.pool.num_idle(),
        0,
        "the read owns the only connection"
    );
    drop(read);
    let result = store
        .put_agent_goal(&goal_request(), AgentGoalWriter::Person, 110)
        .await;
    assert!(
        result.is_ok(),
        "canceled snapshot poisoned the next goal write: {result:?}"
    );
    assert_eq!(tail(&store).await.goal, Some(result.unwrap()));
}

#[tokio::test]
async fn a_goal_waits_for_the_handover_and_continues_in_the_new_epoch() {
    let root = TempDir::new().unwrap();
    let store = provision(&root.path().join("goal.sqlite")).await;
    store
        .put_agent_goal(&goal_request(), AgentGoalWriter::Person, 101)
        .await
        .unwrap();
    let old = interaction_binding();
    let job = crate::ContextAction {
        asked_at_ms: 100,
        progress_at_ms: 100,
        attempts: 0,
        waiting: false,
        agent: old.agent_id.clone(),
        revision: 1,
        conversation: "conversation-1".into(),
        chat: Some(old.interaction_session_id.clone()),
        terminal: None,
        key: "handover-one".into(),
        compact: false,
        earlier: Default::default(),
        messages: Default::default(),
        step: crate::ContextStep::Ready("Work remains".into()),
    };
    store.keep_context_action(&job, None).await.unwrap();
    let next = continuation(&store, 1, "automatic").await;
    assert!(
        store
            .prepare_agent_goal_turn(&next)
            .await
            .unwrap()
            .is_none()
    );
    let mut fresh = replacement(1, 2, 1, 200);
    fresh.provider_conversation_ref = None;
    let target = store
        .replace_agent_interaction_runtime(&fresh)
        .await
        .unwrap();
    let mut next = continuation(&store, 1, "later").await;
    next.intent.runtime = target.runtime.clone();
    next.intent.requested_at_ms = 220;
    assert!(
        store
            .prepare_agent_goal_turn(&next)
            .await
            .unwrap()
            .is_none()
    );
    store.finish_context_action(&job.agent).await.unwrap();
    let goal = store.agent_goal(&job.agent).await.unwrap().unwrap();
    assert_eq!(goal.status, AgentGoalStatusV1::Active);
    assert_eq!(goal.activation_cursor.epoch, target.timeline_epoch);
    assert!(
        store
            .prepare_agent_goal_turn(&next)
            .await
            .unwrap()
            .is_some()
    );
}
