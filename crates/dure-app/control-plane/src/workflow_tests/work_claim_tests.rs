use super::*;

async fn claim_request(state: &Arc<ServiceState>, operation: &str, body: Value) -> Value {
    request_over_test_connection(Arc::clone(state), operation, "work_claim.v1", body).await
}

fn claim(holder: &str, issue: &str, paths: &[&str]) -> Value {
    json!({
        "repository": "/work/repo/.git",
        "holder": holder,
        "sessionId": format!("session-{holder}"),
        "issue": issue,
        "branch": format!("agent/{holder}"),
        "paths": paths,
    })
}

#[tokio::test]
async fn claims_are_declared_listed_checked_and_released_over_the_backend_wire() {
    let (_root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);

    let first = claim_request(
        &state,
        "work_claim.put",
        json!({ "schemaVersion": 1, "claim": claim("engine-1", "2", &["Sources/Engine/**"]) }),
    )
    .await;
    assert_eq!(first["kind"], BACKEND_RESPONSE_KIND, "{first}");
    assert_eq!(first["result"]["recorded"], true);
    assert_eq!(first["result"]["overlaps"], json!([]));
    assert_eq!(first["result"]["claim"]["claim"]["holder"], "engine-1");

    let check = claim_request(
        &state,
        "work_claim.put",
        json!({
            "schemaVersion": 1,
            "claim": claim("engine-2", "3", &["Sources/Engine/Core/A.swift", "Sources/UI"]),
            "dryRun": true,
        }),
    )
    .await;
    assert_eq!(check["result"]["recorded"], false, "{check}");
    assert_eq!(
        check["result"]["overlaps"],
        json!([{
            "held": first["result"]["claim"],
            "reasons": ["paths"],
            "paths": [{ "mine": "Sources/Engine/Core/A.swift", "theirs": "Sources/Engine/**" }],
        }])
    );

    let listed = claim_request(&state, "work_claim.list", json!({ "schemaVersion": 1 })).await;
    assert_eq!(
        listed["result"],
        json!({ "schemaVersion": 1, "claims": [first["result"]["claim"]], "complete": true })
    );
    let other_repository = claim_request(
        &state,
        "work_claim.list",
        json!({ "schemaVersion": 1, "repository": "/work/other/.git" }),
    )
    .await;
    assert_eq!(other_repository["result"]["claims"], json!([]));

    let released = claim_request(
        &state,
        "work_claim.release",
        json!({ "schemaVersion": 1, "repository": "/work/repo/.git", "holder": "engine-1" }),
    )
    .await;
    assert_eq!(released["result"]["released"], first["result"]["claim"]);
    let again = claim_request(
        &state,
        "work_claim.release",
        json!({ "schemaVersion": 1, "repository": "/work/repo/.git", "holder": "engine-1" }),
    )
    .await;
    assert_eq!(again["result"]["released"], Value::Null);
}

#[tokio::test]
async fn issue_claims_are_independent_until_a_legacy_put() {
    assert!(control_plane_capabilities().contains(&"work_claim.per_issue.v1".to_string()));
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let put = async |issue: &str, keep| {
        let mut body = json!({"schemaVersion":1,"claim":claim("lead",issue,&[])});
        if keep {
            body["keepOtherIssues"] = json!(true);
        }
        claim_request(&state, "work_claim.put", body).await["result"].clone()
    };
    let list = async || {
        claim_request(&state, "work_claim.list", json!({"schemaVersion":1})).await["result"]["claims"].clone()
    };
    let first = put("1", true).await;
    let second = put("2", true).await;
    assert_eq!(second["overlaps"], json!([]));
    assert_eq!(list().await.as_array().unwrap().len(), 2);
    let release =
        json!({"schemaVersion":1,"holder":"lead","repository":"/work/repo/.git","issue":"1"});
    let answer = claim_request(&state, "work_claim.release", release).await;
    assert_eq!(answer["result"]["released"], first["claim"]);
    assert_eq!(list().await, json!([second["claim"]]));
    put("1", true).await;
    let legacy = put("3", false).await;
    assert_eq!(list().await, json!([legacy["claim"]]));
    let next = put("4", true).await;
    let all = claim_request(
        &state,
        "work_claim.release",
        json!({"schemaVersion":1,"holder":"lead","repository":"/work/repo/.git"}),
    )
    .await;
    assert_eq!(all["result"]["released"], next["claim"]);
    assert_eq!(
        all["result"]["releasedClaims"],
        json!([next["claim"], legacy["claim"]])
    );
    assert_eq!(list().await, json!([]));
}

#[tokio::test]
async fn invalid_claims_are_refused_as_terminal_with_the_reason() {
    let (_root, mut state, _launcher, _prompt_deliverer) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    for body in [
        json!({ "schemaVersion": 1, "claim": claim("engine-1", "2", &["/etc/passwd"]) }),
        json!({ "schemaVersion": 1, "claim": { "repository": "/work/repo/.git", "holder": "engine-1" } }),
        json!({ "schemaVersion": 1, "claim": claim("engine-1", "2", &[]), "unknown": true }),
        json!({ "schemaVersion": 2, "claim": claim("engine-1", "2", &[]) }),
    ] {
        let response = claim_request(&state, "work_claim.put", body).await;
        assert_eq!(response["kind"], BACKEND_ERROR_KIND, "{response}");
        assert_eq!(response["error"]["code"], "work_claim_request_invalid");
        assert_eq!(response["error"]["details"]["disposition"], "terminal");
    }
    let listed = claim_request(&state, "work_claim.list", json!({ "schemaVersion": 1 })).await;
    assert_eq!(listed["result"]["claims"], json!([]));
}

async fn progress(state: &Arc<ServiceState>, repository: Option<&str>) -> Value {
    let response = request_over_test_connection(
        Arc::clone(state),
        "work_claim.progress",
        "work_claim.progress.v1",
        json!({"schemaVersion":1, "repository":repository}),
    )
    .await;
    assert_eq!(response["kind"], BACKEND_RESPONSE_KIND, "{response}");
    response["result"].clone()
}

async fn accept(state: &ServiceState, agent: &str, issue: &str, repository: &str) {
    accept_on(
        state,
        agent,
        issue,
        repository,
        Some(&format!("agent/{agent}")),
    )
    .await;
}

async fn accept_on(
    state: &ServiceState,
    agent: &str,
    issue: &str,
    repository: &str,
    branch: Option<&str>,
) {
    let mut row = claim(agent, issue, &[]);
    row["branch"] = json!(branch);
    row["repository"] = json!(repository);
    row["note"] = json!("private claim text");
    let put =
        serde_json::from_value(json!({"schemaVersion":1, "claim":row, "keepOtherIssues":true}))
            .unwrap();
    state
        .store
        .put_work_claim(&put, 123, Some(AgentIdV1::new(agent).unwrap()))
        .await
        .unwrap();
}

#[tokio::test]
async fn progress_reads_all_issues_of_a_lead_and_drops_a_released_claim() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    let state = Arc::new(state);
    let repo = "/work/repo/.git";
    accept(&state, "lead", "1", repo).await;
    let result = progress(&state, None).await;
    assert_eq!(
        result,
        json!({"schemaVersion":1,"complete":true,"items":[{
            "repository":repo, "issue":"1","lead":"lead","claimedAtMs":123,
            "state":"no_worker","owner":null,"evidence":[{"kind":"claim","agentId":"lead"}]
        }]})
    );
    assert_eq!(progress(&state, Some("/other")).await["items"], json!([]));
    state
        .store
        .release_work_claims(repo, "lead", Some("1"))
        .await
        .unwrap();
    assert_eq!(progress(&state, None).await["items"], json!([]));
    for i in 0..257 {
        accept(&state, "lead", &i.to_string(), repo).await;
    }
    let result = progress(&state, Some(repo)).await;
    assert_eq!(result["items"].as_array().unwrap().len(), 257);
    assert_eq!(result["complete"], true);
}

async fn run_record(state: &ServiceState, agent: &str, parent: Option<&str>) {
    let db = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query("INSERT INTO agent_spawn_events (event_id,operation_id,sequence,plan_token,idempotency_key,agent_id,body_json,recorded_at_ms,started_by_agent)
            VALUES (?1,?1,1,'token',?1,?2,'{}',1,?3)")
        .bind(format!("run-{agent}")).bind(agent).bind(parent.map(|_| true))
        .execute(&db).await.unwrap();
    let receipt = json!({"operationId":format!("run-{agent}"),"state":"succeeded",
        "updatedAtMs":1,"lastSequence":1,"plan":{"agentId":agent,"request":{
        "parentAgent":parent.map(|id|json!({"agentId":id}))
    }}});
    sqlx::query("INSERT INTO agent_spawn_receipts (operation_id,idempotency_key,plan_token,state,last_sequence,receipt_json,created_at_ms,updated_at_ms)
            VALUES (?1,?1,'token','succeeded',1,?2,1,1)")
        .bind(format!("run-{agent}")).bind(receipt.to_string())
        .execute(&db).await.unwrap();
}

async fn read_progress(state: &ServiceState) -> Value {
    crate::work_claim::invoke(
        state,
        "work_claim.progress",
        &json!({"schemaVersion":1}),
        None,
    )
    .await
    .unwrap()
}

async fn line(state: &ServiceState, expected: &str, owner: Option<&str>) -> Value {
    let result = read_progress(state).await;
    assert_eq!(result["items"].as_array().unwrap().len(), 1, "{result}");
    let item = &result["items"][0];
    assert_eq!(result["complete"], expected != "unknown", "{result}");
    assert_eq!(item["state"], expected, "{result}");
    assert_eq!(item["owner"], json!(owner), "{result}");
    assert!(!item.to_string().contains("private claim text"));
    item["evidence"].clone()
}

#[tokio::test]
async fn progress_distinguishes_a_lead_turn_from_a_live_worker_and_an_unreachable_host() {
    use crate::host_pass::tests::{FakeHosts, OTHER, probed, resting};
    let mut hosts = FakeHosts::new().await;
    let repo = "/repo/.git";
    for (name, parent) in [("lead", None), ("worker", Some("lead"))] {
        hosts.add(name, OTHER).await;
        run_record(&hosts.state, name, parent).await;
    }
    let answer = |id: &str, activity: &str| {
        let mut probe = probed(id, "healthy");
        let mut runtime = resting(1);
        runtime["terminal_epoch"] = json!(format!("{id}-terminal"));
        runtime["activity"] = json!(activity);
        probe["agentRuntimeState"] = runtime;
        probe
    };
    accept(&hosts.state, "lead", "1", repo).await;
    hosts.answer("lead", answer("lead", "waiting"));
    line(&hosts.state, "no_worker", None).await;
    hosts.answer("lead", answer("lead", "working"));
    line(&hosts.state, "running", Some("lead")).await;
    hosts.answer("lead", answer("lead", "waiting"));
    accept(&hosts.state, "worker", "1", repo).await;
    hosts.answer("worker", probed("worker", "stale_transport"));
    line(&hosts.state, "unknown", None).await;
    hosts.answer("worker", answer("worker", "working"));
    line(&hosts.state, "running", Some("worker")).await;
    hosts.answer("worker", probed("worker", "exited"));
    let evidence = line(&hosts.state, "no_worker", None).await;
    assert!(evidence.as_array().unwrap().contains(
        &json!({"kind":"run","agentId":"worker","operationId":"run-worker","status":"ended"})
    ));
    hosts
        .state
        .store
        .release_work_claim(repo, "lead")
        .await
        .unwrap();
    let result = crate::work_claim::invoke(
        &hosts.state,
        "work_claim.progress",
        &json!({"schemaVersion":1}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(result["items"], json!([]));
}

#[tokio::test]
async fn progress_follows_both_workers_and_only_a_release_containing_the_merge() {
    use crate::host_pass::tests::{FakeHosts, OTHER, probed};
    use dure_app::{
        PullRequestEventKindV1 as Kind, PullRequestEventSubjectV1, PullRequestEventV1,
        PullRequestRefV1,
    };
    let mut hosts = FakeHosts::new().await;
    let root = crate::workspace_git::tests::repository().await;
    let repo = dure_git_checkout::locate_checkout(root.path())
        .unwrap()
        .git_common_dir;
    let git = |args: &[&str]| repo_git(root.path(), args);
    let merge = git(&["rev-parse", "HEAD"]);
    git(&["tag", "safety-copy"]);
    accept(&hosts.state, "lead", "1", &repo).await;
    for name in ["one", "two"] {
        hosts.add(name, OTHER).await;
        run_record(&hosts.state, name, Some("lead")).await;
        hosts.answer(name, probed(name, "exited"));
        accept(&hosts.state, name, "1", &repo).await;
    }
    let mut alive = probed("one", "healthy");
    let mut runtime = crate::host_pass::tests::resting(1);
    runtime["terminal_epoch"] = json!("one-terminal");
    alive["agentRuntimeState"] = runtime;
    hosts.answer("one", alive);
    line(&hosts.state, "running", Some("one")).await;
    let record = async |kind, at| {
        let event = PullRequestEventV1::observed(
            kind,
            PullRequestRefV1 {
                repository: "example/app".into(),
                number: 12,
                url: "https://github.com/example/app/pull/12".into(),
                head_branch: "agent/two".into(),
            },
            PullRequestEventSubjectV1 {
                agent_id: AgentIdV1::new("two").unwrap(),
                run: dure_app::OperationIdV1::new("run-two").unwrap(),
            },
            at,
            at,
        );
        if kind == Kind::Merged {
            hosts
                .state
                .pull_requests
                .observations()
                .observe_merge(&event.pull_request.url, &merge);
        }
        hosts
            .state
            .store
            .record_pull_request_events(&[event])
            .await
            .unwrap();
    };
    record(Kind::Opened, 1).await;
    line(&hosts.state, "in_review", Some("two")).await;
    record(Kind::Closed, 2).await;
    line(&hosts.state, "running", Some("one")).await;
    record(Kind::Reopened, 3).await;
    line(&hosts.state, "in_review", Some("two")).await;
    record(Kind::Merged, 4).await;
    let evidence = line(&hosts.state, "merged", None).await;
    for name in ["one", "two"] {
        assert!(
            evidence
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["agentId"] == name && e["kind"] == "run")
        );
    }
    git(&["commit", "--allow-empty", "-m", "next"]);
    git(&["tag", "v1.2.3"]);
    let evidence = line(&hosts.state, "released", None).await;
    assert!(
        evidence
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "release" && e["tag"] == "v1.2.3" && e["mergeCommit"] == merge)
    );
}

#[tokio::test]
async fn progress_requires_a_live_chat_registration_and_a_turn_for_a_parented_lead() {
    use super::child_result_delivery_tests::chat_coordinator;
    use dure_app::AgentTimelineLifecycleStateV1::{TurnCompleted, TurnStarted};
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (mut chat, _) = chat_coordinator(&state).await;
    let lead = "chat-coordinator";
    run_record(&state, lead, Some("another")).await;
    run_record(&state, "child", Some(lead)).await;
    accept(&state, lead, "1", "/repo/.git").await;
    chat.commit(&state, vec![chat.lifecycle("begin", TurnStarted)])
        .await;
    line(&state, "running", Some(lead)).await;
    chat.commit(&state, vec![chat.lifecycle("done", TurnCompleted)])
        .await;
    line(&state, "no_worker", None).await;
}

#[tokio::test]
async fn progress_keeps_the_lead_when_a_worker_receipt_is_unreadable() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    for agent in ["lead", "worker"] {
        accept(&state, agent, "1", "/repo/.git").await;
    }
    run_record(&state, "worker", Some("lead")).await;
    let db = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    sqlx::query(
        "UPDATE agent_spawn_receipts SET receipt_json='broken' WHERE operation_id='run-worker'",
    )
    .execute(&db)
    .await
    .unwrap();
    let evidence = line(&state, "unknown", None).await;
    assert!(
        evidence
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["agentId"] == "worker" && entry["status"] == "unknown")
    );
}

fn repo_git(root: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

async fn claimed_pr(
    repo: &str,
    branches: &[Option<&str>],
    merged_at: Option<i64>,
    commit: Option<&str>,
) -> crate::host_pass::tests::FakeHosts {
    use crate::host_pass::tests::{FakeHosts, OTHER, probed};
    use dure_app::{
        PullRequestEventKindV1 as Kind, PullRequestEventSubjectV1, PullRequestEventV1,
        PullRequestRefV1,
    };
    let mut hosts = FakeHosts::new().await;
    let agent_id = hosts.add("lead", OTHER).await;
    run_record(&hosts.state, "lead", None).await;
    hosts.answer("lead", probed("lead", "exited"));
    for (i, branch) in branches.iter().enumerate() {
        accept_on(&hosts.state, "lead", &(i + 1).to_string(), repo, *branch).await;
    }
    let pr = PullRequestRefV1 {
        repository: "example/app".into(),
        number: 12,
        url: "https://github.com/example/app/pull/12".into(),
        head_branch: "topic".into(),
    };
    let subject = PullRequestEventSubjectV1 {
        agent_id,
        run: dure_app::OperationIdV1::new("run-lead").unwrap(),
    };
    let mut events = vec![PullRequestEventV1::observed(
        Kind::Opened,
        pr.clone(),
        subject.clone(),
        1,
        1,
    )];
    if let Some(sha) = commit {
        hosts
            .state
            .pull_requests
            .observations()
            .observe_merge(&pr.url, sha);
    }
    if let Some(at) = merged_at {
        events.push(PullRequestEventV1::observed(
            Kind::Merged,
            pr,
            subject,
            at,
            200,
        ));
    }
    hosts
        .state
        .store
        .record_pull_request_events(&events)
        .await
        .unwrap();
    hosts
}

#[tokio::test]
async fn a_pull_request_belongs_only_to_the_claim_that_names_its_head() {
    for other in [Some("unrelated"), None] {
        let hosts = claimed_pr("/repo/.git", &[Some("topic"), other], Some(124), None).await;
        let result = read_progress(&hosts.state).await;
        assert_eq!(result["complete"], true);
        let items = result["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["state"], "merged");
        assert_eq!(items[1]["state"], "no_worker", "{result}");
        assert!(items.iter().all(|i| i["owner"].is_null()));
        assert!(
            items[1]["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["kind"] != "pull_request")
        );
    }
}

#[tokio::test]
async fn ambiguous_pull_requests_are_unknown_even_when_all_records_were_read() {
    for merged in [None, Some(124)] {
        let hosts = claimed_pr("/repo/.git", &[None, None], merged, None).await;
        let result = read_progress(&hosts.state).await;
        assert_eq!(result["complete"], true);
        assert_eq!(result["items"].as_array().unwrap().len(), 2);
        for item in result["items"].as_array().unwrap() {
            assert_eq!(item["state"], "unknown", "{item}");
            assert!(item["owner"].is_null());
            assert!(
                item["evidence"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|e| e["kind"] != "pull_request")
            );
        }
    }
}

#[tokio::test]
async fn a_merge_before_several_unbranched_claims_leaves_none_of_them_unknown() {
    let hosts = claimed_pr("/repo/.git", &[None, None], Some(122), None).await;
    let result = read_progress(&hosts.state).await;
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|i| i["state"] == "no_worker"), "{result}");
}

#[tokio::test]
async fn a_single_unbranched_claim_ignores_a_merge_before_its_claim_time() {
    for (at, expected) in [(122, "no_worker"), (123, "merged")] {
        let hosts = claimed_pr("/repo/.git", &[None], Some(at), None).await;
        accept_on(&hosts.state, "lead", "2", "/other/.git", None).await;
        let result = read_progress(&hosts.state).await;
        let item = result["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["issue"] == "1")
            .unwrap();
        assert_eq!(item["state"], expected, "{result}");
        assert!(item["owner"].is_null());
        assert_eq!(result["complete"], true);
    }
}

async fn check_rest(state: &ServiceState, agent: &str) {
    let evidence = line(state, "no_worker", None).await;
    assert!(
        evidence
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "run" && e["agentId"] == agent && e["status"] == "resting"),
        "{evidence}"
    );
}

#[tokio::test]
async fn a_hibernated_chat_lead_is_resting() {
    use super::agent_conversation_recovery_tests::{
        headless_chat_fixture, hibernate_and_stay_asleep,
    };
    let (_root, state, binding, runtime, loops) = headless_chat_fixture(false).await;
    hibernate_and_stay_asleep(&state, &binding, &runtime).await;
    for task in loops {
        task.abort();
    }
    let agent = binding.agent_id.as_str();
    run_record(&state, agent, None).await;
    accept(&state, agent, "1", "/repo/.git").await;
    check_rest(&state, agent).await;
}

#[tokio::test]
async fn a_hibernated_terminal_lead_is_resting() {
    let (_root, state, _, _, _) =
        super::runtime_transition_deferred_tests::hibernated_native("lead", "codex").await;
    run_record(&state, "lead", None).await;
    accept(&state, "lead", "1", "/repo/.git").await;
    check_rest(&state, "lead").await;
}

#[tokio::test]
async fn a_resting_worker_without_a_pull_request_proves_no_running_work() {
    let (_root, state, _, _, _) =
        super::runtime_transition_deferred_tests::hibernated_native("worker", "codex").await;
    run_record(&state, "worker", Some("lead")).await;
    for name in ["worker", "lead"] {
        accept(&state, name, "1", "/repo/.git").await;
    }
    check_rest(&state, "worker").await;
}

#[tokio::test]
async fn an_idle_chat_lead_does_not_require_a_registered_program() {
    use dure_app::AgentTimelineLifecycleStateV1::TurnStarted;
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let (mut chat, _) = super::child_result_delivery_tests::chat_coordinator(&state).await;
    let binding = &chat.binding;
    run_record(&state, binding.agent_id.as_str(), None).await;
    accept(&state, binding.agent_id.as_str(), "1", "/repo/.git").await;
    state
        .agent_conversation_runtimes
        .retire(&binding.interaction_session_id, &binding.runtime)
        .unwrap();
    let evidence = line(&state, "no_worker", None).await;
    assert_eq!(evidence[1]["status"], "idle");
    chat.commit(&state, vec![chat.lifecycle("begin", TurnStarted)])
        .await;
    line(&state, "unknown", None).await;
}

async fn unreleased() -> (tempfile::TempDir, crate::host_pass::tests::FakeHosts) {
    let root = crate::workspace_git::tests::repository().await;
    let repo = dure_git_checkout::locate_checkout(root.path())
        .unwrap()
        .git_common_dir;
    repo_git(root.path(), &["tag", "v0.3.97"]);
    repo_git(root.path(), &["commit", "--allow-empty", "-m", "merged"]);
    let merge = repo_git(root.path(), &["rev-parse", "HEAD"]);
    let hosts = claimed_pr(&repo, &[None], Some(124), Some(&merge)).await;
    (root, hosts)
}

fn release_tag(evidence: &Value) -> &str {
    evidence
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "release")
        .unwrap()["tag"]
        .as_str()
        .unwrap()
}

#[tokio::test]
async fn unchanged_release_tags_reuse_the_containment_check() {
    use crate::pull_requests::releases::CONTAINS_CALLS;
    let (root, hosts) = unreleased().await;
    CONTAINS_CALLS
        .scope(std::cell::Cell::new(0), async {
            line(&hosts.state, "merged", None).await;
            line(&hosts.state, "merged", None).await;
            assert_eq!(CONTAINS_CALLS.with(std::cell::Cell::get), 1);
            repo_git(root.path(), &["tag", "v0.3.98"]);
            let evidence = line(&hosts.state, "released", None).await;
            assert_eq!(release_tag(&evidence), "v0.3.98");
            repo_git(root.path(), &["tag", "v0.3.100"]);
            let evidence = line(&hosts.state, "released", None).await;
            assert_eq!(release_tag(&evidence), "v0.3.98");
            assert_eq!(CONTAINS_CALLS.with(std::cell::Cell::get), 2);
        })
        .await;
}

#[tokio::test]
async fn the_first_release_is_ordered_by_version() {
    let (root, hosts) = unreleased().await;
    repo_git(root.path(), &["tag", "v0.3.100"]);
    repo_git(root.path(), &["tag", "-a", "v0.3.98", "-m", "release"]);
    let evidence = line(&hosts.state, "released", None).await;
    assert_eq!(release_tag(&evidence), "v0.3.98");
}
