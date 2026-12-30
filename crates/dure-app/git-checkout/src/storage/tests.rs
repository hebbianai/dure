use super::*;
use crate::GitCheckoutReclaimHold;
use crate::checkout_fixture::Repository;
use crate::tests::git;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};

fn build_output(checkout: &Path, bytes: usize) {
    fs::create_dir_all(checkout.join("target/debug")).unwrap();
    fs::write(checkout.join("target/debug/artifact"), vec![1_u8; bytes]).unwrap();
}

#[test]
fn a_flat_build_directory_can_be_stopped_between_entries() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("target");
    fs::create_dir(&target).unwrap();
    for index in 0..600 {
        fs::write(target.join(index.to_string()), [1; 4096]).unwrap();
    }
    let calls = AtomicUsize::new(0);
    // The root and target each start. The next check must be inside target.
    let Err(partial) = measure(root.path(), Measure::Everything, || {
        calls.fetch_add(1, Ordering::Relaxed) >= 2
    }) else {
        panic!("walk finished without checking for cancellation inside target");
    };
    assert!(partial.build_output_bytes > 0);
    assert!(partial.build_output_bytes < 600 * 4096);
}

fn inspect(repository: &Repository) -> GitCheckoutStorage {
    inspect_checkout_storage(&repository.root, &[]).unwrap()
}

#[test]
fn expired_scan_budgets_do_not_start_git_or_classify_worktrees() {
    use std::time::{Duration, Instant};
    let repository = Repository::new();
    repository.finished_checkout("finished");
    let listing = list_checkouts(&repository.root, &[]).unwrap();
    let start = Instant::now();
    let scan = GitCheckoutScan::new(Some(start), &|| false);
    let error = scan.list_checkouts(&repository.root, &[]).err().unwrap();
    assert_eq!(error.code, "worktree_scan_stopped");
    let (storage, claims) = listing.measure_for_inspection(scan, true).unwrap();
    assert!(storage.checkouts.is_empty());
    assert!(claims.is_empty());
    assert_eq!(storage.unmeasured.len(), 2);
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn failed_claims_read_returns_an_error_instead_of_an_empty_or_unmeasured_list() {
    use std::time::Instant;
    let repository = Repository::new();
    repository.finished_checkout("finished");
    let broken_ref = repository
        .root
        .join(".git/refs/dure/checkout-use/v1/broken");
    fs::create_dir_all(broken_ref.parent().unwrap()).unwrap();
    fs::write(&broken_ref, "1111111111111111111111111111111111111111\n").unwrap();

    let inspect_err = inspect_checkout_storage(&repository.root, &[]).unwrap_err();
    assert_ne!(inspect_err.code, "worktree_scan_stopped");

    let scan_err = crate::scan_reclaimable_checkouts(&repository.root, &[]).unwrap_err();
    assert_ne!(scan_err.code, "worktree_scan_stopped");

    let listing = list_checkouts(&repository.root, &[]).unwrap();
    let bounded_err = listing
        .measure_for_inspection(GitCheckoutScan::UNLIMITED, true)
        .unwrap_err();
    assert_ne!(bounded_err.code, "worktree_scan_stopped");

    // An already-expired scan still stops cleanly into `unmeasured` without
    // reporting a broken read.
    let expired = GitCheckoutScan::new(Some(Instant::now()), &|| false);
    let (storage, claims) = listing.measure_for_inspection(expired, true).unwrap();
    assert!(storage.checkouts.is_empty());
    assert!(claims.is_empty());
    assert_eq!(storage.unmeasured.len(), 2);
}

#[test]
fn cancellation_during_git_status_leaves_the_interrupted_worktree_unchecked() {
    let repository = Repository::new();
    repository.finished_checkout("fast");
    repository.finished_checkout("slow");
    let hook = repository.root.join("fsmonitor.sh");
    crate::fixture_executable::write_fixture_executable(
        &hook,
        "#!/bin/sh\nif [ \"${PWD##*/}\" = slow ]; then sleep 1; touch ../stop; fi\nprintf 'token\\0/\\0'\n",
    );
    git(
        &repository.root,
        &["config", "core.fsmonitor", hook.to_str().unwrap()],
    );
    git(
        &repository.root,
        &["config", "core.fsmonitorHookVersion", "2"],
    );
    let listing = list_checkouts(&repository.root, &[]).unwrap();
    let storage = listing
        .measure_reclaim(|| repository.root.join(".worktrees/stop").exists())
        .unwrap();
    assert_eq!(storage.unmeasured.len(), 1, "{storage:?}");
    assert_eq!(storage.unmeasured[0].branch.as_deref(), Some("slow"));
    let fast = named(&storage, "fast");
    assert_eq!(fast.reclaim.as_ref().unwrap().hold, None);
    assert_eq!(fast.reclaim.as_ref().unwrap().size_bytes, None);
    assert_eq!(fast.reclaim_reason, None);
    assert!(fast.build_output_incomplete);
}

#[test]
fn cancellation_during_a_merge_check_keeps_the_offer_without_a_label() {
    let repository = Repository::new();
    let branch = repository.finished_checkout("diverged");
    for (path, content) in [(&repository.root, "main"), (&branch, "branch")] {
        fs::write(path.join("tracked.txt"), content).unwrap();
        git(path, &["commit", "-am", content]);
    }
    fs::write(
        repository.root.join(".git/info/attributes"),
        "tracked.txt merge=stop\n",
    )
    .unwrap();
    git(
        &repository.root,
        &["config", "merge.stop.driver", "touch .git/stop && exit 1"],
    );
    let listing = list_checkouts(&repository.root, &[]).unwrap();
    let storage = listing
        .measure_reclaim(|| repository.root.join(".git/stop").exists())
        .unwrap();
    assert!(repository.root.join(".git/stop").exists());
    let entry = named(&storage, "diverged");
    assert_eq!(entry.reclaim.as_ref().unwrap().hold, None);
    assert_eq!(entry.reclaim_reason, None);
    assert_eq!(entry.reclaim.as_ref().unwrap().size_bytes, None);
    assert!(entry.build_output_incomplete);
}

fn named<'a>(storage: &'a GitCheckoutStorage, name: &str) -> &'a GitCheckoutStorageEntry {
    storage
        .checkouts
        .iter()
        .find(|entry| Path::new(&entry.path).file_name().unwrap() == name)
        .expect("the checkout is listed")
}

#[test]
fn every_checkout_is_listed_with_its_build_output() {
    let repository = Repository::new();
    // Build output stays out of `git status`, as a project's .gitignore keeps it.
    fs::write(repository.root.join(".gitignore"), "target/\n").unwrap();
    git(&repository.root, &["add", ".gitignore"]);
    git(&repository.root, &["commit", "-m", "ignore build output"]);
    build_output(&repository.root, 256 * 1024);
    let running = repository.running_checkout("running");
    build_output(&running, 64 * 1024);
    let finished = repository.finished_checkout("finished");
    build_output(&finished, 32 * 1024);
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
    build_output(&foreign, 128 * 1024);

    let storage = inspect(&repository);
    assert_eq!(storage.repository_path, repository.root.to_string_lossy());
    let volume = storage.volume.as_ref().expect("the volume is readable");
    assert!(volume.total_bytes >= volume.free_bytes && volume.total_bytes > 0);
    assert_eq!(storage.checkouts.len(), 4);

    let main = &storage.checkouts[0];
    assert!(main.main && main.reclaim.is_none() && main.reclaim_reason.is_none());
    assert_eq!(main.branch.as_deref(), Some("main"));
    assert!(
        main.build_output_bytes >= 256 * 1024,
        "the main checkout's own target, not its linked worktrees'"
    );
    assert!(main.build_output_bytes < 256 * 1024 + 32 * 1024);

    let running = named(&storage, "running");
    assert!(!running.main && running.build_output_bytes >= 64 * 1024);
    assert_eq!(
        running.reclaim.as_ref().unwrap().hold,
        Some(GitCheckoutReclaimHold::InUse)
    );
    assert_eq!(running.reclaim_reason, None);

    let foreign = named(&storage, "foreign");
    assert!(foreign.build_output_bytes >= 128 * 1024);
    assert!(
        foreign.reclaim.is_none(),
        "only checkouts the product created"
    );

    let finished = named(&storage, "finished");
    assert_eq!(finished.path, repository.path("finished").to_string_lossy());
    assert_eq!(finished.branch.as_deref(), Some("finished"));
    let reclaim = finished.reclaim.as_ref().unwrap();
    assert_eq!(reclaim.hold, None, "ignored build output keeps it clean");
    assert!(finished.build_output_bytes >= 32 * 1024);
    assert!(reclaim.size_bytes.unwrap() >= finished.build_output_bytes);
    assert_eq!(
        finished.reclaim_reason,
        Some(GitCheckoutReclaimReason::Merged),
        "an untouched branch leaves nothing to merge"
    );
}

#[test]
fn a_removable_worktree_says_whether_its_branch_is_merged() {
    let repository = Repository::new();
    let shipped = repository.finished_checkout("shipped");
    let unshipped = repository.finished_checkout("unshipped");
    for (checkout, file) in [(&shipped, "shipped.txt"), (&unshipped, "unshipped.txt")] {
        fs::write(checkout.join(file), "work\n").unwrap();
        git(checkout, &["add", file]);
        git(checkout, &["commit", "-m", file]);
    }
    // The pull request landed as one squash commit on the default branch.
    git(&repository.root, &["merge", "--squash", "shipped"]);
    git(&repository.root, &["commit", "-m", "Ship (#1)"]);

    let storage = inspect(&repository);
    assert_eq!(
        named(&storage, "shipped").reclaim_reason,
        Some(GitCheckoutReclaimReason::Merged)
    );
    assert_eq!(
        named(&storage, "unshipped").reclaim_reason,
        Some(GitCheckoutReclaimReason::NoSession)
    );
}

#[test]
fn a_held_worktree_gets_no_reason_even_when_merged() {
    let repository = Repository::new();
    repository.running_checkout("merged-but-running");
    let storage = inspect(&repository);
    let entry = named(&storage, "merged-but-running");
    assert_eq!(
        entry.reclaim.as_ref().unwrap().hold,
        Some(GitCheckoutReclaimHold::InUse)
    );
    assert_eq!(entry.reclaim_reason, None);
}

/// `dure storage` reads exactly these shapes (cli/lib/storage-command.mjs).
#[test]
fn storage_keeps_its_wire_names() {
    let repository = Repository::new();
    repository.finished_checkout("wire");
    let storage = serde_json::to_value(inspect(&repository)).unwrap();
    assert!(storage["repositoryPath"].is_string());
    assert!(storage["volume"]["id"].is_string());
    assert!(storage["volume"]["freeBytes"].is_u64());
    assert!(storage["volume"]["totalBytes"].is_u64());
    let main = &storage["checkouts"][0];
    assert_eq!(main["main"], true);
    assert!(main["buildOutputBytes"].is_u64());
    assert_eq!(main["reclaim"], serde_json::Value::Null);
    assert_eq!(main["reclaimReason"], serde_json::Value::Null);
    let linked = &storage["checkouts"][1];
    assert_eq!(linked["main"], false);
    assert_eq!(linked["branch"], "wire");
    assert_eq!(linked["reclaim"]["hold"], serde_json::Value::Null);
    assert!(linked["reclaim"]["sizeBytes"].is_u64());
    assert_eq!(linked["reclaimReason"], "merged");
}

#[test]
fn folders_and_worktrees_of_one_repository_share_its_identity() {
    let repository = Repository::new();
    let identity = git_repository_identity(&repository.root).unwrap();
    fs::create_dir(repository.root.join("docs")).unwrap();
    let finished = repository.finished_checkout("finished");
    assert_eq!(
        git_repository_identity(&repository.root.join("docs")).unwrap(),
        identity
    );
    assert_eq!(git_repository_identity(&finished).unwrap(), identity);
    let nested = repository.root.join("vendor");
    fs::create_dir(&nested).unwrap();
    git(&nested, &["init", "-b", "main"]);
    assert_ne!(git_repository_identity(&nested).unwrap(), identity);
}

#[test]
fn low_space_matches_the_shared_vectors() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("../../test-vectors/low-disk-v1.json")).unwrap();
    assert_eq!(vectors["schemaVersion"], 1);
    let gib = vectors["gib"].as_u64().unwrap();
    for case in vectors["cases"].as_array().unwrap() {
        let volume = GitCheckoutVolume {
            id: "volume".into(),
            free_bytes: case["freeGib"].as_u64().unwrap() * gib,
            total_bytes: case["totalGib"].as_u64().unwrap() * gib,
        };
        assert_eq!(
            volume.is_low(),
            case["low"].as_bool().unwrap(),
            "{}",
            case["name"]
        );
    }
    let large = GitCheckoutVolume {
        id: "volume".into(),
        free_bytes: 0,
        total_bytes: 1000 * gib,
    };
    assert_eq!(large.low_line(), 20 * gib);
    let small = GitCheckoutVolume {
        total_bytes: 128 * gib,
        ..large
    };
    assert_eq!(small.low_line(), 128 * gib / 10);
}

#[test]
fn a_stopped_walk_names_the_checkouts_it_did_not_measure() {
    let repository = Repository::new();
    build_output(&repository.root, 256 * 1024);
    let finished = repository.finished_checkout("finished");
    build_output(&finished, 64 * 1024);

    let storage = list_checkouts(&repository.root, &[])
        .unwrap()
        .measure(|| true)
        .unwrap();
    assert_eq!(storage.repository_path, repository.root.to_string_lossy());
    assert!(storage.volume.is_some(), "free space needs no walk");
    assert_eq!(storage.checkouts, []);
    assert_eq!(
        storage.unmeasured,
        [
            GitCheckoutUnmeasured {
                path: repository.root.to_string_lossy().into_owned(),
                branch: Some("main".into()),
                main: true,
                build_output_at_least_bytes: 0,
            },
            GitCheckoutUnmeasured {
                path: finished.to_string_lossy().into_owned(),
                branch: Some("finished".into()),
                main: false,
                build_output_at_least_bytes: 0,
            },
        ],
        "a worktree that was not walked is never offered for removal"
    );
    let wire = serde_json::to_value(&storage).unwrap();
    assert_eq!(wire["unmeasured"][1]["main"], false);
    assert_eq!(wire["unmeasured"][1]["branch"], "finished");
    assert_eq!(wire["unmeasured"][1]["buildOutputAtLeastBytes"], 0);
    assert!(
        serde_json::to_value(inspect(&repository)).unwrap()["unmeasured"].is_null(),
        "a whole inspection names none"
    );
}

// Count completed worker passes when the listing thread regains control.
// Checks within a Git command or between commands can vary with the Git version.
fn stop_after_passes(passes: usize, extra_checks: usize) -> impl Fn() -> bool + Sync {
    let coordinator = std::thread::current().id();
    let worked = std::sync::atomic::AtomicBool::new(false);
    let completed = AtomicUsize::new(0);
    let checks = AtomicUsize::new(0);
    move || {
        if std::thread::current().id() != coordinator {
            worked.store(true, Ordering::Relaxed);
        } else if worked.swap(false, Ordering::Relaxed) {
            completed.fetch_add(1, Ordering::Relaxed);
        }
        completed.load(Ordering::Relaxed) >= passes
            && checks.fetch_add(1, Ordering::Relaxed) >= extra_checks
    }
}

/// Every checkout is either checked or named under `unmeasured`, whenever the
/// stop comes: stopping during Phase 1 leaves unchecked worktrees in
/// `unmeasured`, while stopping during Phase 2 leaves all checked worktrees in
/// `checkouts` with unsized removable ones still offered (#4806).
#[test]
fn a_walk_stopped_midway_loses_no_checkout() {
    let repository = Repository::new();
    fs::write(repository.root.join(".gitignore"), "target/\n").unwrap();
    git(&repository.root, &["add", ".gitignore"]);
    git(&repository.root, &["commit", "-m", "ignore build output"]);
    for name in ["one", "two", "three", "four", "five", "six"] {
        build_output(&repository.finished_checkout(name), 16 * 1024);
    }
    // One walk alone needs more checks than all five small walks together.
    for index in 0..128 {
        fs::create_dir(repository.path("six").join(format!("target/debug/{index}"))).unwrap();
    }
    let listing = list_checkouts(&repository.root, &[]).unwrap();
    for asked in [1, 5] {
        let count = AtomicUsize::new(0);
        let storage = listing
            .measure(|| count.fetch_add(1, Ordering::Relaxed) >= asked)
            .unwrap();
        assert_eq!(storage.checkouts.len() + storage.unmeasured.len(), 7);
        assert!(!storage.unmeasured.is_empty(), "stopped after {asked}");
        for entry in &storage.checkouts {
            assert!(entry.main || entry.reclaim.is_some(), "{}", entry.path);
        }
    }
    // Stopping after Phase 1 checks all 7 checkouts and labels them, while
    // Phase 2 size walks are underway: every checkout stays in `checkouts` and
    // any removable worktree whose size walk did not finish is still offered
    // without a size.
    let storage = listing.measure(stop_after_passes(2, 48)).unwrap();
    assert_eq!(storage.checkouts.len(), 7);
    assert!(storage.unmeasured.is_empty());
    let removable: Vec<_> = storage
        .checkouts
        .iter()
        .filter(|entry| entry.reclaim.as_ref().is_some_and(|r| r.hold.is_none()))
        .collect();
    assert_eq!(removable.len(), 6);
    assert!(
        removable
            .iter()
            .any(|entry| entry.reclaim.as_ref().unwrap().size_bytes.is_some())
    );
    assert!(named(&storage, "six").build_output_incomplete);
    assert_eq!(
        named(&storage, "six").reclaim.as_ref().unwrap().size_bytes,
        None
    );
    assert!(
        removable
            .iter()
            .any(|entry| entry.reclaim.as_ref().unwrap().size_bytes.is_none()),
        "at least one removable worktree was stopped before its size walk finished"
    );
    for entry in removable {
        assert_eq!(entry.reclaim_reason, Some(GitCheckoutReclaimReason::Merged));
    }
}

#[test]
fn stopping_after_the_status_pass_offers_all_worktrees_without_labels_or_sizes() {
    let repository = Repository::new();
    fs::write(repository.root.join(".gitignore"), ".env\ntarget/\n").unwrap();
    git(&repository.root, &["add", ".gitignore"]);
    git(&repository.root, &["commit", "-m", "ignore env and target"]);
    let _running = repository.running_checkout("running");
    let clean = repository.finished_checkout("clean");
    build_output(&clean, 32 * 1024);
    let ignored = repository.finished_checkout("with-env");
    fs::write(ignored.join(".env"), "SECRET=1\n").unwrap();
    build_output(&ignored, 32 * 1024);

    let listing = list_checkouts(&repository.root, &[]).unwrap();
    let storage = listing.measure(stop_after_passes(1, 0)).unwrap();
    assert!(storage.unmeasured.is_empty(), "{:?}", storage.unmeasured);
    assert_eq!(storage.checkouts.len(), 4);

    let clean_entry = named(&storage, "clean");
    let clean_reclaim = clean_entry.reclaim.as_ref().unwrap();
    assert_eq!(clean_reclaim.hold, None);
    assert_eq!(clean_reclaim.size_bytes, None);
    assert_eq!(
        clean_entry.reclaim_reason, None,
        "stopped before the label pass leaves reclaim_reason None (never treated as merged)"
    );

    let ignored_entry = named(&storage, "with-env");
    let ignored_reclaim = ignored_entry.reclaim.as_ref().unwrap();
    assert_eq!(
        ignored_reclaim.hold,
        Some(GitCheckoutReclaimHold::IgnoredFiles)
    );
    assert_eq!(ignored_reclaim.size_bytes, None);
    assert_eq!(
        ignored_reclaim.ignored_files.as_ref().unwrap().entries,
        vec![".env".to_owned()]
    );

    let running_entry = named(&storage, "running");
    assert_eq!(
        running_entry.reclaim.as_ref().unwrap().hold,
        Some(GitCheckoutReclaimHold::InUse)
    );
    assert_eq!(running_entry.build_output_bytes, 0);

    // Stopping after the label pass keeps the label while skipping size walks.
    let labeled = listing.measure(stop_after_passes(2, 0)).unwrap();
    assert!(labeled.unmeasured.is_empty());
    let labeled_clean = named(&labeled, "clean");
    assert_eq!(labeled_clean.reclaim.as_ref().unwrap().hold, None);
    assert_eq!(labeled_clean.reclaim.as_ref().unwrap().size_bytes, None);
    assert!(
        labeled_clean.build_output_incomplete,
        "skipped size walk must mark build_output_incomplete"
    );
    assert_eq!(
        labeled_clean.reclaim_reason,
        Some(GitCheckoutReclaimReason::Merged)
    );
}

#[test]
fn completed_build_output_walk_is_kept_when_another_walk_stops() {
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread::ThreadId;
    use std::time::Duration;

    /// The walks that asked `stopped()` on threads of their own and still run.
    #[derive(Default)]
    struct Walks {
        going: Mutex<HashSet<ThreadId>>,
        ended: Condvar,
    }
    /// One walk's thread: noted until the thread ends.
    struct Walk {
        walks: Arc<Walks>,
        thread: ThreadId,
        asked: usize,
    }
    impl Drop for Walk {
        fn drop(&mut self) {
            let mut going = self.walks.going.lock().unwrap_or_else(|e| e.into_inner());
            going.remove(&self.thread);
            self.walks.ended.notify_all();
        }
    }
    thread_local! {
        static WALK: RefCell<Option<Walk>> = const { RefCell::new(None) };
    }

    let repository = Repository::new();
    fs::write(repository.root.join(".gitignore"), "target/\n.env\n").unwrap();
    git(&repository.root, &["add", ".gitignore"]);
    git(&repository.root, &["commit", "-m", "ignore target and env"]);

    // Two merged, unused linked worktrees kept for non-regenerable `.env`
    // (or dirty) so Phase 2a skips them and Phase 2b walks their CACHEDIR.TAG
    // target/ directories. Make them dirty so they enter Phase 2b (not 2a).
    let first = repository.finished_checkout("dirty-first");
    fs::write(first.join("untracked.txt"), "keep\n").unwrap();
    let first_target = first.join("target");
    fs::create_dir_all(&first_target).unwrap();
    fs::write(
        first_target.join("CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
    fs::write(first_target.join("artifact.bin"), vec![1_u8; 4096]).unwrap();

    let second = repository.finished_checkout("dirty-second");
    fs::write(second.join("untracked.txt"), "keep\n").unwrap();
    let second_target = second.join("target");
    fs::create_dir_all(&second_target).unwrap();
    fs::write(
        second_target.join("CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
    // A walk asks `stopped()` before each folder: the larger one asks hundreds
    // of times.
    for index in 0..400 {
        let folder = second_target.join(format!("part-{index}"));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("blob.bin"), vec![2_u8; 256]).unwrap();
    }

    // The larger walk, once it has asked a hundred times, waits for every
    // other walk to end and is then stopped: the first worktree's walk and its
    // check are complete, the larger walk is not. Never at a count of all the
    // asks: the walks run on threads, and the measure waits for a lock that
    // other tests take, asking `stopped()` while it waits.
    let listing = list_checkouts(&repository.root, &[]).unwrap();
    let walks = Arc::new(Walks::default());
    let test_thread = std::thread::current().id();
    let tripped = AtomicBool::new(false);
    let storage = listing
        .measure_reclaim(|| {
            let thread = std::thread::current().id();
            if thread != test_thread {
                let asked = WALK.with(|walk| {
                    let mut walk = walk.borrow_mut();
                    let walk = walk.get_or_insert_with(|| {
                        walks.going.lock().unwrap().insert(thread);
                        Walk {
                            walks: Arc::clone(&walks),
                            thread,
                            asked: 0,
                        }
                    });
                    walk.asked += 1;
                    walk.asked
                });
                if asked == 100 {
                    let going = walks.going.lock().unwrap();
                    let _ = walks
                        .ended
                        .wait_timeout_while(going, Duration::from_secs(30), |going| {
                            going.iter().any(|other| *other != thread)
                        })
                        .unwrap();
                    tripped.store(true, Ordering::Relaxed);
                }
            }
            tripped.load(Ordering::Relaxed)
        })
        .unwrap();
    assert!(
        tripped.load(Ordering::Relaxed),
        "the larger walk asked fewer than a hundred times"
    );
    let kept = storage
        .checkouts
        .iter()
        .filter(|entry| !entry.reclaimable_build_outputs.is_empty())
        .count();
    assert_eq!(
        kept, 1,
        "a worktree that completed its build-output walk must keep its reclaimable_build_outputs even when stopped() trips before the batch joins"
    );
}

#[test]
fn measure_reclaim_skips_kept_checkout_build_output_walks() {
    let repository = Repository::new();
    fs::write(repository.root.join(".gitignore"), "target/\n").unwrap();
    git(&repository.root, &["add", ".gitignore"]);
    git(&repository.root, &["commit", "-m", "ignore target"]);
    build_output(&repository.root, 128 * 1024);
    let running = repository.running_checkout("running");
    build_output(&running, 64 * 1024);
    let finished = repository.finished_checkout("finished");
    build_output(&finished, 32 * 1024);

    let storage = list_checkouts(&repository.root, &[])
        .unwrap()
        .measure_reclaim(|| false)
        .unwrap();
    assert_eq!(storage.checkouts[0].build_output_bytes, 0, "main skipped");
    assert_eq!(
        named(&storage, "running").build_output_bytes,
        0,
        "in-use worktree skipped"
    );
    let finished_entry = named(&storage, "finished");
    assert_eq!(finished_entry.reclaim.as_ref().unwrap().hold, None);
    assert!(finished_entry.reclaim.as_ref().unwrap().size_bytes.unwrap() >= 32 * 1024);
    assert!(finished_entry.build_output_bytes >= 32 * 1024);
}

#[test]
fn a_protected_project_inside_a_finished_worktree_holds_it() {
    let repository = Repository::new();
    let finished = repository.finished_checkout("finished");
    let storage =
        inspect_checkout_storage(&repository.root, std::slice::from_ref(&finished)).unwrap();
    let entry = named(&storage, "finished");
    assert_eq!(
        entry.reclaim.as_ref().unwrap().hold,
        Some(GitCheckoutReclaimHold::ContainsCheckout)
    );
    assert_eq!(entry.reclaim.as_ref().unwrap().size_bytes, None);
    assert_eq!(entry.reclaim_reason, None);
}

#[test]
fn snapshot_classification_matches_live_authority_across_states() {
    let repository = Repository::new();
    fs::write(repository.root.join(".gitignore"), ".env\n").unwrap();
    git(&repository.root, &["add", ".gitignore"]);
    git(&repository.root, &["commit", "-m", "ignore env"]);

    let running = repository.running_checkout("running");
    let finished = repository.finished_checkout("finished");
    let dirty = repository.finished_checkout("dirty");
    fs::write(dirty.join("untracked.txt"), "wip\n").unwrap();
    let ignored = repository.finished_checkout("ignored");
    fs::write(ignored.join(".env"), "SECRET=1\n").unwrap();
    let retained = repository.finished_checkout("retained");
    let retained_claim = crate::checkout_fixture::operation("retained-dir");
    crate::retain_working_directory(&retained, &retained_claim).unwrap();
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

    let storage = inspect(&repository);
    let worktrees = crate::reclaim::repository_worktrees(&repository.root).unwrap();
    let occupants = worktrees.occupants(&[]);
    for worktree in &worktrees.linked {
        let canonical = dunce::canonicalize(&worktree.path).unwrap();
        let snapshot_candidate = storage
            .checkouts
            .iter()
            .find(|entry| Path::new(&entry.path) == canonical)
            .expect("every linked worktree appears in storage.checkouts")
            .reclaim
            .as_ref();
        let live_candidate = crate::reclaim::classify(&repository.root, worktree, &occupants);
        match (snapshot_candidate, live_candidate) {
            (Some(snap), Some(live)) => {
                assert_eq!(snap.instance, live.instance, "{canonical:?}");
                assert_eq!(snap.branch, live.branch, "{canonical:?}");
                assert_eq!(snap.hold, live.hold, "{canonical:?}");
                assert_eq!(snap.ignored_files, live.ignored_files, "{canonical:?}");
            }
            (None, None) => {}
            (snap, live) => panic!(
                "snapshot and live classify disagreed on {canonical:?}: snapshot={snap:?}, live={live:?}"
            ),
        }
    }

    assert_eq!(
        named(&storage, "running").reclaim.as_ref().unwrap().hold,
        Some(GitCheckoutReclaimHold::InUse)
    );
    assert_eq!(
        named(&storage, "retained").reclaim.as_ref().unwrap().hold,
        Some(GitCheckoutReclaimHold::InUse)
    );
    assert_eq!(
        named(&storage, "finished").reclaim.as_ref().unwrap().hold,
        None
    );
    assert_eq!(
        named(&storage, "dirty").reclaim.as_ref().unwrap().hold,
        Some(GitCheckoutReclaimHold::Dirty)
    );
    assert_eq!(
        named(&storage, "ignored").reclaim.as_ref().unwrap().hold,
        Some(GitCheckoutReclaimHold::IgnoredFiles)
    );
    assert!(named(&storage, "foreign").reclaim.is_none());
    let _ = (&running, &finished, &dirty, &ignored);
    crate::release_working_directory(&retained_claim).unwrap();
}

/// Scale verification for #4806: 650 worktrees (mix of finished, dirty,
/// ignored-files, running, and foreign) are all checked and listed well within
/// the 150-second time limit. Run explicitly with `--ignored --nocapture`.
#[test]
#[ignore = "creates 650 git worktrees; run explicitly for #4806 scale verification"]
fn six_hundred_fifty_worktrees_are_all_listed_within_the_time_limit() {
    use std::time::{Duration, Instant};

    let repository = Repository::new();
    fs::write(repository.root.join(".gitignore"), ".env\n").unwrap();
    git(&repository.root, &["add", ".gitignore"]);
    git(&repository.root, &["commit", "-m", "ignore env"]);

    let mut expected_removable = 0usize;
    let mut expected_ignored = 0usize;
    let mut expected_dirty = 0usize;
    let mut expected_in_use = 0usize;
    let mut expected_foreign = 0usize;
    for index in 0..650usize {
        let name = format!("wt-{index:04}");
        match index % 5 {
            0 | 1 => {
                repository.finished_checkout(&name);
                expected_removable += 1;
            }
            2 => {
                let checkout = repository.finished_checkout(&name);
                fs::write(checkout.join(".env"), "KEY=val\n").unwrap();
                expected_ignored += 1;
            }
            3 => {
                let checkout = repository.finished_checkout(&name);
                fs::write(checkout.join("untracked.txt"), "wip\n").unwrap();
                expected_dirty += 1;
            }
            _ => {
                if index % 10 == 4 {
                    repository.running_checkout(&name);
                    expected_in_use += 1;
                } else {
                    let path = repository.path(&name);
                    git(
                        &repository.root,
                        &["worktree", "add", "-b", &name, path.to_str().unwrap()],
                    );
                    expected_foreign += 1;
                }
            }
        }
    }

    let start = Instant::now();
    let deadline = start + Duration::from_secs(150);
    let listing = list_checkouts(&repository.root, &[]).unwrap();
    let storage = listing.measure(|| Instant::now() >= deadline).unwrap();
    let elapsed = start.elapsed();
    eprintln!(
        "650-worktree storage.measure completed in {:.2}s (checkouts={}, unmeasured={})",
        elapsed.as_secs_f64(),
        storage.checkouts.len(),
        storage.unmeasured.len(),
    );

    assert!(elapsed < Duration::from_secs(150), "took {elapsed:?}");
    assert!(storage.unmeasured.is_empty(), "all 650 must be checked");
    assert_eq!(storage.checkouts.len(), 651);
    let linked: Vec<_> = storage.checkouts.iter().filter(|c| !c.main).collect();
    assert_eq!(
        linked
            .iter()
            .filter(|c| c.reclaim.as_ref().is_some_and(|r| r.hold.is_none()))
            .count(),
        expected_removable
    );
    assert_eq!(
        linked
            .iter()
            .filter(|c| c
                .reclaim
                .as_ref()
                .is_some_and(|r| r.hold == Some(GitCheckoutReclaimHold::IgnoredFiles)))
            .count(),
        expected_ignored
    );
    assert_eq!(
        linked
            .iter()
            .filter(|c| c
                .reclaim
                .as_ref()
                .is_some_and(|r| r.hold == Some(GitCheckoutReclaimHold::Dirty)))
            .count(),
        expected_dirty
    );
    assert_eq!(
        linked
            .iter()
            .filter(|c| c
                .reclaim
                .as_ref()
                .is_some_and(|r| r.hold == Some(GitCheckoutReclaimHold::InUse)))
            .count(),
        expected_in_use
    );
    assert_eq!(
        linked.iter().filter(|c| c.reclaim.is_none()).count(),
        expected_foreign
    );
}
