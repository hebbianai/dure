use super::agent_manager_tests::choose;
use super::child_result_delivery_tests::{BusyLead, chat_agent};
use super::*;
use crate::agent_lifecycle;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use dure_app::{
    AGENT_LIFECYCLE_CAPABILITY_V1, AgentGoalPutRequestV1, AgentGoalStatusV1, AgentGoalStore,
    AgentGoalWriter, AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1,
    DEFAULT_AUTO_REMOVE_AFTER_MERGE_MS, PullRequestEventKindV1, PullRequestEventSubjectV1,
    PullRequestEventV1, PullRequestRefV1,
};

async fn lifecycle_request(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec![AGENT_LIFECYCLE_CAPABILITY_V1.into()];
    wire.body = body;
    dispatch(state, &wire).await
}

async fn stop_and_keep_agent(state: &ServiceState, agent_id: &AgentIdV1) {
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
        operation_id: OperationIdV1::new(format!("lifecycle-stop-{}", agent_id.as_str())).unwrap(),
        idempotency_key: format!("lifecycle-stop-key-{}", agent_id.as_str()),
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

fn pr_event(
    kind: PullRequestEventKindV1,
    agent_id: &AgentIdV1,
    run: &str,
    number: u64,
    occurred_at_ms: i64,
) -> PullRequestEventV1 {
    PullRequestEventV1::observed(
        kind,
        PullRequestRefV1 {
            repository: "example/repo".into(),
            number,
            url: format!("https://github.com/example/repo/pull/{number}"),
            head_branch: format!("agent/{}", agent_id.as_str()),
        },
        PullRequestEventSubjectV1 {
            agent_id: agent_id.clone(),
            run: OperationIdV1::new(run).unwrap(),
        },
        occurred_at_ms,
        occurred_at_ms,
    )
}

#[tokio::test]
async fn get_and_put_manage_agent_lifecycle_and_attach_to_run_listings() {
    let (_root, state, _launcher, _deliverer) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed; 2], Vec::new()).await;
    let lead = BusyLead::start(&state, &["worker-ephemeral", "worker-persistent"]).await;
    let ephemeral_id = lead.children[0].binding.agent_id.clone();
    let persistent_id = lead.children[1].binding.agent_id.clone();

    // Unset agent defaults to persistent.
    let initial = lifecycle_request(
        &state,
        agent_lifecycle::GET_OPERATION,
        json!({ "schemaVersion": 1, "agentId": ephemeral_id.as_str() }),
    )
    .await
    .unwrap();
    assert_eq!(
        initial,
        json!({
            "schemaVersion": 1,
            "agentId": ephemeral_id.as_str(),
            "mode": "persistent",
            "autoRemoveAfterMergeMs": null,
            "updatedAtMs": null,
        })
    );

    // Put ephemeral with default grace period.
    let updated = lifecycle_request(
        &state,
        agent_lifecycle::PUT_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": ephemeral_id.as_str(),
            "mode": "ephemeral",
        }),
    )
    .await
    .unwrap();
    assert_eq!(updated["mode"], "ephemeral");
    assert_eq!(updated["autoRemoveAfterMergeMs"], Value::Null);
    assert!(updated["updatedAtMs"].as_i64().is_some());

    // Setting a grace window on persistent is refused with backend_request_invalid.
    let invalid = lifecycle_request(
        &state,
        agent_lifecycle::PUT_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": persistent_id.as_str(),
            "mode": "persistent",
            "autoRemoveAfterMergeMs": 1_000,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(
        backend_error_body(invalid)["code"].as_str(),
        Some("backend_request_invalid")
    );

    // Run listing attaches lifecycle only for ephemeral runs.
    let mut list_req = orchestration_backend_request(&state, "list", "", Value::Null);
    list_req.operation = "agent_spawn.list".into();
    list_req.expected.required_capabilities = vec!["agent_spawn.list".into()];
    list_req.body = json!({ "schemaVersion": 1, "after": null, "selector": null });
    let listed = dispatch(&state, &list_req).await.unwrap();
    let runs = listed["runs"].as_array().unwrap();
    let eph_entry = runs
        .iter()
        .find(|entry| entry["agentId"] == ephemeral_id.as_str())
        .unwrap();
    let per_entry = runs
        .iter()
        .find(|entry| entry["agentId"] == persistent_id.as_str())
        .unwrap();
    assert_eq!(
        eph_entry["lifecycle"],
        json!({
            "mode": "ephemeral",
            "autoRemoveAfterMergeMs": DEFAULT_AUTO_REMOVE_AFTER_MERGE_MS,
        })
    );
    assert!(per_entry.get("lifecycle").is_none());
    state
        .store
        .follow_checks(&ephemeral_id, true)
        .await
        .unwrap();
    super::terminal_inbox_tests::failed_checks(
        &state,
        &ephemeral_id,
        eph_entry["operationId"].as_str().unwrap(),
    )
    .await;
    state
        .store
        .record_check_delivery(
            &ephemeral_id,
            "https://github.com/example/app/pull/12",
            &"a".repeat(40),
            "told",
        )
        .await
        .unwrap();
    let old = dispatch(&state, &list_req).await.unwrap();
    assert!(
        old["runs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|run| run.get("followChecks").is_none())
    );
    list_req
        .expected
        .required_capabilities
        .push("agent_runtime.follow_checks.v1".into());
    let new = dispatch(&state, &list_req).await.unwrap();
    for run in new["runs"].as_array().unwrap() {
        if run["agentId"] == ephemeral_id.as_str() {
            assert_eq!(
                run["followChecks"]["lastFailure"],
                json!({"number":12,"headCommit":"a".repeat(40),"state":"told"})
            );
        }
        assert_eq!(
            run["followChecks"]["enabled"],
            run["agentId"] == ephemeral_id.as_str()
        );
    }
}

#[tokio::test]
async fn sweep_removes_only_eligible_merged_stopped_ephemeral_agents() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (eligible_chat, _) = chat_agent(
        &state,
        "worker-eligible",
        "Eligible worker",
        "conv-eligible",
        "int-eligible",
    )
    .await;
    let (persistent_chat, _) = chat_agent(
        &state,
        "worker-persistent",
        "Persistent worker",
        "conv-persistent",
        "int-persistent",
    )
    .await;
    let (mixed_chat, _) = chat_agent(
        &state,
        "worker-mixed",
        "Mixed PR worker",
        "conv-mixed",
        "int-mixed",
    )
    .await;
    let (grace_chat, _) = chat_agent(
        &state,
        "worker-grace",
        "Grace worker",
        "conv-grace",
        "int-grace",
    )
    .await;

    let eligible = &eligible_chat.binding.agent_id;
    let persistent = &persistent_chat.binding.agent_id;
    let mixed_open = &mixed_chat.binding.agent_id;
    let within_grace = &grace_chat.binding.agent_id;

    let merge_at = 1_700_000_000_000_i64;
    let after_grace = merge_at + DEFAULT_AUTO_REMOVE_AFTER_MERGE_MS as i64;

    // Mark eligible, mixed_open, and within_grace as ephemeral (persistent stays default).
    for agent_id in [eligible, mixed_open, within_grace] {
        lifecycle_request(
            &state,
            agent_lifecycle::PUT_OPERATION,
            json!({
                "schemaVersion": 1,
                "agentId": agent_id.as_str(),
                "mode": "ephemeral",
            }),
        )
        .await
        .unwrap();
    }

    // Stop all four cleanly (so their runtimes are stopped and idle).
    for agent_id in [eligible, persistent, mixed_open, within_grace] {
        stop_and_keep_agent(&state, agent_id).await;
    }

    // Record PR events:
    // - eligible: PR #10 opened + merged at merge_at
    // - persistent: PR #11 opened + merged at merge_at (should NOT be removed)
    // - mixed_open: PR #12 merged + PR #13 still open (should NOT be removed)
    // - within_grace: PR #14 merged only 10 minutes before after_grace (should NOT be removed)
    let checked = |agent, run, number| {
        let pr = pr_event(PullRequestEventKindV1::Opened, agent, run, number, merge_at);
        PullRequestEventV1::observed_checks(
            pr.pull_request,
            pr.subject,
            dure_app::PullRequestChecksV1 {
                state: dure_app::PullRequestCheckStateV1::Passed,
                head_commit: "a".repeat(40),
            },
            after_grace - 1,
        )
    };
    state
        .store
        .record_pull_request_events(&[
            pr_event(
                PullRequestEventKindV1::Opened,
                eligible,
                "run-eligible",
                10,
                merge_at - 60_000,
            ),
            pr_event(
                PullRequestEventKindV1::Merged,
                eligible,
                "run-eligible",
                10,
                merge_at,
            ),
            // Closing and reopening another Run's PR does not give it to eligible.
            pr_event(
                PullRequestEventKindV1::Opened,
                persistent,
                "run-persistent",
                15,
                merge_at - 60_000,
            ),
            pr_event(
                PullRequestEventKindV1::Closed,
                eligible,
                "run-eligible",
                15,
                merge_at - 50_000,
            ),
            pr_event(
                PullRequestEventKindV1::Reopened,
                eligible,
                "run-eligible",
                15,
                merge_at - 40_000,
            ),
            // Passing checks neither grant ownership nor count as a merge.
            checked(eligible, "run-eligible", 15),
            checked(mixed_open, "run-mixed", 13),
            pr_event(
                PullRequestEventKindV1::Opened,
                persistent,
                "run-persistent",
                11,
                merge_at - 60_000,
            ),
            pr_event(
                PullRequestEventKindV1::Merged,
                persistent,
                "run-persistent",
                11,
                merge_at,
            ),
            pr_event(
                PullRequestEventKindV1::Opened,
                mixed_open,
                "run-mixed",
                12,
                merge_at - 60_000,
            ),
            pr_event(
                PullRequestEventKindV1::Merged,
                mixed_open,
                "run-mixed",
                12,
                merge_at,
            ),
            pr_event(
                PullRequestEventKindV1::Opened,
                mixed_open,
                "run-mixed",
                13,
                merge_at - 30_000,
            ),
            pr_event(
                PullRequestEventKindV1::Opened,
                within_grace,
                "run-grace",
                14,
                after_grace - 15 * 60_000,
            ),
            pr_event(
                PullRequestEventKindV1::Merged,
                within_grace,
                "run-grace",
                14,
                after_grace - 10 * 60_000,
            ),
        ])
        .await
        .unwrap();

    let removed = agent_lifecycle::sweep_once(&state, after_grace).await;
    assert_eq!(removed, vec![eligible.clone()]);
    assert_eq!(
        agent_lifecycle::sweep_candidate_for_test(&state, mixed_open, after_grace).await,
        agent_lifecycle::SweepOutcome::Skipped("pr_missing_or_unmerged")
    );
    assert_eq!(
        agent_lifecycle::sweep_candidate_for_test(&state, within_grace, after_grace).await,
        agent_lifecycle::SweepOutcome::Skipped("within_grace_window")
    );

    // Eligible agent is now permanently removed; its durable Agent record
    // (preserving workspace/conversation references) remains intact.
    assert!(
        read_from(&state.store, eligible)
            .await
            .unwrap()
            .is_removed()
    );
    assert!(state.store.agent(eligible).await.unwrap().is_some());

    // Other three are untouched.
    for kept in [persistent, mixed_open, within_grace] {
        assert!(
            !read_from(&state.store, kept).await.unwrap().is_removed(),
            "{kept} must not be removed",
        );
    }

    // Running the sweep again is a no-op for the already-removed agent.
    assert!(
        agent_lifecycle::sweep_once(&state, after_grace + 60_000)
            .await
            .is_empty()
    );

    // Once within_grace's 30-minute grace window passes, it is removed too.
    let later = after_grace + 20 * 60_000;
    assert_eq!(
        agent_lifecycle::sweep_once(&state, later).await,
        vec![within_grace.clone()]
    );
}

#[tokio::test]
async fn sweep_blocks_on_active_goal_managed_children_and_working_runtime() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (goal_chat, _) = chat_agent(
        &state,
        "worker-has-goal",
        "Goal worker",
        "conv-goal",
        "int-goal",
    )
    .await;
    let (child_chat, _) = chat_agent(
        &state,
        "worker-has-child",
        "Lead worker",
        "conv-child",
        "int-child",
    )
    .await;
    let (mut working_chat, _) = chat_agent(
        &state,
        "worker-working",
        "Working worker",
        "conv-working",
        "int-working",
    )
    .await;

    let merge_at = 1_700_000_000_000_i64;
    let after_grace = merge_at + DEFAULT_AUTO_REMOVE_AFTER_MERGE_MS as i64 + 60_000;

    let has_goal = &goal_chat.binding.agent_id;
    let has_child = &child_chat.binding.agent_id;
    let still_working = working_chat.binding.agent_id.clone();

    for (index, agent_id) in [has_goal, has_child, &still_working]
        .into_iter()
        .enumerate()
    {
        lifecycle_request(
            &state,
            agent_lifecycle::PUT_OPERATION,
            json!({
                "schemaVersion": 1,
                "agentId": agent_id.as_str(),
                "mode": "ephemeral",
            }),
        )
        .await
        .unwrap();
        let pr_number = 20 + index as u64;
        let run_id = format!("run-guard-{index}");
        state
            .store
            .record_pull_request_events(&[
                pr_event(
                    PullRequestEventKindV1::Opened,
                    agent_id,
                    &run_id,
                    pr_number,
                    merge_at - 10_000,
                ),
                pr_event(
                    PullRequestEventKindV1::Merged,
                    agent_id,
                    &run_id,
                    pr_number,
                    merge_at,
                ),
            ])
            .await
            .unwrap();
    }

    // 1. has_goal is stopped, but has an Active goal.
    stop_and_keep_agent(&state, has_goal).await;
    state
        .store
        .put_agent_goal(
            &AgentGoalPutRequestV1 {
                schema_version: 1,
                agent_id: has_goal.clone(),
                expected_revision: 0,
                idempotency_key: "lifecycle-active-goal".into(),
                objective: "Wait for follow-up".into(),
                status: AgentGoalStatusV1::Active,
                detail: None,
            },
            AgentGoalWriter::Person,
            merge_at,
        )
        .await
        .unwrap();

    // 2. has_child is stopped, but manages another active agent.
    stop_and_keep_agent(&state, has_child).await;
    known_agent(&state, "grandchild-active", "project-one").await;
    choose(
        &state,
        &["grandchild-active"],
        json!({ "agentId": has_child.as_str() }),
    )
    .await
    .unwrap();

    // 3. still_working is running an active turn (TurnStarted, no TurnCompleted).
    working_chat
        .commit(
            &state,
            vec![
                working_chat.message(
                    "work-user-1",
                    AgentTimelineMessageRoleV1::User,
                    "Verify release",
                ),
                working_chat.lifecycle("work-start-1", AgentTimelineLifecycleStateV1::TurnStarted),
            ],
        )
        .await;

    assert_eq!(
        agent_lifecycle::sweep_candidate_for_test(&state, has_goal, after_grace).await,
        agent_lifecycle::SweepOutcome::Skipped("active_goal")
    );
    assert_eq!(
        agent_lifecycle::sweep_candidate_for_test(&state, has_child, after_grace).await,
        agent_lifecycle::SweepOutcome::Skipped("manages_children")
    );
    assert_eq!(
        agent_lifecycle::sweep_candidate_for_test(&state, &still_working, after_grace).await,
        agent_lifecycle::SweepOutcome::Skipped("runtime_not_idle")
    );
    let removed = agent_lifecycle::sweep_once(&state, after_grace).await;
    assert!(removed.is_empty(), "unexpected removals: {removed:?}");

    // Once the goal is completed, has_goal becomes eligible and is removed.
    state
        .store
        .put_agent_goal(
            &AgentGoalPutRequestV1 {
                schema_version: 1,
                agent_id: has_goal.clone(),
                expected_revision: 1,
                idempotency_key: "lifecycle-complete-goal".into(),
                objective: "Wait for follow-up".into(),
                status: AgentGoalStatusV1::Complete,
                detail: None,
            },
            AgentGoalWriter::Person,
            after_grace,
        )
        .await
        .unwrap();
    // Not while somebody keeps it awake (#3928).
    state.store.keep_agent_awake(has_goal, true).await.unwrap();
    assert_eq!(
        agent_lifecycle::sweep_candidate_for_test(&state, has_goal, after_grace).await,
        agent_lifecycle::SweepOutcome::Skipped("kept_awake")
    );
    state.store.keep_agent_awake(has_goal, false).await.unwrap();
    let removed_after = agent_lifecycle::sweep_once(&state, after_grace).await;
    assert_eq!(removed_after, vec![has_goal.clone()]);
}

/// The agent that opened a pull request is done with it when it merges, also
/// when the merge falls into another agent's later Run on the branch.
#[tokio::test]
async fn sweep_removes_the_opener_after_a_merge_under_another_agents_run() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (opener_chat, _) = chat_agent(
        &state,
        "worker-opener",
        "Opening worker",
        "conv-opener",
        "int-opener",
    )
    .await;
    let (later_chat, _) = chat_agent(
        &state,
        "worker-later",
        "Later worker",
        "conv-later",
        "int-later",
    )
    .await;
    let opener = &opener_chat.binding.agent_id;
    let later = &later_chat.binding.agent_id;
    let merge_at = 1_700_000_000_000_i64;
    let after_grace = merge_at + DEFAULT_AUTO_REMOVE_AFTER_MERGE_MS as i64;

    lifecycle_request(
        &state,
        agent_lifecycle::PUT_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": opener.as_str(),
            "mode": "ephemeral",
        }),
    )
    .await
    .unwrap();
    for agent_id in [opener, later] {
        stop_and_keep_agent(&state, agent_id).await;
    }
    state
        .store
        .record_pull_request_events(&[pr_event(
            PullRequestEventKindV1::Opened,
            opener,
            "run-opener",
            20,
            merge_at - 60_000,
        )])
        .await
        .unwrap();
    assert_eq!(
        agent_lifecycle::sweep_candidate_for_test(&state, opener, after_grace).await,
        agent_lifecycle::SweepOutcome::Skipped("pr_missing_or_unmerged")
    );

    state
        .store
        .record_pull_request_events(&[pr_event(
            PullRequestEventKindV1::Merged,
            later,
            "run-later",
            20,
            merge_at,
        )])
        .await
        .unwrap();
    assert_eq!(
        agent_lifecycle::sweep_candidate_for_test(&state, opener, after_grace - 1).await,
        agent_lifecycle::SweepOutcome::Skipped("within_grace_window")
    );
    assert_eq!(
        agent_lifecycle::sweep_once(&state, after_grace).await,
        vec![opener.clone()]
    );
    assert!(read_from(&state.store, opener).await.unwrap().is_removed());
    // The later agent keeps the default mode and stays.
    assert!(!read_from(&state.store, later).await.unwrap().is_removed());
}

#[tokio::test]
async fn sweep_does_nothing_without_mutation_authority() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (worker_chat, _) = chat_agent(
        &state,
        "worker-deferred",
        "Deferred worker",
        "conv-deferred",
        "int-deferred",
    )
    .await;
    let worker = &worker_chat.binding.agent_id;
    let merge_at = 1_700_000_000_000_i64;
    let after_grace = merge_at + DEFAULT_AUTO_REMOVE_AFTER_MERGE_MS as i64 + 60_000;

    lifecycle_request(
        &state,
        agent_lifecycle::PUT_OPERATION,
        json!({
            "schemaVersion": 1,
            "agentId": worker.as_str(),
            "mode": "ephemeral",
        }),
    )
    .await
    .unwrap();
    stop_and_keep_agent(&state, worker).await;
    state
        .store
        .record_pull_request_events(&[
            pr_event(
                PullRequestEventKindV1::Opened,
                worker,
                "run-deferred",
                99,
                merge_at - 10_000,
            ),
            pr_event(
                PullRequestEventKindV1::Merged,
                worker,
                "run-deferred",
                99,
                merge_at,
            ),
        ])
        .await
        .unwrap();

    // Relinquish mutation authority by removing the canonical descriptor.
    fs::remove_file(&state.canonical_descriptor_path).unwrap();
    assert!(!state.is_mutation_authority());
    assert_eq!(
        agent_lifecycle::sweep_candidate_for_test(&state, worker, after_grace).await,
        agent_lifecycle::SweepOutcome::Skipped("not_mutation_authority")
    );
    assert!(
        agent_lifecycle::sweep_once(&state, after_grace)
            .await
            .is_empty()
    );
    assert!(!read_from(&state.store, worker).await.unwrap().is_removed());

    // Once mutation authority is restored, the same eligible worker is removed.
    make_fixture_mutation_authority(&mut state);
    assert_eq!(
        agent_lifecycle::sweep_once(&state, after_grace).await,
        vec![worker.clone()]
    );
    assert!(read_from(&state.store, worker).await.unwrap().is_removed());
}

#[tokio::test]
async fn pull_request_attach_distinguishes_unknown_merged_expired_and_told() {
    let (_root, state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    let lead = BusyLead::start(&state, &["worker-ephemeral"]).await;
    let agent = &lead.children[0].binding.agent_id;
    let store = &state.store;
    store.follow_checks(agent, true).await.unwrap();
    let mut receipt = lead.runs[0].clone();
    let url = "https://github.com/example/app/pull/12";
    for delivery in ["waiting", "queued", "told"] {
        store
            .record_check_delivery(agent, url, &"a".repeat(40), delivery)
            .await
            .unwrap();
        for (lifecycle, created, expected) in [
            ("opened", now_ms().unwrap(), "unknown"),
            ("merged", now_ms().unwrap(), "withdrawn"),
            ("closed", now_ms().unwrap(), "withdrawn"),
            ("opened", 1, "withdrawn"),
        ] {
            receipt.created_at_ms = created;
            let mut runs = [json!({"pullRequests":[{"number":12,"url":url,"state":lifecycle}]})];
            crate::pull_requests::follow::attach(
                store,
                state.pull_requests.observations(),
                std::slice::from_ref(&receipt),
                &mut runs,
            )
            .await;
            assert_eq!(
                runs[0]["followChecks"]["lastFailure"]["state"],
                if delivery == "told" { "told" } else { expected },
                "{delivery}, {lifecycle}, {created}"
            );
        }
    }
}

#[tokio::test]
async fn pull_request_outside_review_is_for_a_person_and_removal_stops_pending_reviews() {
    use crate::pull_requests::tests::{observe_reviews, review};
    let (_root, mut state, _, _) =
        fixture_with_delivery(vec![LaunchOutcome::Succeed], Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let lead = BusyLead::start(&state, &["worker-ephemeral"]).await;
    let agent = &lead.children[0].binding.agent_id;
    let store = &state.store;
    store.follow_checks(agent, true).await.unwrap();
    let events = super::terminal_inbox_tests::failed_checks(&state, agent, "run").await;
    let mut outsider = review(45, "COMMENTED");
    outsider["authorCanPushToRepository"] = json!(false);
    observe_reviews(&state, json!([outsider]), "OPEN").await;
    let observations = state.pull_requests.observations();
    assert!(
        observations
            .failures
            .pending(store)
            .await
            .unwrap()
            .is_empty()
    );
    let url = &events[0].pull_request.url;
    let mut runs = [json!({"pullRequests":[{"number":12,"url":url,"state":"opened"}]})];
    crate::pull_requests::follow::attach(store, observations, &lead.runs[..1], &mut runs).await;
    assert_eq!(
        runs[0]["followChecks"]["outsideReviews"],
        json!([format!("{url}#pullrequestreview-45")])
    );
    let mut bot = review(47, "COMMENTED");
    bot["author"]["__typename"] = json!("Bot");
    observe_reviews(&state, json!([bot]), "OPEN").await;
    crate::pull_requests::follow::attach(store, observations, &lead.runs[..1], &mut runs).await;
    assert!(runs[0]["followChecks"].get("outsideReviews").is_none());
    assert_eq!(
        runs[0]["followChecks"]["botReviews"],
        json!([format!("{url}#pullrequestreview-47")])
    );
    assert!(
        observations
            .failures
            .pending(store)
            .await
            .unwrap()
            .is_empty()
    );
    observe_reviews(&state, json!([review(46, "COMMENTED")]), "OPEN").await;
    crate::pull_requests::follow::attach(store, observations, &lead.runs[..1], &mut runs).await;
    assert!(runs[0]["followChecks"].get("botReviews").is_none());
    let due = observations.failures.pending(store).await.unwrap();
    assert_eq!(due.len(), 1);
    stop_and_keep_agent(&state, agent).await;
    let intent = store
        .effective_agent_runtime_close(agent)
        .await
        .unwrap()
        .unwrap()
        .intent;
    store
        .admit_agent_runtime_removal(
            &intent,
            &dure_app::AgentRuntimeRemovalPlanV1 {
                checkout: None,
                managed_roots: vec![],
            },
        )
        .await
        .unwrap();
    store
        .finish_agent_runtime_removal(&intent.operation_id, now_ms().unwrap())
        .await
        .unwrap();
    assert_eq!(
        due[0].typing(&state, true).await.unwrap_err().code,
        "agent_inbox_busy"
    );
    assert!(
        observations
            .failures
            .pending(store)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_claim_merge_never_removes_the_agent_or_its_folder_even_beside_a_run_opening() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (chat, _) = chat_agent(&state, "claimed", "Claimed", "conv-claimed", "int-claimed").await;
    let agent = &chat.binding.agent_id;
    lifecycle_request(
        &state,
        agent_lifecycle::PUT_OPERATION,
        json!({"schemaVersion":1,"agentId":agent,"mode":"ephemeral"}),
    )
    .await
    .unwrap();
    stop_and_keep_agent(&state, agent).await;
    let file = root.path().join("work");
    fs::write(&file, "kept").unwrap();
    let now = now_ms().unwrap();
    let merged = now - DEFAULT_AUTO_REMOVE_AFTER_MERGE_MS as i64;
    for number in [1, 2] {
        let event = pr_event(PullRequestEventKindV1::Merged, agent, "run", number, merged)
            .with_source(dure_app::PullRequestSourceV1::Claim);
        let mut events = vec![event];
        if number == 2 {
            events.push(pr_event(
                PullRequestEventKindV1::Opened,
                agent,
                "run",
                number,
                merged - 1,
            ));
        }
        state
            .store
            .record_pull_request_events(&events)
            .await
            .unwrap();
        assert_eq!(
            agent_lifecycle::sweep_candidate_for_test(&state, agent, now).await,
            agent_lifecycle::SweepOutcome::Skipped("pr_missing_or_unmerged")
        );
        assert!(!read_from(&state.store, agent).await.unwrap().is_removed());
        assert_eq!(fs::read_to_string(&file).unwrap(), "kept");
    }
}

#[tokio::test]
async fn a_claim_opening_cannot_hide_an_open_run_pr_beside_a_merged_one() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let (chat, _) = chat_agent(&state, "worker", "Worker", "conv-worker", "int-worker").await;
    let agent = &chat.binding.agent_id;
    lifecycle_request(
        &state,
        agent_lifecycle::PUT_OPERATION,
        json!({"schemaVersion":1,"agentId":agent,"mode":"ephemeral"}),
    )
    .await
    .unwrap();
    stop_and_keep_agent(&state, agent).await;
    let now = now_ms().unwrap();
    let merged = now - DEFAULT_AUTO_REMOVE_AFTER_MERGE_MS as i64;
    let prior = pr_event(
        PullRequestEventKindV1::Opened,
        &AgentIdV1::new("first").unwrap(),
        "claim",
        10,
        merged - 2,
    )
    .with_source(dure_app::PullRequestSourceV1::Claim);
    state
        .store
        .record_pull_request_events(&[
            prior,
            pr_event(PullRequestEventKindV1::Opened, agent, "run", 10, merged - 2),
            pr_event(PullRequestEventKindV1::Merged, agent, "run", 11, merged),
        ])
        .await
        .unwrap();
    assert_eq!(
        agent_lifecycle::sweep_candidate_for_test(&state, agent, now).await,
        agent_lifecycle::SweepOutcome::Skipped("pr_missing_or_unmerged")
    );
    assert!(!read_from(&state.store, agent).await.unwrap().is_removed());
}
