use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use dure_app_protocol::{GitCheckoutRegistrationV1, OperationIdV1};

use super::*;
use crate::{
    capture_git_checkout_instance, prepare_git_checkout_creation,
    release_git_checkout_registration, scrub_git_environment,
};

fn git(repository: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    scrub_git_environment(&mut command);
    let output = command
        .arg("-C")
        .arg(repository)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

struct TestRepo {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl TestRepo {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        git(&root, &["config", "user.name", "Dure Test"]);
        git(&root, &["config", "user.email", "test@example.com"]);
        fs::write(root.join("README.md"), "hello\n").unwrap();
        fs::write(root.join(".gitignore"), ".env\nnode_modules/\n").unwrap();
        git(&root, &["add", "README.md", ".gitignore"]);
        git(&root, &["commit", "-m", "initial"]);
        Self {
            _dir: dir,
            root: root.canonicalize().unwrap(),
        }
    }

    fn created_worktree(&self, name: &str, release: bool) -> PathBuf {
        let target = self.root.join(".worktrees").join(name);
        let op = OperationIdV1::new(format!("create-{name}")).unwrap();
        let prepared = prepare_git_checkout_creation(
            &self.root,
            &target,
            &op,
            &OperationIdV1::new(format!("owner-{name}")).unwrap(),
        )
        .unwrap();
        git(
            &self.root,
            &["worktree", "add", "-b", name, target.to_str().unwrap()],
        );
        let instance = capture_git_checkout_instance(&crate::GitCheckoutCaptureRequestV1 {
            repository_path: self.root.to_string_lossy().into_owned(),
            checkout_path: target.to_string_lossy().into_owned(),
        })
        .unwrap();
        let registration = GitCheckoutRegistrationV1 {
            repository_path: self.root.to_string_lossy().into_owned(),
            instance,
        };
        let _ = prepared.activate(&registration).unwrap();
        if release {
            release_git_checkout_registration(
                &registration,
                &op,
                &OperationIdV1::new(format!("release-{name}")).unwrap(),
            )
            .unwrap();
        }
        target.canonicalize().unwrap()
    }

    fn has_branch(&self, name: &str) -> bool {
        let mut command = Command::new("git");
        scrub_git_environment(&mut command);
        command
            .arg("-C")
            .arg(&self.root)
            .args([
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{name}"),
            ])
            .status()
            .unwrap()
            .success()
    }
}

#[test]
fn prefs_and_history_fail_closed_and_round_trip_in_disposable_home() {
    let home = tempfile::tempdir().unwrap();
    let repo = TestRepo::new();
    let repo_str = repo.root.to_string_lossy().into_owned();

    // Off by default.
    let initial = project_states(home.path(), std::slice::from_ref(&repo_str)).unwrap();
    assert_eq!(
        initial.get(&repo_str),
        Some(&WorktreeAutoRemoveProjectState::default())
    );

    // A linked worktree shares the exact same repository_key as main.
    let linked = repo.created_worktree("shared-key", true);
    assert_eq!(repository_key(&repo.root), repository_key(&linked));

    // Dismissing the offer keeps enabled = false.
    let dismissed =
        update_pref(home.path(), &repo.root, |pref| pref.offer_dismissed = true).unwrap();
    assert!(!dismissed.enabled);
    assert!(dismissed.offer_dismissed);

    // Turning it on persists enabled = true and reads back with history.
    let enabled = update_pref(home.path(), &repo.root, |pref| {
        pref.enabled = true;
        pref.offer_dismissed = true;
    })
    .unwrap();
    assert!(enabled.enabled);
    assert!(enabled.offer_dismissed);

    let key = repository_key(&repo.root).unwrap();
    record_history(
        home.path(),
        &key,
        WorktreeAutoRemoveOutcome {
            removed_count: 3,
            freed_bytes: 42_000,
        },
        1_700_000_000_000,
    )
    .unwrap();
    let joined = project_states(home.path(), std::slice::from_ref(&repo_str)).unwrap();
    assert_eq!(
        joined.get(&repo_str).unwrap().last_removed,
        Some(WorktreeAutoRemoveHistory {
            removed_count: 3,
            freed_bytes: 42_000,
            removed_at_ms: 1_700_000_000_000,
        })
    );

    // Corrupt or symlinked prefs fail closed on read AND refuse to overwrite on write.
    let corrupt_bytes = b"{not json";
    fs::write(home.path().join(PREFS_FILE), corrupt_bytes).unwrap();
    assert!(read_prefs(home.path()).is_empty());
    assert_eq!(
        update_pref(home.path(), &repo.root, |pref| pref.enabled = true)
            .unwrap_err()
            .code,
        "worktree_auto_remove_corrupt"
    );
    assert_eq!(
        fs::read(home.path().join(PREFS_FILE)).unwrap(),
        corrupt_bytes,
        "update_pref must never wipe an unreadable or corrupt prefs file"
    );
    let target = home.path().join("other.json");
    fs::write(&target, "{\"schemaVersion\":1,\"projects\":{}}\n").unwrap();
    fs::remove_file(home.path().join(PREFS_FILE)).unwrap();
    std::os::unix::fs::symlink(&target, home.path().join(PREFS_FILE)).unwrap();
    assert!(read_prefs(home.path()).is_empty());
    assert!(update_pref(home.path(), &repo.root, |pref| pref.enabled = true).is_err());
}

#[test]
fn packed_authority_ref_still_enforces_24_hour_idle_window() {
    let repo = TestRepo::new();
    let merged = repo.created_worktree("packed-ref-wt", true);
    // Pack all refs so the loose refs/dure/checkout-use/v1/<digest> file is deleted.
    git(&repo.root, &["pack-refs", "--all"]);
    assert!(repo.root.join(".git/packed-refs").exists());

    // Before 24 hours: still kept even though the loose authority ref was packed.
    let before_day = SystemTime::now() + Duration::from_secs(23 * 60 * 60);
    let early = auto_remove_repository_worktrees(
        &repo.root,
        &[],
        before_day,
        AUTO_REMOVE_MIN_AGE,
        16,
        || false,
    )
    .unwrap();
    assert_eq!(early.removed_count, 0);
    assert!(merged.exists());

    // After 24 hours: removed cleanly, branch kept.
    let after_day = SystemTime::now() + AUTO_REMOVE_MIN_AGE + Duration::from_secs(60);
    let outcome = auto_remove_repository_worktrees(
        &repo.root,
        &[],
        after_day,
        AUTO_REMOVE_MIN_AGE,
        16,
        || false,
    )
    .unwrap();
    assert_eq!(outcome.removed_count, 1);
    assert!(!merged.exists());
    assert!(repo.has_branch("packed-ref-wt"));
}

#[test]
fn auto_remove_respects_merge_age_claims_and_ignored_files() {
    let repo = TestRepo::new();

    // 1. Plain merged worktree.
    let merged = repo.created_worktree("merged-wt", true);
    fs::write(merged.join("merged.txt"), "done\n").unwrap();
    git(&merged, &["add", "merged.txt"]);
    git(&merged, &["commit", "-m", "merged work"]);
    git(&repo.root, &["merge", "--ff-only", "merged-wt"]);

    // 2. Squash-merged worktree.
    let squashed = repo.created_worktree("squashed-wt", true);
    fs::write(squashed.join("squashed.txt"), "squash\n").unwrap();
    git(&squashed, &["add", "squashed.txt"]);
    git(&squashed, &["commit", "-m", "squash work"]);
    fs::write(repo.root.join("squashed.txt"), "squash\n").unwrap();
    git(&repo.root, &["add", "squashed.txt"]);
    git(&repo.root, &["commit", "-m", "squash commit on main"]);

    // 3. Unmerged worktree (must stay even after 24h).
    let unmerged = repo.created_worktree("unmerged-wt", true);
    fs::write(unmerged.join("wip.txt"), "wip\n").unwrap();
    git(&unmerged, &["add", "wip.txt"]);
    git(&unmerged, &["commit", "-m", "unmerged work"]);

    // 4. Merged worktree with non-regenerable ignored file (must stay).
    let with_env = repo.created_worktree("env-wt", true);
    fs::write(with_env.join(".env"), "SECRET=1\n").unwrap();

    // 5. Merged worktree still held by an active claim (live or kept stopped agent: must stay).
    let claimed = repo.created_worktree("claimed-wt", false);

    // 6. Merged worktree with uncommitted changes (must stay).
    let dirty = repo.created_worktree("dirty-wt", true);
    fs::write(dirty.join("untracked.txt"), "edit\n").unwrap();

    // Before 24 hours have passed: nothing goes.
    let before_day = SystemTime::now() + Duration::from_secs(23 * 60 * 60);
    let early = auto_remove_repository_worktrees(
        &repo.root,
        &[],
        before_day,
        AUTO_REMOVE_MIN_AGE,
        16,
        || false,
    )
    .unwrap();
    assert_eq!(early.removed_count, 0);
    assert!(merged.exists());
    assert!(squashed.exists());

    // After 24 hours: only merged + squash-merged go; branches stay; all others stay.
    let after_day = SystemTime::now() + AUTO_REMOVE_MIN_AGE + Duration::from_secs(60);
    let outcome = auto_remove_repository_worktrees(
        &repo.root,
        &[],
        after_day,
        AUTO_REMOVE_MIN_AGE,
        16,
        || false,
    )
    .unwrap();
    assert_eq!(outcome.removed_count, 2);
    assert!(outcome.freed_bytes > 0);
    assert!(!merged.exists());
    assert!(!squashed.exists());
    assert!(repo.has_branch("merged-wt"));
    assert!(repo.has_branch("squashed-wt"));
    assert!(unmerged.exists());
    assert!(with_env.join(".env").exists());
    assert!(claimed.exists());
    assert!(dirty.join("untracked.txt").exists());
}
