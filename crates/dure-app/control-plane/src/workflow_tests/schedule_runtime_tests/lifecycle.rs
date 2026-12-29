use super::*;
use dure_app::AgentSpawnWorktreePolicyV1;
use schedule_runtime::lifecycle;
use std::path::PathBuf;

struct Launched {
    operation: OperationIdV1,
    agent: AgentIdV1,
    checkout: PathBuf,
    branch: String,
}

fn git(directory: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(args)
        .current_dir(directory)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

async fn launch(root: &TempDir, state: &ServiceState) -> Launched {
    prepare_schedule(root, state).await;
    git(root.path(), &["branch", "main"]);
    schedule_runtime::tick(state, 120_000).await.unwrap();
    let (operation, agent) = state
        .store
        .scheduled_agent_spawns(None, 10)
        .await
        .unwrap()
        .remove(0);
    let spawn = state
        .store
        .agent_spawn_receipt(&operation)
        .await
        .unwrap()
        .unwrap();
    let AgentSpawnWorktreePolicyV1::Dedicated { branch, .. } = spawn.plan.request.worktree else {
        panic!("a default schedule uses a dedicated worktree");
    };
    let workspace = state
        .store
        .workspace(&spawn.plan.workspace_id)
        .await
        .unwrap()
        .unwrap();
    Launched {
        operation,
        agent,
        checkout: PathBuf::from(workspace.root_path),
        branch,
    }
}

async fn remove(state: &ServiceState, launched: &Launched) -> bool {
    lifecycle::remove_checkout_if_disposable(
        state,
        &state
            .store
            .agent_spawn_receipt(&launched.operation)
            .await
            .unwrap()
            .unwrap(),
        launched.checkout.clone(),
    )
    .await
}

async fn restore(state: &ServiceState, agent: &AgentIdV1, wake: &OperationIdV1) {
    let (provider, profile) = worktree_trust::agy();
    lifecycle::restore_checkout_for_wake(state, agent, wake, (&provider, &profile))
        .await
        .unwrap();
}

#[tokio::test]
async fn schedule_cleanup_cannot_prove_no_one_typed_into_a_terminal() {
    let (root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let launched = launch(&root, &state).await;
    put_to_rest(&state, &launched.agent, "schedule-rest").await;
    state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
    let form = schedule_runtime::ScheduleForm::of(&["schedule.cleanup_v1".into()]);
    let body =
        json!({"schemaVersion":1, "scheduleId":"every-minute","maxItems":20,"includeRuntime":true});
    let runs = schedule_runtime::invoke(&state, form, "schedule.occurrences", &body)
        .await
        .unwrap();
    assert_eq!(runs["occurrences"][0]["cleanup"]["reason"], "history");
}

#[tokio::test]
async fn a_resting_scheduled_run_is_not_a_manager_feed_child() {
    let (root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let launched = launch(&root, &state).await;
    let rest = put_to_rest(&state, &launched.agent, "schedule-rest").await;
    assert!(rest.is_resting());
    assert!(state.store.current_run_children().await.unwrap().is_empty());
}

/// "Run now" of a schedule is a person's request (#3249).
#[tokio::test]
async fn a_schedule_run_by_hand_starts_its_agent_by_request() {
    // The minute's own run comes due at the same tick.
    let (root, state, _, _) = fixture(vec![LaunchOutcome::Succeed; 2]).await;
    prepare_schedule(&root, &state).await;
    git(root.path(), &["branch", "main"]);
    let schedule = ScheduleIdV1::new("every-minute").unwrap();
    let asked = state
        .store
        .run_schedule_once(&schedule, 1, "by-hand", 60_001);
    asked.await.unwrap();
    let before = now_ms().unwrap();
    schedule_runtime::tick(&state, 60_001).await.unwrap();
    let spawn = state
        .store
        .agent_spawn_receipt_by_idempotency_key("by-hand")
        .await
        .unwrap()
        .unwrap();
    let (cause, at) = last_start(&state, &spawn.plan.agent_id).await;
    assert_eq!(cause, "request");
    assert!((before..=now_ms().unwrap()).contains(&at), "{at}");
}

/// The start is what matters: its row can't fail it (#3249).
#[tokio::test]
async fn an_agent_starts_where_its_start_cant_be_kept() {
    let (root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path());
    let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
    sqlx::query("DROP TABLE agent_last_starts")
        .execute(&pool)
        .await
        .unwrap();
    let launched = launch(&root, &state).await;
    let spawn = state.store.agent_spawn_receipt(&launched.operation).await;
    assert_eq!(
        spawn.unwrap().unwrap().state,
        dure_app::AgentSpawnJournalStateV1::Succeeded
    );
}

#[tokio::test]
async fn scheduled_spawns_are_paged_and_resolved_by_agent() {
    let (root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let launched = launch(&root, &state).await;
    assert_eq!(
        state
            .store
            .scheduled_spawn_for_agent(&launched.agent)
            .await
            .unwrap(),
        Some(launched.operation.clone())
    );
    assert_eq!(
        state
            .store
            .scheduled_spawn_for_agent(&AgentIdV1::new("started-by-a-person").unwrap())
            .await
            .unwrap(),
        None,
        "an agent no schedule started is not covered"
    );
    assert_eq!(
        state.store.scheduled_agents().await.unwrap(),
        [launched.agent.clone()].into()
    );
    assert_eq!(last_start(&state, &launched.agent).await.0, "schedule");
    assert!(
        state
            .store
            .scheduled_agent_spawns(Some(&launched.operation), 10)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn an_untouched_run_leaves_no_branch_or_execution_lease_and_wakes_at_its_start() {
    let (root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    let launched = launch(&root, &state).await;
    let start = git(&launched.checkout, &["rev-parse", "HEAD"]);
    let leases = root.path().join(".git/dure-checkout-execution-v1");
    assert_eq!(fs::read_dir(&leases).unwrap().count(), 1);
    put_to_rest(&state, &launched.agent, "schedule-rest").await;
    lifecycle::remove_finished_checkouts_page(&state, None).await;
    assert!(!launched.checkout.exists());
    assert!(git(root.path(), &["branch", "--list", &launched.branch]).is_empty());
    assert!(!leases.exists());

    git(root.path(), &["commit", "--allow-empty", "-m", "later"]);
    git(root.path(), &["branch", "-f", "main", "HEAD"]);
    assert_ne!(git(root.path(), &["rev-parse", "HEAD"]), start);
    restore(
        &state,
        &launched.agent,
        &OperationIdV1::new("wake").unwrap(),
    )
    .await;
    assert_eq!(git(&launched.checkout, &["rev-parse", "HEAD"]), start);
    assert_eq!(
        git(&launched.checkout, &["symbolic-ref", "--short", "HEAD"]),
        launched.branch
    );
    assert!(remove(&state, &launched).await);
    assert!(git(root.path(), &["branch", "--list", &launched.branch]).is_empty());
    assert!(!leases.exists());
}

#[tokio::test]
async fn a_missing_workspace_ref_never_authorizes_deleting_a_branch() {
    let (root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let launched = launch(&root, &state).await;
    let start = git(&launched.checkout, &["rev-parse", "HEAD"]);
    let lease = git(
        root.path(),
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/dure/workspaces",
        ],
    );
    git(root.path(), &["update-ref", "-d", &lease, &start]);
    assert!(remove(&state, &launched).await);
    assert_eq!(git(root.path(), &["rev-parse", &launched.branch]), start);
}

#[tokio::test]
async fn a_second_worktree_still_using_the_automation_branch_keeps_it() {
    let (root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let launched = launch(&root, &state).await;
    let start = git(&launched.checkout, &["rev-parse", "HEAD"]);
    git(
        root.path(),
        &["worktree", "add", "--force", "other", &launched.branch],
    );
    assert!(remove(&state, &launched).await);
    assert_eq!(
        git(&root.path().join("other"), &["rev-parse", "HEAD"]),
        start
    );
}

#[tokio::test]
async fn a_commit_arriving_during_branch_cleanup_survives_and_wakes() {
    let (root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let launched = launch(&root, &state).await;
    let repository = root.path().to_owned();
    let branch = format!("refs/heads/{}", launched.branch);
    let checkout = launched.checkout.clone();
    let start = git(&checkout, &["rev-parse", "HEAD"]);
    git(
        &repository,
        &["commit", "--allow-empty", "-m", "concurrent"],
    );
    let tip = git(&repository, &["rev-parse", "HEAD"]);
    let new_tip = tip.clone();
    let writer = move |args: &[&str]| {
        if args.starts_with(&["worktree", "list"]) && !checkout.exists() {
            git(&repository, &["update-ref", &branch, &new_tip, &start]);
        }
        false
    };
    assert!(crate::workspace_git::slow_reads::with(writer, remove(&state, &launched)).await);
    assert_eq!(git(root.path(), &["rev-parse", &launched.branch]), tip);
    restore(
        &state,
        &launched.agent,
        &OperationIdV1::new("wake").unwrap(),
    )
    .await;
    assert_eq!(git(&launched.checkout, &["rev-parse", "HEAD"]), tip);
}

#[tokio::test]
async fn a_checkout_is_kept_until_nothing_on_it_can_be_lost_and_a_wake_restores_it() {
    let (root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let launched = launch(&root, &state).await;
    let home = tempfile::tempdir().unwrap();
    let trust = worktree_trust::agy_trusting(&mut state, home.path(), root.path());
    trust.carry(&state, &launched.checkout).await;

    fs::write(launched.checkout.join("notes.txt"), "keep me\n").unwrap();
    assert!(!remove(&state, &launched).await, "untracked work");
    assert!(launched.checkout.join("notes.txt").is_file());

    git(&launched.checkout, &["add", "notes.txt"]);
    git(&launched.checkout, &["commit", "-m", "Notes"]);
    assert!(
        !remove(&state, &launched).await,
        "a commit only on its branch"
    );
    assert!(launched.checkout.is_dir());

    let tip = git(&launched.checkout, &["rev-parse", "HEAD"]);
    git(root.path(), &["update-ref", "refs/heads/main", &tip]);
    assert!(remove(&state, &launched).await, "the default branch has it");
    assert!(!launched.checkout.exists());
    trust.assert_as_before();
    assert_eq!(
        git(root.path(), &["rev-parse", launched.branch.as_str()]),
        tip,
        "removing the worktree keeps its branch"
    );

    let wake = OperationIdV1::new("first-wake").unwrap();
    restore(&state, &launched.agent, &wake).await;
    trust.assert_trusts(&launched.checkout);
    assert_eq!(git(&launched.checkout, &["rev-parse", "HEAD"]), tip);
    assert_eq!(
        git(&launched.checkout, &["symbolic-ref", "--short", "HEAD"]),
        launched.branch,
        "a restored checkout is on its original branch at its advanced tip"
    );
    assert!(launched.checkout.join("notes.txt").is_file());

    // The restored checkout goes through the same cycle again.
    assert!(
        remove(&state, &launched).await,
        "a wake's own claim is retired"
    );
    assert!(!launched.checkout.exists());
    let second = OperationIdV1::new("second-wake").unwrap();
    restore(&state, &launched.agent, &second).await;
    assert!(launched.checkout.is_dir());
}

/// A stopped schedule-started Agent loses its checkout like a sleeping one, and
/// a restart resumes it in the same folder (#544). Until then the refusal names
/// the missing folder instead of only a code.
#[tokio::test]
async fn a_removed_checkout_is_named_and_restorable_for_a_restart() {
    let (root, state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    let launched = launch(&root, &state).await;
    let selection = state
        .store
        .agent_runtime_selection(&launched.agent)
        .await
        .unwrap()
        .unwrap();
    assert!(!lifecycle::checkout_restorable(&state, &launched.agent).await);
    assert!(remove(&state, &launched).await);

    let refused = agent_runtime_transition_apply::runtime_workspace(&state, &selection)
        .await
        .unwrap_err();
    // The folder was removed, so only this restore brings it back.
    let agent_runtime_transition_apply::RuntimeWorkspaceError::FolderRemoved(refused) = refused
    else {
        panic!("the schedule removed the checkout: {refused:?}")
    };
    assert!(
        refused.starts_with("agent_runtime_workspace_unavailable: ")
            && refused.contains(&launched.checkout.display().to_string()),
        "the refusal names the missing folder: {refused}"
    );
    assert!(lifecycle::checkout_restorable(&state, &launched.agent).await);

    let restart = OperationIdV1::new("restart").unwrap();
    restore(&state, &launched.agent, &restart).await;
    assert!(!lifecycle::checkout_restorable(&state, &launched.agent).await);
    let (_, folder) = agent_runtime_transition_apply::runtime_workspace(&state, &selection)
        .await
        .unwrap();
    assert_eq!(folder, launched.checkout);
}

#[tokio::test]
async fn a_checkout_is_kept_while_its_agent_has_no_recorded_stop() {
    let (root, mut state, _, _) = fixture(vec![LaunchOutcome::Succeed]).await;
    make_fixture_mutation_authority(&mut state);
    let launched = launch(&root, &state).await;
    assert!(
        git(&launched.checkout, &["status", "--porcelain"]).is_empty(),
        "the checkout itself would be disposable"
    );
    assert_eq!(
        lifecycle::remove_finished_checkouts_page(&state, None).await,
        None
    );
    assert!(launched.checkout.is_dir());
}

#[tokio::test]
async fn waking_an_agent_no_schedule_started_never_creates_a_checkout() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let person = AgentIdV1::new("started-by-a-person").unwrap();
    assert!(!lifecycle::checkout_restorable(&state, &person).await);
    restore(&state, &person, &OperationIdV1::new("wake").unwrap()).await;
}
