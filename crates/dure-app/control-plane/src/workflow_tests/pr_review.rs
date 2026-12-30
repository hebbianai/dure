use super::terminal_inbox_tests::{failed_checks, terminal};
use super::*;
use crate::agent_process::{Peer, of_the_agent};
use crate::pull_requests::review::*;
use dure_source_control::forge::{HeadPullRequest, HeadRevision};
use hmux_client::ProcessDescriptor;

async fn decide(
    state: &ServiceState,
    event: &dure_app::PullRequestEventV1,
    reader: &AgentIdV1,
    rev: &HeadRevision,
    checkout: Option<String>,
    answer: Option<(&dure_app_sqlite::pr_review::Review, &str, Option<String>)>,
) -> Result<Value, String> {
    let version = state.store.review_version(&event.event_id).await.unwrap();
    crate::pull_requests::review::decide(
        state,
        event,
        reader,
        rev,
        Observation {
            files: None,
            current: state
                .store
                .review_at(&event.event_id, &rev.head_ref_oid)
                .await
                .unwrap(),
            checkout,
            version,
            backend: Some("work".into()),
            project: None,
        },
        answer.map(|(old, choice, reason)| Reply {
            old,
            choice,
            reason,
            person_head: None,
        }),
    )
    .await
}

fn live(c: char) -> HeadRevision {
    HeadRevision {
        head_ref_oid: c.to_string().repeat(40),
        base_ref_name: "main".into(),
        base_ref_oid: "d".repeat(40),
        is_draft: false,
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[test]
fn pr_review_needs_an_open_non_draft_with_a_fresh_full_head() {
    let mut pull: HeadPullRequest =
        serde_json::from_value(json!({"number":12,"url":"link","createdAt":"date","state":"OPEN"}))
            .unwrap();
    assert!(readable(None).is_err());
    assert!(readable(Some(&pull)).is_err());
    pull.revision = Some(live('a'));
    assert!(readable(Some(&pull)).is_ok());
    pull.is_cross_repository = true;
    assert_eq!(
        readable(Some(&pull)).unwrap_err(),
        "Pull requests from forks aren't supported yet."
    );
    pull.is_cross_repository = false;
    for state in ["CLOSED", "MERGED"] {
        pull.state = state.into();
        assert!(readable(Some(&pull)).is_err());
    }
    pull.state = "OPEN".into();
    pull.revision.as_mut().unwrap().is_draft = true;
    assert!(readable(Some(&pull)).is_err());
    pull.revision = Some(live('a'));
    pull.revision.as_mut().unwrap().head_ref_oid.truncate(7);
    assert!(readable(Some(&pull)).is_err());
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn pr_review_asks_a_terminal_once_then_checks_the_process_and_the_new_head() {
    let (_root, _repo, state, reader, prompts, _) =
        terminal(vec![DeliveryOutcome::Succeed, DeliveryOutcome::Succeed], 0).await;
    let author = known_agent(&state, "orbit", "example").await;
    let [opened, _] = failed_checks(&state, &author, "run-orbit").await;
    let ask = async || {
        decide(&state, &opened, &reader, &live('a'), None, None)
            .await
            .unwrap()
    };
    let first = ask().await;
    assert_eq!(first["state"], "waiting");
    assert_eq!(ask().await, first);
    assert!(prompts.requests().is_empty());
    resume(&state).await.unwrap();
    let requests = prompts.requests();
    assert_eq!(requests.len(), 1);
    let text = &requests[0].handoff;
    let id = first["id"].as_str().unwrap();
    for part in [
        "orbit",
        "#12",
        &opened.pull_request.url,
        &"a".repeat(40),
        &format!("dure runs answer {id} yes --backend work"),
        &format!("dure runs answer {id} not-yet \"REASON\" --backend work"),
    ] {
        assert!(text.contains(part), "{part} absent from {text}");
    }
    assert!(!text.contains("untrusted"));
    let process = |pid| ProcessDescriptor {
        process_id: pid,
        start_marker: "start".into(),
    };
    {
        let mut pc = state.phone_hub.secrets.test();
        pc.roots.insert(reader.as_str().into(), process(10));
        pc.roots.insert(author.as_str().into(), process(20));
        pc.parents = Some([(11, 10), (12, 11), (21, 20)].into());
    }
    assert!(of_the_agent(&state, &reader, None).await.is_err());
    assert!(
        of_the_agent(&state, &reader, Some(&Peer(process(21))))
            .await
            .is_err()
    );
    assert!(
        of_the_agent(&state, &reader, Some(&Peer(process(12))))
            .await
            .is_ok()
    );
    let q = state
        .store
        .review(id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    let answer = Some((&q, "yes", None));
    assert!(
        decide(&state, &opened, &reader, &live('b'), None, answer.clone())
            .await
            .unwrap_err()
            .contains("bbbbbbb")
    );
    assert_eq!(ask().await["state"], "waiting");
    crate::agent_name::set(
        &state,
        &json!({"schemaVersion":1,"agentId":reader,"name":"Finch"}),
    )
    .await
    .unwrap();
    let yes = decide(&state, &opened, &reader, &live('a'), None, answer)
        .await
        .unwrap();
    assert_eq!(yes["state"], "yes");
    assert_eq!(yes["reader"], "Finch");
    assert_eq!(ask().await, yes);
    let pushed = decide(&state, &opened, &reader, &live('b'), None, None)
        .await
        .unwrap();
    assert_eq!(pushed["previous"], "a".repeat(40));
    assert_eq!(pushed["state"], "waiting");
    let again = decide(&state, &opened, &reader, &live('b'), None, None)
        .await
        .unwrap();
    assert_eq!(again, pushed);
    resume(&state).await.unwrap();
    let both = prompts.requests();
    assert_eq!(both.len(), 2);
    assert!(both[1].handoff.contains(&"b".repeat(40)));
    assert_ne!(
        both[0].delivery_idempotency_key,
        both[1].delivery_idempotency_key
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn pr_review_answers_are_delivered_once_with_the_original_reason() {
    for reason in [None, Some("결제 내역"), Some("  \"quoted\"\nnext line  ")] {
        let (_root, _repo, state, author, prompts, _) =
            terminal(vec![DeliveryOutcome::Succeed], 0).await;
        let reader = known_agent(&state, "finch", "example").await;
        let [opened, _] = failed_checks(&state, &author, "run-finch").await;
        let first = decide(&state, &opened, &reader, &live('a'), None, None)
            .await
            .unwrap();
        let q = state
            .store
            .review(first["id"].as_str().unwrap().parse().unwrap())
            .await
            .unwrap()
            .unwrap();
        let vote = if reason.is_some() { "not-yet" } else { "yes" };
        for _ in 0..2 {
            let answer = Some((&q, vote, reason.map(String::from)));
            let reply = decide(&state, &opened, &reader, &live('a'), None, answer)
                .await
                .unwrap();
            assert_eq!(reply["state"], vote);
        }
        resume(&state).await.unwrap();
        assert_eq!(prompts.requests().len(), 1);
        if let Some(reason) = reason {
            assert!(
                prompts.requests()[0]
                    .handoff
                    .contains(&format!("\"{reason}\""))
            );
        }
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn pr_review_wakes_a_sleeping_reader_once() {
    let (_root, mut state, launcher, asleep, _worktree) =
        super::runtime_transition_deferred_tests::hibernated_native("review-asleep", "codex").await;
    make_fixture_mutation_authority(&mut state);
    // A launch receipt is not yet a running terminal. Report the exact
    // successor and conversation that the transition will inspect.
    struct Woken(FakeLauncher, PathBuf);
    impl workflow_launch::CredentialAwareWorkflowSessionLauncher for Woken {
        fn launch_with_provider_state(
            &self,
            request: WorkflowSessionLaunchRequestV1,
            environment: hmux_client::ProviderStateEnvironment,
            predecessor: Option<hmux_client::PresentationCheckpointPredecessor>,
        ) -> WorkflowSessionLaunchFutureV1 {
            let launch = self
                .0
                .launch_with_provider_state(request, environment, predecessor);
            let root = self.1.clone();
            Box::pin(async move {
                let receipt = launch.await?;
                let session = &receipt.session;
                let ready = crate::service_fixture::rehost::ready_hmux_session_json(
                    session,
                    "conversation-asleep",
                    None,
                    Some(3),
                );
                fs::write(
                    root.join(format!("session-{}.json", session.session_id)),
                    ready.to_string(),
                )
                .unwrap();
                Ok(receipt)
            })
        }
    }
    state.credential_aware_workflow_launcher = Arc::new(Woken(
        launcher.clone(),
        state.hmux_identity.discovery_root.clone(),
    ));
    let prompts = FakePromptDeliverer::new([DeliveryOutcome::Succeed]);
    state.workflow_prompt_deliverer = Arc::new(prompts.clone());
    let reader = &asleep.intent.source.agent_id;
    let author = known_agent(&state, "orbit", "example").await;
    let [opened, _] = failed_checks(&state, &author, "run-orbit").await;
    for _ in 0..2 {
        decide(&state, &opened, reader, &live('a'), None, None)
            .await
            .unwrap();
    }
    resume(&state).await.unwrap();
    resume(&state).await.unwrap();
    assert_eq!(launcher.requests().len(), 1);
    assert_eq!(prompts.requests().len(), 1);
    assert!(prompts.requests()[0].handoff.contains(&"a".repeat(40)));
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn pr_review_excludes_self_and_both_directions_of_the_recorded_line_but_allows_siblings() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let lead = known_agent(&state, "lead", "example").await;
    let repo = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        "review-project".into(),
        "Example".into(),
        dunce::canonicalize(repo.path())
            .unwrap()
            .to_str()
            .unwrap()
            .into(),
    )
    .unwrap();
    let authority = BackendRequestAuthority {
        backend_id: state.descriptor.backend_id.clone(),
        generation: state.descriptor.generation.clone(),
    };
    let child = async |name: &str, parent: &AgentIdV1| {
        let result=preview_agent_spawn(&state,&authority,&json!({
            "schemaVersion":1,"idempotencyKey":name,"projectId":"review-project","providerId":"codex","agentName":name,
            "interactionPreference":"native_cli","worktree":{"kind":"project_root"},"promptDigest":null,"parentAgent":{"agentId":parent}
        })).await.unwrap();
        known_agent(
            &state,
            result["receipt"]["plan"]["agentId"].as_str().unwrap(),
            "example",
        )
        .await
    };
    let a = child("orbit", &lead).await;
    let b = child("finch", &lead).await;
    let c = child("wren", &a).await;
    for (author, reader, expected) in [
        (&a, &a, "The author can't answer for PR #12."),
        (
            &lead,
            &a,
            "lead started orbit, so orbit can't answer for PR #12.",
        ),
        (
            &lead,
            &c,
            "lead started wren, so wren can't answer for PR #12.",
        ),
        (
            &a,
            &lead,
            "lead started orbit, so lead can't answer for PR #12.",
        ),
        (
            &c,
            &lead,
            "lead started wren, so lead can't answer for PR #12.",
        ),
    ] {
        assert_eq!(
            independent(&state, author, reader, 12).await.unwrap_err(),
            expected
        );
    }
    assert!(independent(&state, &a, &b, 12).await.is_ok());

    // An agent placed this start, but Dure couldn't tell which one.
    let placed = preview_agent_spawn(&state, &authority, &json!({
        "schemaVersion":1,"idempotencyKey":"heron","projectId":"review-project","providerId":"codex","agentName":"heron",
        "interactionPreference":"native_cli","worktree":{"kind":"project_root"},"promptDigest":null
    }))
    .await
    .unwrap();
    let heron = known_agent(
        &state,
        placed["receipt"]["plan"]["agentId"].as_str().unwrap(),
        "example",
    )
    .await;
    assert!(independent(&state, &a, &heron, 12).await.is_ok());
    let pool = review_db(&state).await;
    sqlx::query("UPDATE agent_spawn_events SET started_by_agent=1 WHERE agent_id=? AND sequence=1")
        .bind(heron.as_str())
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let below = child("dove", &heron).await;
    for (author, reader) in [(&a, &heron), (&heron, &a), (&a, &below), (&below, &a)] {
        assert_eq!(
            independent(&state, author, reader, 12).await.unwrap_err(),
            "Dure can't tell who started these agents."
        );
    }
}

// A reader answers only on Linux and macOS.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test]
async fn pr_review_dispatch_requires_the_reader_process_and_the_opening_agents_live_head() {
    use super::child_result_delivery_tests::{register_child_project, spawn_registered_child};
    use crate::pull_requests::{review, tests::review_forge};
    let (_root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let _repo = register_child_project(&state).await;
    let run = spawn_registered_child(
        &state,
        json!({"worktree":{"kind":"dedicated","branch":"agent/untrusted"}}),
    )
    .await;
    make_fixture_mutation_authority(&mut state);
    let author = &run.plan.agent_id;
    let reader = known_agent(&state, "reader", "example").await;
    failed_checks(&state, author, run.operation_id.as_str()).await;
    let show = review_forge(&mut state);
    let mut ask = orchestration_backend_request(&state, "review", "", Value::Null);
    ask.operation = REVIEW.into();
    ask.expected.required_capabilities = vec!["agent_runtime.pr_review.v1".into()];
    ask.body = json!({"schemaVersion":1,"agentId":author,"readerId":reader,"number":12});
    let review = async || review::dispatch(&state, &ask, None).await.unwrap();
    for (status, draft) in [("CLOSED", false), ("MERGED", false), ("OPEN", true)] {
        let mut rev = live('a');
        rev.is_draft = draft;
        show(status, rev);
        assert_eq!(review().await["state"], "refused");
        assert!(
            state
                .store
                .pending_reviews(i64::MAX)
                .await
                .unwrap()
                .is_empty()
        );
    }
    show("OPEN", live('a'));
    assert_eq!(
        review().await["message"],
        "reader can't answer until it is restarted. Restart it or choose another reader."
    );
    assert!(
        state
            .store
            .pending_reviews(i64::MAX)
            .await
            .unwrap()
            .is_empty()
    );
    let peer = |id| {
        Peer(ProcessDescriptor {
            process_id: id,
            start_marker: format!("p-{id}"),
        })
    };
    {
        let mut computer = state.phone_hub.secrets.test();
        computer.roots.insert(reader.as_str().into(), peer(10).0);
        computer.roots.insert(author.as_str().into(), peer(30).0);
        computer.parents = Some([(12, 11), (11, 10), (31, 30), (21, 20)].into());
    }
    show("OFFLINE", live('a'));
    assert_eq!(
        review().await["message"],
        "Dure can't read the current pull request head from GitHub."
    );
    assert!(
        state
            .store
            .pending_reviews(i64::MAX)
            .await
            .unwrap()
            .is_empty()
    );
    show("OPEN", live('a'));
    let previous = known_agent(&state, "earlier-reader", "example").await;
    state
        .phone_hub
        .secrets
        .test()
        .roots
        .insert(previous.as_str().into(), peer(20).0);
    let mut other = ask.clone();
    other.body["readerId"] = json!(previous);
    let before = review::dispatch(&state, &other, None).await.unwrap();
    assert_eq!(before["state"], "waiting", "{before}");
    let first = review().await;
    assert_eq!(first["state"], "waiting", "{first}");
    assert_ne!(first["id"], before["id"]);
    other.operation = ANSWER.into();
    other.body = json!({"schemaVersion":1,"id":before["id"],"answer":"yes"});
    let stale = review::dispatch(&state, &other, Some(&peer(21)))
        .await
        .unwrap();
    assert_eq!(
        stale["message"],
        "This question is no longer open. It may have gone to another reader."
    );
    state.phone_hub.secrets.test().roots.remove(reader.as_str());
    assert_eq!(review().await, first, "the reader is still starting");
    state
        .phone_hub
        .secrets
        .test()
        .roots
        .insert(reader.as_str().into(), peer(10).0);
    assert_eq!(review().await, first);
    let mut wire = ask.clone();
    wire.operation = ANSWER.into();
    wire.body = json!({"schemaVersion":1,"id":first["id"],"answer":"yes"});
    let answer = async |caller: Option<Peer>| {
        review::dispatch(&state, &wire, caller.as_ref())
            .await
            .unwrap()
    };
    for caller in [None, Some(peer(31)), Some(peer(21))] {
        assert_eq!(answer(caller).await["state"], "refused");
    }
    show("OPEN", live('b'));
    assert!(
        answer(Some(peer(12))).await["message"]
            .as_str()
            .unwrap()
            .contains("bbbbbbb")
    );
    show("OPEN", live('a'));
    let mut alternative = ask.clone();
    alternative.body["readerId"] = json!(previous);
    let mut no = wire.clone();
    no.body = json!({"schemaVersion":1,"id":first["id"],"answer":"not-yet","reason":"결제 내역"});
    assert_eq!(
        review::dispatch(&state, &no, Some(&peer(12)))
            .await
            .unwrap()["state"],
        "not-yet"
    );
    assert_eq!(
        review::dispatch(&state, &alternative, None).await.unwrap()["message"],
        "Not yet from reader: 결제 내역"
    );
    assert_eq!(answer(Some(peer(12))).await["state"], "yes");
    assert_eq!(review().await["state"], "yes");
    state.store.close().await;
    let (mut reopened, _) = reopen_fixture_service_state(&state, state.store.database_path()).await;
    make_fixture_mutation_authority(&mut reopened);
    review_forge(&mut reopened)("OPEN", live('a'));
    removed(&reopened, &reader).await;
    let after = review::dispatch(&reopened, &ask, None).await.unwrap();
    assert_eq!(after["id"], first["id"]);
    assert_eq!(after["state"], "yes");
    assert_eq!(
        review::dispatch(&reopened, &alternative, None)
            .await
            .unwrap()["message"],
        "reader already said yes to this commit."
    );
}

async fn removed(state: &ServiceState, reader: &AgentIdV1) {
    let pool = review_db(state).await;
    sqlx::query("INSERT INTO agent_runtime_closes (operation_id,idempotency_key,agent_id,state,journal_revision,record_json,removal_json,created_at_ms,updated_at_ms) VALUES ('remove-reader','remove-reader',?,'stopped',2,'{}','{}',1,1)")
        .bind(reader.as_str()).execute(&pool).await.unwrap();
    state
        .store
        .finish_agent_runtime_removal(&OperationIdV1::new("remove-reader").unwrap(), 30)
        .await
        .unwrap();
    pool.close().await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn pr_review_busy_reader_waits_one_tick_without_asking_github_and_recovers_after_restart() {
    let (_root, _repo, state, reader, prompts, _) =
        terminal(vec![DeliveryOutcome::Succeed], 0).await;
    let author = known_agent(&state, "orbit", "example").await;
    let [event, _] = failed_checks(&state, &author, "run-busy").await;
    let binding = state
        .store
        .agent_checkpoint_binding_authority(&reader)
        .await
        .unwrap()
        .unwrap();
    super::terminal_inbox_tests::report(&state, &binding, "working", ("none", None));
    let first = decide(&state, &event, &reader, &live('a'), None, None)
        .await
        .unwrap();
    assert!(prompts.requests().is_empty());
    resume(&state).await.unwrap();
    assert!(prompts.requests().is_empty());
    let id = first["id"].as_str().unwrap().parse().unwrap();
    let question = state.store.review(id).await.unwrap().unwrap();
    assert_eq!(question.delivery, "waiting");
    make_due(&state).await;
    resume(&state).await.unwrap();
    assert_eq!(
        state.store.review(id).await.unwrap().unwrap().delivery,
        "waiting"
    );
    assert!(
        state
            .store
            .pending_reviews(crate::now_ms().unwrap() + 15000)
            .await
            .unwrap()
            .iter()
            .any(|m| m.id == question.revision)
    );
    super::terminal_inbox_tests::report(&state, &binding, "waiting", ("none", None));
    resume(&state).await.unwrap();
    assert!(prompts.requests().is_empty(), "the pause still holds");
    state.store.close().await;
    let (mut next, _) = reopen_fixture_service_state(&state, state.store.database_path()).await;
    make_fixture_mutation_authority(&mut next);
    next.workflow_prompt_deliverer = Arc::new(prompts.clone());
    super::terminal_inbox_tests::report(&next, &binding, "waiting", ("none", None));
    resume(&next).await.unwrap();
    assert!(prompts.requests().is_empty(), "the pause survives restart");
    make_due(&next).await;
    resume(&next).await.unwrap();
    resume(&next).await.unwrap();
    assert_eq!(prompts.requests().len(), 1);
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn pr_review_changed_answers_survive_a_crash_before_the_inbox_and_reader_removal() {
    let (_root, _repo, state, author, prompts, _) =
        terminal(vec![DeliveryOutcome::Succeed; 3], 0).await;
    let reader = known_agent(&state, "finch", "example").await;
    let [event, _] = failed_checks(&state, &author, "run-change").await;
    let first = decide(&state, &event, &reader, &live('a'), None, None)
        .await
        .unwrap();
    let id = first["id"].as_str().unwrap().parse().unwrap();
    for (vote, reason) in [
        ("not-yet", Some("first")),
        ("yes", None),
        ("yes", None),
        ("not-yet", Some("last")),
    ] {
        let q = state.store.review(id).await.unwrap().unwrap();
        decide(
            &state,
            &event,
            &reader,
            &live('a'),
            None,
            Some((&q, vote, reason.map(str::to_string))),
        )
        .await
        .unwrap();
    }
    assert!(prompts.requests().is_empty(), "commands do not deliver");
    removed(&state, &reader).await;
    let binding = state
        .store
        .agent_checkpoint_binding_authority(&author)
        .await
        .unwrap()
        .unwrap();
    state.store.close().await;
    let (mut next, _) = reopen_fixture_service_state(&state, state.store.database_path()).await;
    make_fixture_mutation_authority(&mut next);
    next.workflow_prompt_deliverer = Arc::new(prompts.clone());
    super::terminal_inbox_tests::report(&next, &binding, "waiting", ("none", None));
    for _ in 0..4 {
        resume(&next).await.unwrap();
    }
    let messages = prompts.requests();
    assert_eq!(messages.len(), 3);
    for (m, part) in messages.iter().zip(["first", "said yes", "last"]) {
        assert!(m.handoff.contains(part));
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn pr_review_replacement_retarget_and_uncertain_terminal_require_an_explicit_request() {
    let (_root, _repo, state, reader, prompts, _) = terminal(
        vec![
            DeliveryOutcome::Fail("hmux_timeout", true),
            DeliveryOutcome::Succeed,
        ],
        0,
    )
    .await;
    let author = known_agent(&state, "orbit", "example").await;
    let other = known_agent(&state, "wren", "example").await;
    let [event, _] = failed_checks(&state, &author, "run-retry").await;
    let ask = async || {
        decide(&state, &event, &reader, &live('a'), None, None)
            .await
            .unwrap()
    };
    let first = ask().await;
    resume(&state).await.unwrap();
    resume(&state).await.unwrap();
    assert_eq!(prompts.requests().len(), 1);
    assert_eq!(ask().await["retried"], true);
    resume(&state).await.unwrap();
    assert_eq!(prompts.requests().len(), 2);
    let next = decide(&state, &event, &other, &live('a'), None, None)
        .await
        .unwrap();
    assert_ne!(first["id"], next["id"]);
    let q = state
        .store
        .review(next["id"].as_str().unwrap().parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    decide(
        &state,
        &event,
        &other,
        &live('a'),
        None,
        Some((&q, "yes", None)),
    )
    .await
    .unwrap();
    let stale = decide(
        &state,
        &event,
        &other,
        &live('a'),
        None,
        Some((&q, "not-yet", Some("too late".into()))),
    )
    .await;
    assert_eq!(
        stale.unwrap_err(),
        "The review changed while Dure checked GitHub. Try again."
    );
    let mut rev = live('a');
    rev.base_ref_name = "release".into();
    let moved = decide(&state, &event, &other, &rev, None, None)
        .await
        .unwrap();
    assert_eq!(moved["state"], "waiting");
    assert_ne!(next["id"], moved["id"]);
    assert!(
        decide(&state, &event, &other, &rev, None, Some((&q, "yes", None)))
            .await
            .is_err()
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn pr_review_decide_carries_the_last_yes_through_a_real_merge_but_never_a_resolved_conflict()
{
    for conflict in [false, true] {
        let (_root, mut state, _, _) = fixture(vec![]).await;
        make_fixture_mutation_authority(&mut state);
        let reader = known_agent(&state, "finch", "example").await;
        let author = known_agent(&state, "orbit", "example").await;
        let [event, _] = failed_checks(&state, &author, "run-merge").await;
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(dir.path())
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=test@example.com",
                ])
                .args(args)
                .output()
                .unwrap();
            assert_eq!(
                out.status.success(),
                !(conflict && args[0] == "merge"),
                "{args:?}: {:?}",
                out.stderr
            );
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        let commit = |file: &str, value: &str| {
            std::fs::write(dir.path().join(file), value).unwrap();
            git(&["add", file]);
            git(&["commit", "-qm", value]);
            git(&["rev-parse", "HEAD"])
        };
        git(&["init", "-q", "-b", "main"]);
        commit("a", "start");
        git(&["checkout", "-qb", "topic"]);
        let mut rev = live('a');
        rev.head_ref_oid = commit("a", "approved");
        let first = decide(&state, &event, &reader, &rev, None, None)
            .await
            .unwrap();
        let q = state
            .store
            .review(first["id"].as_str().unwrap().parse().unwrap())
            .await
            .unwrap()
            .unwrap();
        decide(&state, &event, &reader, &rev, None, Some((&q, "yes", None)))
            .await
            .unwrap();
        decide(&state, &event, &reader, &live('e'), None, None)
            .await
            .unwrap();
        git(&["checkout", "-q", "main"]);
        rev.base_ref_oid = commit(if conflict { "a" } else { "b" }, "upstream");
        git(&["checkout", "-q", "topic"]);
        git(&["merge", "--no-edit", "main"]);
        if conflict {
            commit("a", "resolved");
        }
        rev.head_ref_oid = git(&["rev-parse", "HEAD"]);
        let answer = decide(
            &state,
            &event,
            &reader,
            &rev,
            Some(dir.path().display().to_string()),
            None,
        )
        .await
        .unwrap();
        assert_eq!(answer["previous"], q.head);
        assert_eq!(answer["state"], if conflict { "waiting" } else { "yes" });
        assert_eq!(answer["proof"].is_object(), !conflict);
        if !conflict {
            let stale = decide(
                &state,
                &event,
                &reader,
                &rev,
                None,
                Some((&q, "not-yet", Some("stop".into()))),
            )
            .await
            .unwrap_err();
            let id = answer["id"].as_str().unwrap();
            assert!(stale.contains(&format!("question {id}")), "{stale}");
            let carried = state
                .store
                .review(id.parse().unwrap())
                .await
                .unwrap()
                .unwrap();
            let changed = decide(
                &state,
                &event,
                &reader,
                &rev,
                None,
                Some((&carried, "not-yet", Some("stop".into()))),
            )
            .await
            .unwrap();
            assert_eq!(changed["state"], "not-yet");

            // Back at the approved commit, another clean merge would carry
            // its yes again. The reader's later "not yet" ends it.
            git(&["reset", "-q", "--hard", &q.head]);
            git(&["checkout", "-q", "main"]);
            rev.base_ref_oid = commit("c", "newer upstream");
            git(&["checkout", "-q", "topic"]);
            git(&["merge", "--no-edit", "main"]);
            rev.head_ref_oid = git(&["rev-parse", "HEAD"]);
            let again = decide(
                &state,
                &event,
                &reader,
                &rev,
                Some(dir.path().display().to_string()),
                None,
            )
            .await
            .unwrap();
            assert_eq!(again["state"], "waiting");
            assert!(!again["proof"].is_object());
        }
    }
}

async fn review_db(state: &ServiceState) -> sqlx::SqlitePool {
    sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap()
}

async fn make_due(state: &ServiceState) {
    let pool = review_db(state).await;
    sqlx::query("UPDATE pull_request_review_messages SET due_ms=0")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn pr_review_refuses_a_parent_session_with_several_possible_leads() {
    use super::child_result_delivery_tests::{
        PARENT_SESSION, PARENT_WORKSPACE, spawn_linked_child,
    };
    let (_root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let (child, _repo) = spawn_linked_child(&state).await;
    let candidate = known_agent(&state, "possible-parent", "example").await;
    let other = known_agent(&state, "another-parent", "example").await;
    let pool = review_db(&state).await;
    for owner in [&candidate, &other] {
        sqlx::query("INSERT INTO agent_runtime_session_history(session_id,runtime_workspace_id,agent_id,first_bound_at_ms) VALUES (?,?,?,1)").bind(PARENT_SESSION).bind(PARENT_WORKSPACE).bind(owner.as_str()).execute(&pool).await.unwrap();
    }
    pool.close().await;
    assert_eq!(
        independent(&state, &child.plan.agent_id, &candidate, 12)
            .await
            .unwrap_err(),
        "Dure can't tell who started these agents."
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn pr_review_neither_typing_nor_a_held_first_prompt_repeats_a_question_or_answer() {
    use crate::first_prompt::{FirstPrompt, settle_all};
    for answering in [false, true] {
        let (_root, _repo, state, recipient, prompts, release) = terminal(
            vec![DeliveryOutcome::Fail(
                "workflow_prompt_held_for_start",
                true,
            )],
            1,
        )
        .await;
        super::first_prompt_tests::host_says(&state, &recipient, json!({"state":"held"})).await;
        let other = known_agent(&state, "other", "example").await;
        let (author, reader) = if answering {
            (&recipient, &other)
        } else {
            (&other, &recipient)
        };
        let [event, _] = failed_checks(&state, author, "run-held").await;
        let first = decide(&state, &event, reader, &live('a'), None, None)
            .await
            .unwrap();
        let id = first["id"].as_str().unwrap().parse().unwrap();
        let repeat = async || {
            let q = state.store.review(id).await.unwrap().unwrap();
            let reply = answering.then_some((&q, "yes", None));
            decide(&state, &event, reader, &live('a'), None, reply)
                .await
                .unwrap()
        };
        let original = repeat().await;
        let before = state.store.review(id).await.unwrap().unwrap();
        let sending = resume(&state);
        tokio::pin!(sending);
        tokio::select! {
            _ = &mut sending => panic!("the receipt should be pending"),
            ready = eventually(async || !prompts.requests().is_empty()) => ready.unwrap()
        }
        let check = async || {
            assert_eq!(repeat().await, original);
            let current = state.store.review(id).await.unwrap().unwrap();
            assert_eq!(current.revision, before.revision);
            assert_eq!(current.delivery, "uncertain");
        };
        check().await;
        release.notify_one();
        sending.await.unwrap();
        check().await;
        assert_eq!(settle_all(&state, FirstPrompt::Written).await, 1);
        assert_eq!(repeat().await, original);
        resume(&state).await.unwrap();
        assert_eq!(prompts.requests().len(), 1);
        assert_eq!(
            state.store.review(id).await.unwrap().unwrap().delivery,
            "told"
        );
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn pr_review_a_removed_recipient_is_cancelled() {
    let (_root, mut state, _, _) = fixture(vec![]).await;
    make_fixture_mutation_authority(&mut state);
    let author = known_agent(&state, "orbit", "example").await;
    let reader = known_agent(&state, "finch", "example").await;
    let [event, _] = failed_checks(&state, &author, "run-removed").await;
    let question = decide(&state, &event, &reader, &live('a'), None, None)
        .await
        .unwrap();
    removed(&state, &reader).await;
    resume(&state).await.unwrap();
    let id = question["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        state.store.review(id).await.unwrap().unwrap().delivery,
        "cancelled"
    );
    assert!(
        state
            .store
            .pending_reviews(i64::MAX)
            .await
            .unwrap()
            .is_empty()
    );
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[tokio::test]
async fn pr_review_a_resting_terminal_must_be_wakeable_by_a_message() {
    for (provider, can_wake) in [("cursor", false), ("codex", true)] {
        let (_root, mut state, launcher, asleep, _repo) =
            super::runtime_transition_deferred_tests::hibernated_native("resting-reader", provider)
                .await;
        make_fixture_mutation_authority(&mut state);
        let author = known_agent(&state, "orbit", "example").await;
        let reader = &asleep.intent.source.agent_id;
        let answer = available(&state, &author, reader).await;
        if can_wake {
            answer.unwrap();
        } else {
            assert_eq!(
                answer.unwrap_err(),
                "resting-reader can't be woken by a message. Start it or choose another reader."
            );
        }
        assert!(launcher.requests().is_empty());
    }
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
mod automatic;
