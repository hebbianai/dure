use super::child_result_delivery_tests::{
    ChatConversation, EARLIER_SESSION, PARENT_SESSION, PARENT_WORKSPACE, coordinator_moved_session,
    move_child_to_chat, report_child, run_chat_provider, spawn_child_linked_to, spawn_linked_child,
};
use super::*;
use dure_app::{
    AgentPendingRequestKindV1, AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1,
};

const CHILDREN_CAPABILITY: &str = "agent_spawn.children.v1";
/// SQLite-backed settlement reads in debug full-suite runs can exceed the
/// 1.5 s production Host deadline under heavy test contention (#2186).
const TEST_SETTLEMENT_BUDGET: std::time::Duration = std::time::Duration::from_secs(15);

/// Reads a parent's children as `dure wait --children` does.
async fn children(state: &ServiceState, parent: Value) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, "parent-children", "", Value::Null);
    wire.operation = "agent_spawn.children".into();
    wire.expected.required_capabilities = vec![CHILDREN_CAPABILITY.into()];
    wire.body = json!({ "schemaVersion": 1 });
    for (field, value) in parent.as_object().unwrap() {
        wire.body[field] = value.clone();
    }
    crate::child_result_delivery::with_settlement_timeout(
        TEST_SETTLEMENT_BUDGET,
        dispatch(state, &wire),
    )
    .await
}

fn parent_session() -> Value {
    json!({ "parent": { "sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE } })
}

/// The one child's Run in the parent's listing.
pub(super) async fn listed_child(state: &ServiceState) -> Value {
    let listed = children(state, parent_session()).await.unwrap();
    assert_eq!(listed["runs"].as_array().unwrap().len(), 1);
    listed["runs"][0].clone()
}

/// The one child's settlement in the parent's listing.
async fn settlement(state: &ServiceState) -> Value {
    listed_child(state).await["settlement"].clone()
}

/// The ID of the outcome the one child's settlement reports.
async fn outcome_id(state: &ServiceState) -> Option<String> {
    let child = listed_child(state).await;
    let id = child.get("outcomeId")?.as_str().unwrap().to_owned();
    assert_eq!(id.len(), 32);
    Some(id)
}

fn child_report_path(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> std::path::PathBuf {
    state
        .hmux_identity
        .discovery_root
        .join(format!("session-{}.json", authority.binding.session_id))
}

#[tokio::test]
async fn a_parent_reads_each_terminal_child_by_the_rule_its_messages_use() {
    let (_root, state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();

    // The listing names the Run as agent_spawn.list does.
    report_child(&state, &authority, "ready", "working", ("none", None), "0");
    let listed = children(&state, parent_session()).await.unwrap();
    assert_eq!(listed["nextCursor"], Value::Null);
    let run = &listed["runs"][0];
    assert_eq!(run["operationId"], json!(child.operation_id));
    assert_eq!(run["agentId"], json!(child.plan.agent_id));
    assert_eq!(run["name"], "fix-12");
    assert_eq!(run["launchState"], "succeeded");
    assert_eq!(
        run["parent"],
        json!({ "sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE })
    );
    assert_eq!(
        run["settlement"],
        json!({ "state": "working", "turnCompletedCount": "0" })
    );

    let cases = [
        (("waiting", ("none", None), "1"), "turn_completed"),
        (
            ("working", ("approval_required", Some("approval-1")), "1"),
            "approval_required",
        ),
        (
            ("working", ("input_required", Some("question-1")), "1"),
            "input_required",
        ),
        (("waiting", ("error", Some("error-1")), "1"), "error"),
    ];
    for ((activity, attention, turns), expected) in cases {
        report_child(&state, &authority, "ready", activity, attention, turns);
        assert_eq!(
            settlement(&state).await,
            json!({ "state": expected, "turnCompletedCount": turns }),
            "{activity} {attention:?}"
        );
    }

    // An idle provider that is still starting has not finished a turn, and
    // a report naming a request without attention is not the Host's word.
    let path = child_report_path(&state, &authority);
    let rewrite = |change: &dyn Fn(&mut Value)| {
        report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
        let mut report: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        change(&mut report);
        fs::write(&path, report.to_string()).unwrap();
    };
    rewrite(&|report| report["agentRuntimeState"]["lifecycle"] = json!("starting"));
    assert_eq!(
        settlement(&state).await,
        json!({ "state": "working", "turnCompletedCount": "1" })
    );
    rewrite(&|report| report["agentRuntimeState"]["attention_id"] = json!("attention-7"));
    assert_eq!(
        settlement(&state).await,
        json!({ "state": "unavailable", "errorCode": "hmux_agent_runtime_state_mismatch" })
    );

    // A Host that reports no response state can't settle the child.
    rewrite(&|report| {
        report.as_object_mut().unwrap().remove("agentRuntimeState");
    });
    assert_eq!(
        settlement(&state).await,
        json!({ "state": "unobservable", "turnCompletedCount": null })
    );

    // A reading that failed is not a state of the child.
    fs::write(&path, "{}").unwrap();
    let unavailable = settlement(&state).await;
    assert_eq!(unavailable["state"], "unavailable");
    assert!(
        unavailable["errorCode"]
            .as_str()
            .unwrap()
            .starts_with("hmux_")
    );

    report_child(&state, &authority, "exited", "waiting", ("none", None), "2");
    assert_eq!(
        settlement(&state).await,
        json!({ "state": "exited", "turnCompletedCount": "2" })
    );
}

#[tokio::test]
async fn a_parent_tells_a_new_outcome_from_the_same_one_read_again() {
    let (_root, state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();

    report_child(&state, &authority, "ready", "working", ("none", None), "0");
    assert_eq!(outcome_id(&state).await, None);

    let approval = ("approval_required", Some("approval-1"));
    report_child(&state, &authority, "ready", "working", approval, "1");
    let first = outcome_id(&state).await.unwrap();
    assert_eq!(outcome_id(&state).await.unwrap(), first);

    // A second approval in the same turn is another outcome.
    let approval = ("approval_required", Some("approval-2"));
    report_child(&state, &authority, "ready", "working", approval, "1");
    let second = outcome_id(&state).await.unwrap();
    assert_ne!(second, first);

    report_child(&state, &authority, "ready", "waiting", ("none", None), "1");
    let turn = outcome_id(&state).await.unwrap();
    report_child(&state, &authority, "ready", "waiting", ("none", None), "2");
    let next_turn = outcome_id(&state).await.unwrap();
    report_child(&state, &authority, "exited", "waiting", ("none", None), "2");
    let exited = outcome_id(&state).await.unwrap();
    let ids = [first, second, turn, next_turn, exited];
    for (index, id) in ids.iter().enumerate() {
        assert!(!ids[index + 1..].contains(id), "{index}");
    }
}

#[tokio::test]
async fn a_parent_reads_a_chat_child_through_its_conversation() {
    let (_root, state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let binding = move_child_to_chat(&state, &child.plan.agent_id).await;
    let mut chat = ChatConversation {
        binding,
        sequence: 0,
    };
    chat.commit(
        &state,
        vec![
            chat.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
            chat.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
        ],
    )
    .await;
    assert_eq!(
        settlement(&state).await,
        json!({ "state": "working", "turnCompletedSequence": null })
    );
    assert_eq!(outcome_id(&state).await, None);

    chat.commit(
        &state,
        vec![
            chat.message("answer-1", AgentTimelineMessageRoleV1::Assistant, "Fixed"),
            chat.lifecycle("completed-1", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    let finished = settlement(&state).await;
    assert_eq!(finished["state"], "turn_completed");
    assert!(
        finished["turnCompletedSequence"]
            .as_str()
            .unwrap()
            .parse::<i64>()
            .is_ok()
    );
    let answered = outcome_id(&state).await.unwrap();

    chat.stop(&state).await;
    assert_eq!(settlement(&state).await, json!({ "state": "stopped" }));
    assert_ne!(outcome_id(&state).await.unwrap(), answered);
}

/// A chat child whose turn ended while background work its provider started
/// still runs reads working, as a terminal child whose Host shows such work
/// does, and settles on that turn once the work ends, though its
/// conversation never changed. A provider that hasn't answered in time may
/// still say so, so the reading is unavailable; one that can't say leaves
/// the child to its conversation (#2723).
#[tokio::test]
async fn a_chat_child_settles_on_its_turn_only_once_its_background_work_ends() {
    let (_root, mut state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let binding = move_child_to_chat(&state, &child.plan.agent_id).await;
    let mut chat = ChatConversation {
        binding: binding.clone(),
        sequence: 0,
    };
    chat.commit(
        &state,
        vec![
            chat.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
            chat.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.message("answer-1", AgentTimelineMessageRoleV1::Assistant, "Fixed"),
            chat.lifecycle("completed-1", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    run_chat_provider(
        &mut state,
        &binding,
        ProviderActivity::background_work(Some(true)),
    );
    assert_eq!(settlement(&state).await["state"], "working");
    assert_eq!(outcome_id(&state).await, None);

    run_chat_provider(&mut state, &binding, ProviderActivity::Hangs);
    assert_eq!(
        settlement(&state).await,
        json!({
            "state": "unavailable",
            "errorCode": "child_result_background_work_unanswered",
        })
    );
    assert_eq!(outcome_id(&state).await, None);

    for provider in [
        ProviderActivity::background_work(Some(false)),
        ProviderActivity::background_work(None),
        ProviderActivity::Reports(None),
    ] {
        run_chat_provider(&mut state, &binding, provider);
        assert_eq!(settlement(&state).await["state"], "turn_completed");
        assert!(outcome_id(&state).await.is_some());
    }

    // Background work holds back only a finished turn, never a question.
    run_chat_provider(
        &mut state,
        &binding,
        ProviderActivity::background_work(Some(true)),
    );
    chat.commit(
        &state,
        vec![chat.ask("question-2", AgentPendingRequestKindV1::Question)],
    )
    .await;
    assert_eq!(settlement(&state).await["state"], "input_required");
}

#[tokio::test]
async fn a_parent_lists_only_its_own_runs_and_reads_only_launched_ones() {
    let (_root, state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    // A Chat agent's Run that is planned but not started yet.
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let planned = preview_agent_spawn(
        &state,
        &authority,
        &json!({
            "schemaVersion": 1,
            "idempotencyKey": "chat-parent-child",
            "projectId": "child-result-project",
            "providerId": "codex",
            "agentName": "fix-13",
            "interactionPreference": "native_cli",
            "worktree": { "kind": "project_root" },
            "promptDigest": null,
            "parentAgent": { "agentId": "agent-coordinator" },
        }),
    )
    .await
    .unwrap();

    let by_session = children(&state, parent_session()).await.unwrap();
    assert_eq!(by_session["runs"].as_array().unwrap().len(), 1);
    assert_eq!(
        by_session["runs"][0]["operationId"],
        json!(child.operation_id)
    );

    let by_agent = children(
        &state,
        json!({ "parentAgent": { "agentId": "agent-coordinator" } }),
    )
    .await
    .unwrap();
    let runs = by_agent["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["operationId"], planned["receipt"]["operationId"]);
    assert_ne!(runs[0]["launchState"], "succeeded");
    assert!(runs[0].get("settlement").is_none());

    let other = children(
        &state,
        json!({ "parent": { "sessionId": PARENT_SESSION, "workspaceId": "elsewhere" } }),
    )
    .await
    .unwrap();
    assert_eq!(other["runs"], json!([]));

    // Exactly one parent, named by valid identifiers.
    for parent in [
        json!({}),
        json!({
            "parent": { "sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE },
            "parentAgent": { "agentId": "agent-coordinator" },
        }),
        json!({ "parent": { "sessionId": "not a token", "workspaceId": PARENT_WORKSPACE } }),
        json!({ "parentAgent": { "agentId": "agent-coordinator" }, "selector": "fix-13" }),
    ] {
        let refused = children(&state, parent.clone()).await.unwrap_err();
        assert_eq!(
            refused.code, "agent_spawn_children_request_invalid",
            "{parent}"
        );
    }
}

/// A chat child whose provider session ended reads `exited`, as `dure ls`
/// shows its session, whatever the conversation said before, until a
/// relaunched provider starts again.
#[tokio::test]
async fn a_chat_child_whose_session_ended_reads_exited_until_it_starts_again() {
    let (_root, state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let binding = move_child_to_chat(&state, &child.plan.agent_id).await;
    let mut chat = ChatConversation {
        binding,
        sequence: 0,
    };
    chat.commit(
        &state,
        vec![
            chat.lifecycle("ready-1", AgentTimelineLifecycleStateV1::SessionReady),
            chat.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
            chat.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.lifecycle("completed-1", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    let finished = settlement(&state).await;
    assert_eq!(finished["state"], "turn_completed");
    let sequence = finished["turnCompletedSequence"].clone();

    let status = json!({ "reason": "sdk_stream_failed:initialize_cwd_mismatch" });
    chat.commit(&state, vec![chat.session_ended("exited-1", status)])
        .await;
    assert_eq!(
        settlement(&state).await,
        json!({ "state": "exited", "turnCompletedSequence": sequence })
    );

    // A relaunched provider ends that episode.
    chat.commit(
        &state,
        vec![chat.lifecycle("ready-2", AgentTimelineLifecycleStateV1::SessionReady)],
    )
    .await;
    assert_eq!(settlement(&state).await["state"], "turn_completed");

    // A session that ends inside a turn no longer reads as working.
    chat.commit(
        &state,
        vec![
            chat.message("user-2", AgentTimelineMessageRoleV1::User, "And #13"),
            chat.lifecycle("started-2", AgentTimelineLifecycleStateV1::TurnStarted),
        ],
    )
    .await;
    assert_eq!(settlement(&state).await["state"], "working");
    let status = json!({ "code": 76, "signal": null });
    chat.commit(&state, vec![chat.session_ended("exited-2", status)])
        .await;
    assert_eq!(settlement(&state).await["state"], "exited");
}

/// A parent that waits on a chat child across the child's resume (#1992).
/// The child's session ends inside a long turn, and the resume replaces its
/// runtime, which closes that turn as `runtime_replaced`. Once the relaunched
/// provider is up, the child settles on the turn it finished before, however
/// far back: the outcome the parent already read. So the parent reads no
/// finished turn for the lost one, and nothing holds the child in error or
/// keeps it working. The lost message stays in the conversation, beside the
/// row that says why its turn failed.
#[tokio::test]
async fn a_parent_reads_no_new_outcome_for_the_turn_a_chat_child_lost_to_its_resume() {
    let (_root, state, _launcher, _prompt_deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    let binding = move_child_to_chat(&state, &child.plan.agent_id).await;
    let mut chat = ChatConversation {
        binding,
        sequence: 0,
    };
    chat.commit(
        &state,
        vec![
            chat.lifecycle("ready-1", AgentTimelineLifecycleStateV1::SessionReady),
            chat.message("user-1", AgentTimelineMessageRoleV1::User, "Fix #12"),
            chat.lifecycle("started-1", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.message("answer-1", AgentTimelineMessageRoleV1::Assistant, "Fixed"),
            chat.lifecycle("completed-1", AgentTimelineLifecycleStateV1::TurnCompleted),
        ],
    )
    .await;
    let finished = settlement(&state).await;
    assert_eq!(finished["state"], "turn_completed");
    let answered = outcome_id(&state).await.unwrap();

    chat.commit(
        &state,
        vec![
            chat.message("user-2", AgentTimelineMessageRoleV1::User, "And #13"),
            chat.lifecycle("started-2", AgentTimelineLifecycleStateV1::TurnStarted),
        ],
    )
    .await;
    // The lost turn runs long enough that its finished predecessor falls
    // behind the tail an outcome reads.
    for batch in 0..8 {
        let progress = (0..10)
            .map(|step| {
                chat.message(
                    &format!("progress-{batch}-{step}"),
                    AgentTimelineMessageRoleV1::Assistant,
                    "Still working",
                )
            })
            .collect();
        chat.commit(&state, progress).await;
    }
    let status = json!({ "reason": "sdk_stream_failed:tool_result_without_start" });
    chat.commit(&state, vec![chat.session_ended("exited-1", status)])
        .await;
    let sequence = finished["turnCompletedSequence"].clone();
    let ended = json!({ "state": "exited", "turnCompletedSequence": sequence });
    assert_eq!(settlement(&state).await, ended);
    let exited = outcome_id(&state).await.unwrap();

    // The resume replaces the runtime. Until the relaunched provider is up,
    // the child still reads as ended, the outcome the parent already read.
    let replaced = state
        .agent_conversations
        .service()
        .replace_runtime(&dure_app::AgentRuntimeReplacementV1 {
            schema_version: 1,
            interaction_session_id: chat.binding.interaction_session_id.clone(),
            expected_binding_revision: chat.binding.binding_revision,
            source: chat.binding.runtime.clone(),
            source_execution_profile: chat.binding.execution_profile.clone(),
            target: dure_app::AgentProviderRuntimeFenceV1 {
                runtime_generation: "child-chat-runtime-2".into(),
                provider_epoch: "child-chat-provider-2".into(),
            },
            target_execution_profile: chat.binding.execution_profile.clone(),
            provider_conversation_ref: chat.binding.provider_conversation_ref.clone(),
            replaced_at_ms: chat.at_ms() + 1,
            target_provider_id: None,
        })
        .await
        .unwrap();
    chat = ChatConversation {
        binding: replaced,
        sequence: 0,
    };
    assert_eq!(settlement(&state).await, ended);
    assert_eq!(outcome_id(&state).await.unwrap(), exited);

    chat.commit(
        &state,
        vec![chat.lifecycle("ready-2", AgentTimelineLifecycleStateV1::SessionReady)],
    )
    .await;
    assert_eq!(settlement(&state).await, finished);
    assert_eq!(outcome_id(&state).await.unwrap(), answered);
    let activity = crate::agent_conversation_activity::observe(
        &state.store,
        &state.agent_conversation_runtimes,
        &child.plan.agent_id,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!((activity.activity, activity.attention), ("waiting", "none"));

    let page = crate::agent_conversation_outcome::read_tail(&state.store, &chat.binding, 128)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(page.latest_failure, None);
    let lost = page
        .rows
        .iter()
        .position(|row| row.item.item_id.as_str() == "user-2")
        .expect("the lost message stays");
    assert!(page.rows[lost..].iter().any(|row| row.item.body
        == dure_app::AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnFailed,
            detail: Some("runtime_replaced".into()),
        }));
}

#[tokio::test]
async fn a_lead_finds_the_children_it_started_before_it_moved_to_another_session() {
    let earlier =
        json!({ "parent": { "sessionId": EARLIER_SESSION, "workspaceId": PARENT_WORKSPACE } });
    let coordinator = json!({ "parentAgent": { "agentId": "coordinator-1" } });
    // A Run of an older client recorded only the Session; a newer one the
    // Agent, beside the Session it ran in then.
    let mut both = earlier.clone();
    both["parentAgent"] = coordinator["parentAgent"].clone();
    for recorded in [earlier.clone(), both] {
        let (_root, state, _launcher, _prompt_deliverer) =
            fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
        coordinator_moved_session(&state).await;
        let (child, _repository) = spawn_child_linked_to(&state, recorded.clone()).await;
        // A terminal lead names the Session it runs in now, a Chat lead its
        // Agent; each reads itself as the parent, as its client checks.
        for asked in [parent_session(), coordinator.clone(), earlier.clone()] {
            let listed = children(&state, asked.clone()).await.unwrap();
            let runs = listed["runs"].as_array().unwrap();
            assert_eq!(runs.len(), 1, "{recorded} {asked}");
            assert_eq!(runs[0]["operationId"], json!(child.operation_id));
            for (field, value) in asked.as_object().unwrap() {
                assert_eq!(&runs[0][field], value, "{recorded}");
            }
        }
        let other = json!({ "parent": { "sessionId": "another-session", "workspaceId": PARENT_WORKSPACE } });
        assert_eq!(children(&state, other).await.unwrap()["runs"], json!([]));
    }
}
