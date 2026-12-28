use super::*;
use crate::checkout_fixture::{Repository, operation};
use crate::tests::git;
use crate::{claim_git_checkout_registration, release_git_checkout_registration};
use std::fs;

fn scan(repository: &Repository) -> Vec<(String, Option<GitCheckoutReclaimHold>)> {
    scan_reclaimable_checkouts(&repository.root, &[])
        .unwrap()
        .checkouts
        .into_iter()
        .map(|checkout| {
            let name = Path::new(&checkout.instance.canonical_path)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            (name, checkout.hold)
        })
        .collect()
}

fn offered(repository: &Repository, name: &str) -> GitCheckoutReclaimCandidate {
    scan_reclaimable_checkouts(&repository.root, &[])
        .unwrap()
        .checkouts
        .into_iter()
        .find(|checkout| checkout.instance.canonical_path.ends_with(name))
        .expect("the checkout is listed")
}

#[test]
fn only_finished_clean_checkouts_the_product_created_are_offered() {
    let repository = Repository::new();
    repository.finished_checkout("clean");
    let dirty = repository.finished_checkout("dirty");
    fs::write(dirty.join("notes.txt"), "unsaved\n").unwrap();
    let locked = repository.finished_checkout("locked");
    git(
        &repository.root,
        &["worktree", "lock", locked.to_str().unwrap()],
    );
    repository.running_checkout("running");
    let detached = repository.finished_checkout("detached");
    git(&detached, &["switch", "--detach"]);
    let orphaned = repository.finished_checkout("orphaned");
    git(&orphaned, &["switch", "--detach"]);
    fs::write(orphaned.join("tracked.txt"), "only here\n").unwrap();
    git(&orphaned, &["commit", "-am", "only here"]);
    // Made outside the product, and one the product only ever adopted.
    let foreign = repository.path("foreign");
    git(
        &repository.root,
        &[
            "worktree",
            "add",
            "-b",
            "foreign",
            foreign.to_str().unwrap(),
        ],
    );
    let adopted = repository.path("adopted");
    git(
        &repository.root,
        &[
            "worktree",
            "add",
            "-b",
            "adopted",
            adopted.to_str().unwrap(),
        ],
    );
    let adoption = operation("adopted-session");
    let registration = claim_git_checkout_registration(&adopted, &adoption, None)
        .unwrap()
        .unwrap();
    release_git_checkout_registration(&registration, &adoption, &operation("adopted-release"))
        .unwrap();

    let mut scanned = scan(&repository);
    scanned.sort_by(|left, right| left.0.cmp(&right.0));
    assert_eq!(
        scanned,
        vec![
            ("clean".into(), None),
            ("detached".into(), None),
            ("dirty".into(), Some(GitCheckoutReclaimHold::Dirty)),
            ("locked".into(), Some(GitCheckoutReclaimHold::Locked)),
            (
                "orphaned".into(),
                Some(GitCheckoutReclaimHold::DetachedUnreachable)
            ),
            ("running".into(), Some(GitCheckoutReclaimHold::InUse)),
        ]
    );
    let clean = offered(&repository, "clean");
    assert_eq!(clean.branch.as_deref(), Some("clean"));
    assert!(clean.size_bytes.is_some_and(|bytes| bytes > 0));
    assert_eq!(offered(&repository, "dirty").size_bytes, None);
    assert_eq!(offered(&repository, "detached").branch, None);
    // Looking never marks a foreign checkout as the product's.
    let common = PathBuf::from(git(&repository.root, &["rev-parse", "--git-common-dir"]));
    let common = if common.is_absolute() {
        common
    } else {
        repository.root.join(common)
    };
    assert!(
        !common
            .join("worktrees/foreign")
            .join(crate::INSTANCE_TOKEN_FILE)
            .exists()
    );
}

#[test]
fn reclaim_preserves_local_edits_autostashed_by_an_unfinished_merge() {
    let repository = Repository::new();
    let checkout = repository.finished_checkout("merging");
    let candidate = offered(&repository, "merging");
    git(
        &repository.root,
        &["commit", "--allow-empty", "-m", "advance"],
    );
    let tracked = checkout.join("tracked.txt");
    fs::write(&tracked, "local edits\n").unwrap();
    git(
        &checkout,
        &["merge", "--autostash", "--no-ff", "--no-commit", "main"],
    );
    assert_eq!(git(&checkout, &["status", "--porcelain"]), "");
    assert_eq!(fs::read_to_string(&tracked).unwrap(), "base\n");

    assert_eq!(
        reclaim_checkout(&repository.root, &candidate.instance, &[], &[]),
        GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::Dirty,
            ignored_files: None,
        }
    );
    git(&checkout, &["merge", "--abort"]);
    assert_eq!(fs::read_to_string(tracked).unwrap(), "local edits\n");

    git(&checkout, &["restore", "tracked.txt"]);
    git(&checkout, &["branch", "MERGE_AUTOSTASH"]);
    assert_eq!(offered(&repository, "merging").hold, None);
}

#[test]
fn reclaim_preserves_autostashed_edits_at_a_rebase_break() {
    let repository = Repository::new();
    let checkout = repository.finished_checkout("rebasing");
    let candidate = offered(&repository, "rebasing");
    assert_eq!(candidate.hold, None);
    let main_status = || checkout_cleanliness(&repository.root, "").unwrap();
    let before = main_status();
    assert!(matches!(before, CheckoutCleanliness::IgnoredFiles(_)));
    let tracked = checkout.join("tracked.txt");
    fs::write(&tracked, "local edits\n").unwrap();
    git(
        &checkout,
        &[
            "-c",
            "sequence.editor=printf 'break\\n' >>",
            "rebase",
            "--interactive",
            "--autostash",
            "HEAD",
        ],
    );
    assert_eq!(git(&checkout, &["status", "--porcelain"]), "");
    assert_eq!(git(&checkout, &["branch", "--show-current"]), "");
    assert_eq!(
        git(&checkout, &["rev-parse", "HEAD"]),
        git(&repository.root, &["rev-parse", "main"])
    );
    assert_eq!(fs::read_to_string(&tracked).unwrap(), "base\n");

    assert_eq!(
        reclaim_checkout(&repository.root, &candidate.instance, &[], &[]),
        GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::Dirty,
            ignored_files: None,
        }
    );
    assert_eq!(
        main_status(),
        before,
        "the main checkout still has only .worktrees/"
    );
    git(&checkout, &["rebase", "--abort"]);
    assert_eq!(fs::read_to_string(tracked).unwrap(), "local edits\n");
}

#[test]
fn reclaiming_removes_only_what_is_still_safe_and_keeps_branches() {
    let repository = Repository::new();
    let clean = repository.finished_checkout("clean");
    let edited = repository.finished_checkout("edited");
    let resumed = repository.finished_checkout("resumed");
    let offered_clean = offered(&repository, "clean");
    let offered_edited = offered(&repository, "edited");
    let offered_resumed = offered(&repository, "resumed");
    assert!(offered_edited.hold.is_none() && offered_resumed.hold.is_none());

    let outcome = reclaim_checkout(&repository.root, &offered_clean.instance, &[], &[]);
    assert_eq!(
        outcome,
        GitCheckoutReclaimOutcome::Removed {
            freed_bytes: offered_clean.size_bytes.unwrap()
        }
    );
    assert!(!clean.exists());
    assert!(repository.has_branch("clean"), "the branch is kept");

    // Changed after it was offered: every check runs again.
    fs::write(edited.join("tracked.txt"), "edited\n").unwrap();
    assert_eq!(
        reclaim_checkout(&repository.root, &offered_edited.instance, &[], &[]),
        GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::Dirty,
            ignored_files: None,
        }
    );
    assert!(edited.exists());

    let session = operation("resumed-session");
    claim_git_checkout_registration(&resumed, &session, None)
        .unwrap()
        .unwrap();
    assert_eq!(
        reclaim_checkout(&repository.root, &offered_resumed.instance, &[], &[]),
        GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::InUse,
            ignored_files: None,
        }
    );
    assert!(resumed.exists());

    // Gone already: nothing is removed twice.
    assert!(matches!(
        reclaim_checkout(&repository.root, &offered_clean.instance, &[], &[]),
        GitCheckoutReclaimOutcome::Failed { code, .. } if code == "worktree_identity_changed"
    ));
}

#[test]
fn reclaim_keeps_the_whole_checkout_when_a_directory_cannot_be_read() {
    use std::os::unix::fs::PermissionsExt;

    let repository = Repository::new();
    let checkout = repository.finished_checkout("unreadable");
    let candidate = offered(&repository, "unreadable");
    assert_eq!(candidate.hold, None);

    fs::write(checkout.join(".gitignore"), "target/\n").unwrap();
    git(&checkout, &["add", ".gitignore"]);
    git(&checkout, &["commit", "-m", "ignore build output"]);
    let nested = checkout.join("target/private");
    fs::create_dir_all(&nested).unwrap();
    git(&nested, &["init", "-b", "main"]);
    let permissions = fs::metadata(&nested).unwrap().permissions();
    fs::set_permissions(&nested, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&nested).is_ok() {
        // Privileged test runners can still read a mode-000 directory.
        fs::set_permissions(&nested, permissions).unwrap();
        return;
    }
    let scanned = offered(&repository, "unreadable");
    let outcome = reclaim_checkout(&repository.root, &candidate.instance, &[], &[]);
    fs::set_permissions(&nested, permissions).unwrap();

    assert!(
        checkout.join("tracked.txt").exists(),
        "a partial removal lost a tracked file: {outcome:?}"
    );
    assert_eq!(scanned.hold, Some(GitCheckoutReclaimHold::Unavailable));
    assert_eq!(scanned.size_bytes, None);
    assert_eq!(
        outcome,
        GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::Unavailable,
            ignored_files: None,
        }
    );
    assert!(nested.join(".git").is_dir());
}

#[test]
fn a_worktree_holding_another_checkout_or_a_project_is_kept() {
    let repository = Repository::new();
    let outer = repository.finished_checkout("outer");
    // A live agent's worktree inside it, with work not yet committed. Git
    // status in `outer` doesn't see it, so only the listing can.
    fs::create_dir(outer.join(".worktrees")).unwrap();
    let nested = repository.running_checkout_at(outer.join(".worktrees/nested"), "nested");
    fs::write(nested.join("unsaved.txt"), "work in progress\n").unwrap();
    // Another repository cloned inside it, which nothing lists.
    let hosting = repository.finished_checkout("hosting");
    let clone = hosting.join(".worktrees/clone");
    fs::create_dir_all(&clone).unwrap();
    git(&clone, &["init", "-b", "main"]);
    fs::write(clone.join("only-copy.txt"), "work\n").unwrap();
    let registered = repository.finished_checkout("registered");
    let containing = repository.finished_checkout("containing");
    fs::create_dir(containing.join("tools")).unwrap();
    let protected = [registered.clone(), containing.join("tools")];

    let held = |name: &str| {
        scan_reclaimable_checkouts(&repository.root, &protected)
            .unwrap()
            .checkouts
            .into_iter()
            .find(|checkout| checkout.instance.canonical_path.ends_with(name))
            .unwrap()
            .hold
    };
    for name in ["outer", "hosting", "registered", "containing"] {
        assert_eq!(
            held(name),
            Some(GitCheckoutReclaimHold::ContainsCheckout),
            "{name}"
        );
    }
    // Removal checks again, whatever the caller was offered, even when passed
    // the exact ignored-files digest of each folder containing a nested repo.
    let offered_outer = offered(&repository, "outer");
    let offered_hosting = offered(&repository, "hosting");
    let offered_registered = offered(&repository, "registered");
    let digest_for = |path: &Path, instance: &GitCheckoutInstanceV1| {
        match crate::git_process::checkout_cleanliness(path, &instance.instance_token).unwrap() {
            crate::git_process::CheckoutCleanliness::IgnoredFiles(ignored) => vec![ignored.digest],
            other => panic!("expected ignored .worktrees/ in {path:?}, got {other:?}"),
        }
    };
    let outer_digest = digest_for(&outer, &offered_outer.instance);
    let hosting_digest = digest_for(&hosting, &offered_hosting.instance);
    assert_eq!(
        reclaim_checkout(
            &repository.root,
            &offered_outer.instance,
            &[],
            &outer_digest
        ),
        GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::ContainsCheckout,
            ignored_files: None,
        }
    );
    assert!(nested.join("unsaved.txt").exists());
    assert_eq!(
        reclaim_checkout(
            &repository.root,
            &offered_hosting.instance,
            &[],
            &hosting_digest,
        ),
        GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::ContainsCheckout,
            ignored_files: None,
        }
    );
    assert!(clone.join("only-copy.txt").exists());
    assert_eq!(
        reclaim_checkout(
            &repository.root,
            &offered_registered.instance,
            &protected,
            &hosting_digest,
        ),
        GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::ContainsCheckout,
            ignored_files: None,
        }
    );
    assert!(registered.exists());
}

#[test]
fn non_regenerable_ignored_files_hold_the_worktree_until_opted_in() {
    let repository = Repository::new();
    fs::write(
        repository.root.join(".gitignore"),
        ".env\n.env.local\noutput/\n*.log\nnode_modules/\ntarget/\n",
    )
    .unwrap();
    git(&repository.root, &["add", ".gitignore"]);
    git(&repository.root, &["commit", "-m", "ignore rules"]);

    let kept_wt = repository.finished_checkout("kept-ignored");
    fs::write(kept_wt.join(".env"), "SECRET=1\n").unwrap();
    fs::create_dir_all(kept_wt.join("output")).unwrap();
    fs::write(kept_wt.join("output/shot.png"), "png\n").unwrap();
    fs::write(kept_wt.join("a.log"), "log\n").unwrap();
    fs::write(kept_wt.join("b.log"), "log\n").unwrap();

    // A detached unreachable checkout with ignored files keeps DetachedUnreachable (never IgnoredFiles).
    let orphaned = repository.finished_checkout("orphaned-ignored");
    git(&orphaned, &["switch", "--detach"]);
    fs::write(orphaned.join("tracked.txt"), "only here\n").unwrap();
    git(&orphaned, &["commit", "-am", "only here"]);
    fs::write(orphaned.join(".env"), "SECRET=2\n").unwrap();

    // A nested repo inside a regenerable target/ folder still reads as ContainsCheckout.
    let nested_in_target = repository.finished_checkout("nested-in-target");
    let clone = nested_in_target.join("target/nested");
    fs::create_dir_all(&clone).unwrap();
    git(&clone, &["init", "-b", "main"]);

    let kept_candidate = offered(&repository, "kept-ignored");
    assert_eq!(
        kept_candidate.hold,
        Some(GitCheckoutReclaimHold::IgnoredFiles)
    );
    assert!(kept_candidate.size_bytes.is_some_and(|bytes| bytes > 0));
    let shown = kept_candidate
        .ignored_files
        .as_ref()
        .expect("ignored_files details present");
    assert_eq!(shown.entries, vec![".env", "a.log"]);
    assert_eq!(shown.more, 2);
    assert_eq!(shown.digest.len(), 64);
    assert_eq!(
        offered(&repository, "orphaned-ignored").hold,
        Some(GitCheckoutReclaimHold::DetachedUnreachable)
    );
    assert_eq!(
        offered(&repository, "nested-in-target").hold,
        Some(GitCheckoutReclaimHold::ContainsCheckout)
    );

    // Plain reclaim (no digest) keeps it and reports its ignored files.
    assert_eq!(
        reclaim_checkout(&repository.root, &kept_candidate.instance, &[], &[]),
        GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::IgnoredFiles,
            ignored_files: kept_candidate.ignored_files.clone(),
        }
    );
    assert!(kept_wt.join(".env").exists());

    // If another ignored file appears after the scan, the old digest no longer
    // authorizes removal: the worktree stays and reports its new names.
    fs::write(kept_wt.join(".env.local"), "EXTRA=1\n").unwrap();
    let stale_outcome = reclaim_checkout(
        &repository.root,
        &kept_candidate.instance,
        &[],
        std::slice::from_ref(&shown.digest),
    );
    let GitCheckoutReclaimOutcome::Kept {
        hold: GitCheckoutReclaimHold::IgnoredFiles,
        ignored_files: Some(updated),
    } = stale_outcome
    else {
        panic!("stale digest must keep the worktree: {stale_outcome:?}");
    };
    assert_eq!(updated.entries, vec![".env", ".env.local"]);
    assert_eq!(updated.more, 3);
    assert_ne!(updated.digest, shown.digest);
    assert!(kept_wt.join(".env.local").exists());

    // Opt-in reclaim with the current digest removes it and keeps the branch.
    let updated_candidate = offered(&repository, "kept-ignored");
    assert_eq!(
        reclaim_checkout(
            &repository.root,
            &updated_candidate.instance,
            &[],
            std::slice::from_ref(&updated.digest),
        ),
        GitCheckoutReclaimOutcome::Removed {
            freed_bytes: updated_candidate.size_bytes.unwrap(),
        }
    );
    assert!(!kept_wt.exists());
    assert!(repository.has_branch("kept-ignored"));

    // Opt-in reclaim never overrides DetachedUnreachable or ContainsCheckout.
    assert_eq!(
        reclaim_checkout(
            &repository.root,
            &offered(&repository, "orphaned-ignored").instance,
            &[],
            std::slice::from_ref(&updated.digest),
        ),
        GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::DetachedUnreachable,
            ignored_files: None,
        }
    );
    assert_eq!(
        reclaim_checkout(
            &repository.root,
            &offered(&repository, "nested-in-target").instance,
            &[],
            std::slice::from_ref(&updated.digest),
        ),
        GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::ContainsCheckout,
            ignored_files: None,
        }
    );
}

#[test]
fn ignored_digest_is_bound_to_its_worktree() {
    let repository = Repository::new();
    fs::write(repository.root.join(".gitignore"), ".env\noutput/\n").unwrap();
    git(&repository.root, &["add", ".gitignore"]);
    git(&repository.root, &["commit", "-m", "ignore rules"]);

    // 1. Scan shows A with `.env`, and B with `.env` and `output/`.
    let wt_a = repository.finished_checkout("wt-a");
    fs::write(wt_a.join(".env"), "A=1\n").unwrap();
    let wt_b = repository.finished_checkout("wt-b");
    fs::write(wt_b.join(".env"), "B=1\n").unwrap();
    fs::create_dir_all(wt_b.join("output")).unwrap();
    fs::write(wt_b.join("output/report.txt"), "b\n").unwrap();

    let candidate_a = offered(&repository, "wt-a");
    let candidate_b = offered(&repository, "wt-b");
    let digest_a = candidate_a
        .ignored_files
        .as_ref()
        .expect("A ignored files")
        .digest
        .clone();
    let digest_b = candidate_b
        .ignored_files
        .as_ref()
        .expect("B ignored files")
        .digest
        .clone();

    // 2. Meanwhile `output/` appears in A as well, matching B's names.
    fs::create_dir_all(wt_a.join("output")).unwrap();
    fs::write(wt_a.join("output/new.txt"), "unseen\n").unwrap();

    // 3. Passing both shown digests keeps A (with its new names) and removes B.
    let shown_digests = [digest_a, digest_b];
    let outcome_a = reclaim_checkout(&repository.root, &candidate_a.instance, &[], &shown_digests);
    let GitCheckoutReclaimOutcome::Kept {
        hold: GitCheckoutReclaimHold::IgnoredFiles,
        ignored_files: Some(updated_a),
    } = outcome_a
    else {
        panic!("B's digest must not authorize A: {outcome_a:?}");
    };
    assert_eq!(updated_a.entries, vec![".env", "output/"]);
    assert_eq!(updated_a.more, 0);
    assert!(wt_a.join("output/new.txt").exists());

    let outcome_b = reclaim_checkout(&repository.root, &candidate_b.instance, &[], &shown_digests);
    assert_eq!(
        outcome_b,
        GitCheckoutReclaimOutcome::Removed {
            freed_bytes: candidate_b.size_bytes.unwrap(),
        }
    );
    assert!(!wt_b.exists());
    assert!(repository.has_branch("wt-b"));
}

/// The desktop parses exactly these shapes (src/lib/scm/worktrees/worktreeReclaim.ts).
#[test]
fn outcomes_and_holds_keep_their_wire_names() {
    let json = |value: &GitCheckoutReclaimOutcome| serde_json::to_value(value).unwrap();
    assert_eq!(
        json(&GitCheckoutReclaimOutcome::Removed { freed_bytes: 7 }),
        serde_json::json!({ "outcome": "removed", "freedBytes": 7 })
    );
    assert_eq!(
        json(&GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::DetachedUnreachable,
            ignored_files: None,
        }),
        serde_json::json!({ "outcome": "kept", "hold": "detached_unreachable" })
    );
    assert_eq!(
        json(&GitCheckoutReclaimOutcome::Kept {
            hold: GitCheckoutReclaimHold::IgnoredFiles,
            ignored_files: Some(GitCheckoutIgnoredFiles {
                entries: vec![".env".into(), "output/".into()],
                more: 2,
                digest: "a".repeat(64),
            }),
        }),
        serde_json::json!({
            "outcome": "kept",
            "hold": "ignored_files",
            "ignoredFiles": { "entries": [".env", "output/"], "more": 2, "digest": "a".repeat(64) }
        })
    );
    assert_eq!(
        json(&GitCheckoutReclaimOutcome::Failed {
            code: "worktree_git_failed".into(),
            message: "git failed".into()
        }),
        serde_json::json!({
            "outcome": "failed",
            "code": "worktree_git_failed",
            "message": "git failed"
        })
    );
    let repository = Repository::new();
    repository.finished_checkout("wire");
    let scan =
        serde_json::to_value(scan_reclaimable_checkouts(&repository.root, &[]).unwrap()).unwrap();
    let checkout = &scan["checkouts"][0];
    assert!(scan["repositoryPath"].is_string());
    assert_eq!(checkout["branch"], "wire");
    assert_eq!(checkout["hold"], serde_json::Value::Null);
    assert!(checkout["sizeBytes"].is_u64());
    assert!(checkout["instance"]["instanceToken"].is_string());
}
