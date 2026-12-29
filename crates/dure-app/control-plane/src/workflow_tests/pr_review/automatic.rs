use super::super::child_result_delivery_tests::{register_child_project, spawn_registered_child};
use super::*;
use crate::pull_requests::{
    PullRequestObserver,
    tests::{MINUTE, observe_at, observe_heads},
};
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
    state: Arc<ServiceState>,
    author: AgentIdV1,
    reader: AgentIdV1,
    next: AgentIdV1,
    prompts: FakePromptDeliverer,
    pull: HeadPullRequest,
}

impl Project {
    async fn new(owners: Option<&str>, relation: &str) -> Self {
        let (root, mut state, _, prompts) = fixture_with_delivery(
            vec![
                LaunchOutcome::Succeed,
                LaunchOutcome::Succeed,
                LaunchOutcome::Succeed,
            ],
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
        let next = json!({"agentName":"wren","idempotencyKey":"next"});
        let next = spawn_registered_child(&state, next).await.plan.agent_id;
        make_fixture_mutation_authority(&mut state);
        for (id, name, process_id) in [
            (&reader, "Finch", 20),
            (&author, "Orbit", 10),
            (&next, "Wren", 30),
        ] {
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
                    process_id,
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
            state: Arc::new(state),
            author,
            reader,
            next,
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

    async fn enabled() -> Self {
        let p = Self::new(None, "").await;
        p.enable().await;
        p
    }

    async fn enable(&self) {
        let value = self.setting(json!({"readerId":self.reader})).await;
        assert_eq!(value["readerId"], json!(self.reader), "{value}");
    }

    fn passed(&self) -> HeadPullRequest {
        let mut pull = self.pull.clone();
        pull.checks = Some(HeadPullRequestChecks {
            state: "SUCCESS".into(),
            head_commit: pull.revision.as_ref().unwrap().head_ref_oid.clone(),
        });
        pull
    }

    async fn see(&mut self) {
        let pull = self.passed();
        observe_heads(Arc::get_mut(&mut self.state).unwrap(), vec![pull]).await;
    }

    async fn at(&mut self, observer: &mut PullRequestObserver, at: i64) {
        observe_at(
            Arc::get_mut(&mut self.state).unwrap(),
            vec![self.pull.clone()],
            observer,
            at,
        )
        .await;
    }

    async fn manual(&mut self) -> Value {
        let show =
            crate::pull_requests::tests::review_forge(Arc::get_mut(&mut self.state).unwrap());
        show("OPEN", self.pull.revision.clone().unwrap());
        let mut wire = orchestration_backend_request(&self.state, "manual", "", Value::Null);
        wire.operation = REVIEW.into();
        wire.expected.required_capabilities = vec!["agent_runtime.pr_review.v1".into()];
        wire.body =
            json!({"schemaVersion":1,"agentId":self.author,"readerId":self.reader,"number":12});
        crate::pull_requests::review::dispatch(&self.state, &wire, None)
            .await
            .unwrap()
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

    async fn answer(
        &self,
        reader: &AgentIdV1,
        q: &dure_app_sqlite::pr_review::Review,
        choice: &str,
        reason: Option<String>,
    ) {
        let event = self
            .state
            .store
            .review_opening(&q.opening)
            .await
            .unwrap()
            .unwrap();
        decide(
            &self.state,
            &event,
            reader,
            self.pull.revision.as_ref().unwrap(),
            None,
            Some((q, choice, reason)),
        )
        .await
        .unwrap();
    }

    async fn listed(&self) -> Vec<Value> {
        let receipt = self
            .state
            .store
            .agent_spawn_receipt_by_agent_id(&self.author)
            .await
            .unwrap()
            .unwrap();
        let mut runs = [json!({})];
        crate::pull_requests::attach_to_runs(&self.state.store, &[receipt], &mut runs).await;
        runs[0]["pullRequests"].as_array().unwrap().clone()
    }

    fn told(&self, text: &str) -> usize {
        let requests = self.prompts.requests();
        requests.iter().filter(|r| r.handoff.contains(text)).count()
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
        let mut observer = PullRequestObserver::default();
        let now = crate::now_ms().unwrap();
        p.pull.revision.as_mut().unwrap().is_draft = true;
        p.at(&mut observer, now).await;
        assert!(p.question().await.is_none());
        p.pull.revision.as_mut().unwrap().is_draft = false;
        for state in ["PENDING", "EXPECTED", "FAILURE", "ERROR", "UNKNOWN"] {
            p.pull.checks = Some(HeadPullRequestChecks {
                state: state.into(),
                head_commit: p.pull.revision.as_ref().unwrap().head_ref_oid.clone(),
            });
            p.at(&mut observer, now).await;
            assert!(p.question().await.is_none(), "{state}");
        }
        if owners.is_some() {
            p.pull.checks.as_mut().unwrap().state = "SUCCESS".into();
        } else {
            p.pull.checks = None;
        }
        if owners.is_none() {
            p.at(&mut observer, now).await;
        }
        p.at(&mut observer, now + 5 * MINUTE).await;
        p.at(&mut observer, now + 6 * MINUTE).await;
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
        p.state = Arc::new(next);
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
    let mut p = Project::enabled().await;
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
    assert!(p.listed().await[0].get("review").is_none());
    let first = p.manual().await;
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
    let listed = p.listed().await;
    assert_eq!(listed[0]["review"]["head"], carried.head);
    p.push("pushed");
    p.see().await;
    assert_eq!(p.question().await.unwrap().state, "waiting");
}

#[tokio::test]
async fn forty_openings_send_one_question_at_a_time_in_opening_order_even_after_off() {
    let mut p = Project::enabled().await;
    let pulls = (1..=40)
        .rev()
        .map(|n| {
            let mut pull = p.passed();
            pull.number = n;
            pull.url = format!("https://github.com/example/app/pull/{n}");
            pull.created_at = format!("2026-12-06T01:00:{n:02}Z");
            pull
        })
        .collect();
    observe_heads(Arc::get_mut(&mut p.state).unwrap(), pulls).await;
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
async fn a_new_reader_gets_what_waits_at_once_and_a_busy_reader_holds_the_author_notice() {
    let mut p = Project::enabled().await;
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
    assert_eq!(p.question().await.unwrap().reader, next);
    p.see().await;
    assert_eq!(p.question().await.unwrap().reader, next);
    super::super::terminal_inbox_tests::report(&p.state, &binding, "waiting", ("none", None));
    make_due(&p.state).await;
    p.deliver().await;
    assert_eq!(p.told("waits for Finch's yes"), 0);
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
    let mut p = Project::enabled().await;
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
    let mut p = Project::enabled().await;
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

#[tokio::test]
async fn no_checks_requires_five_minutes_on_this_head_in_this_observer() {
    let mut p = Project::enabled().await;
    let mut observer = PullRequestObserver::default();
    let now = crate::now_ms().unwrap();
    p.at(&mut observer, now).await;
    assert!(p.question().await.is_none());
    p.at(&mut observer, now + 5 * MINUTE - 1).await;
    assert!(p.question().await.is_none());
    p.pull.checks = p.passed().checks;
    p.pull.checks.as_mut().unwrap().state = "PENDING".into();
    p.at(&mut observer, now + 5 * MINUTE).await;
    assert!(p.question().await.is_none());
    p.pull.checks = None;
    p.at(&mut observer, now + 6 * MINUTE).await;
    assert!(p.question().await.is_none());
    p.push("late");
    p.at(&mut observer, now + 12 * MINUTE).await;
    assert!(p.question().await.is_none());
    observer = PullRequestObserver::default();
    p.at(&mut observer, now + 18 * MINUTE).await;
    assert!(p.question().await.is_none());
    p.at(&mut observer, now + 23 * MINUTE).await;
    assert!(p.question().await.is_some());
}

#[tokio::test]
async fn repeat_observations_compare_unowned_files_only_once_per_base_and_head() {
    let mut p = Project::new(Some("/ci/ @team"), "").await;
    p.enable().await;
    let mut observer = PullRequestObserver::default();
    let now = crate::now_ms().unwrap();
    p.pull = p.passed();
    for i in 0..3 {
        p.at(&mut observer, now + i * MINUTE).await;
        assert!(p.question().await.is_none());
    }
    assert_eq!(p.state.pull_requests.comparisons.load(Ordering::Relaxed), 1);
    p.push("other");
    p.pull = p.passed();
    p.at(&mut observer, now + 4 * MINUTE).await;
    assert_eq!(p.state.pull_requests.comparisons.load(Ordering::Relaxed), 2);
    p.pull.revision.as_mut().unwrap().base_ref_oid =
        commit(p.repo.path(), ".github/CODEOWNERS", "/db/ @team");
    p.at(&mut observer, now + 5 * MINUTE).await;
    assert_eq!(p.state.pull_requests.comparisons.load(Ordering::Relaxed), 3);
    assert!(p.question().await.is_some());
}

#[tokio::test]
async fn a_missing_base_uses_only_the_remote_tracking_branch_of_the_target() {
    let mut p = Project::new(Some("/ci/ @team"), "").await;
    p.enable().await;
    git(
        &p.checkout,
        &["update-ref", "refs/remotes/origin/release/v1", "main"],
    );
    p.push(".github/CODEOWNERS");
    let rev = p.pull.revision.as_mut().unwrap();
    rev.base_ref_oid = "e".repeat(40);
    rev.base_ref_name = "release/v1".into();
    p.see().await;
    assert!(p.question().await.is_none());
    p.pull.revision.as_mut().unwrap().base_ref_name = "main".into();
    p.see().await;
    assert!(p.question().await.is_some());
}

#[tokio::test]
async fn the_setting_reports_a_temporarily_unavailable_reader_until_it_can_answer() {
    let mut p = Project::enabled().await;
    let root = p
        .state
        .phone_hub
        .secrets
        .test()
        .roots
        .remove(p.reader.as_str())
        .unwrap();
    let shown = p.setting(json!({})).await;
    assert_eq!(
        shown["unavailable"],
        "Finch can't answer until it is restarted. Restart it or choose another reader."
    );
    p.see().await;
    assert!(p.question().await.is_none());
    p.state
        .phone_hub
        .secrets
        .test()
        .roots
        .insert(p.reader.as_str().into(), root);
    assert!(p.setting(json!({})).await["unavailable"].is_null());
    p.see().await;
    assert!(p.question().await.is_some());
}

async fn two(p: &mut Project) {
    let mut other = p.passed();
    other.number = 13;
    other.url = "https://github.com/example/app/pull/13".into();
    let pulls = vec![other, p.passed()];
    observe_heads(Arc::get_mut(&mut p.state).unwrap(), pulls).await;
}

#[tokio::test]
async fn reader_status_counts_the_queue_and_identifies_the_delivered_question() {
    let mut p = Project::enabled().await;
    assert!(p.setting(json!({})).await["question"].is_null());
    two(&mut p).await;
    assert!(p.setting(json!({})).await["question"].is_null());
    let q = p.question().await.unwrap();
    let delivered = q.details.asked + 2 * MINUTE;
    assert!(
        p.state
            .store
            .review_delivery(q.revision, "told", delivered)
            .await
            .unwrap()
    );
    assert_eq!(
        p.setting(json!({})).await["question"],
        json!({"number":12,"sinceMs":delivered,"waiting":1})
    );
    p.answer(&p.reader, &q, "yes", None).await;
    p.deliver().await;
    let shown = p.setting(json!({})).await;
    assert_eq!(shown["question"]["number"], 13);
    assert_eq!(shown["question"]["waiting"], 0);
}

#[tokio::test]
async fn an_uncertain_question_warns_once_releases_the_queue_and_allows_explicit_retry() {
    let mut p = Project::enabled().await;
    two(&mut p).await;
    p.prompts
        .outcomes
        .lock()
        .unwrap()
        .push_front(DeliveryOutcome::Fail("hmux_timeout", true));
    resume(&p.state).await.unwrap();
    let q = p.question().await.unwrap();
    assert_eq!(q.delivery, "uncertain");
    p.deliver().await;
    p.deliver().await;
    let warning = format!(
        "Dure can't tell whether Finch got the question about PR #12 on {}. Don't merge yet. Ask again: dure runs review {} 12 --reader {}",
        &q.head[..7],
        p.author,
        p.reader
    );
    assert_eq!(p.told(&warning), 1);
    assert_eq!(p.told("review PR #13"), 1);
    assert_eq!(p.told("PR #12 waits"), 0);
    assert_eq!(p.setting(json!({})).await["question"]["number"], 13);
    let retry = p.manual().await;
    assert_eq!(retry["retried"], true, "{retry}");
    assert_eq!(retry["id"], q.id.to_string());
    p.deliver().await;
    assert_eq!(p.told("review PR #12"), 2);
    let fresh = p.question().await.unwrap();
    p.answer(&p.reader, &fresh, "yes", None).await;
    assert_eq!(p.manual().await["state"], "yes");
}

#[tokio::test]
async fn a_new_reader_gets_what_an_ended_reader_left_unanswered_one_after_the_other() {
    let mut p = Project::enabled().await;
    two(&mut p).await;
    p.deliver().await;
    assert_eq!(p.told("review PR #12"), 1);
    super::super::agent_stake_tests::stop_and_keep(&p.state, &p.reader).await;
    two(&mut p).await;
    p.deliver().await;
    assert_eq!(p.question().await.unwrap().reader, p.reader);
    assert_eq!(p.told("review PR #13"), 0);

    p.setting(json!({"readerId":p.next})).await;
    for _ in 0..2 {
        two(&mut p).await;
        p.deliver().await;
    }
    let q = p.question().await.unwrap();
    assert_eq!(q.reader, p.next);
    assert_eq!(p.told("review PR #12"), 2);
    assert_eq!(p.told("PR #12 waits for Wren's yes"), 1);
    assert_eq!(p.told("review PR #13"), 0);
    p.answer(&p.next, &q, "yes", None).await;
    for _ in 0..2 {
        two(&mut p).await;
        p.deliver().await;
    }
    assert_eq!(p.told("review PR #12"), 2);
    assert_eq!(p.told("review PR #13"), 1);
    assert_eq!(p.told("PR #13 waits for Wren's yes"), 1);
}

#[tokio::test]
async fn choosing_another_reader_hands_over_what_a_silent_one_left_without_asking_github() {
    let mut p = Project::enabled().await;
    two(&mut p).await;
    p.deliver().await;
    let silent = p.question().await.unwrap();
    assert_eq!(p.told("review PR #12"), 1);

    // No observation follows: the choice alone hands both over, in order.
    p.setting(json!({"readerId":p.next})).await;
    let q = p.question().await.unwrap();
    assert_eq!(
        (&q.reader, &q.head, &q.details.files),
        (&p.next, &silent.head, &silent.details.files)
    );
    p.deliver().await;
    assert_eq!(p.told("review PR #12"), 2);
    assert_eq!(p.told("PR #12 waits for Wren's yes"), 1);
    assert_eq!(p.told("review PR #13"), 0);
    // The silent reader's question is gone, so its late answer counts nowhere.
    assert!(p.state.store.review(silent.id).await.unwrap().is_none());
    p.answer(&p.next, &q, "yes", None).await;
    p.deliver().await;
    assert_eq!(p.told("review PR #13"), 1);

    // An answered question stays with who answered it.
    p.setting(json!({"readerId":p.reader})).await;
    let answered = p.question().await.unwrap();
    assert_eq!(
        (&answered.reader, answered.state.as_str()),
        (&p.next, "yes")
    );
}

#[tokio::test]
async fn a_reader_that_comes_back_gets_the_question_cancelled_while_it_was_away() {
    let mut p = Project::enabled().await;
    p.see().await;
    super::super::agent_stake_tests::stop_and_keep(&p.state, &p.reader).await;
    p.deliver().await;
    p.see().await;
    assert_eq!(p.question().await.unwrap().delivery, "cancelled");
    assert!(p.prompts.requests().is_empty());

    let pool = review_db(&p.state).await;
    sqlx::query("DELETE FROM agent_runtime_closes")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    for _ in 0..2 {
        p.see().await;
        p.deliver().await;
    }
    assert_eq!(p.told("review PR #12"), 1);
    assert_eq!(p.told("PR #12 waits for Finch's yes"), 1);
    assert_eq!(p.setting(json!({})).await["question"]["number"], 12);
}

#[tokio::test]
async fn the_author_hears_why_the_next_reader_cannot_take_over_a_lost_question() {
    let mut p = Project::enabled().await;
    p.see().await;
    p.deliver().await;
    super::super::agent_stake_tests::stop_and_keep(&p.state, &p.reader).await;
    p.setting(json!({"readerId":p.author})).await;
    for _ in 0..2 {
        p.see().await;
        p.deliver().await;
    }
    assert!(p.question().await.is_none());
    assert_eq!(p.told("The author can't answer for PR #12."), 1);
}

#[tokio::test]
async fn pull_request_listing_keeps_the_approved_commit_until_the_next_question() {
    let mut p = Project::enabled().await;
    p.see().await;
    let q = p.question().await.unwrap();
    let mut expected = json!({"state":"waiting","reader":"Finch","head":q.head,"reason":""});
    assert_eq!(p.listed().await[0]["review"], expected);
    p.answer(&p.reader, &q, "yes", None).await;
    expected["state"] = json!("yes");
    assert_eq!(p.listed().await[0]["review"], expected);

    p.push("db/pushed.sql");
    let mut running = p.passed();
    running.checks.as_mut().unwrap().state = "PENDING".into();
    observe_heads(Arc::get_mut(&mut p.state).unwrap(), vec![running]).await;
    assert_eq!(p.listed().await[0]["review"], expected);
    p.see().await;
    let next = p.question().await.unwrap();
    let reason = "  the migration drops old payments.\nCheck again.  ";
    p.answer(&p.reader, &next, "not-yet", Some(reason.into()))
        .await;
    assert_eq!(
        p.listed().await[0]["review"],
        json!({"state":"not-yet","reader":"Finch","head":next.head,"reason":reason})
    );
}

#[tokio::test]
async fn pull_request_listing_excludes_cancellations_and_explanations() {
    let mut p = Project::enabled().await;
    let mut other = p.passed();
    other.number = 13;
    other.url = "https://github.com/example/app/pull/13".into();
    let pulls = vec![p.passed(), other];
    observe_heads(Arc::get_mut(&mut p.state).unwrap(), pulls).await;
    let q = p.question().await.unwrap();
    p.state
        .store
        .retire_review(&q.opening, &"b".repeat(40), None)
        .await
        .unwrap();
    let listed = p.listed().await;
    assert_eq!(listed.len(), 2);
    assert!(listed[0].get("review").is_none());
    assert_eq!(listed[1]["review"]["state"], "waiting");
    let mut related = Project::new(None, "self").await;
    related.enable().await;
    related.see().await;
    assert!(related.listed().await[0].get("review").is_none());
}

mod person;
