use super::super::child_result_delivery_tests::{register_child_project, spawn_registered_child};
use super::*;
use crate::pull_requests::tests::observe_heads;
use dure_app::AgentSpawnJournalStore;
use dure_source_control::forge::HeadPullRequestChecks;

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?} {:?}", output.stderr);
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn commit(dir: &std::path::Path, file: &str, text: &str) -> String {
    let path = dir.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", file]);
    git(dir, &["rev-parse", "HEAD"])
}

struct Project {
    _root: TempDir,
    repo: TempDir,
    checkout: PathBuf,
    state: ServiceState,
    author: AgentIdV1,
    reader: AgentIdV1,
    prompts: FakePromptDeliverer,
    pull: HeadPullRequest,
}

impl Project {
    async fn new(owners: Option<&str>, relation: &str) -> Self {
        let (root, mut state, _, prompts) = fixture_with_delivery(
            vec![LaunchOutcome::Succeed, LaunchOutcome::Succeed],
            vec![DeliveryOutcome::Succeed; 150],
        )
        .await;
        let repo = register_child_project(&state).await;
        git(repo.path(), &["branch", "-M", "main"]);
        commit(repo.path(), "db/old.sql", "old");
        if let Some(text) = owners {
            commit(repo.path(), ".github/CODEOWNERS", text);
        }
        let mut a =
            json!({"agentName":"orbit","worktree":{"kind":"dedicated","branch":"agent/untrusted"}});
        let mut r = json!({"agentName":"finch","idempotencyKey":"reader"});
        let (run, other) = if relation == "above" {
            let other = spawn_registered_child(&state, r).await;
            a["parentAgent"] = json!({"agentId":other.plan.agent_id});
            (spawn_registered_child(&state, a).await, other)
        } else {
            let run = spawn_registered_child(&state, a).await;
            if relation == "below" {
                r["parentAgent"] = json!({"agentId":run.plan.agent_id});
            }
            (run, spawn_registered_child(&state, r).await)
        };
        let checkout = PathBuf::from(run.checkout_registration.unwrap().instance.canonical_path);
        let author = run.plan.agent_id;
        let reader = if relation == "self" {
            author.clone()
        } else {
            other.plan.agent_id
        };
        make_fixture_mutation_authority(&mut state);
        for id in [&author, &reader] {
            let name = if id == &author { "Orbit" } else { "Finch" };
            crate::agent_name::set(&state, &json!({"schemaVersion":1,"agentId":id,"name":name}))
                .await
                .unwrap();
            let binding = state
                .store
                .agent_checkpoint_binding_authority(id)
                .await
                .unwrap()
                .unwrap();
            super::super::terminal_inbox_tests::report(&state, &binding, "waiting", ("none", None));
            state.phone_hub.secrets.test().roots.insert(
                id.as_str().into(),
                ProcessDescriptor {
                    process_id: if id == &author { 10 } else { 20 },
                    start_marker: "start".into(),
                },
            );
        }
        let mut pull: HeadPullRequest = serde_json::from_value(json!({
            "number":12, "url":"https://github.com/example/app/pull/12","state":"OPEN","createdAt":"2026-12-06T01:00:00Z"
        })).unwrap();
        pull.revision = Some(HeadRevision {
            head_ref_oid: commit(&checkout, "db/new.sql", "new"),
            base_ref_oid: git(repo.path(), &["rev-parse", "HEAD"]),
            ..live('a')
        });
        Self {
            _root: root,
            repo,
            checkout,
            state,
            author,
            reader,
            prompts,
            pull,
        }
    }

    async fn setting(&self, mut body: Value) -> Value {
        body["projectId"] = json!("child-result-project");
        body["schemaVersion"] = json!(1);
        let mut wire = orchestration_backend_request(&self.state, "setting", "", body.clone());
        wire.operation = "projects.reader".into();
        wire.expected.required_capabilities = vec!["projects.reader".into()];
        wire.body = body;
        crate::dispatch(&self.state, &wire).await.unwrap()
    }

    async fn enable(&self) {
        let value = self.setting(json!({"readerId":self.reader})).await;
        assert_eq!(value["readerId"], json!(self.reader), "{value}");
    }

    async fn see(&mut self) {
        observe_heads(&mut self.state, vec![self.pull.clone()]).await;
    }

    async fn question(&self) -> Option<dure_app_sqlite::pr_review::Review> {
        self.state
            .store
            .review_at(
                &format!("pr.opened:{}", self.pull.url),
                &self.pull.revision.as_ref().unwrap().head_ref_oid,
            )
            .await
            .unwrap()
    }

    async fn deliver(&self) {
        resume(&self.state).await.unwrap();
        resume(&self.state).await.unwrap();
    }

    fn push(&mut self, file: &str) {
        self.pull.revision.as_mut().unwrap().head_ref_oid = commit(&self.checkout, file, "pushed");
    }
}

#[tokio::test]
async fn setting_defaults_off_and_keeps_an_ended_readers_name_and_whole_id() {
    let mut p = Project::new(Some("* @all\n/db/ @owners\n*.rs @rust\n"), "").await;
    let off = p.setting(json!({})).await;
    assert_eq!(off["readerId"], Value::Null);
    assert_eq!(off["paths"], json!(["/db/", "*.rs"]));
    assert!(
        p.setting(json!({"readerId":"unknown"})).await["message"]
            .as_str()
            .unwrap()
            .contains("unknown")
    );
    p.enable().await;
    removed(&p.state, &p.reader).await;
    let shown = p.setting(json!({})).await;
    assert_eq!(shown["readerId"], json!(p.reader));
    assert_eq!(shown["reader"], "Finch");
    assert_eq!(shown["ended"], true);
    assert_eq!(
        p.setting(json!({"readerId":p.reader})).await["message"],
        "Finch has ended. Choose another reader."
    );
    p.see().await;
    assert!(p.question().await.is_none());
    assert!(p.setting(json!({"off":true})).await["readerId"].is_null());
}

#[tokio::test]
async fn observes_the_base_owners_both_sides_of_a_rename_and_missing_git_objects() {
    for (change, expected) in [
        ("owned", true),
        ("other", false),
        ("rename", true),
        ("take out", true),
        ("unknown", true),
    ] {
        let mut p = Project::new(Some("* @all\n/db/ @owners\n"), "").await;
        p.enable().await;
        if matches!(change, "other" | "rename") {
            git(
                &p.checkout,
                &["restore", "--source=main", "--staged", "--worktree", "db"],
            );
            if change == "rename" {
                git(&p.checkout, &["mv", "db/old.sql", "elsewhere"]);
            }
            p.push("other");
        } else if change == "take out" {
            p.push(".github/CODEOWNERS");
        } else if change == "unknown" {
            p.pull.revision.as_mut().unwrap().head_ref_oid = "e".repeat(40);
        }
        p.see().await;
        assert_eq!(p.question().await.is_some(), expected, "{change}");
    }
}

#[tokio::test]
async fn only_open_ready_heads_with_no_checks_or_success_are_asked() {
    for owners in [None, Some("* @all")] {
        let mut p = Project::new(owners, "").await;
        p.enable().await;
        assert!(
            p.setting(json!({})).await["paths"][0]
                .as_str()
                .unwrap()
                .starts_with("all files")
        );
        p.pull.revision.as_mut().unwrap().is_draft = true;
        p.see().await;
        assert!(p.question().await.is_none());
        p.pull.revision.as_mut().unwrap().is_draft = false;
        for state in ["PENDING", "EXPECTED", "FAILURE", "ERROR", "UNKNOWN"] {
            p.pull.checks = Some(HeadPullRequestChecks {
                state: state.into(),
                head_commit: p.pull.revision.as_ref().unwrap().head_ref_oid.clone(),
            });
            p.see().await;
            assert!(p.question().await.is_none(), "{state}");
        }
        if owners.is_some() {
            p.pull.checks.as_mut().unwrap().state = "SUCCESS".into();
        } else {
            p.pull.checks = None;
        }
        p.see().await;
        p.see().await;
        let q = p.question().await.unwrap();
        assert_eq!(q.reader, p.reader);
        assert_eq!(
            p.state.store.pending_reviews(i64::MAX).await.unwrap().len(),
            1
        );
        p.state.store.close().await;
        let (mut next, _) =
            reopen_fixture_service_state(&p.state, p.state.store.database_path()).await;
        make_fixture_mutation_authority(&mut next);
        next.workflow_prompt_deliverer = Arc::new(p.prompts.clone());
        p.state = next;
        for id in [&p.reader, &p.author] {
            let b = p
                .state
                .store
                .agent_checkpoint_binding_authority(id)
                .await
                .unwrap()
                .unwrap();
            super::super::terminal_inbox_tests::report(&p.state, &b, "waiting", ("none", None));
        }
        p.deliver().await;
        p.see().await;
        p.deliver().await;
        let messages = p.prompts.requests();
        assert_eq!(messages.len(), 2);
        assert!(messages[0].handoff.contains("review PR #12"));
        assert!(messages[1].handoff.contains(&format!(
            "PR #12 waits for Finch's yes on {}. Don't merge yet.",
            &q.head[..7]
        )));
    }
}

#[tokio::test]
async fn never_asks_about_a_closed_or_merged_pull_request() {
    let mut p = Project::new(None, "").await;
    p.enable().await;
    for state in ["CLOSED", "MERGED"] {
        p.pull.state = state.into();
        p.see().await;
        assert!(p.question().await.is_none());
    }
}

#[tokio::test]
async fn the_author_hears_once_why_the_reader_cannot_answer() {
    for (relation, reason) in [
        ("self", "The author can't answer for PR #12."),
        (
            "above",
            "Finch started Orbit, so Finch can't answer for PR #12.",
        ),
        (
            "below",
            "Orbit started Finch, so Finch can't answer for PR #12.",
        ),
    ] {
        let mut p = Project::new(None, relation).await;
        p.enable().await;
        for _ in 0..2 {
            p.see().await;
            p.deliver().await;
        }
        assert!(p.question().await.is_none());
        let messages = p.prompts.requests();
        assert_eq!(messages.len(), 1);
        assert!(
            messages[0].handoff.contains(reason),
            "{}",
            messages[0].handoff
        );
    }
}

#[tokio::test]
async fn an_old_manual_request_wins_and_only_a_clean_merge_carries_its_yes() {
    let mut p = Project::new(None, "").await;
    let rev = p.pull.revision.clone().unwrap();
    let [event, _] = failed_checks(
        &p.state,
        &p.author,
        p.state
            .store
            .agent_spawn_receipt_by_agent_id(&p.author)
            .await
            .unwrap()
            .unwrap()
            .operation_id
            .as_str(),
    )
    .await;
    let show = crate::pull_requests::tests::review_forge(&mut p.state);
    show("OPEN", rev.clone());
    let mut wire = orchestration_backend_request(&p.state, "manual", "", Value::Null);
    wire.operation = REVIEW.into();
    wire.expected.required_capabilities = vec!["agent_runtime.pr_review.v1".into()];
    wire.body = json!({"schemaVersion":1,"agentId":p.author,"readerId":p.reader,"number":12});
    let first = crate::pull_requests::review::dispatch(&p.state, &wire, None)
        .await
        .unwrap();
    assert_eq!(first["state"], "waiting");
    p.enable().await;
    p.see().await;
    p.deliver().await;
    assert_eq!(p.prompts.requests().len(), 1);
    let q = p.question().await.unwrap();
    decide(
        &p.state,
        &event,
        &p.reader,
        &rev,
        None,
        Some((&q, "yes", None)),
    )
    .await
    .unwrap();
    let base = commit(p.repo.path(), "base", "base");
    git(&p.checkout, &["merge", "--no-edit", "main"]);
    let merged = p.pull.revision.as_mut().unwrap();
    merged.base_ref_oid = base;
    merged.head_ref_oid = git(&p.checkout, &["rev-parse", "HEAD"]);
    p.see().await;
    let carried = p.question().await.unwrap();
    assert_eq!(carried.state, "yes");
    assert!(carried.details.proof.is_some());
    p.push("pushed");
    p.see().await;
    assert_eq!(p.question().await.unwrap().state, "waiting");
}

#[tokio::test]
async fn forty_openings_send_one_question_at_a_time_in_opening_order_even_after_off() {
    let mut p = Project::new(None, "").await;
    p.enable().await;
    let pulls = (1..=40)
        .rev()
        .map(|n| {
            let mut pull = p.pull.clone();
            pull.number = n;
            pull.url = format!("https://github.com/example/app/pull/{n}");
            pull.created_at = format!("2026-12-06T01:00:{n:02}Z");
            pull
        })
        .collect();
    observe_heads(&mut p.state, pulls).await;
    p.setting(json!({"off":true})).await;
    let history = p
        .state
        .store
        .pull_request_events_of_agent(&p.author)
        .await
        .unwrap();
    for n in 1..=40 {
        p.deliver().await;
        let requests = p.prompts.requests();
        let asks: Vec<_> = requests
            .iter()
            .filter(|r| r.handoff.contains("asks you"))
            .collect();
        assert_eq!(asks.len(), n);
        assert!(asks.last().unwrap().handoff.contains(&format!("PR #{n} ")));
        let event = &history
            .iter()
            .find(|e| e.event.pull_request.number == n as u64)
            .unwrap()
            .event;
        let rev = p.pull.revision.as_ref().unwrap();
        let q = p
            .state
            .store
            .review_at(&event.event_id, &rev.head_ref_oid)
            .await
            .unwrap()
            .unwrap();
        decide(
            &p.state,
            event,
            &p.reader,
            rev,
            None,
            Some((&q, "yes", None)),
        )
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn a_new_reader_only_gets_new_heads_and_a_busy_reader_holds_the_author_notice() {
    let mut p = Project::new(None, "").await;
    p.enable().await;
    let binding = p
        .state
        .store
        .agent_checkpoint_binding_authority(&p.reader)
        .await
        .unwrap()
        .unwrap();
    super::super::terminal_inbox_tests::report(&p.state, &binding, "working", ("none", None));
    p.see().await;
    p.deliver().await;
    assert!(p.prompts.requests().is_empty());
    let next = known_agent(&p.state, "other-reader", "example").await;
    p.state.phone_hub.secrets.test().roots.insert(
        next.as_str().into(),
        ProcessDescriptor {
            process_id: 30,
            start_marker: "start".into(),
        },
    );
    assert_eq!(
        p.setting(json!({"readerId":next})).await["readerId"],
        json!(next)
    );
    p.see().await;
    assert_eq!(p.question().await.unwrap().reader, p.reader);
    super::super::terminal_inbox_tests::report(&p.state, &binding, "waiting", ("none", None));
    make_due(&p.state).await;
    p.deliver().await;
    assert_eq!(p.prompts.requests().len(), 2);
    p.push("next");
    p.see().await;
    assert_eq!(p.question().await.unwrap().reader, next);
    p.setting(json!({"off":true})).await;
    p.push("off");
    p.see().await;
    assert!(p.question().await.is_none());
}

#[tokio::test]
async fn the_setting_needs_its_own_capability_and_old_project_clients_still_get_the_same_shape() {
    let p = Project::new(None, "").await;
    let mut wire = orchestration_backend_request(&p.state, "compat", "", Value::Null);
    wire.operation = "projects.reader".into();
    wire.expected.required_capabilities = vec!["agent_runtime.pr_review.v1".into()];
    wire.body = json!({"schemaVersion":1,"projectId":"child-result-project","readerId":p.reader});
    assert!(crate::dispatch(&p.state, &wire).await.is_err());
    wire.operation = "projects.show".into();
    wire.expected.required_capabilities = vec!["projects.show".into()];
    wire.body = json!({"schemaVersion":1,"projectId":"child-result-project"});
    let before = crate::dispatch(&p.state, &wire).await.unwrap();
    p.enable().await;
    assert_eq!(crate::dispatch(&p.state, &wire).await.unwrap(), before);
}

#[tokio::test]
async fn the_first_base_file_wins_and_an_ownerless_exception_is_visible() {
    let mut p = Project::new(None, "").await;
    for (file, rule) in [
        ("docs/CODEOWNERS", "*.sql"),
        ("CODEOWNERS", "/elsewhere/"),
        (".github/CODEOWNERS", "/db/"),
    ] {
        let base = commit(p.repo.path(), file, &format!("{rule} @team\n/db/tmp/"));
        p.pull.revision.as_mut().unwrap().base_ref_oid = base;
        assert_eq!(
            p.setting(json!({})).await["paths"],
            json!([rule, "/db/tmp/ (no owner)"])
        );
    }
    p.enable().await;
    p.see().await;
    assert!(p.question().await.is_some());
}

#[tokio::test]
async fn a_reader_ended_with_keep_cannot_receive_a_queued_or_new_question() {
    let mut p = Project::new(None, "").await;
    p.enable().await;
    p.see().await;
    let queued = p.question().await.unwrap();
    super::super::agent_stake_tests::stop_and_keep(&p.state, &p.reader).await;
    let shown = p.setting(json!({})).await;
    assert_eq!(shown["ended"], true);
    assert_eq!(shown["readerId"], json!(p.reader));
    assert_eq!(
        p.setting(json!({"readerId":p.reader})).await["message"],
        "Finch has ended. Choose another reader."
    );
    p.deliver().await;
    assert!(p.prompts.requests().is_empty());
    assert_eq!(
        p.state
            .store
            .message_delivery(queued.revision)
            .await
            .unwrap()
            .as_deref(),
        Some("cancelled")
    );
    p.push("new-commit");
    p.see().await;
    assert!(p.question().await.is_none());
}

#[tokio::test]
async fn a_draft_push_retires_the_last_question_even_before_checks_finish() {
    let mut p = Project::new(None, "").await;
    p.enable().await;
    p.see().await;
    let first = p.question().await.unwrap();
    p.push("new");
    p.pull.revision.as_mut().unwrap().is_draft = true;
    p.see().await;
    p.deliver().await;
    assert!(p.prompts.requests().is_empty());
    assert_eq!(
        p.state
            .store
            .message_delivery(first.revision)
            .await
            .unwrap()
            .as_deref(),
        Some("cancelled")
    );
    p.pull.revision.as_mut().unwrap().is_draft = false;
    p.see().await;
    p.deliver().await;
    assert_eq!(p.prompts.requests().len(), 2);
}
