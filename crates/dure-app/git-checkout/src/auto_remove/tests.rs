use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dure_app_protocol::{GitCheckoutRegistrationV1, OperationIdV1};

use super::*;
use crate::{
    capture_git_checkout_instance, prepare_git_checkout_creation,
    release_git_checkout_registration, scrub_git_environment,
};

const TWENTY_FIVE_HOURS: Duration = Duration::from_secs(25 * 60 * 60);

fn set_mtime(path: &Path, time: SystemTime) {
    let duration = time.duration_since(UNIX_EPOCH).unwrap();
    let ts = libc::timespec {
        tv_sec: duration.as_secs() as libc::time_t,
        tv_nsec: duration.subsec_nanos() as libc::c_long,
    };
    let times = [ts, ts];
    let c_path = CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: `c_path` is NUL-terminated and `times` points to two valid timespecs.
    let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c_path.as_ptr(), times.as_ptr(), 0) };
    assert_eq!(
        rc,
        0,
        "utimensat({}) failed: {}",
        path.display(),
        std::io::Error::last_os_error()
    );
}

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

    fn created_worktree(&self, name: &str, release: bool) -> (PathBuf, GitCheckoutInstanceV1) {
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
            instance: instance.clone(),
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
        (target.canonicalize().unwrap(), instance)
    }

    /// Sets the worktree's observed activity timestamps (authority ref or
    /// `packed-refs`, `HEAD`, `logs/HEAD`, and checkout root) back by `age`,
    /// intentionally leaving the Git admin folder and `index` fresh.
    fn age_worktree(&self, instance: &GitCheckoutInstanceV1, age: Duration) {
        let when = SystemTime::now() - age;
        let ref_path = authority_ref_path(&self.root, instance).unwrap();
        if ref_path.exists() {
            set_mtime(&ref_path, when);
        } else {
            let packed = Path::new(&instance.git_common_dir).join("packed-refs");
            if packed.exists() {
                set_mtime(&packed, when);
            }
        }
        let git_dir = Path::new(&instance.git_dir);
        set_mtime(&git_dir.join("HEAD"), when);
        let reflog = git_dir.join("logs").join("HEAD");
        if reflog.exists() {
            set_mtime(&reflog, when);
        }
        set_mtime(Path::new(&instance.canonical_path), when);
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
    let (linked, _) = repo.created_worktree("shared-key", true);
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
fn real_clock_removes_25_hour_old_worktree_with_fresh_admin_dir_and_index() {
    let repo = TestRepo::new();
    let (merged, instance) = repo.created_worktree("real-clock-wt", true);
    repo.age_worktree(&instance, TWENTY_FIVE_HOURS);

    // Touch the Git admin folder and index right now to prove they do not
    // look like user activity, while the permit write during admit() also does
    // not reset the 24-hour clock against SystemTime::now().
    let git_dir = Path::new(&instance.git_dir);
    set_mtime(git_dir, SystemTime::now());
    let index = git_dir.join("index");
    if index.exists() {
        set_mtime(&index, SystemTime::now());
    }

    let mut cursor = None;
    let outcome = auto_remove_repository_worktrees(
        &repo.root,
        &[],
        SystemTime::now(),
        AUTO_REMOVE_MIN_AGE,
        16,
        &mut cursor,
        || false,
    )
    .unwrap();
    assert_eq!(outcome.removed_count, 1);
    assert!(outcome.freed_bytes > 0);
    assert!(
        !merged.exists(),
        "worktree must be removed under real clock"
    );
    assert!(repo.has_branch("real-clock-wt"));
    assert_eq!(cursor, None);
}

#[test]
fn packed_authority_ref_still_enforces_24_hour_idle_window() {
    let repo = TestRepo::new();
    let (merged, instance) = repo.created_worktree("packed-ref-wt", true);
    // Pack all refs so the loose refs/dure/checkout-use/v1/<digest> file is deleted.
    git(&repo.root, &["pack-refs", "--all"]);
    assert!(repo.root.join(".git/packed-refs").exists());

    // Fresh packed-refs: kept under the real clock.
    let mut cursor = None;
    let early = auto_remove_repository_worktrees(
        &repo.root,
        &[],
        SystemTime::now(),
        AUTO_REMOVE_MIN_AGE,
        16,
        &mut cursor,
        || false,
    )
    .unwrap();
    assert_eq!(early.removed_count, 0);
    assert!(merged.exists());

    // Set packed-refs and worktree files back by 25 hours: removed under the real clock.
    repo.age_worktree(&instance, TWENTY_FIVE_HOURS);
    let outcome = auto_remove_repository_worktrees(
        &repo.root,
        &[],
        SystemTime::now(),
        AUTO_REMOVE_MIN_AGE,
        16,
        &mut cursor,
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

    // 1. Plain merged worktree (25h old -> removed).
    let (merged, merged_inst) = repo.created_worktree("merged-wt", true);
    fs::write(merged.join("merged.txt"), "done\n").unwrap();
    git(&merged, &["add", "merged.txt"]);
    git(&merged, &["commit", "-m", "merged work"]);
    git(&repo.root, &["merge", "--ff-only", "merged-wt"]);
    repo.age_worktree(&merged_inst, TWENTY_FIVE_HOURS);

    // 2. Squash-merged worktree (25h old -> removed).
    let (squashed, squashed_inst) = repo.created_worktree("squashed-wt", true);
    fs::write(squashed.join("squashed.txt"), "squash\n").unwrap();
    git(&squashed, &["add", "squashed.txt"]);
    git(&squashed, &["commit", "-m", "squash work"]);
    fs::write(repo.root.join("squashed.txt"), "squash\n").unwrap();
    git(&repo.root, &["add", "squashed.txt"]);
    git(&repo.root, &["commit", "-m", "squash commit on main"]);
    repo.age_worktree(&squashed_inst, TWENTY_FIVE_HOURS);

    // 3. Freshly created merged worktree (< 24h -> must stay).
    let (young, _) = repo.created_worktree("young-wt", true);

    // 4. Unmerged worktree (25h old -> must stay).
    let (unmerged, unmerged_inst) = repo.created_worktree("unmerged-wt", true);
    fs::write(unmerged.join("wip.txt"), "wip\n").unwrap();
    git(&unmerged, &["add", "wip.txt"]);
    git(&unmerged, &["commit", "-m", "unmerged work"]);
    repo.age_worktree(&unmerged_inst, TWENTY_FIVE_HOURS);

    // 5. Merged worktree with non-regenerable ignored file (25h old -> must stay).
    let (with_env, env_inst) = repo.created_worktree("env-wt", true);
    fs::write(with_env.join(".env"), "SECRET=1\n").unwrap();
    repo.age_worktree(&env_inst, TWENTY_FIVE_HOURS);

    // 6. Merged worktree still held by an active claim (25h old -> must stay).
    let (claimed, claimed_inst) = repo.created_worktree("claimed-wt", false);
    repo.age_worktree(&claimed_inst, TWENTY_FIVE_HOURS);

    // 7. Merged worktree with uncommitted changes (25h old -> must stay).
    let (dirty, dirty_inst) = repo.created_worktree("dirty-wt", true);
    fs::write(dirty.join("untracked.txt"), "edit\n").unwrap();
    repo.age_worktree(&dirty_inst, TWENTY_FIVE_HOURS);

    let mut cursor = None;
    let outcome = auto_remove_repository_worktrees(
        &repo.root,
        &[],
        SystemTime::now(),
        AUTO_REMOVE_MIN_AGE,
        16,
        &mut cursor,
        || false,
    )
    .unwrap();
    assert_eq!(outcome.removed_count, 2);
    assert!(outcome.freed_bytes > 0);
    assert!(!merged.exists());
    assert!(!squashed.exists());
    assert!(repo.has_branch("merged-wt"));
    assert!(repo.has_branch("squashed-wt"));
    assert!(young.exists());
    assert!(unmerged.exists());
    assert!(with_env.join(".env").exists());
    assert!(claimed.exists());
    assert!(dirty.join("untracked.txt").exists());
}

#[test]
fn budget_stop_resumes_from_cursor_on_next_pass() {
    let repo = TestRepo::new();
    // Two young worktrees sort ahead of five 25h-old merged worktrees.
    let (young_a, _) = repo.created_worktree("wt-0a-young", true);
    let (young_b, _) = repo.created_worktree("wt-0b-young", true);
    let mut old_paths = Vec::new();
    for index in 1..=5 {
        let (path, instance) = repo.created_worktree(&format!("wt-{index}-old"), true);
        repo.age_worktree(&instance, TWENTY_FIVE_HOURS);
        old_paths.push(path);
    }

    let mut cursor = None;
    // Pass 1: entry check (0) + wt-0a (1) + wt-0b (2) + wt-1 (3); stops before wt-2 (4).
    let pass1_checks = AtomicUsize::new(0);
    let pass1 = auto_remove_repository_worktrees(
        &repo.root,
        &[],
        SystemTime::now(),
        AUTO_REMOVE_MIN_AGE,
        16,
        &mut cursor,
        || pass1_checks.fetch_add(1, Ordering::Relaxed) >= 4,
    )
    .unwrap();
    assert_eq!(pass1.removed_count, 1);
    assert!(!old_paths[0].exists());
    assert!(old_paths[1].exists());
    assert!(
        cursor.is_some(),
        "incomplete pass must keep a resume cursor"
    );

    // Pass 2: resumes right after wt-1 -> checks wt-2 (1) and wt-3 (2); stops before wt-4 (3).
    let pass2_checks = AtomicUsize::new(0);
    let pass2 = auto_remove_repository_worktrees(
        &repo.root,
        &[],
        SystemTime::now(),
        AUTO_REMOVE_MIN_AGE,
        16,
        &mut cursor,
        || pass2_checks.fetch_add(1, Ordering::Relaxed) >= 3,
    )
    .unwrap();
    assert_eq!(pass2.removed_count, 2);
    assert!(!old_paths[1].exists());
    assert!(!old_paths[2].exists());
    assert!(old_paths[3].exists());
    assert!(cursor.is_some());

    // Pass 3: finishes wt-4 and wt-5, wraps through young worktrees, clears cursor.
    let pass3 = auto_remove_repository_worktrees(
        &repo.root,
        &[],
        SystemTime::now(),
        AUTO_REMOVE_MIN_AGE,
        16,
        &mut cursor,
        || false,
    )
    .unwrap();
    assert_eq!(pass3.removed_count, 2);
    for path in &old_paths {
        assert!(!path.exists(), "{} should be removed", path.display());
    }
    assert!(young_a.exists());
    assert!(young_b.exists());
    assert_eq!(cursor, None, "completed pass resets the resume cursor");
}
