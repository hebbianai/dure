use std::path::Path;
use std::process::Command;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::time::{Duration, timeout};

use super::child_result_delivery_tests::{
    BusyLead, PARENT_SESSION, PARENT_WORKSPACE, apply_registered_child, chat_agent, report_child,
    spawn_registered_child,
};
use super::*;
use crate::agent_change_feed::AgentChangeEvent;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::agent_unfinished::{self, MAX_AGENTS, REST_AFTER_MS};
use crate::child_result_delivery::{self, ChildResultDeliveries};
use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentExecutionProfileV1, AgentGoalPutRequestV1,
    AgentGoalStatusV1, AgentGoalStore as _, AgentGoalWriter, AgentInteractionProfileV1,
    AgentProviderConversationPlanV1, AgentProviderRuntimeFenceV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeReplacementV1, AgentRuntimeSourceStopPolicyV1,
    AgentRuntimeTransitionAdvanceRequestV1, AgentRuntimeTransitionAdvanceV1,
    AgentRuntimeTransitionIntentV1, AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1,
    AgentUnfinishedCauseV1, AgentUnfinishedTriggerV1, ChildResultNotifyV1, PullRequestEventKindV1,
    PullRequestEventSubjectV1, PullRequestEventV1, PullRequestRefV1,
    agent_runtime_native_launch_identity_v1,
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

fn child_project_root(state: &ServiceState) -> std::path::PathBuf {
    crate::project_catalog::load_project_catalog(&state.projects_catalog_path)
        .unwrap()
        .project("child-result-project")
        .unwrap()
        .root()
        .to_path_buf()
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

fn terminal_waiting_state(
    epoch: &str,
    turns: &str,
) -> crate::hmux_session_inspection::AgentRuntimeState {
    serde_json::from_value(json!({
        "terminal_epoch": epoch,
        "revision": "3",
        "observed_through_output_seq": "1",
        "turn_completed_count": turns,
        "source": "provider_event",
        "lifecycle": "running",
        "activity": "waiting",
        "attention": "none",
        "attention_id": null,
        "background_work": false
    }))
    .unwrap()
}

/// Puts a Stable agent into a dormant resting (`is_resting() == true`)
/// transition at `at_ms`. Backdates the selection if `at_ms` precedes it.
async fn hibernate_agent(state: &ServiceState, agent_id: &AgentIdV1, op_suffix: &str, at_ms: i64) {
    let observed = read_from(&state.store, agent_id).await.unwrap();
    let AgentRuntimeObservedV1::Stable {
        mut selection,
        authority,
    } = observed
    else {
        panic!("expected stable runtime for {agent_id}");
    };
    if at_ms < selection.updated_at_ms {
        selection.updated_at_ms = at_ms;
        let json_str = serde_json::to_string(&*selection).unwrap();
        let pool = sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
        )
        .await
        .unwrap();
        sqlx::query(
            "UPDATE agent_runtime_selections SET selection_json = ?1, updated_at_ms = ?2 WHERE agent_id = ?3",
        )
        .bind(json_str)
        .bind(at_ms)
        .bind(agent_id.as_str())
        .execute(&pool)
        .await
        .unwrap();
    }
    let provider_conversation_ref = AgentProviderConversationPlanV1::from_option(
        authority.provider_conversation_ref().map(str::to_owned),
    )
    .unwrap();
    let op = OperationIdV1::new(format!("unfinished-hib-{op_suffix}")).unwrap();
    let admitted = state
        .store
        .admit_deferred_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: op.clone(),
            idempotency_key: format!("unfinished-hib-key-{op_suffix}"),
            source: (*selection).clone(),
            source_authority: *authority,
            source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref,
            target_interaction_profile: selection.interaction_profile,
            target_execution_profile: selection.execution_profile.clone(),
            target_launch_selection: None,
            workspace_move: None,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
            requested_at_ms: at_ms,
        })
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: op,
            expected_journal_revision: admitted.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: at_ms,
        })
        .await
        .unwrap();
}

/// Moves a Stable native terminal agent to another account and a new Host
/// generation (`new_epoch`) via a committed runtime transition.
async fn move_native_agent_to_new_host(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    op_suffix: &str,
    new_epoch: &str,
    account: &str,
    at_ms: i64,
) -> AgentCheckpointBindingAuthorityV1 {
    let observed = read_from(&state.store, agent_id).await.unwrap();
    let AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = observed
    else {
        panic!("expected stable runtime for {agent_id}");
    };
    let AgentRuntimeBindingAuthorityV1::NativeCli {
        authority: source_auth,
    } = *authority
    else {
        panic!("expected native runtime for {agent_id}");
    };
    let op = OperationIdV1::new(format!("unfinished-move-{op_suffix}")).unwrap();
    let target_id = agent_runtime_native_launch_identity_v1(&op);
    let at_ms = at_ms
        .max(selection.updated_at_ms + 1)
        .max(source_auth.updated_at_ms + 1);
    let mut target_auth = source_auth.clone();
    target_auth.binding.session_id = target_id.session_id;
    target_auth.binding.credential_reference_id = Some(account.into());
    target_auth.binding.binding_generation += 1;
    target_auth.terminal_epoch = new_epoch.into();
    target_auth.updated_at_ms = at_ms;

    let conv = AgentProviderConversationPlanV1::from_option(
        source_auth.binding.provider_conversation_id.clone(),
    )
    .unwrap();
    state
        .store
        .admit_agent_runtime_transition(&AgentRuntimeTransitionIntentV1 {
            schema_version: 1,
            operation_id: op.clone(),
            idempotency_key: format!("unfinished-move-key-{op_suffix}"),
            source: *selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_auth,
            },
            source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
            provider_conversation_ref: conv,
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: account.into(),
                credential_generation: Some(format!("{account}-gen")),
            },
            target_launch_selection: None,
            workspace_move: None,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            target_provider_id: None,
            requested_at_ms: at_ms,
        })
        .await
        .unwrap();
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&target_auth)
        .await
        .unwrap();
    for (rev, advance) in [
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
        AgentRuntimeTransitionAdvanceV1::TargetStarted {
            authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: target_auth.clone(),
            }),
            launch_idempotency_key: Some(target_id.launch_idempotency_key),
            workspace: None,
        },
        AgentRuntimeTransitionAdvanceV1::Committed,
    ]
    .into_iter()
    .enumerate()
    {
        state
            .store
            .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: 1,
                operation_id: op.clone(),
                expected_journal_revision: i64::try_from(rev).unwrap() + 1,
                advance,
                advanced_at_ms: at_ms,
            })
            .await
            .unwrap();
    }
    target_auth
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
    let (mut client, server) = tokio::net::UnixStream::pair().unwrap();
    let handle = tokio::spawn({
        let state = Arc::clone(&state);
        async move {
            let _ = handle_connection(state, server.into()).await;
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
    assert!(
        ack.contains("\"requestId\":\"unfinished-sub\"")
            && ack.contains("\"result\":{\"schemaVersion\":1}"),
        "ack was {ack}"
    );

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

    // Zero completed turns after a first user message: None before 1h, Rested + NoCompletedTurn at 1h.
    zero_turn
        .commit(
            &state,
            vec![zero_turn.message("z1", AgentTimelineMessageRoleV1::User, "start work")],
        )
        .await;
    let zero_t = zero_turn.at_ms();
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
    let repo_root = child_project_root(&state);
    // Add a bare origin remote so unpushed commits are detectable.
    let origin = tempfile::tempdir().unwrap();
    run_git(origin.path(), &["init", "--bare"]);
    run_git(
        &repo_root,
        &["remote", "add", "origin", origin.path().to_str().unwrap()],
    );
    let head_branch = run_git(&repo_root, &["rev-parse", "--abbrev-ref", "HEAD"]);
    run_git(&repo_root, &["push", "-u", "origin", &head_branch]);
    let base_sha = run_git(&repo_root, &["rev-parse", "HEAD"]);

    let receipt = spawn_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-dirty",
            "idempotencyKey": "unfinished-dirty-stop",
            "worktree": {
                "kind": "dedicated",
                "base_commit_sha": base_sha,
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
    let lead = BusyLead::start(&state, &[]).await;
    let lead_id = lead.lead.binding.agent_id.clone();
    let receipt = apply_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-rest",
            "idempotencyKey": "unfinished-rest-prompted",
        }),
        Some("fix the bug"),
    )
    .await;
    assert_eq!(receipt.state, dure_app::AgentSpawnJournalStateV1::Succeeded);
    let child_id = receipt.plan.agent_id.clone();
    let child_op = receipt.operation_id.clone();
    let child_auth = state
        .store
        .agent_checkpoint_binding_authority(&child_id)
        .await
        .unwrap()
        .unwrap();

    // Policy holds back TurnCompleted (notify = attention), and prompted child
    // sat idle for 2 hours with 0 completed turns.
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
    report_child(&state, &child_auth, "ready", "waiting", ("none", None), "0");
    // Record terminal observation 2 hours in the past so evaluate() sees >= 1h rest.
    let two_hours_ago = now_ms().unwrap() - 2 * REST_AFTER_MS;
    let runtime_state = terminal_waiting_state(&child_auth.terminal_epoch, "0");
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

    // 2. Prompted Chat evaluated before 1h schedules a rest deadline; sweeping past it announces once.
    let (mut zero_chat, _) = chat_agent(&state, "agent-due", "D", "conv-d", "int-d").await;
    zero_chat
        .commit(
            &state,
            vec![zero_chat.message("d1", AgentTimelineMessageRoleV1::User, "hello")],
        )
        .await;
    let zero_t = zero_chat.at_ms();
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

    // 3. Observed 0-turn prompted terminal retains NoCompletedTurn cause after HostAbsences archives it.
    let lead = BusyLead::start(&state, &[]).await;
    let lead_id = lead.lead.binding.agent_id.clone();
    let receipt = apply_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-arch",
            "idempotencyKey": "unfinished-arch-prompted",
        }),
        Some("do the task"),
    )
    .await;
    let term_id = receipt.plan.agent_id.clone();
    let term_auth = state
        .store
        .agent_checkpoint_binding_authority(&term_id)
        .await
        .unwrap()
        .unwrap();
    let runtime_state = terminal_waiting_state(&term_auth.terminal_epoch, "0");
    state.agent_unfinished.record_terminal_state(
        &term_id,
        &term_auth.terminal_epoch,
        &runtime_state,
        now,
    );
    state.host_absences.record(&term_auth);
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

/// Point 2: Rest -> hibernate (and rest -> account move) preserves the episode
/// so a dismissal holds across hibernation, restart, and moving to a new Host
/// until a new turn actually runs, and the parent never receives a second
/// unfinished notice.
#[tokio::test]
async fn rest_then_hibernate_or_move_preserves_dismissal_and_parent_notice_until_new_turn() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 4], Vec::new()).await;
    let lead = BusyLead::start(&state, &[]).await;
    let lead_id = lead.lead.binding.agent_id.clone();
    let repo_root = child_project_root(&state);
    let base_sha = run_git(&repo_root, &["rev-parse", "HEAD"]);

    // 1. Terminal child rests 2h with dirty dedicated worktree -> dismiss ->
    //    hibernate -> restart -> still dismissed.
    let dismissed_receipt = spawn_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-dismiss-hib",
            "idempotencyKey": "unfinished-dismiss-hib",
            "worktree": {
                "kind": "dedicated",
                "base_commit_sha": base_sha,
                "branch": "agent/unfinished-dismiss-hib"
            }
        }),
    )
    .await;
    let dismissed_id = dismissed_receipt.plan.agent_id.clone();
    let dismissed_ws = state
        .store
        .workspace(&dismissed_receipt.plan.workspace_id)
        .await
        .unwrap()
        .unwrap();
    let tracked = run_git(Path::new(&dismissed_ws.root_path), &["ls-files"])
        .lines()
        .next()
        .unwrap()
        .to_owned();
    std::fs::write(
        Path::new(&dismissed_ws.root_path).join(&tracked),
        "dirty-1\n",
    )
    .unwrap();
    let auth1 = state
        .store
        .agent_checkpoint_binding_authority(&dismissed_id)
        .await
        .unwrap()
        .unwrap();
    let now = now_ms().unwrap();
    let two_hours_ago = now - 2 * REST_AFTER_MS;
    state.agent_unfinished.record_terminal_state(
        &dismissed_id,
        &auth1.terminal_epoch,
        &terminal_waiting_state(&auth1.terminal_epoch, "1"),
        two_hours_ago,
    );
    let rested = agent_unfinished::evaluate(&state, &dismissed_id, None, now)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rested.trigger, AgentUnfinishedTriggerV1::Rested);
    let episode = rested.episode.clone();

    request(
        &state,
        agent_unfinished::DISMISS_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": dismissed_id,
            "episode": episode,
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        agent_unfinished::evaluate(&state, &dismissed_id, None, now)
            .await
            .unwrap(),
        None
    );

    // Hibernate the agent and verify dismissal still holds before AND after restart.
    hibernate_agent(&state, &dismissed_id, "term-1", two_hours_ago).await;
    assert_eq!(
        agent_unfinished::evaluate(&state, &dismissed_id, None, now)
            .await
            .unwrap(),
        None,
        "dismissal must hold after rest -> hibernate"
    );
    state.agent_unfinished.clear_memory_for_restart_test();
    assert_eq!(
        agent_unfinished::evaluate(&state, &dismissed_id, None, now)
            .await
            .unwrap(),
        None,
        "dismissal must hold after rest -> hibernate -> backend restart"
    );

    // 2. Terminal moves to another account/Host without a new turn -> dismissal
    //    still holds (even after restart); once a new turn runs, it reappears.
    let moved_receipt = spawn_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-move-dismiss",
            "idempotencyKey": "unfinished-move-dismiss",
            "worktree": {
                "kind": "dedicated",
                "base_commit_sha": base_sha,
                "branch": "agent/unfinished-move-dismiss"
            }
        }),
    )
    .await;
    let moved_id = moved_receipt.plan.agent_id.clone();
    let moved_ws = state
        .store
        .workspace(&moved_receipt.plan.workspace_id)
        .await
        .unwrap()
        .unwrap();
    std::fs::write(
        Path::new(&moved_ws.root_path).join(&tracked),
        "dirty-move\n",
    )
    .unwrap();
    let moved_auth1 = state
        .store
        .agent_checkpoint_binding_authority(&moved_id)
        .await
        .unwrap()
        .unwrap();
    state.agent_unfinished.record_terminal_state(
        &moved_id,
        &moved_auth1.terminal_epoch,
        &terminal_waiting_state(&moved_auth1.terminal_epoch, "2"),
        two_hours_ago,
    );
    let moved_ep = agent_unfinished::evaluate(&state, &moved_id, None, now)
        .await
        .unwrap()
        .unwrap()
        .episode;
    request(
        &state,
        agent_unfinished::DISMISS_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": moved_id,
            "episode": moved_ep,
        }),
    )
    .await
    .unwrap();

    let moved_auth2 = move_native_agent_to_new_host(
        &state,
        &moved_id,
        "acct-switch",
        "epoch-moved-2",
        "acct-b",
        now,
    )
    .await;
    // Zero turns on the new Host (even after restart) -> still dismissed.
    state.agent_unfinished.clear_memory_for_restart_test();
    state.agent_unfinished.record_terminal_state(
        &moved_id,
        &moved_auth2.terminal_epoch,
        &terminal_waiting_state(&moved_auth2.terminal_epoch, "0"),
        two_hours_ago,
    );
    assert_eq!(
        agent_unfinished::evaluate(&state, &moved_id, None, now)
            .await
            .unwrap(),
        None,
        "dismissal must hold after account move with 0 new turns"
    );
    // Once a new turn completes on the new Host, it reappears with a new episode.
    state.agent_unfinished.record_terminal_state(
        &moved_id,
        &moved_auth2.terminal_epoch,
        &terminal_waiting_state(&moved_auth2.terminal_epoch, "1"),
        two_hours_ago,
    );
    let after_new_turn = agent_unfinished::evaluate(&state, &moved_id, None, now)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(after_new_turn.episode, moved_ep);

    // 3. Rest -> hibernate after a parent notice sends NO second parent message
    //    (same process or after a backend restart).
    let noticed_receipt = spawn_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-notice-hib",
            "idempotencyKey": "unfinished-notice-hib",
            "worktree": {
                "kind": "dedicated",
                "base_commit_sha": base_sha,
                "branch": "agent/unfinished-notice-hib"
            }
        }),
    )
    .await;
    let noticed_id = noticed_receipt.plan.agent_id.clone();
    let noticed_ws = state
        .store
        .workspace(&noticed_receipt.plan.workspace_id)
        .await
        .unwrap()
        .unwrap();
    std::fs::write(
        Path::new(&noticed_ws.root_path).join(&tracked),
        "dirty-notice\n",
    )
    .unwrap();
    state
        .store
        .put_child_result_policy(&dure_app::ChildResultPolicyV1 {
            schema_version: 1,
            operation_id: noticed_receipt.operation_id.clone(),
            notify: ChildResultNotifyV1::Attention,
            updated_at_ms: now,
        })
        .await
        .unwrap();
    let noticed_auth = state
        .store
        .agent_checkpoint_binding_authority(&noticed_id)
        .await
        .unwrap()
        .unwrap();
    report_child(
        &state,
        &noticed_auth,
        "ready",
        "waiting",
        ("none", None),
        "1",
    );
    state.agent_unfinished.record_terminal_state(
        &noticed_id,
        &noticed_auth.terminal_epoch,
        &terminal_waiting_state(&noticed_auth.terminal_epoch, "1"),
        two_hours_ago,
    );
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let first_inputs = state
        .store
        .latest_inputs_with_prefix(
            &lead.lead.binding.interaction_session_id,
            "child-unfinished-",
        )
        .await
        .unwrap();
    assert_eq!(first_inputs.len(), 1);

    // Child hibernates -> tick same process AND after simulated restart -> still 1 notice.
    hibernate_agent(&state, &noticed_id, "notice-1", two_hours_ago).await;
    deliveries.minutes_later(10);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    state.agent_unfinished.clear_memory_for_restart_test();
    let mut restarted = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut restarted)
        .await
        .unwrap();
    let after_hib = state
        .store
        .latest_inputs_with_prefix(
            &lead.lead.binding.interaction_session_id,
            "child-unfinished-",
        )
        .await
        .unwrap();
    assert_eq!(
        after_hib, first_inputs,
        "hibernation must not send a second unfinished notice to parent"
    );

    // 4. Chat rest -> hibernate also preserves the episode across dismissal.
    let (mut chat, _) = chat_agent(&state, "agent-chat-hib", "CH", "conv-ch", "int-ch").await;
    chat.commit(
        &state,
        vec![
            chat.message("ch1", AgentTimelineMessageRoleV1::User, "work"),
            chat.lifecycle("ch2", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.lifecycle("ch3", AgentTimelineLifecycleStateV1::TurnCanceled),
        ],
    )
    .await;
    let chat_id = chat.binding.agent_id.clone();
    let chat_at = chat.at_ms();
    let chat_rest = agent_unfinished::evaluate(&state, &chat_id, None, chat_at + 2 * REST_AFTER_MS)
        .await
        .unwrap()
        .unwrap();
    request(
        &state,
        agent_unfinished::DISMISS_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": chat_id,
            "episode": chat_rest.episode,
        }),
    )
    .await
    .unwrap();
    hibernate_agent(&state, &chat_id, "chat-1", chat_at + 100).await;
    assert_eq!(
        agent_unfinished::evaluate(&state, &chat_id, None, chat_at + 3 * REST_AFTER_MS)
            .await
            .unwrap(),
        None,
        "Chat dismissal must hold across rest -> hibernate"
    );
}

/// Point 3: When a parent (Chat OR Terminal) already heard `turn_completed:`,
/// subsequent hibernation with uncommitted work must NOT send "ended without a
/// result", including across a backend restart.
#[tokio::test]
async fn reported_turn_then_hibernate_sends_no_unfinished_notice_across_restart() {
    let (_root, state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (_parent_ctx, _) = prepare_exact_session_run(&state).await;
    let lead = BusyLead::start(&state, &[]).await;
    let lead_id = lead.lead.binding.agent_id.clone();
    let repo_root = child_project_root(&state);
    let base_sha = run_git(&repo_root, &["rev-parse", "HEAD"]);
    let now = now_ms().unwrap();
    let two_hours_ago = now - 2 * REST_AFTER_MS;

    // A. Terminal parent (Session): child finishes turn 1 -> reported -> dirty worktree -> hibernates -> restart.
    let term_child = spawn_registered_child(
        &state,
        json!({
            "parent": { "sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE },
            "agentName": "worker-term-parent",
            "idempotencyKey": "unfinished-reported-term-parent",
            "worktree": {
                "kind": "dedicated",
                "base_commit_sha": base_sha,
                "branch": "agent/unfinished-reported-term"
            }
        }),
    )
    .await;
    let term_child_id = term_child.plan.agent_id.clone();
    let term_child_auth = state
        .store
        .agent_checkpoint_binding_authority(&term_child_id)
        .await
        .unwrap()
        .unwrap();
    let term_ws = state
        .store
        .workspace(&term_child.plan.workspace_id)
        .await
        .unwrap()
        .unwrap();
    let tracked = run_git(Path::new(&term_ws.root_path), &["ls-files"])
        .lines()
        .next()
        .unwrap()
        .to_owned();

    report_child(
        &state,
        &term_child_auth,
        "ready",
        "waiting",
        ("none", None),
        "1",
    );
    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    assert!(
        state
            .store
            .terminal_child_result_already_sent(&term_child.operation_id)
            .await
            .unwrap(),
        "expected terminal parent to have recorded turn_completed"
    );

    // Dirty the worktree and hibernate the child 2 hours in the past.
    std::fs::write(Path::new(&term_ws.root_path).join(&tracked), "leftover\n").unwrap();
    hibernate_agent(&state, &term_child_id, "reported-term", two_hours_ago).await;
    // Same process AND simulated backend restart: no unfinished notice sent!
    deliveries.minutes_later(10);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    state.agent_unfinished.clear_memory_for_restart_test();
    let mut restarted = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut restarted)
        .await
        .unwrap();
    assert!(
        !state
            .store
            .terminal_child_unfinished_already_sent(&term_child.operation_id)
            .await
            .unwrap(),
        "terminal parent that already heard turn_completed must not hear unfinished after hibernate/restart"
    );

    // B. Chat parent: child finishes turn 1 -> reported -> dirty worktree -> hibernates -> restart.
    let chat_child = spawn_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-chat-parent",
            "idempotencyKey": "unfinished-reported-chat-parent",
            "worktree": {
                "kind": "dedicated",
                "base_commit_sha": base_sha,
                "branch": "agent/unfinished-reported-chat"
            }
        }),
    )
    .await;
    let chat_child_id = chat_child.plan.agent_id.clone();
    let chat_child_auth = state
        .store
        .agent_checkpoint_binding_authority(&chat_child_id)
        .await
        .unwrap()
        .unwrap();
    let chat_ws = state
        .store
        .workspace(&chat_child.plan.workspace_id)
        .await
        .unwrap()
        .unwrap();

    report_child(
        &state,
        &chat_child_auth,
        "ready",
        "waiting",
        ("none", None),
        "1",
    );
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    std::fs::write(
        Path::new(&chat_ws.root_path).join(&tracked),
        "leftover-chat\n",
    )
    .unwrap();
    hibernate_agent(&state, &chat_child_id, "reported-chat", two_hours_ago).await;
    deliveries.minutes_later(10);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    state.agent_unfinished.clear_memory_for_restart_test();
    let mut restarted_chat = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut restarted_chat)
        .await
        .unwrap();
    let chat_unfinished = state
        .store
        .latest_inputs_with_prefix(
            &lead.lead.binding.interaction_session_id,
            "child-unfinished-",
        )
        .await
        .unwrap();
    assert!(
        chat_unfinished.is_empty(),
        "Chat parent that already heard turn_completed must not hear unfinished after hibernate/restart: {chat_unfinished:?}"
    );
}

/// Point 4: `NoCompletedTurn` applies ONLY when a first message was actually
/// given and no turn ever finished across any Host generation or Chat epoch.
#[tokio::test]
async fn no_completed_turn_excludes_new_host_moved_chat_and_unprompted_agents() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &[]).await;
    let lead_id = lead.lead.binding.agent_id.clone();
    let now = now_ms().unwrap();
    let two_hours_ago = now - 2 * REST_AFTER_MS;

    // 1. Terminal opened with NO first message (prompt: None) resting 2h at 0 turns -> None.
    let unprompted_term = spawn_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-no-prompt",
            "idempotencyKey": "unfinished-no-prompt",
        }),
    )
    .await;
    let unprompted_id = unprompted_term.plan.agent_id.clone();
    let unprompted_auth = state
        .store
        .agent_checkpoint_binding_authority(&unprompted_id)
        .await
        .unwrap()
        .unwrap();
    state.agent_unfinished.record_terminal_state(
        &unprompted_id,
        &unprompted_auth.terminal_epoch,
        &terminal_waiting_state(&unprompted_auth.terminal_epoch, "0"),
        two_hours_ago,
    );
    assert_eq!(
        agent_unfinished::evaluate(&state, &unprompted_id, None, now)
            .await
            .unwrap(),
        None,
        "terminal with no first prompt must not report NoCompletedTurn"
    );

    // 2. Prompted terminal moved to a new Host (selection.revision = 2) resting
    //    2h at 0 turns on the new Host (even after restart) -> None.
    let moved_term = apply_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-finished-moved",
            "idempotencyKey": "unfinished-finished-moved",
        }),
        Some("implement the feature"),
    )
    .await;
    let moved_id = moved_term.plan.agent_id.clone();
    let moved_auth2 = move_native_agent_to_new_host(
        &state,
        &moved_id,
        "new-host",
        "epoch-new-host-2",
        "acct-c",
        now,
    )
    .await;
    state.agent_unfinished.clear_memory_for_restart_test();
    state.agent_unfinished.record_terminal_state(
        &moved_id,
        &moved_auth2.terminal_epoch,
        &terminal_waiting_state(&moved_auth2.terminal_epoch, "0"),
        two_hours_ago,
    );
    assert_eq!(
        agent_unfinished::evaluate(&state, &moved_id, None, now)
            .await
            .unwrap(),
        None,
        "finished terminal moved to a new Host starting at 0 turns must not report NoCompletedTurn"
    );

    // 3. Chat opened with NO first message resting 2h -> None.
    let (empty_chat, _) = chat_agent(&state, "agent-chat-empty", "E", "conv-e", "int-e").await;
    assert_eq!(
        agent_unfinished::evaluate(
            &state,
            &empty_chat.binding.agent_id,
            None,
            empty_chat.binding.updated_at_ms + 2 * REST_AFTER_MS,
        )
        .await
        .unwrap(),
        None,
        "Chat with no first message must not report NoCompletedTurn"
    );

    // 4. Chat that finished a turn, then got a new timeline/runtime on a move
    //    (0 rows in the new epoch) resting 2h -> None.
    let (mut moved_chat, _) = chat_agent(&state, "agent-chat-moved", "M", "conv-m", "int-m").await;
    moved_chat
        .commit(
            &state,
            vec![
                moved_chat.message("m1", AgentTimelineMessageRoleV1::User, "hi"),
                moved_chat.lifecycle("m2", AgentTimelineLifecycleStateV1::TurnStarted),
                moved_chat.message("m3", AgentTimelineMessageRoleV1::Assistant, "Done."),
                moved_chat.lifecycle("m4", AgentTimelineLifecycleStateV1::TurnCompleted),
            ],
        )
        .await;
    let moved_binding = state
        .store
        .replace_agent_interaction_runtime(&AgentRuntimeReplacementV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: moved_chat.binding.interaction_session_id.clone(),
            expected_binding_revision: moved_chat.binding.binding_revision,
            source: moved_chat.binding.runtime.clone(),
            source_execution_profile: moved_chat.binding.execution_profile.clone(),
            target: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-chat-moved".into(),
                provider_epoch: "provider-chat-moved".into(),
            },
            target_execution_profile: moved_chat.binding.execution_profile.clone(),
            provider_conversation_ref: Some("conv-m-moved".into()),
            replaced_at_ms: moved_chat.at_ms() + 10,
            target_provider_id: None,
        })
        .await
        .unwrap();
    assert_ne!(
        moved_binding.timeline_epoch, moved_chat.binding.timeline_epoch,
        "expected replacement to open a new timeline epoch"
    );
    assert_eq!(
        agent_unfinished::evaluate(
            &state,
            &moved_binding.agent_id,
            None,
            moved_binding.updated_at_ms + 2 * REST_AFTER_MS,
        )
        .await
        .unwrap(),
        None,
        "moved Chat with 0 rows in its new epoch must not report NoCompletedTurn"
    );
}

fn terminal_exited_state(
    epoch: &str,
    turns: &str,
) -> crate::hmux_session_inspection::AgentRuntimeState {
    serde_json::from_value(json!({
        "terminal_epoch": epoch,
        "revision": "4",
        "observed_through_output_seq": "1",
        "turn_completed_count": turns,
        "source": "provider_event",
        "lifecycle": "exited",
        "activity": "waiting",
        "attention": "none",
        "attention_id": null,
        "background_work": false
    }))
    .unwrap()
}

fn write_codex_rollout(
    profile_dir: &Path,
    conversation_id: &str,
    turn_id: &str,
    answer: &str,
) -> std::path::PathBuf {
    let dir = profile_dir.join("sessions/2026/12/28");
    std::fs::create_dir_all(&dir).unwrap();
    let rollout = dir.join(format!(
        "rollout-2026-12-28T00-00-00-{conversation_id}.jsonl"
    ));
    let lines = [
        json!({
            "type": "session_meta",
            "timestamp": "2026-12-28T00:00:00.000Z",
            "payload": { "id": conversation_id }
        }),
        json!({
            "type": "event_msg",
            "timestamp": "2026-12-28T00:00:01.000Z",
            "payload": { "type": "task_started", "turn_id": turn_id }
        }),
        json!({
            "type": "response_item",
            "timestamp": "2026-12-28T00:00:01.000Z",
            "payload": {
                "type": "message",
                "role": "user",
                "content": [{ "type": "input_text", "text": "do the work" }]
            }
        }),
        json!({
            "type": "event_msg",
            "timestamp": "2026-12-28T00:00:02.000Z",
            "payload": {
                "type": "task_complete",
                "turn_id": turn_id,
                "last_agent_message": answer
            }
        }),
    ];
    let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(&rollout, body).unwrap();
    rollout
}

async fn bind_codex_account_and_conversation(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    reference_id: &str,
    credential_generation: &str,
    conversation_id: &str,
) -> AgentCheckpointBindingAuthorityV1 {
    let mut auth = state
        .store
        .agent_checkpoint_binding_authority(agent_id)
        .await
        .unwrap()
        .unwrap();
    auth.binding.credential_reference_id = Some(reference_id.into());
    auth.binding.provider_conversation_id = Some(conversation_id.into());
    auth.binding.binding_generation += 1;
    auth.updated_at_ms += 1;
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&auth)
        .await
        .unwrap();
    let mut selection = state
        .store
        .agent_runtime_selection(agent_id)
        .await
        .unwrap()
        .unwrap();
    selection.execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: reference_id.into(),
        credential_generation: Some(credential_generation.into()),
    };
    let json_str = serde_json::to_string(&selection).unwrap();
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE agent_runtime_selections SET selection_json = ?1 WHERE agent_id = ?2")
        .bind(json_str)
        .bind(agent_id.as_str())
        .execute(&pool)
        .await
        .unwrap();
    auth
}

/// Before-merge item 1: Dismissing at rest holds when the agent later exits,
/// its Host is archived, or the person explicitly stops it without a new turn.
#[tokio::test]
async fn dismissal_at_rest_holds_across_exit_archive_and_stop_without_new_turn() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &[]).await;
    let lead_id = lead.lead.binding.agent_id.clone();
    let repo_root = child_project_root(&state);
    let base_sha = run_git(&repo_root, &["rev-parse", "HEAD"]);
    let now = now_ms().unwrap();
    let two_hours_ago = now - 2 * REST_AFTER_MS;

    // 1. Terminal dismissed at rest stays dismissed on exit, Host archive, and explicit stop.
    let receipt = spawn_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-dismiss-end",
            "idempotencyKey": "unfinished-dismiss-end",
            "worktree": {
                "kind": "dedicated",
                "base_commit_sha": base_sha,
                "branch": "agent/unfinished-dismiss-end"
            }
        }),
    )
    .await;
    let agent_id = receipt.plan.agent_id.clone();
    let ws = state
        .store
        .workspace(&receipt.plan.workspace_id)
        .await
        .unwrap()
        .unwrap();
    let tracked = run_git(Path::new(&ws.root_path), &["ls-files"])
        .lines()
        .next()
        .unwrap()
        .to_owned();
    std::fs::write(Path::new(&ws.root_path).join(&tracked), "dirty-end\n").unwrap();

    let auth = state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    state.agent_unfinished.record_terminal_state(
        &agent_id,
        &auth.terminal_epoch,
        &terminal_waiting_state(&auth.terminal_epoch, "1"),
        two_hours_ago,
    );
    let rested = agent_unfinished::evaluate(&state, &agent_id, None, now)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rested.trigger, AgentUnfinishedTriggerV1::Rested);
    request(
        &state,
        agent_unfinished::DISMISS_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": agent_id,
            "episode": rested.episode,
        }),
    )
    .await
    .unwrap();

    // Terminal exits with no new turn -> stays dismissed.
    state.agent_unfinished.record_terminal_state(
        &agent_id,
        &auth.terminal_epoch,
        &terminal_exited_state(&auth.terminal_epoch, "1"),
        now,
    );
    assert_eq!(
        agent_unfinished::evaluate(&state, &agent_id, None, now)
            .await
            .unwrap(),
        None,
        "dismissal at rest must hold when terminal exits without a new turn"
    );

    // Host is archived (both in-memory and after simulated restart) -> stays dismissed.
    state.host_absences.record(&auth);
    assert_eq!(
        agent_unfinished::evaluate(&state, &agent_id, None, now)
            .await
            .unwrap(),
        None,
        "dismissal at rest must hold when Host is archived"
    );
    state.agent_unfinished.clear_memory_for_restart_test();
    assert_eq!(
        agent_unfinished::evaluate(&state, &agent_id, None, now)
            .await
            .unwrap(),
        None,
        "dismissal at rest must hold when Host is archived after restart"
    );

    // Person explicitly stops the agent (with dirty dedicated worktree) -> stays dismissed.
    stop_agent(&state, &agent_id, "dismiss-end").await;
    assert_eq!(
        agent_unfinished::evaluate(&state, &agent_id, None, now)
            .await
            .unwrap(),
        None,
        "dismissal at rest must hold when person explicitly stops the agent"
    );

    // 2. Chat dismissed at rest stays dismissed when its session exits without a new turn.
    let (mut chat, _) = chat_agent(&state, "agent-chat-end", "CE", "conv-ce", "int-ce").await;
    chat.commit(
        &state,
        vec![
            chat.message("ce1", AgentTimelineMessageRoleV1::User, "work"),
            chat.lifecycle("ce2", AgentTimelineLifecycleStateV1::TurnStarted),
            chat.lifecycle("ce3", AgentTimelineLifecycleStateV1::TurnCanceled),
        ],
    )
    .await;
    let chat_id = chat.binding.agent_id.clone();
    let chat_t = chat.at_ms();
    let chat_rest = agent_unfinished::evaluate(&state, &chat_id, None, chat_t + 2 * REST_AFTER_MS)
        .await
        .unwrap()
        .unwrap();
    request(
        &state,
        agent_unfinished::DISMISS_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": chat_id,
            "episode": chat_rest.episode,
        }),
    )
    .await
    .unwrap();
    chat.commit(
        &state,
        vec![chat.session_ended("ce4", json!({ "reason": "provider_exited" }))],
    )
    .await;
    assert_eq!(
        agent_unfinished::evaluate(&state, &chat_id, None, chat.at_ms() + 1_000)
            .await
            .unwrap(),
        None,
        "Chat dismissal at rest must hold when the session exits without a new turn"
    );
}

/// Before-merge item 2: When a provider transcript was readable at dismissal
/// and at parent reporting, deleting the transcript file must not create a new
/// episode, re-show the dismissal, or send a second parent notice.
#[tokio::test]
async fn deleted_transcript_preserves_dismissal_and_parent_notice_across_restart() {
    let (root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let accounts = root.path().join("accounts");
    dure_private_files::create_private_directory(&accounts).unwrap();
    let profile_dir = accounts.join("codex-unfinished-tx");
    dure_private_files::create_private_directory(&profile_dir).unwrap();
    let registered = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "codex".into(),
                reference_id: "unfinished-tx-acct".into(),
                profile_directory_name: "codex-unfinished-tx".into(),
            },
        )
        .await
        .unwrap();

    let lead = BusyLead::start(&state, &[]).await;
    let lead_id = lead.lead.binding.agent_id.clone();
    let repo_root = child_project_root(&state);
    let base_sha = run_git(&repo_root, &["rev-parse", "HEAD"]);
    let now = now_ms().unwrap();
    let two_hours_ago = now - 2 * REST_AFTER_MS;

    // A. Dismissed with readable Codex transcript -> transcript file deleted ->
    //    dismissal holds live, after restart, and after hibernation.
    let dismissed_receipt = spawn_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-transcript-dismiss",
            "idempotencyKey": "unfinished-transcript-dismiss",
            "worktree": {
                "kind": "dedicated",
                "base_commit_sha": base_sha,
                "branch": "agent/unfinished-transcript-dismiss"
            }
        }),
    )
    .await;
    let dismissed_id = dismissed_receipt.plan.agent_id.clone();
    let dismissed_ws = state
        .store
        .workspace(&dismissed_receipt.plan.workspace_id)
        .await
        .unwrap()
        .unwrap();
    let tracked = run_git(Path::new(&dismissed_ws.root_path), &["ls-files"])
        .lines()
        .next()
        .unwrap()
        .to_owned();
    std::fs::write(
        Path::new(&dismissed_ws.root_path).join(&tracked),
        "dirty-tx-1\n",
    )
    .unwrap();

    let conv_a = "conv-unfinished-tx-a";
    let rollout_a = write_codex_rollout(&profile_dir, conv_a, "turn-a-1", "Halfway through.");
    let auth_a = bind_codex_account_and_conversation(
        &state,
        &dismissed_id,
        &registered.reference_id,
        &registered.credential_generation,
        conv_a,
    )
    .await;
    state.agent_unfinished.record_terminal_state(
        &dismissed_id,
        &auth_a.terminal_epoch,
        &terminal_waiting_state(&auth_a.terminal_epoch, "1"),
        two_hours_ago,
    );

    let with_tx = agent_unfinished::evaluate(&state, &dismissed_id, None, now)
        .await
        .unwrap()
        .unwrap();
    assert!(
        with_tx.episode.starts_with("rest:turn:"),
        "expected transcript-backed episode, got {}",
        with_tx.episode
    );
    assert_eq!(with_tx.last_sentence.as_deref(), Some("Halfway through."));

    request(
        &state,
        agent_unfinished::DISMISS_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": dismissed_id,
            "episode": with_tx.episode,
        }),
    )
    .await
    .unwrap();

    // Delete the transcript file and verify dismissal still holds (live, after restart, and hibernated).
    std::fs::remove_file(&rollout_a).unwrap();
    assert_eq!(
        agent_unfinished::evaluate(&state, &dismissed_id, None, now)
            .await
            .unwrap(),
        None,
        "dismissal must hold after transcript file disappears"
    );
    state.agent_unfinished.clear_memory_for_restart_test();
    state.agent_unfinished.record_terminal_state(
        &dismissed_id,
        &auth_a.terminal_epoch,
        &terminal_waiting_state(&auth_a.terminal_epoch, "1"),
        two_hours_ago,
    );
    assert_eq!(
        agent_unfinished::evaluate(&state, &dismissed_id, None, now)
            .await
            .unwrap(),
        None,
        "dismissal must hold after transcript file disappears and backend restarts"
    );
    hibernate_agent(&state, &dismissed_id, "tx-hib", two_hours_ago).await;
    state.agent_unfinished.clear_memory_for_restart_test();
    assert_eq!(
        agent_unfinished::evaluate(&state, &dismissed_id, None, now)
            .await
            .unwrap(),
        None,
        "dismissal must hold after transcript disappears, hibernation, and restart"
    );

    // B. Parent noticed with readable transcript -> transcript deleted + restart -> no second notice.
    let noticed_receipt = spawn_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-transcript-notice",
            "idempotencyKey": "unfinished-transcript-notice",
            "worktree": {
                "kind": "dedicated",
                "base_commit_sha": base_sha,
                "branch": "agent/unfinished-transcript-notice"
            }
        }),
    )
    .await;
    let noticed_id = noticed_receipt.plan.agent_id.clone();
    let noticed_ws = state
        .store
        .workspace(&noticed_receipt.plan.workspace_id)
        .await
        .unwrap()
        .unwrap();
    std::fs::write(
        Path::new(&noticed_ws.root_path).join(&tracked),
        "dirty-tx-2\n",
    )
    .unwrap();
    state
        .store
        .put_child_result_policy(&dure_app::ChildResultPolicyV1 {
            schema_version: 1,
            operation_id: noticed_receipt.operation_id.clone(),
            notify: ChildResultNotifyV1::Attention,
            updated_at_ms: now,
        })
        .await
        .unwrap();

    let conv_b = "conv-unfinished-tx-b";
    let rollout_b = write_codex_rollout(&profile_dir, conv_b, "turn-b-1", "Still working.");
    let auth_b = bind_codex_account_and_conversation(
        &state,
        &noticed_id,
        &registered.reference_id,
        &registered.credential_generation,
        conv_b,
    )
    .await;
    report_child(&state, &auth_b, "ready", "waiting", ("none", None), "1");
    state.agent_unfinished.record_terminal_state(
        &noticed_id,
        &auth_b.terminal_epoch,
        &terminal_waiting_state(&auth_b.terminal_epoch, "1"),
        two_hours_ago,
    );

    let mut deliveries = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    let first_inputs = state
        .store
        .latest_inputs_with_prefix(
            &lead.lead.binding.interaction_session_id,
            "child-unfinished-",
        )
        .await
        .unwrap();
    assert_eq!(first_inputs.len(), 1);

    // Delete the transcript file -> tick in same process AND after restart -> still 1 notice.
    std::fs::remove_file(&rollout_b).unwrap();
    deliveries.minutes_later(10);
    child_result_delivery::tick(&state, &mut deliveries)
        .await
        .unwrap();
    state.agent_unfinished.clear_memory_for_restart_test();
    state.agent_unfinished.record_terminal_state(
        &noticed_id,
        &auth_b.terminal_epoch,
        &terminal_waiting_state(&auth_b.terminal_epoch, "1"),
        two_hours_ago,
    );
    let mut restarted = ChildResultDeliveries::new(&state);
    child_result_delivery::tick(&state, &mut restarted)
        .await
        .unwrap();
    let after_delete = state
        .store
        .latest_inputs_with_prefix(
            &lead.lead.binding.interaction_session_id,
            "child-unfinished-",
        )
        .await
        .unwrap();
    assert_eq!(
        after_delete, first_inputs,
        "parent must not receive a second unfinished notice when transcript file disappears"
    );
}
