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
    AgentCheckpointBindingAuthorityV1, AgentExecutionProfileV1, AgentProviderConversationPlanV1,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeSourceStopPolicyV1,
    AgentRuntimeTransitionAdvanceRequestV1, AgentRuntimeTransitionAdvanceV1,
    AgentRuntimeTransitionIntentV1, AgentSpawnJournalReceiptV1, AgentTimelineMessageRoleV1 as Role,
    AgentUnfinishedCauseV1 as Cause, AgentUnfinishedTriggerV1 as Trigger, AgentUnfinishedV1,
    ChildResultNotifyV1, ChildResultPolicyV1, agent_runtime_native_launch_identity_v1,
};

async fn dismiss(state: &ServiceState, agent_id: &AgentIdV1, episode: &str) {
    let mut wire =
        orchestration_backend_request(state, agent_unfinished::DISMISS_OPERATION, "", Value::Null);
    wire.operation = agent_unfinished::DISMISS_OPERATION.into();
    wire.expected.required_capabilities = vec!["agent_unfinished.v1".into()];
    wire.body = json!({ "schemaVersion": 1, "agentId": agent_id, "episode": episode });
    dispatch(state, &wire).await.unwrap();
}

async fn eval(state: &ServiceState, agent_id: &AgentIdV1, now: i64) -> Option<AgentUnfinishedV1> {
    agent_unfinished::evaluate(state, agent_id, None, now)
        .await
        .unwrap()
}

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?} failed");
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

async fn spawn_wt(
    state: &ServiceState,
    parent: Value,
    key: &str,
    base: &str,
    dirty: Option<&str>,
) -> (
    AgentSpawnJournalReceiptV1,
    AgentIdV1,
    AgentCheckpointBindingAuthorityV1,
    PathBuf,
    String,
) {
    let mut body = json!({
        "agentName": format!("w-{key}"),
        "idempotencyKey": format!("uf-{key}"),
        "worktree": { "kind": "dedicated", "base_commit_sha": base, "branch": format!("agent/{key}") }
    });
    for (k, v) in parent.as_object().unwrap() {
        body[k] = v.clone();
    }
    let rcpt = spawn_registered_child(state, body).await;
    let id = rcpt.plan.agent_id.clone();
    let ws = PathBuf::from(
        state
            .store
            .workspace(&rcpt.plan.workspace_id)
            .await
            .unwrap()
            .unwrap()
            .root_path,
    );
    let tracked = run_git(&ws, &["ls-files"])
        .lines()
        .next()
        .unwrap()
        .to_owned();
    if let Some(c) = dirty {
        std::fs::write(ws.join(&tracked), c).unwrap();
    }
    let auth = auth_of(state, &id).await;
    (rcpt, id, auth, ws, tracked)
}

async fn set_attention(state: &ServiceState, op: &OperationIdV1, now: i64) {
    state
        .store
        .put_child_result_policy(&ChildResultPolicyV1 {
            schema_version: 1,
            operation_id: op.clone(),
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

async fn tick(state: &ServiceState, d: &mut ChildResultDeliveries) {
    child_result_delivery::tick(state, d).await.unwrap();
}

async fn set_selection(
    state: &ServiceState,
    id: &AgentIdV1,
    sel: &dure_app::AgentRuntimeSelectionV1,
    at: Option<i64>,
) {
    let json_str = serde_json::to_string(sel).unwrap();
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    let sql = if at.is_some() {
        "UPDATE agent_runtime_selections SET selection_json = ?1, updated_at_ms = ?2 WHERE agent_id = ?3"
    } else {
        "UPDATE agent_runtime_selections SET selection_json = ?1 WHERE agent_id = ?2"
    };
    let q = sqlx::query(sql).bind(json_str);
    match at {
        Some(ms) => q.bind(ms).bind(id.as_str()).execute(&pool).await.unwrap(),
        None => q.bind(id.as_str()).execute(&pool).await.unwrap(),
    };
}

fn intent(
    op: OperationIdV1,
    key: String,
    source: dure_app::AgentRuntimeSelectionV1,
    source_authority: AgentRuntimeBindingAuthorityV1,
    target_execution_profile: AgentExecutionProfileV1,
    requested_at_ms: i64,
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
        target_execution_profile,
        target_launch_selection: None,
        workspace_move: None,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
        requested_at_ms,
    }
}

async fn hibernate(state: &ServiceState, id: &AgentIdV1, tag: &str, at: i64) {
    let AgentRuntimeObservedV1::Stable {
        mut selection,
        authority,
    } = read_from(&state.store, id).await.unwrap()
    else {
        panic!("expected stable runtime for {id}");
    };
    if at < selection.updated_at_ms {
        selection.updated_at_ms = at;
        set_selection(state, id, &selection, Some(at)).await;
    }
    let op = OperationIdV1::new(format!("uf-hib-{tag}")).unwrap();
    let prof = selection.execution_profile.clone();
    let adm = state
        .store
        .admit_deferred_agent_runtime_transition(&intent(
            op.clone(),
            format!("uf-hib-k-{tag}"),
            *selection,
            *authority,
            prof,
            at,
        ))
        .await
        .unwrap();
    state
        .store
        .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
            schema_version: 1,
            operation_id: op,
            expected_journal_revision: adm.journal_revision,
            advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
            advanced_at_ms: at,
        })
        .await
        .unwrap();
}

async fn move_host(
    state: &ServiceState,
    id: &AgentIdV1,
    tag: &str,
    epoch: &str,
    acct: &str,
    at: i64,
) -> AgentCheckpointBindingAuthorityV1 {
    let AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = read_from(&state.store, id).await.unwrap()
    else {
        panic!("expected stable runtime for {id}");
    };
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority: src } = *authority else {
        panic!("expected native runtime for {id}");
    };
    let op = OperationIdV1::new(format!("uf-mv-{tag}")).unwrap();
    let tid = agent_runtime_native_launch_identity_v1(&op);
    let at = at
        .max(selection.updated_at_ms + 1)
        .max(src.updated_at_ms + 1);
    let mut dst = src.clone();
    dst.binding.session_id = tid.session_id;
    dst.binding.credential_reference_id = Some(acct.into());
    dst.binding.binding_generation += 1;
    dst.terminal_epoch = epoch.into();
    dst.updated_at_ms = at;
    state
        .store
        .admit_agent_runtime_transition(&intent(
            op.clone(),
            format!("uf-mv-k-{tag}"),
            *selection,
            AgentRuntimeBindingAuthorityV1::NativeCli { authority: src },
            AgentExecutionProfileV1::CredentialReference {
                reference_id: acct.into(),
                credential_generation: Some(format!("{acct}-g")),
            },
            at,
        ))
        .await
        .unwrap();
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&dst)
        .await
        .unwrap();
    for (i, adv) in [
        AgentRuntimeTransitionAdvanceV1::SourceStopped,
        AgentRuntimeTransitionAdvanceV1::TargetStarted {
            authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: dst.clone(),
            }),
            launch_idempotency_key: Some(tid.launch_idempotency_key),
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
                expected_journal_revision: i64::try_from(i).unwrap() + 1,
                advance: adv,
                advanced_at_ms: at,
            })
            .await
            .unwrap();
    }
    dst
}

async fn stop_agent(state: &ServiceState, id: &AgentIdV1, tag: &str) {
    let AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = read_from(&state.store, id).await.unwrap()
    else {
        panic!("expected stable runtime for {id}");
    };
    let now = now_ms().unwrap();
    let close = state
        .store
        .admit_agent_runtime_close(&AgentRuntimeCloseIntentV1 {
            schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
            operation_id: OperationIdV1::new(format!("uf-stop-{tag}")).unwrap(),
            idempotency_key: format!("uf-stop-k-{tag}"),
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

fn write_rollout(dir: &Path, conv: &str, turn: &str, ans: &str) -> PathBuf {
    let d = dir.join("sessions/2026/12/28");
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join(format!("rollout-2026-12-28T00-00-00-{conv}.jsonl"));
    let body: String = [
        json!({"type":"session_meta","timestamp":"2026-12-28T00:00:00.000Z","payload":{"id":conv}}),
        json!({"type":"event_msg","timestamp":"2026-12-28T00:00:01.000Z","payload":{"type":"task_started","turn_id":turn}}),
        json!({"type":"response_item","timestamp":"2026-12-28T00:00:01.000Z","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"work"}]}}),
        json!({"type":"event_msg","timestamp":"2026-12-28T00:00:02.000Z","payload":{"type":"task_complete","turn_id":turn,"last_agent_message":ans}}),
    ]
    .iter()
    .map(|l| format!("{l}\n"))
    .collect();
    std::fs::write(&p, body).unwrap();
    p
}

async fn bind_codex(
    state: &ServiceState,
    id: &AgentIdV1,
    ref_id: &str,
    cred_gen: &str,
    conv: &str,
) -> AgentCheckpointBindingAuthorityV1 {
    let mut auth = auth_of(state, id).await;
    auth.binding.credential_reference_id = Some(ref_id.into());
    auth.binding.provider_conversation_id = Some(conv.into());
    auth.binding.binding_generation += 1;
    auth.updated_at_ms += 1;
    state
        .store
        .upsert_agent_checkpoint_binding_authority(&auth)
        .await
        .unwrap();
    let mut sel = state
        .store
        .agent_runtime_selection(id)
        .await
        .unwrap()
        .unwrap();
    sel.execution_profile = AgentExecutionProfileV1::CredentialReference {
        reference_id: ref_id.into(),
        credential_generation: Some(cred_gen.into()),
    };
    set_selection(state, id, &sel, None).await;
    auth
}

#[tokio::test]
async fn stop_enrichment_rested_notice_deadline_sweep_archive_and_unknown_guard() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 6], Vec::new()).await;
    let lead = BusyLead::start(&state, &["w-err"]).await;
    let parent = json!({ "parentAgent": { "agentId": lead.lead.binding.agent_id } });
    let repo = crate::project_catalog::load_project_catalog(&state.projects_catalog_path)
        .unwrap()
        .project("child-result-project")
        .unwrap()
        .root()
        .to_path_buf();
    let base = run_git(&repo, &["rev-parse", "HEAD"]);
    let now = now_ms().unwrap();
    let two_h = now - 2 * REST_AFTER_MS;

    // 1. Explicit stop enriches "was stopped" in place and sends no second unfinished notice.
    let (stop_rcpt, stop_id, _, _, _) =
        spawn_wt(&state, parent.clone(), "stop", &base, Some("dirty\n")).await;
    stop_agent(&state, &stop_id, "s1").await;
    let mut d = ChildResultDeliveries::new(&state);
    tick(&state, &mut d).await;
    let notice = state
        .store
        .child_result_notice(&stop_rcpt.operation_id)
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
        "got: {body}"
    );
    d.minutes_later(90);
    tick(&state, &mut d).await;
    assert!(unfinished_inputs(&state, &lead).await.is_empty());

    // 2. Transient Unknown after delivered Error does not send a duplicate unfinished notice.
    let err_id = lead.children[0].binding.agent_id.clone();
    let err_ep = lead.children[0].terminal_epoch.clone();
    let past = now - 120_000;
    lead.report(&state, 0, "waiting", ("error", Some("err-1")), "0");
    state.agent_unfinished.record_terminal_state(
        &err_id,
        &err_ep,
        &term_state(&err_ep, "running", "0", Some(("err-1", past))),
        past,
    );
    tick(&state, &mut d).await;
    d.minutes_later(2);
    tick(&state, &mut d).await;
    {
        let _busy = state.agent_operations.acquire(&err_id).await;
        d.minutes_later(10);
        tick(&state, &mut d).await;
    }
    assert!(unfinished_inputs(&state, &lead).await.is_empty());

    // 3. Rested prompted 0-turn child under notify=attention sends one notice across restart.
    let rest_rcpt = apply_registered_child(
        &state,
        json!({ "parentAgent": { "agentId": lead.lead.binding.agent_id }, "agentName": "w-rest", "idempotencyKey": "uf-rest" }),
        Some("fix the bug"),
    )
    .await;
    let rest_id = rest_rcpt.plan.agent_id.clone();
    let rest_auth = auth_of(&state, &rest_id).await;
    set_attention(&state, &rest_rcpt.operation_id, now).await;
    report_child(&state, &rest_auth, "ready", "waiting", ("none", None), "0");
    record_term(
        &state,
        &rest_id,
        &rest_auth.terminal_epoch,
        "running",
        "0",
        two_h,
    );
    tick(&state, &mut d).await;
    let first = unfinished_inputs(&state, &lead).await;
    assert_eq!(first.len(), 1);
    tick(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert_eq!(unfinished_inputs(&state, &lead).await, first);

    // 4. Rest deadline sweep announces once; archived 0-turn prompted terminal keeps NoCompletedTurn.
    let (mut zero_chat, _) = chat_agent(&state, "agent-due", "D", "conv-d", "int-d").await;
    zero_chat
        .commit(&state, vec![zero_chat.message("d1", Role::User, "hi")])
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

    let arch_rcpt = apply_registered_child(
        &state,
        json!({ "parentAgent": { "agentId": lead.lead.binding.agent_id }, "agentName": "w-arch", "idempotencyKey": "uf-arch" }),
        Some("do task"),
    )
    .await;
    let arch_id = arch_rcpt.plan.agent_id;
    let arch_auth = auth_of(&state, &arch_id).await;
    record_term(
        &state,
        &arch_id,
        &arch_auth.terminal_epoch,
        "running",
        "0",
        now,
    );
    state.host_absences.record(&arch_auth);
    let arch = eval(&state, &arch_id, now).await.unwrap();
    assert_eq!(
        (arch.trigger, arch.cause),
        (Trigger::Ended, Some(Cause::NoCompletedTurn))
    );

    // 5. NoCompletedTurn excludes unprompted terminal and moved terminal at 0 turns on new Host.
    let unp_id = spawn_registered_child(
        &state,
        json!({ "parentAgent": { "agentId": lead.lead.binding.agent_id }, "agentName": "w-unp", "idempotencyKey": "uf-unp" }),
    )
    .await
    .plan
    .agent_id;
    let unp_auth = auth_of(&state, &unp_id).await;
    record_term(
        &state,
        &unp_id,
        &unp_auth.terminal_epoch,
        "running",
        "0",
        two_h,
    );
    assert_eq!(eval(&state, &unp_id, now).await, None);

    let mv_id = apply_registered_child(
        &state,
        json!({ "parentAgent": { "agentId": lead.lead.binding.agent_id }, "agentName": "w-mv0", "idempotencyKey": "uf-mv0" }),
        Some("implement"),
    )
    .await
    .plan
    .agent_id;
    let mv_auth = move_host(&state, &mv_id, "nh", "ep-nh-2", "acct-c", now).await;
    state.agent_unfinished.clear_memory_for_restart_test();
    record_term(
        &state,
        &mv_id,
        &mv_auth.terminal_epoch,
        "running",
        "0",
        two_h,
    );
    assert_eq!(eval(&state, &mv_id, now).await, None);
}

#[tokio::test]
async fn dismissal_and_parent_notice_hold_across_exit_archive_stop_hibernate_move_and_reported_turn()
 {
    let (_root, state, _, _) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed; 6],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    let (_parent_ctx, _) = prepare_exact_session_run(&state).await;
    let lead = BusyLead::start(&state, &[]).await;
    let parent = json!({ "parentAgent": { "agentId": lead.lead.binding.agent_id } });
    let repo = crate::project_catalog::load_project_catalog(&state.projects_catalog_path)
        .unwrap()
        .project("child-result-project")
        .unwrap()
        .root()
        .to_path_buf();
    let base = run_git(&repo, &["rev-parse", "HEAD"]);
    let now = now_ms().unwrap();
    let two_h = now - 2 * REST_AFTER_MS;

    // 1. Dismissed at rest -> holds across exit, Host archive, restart, and explicit stop.
    let (_, d1, a1, _, _) = spawn_wt(&state, parent.clone(), "d1", &base, Some("d1\n")).await;
    record_term(&state, &d1, &a1.terminal_epoch, "running", "1", two_h);
    let r1 = eval(&state, &d1, now).await.unwrap();
    assert_eq!(r1.trigger, Trigger::Rested);
    dismiss(&state, &d1, &r1.episode).await;
    assert_eq!(eval(&state, &d1, now).await, None);
    record_term(&state, &d1, &a1.terminal_epoch, "exited", "1", now);
    assert_eq!(eval(&state, &d1, now).await, None);
    state.host_absences.record(&a1);
    assert_eq!(eval(&state, &d1, now).await, None);
    state.agent_unfinished.clear_memory_for_restart_test();
    assert_eq!(eval(&state, &d1, now).await, None);
    stop_agent(&state, &d1, "d1").await;
    assert_eq!(eval(&state, &d1, now).await, None);

    // 2. Dismissed at rest -> holds across hibernate and restart.
    let (_, d2, a2, _, _) = spawn_wt(&state, parent.clone(), "d2", &base, Some("d2\n")).await;
    record_term(&state, &d2, &a2.terminal_epoch, "running", "1", two_h);
    let ep2 = eval(&state, &d2, now).await.unwrap().episode;
    dismiss(&state, &d2, &ep2).await;
    hibernate(&state, &d2, "d2", two_h).await;
    assert_eq!(eval(&state, &d2, now).await, None);
    state.agent_unfinished.clear_memory_for_restart_test();
    assert_eq!(eval(&state, &d2, now).await, None);

    // 3. Dismissed at rest -> holds across account move at 0 turns; reappears after 1 new turn.
    let (_, mv, mv_a1, _, _) = spawn_wt(&state, parent.clone(), "mv", &base, Some("mv\n")).await;
    record_term(&state, &mv, &mv_a1.terminal_epoch, "running", "2", two_h);
    let mv_ep = eval(&state, &mv, now).await.unwrap().episode;
    dismiss(&state, &mv, &mv_ep).await;
    let mv_a2 = move_host(&state, &mv, "acct", "ep-mv-2", "acct-b", now).await;
    state.agent_unfinished.clear_memory_for_restart_test();
    record_term(&state, &mv, &mv_a2.terminal_epoch, "running", "0", two_h);
    assert_eq!(eval(&state, &mv, now).await, None);
    record_term(&state, &mv, &mv_a2.terminal_epoch, "running", "1", two_h);
    assert_ne!(eval(&state, &mv, now).await.unwrap().episode, mv_ep);

    // 4. Terminal & Chat parents already told turn_completed -> dirty + hibernate + restart -> no unfinished notice.
    let mut deliveries = ChildResultDeliveries::new(&state);
    let (tp_rcpt, tp_id, tp_a, tp_ws, tr) = spawn_wt(
        &state,
        json!({ "parent": { "sessionId": PARENT_SESSION, "workspaceId": PARENT_WORKSPACE } }),
        "rep-t",
        &base,
        None,
    )
    .await;
    report_child(&state, &tp_a, "ready", "waiting", ("none", None), "1");
    tick(&state, &mut deliveries).await;
    assert!(
        state
            .store
            .terminal_child_result_already_sent(&tp_rcpt.operation_id)
            .await
            .unwrap()
    );
    std::fs::write(tp_ws.join(&tr), "left\n").unwrap();
    hibernate(&state, &tp_id, "rep-t", two_h).await;
    deliveries.minutes_later(10);
    tick(&state, &mut deliveries).await;
    state.agent_unfinished.clear_memory_for_restart_test();
    tick(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert!(
        !state
            .store
            .terminal_child_unfinished_already_sent(&tp_rcpt.operation_id)
            .await
            .unwrap()
    );

    let (_, cp_id, cp_a, cp_ws, tr) = spawn_wt(&state, parent.clone(), "rep-c", &base, None).await;
    report_child(&state, &cp_a, "ready", "waiting", ("none", None), "1");
    tick(&state, &mut deliveries).await;
    std::fs::write(cp_ws.join(&tr), "left-c\n").unwrap();
    hibernate(&state, &cp_id, "rep-c", two_h).await;
    deliveries.minutes_later(10);
    tick(&state, &mut deliveries).await;
    state.agent_unfinished.clear_memory_for_restart_test();
    tick(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert!(unfinished_inputs(&state, &lead).await.is_empty());

    // 5. Rest -> parent noticed -> hibernate + restart -> no second notice.
    let (nh_rcpt, nh_id, nh_a, _, _) = spawn_wt(&state, parent, "nh", &base, Some("nh\n")).await;
    set_attention(&state, &nh_rcpt.operation_id, now).await;
    report_child(&state, &nh_a, "ready", "waiting", ("none", None), "1");
    record_term(&state, &nh_id, &nh_a.terminal_epoch, "running", "1", two_h);
    tick(&state, &mut deliveries).await;
    let first = unfinished_inputs(&state, &lead).await;
    assert_eq!(first.len(), 1);
    hibernate(&state, &nh_id, "nh", two_h).await;
    deliveries.minutes_later(10);
    tick(&state, &mut deliveries).await;
    state.agent_unfinished.clear_memory_for_restart_test();
    tick(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert_eq!(unfinished_inputs(&state, &lead).await, first);
}

#[tokio::test]
async fn deleted_transcript_preserves_dismissal_and_parent_notice_across_restart() {
    let (root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let accounts = root.path().join("accounts");
    let profile_dir = accounts.join("codex-uf-tx");
    dure_private_files::create_private_directory(&accounts).unwrap();
    dure_private_files::create_private_directory(&profile_dir).unwrap();
    let reg = state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "codex".into(),
                reference_id: "uf-tx-acct".into(),
                profile_directory_name: "codex-uf-tx".into(),
            },
        )
        .await
        .unwrap();
    let lead = BusyLead::start(&state, &[]).await;
    let parent = json!({ "parentAgent": { "agentId": lead.lead.binding.agent_id } });
    let repo = crate::project_catalog::load_project_catalog(&state.projects_catalog_path)
        .unwrap()
        .project("child-result-project")
        .unwrap()
        .root()
        .to_path_buf();
    let base = run_git(&repo, &["rev-parse", "HEAD"]);
    let now = now_ms().unwrap();
    let two_h = now - 2 * REST_AFTER_MS;

    let (_, d_id, _, _, _) = spawn_wt(&state, parent.clone(), "tx-d", &base, Some("tx1\n")).await;
    let r_a = write_rollout(&profile_dir, "conv-uf-a", "turn-a", "Halfway through.");
    let a_a = bind_codex(
        &state,
        &d_id,
        &reg.reference_id,
        &reg.credential_generation,
        "conv-uf-a",
    )
    .await;
    record_term(&state, &d_id, &a_a.terminal_epoch, "running", "1", two_h);
    let with_tx = eval(&state, &d_id, now).await.unwrap();
    assert!(with_tx.episode.starts_with("rest:turn:"));
    assert_eq!(with_tx.last_sentence.as_deref(), Some("Halfway through."));
    dismiss(&state, &d_id, &with_tx.episode).await;

    std::fs::remove_file(&r_a).unwrap();
    assert_eq!(eval(&state, &d_id, now).await, None);
    state.agent_unfinished.clear_memory_for_restart_test();
    record_term(&state, &d_id, &a_a.terminal_epoch, "running", "1", two_h);
    assert_eq!(eval(&state, &d_id, now).await, None);
    hibernate(&state, &d_id, "tx", two_h).await;
    state.agent_unfinished.clear_memory_for_restart_test();
    assert_eq!(eval(&state, &d_id, now).await, None);

    let (n_rcpt, n_id, _, _, _) = spawn_wt(&state, parent, "tx-n", &base, Some("tx2\n")).await;
    set_attention(&state, &n_rcpt.operation_id, now).await;
    let r_b = write_rollout(&profile_dir, "conv-uf-b", "turn-b", "Still working.");
    let a_b = bind_codex(
        &state,
        &n_id,
        &reg.reference_id,
        &reg.credential_generation,
        "conv-uf-b",
    )
    .await;
    report_child(&state, &a_b, "ready", "waiting", ("none", None), "1");
    record_term(&state, &n_id, &a_b.terminal_epoch, "running", "1", two_h);
    let mut d = ChildResultDeliveries::new(&state);
    tick(&state, &mut d).await;
    let first = unfinished_inputs(&state, &lead).await;
    assert_eq!(first.len(), 1);

    std::fs::remove_file(&r_b).unwrap();
    d.minutes_later(10);
    tick(&state, &mut d).await;
    state.agent_unfinished.clear_memory_for_restart_test();
    record_term(&state, &n_id, &a_b.terminal_epoch, "running", "1", two_h);
    tick(&state, &mut ChildResultDeliveries::new(&state)).await;
    assert_eq!(unfinished_inputs(&state, &lead).await, first);
}
