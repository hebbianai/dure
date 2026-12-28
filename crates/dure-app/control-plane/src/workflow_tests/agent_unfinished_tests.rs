use std::path::{Path, PathBuf};
use std::process::Command;

use super::child_result_delivery_tests::{
    BusyLead, PARENT_SESSION, PARENT_WORKSPACE, apply_registered_child, chat_agent, report_child,
    spawn_registered_child,
};
use super::*;
use crate::agent_change_feed::AgentChangeEvent;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::agent_unfinished::{self, REST_AFTER_MS};
use crate::child_result_delivery::{self, ChildResultDeliveries};
use crate::hmux_session_inspection::AgentRuntimeState;
use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentExecutionProfileV1, AgentInteractionProfileV1,
    AgentProviderConversationPlanV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeSourceStopPolicyV1, AgentRuntimeTransitionAdvanceRequestV1,
    AgentRuntimeTransitionAdvanceV1, AgentRuntimeTransitionIntentV1, AgentSpawnReceiptV1,
    AgentTimelineMessageRoleV1 as Role, AgentUnfinishedCauseV1 as Cause,
    AgentUnfinishedTriggerV1 as Trigger, AgentUnfinishedV1, ChildResultNotifyV1,
    ChildResultPolicyV1, PullRequestEventKindV1, PullRequestEventSubjectV1, PullRequestEventV1,
    PullRequestRefV1, agent_runtime_native_launch_identity_v1,
};

async fn dismiss(state: &ServiceState, agent_id: &AgentIdV1, episode: &str) {
    let mut wire = orchestration_backend_request(
        state,
        agent_unfinished::DISMISS_OPERATION,
        "",
        json!({ "schemaVersion": 1, "agentId": agent_id, "episode": episode }),
    );
    wire.operation = agent_unfinished::DISMISS_OPERATION.into();
    wire.expected.required_capabilities = vec!["agent_unfinished.v1".into()];
    dispatch(state, &wire).await.unwrap();
}

async fn eval(state: &ServiceState, agent_id: &AgentIdV1, now: i64) -> Option<AgentUnfinishedV1> {
    agent_unfinished::evaluate(state, agent_id, None, now)
        .await
        .unwrap()
}

fn child_project_root(state: &ServiceState) -> PathBuf {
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

fn term_state(
    epoch: &str,
    lifecycle: &str,
    turns: &str,
    error: Option<(&str, i64)>,
) -> AgentRuntimeState {
    let (att, att_id, since) = match error {
        Some((id, at)) => ("error", Some(id), Some(at as u64)),
        None => ("none", None, None),
    };
    serde_json::from_value(json!({
        "terminal_epoch": epoch,
        "revision": if lifecycle == "exited" { "4" } else { "3" },
        "observed_through_output_seq": "1",
        "turn_completed_count": turns,
        "source": "provider_event",
        "lifecycle": lifecycle,
        "activity": "waiting",
        "attention": att,
        "attention_id": att_id,
        "attention_since_unix_ms": since,
        "background_work": false
    }))
    .unwrap()
}

fn record_term(
    state: &ServiceState,
    id: &AgentIdV1,
    epoch: &str,
    lifecycle: &str,
    turns: &str,
    at_ms: i64,
) {
    state.agent_unfinished.record_terminal_state(
        id,
        epoch,
        &term_state(epoch, lifecycle, turns, None),
        at_ms,
    );
}

async fn auth_of(state: &ServiceState, id: &AgentIdV1) -> AgentCheckpointBindingAuthorityV1 {
    state
        .store
        .agent_checkpoint_binding_authority(id)
        .await
        .unwrap()
        .unwrap()
}

async fn spawn_worktree_child(
    state: &ServiceState,
    parent: Value,
    name: &str,
    key: &str,
    base_sha: &str,
    dirty: Option<&str>,
) -> (
    AgentSpawnReceiptV1,
    AgentIdV1,
    AgentCheckpointBindingAuthorityV1,
    PathBuf,
    String,
) {
    let mut body = json!({
        "agentName": name,
        "idempotencyKey": key,
        "worktree": {
            "kind": "dedicated",
            "base_commit_sha": base_sha,
            "branch": format!("agent/{key}"),
        }
    });
    for (k, v) in parent.as_object().unwrap() {
        body[k] = v.clone();
    }
    let receipt = spawn_registered_child(state, body).await;
    let id = receipt.plan.agent_id.clone();
    let ws = state
        .store
        .workspace(&receipt.plan.workspace_id)
        .await
        .unwrap()
        .unwrap();
    let ws_path = PathBuf::from(&ws.root_path);
    let tracked = run_git(&ws_path, &["ls-files"])
        .lines()
        .next()
        .unwrap()
        .to_owned();
    if let Some(content) = dirty {
        std::fs::write(ws_path.join(&tracked), content).unwrap();
    }
    let auth = auth_of(state, &id).await;
    (receipt, id, auth, ws_path, tracked)
}

async fn set_attention_policy(state: &ServiceState, op_id: &OperationIdV1, now: i64) {
    state
        .store
        .put_child_result_policy(&ChildResultPolicyV1 {
            schema_version: 1,
            operation_id: op_id.clone(),
            notify: ChildResultNotifyV1::Attention,
            updated_at_ms: now,
        })
        .await
        .unwrap();
}

async fn unfinished_inputs(state: &ServiceState, lead: &BusyLead) -> Vec<String> {
    state
        .store
        .latest_inputs_with_prefix(
            &lead.lead.binding.interaction_session_id,
            "child-unfinished-",
        )
        .await
        .unwrap()
}

async fn tick_delivery(state: &ServiceState, deliveries: &mut ChildResultDeliveries) {
    child_result_delivery::tick(state, deliveries)
        .await
        .unwrap();
}

async fn update_selection_sql(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    selection: &dure_app::AgentRuntimeSelectionV1,
    updated_at_ms: Option<i64>,
) {
    let json_str = serde_json::to_string(selection).unwrap();
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    match updated_at_ms {
        Some(at_ms) => sqlx::query(
            "UPDATE agent_runtime_selections SET selection_json = ?1, updated_at_ms = ?2 WHERE agent_id = ?3",
        )
        .bind(json_str)
        .bind(at_ms)
        .bind(agent_id.as_str())
        .execute(&pool)
        .await
        .unwrap(),
        None => sqlx::query("UPDATE agent_runtime_selections SET selection_json = ?1 WHERE agent_id = ?2")
            .bind(json_str)
            .bind(agent_id.as_str())
            .execute(&pool)
            .await
            .unwrap(),
    };
}

fn transition_intent(
    op: OperationIdV1,
    key: String,
    source: dure_app::AgentRuntimeSelectionV1,
    source_authority: AgentRuntimeBindingAuthorityV1,
    target_profile: AgentExecutionProfileV1,
    at_ms: i64,
) -> AgentRuntimeTransitionIntentV1 {
    let conv = AgentProviderConversationPlanV1::from_option(
        source_authority
            .provider_conversation_ref()
            .map(str::to_owned),
    )
    .unwrap();
    AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id: op,
        idempotency_key: key,
        target_interaction_profile: source.interaction_profile,
        source,
        source_authority,
        source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
        provider_conversation_ref: conv,
        target_execution_profile: target_profile,
        target_launch_selection: None,
        workspace_move: None,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
        requested_at_ms: at_ms,
    }
}

async fn hibernate_agent(state: &ServiceState, agent_id: &AgentIdV1, op_suffix: &str, at_ms: i64) {
    let AgentRuntimeObservedV1::Stable {
        mut selection,
        authority,
    } = read_from(&state.store, agent_id).await.unwrap()
    else {
        panic!("expected stable runtime for {agent_id}");
    };
    if at_ms < selection.updated_at_ms {
        selection.updated_at_ms = at_ms;
        update_selection_sql(state, agent_id, &selection, Some(at_ms)).await;
    }
    let op = OperationIdV1::new(format!("unfinished-hib-{op_suffix}")).unwrap();
    let profile = selection.execution_profile.clone();
    let intent = transition_intent(
        op.clone(),
        format!("unfinished-hib-key-{op_suffix}"),
        *selection,
        *authority,
        profile,
        at_ms,
    );
    let admitted = state
        .store
        .admit_deferred_agent_runtime_transition(&intent)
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

async fn move_native_agent_to_new_host(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    op_suffix: &str,
    new_epoch: &str,
    account: &str,
    at_ms: i64,
) -> AgentCheckpointBindingAuthorityV1 {
    let AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = read_from(&state.store, agent_id).await.unwrap()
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
    let intent = transition_intent(
        op.clone(),
        format!("unfinished-move-key-{op_suffix}"),
        *selection,
        AgentRuntimeBindingAuthorityV1::NativeCli {
            authority: source_auth,
        },
        AgentExecutionProfileV1::CredentialReference {
            reference_id: account.into(),
            credential_generation: Some(format!("{account}-gen")),
        },
        at_ms,
    );
    state
        .store
        .admit_agent_runtime_transition(&intent)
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
    let AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = read_from(&state.store, agent_id).await.unwrap()
    else {
        panic!("expected stable runtime for {agent_id}");
    };
    let now = now_ms().unwrap();
    let close = state
        .store
        .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
            schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
            operation_id: OperationIdV1::new(format!("unfinished-stop-{op_suffix}")).unwrap(),
            idempotency_key: format!("unfinished-stop-key-{op_suffix}"),
            source: *selection,
            source_authority: *authority,
            stopped_transition: None,
            requested_at_ms: now,
        })
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_close(&AgentRuntimeCloseAdvanceRequestV1 {
            schema_version: 1,
            operation_id: close.intent.operation_id,
            expected_journal_revision: close.journal_revision,
            advance: AgentRuntimeCloseAdvanceV1::Stopped,
            advanced_at_ms: now,
        })
        .await
        .unwrap();
}

fn write_codex_rollout(
    profile_dir: &Path,
    conversation_id: &str,
    turn_id: &str,
    answer: &str,
) -> PathBuf {
    let dir = profile_dir.join("sessions/2026/12/28");
    std::fs::create_dir_all(&dir).unwrap();
    let rollout = dir.join(format!(
        "rollout-2026-12-28T00-00-00-{conversation_id}.jsonl"
    ));
    let body: String = [
        json!({ "type": "session_meta", "timestamp": "2026-12-28T00:00:00.000Z", "payload": { "id": conversation_id } }),
        json!({ "type": "event_msg", "timestamp": "2026-12-28T00:00:01.000Z", "payload": { "type": "task_started", "turn_id": turn_id } }),
        json!({ "type": "response_item", "timestamp": "2026-12-28T00:00:01.000Z", "payload": { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "do the work" }] } }),
        json!({ "type": "event_msg", "timestamp": "2026-12-28T00:00:02.000Z", "payload": { "type": "task_complete", "turn_id": turn_id, "last_agent_message": answer } }),
    ]
    .iter()
    .map(|line| format!("{line}\n"))
    .collect();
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
    let mut auth = auth_of(state, agent_id).await;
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
    update_selection_sql(state, agent_id, &selection, None).await;
    auth
}

#[tokio::test]
async fn explicit_stop_reports_only_with_dirty_worktree_excludes_pr_merged_and_enriches_parent_notice()
 {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &[]).await;
    let lead_id = lead.lead.binding.agent_id.clone();
    let repo_root = child_project_root(&state);
    let origin = tempfile::tempdir().unwrap();
    run_git(origin.path(), &["init", "--bare"]);
    run_git(
        &repo_root,
        &["remote", "add", "origin", origin.path().to_str().unwrap()],
    );
    let head_branch = run_git(&repo_root, &["rev-parse", "--abbrev-ref", "HEAD"]);
    run_git(&repo_root, &["push", "-u", "origin", &head_branch]);
    let base_sha = run_git(&repo_root, &["rev-parse", "HEAD"]);

    let (receipt, agent_id, _, ws_path, tracked) = spawn_worktree_child(
        &state,
        json!({ "parentAgent": { "agentId": lead_id } }),
        "worker-dirty",
        "unfinished-dirty",
        &base_sha,
        None,
    )
    .await;

    stop_agent(&state, &agent_id, "dirty-1").await;
    assert_eq!(eval(&state, &agent_id, now_ms().unwrap()).await, None);

    std::fs::write(ws_path.join(&tracked), "changed-by-agent\n").unwrap();
    let dirty_eval = eval(&state, &agent_id, now_ms().unwrap()).await.unwrap();
    assert_eq!(
        (dirty_eval.trigger, dirty_eval.cause),
        (Trigger::Stopped, None)
    );
    let wt = dirty_eval.worktree.as_ref().unwrap();
    assert_eq!((wt.uncommitted_files, wt.unpushed_commits), (1, 0));

    let mut deliveries = ChildResultDeliveries::new(&state);
    tick_delivery(&state, &mut deliveries).await;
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
    deliveries.minutes_later(90);
    tick_delivery(&state, &mut deliveries).await;
    assert!(
        unfinished_inputs(&state, &lead).await.is_empty(),
        "explicit stop must not send a second unfinished notice"
    );

    run_git(&ws_path, &["add", &tracked]);
    run_git(&ws_path, &["commit", "-m", "agent commit"]);
    let unpushed_eval = eval(&state, &agent_id, now_ms().unwrap()).await.unwrap();
    let wt2 = unpushed_eval.worktree.as_ref().unwrap();
    assert_eq!((wt2.uncommitted_files, wt2.unpushed_commits), (0, 1));
    assert_eq!(wt2.branch.as_deref(), Some("agent/unfinished-dirty"));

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
    assert_eq!(eval(&state, &agent_id, now).await, None);
}

#[tokio::test]
async fn rested_child_with_unreported_unfinished_work_sends_one_notice_across_restart() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &[]).await;
    let receipt = apply_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead.lead.binding.agent_id },
            "agentName": "worker-rest",
            "idempotencyKey": "unfinished-rest-prompted",
        }),
        Some("fix the bug"),
    )
    .await;
    assert_eq!(receipt.state, dure_app::AgentSpawnJournalStateV1::Succeeded);
    let child_id = receipt.plan.agent_id.clone();
    let child_auth = auth_of(&state, &child_id).await;
    let now = now_ms().unwrap();
    set_attention_policy(&state, &receipt.operation_id, now).await;
    report_child(&state, &child_auth, "ready", "waiting", ("none", None), "0");
    record_term(
        &state,
        &child_id,
        &child_auth.terminal_epoch,
        "running",
        "0",
        now - 2 * REST_AFTER_MS,
    );

    let mut deliveries = ChildResultDeliveries::new(&state);
    tick_delivery(&state, &mut deliveries).await;
    let inputs = unfinished_inputs(&state, &lead).await;
    assert_eq!(inputs.len(), 1, "expected one unfinished notice to lead");

    tick_delivery(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert_eq!(unfinished_inputs(&state, &lead).await, inputs);
}

#[tokio::test]
async fn archived_zero_turn_terminal_and_rest_deadline_sweep_behave_accurately() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let now = now_ms().unwrap();

    let (mut zero_chat, _) = chat_agent(&state, "agent-due", "D", "conv-d", "int-d").await;
    zero_chat
        .commit(&state, vec![zero_chat.message("d1", Role::User, "hello")])
        .await;
    let mut changes = state.agent_unfinished.feed();
    assert_eq!(
        eval(
            &state,
            &zero_chat.binding.agent_id,
            zero_chat.at_ms() + 1_000
        )
        .await,
        None
    );
    state.agent_unfinished.sweep_due_rests();
    assert_eq!(
        changes.next().await.unwrap(),
        AgentChangeEvent::Changed(vec![AgentIdV1::new("agent-due").unwrap()])
    );

    let lead = BusyLead::start(&state, &[]).await;
    let receipt = apply_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead.lead.binding.agent_id },
            "agentName": "worker-arch",
            "idempotencyKey": "unfinished-arch-prompted",
        }),
        Some("do the task"),
    )
    .await;
    let term_id = receipt.plan.agent_id.clone();
    let term_auth = auth_of(&state, &term_id).await;
    record_term(
        &state,
        &term_id,
        &term_auth.terminal_epoch,
        "running",
        "0",
        now,
    );
    state.host_absences.record(&term_auth);
    let archived = eval(&state, &term_id, now).await.unwrap();
    assert_eq!(
        (archived.trigger, archived.cause),
        (Trigger::Ended, Some(Cause::NoCompletedTurn))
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
    state.agent_unfinished.record_terminal_state(
        &child_id,
        &child_auth.terminal_epoch,
        &term_state(
            &child_auth.terminal_epoch,
            "running",
            "0",
            Some(("err-1", past)),
        ),
        past,
    );

    let mut deliveries = ChildResultDeliveries::new(&state);
    tick_delivery(&state, &mut deliveries).await;
    deliveries.minutes_later(2);
    tick_delivery(&state, &mut deliveries).await;

    let _busy = state.agent_operations.acquire(&child_id).await;
    deliveries.minutes_later(10);
    tick_delivery(&state, &mut deliveries).await;
    assert!(unfinished_inputs(&state, &lead).await.is_empty());
}

#[tokio::test]
async fn rest_then_hibernate_or_move_preserves_dismissal_and_parent_notice_until_new_turn() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 4], Vec::new()).await;
    let lead = BusyLead::start(&state, &[]).await;
    let parent = json!({ "parentAgent": { "agentId": lead.lead.binding.agent_id } });
    let base_sha = run_git(&child_project_root(&state), &["rev-parse", "HEAD"]);
    let now = now_ms().unwrap();
    let two_h = now - 2 * REST_AFTER_MS;

    // 1. Terminal rest -> dismiss -> hibernate -> restart -> still dismissed.
    let (_, dismissed_id, auth1, _, _) = spawn_worktree_child(
        &state,
        parent.clone(),
        "worker-dismiss-hib",
        "unfinished-dismiss-hib",
        &base_sha,
        Some("dirty-1\n"),
    )
    .await;
    record_term(
        &state,
        &dismissed_id,
        &auth1.terminal_epoch,
        "running",
        "1",
        two_h,
    );
    let rested = eval(&state, &dismissed_id, now).await.unwrap();
    assert_eq!(rested.trigger, Trigger::Rested);
    dismiss(&state, &dismissed_id, &rested.episode).await;
    assert_eq!(eval(&state, &dismissed_id, now).await, None);
    hibernate_agent(&state, &dismissed_id, "term-1", two_h).await;
    assert_eq!(eval(&state, &dismissed_id, now).await, None);
    state.agent_unfinished.clear_memory_for_restart_test();
    assert_eq!(eval(&state, &dismissed_id, now).await, None);

    // 2. Terminal move to new Host with 0 new turns -> stays dismissed; 1 new turn -> reappears.
    let (_, moved_id, moved_auth1, _, _) = spawn_worktree_child(
        &state,
        parent.clone(),
        "worker-move-dismiss",
        "unfinished-move-dismiss",
        &base_sha,
        Some("dirty-move\n"),
    )
    .await;
    record_term(
        &state,
        &moved_id,
        &moved_auth1.terminal_epoch,
        "running",
        "2",
        two_h,
    );
    let moved_ep = eval(&state, &moved_id, now).await.unwrap().episode;
    dismiss(&state, &moved_id, &moved_ep).await;
    let moved_auth2 = move_native_agent_to_new_host(
        &state,
        &moved_id,
        "acct-switch",
        "epoch-moved-2",
        "acct-b",
        now,
    )
    .await;
    state.agent_unfinished.clear_memory_for_restart_test();
    record_term(
        &state,
        &moved_id,
        &moved_auth2.terminal_epoch,
        "running",
        "0",
        two_h,
    );
    assert_eq!(eval(&state, &moved_id, now).await, None);
    record_term(
        &state,
        &moved_id,
        &moved_auth2.terminal_epoch,
        "running",
        "1",
        two_h,
    );
    assert_ne!(
        eval(&state, &moved_id, now).await.unwrap().episode,
        moved_ep
    );

    // 3. Rest -> hibernate after parent notice sends no second notice (same process or restart).
    let (noticed_rcpt, noticed_id, noticed_auth, _, _) = spawn_worktree_child(
        &state,
        parent,
        "worker-notice-hib",
        "unfinished-notice-hib",
        &base_sha,
        Some("dirty-notice\n"),
    )
    .await;
    set_attention_policy(&state, &noticed_rcpt.operation_id, now).await;
    report_child(
        &state,
        &noticed_auth,
        "ready",
        "waiting",
        ("none", None),
        "1",
    );
    record_term(
        &state,
        &noticed_id,
        &noticed_auth.terminal_epoch,
        "running",
        "1",
        two_h,
    );
    let mut deliveries = ChildResultDeliveries::new(&state);
    tick_delivery(&state, &mut deliveries).await;
    let first_inputs = unfinished_inputs(&state, &lead).await;
    assert_eq!(first_inputs.len(), 1);
    hibernate_agent(&state, &noticed_id, "notice-1", two_h).await;
    deliveries.minutes_later(10);
    tick_delivery(&state, &mut deliveries).await;
    state.agent_unfinished.clear_memory_for_restart_test();
    tick_delivery(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert_eq!(unfinished_inputs(&state, &lead).await, first_inputs);
}

#[tokio::test]
async fn reported_turn_then_hibernate_sends_no_unfinished_notice_across_restart() {
    let (_root, state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 2],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (_parent_ctx, _) = prepare_exact_session_run(&state).await;
    let lead = BusyLead::start(&state, &[]).await;
    let base_sha = run_git(&child_project_root(&state), &["rev-parse", "HEAD"]);
    let now = now_ms().unwrap();
    let two_h = now - 2 * REST_AFTER_MS;

    // A. Terminal parent already heard turn_completed -> dirty + hibernate + restart -> no notice.
    let (term_child, term_id, term_auth, term_ws, tracked) = spawn_worktree_child(
        &state,
        json!({ "parent": { "sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE } }),
        "worker-term-parent",
        "unfinished-reported-term",
        &base_sha,
        None,
    )
    .await;
    report_child(&state, &term_auth, "ready", "waiting", ("none", None), "1");
    let mut deliveries = ChildResultDeliveries::new(&state);
    tick_delivery(&state, &mut deliveries).await;
    assert!(
        state
            .store
            .terminal_child_result_already_sent(&term_child.operation_id)
            .await
            .unwrap()
    );
    std::fs::write(term_ws.join(&tracked), "leftover\n").unwrap();
    hibernate_agent(&state, &term_id, "reported-term", two_h).await;
    deliveries.minutes_later(10);
    tick_delivery(&state, &mut deliveries).await;
    state.agent_unfinished.clear_memory_for_restart_test();
    tick_delivery(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert!(
        !state
            .store
            .terminal_child_unfinished_already_sent(&term_child.operation_id)
            .await
            .unwrap()
    );

    // B. Chat parent already heard turn_completed -> dirty + hibernate + restart -> no notice.
    let (_, chat_id, chat_auth, chat_ws, tracked) = spawn_worktree_child(
        &state,
        json!({ "parentAgent": { "agentId": lead.lead.binding.agent_id } }),
        "worker-chat-parent",
        "unfinished-reported-chat",
        &base_sha,
        None,
    )
    .await;
    report_child(&state, &chat_auth, "ready", "waiting", ("none", None), "1");
    tick_delivery(&state, &mut deliveries).await;
    std::fs::write(chat_ws.join(&tracked), "leftover-chat\n").unwrap();
    hibernate_agent(&state, &chat_id, "reported-chat", two_h).await;
    deliveries.minutes_later(10);
    tick_delivery(&state, &mut deliveries).await;
    state.agent_unfinished.clear_memory_for_restart_test();
    tick_delivery(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert!(unfinished_inputs(&state, &lead).await.is_empty());
}

#[tokio::test]
async fn no_completed_turn_excludes_new_host_and_unprompted_terminals() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &[]).await;
    let lead_id = lead.lead.binding.agent_id.clone();
    let now = now_ms().unwrap();
    let two_h = now - 2 * REST_AFTER_MS;

    let unprompted = spawn_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-no-prompt",
            "idempotencyKey": "unfinished-no-prompt",
        }),
    )
    .await;
    let unprompted_id = unprompted.plan.agent_id;
    let unprompted_auth = auth_of(&state, &unprompted_id).await;
    record_term(
        &state,
        &unprompted_id,
        &unprompted_auth.terminal_epoch,
        "running",
        "0",
        two_h,
    );
    assert_eq!(eval(&state, &unprompted_id, now).await, None);

    let moved = apply_registered_child(
        &state,
        json!({
            "parentAgent": { "agentId": lead_id },
            "agentName": "worker-finished-moved",
            "idempotencyKey": "unfinished-finished-moved",
        }),
        Some("implement the feature"),
    )
    .await;
    let moved_id = moved.plan.agent_id;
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
    record_term(
        &state,
        &moved_id,
        &moved_auth2.terminal_epoch,
        "running",
        "0",
        two_h,
    );
    assert_eq!(eval(&state, &moved_id, now).await, None);
}

#[tokio::test]
async fn dismissal_at_rest_holds_across_exit_archive_and_stop_without_new_turn() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &[]).await;
    let base_sha = run_git(&child_project_root(&state), &["rev-parse", "HEAD"]);
    let now = now_ms().unwrap();
    let two_h = now - 2 * REST_AFTER_MS;

    let (_, agent_id, auth, _, _) = spawn_worktree_child(
        &state,
        json!({ "parentAgent": { "agentId": lead.lead.binding.agent_id } }),
        "worker-dismiss-end",
        "unfinished-dismiss-end",
        &base_sha,
        Some("dirty-end\n"),
    )
    .await;
    record_term(
        &state,
        &agent_id,
        &auth.terminal_epoch,
        "running",
        "1",
        two_h,
    );
    let rested = eval(&state, &agent_id, now).await.unwrap();
    assert_eq!(rested.trigger, Trigger::Rested);
    dismiss(&state, &agent_id, &rested.episode).await;

    record_term(&state, &agent_id, &auth.terminal_epoch, "exited", "1", now);
    assert_eq!(eval(&state, &agent_id, now).await, None);
    state.host_absences.record(&auth);
    assert_eq!(eval(&state, &agent_id, now).await, None);
    state.agent_unfinished.clear_memory_for_restart_test();
    assert_eq!(eval(&state, &agent_id, now).await, None);
    stop_agent(&state, &agent_id, "dismiss-end").await;
    assert_eq!(eval(&state, &agent_id, now).await, None);
}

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
    let parent = json!({ "parentAgent": { "agentId": lead.lead.binding.agent_id } });
    let base_sha = run_git(&child_project_root(&state), &["rev-parse", "HEAD"]);
    let now = now_ms().unwrap();
    let two_h = now - 2 * REST_AFTER_MS;

    let (_, dismissed_id, _, _, _) = spawn_worktree_child(
        &state,
        parent.clone(),
        "worker-transcript-dismiss",
        "unfinished-transcript-dismiss",
        &base_sha,
        Some("dirty-tx-1\n"),
    )
    .await;
    let rollout_a = write_codex_rollout(
        &profile_dir,
        "conv-unfinished-tx-a",
        "turn-a-1",
        "Halfway through.",
    );
    let auth_a = bind_codex_account_and_conversation(
        &state,
        &dismissed_id,
        &registered.reference_id,
        &registered.credential_generation,
        "conv-unfinished-tx-a",
    )
    .await;
    record_term(
        &state,
        &dismissed_id,
        &auth_a.terminal_epoch,
        "running",
        "1",
        two_h,
    );
    let with_tx = eval(&state, &dismissed_id, now).await.unwrap();
    assert!(with_tx.episode.starts_with("rest:turn:"));
    assert_eq!(with_tx.last_sentence.as_deref(), Some("Halfway through."));
    dismiss(&state, &dismissed_id, &with_tx.episode).await;

    std::fs::remove_file(&rollout_a).unwrap();
    assert_eq!(eval(&state, &dismissed_id, now).await, None);
    state.agent_unfinished.clear_memory_for_restart_test();
    record_term(
        &state,
        &dismissed_id,
        &auth_a.terminal_epoch,
        "running",
        "1",
        two_h,
    );
    assert_eq!(eval(&state, &dismissed_id, now).await, None);
    hibernate_agent(&state, &dismissed_id, "tx-hib", two_h).await;
    state.agent_unfinished.clear_memory_for_restart_test();
    assert_eq!(eval(&state, &dismissed_id, now).await, None);

    let (noticed_rcpt, noticed_id, _, _, _) = spawn_worktree_child(
        &state,
        parent,
        "worker-transcript-notice",
        "unfinished-transcript-notice",
        &base_sha,
        Some("dirty-tx-2\n"),
    )
    .await;
    set_attention_policy(&state, &noticed_rcpt.operation_id, now).await;
    let rollout_b = write_codex_rollout(
        &profile_dir,
        "conv-unfinished-tx-b",
        "turn-b-1",
        "Still working.",
    );
    let auth_b = bind_codex_account_and_conversation(
        &state,
        &noticed_id,
        &registered.reference_id,
        &registered.credential_generation,
        "conv-unfinished-tx-b",
    )
    .await;
    report_child(&state, &auth_b, "ready", "waiting", ("none", None), "1");
    record_term(
        &state,
        &noticed_id,
        &auth_b.terminal_epoch,
        "running",
        "1",
        two_h,
    );
    let mut deliveries = ChildResultDeliveries::new(&state);
    tick_delivery(&state, &mut deliveries).await;
    let first_inputs = unfinished_inputs(&state, &lead).await;
    assert_eq!(first_inputs.len(), 1);

    std::fs::remove_file(&rollout_b).unwrap();
    deliveries.minutes_later(10);
    tick_delivery(&state, &mut deliveries).await;
    state.agent_unfinished.clear_memory_for_restart_test();
    record_term(
        &state,
        &noticed_id,
        &auth_b.terminal_epoch,
        "running",
        "1",
        two_h,
    );
    tick_delivery(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert_eq!(unfinished_inputs(&state, &lead).await, first_inputs);
}
