use std::path::Path;
use std::process::Command;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::time::{Duration, timeout};

use super::child_result_delivery_tests::{
    BusyLead, chat_agent, register_child_project, spawn_registered_child,
};
use super::*;
use crate::agent_change_feed::AgentChangeEvent;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::agent_unfinished::{self, MAX_AGENTS, REST_AFTER_MS};
use crate::child_result_delivery::{self, ChildResultDeliveries};
use dure_app::{
    AgentGoalPutRequestV1, AgentGoalStatusV1, AgentGoalStore as _, AgentGoalWriter,
    AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1, AgentUnfinishedCauseV1,
    AgentUnfinishedTriggerV1, ChildResultNotifyV1, PullRequestEventKindV1,
    PullRequestEventSubjectV1, PullRequestEventV1, PullRequestRefV1,
};

async fn request(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec!["agent_unfinished.v1".into()];
    wire.body = body;
    dispatch(state, &wire).await
}

fn refused(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn named(agent: &str) -> AgentChangeEvent {
    AgentChangeEvent::Changed(vec![AgentIdV1::new(agent).unwrap()])
}

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

async fn stop_agent(state: &ServiceState, agent_id: &AgentIdV1, op_suffix: &str) {
    let observed = read_from(&state.store, agent_id).await.unwrap();
    let AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = observed
    else {
        panic!("expected stable runtime for {agent_id}");
    };
    let intent = AgentRuntimeCloseIntentV1 {
        schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
        operation_id: OperationIdV1::new(format!("unfinished-stop-{op_suffix}")).unwrap(),
        idempotency_key: format!("unfinished-stop-key-{op_suffix}"),
        source: *selection,
        source_authority: *authority,
        stopped_transition: None,
        requested_at_ms: now_ms().unwrap(),
    };
    let close = state
        .store
        .admit_agent_runtime_close(&intent)
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
            schema_version: 1,
            operation_id: close.intent.operation_id,
            expected_journal_revision: close.journal_revision,
            advance: AgentRuntimeCloseAdvanceV1::Stopped,
            advanced_at_ms: now_ms().unwrap(),
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn chat_failure_dismissal_subscription_and_validation_work_end_to_end() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (mut failed, _) = chat_agent(&state, "agent-fail", "Fail", "conv-fail", "int-fail").await;
    let (mut clean, _) =
        chat_agent(&state, "agent-clean", "Clean", "conv-clean", "int-clean").await;

    clean
        .commit(
            &state,
            vec![
                clean.message("c-u", AgentTimelineMessageRoleV1::User, "hi"),
                clean.lifecycle("c-s", AgentTimelineLifecycleStateV1::TurnStarted),
                clean.message("c-a", AgentTimelineMessageRoleV1::Assistant, "All done."),
                clean.lifecycle("c-done", AgentTimelineLifecycleStateV1::TurnCompleted),
            ],
        )
        .await;

    failed
        .commit(
            &state,
            vec![
                failed.message("f-u", AgentTimelineMessageRoleV1::User, "fix it"),
                failed.lifecycle("f-s", AgentTimelineLifecycleStateV1::TurnStarted),
                failed.message(
                    "f-a",
                    AgentTimelineMessageRoleV1::Assistant,
                    "Started investigating. Blocked on missing env var.",
                ),
                failed.lifecycle("f-fail", AgentTimelineLifecycleStateV1::TurnFailed),
            ],
        )
        .await;

    let listed = request(
        &state,
        agent_unfinished::LIST_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentIds": ["agent-clean", "agent-fail", "agent-fail"],
        }),
    )
    .await
    .unwrap();
    let entries = listed["unfinished"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["agentId"], "agent-fail");
    assert_eq!(entries[0]["trigger"], "ended");
    assert_eq!(entries[0]["cause"], "error");
    assert_eq!(entries[0]["lastSentence"], "Blocked on missing env var.");
    let episode = entries[0]["episode"].as_str().unwrap().to_owned();

    // Dismissing hides the episode, announces once, and is idempotent.
    let mut changes = state.agent_unfinished.feed();
    let dismissed = request(
        &state,
        agent_unfinished::DISMISS_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": "agent-fail",
            "episode": episode,
        }),
    )
    .await
    .unwrap();
    assert_eq!(dismissed["changed"], true);
    assert_eq!(changes.next().await.unwrap(), named("agent-fail"));

    let repeated = request(
        &state,
        agent_unfinished::DISMISS_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": "agent-fail",
            "episode": episode,
        }),
    )
    .await
    .unwrap();
    assert_eq!(repeated["changed"], false);

    let after_dismiss = request(
        &state,
        agent_unfinished::LIST_OPERATION,
        json!({ "schemaVersion": 1, "agentIds": ["agent-fail"] }),
    )
    .await
    .unwrap();
    assert_eq!(after_dismiss["unfinished"], json!([]));

    // A later failure starts a new episode that shows up again.
    failed
        .commit(
            &state,
            vec![
                failed.lifecycle("f-s2", AgentTimelineLifecycleStateV1::TurnStarted),
                failed.lifecycle("f-fail2", AgentTimelineLifecycleStateV1::TurnFailed),
            ],
        )
        .await;
    let next_listed = request(
        &state,
        agent_unfinished::LIST_OPERATION,
        json!({ "schemaVersion": 1, "agentIds": ["agent-fail"] }),
    )
    .await
    .unwrap();
    let next_entries = next_listed["unfinished"].as_array().unwrap();
    assert_eq!(next_entries.len(), 1);
    assert_ne!(next_entries[0]["episode"].as_str(), Some(episode.as_str()));

    // Request validation & unknown agent refusal.
    assert_eq!(
        refused(
            request(
                &state,
                agent_unfinished::DISMISS_OPERATION,
                json!({ "schemaVersion": 1, "agentId": "agent-missing", "episode": "ep-1" }),
            )
            .await,
        ),
        "agent_unfinished_agent_not_found"
    );
    let too_many: Vec<String> = (0..=MAX_AGENTS).map(|i| format!("agent-{i}")).collect();
    for (op, body) in [
        (
            agent_unfinished::LIST_OPERATION,
            json!({ "schemaVersion": 2, "agentIds": ["agent-fail"] }),
        ),
        (
            agent_unfinished::LIST_OPERATION,
            json!({ "schemaVersion": 1, "agentIds": [] }),
        ),
        (
            agent_unfinished::LIST_OPERATION,
            json!({ "schemaVersion": 1, "agentIds": too_many }),
        ),
        (
            agent_unfinished::DISMISS_OPERATION,
            json!({ "schemaVersion": 1, "agentId": "agent-fail", "episode": "" }),
        ),
        (
            agent_unfinished::DISMISS_OPERATION,
            json!({ "schemaVersion": 1, "agentId": "agent-fail", "episode": "bad\nepisode" }),
        ),
    ] {
        assert_eq!(
            refused(request(&state, op, body).await),
            "agent_unfinished_request_invalid",
            "expected invalid for {op}"
        );
    }
}

#[tokio::test]
async fn subscriber_hears_dismissal_over_persistent_socket() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    known_agent(&state, "agent-sub", "project-one").await;
    let state = Arc::new(state);
    let sub_req = json!({
        "schemaVersion": 1,
        "apiVersion": BACKEND_PROTOCOL_API,
        "kind": BACKEND_REQUEST_KIND,
        "requestId": "unfinished-sub",
        "operation": agent_unfinished::SUBSCRIBE_OPERATION,
        "expected": {
            "backendId": state.descriptor.backend_id,
            "generation": state.descriptor.generation,
            "protocol": {
                "minimum": { "major": 1, "minor": 0 },
                "maximum": { "major": 1, "minor": 0 }
            },
            "requiredCapabilities": ["agent_unfinished.v1", "backend.connection.persistent"]
        },
        "body": { "schemaVersion": 1 },
        "connection": { "mode": "persistent_v1" }
    });
    let (mut client, server) = tokio::io::duplex(16 * 1024);
    let handle = tokio::spawn({
        let state = Arc::clone(&state);
        async move {
            let _ = handle_connection(state, server).await;
        }
    });
    client
        .write_all(format!("{sub_req}\n").as_bytes())
        .await
        .unwrap();
    let mut lines = BufReader::new(client).lines();
    let ack = timeout(Duration::from_secs(5), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(ack.contains("\"ok\":true"), "ack was {ack}");

    request(
        &state,
        agent_unfinished::DISMISS_OPERATION,
        json!({ "schemaVersion": 1, "agentId": "agent-sub", "episode": "stopped:op-1" }),
    )
    .await
    .unwrap();
    let event = timeout(Duration::from_secs(5), lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(
        event.contains("agent_unfinished.changes") && event.contains("agent-sub"),
        "event was {event}"
    );
    drop(lines);
    let _ = handle.await;
}

#[tokio::test]
async fn chat_rest_requires_one_hour_and_excludes_left_ended_and_pending_requests() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (mut canceled, _) = chat_agent(&state, "agent-cancel", "C", "conv-c", "int-c").await;
    let (mut zero_turn, _) = chat_agent(&state, "agent-zero", "Z", "conv-z", "int-z").await;
    let (mut left_ended, _) = chat_agent(&state, "agent-left", "L", "conv-l", "int-l").await;

    canceled
        .commit(
            &state,
            vec![
                canceled.message("c1", AgentTimelineMessageRoleV1::User, "work"),
                canceled.lifecycle("c2", AgentTimelineLifecycleStateV1::TurnStarted),
                canceled.lifecycle("c3", AgentTimelineLifecycleStateV1::TurnCanceled),
            ],
        )
        .await;
    let cancel_t = canceled.at_ms();
    // Before 1h: not unfinished.
    assert_eq!(
        agent_unfinished::evaluate(&state, &canceled.binding.agent_id, None, cancel_t + 60_000)
            .await
            .unwrap(),
        None
    );
    // At 1h: Rested with CutOff.
    let rested = agent_unfinished::evaluate(
        &state,
        &canceled.binding.agent_id,
        None,
        cancel_t + REST_AFTER_MS,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(rested.trigger, AgentUnfinishedTriggerV1::Rested);
    assert_eq!(rested.cause, Some(AgentUnfinishedCauseV1::CutOff));

    // Zero completed turns: None before 1h, Rested + NoCompletedTurn at 1h.
    let zero_t = zero_turn.binding.updated_at_ms;
    assert_eq!(
        agent_unfinished::evaluate(&state, &zero_turn.binding.agent_id, None, zero_t + 10_000)
            .await
            .unwrap(),
        None
    );
    let zero_rested = agent_unfinished::evaluate(
        &state,
        &zero_turn.binding.agent_id,
        None,
        zero_t + REST_AFTER_MS,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(zero_rested.trigger, AgentUnfinishedTriggerV1::Rested);
    assert_eq!(
        zero_rested.cause,
        Some(AgentUnfinishedCauseV1::NoCompletedTurn)
    );

    // Pending approval excludes it immediately.
    zero_turn
        .commit(
            &state,
            vec![zero_turn.ask("req-1", dure_app::AgentPendingRequestKindV1::Permission)],
        )
        .await;
    assert_eq!(
        agent_unfinished::evaluate(
            &state,
            &zero_turn.binding.agent_id,
            None,
            zero_t + 2 * REST_AFTER_MS,
        )
        .await
        .unwrap(),
        None
    );

    // Clean completed turn followed by LEFT_ENDED backend-down exit is never unfinished.
    left_ended
        .commit(
            &state,
            vec![
                left_ended.message("l1", AgentTimelineMessageRoleV1::User, "hi"),
                left_ended.lifecycle("l2", AgentTimelineLifecycleStateV1::TurnStarted),
                left_ended.message("l3", AgentTimelineMessageRoleV1::Assistant, "Done."),
                left_ended.lifecycle("l4", AgentTimelineLifecycleStateV1::TurnCompleted),
                left_ended.session_ended(
                    "l5",
                    json!({ "reason": crate::agent_conversation_outcome::LEFT_ENDED }),
                ),
            ],
        )
        .await;
    assert_eq!(
        agent_unfinished::evaluate(
            &state,
            &left_ended.binding.agent_id,
            None,
            left_ended.at_ms() + 2 * REST_AFTER_MS,
        )
        .await
        .unwrap(),
        None
    );
}

#[tokio::test]
async fn explicit_stop_reports_only_with_dirty_worktree_excludes_pr_merged_and_enriches_parent_notice()
 {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &[]).await;
    let lead_id = lead.lead.binding.agent_id.clone();
    let repo = register_child_project(&state).await;
    // Add a bare origin remote so unpushed commits are detectable.
    let origin = tempfile::tempdir().unwrap();
    run_git(origin.path(), &["init", "--bare"]);
    run_git(
        repo.path(),
        &["remote", "add", "origin", origin.path().to_str().unwrap()],
    );
    let head_branch = run_git(repo.path(), &["rev-parse", "--abbrev-ref", "HEAD"]);
    run_git(repo.path(), &["push", "-u", "origin", &head_branch]);
    let base_sha = run_git(repo.path(), &["rev-parse", "HEAD"]);

    let receipt = spawn_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-dirty",
            "idempotencyKey": "unfinished-dirty-stop",
            "worktree": {
                "kind": "dedicated",
                "baseCommitSha": base_sha,
                "branch": "agent/unfinished-dirty"
            }
        }),
    )
    .await;
    let agent_id = receipt.plan.agent_id.clone();
    let workspace = state
        .store
        .workspace(&receipt.plan.workspace_id)
        .await
        .unwrap()
        .unwrap();
    let worktree_path = Path::new(&workspace.root_path);

    // Explicitly stop while worktree is clean -> NOT unfinished.
    stop_agent(&state, &agent_id, "dirty-1").await;
    let clean_eval = agent_unfinished::evaluate(&state, &agent_id, None, now_ms().unwrap())
        .await
        .unwrap();
    assert_eq!(clean_eval, None);

    // Edit a tracked file in the dedicated worktree -> trigger: stopped, 1 uncommitted file.
    let tracked = run_git(worktree_path, &["ls-files"])
        .lines()
        .next()
        .unwrap()
        .to_owned();
    std::fs::write(worktree_path.join(&tracked), "changed-by-agent\n").unwrap();

    let dirty_eval = agent_unfinished::evaluate(&state, &agent_id, None, now_ms().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(dirty_eval.trigger, AgentUnfinishedTriggerV1::Stopped);
    assert_eq!(dirty_eval.cause, None);
    let wt = dirty_eval.worktree.as_ref().unwrap();
    assert_eq!(wt.uncommitted_files, 1);
    assert_eq!(wt.unpushed_commits, 0);

    // Point A: child_result_delivery enriches the single "was stopped" notice in place.
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let notice = state
        .store
        .child_result_notice(&receipt.operation_id)
        .await
        .unwrap()
        .unwrap();
    let body = notice
        .pending
        .as_ref()
        .or(notice.heard_part.as_ref())
        .map(|p| p.markdown.as_str())
        .unwrap_or("");
    assert!(
        body.contains("was stopped")
            && body.contains("Unfinished work in its worktree: 1 changed file not committed."),
        "expected enriched stop notice, got: {body}"
    );
    // Tick again: never sends a second parent message for an explicit stop.
    deliveries.minutes_later(90);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let inputs = state
        .store
        .latest_inputs_with_prefix(
            &lead.lead.binding.interaction_session_id,
            "child-unfinished-",
        )
        .await
        .unwrap();
    assert!(
        inputs.is_empty(),
        "explicit stop must not send a second unfinished notice: {inputs:?}"
    );

    // Committing without pushing reports 1 unpushed commit on the branch.
    run_git(worktree_path, &["add", &tracked]);
    run_git(worktree_path, &["commit", "-m", "agent commit"]);
    let unpushed_eval = agent_unfinished::evaluate(&state, &agent_id, None, now_ms().unwrap())
        .await
        .unwrap()
        .unwrap();
    let wt2 = unpushed_eval.worktree.as_ref().unwrap();
    assert_eq!(wt2.uncommitted_files, 0);
    assert_eq!(wt2.unpushed_commits, 1);
    assert_eq!(wt2.branch.as_deref(), Some("agent/unfinished-dirty"));

    // Once pr.merged is recorded for the agent, it is excluded completely.
    let now = now_ms().unwrap();
    state
        .store
        .record_pull_request_events(&[PullRequestEventV1::observed(
            PullRequestEventKindV1::Merged,
            PullRequestRefV1 {
                repository: "example/repo".into(),
                number: 42,
                url: "https://github.com/example/repo/pull/42".into(),
                head_branch: "agent/unfinished-dirty".into(),
            },
            PullRequestEventSubjectV1 {
                agent_id: agent_id.clone(),
                run: receipt.operation_id.clone(),
            },
            now,
            now,
        )])
        .await
        .unwrap();
    assert_eq!(
        agent_unfinished::evaluate(&state, &agent_id, None, now)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn rested_child_with_unreported_unfinished_work_sends_one_notice_across_restart() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &["worker-rest"]).await;
    let child_id = lead.children[0].binding.agent_id.clone();
    let child_op = lead.runs[0].operation_id.clone();
    let child_auth = &lead.children[0];

    // Policy holds back TurnCompleted (notify = attention), and child sat idle
    // for 2 hours with 0 completed turns.
    state
        .store
        .put_child_result_policy(&dure_app::ChildResultPolicyV1 {
            schema_version: 1,
            operation_id: child_op.clone(),
            notify: ChildResultNotifyV1::Attention,
            updated_at_ms: now_ms().unwrap(),
        })
        .await
        .unwrap();
    lead.report(&state, 0, "waiting", ("none", None), "0");
    // Record terminal observation 2 hours in the past so evaluate() sees >= 1h rest.
    let two_hours_ago = now_ms().unwrap() - 2 * REST_AFTER_MS;
    let runtime_state: crate::hmux_session_inspection::AgentRuntimeState =
        serde_json::from_value(json!({
            "terminal_epoch": child_auth.terminal_epoch,
            "revision": "3",
            "observed_through_output_seq": "1",
            "turn_completed_count": "0",
            "source": "provider_event",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "none",
            "attention_id": null,
            "background_work": false
        }))
        .unwrap();
    state.agent_unfinished.record_terminal_state(
        &child_id,
        &child_auth.terminal_epoch,
        &runtime_state,
        two_hours_ago,
    );

    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let inputs = state
        .store
        .latest_inputs_with_prefix(
            &lead.lead.binding.interaction_session_id,
            "child-unfinished-",
        )
        .await
        .unwrap();
    assert_eq!(inputs.len(), 1, "expected one unfinished notice to lead");

    // Simulated control-plane restart: fresh ChildResultDeliveries never sends a duplicate.
    let mut restarted = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut restarted)
        .await
        .unwrap();
    let after_restart = state
        .store
        .latest_inputs_with_prefix(
            &lead.lead.binding.interaction_session_id,
            "child-unfinished-",
        )
        .await
        .unwrap();
    assert_eq!(after_restart, inputs, "must not duplicate across restart");
}

#[tokio::test]
async fn active_goal_and_archived_zero_turn_terminal_and_rest_deadline_sweep_behave_accurately() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;

    // 1. Active goal excludes a failed Chat agent even after TurnFailed.
    let (mut with_goal, _) = chat_agent(&state, "agent-goal", "G", "conv-g", "int-g").await;
    with_goal
        .commit(
            &state,
            vec![
                with_goal.message("g1", AgentTimelineMessageRoleV1::User, "work"),
                with_goal.lifecycle("g2", AgentTimelineLifecycleStateV1::TurnStarted),
                with_goal.lifecycle("g3", AgentTimelineLifecycleStateV1::TurnFailed),
            ],
        )
        .await;
    let now = now_ms().unwrap();
    state
        .store
        .put_agent_goal(
            &AgentGoalPutRequestV1 {
                schema_version: 1,
                agent_id: with_goal.binding.agent_id.clone(),
                expected_revision: 0,
                idempotency_key: "unfinished-active-goal".into(),
                objective: "Continue overnight".into(),
                status: AgentGoalStatusV1::Active,
                detail: None,
            },
            AgentGoalWriter::Person,
            now,
        )
        .await
        .unwrap();
    assert_eq!(
        agent_unfinished::evaluate(&state, &with_goal.binding.agent_id, None, now)
            .await
            .unwrap(),
        None
    );

    // 2. Chat agent evaluated before 1h schedules a rest deadline; sweeping past it announces once.
    let (zero_chat, _) = chat_agent(&state, "agent-due", "D", "conv-d", "int-d").await;
    let zero_t = zero_chat.binding.updated_at_ms;
    let mut changes = state.agent_unfinished.feed();
    assert_eq!(
        agent_unfinished::evaluate(&state, &zero_chat.binding.agent_id, None, zero_t + 1_000)
            .await
            .unwrap(),
        None
    );
    // zero_t + REST_AFTER_MS is far in the past compared to wall clock now_ms().
    state.agent_unfinished.sweep_due_rests();
    assert_eq!(changes.next().await.unwrap(), named("agent-due"));

    // 3. Observed 0-turn terminal retains NoCompletedTurn cause after HostAbsences archives it.
    let lead = BusyLead::start(&state, &["worker-arch"]).await;
    let term_id = lead.children[0].binding.agent_id.clone();
    let term_auth = &lead.children[0];
    let runtime_state: crate::hmux_session_inspection::AgentRuntimeState =
        serde_json::from_value(json!({
            "terminal_epoch": term_auth.terminal_epoch,
            "revision": "3",
            "observed_through_output_seq": "1",
            "turn_completed_count": "0",
            "source": "provider_event",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "none",
            "attention_id": null,
            "background_work": false
        }))
        .unwrap();
    state.agent_unfinished.record_terminal_state(
        &term_id,
        &term_auth.terminal_epoch,
        &runtime_state,
        now,
    );
    state.host_absences.record(term_auth);
    let archived = agent_unfinished::evaluate(&state, &term_id, None, now)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(archived.trigger, AgentUnfinishedTriggerV1::Ended);
    assert_eq!(
        archived.cause,
        Some(AgentUnfinishedCauseV1::NoCompletedTurn)
    );
}

#[tokio::test]
async fn transient_unknown_after_delivered_error_does_not_send_duplicate_unfinished_notice() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &["worker-err"]).await;
    let child_id = lead.children[0].binding.agent_id.clone();
    let child_auth = &lead.children[0];

    let past = now_ms().unwrap() - 120_000;
    lead.report(&state, 0, "waiting", ("error", Some("err-1")), "0");
    let runtime_state: crate::hmux_session_inspection::AgentRuntimeState =
        serde_json::from_value(json!({
            "terminal_epoch": child_auth.terminal_epoch,
            "revision": "3",
            "observed_through_output_seq": "1",
            "turn_completed_count": "0",
            "source": "provider_event",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "error",
            "attention_id": "err-1",
            "attention_since_unix_ms": past as u64,
            "background_work": false
        }))
        .unwrap();
    state.agent_unfinished.record_terminal_state(
        &child_id,
        &child_auth.terminal_epoch,
        &runtime_state,
        past,
    );

    // Deliver the normal Error outcome once recovery settling passes.
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    deliveries.minutes_later(2);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();

    // Hold the agent_operations lock so observe_child returns Observation::Unknown.
    let _busy = state.agent_operations.acquire(&child_id).await;
    deliveries.minutes_later(10);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();

    let inputs = state
        .store
        .latest_inputs_with_prefix(
            &lead.lead.binding.interaction_session_id,
            "child-unfinished-",
        )
        .await
        .unwrap();
    assert!(
        inputs.is_empty(),
        "must not send a duplicate unfinished notice on transient Unknown after Error: {inputs:?}"
    );
}
