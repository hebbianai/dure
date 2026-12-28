use super::child_result_delivery_tests::{
    PARENT_SESSION, PARENT_WORKSPACE, parent_message, report_child, spawn_linked_child,
};
use super::*;
use crate::child_result_delivery::ChildParent;
use crate::storage_warning::{self, StorageWarnings, lead_key, message_ids};
use dure_app::AgentSpawnParentV1;
use dure_git_checkout::GitCheckoutVolume;

const GIB: u64 = 1024 * 1024 * 1024;
const VOLUME: &str = "fixture-volume";

fn volume(free_bytes: u64) -> Option<GitCheckoutVolume> {
    Some(GitCheckoutVolume {
        id: VOLUME.into(),
        free_bytes,
        total_bytes: 1000 * GIB,
    })
}

fn roomy(_: &std::path::Path) -> Option<GitCheckoutVolume> {
    volume(500 * GIB)
}

fn low(_: &std::path::Path) -> Option<GitCheckoutVolume> {
    volume(10 * GIB)
}

#[tokio::test]
async fn a_low_volume_warns_the_lead_of_its_projects_runs_once() {
    let (_root, mut state, _launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    make_fixture_mutation_authority(&mut state);
    let (context, _) = prepare_exact_session_run(&state).await;
    let (_child, _repository) = spawn_linked_child(&state).await;
    let mut warnings = StorageWarnings::default();

    storage_warning::tick(&state, &mut warnings, roomy)
        .await
        .unwrap();
    assert!(warnings.episode(VOLUME).is_none());
    assert!(prompt_deliverer.requests().is_empty());

    storage_warning::tick(&state, &mut warnings, low)
        .await
        .unwrap();
    let episode = warnings.episode(VOLUME).unwrap().clone();
    assert_eq!(episode.lowest_free_bytes, 10 * GIB);
    let lead = ChildParent::Session(AgentSpawnParentV1 {
        session_id: PARENT_SESSION.into(),
        workspace_id: PARENT_WORKSPACE.into(),
    });
    let ids = message_ids(VOLUME, &episode, &lead_key(&lead));
    let message = parent_message(&state, &context, &ids.interaction_id).await;
    assert_eq!(message["kind"], "message", "{message}");
    assert_eq!(message["common"]["title"], "Disk space is low on this host");
    let body = message["common"]["descriptionMarkdown"].as_str().unwrap();
    assert!(
        body.starts_with(
            "Free space on the volume holding Child result fixture is **10.0 GiB of 1000.0 GiB**, below the 20.0 GiB line."
        ),
        "{body}"
    );
    assert!(body.contains("`dure storage`"));
    // The lead is woken once; the worker it started is not told.
    let wakes = prompt_deliverer.requests();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].session.session_id, PARENT_SESSION);

    // Still low: the episode has already warned its lead.
    storage_warning::tick(&state, &mut warnings, low)
        .await
        .unwrap();
    // A restarted control plane reads the episode back and warns nobody.
    let mut restarted = StorageWarnings::default();
    storage_warning::tick(&state, &mut restarted, low)
        .await
        .unwrap();
    assert_eq!(restarted.episode(VOLUME), Some(&episode));
    assert_eq!(prompt_deliverer.requests().len(), 1);
}

#[tokio::test]
async fn a_lead_whose_runs_there_have_all_ended_hears_nothing() {
    let (_root, mut state, _launcher, prompt_deliverer) = fixture_with_delivery(
        vec![LaunchOutcome::Succeed],
        vec![DeliveryOutcome::Succeed; 4],
    )
    .await;
    make_fixture_mutation_authority(&mut state);
    prepare_exact_session_run(&state).await;
    let (child, _repository) = spawn_linked_child(&state).await;
    // The child's own Host says its terminal exited.
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&child.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    report_child(&state, &authority, "exited", "waiting", ("none", None), "1");

    let mut warnings = StorageWarnings::default();
    storage_warning::tick(&state, &mut warnings, low)
        .await
        .unwrap();
    assert!(
        warnings.episode(VOLUME).is_some(),
        "the episode still opens"
    );
    assert!(prompt_deliverer.requests().is_empty());
}

#[tokio::test]
async fn the_loop_removes_the_stores_spent_upgrade_backup() {
    let (_root, mut state, _launcher, _prompts) = fixture_with_delivery(vec![], vec![]).await;
    make_fixture_mutation_authority(&mut state);
    let mut backup = state.store.database_path().as_os_str().to_owned();
    backup.push(".schema-1-to-2.1000.7.0.0.bak");
    let backup = std::path::PathBuf::from(backup);
    std::fs::write(&backup, b"an earlier copy").unwrap();
    std::fs::File::options()
        .append(true)
        .open(&backup)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 60 * 60))
        .unwrap();

    let removed = async {
        while backup.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        () = storage_warning::run_loop(std::sync::Arc::new(state)) => unreachable!(),
        removed = tokio::time::timeout(std::time::Duration::from_secs(30), removed) => {
            removed.expect("the spent backup goes at the loop's first pass");
        }
    }
}

#[tokio::test]
async fn receipts_go_only_while_this_backend_holds_the_store_and_then_once_a_day() {
    use sqlx::Connection;

    let (_root, mut state, _launcher, _prompts) = fixture_with_delivery(vec![], vec![]).await;
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path());
    let mut connection = sqlx::SqliteConnection::connect_with(&options)
        .await
        .unwrap();
    let old_receipt = "INSERT INTO client_view_write_receipts VALUES \
        ('old', 1, 't', 'u', 'c', 1, 'i', 'v', 0, '{}', 1, 1)";
    let count = "SELECT COUNT(*) FROM client_view_write_receipts";
    sqlx::query(old_receipt)
        .execute(&mut connection)
        .await
        .unwrap();
    let mut upkeep = crate::store_upkeep::StoreUpkeep::default();

    upkeep.pass(&state).await;
    let kept: i64 = sqlx::query_scalar(count)
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(kept, 1, "another backend holds the store");

    make_fixture_mutation_authority(&mut state);
    upkeep.pass(&state).await;
    let kept: i64 = sqlx::query_scalar(count)
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(kept, 0, "the next pass goes on");

    sqlx::query(old_receipt)
        .execute(&mut connection)
        .await
        .unwrap();
    upkeep.pass(&state).await;
    let kept: i64 = sqlx::query_scalar(count)
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(kept, 1, "the next trim is a day later");
}

#[tokio::test]
async fn auto_remove_tick_sweeps_opted_in_project_and_records_quiet_history() {
    use dure_git_checkout::auto_remove::{AUTO_REMOVE_MIN_AGE, project_states, update_pref};
    use std::time::{Duration, SystemTime};

    let (root, mut state, _launcher, prompt_deliverer) =
        fixture_with_delivery(vec![], vec![]).await;
    make_fixture_mutation_authority(&mut state);
    let repository = crate::workspace_git::tests::repository().await;
    let repository_root = repository.path().canonicalize().unwrap();
    std::fs::write(repository_root.join(".gitignore"), ".env\n").unwrap();
    let run_git = |dir: &std::path::Path, args: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    };
    run_git(&repository_root, &["add", ".gitignore"]);
    run_git(&repository_root, &["commit", "-m", "ignore env"]);
    register_project(
        &state.projects_catalog_path,
        "app".into(),
        "app".into(),
        repository_root.to_string_lossy().into_owned(),
    )
    .unwrap();

    let make_worktree = |name: &str| {
        let target = repository_root.join(".worktrees").join(name);
        let op = dure_app::OperationIdV1::new(format!("create-{name}")).unwrap();
        let prepared = dure_git_checkout::prepare_git_checkout_creation(
            &repository_root,
            &target,
            &op,
            &dure_app::OperationIdV1::new(format!("owner-{name}")).unwrap(),
        )
        .unwrap();
        run_git(
            &repository_root,
            &["worktree", "add", "-b", name, target.to_str().unwrap()],
        );
        let instance = dure_git_checkout::capture_git_checkout_instance(
            &dure_git_checkout::GitCheckoutCaptureRequestV1 {
                repository_path: repository_root.to_string_lossy().into_owned(),
                checkout_path: target.to_string_lossy().into_owned(),
            },
        )
        .unwrap();
        let registration = dure_app::GitCheckoutRegistrationV1 {
            repository_path: repository_root.to_string_lossy().into_owned(),
            instance,
        };
        let _ = prepared.activate(&registration).unwrap();
        dure_git_checkout::release_git_checkout_registration(
            &registration,
            &op,
            &dure_app::OperationIdV1::new(format!("release-{name}")).unwrap(),
        )
        .unwrap();
        target.canonicalize().unwrap()
    };

    let merged = make_worktree("auto-merged");
    let kept_env = make_worktree("auto-env");
    std::fs::write(kept_env.join(".env"), "KEEP=1\n").unwrap();

    let after_day = SystemTime::now() + AUTO_REMOVE_MIN_AGE + Duration::from_secs(60);
    // Off by default: removes nothing.
    let removed = storage_warning::auto_remove_tick(&state, after_day, 1_700_000_000_000)
        .await
        .unwrap();
    assert_eq!(removed, 0);
    assert!(merged.exists());

    // Turn on for this project in the disposable DURE_HOME.
    update_pref(root.path(), &repository_root, |pref| {
        pref.enabled = true;
        pref.offer_dismissed = true;
    })
    .unwrap();

    let removed = storage_warning::auto_remove_tick(&state, after_day, 1_700_000_000_000)
        .await
        .unwrap();
    assert_eq!(removed, 1);
    assert!(!merged.exists());
    assert!(kept_env.join(".env").exists());
    assert!(
        prompt_deliverer.requests().is_empty(),
        "auto-remove sends no per-worktree notice"
    );
    let repo_str = repository_root.to_string_lossy().into_owned();
    let states = project_states(root.path(), std::slice::from_ref(&repo_str)).unwrap();
    let history = states
        .get(&repo_str)
        .and_then(|entry| entry.last_removed.as_ref())
        .expect("quiet history recorded");
    assert_eq!(history.removed_count, 1);
    assert!(history.freed_bytes > 0);
    assert_eq!(history.removed_at_ms, 1_700_000_000_000);
}
