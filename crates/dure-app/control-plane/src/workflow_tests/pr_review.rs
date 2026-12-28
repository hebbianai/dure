use super::terminal_inbox_tests::{failed_checks, terminal};
use super::*;
use crate::agent_process::{Peer, of_the_agent};
use crate::pull_requests::review::*;
use dure_source_control::forge::{HeadPullRequest, HeadRevision};
use hmux_client::ProcessDescriptor;

fn live(c: char) -> HeadRevision {
    HeadRevision {
        head_ref_oid: c.to_string().repeat(40),
        base_ref_name: "main".into(),
        base_ref_oid: "d".repeat(40),
        is_draft: false,
    }
}

#[test]
fn pr_review_needs_an_open_non_draft_with_a_fresh_full_head() {
    let mut pull: HeadPullRequest =
        serde_json::from_value(json!({"number":12,"url":"link","createdAt":"date","state":"OPEN"}))
            .unwrap();
    assert!(readable(None).is_err());
    assert!(readable(Some(&pull)).is_err());
    pull.revision = Some(live('a'));
    assert!(readable(Some(&pull)).is_ok());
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
    let requests = prompts.requests();
    assert_eq!(requests.len(), 1);
    let text = &requests[0].handoff;
    let id = first["id"].as_str().unwrap();
    for part in [
        "orbit",
        "#12",
        &opened.pull_request.url,
        &"a".repeat(40),
        &format!("dure runs answer {id} yes"),
        &format!("dure runs answer {id} not-yet"),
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
    let both = prompts.requests();
    assert_eq!(both.len(), 2);
    assert!(both[1].handoff.contains(&"b".repeat(40)));
    assert_ne!(
        both[0].delivery_idempotency_key,
        both[1].delivery_idempotency_key
    );
}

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

#[tokio::test]
async fn pr_review_wakes_a_sleeping_reader_once() {
    let (_root, mut state, launcher, asleep, _worktree) =
        super::runtime_transition_deferred_tests::hibernated_native("review-asleep", "codex").await;
    make_fixture_mutation_authority(&mut state);
    let reader = &asleep.intent.source.agent_id;
    let author = known_agent(&state, "orbit", "example").await;
    let [opened, _] = failed_checks(&state, &author, "run-orbit").await;
    for _ in 0..2 {
        decide(&state, &opened, reader, &live('a'), None, None)
            .await
            .unwrap();
    }
    assert_eq!(launcher.requests().len(), 1);
}

#[tokio::test]
async fn pr_review_excludes_self_and_both_directions_of_the_recorded_line_but_allows_siblings() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let lead = known_agent(&state, "lead", "example").await;
    let repo = crate::workspace_git::tests::repository().await;
    register_project(
        &state.projects_catalog_path,
        "review-project".into(),
        "Example".into(),
        repo.path().canonicalize().unwrap().to_str().unwrap().into(),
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
    for (author, reader) in [(&a, &a), (&lead, &a), (&lead, &c), (&a, &lead), (&c, &lead)] {
        assert!(independent(&state, author, reader, 12).await.is_err());
    }
    assert!(independent(&state, &a, &b, 12).await.is_ok());
}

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
        assert!(state.store.pending_reviews().await.unwrap().is_empty());
    }
    show("OPEN", live('a'));
    let first = review().await;
    assert_eq!(first["state"], "waiting", "{first}");
    assert_eq!(review().await, first);
    let mut wire = ask.clone();
    wire.operation = ANSWER.into();
    wire.body = json!({"schemaVersion":1,"id":first["id"],"answer":"yes"});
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
    assert_eq!(answer(Some(peer(12))).await["state"], "yes");
    assert_eq!(review().await["state"], "yes");
    state.store.close().await;
    let (mut reopened, _) = reopen_fixture_service_state(&state, state.store.database_path()).await;
    make_fixture_mutation_authority(&mut reopened);
    review_forge(&mut reopened)("OPEN", live('a'));
    let after = review::dispatch(&reopened, &ask, None).await.unwrap();
    assert_eq!(after["id"], first["id"]);
    assert_eq!(after["state"], "yes");
}
