use super::*;
use crate::GitCheckoutReclaimHold;
use crate::checkout_fixture::Repository;
use crate::tests::git;
use std::fs;

fn build_output(checkout: &Path, bytes: usize) {
    fs::create_dir_all(checkout.join("target/debug")).unwrap();
    fs::write(checkout.join("target/debug/artifact"), vec![1_u8; bytes]).unwrap();
}

fn inspect(repository: &Repository) -> GitCheckoutStorage {
    inspect_checkout_storage(&repository.root, &[], &AtomicBool::new(false)).unwrap()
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
fn a_cancelled_inspection_stops_with_an_error() {
    let repository = Repository::new();
    repository.finished_checkout("finished");
    let error =
        inspect_checkout_storage(&repository.root, &[], &AtomicBool::new(true)).unwrap_err();
    assert_eq!(error.code, "storage_inspection_cancelled");
}

#[test]
fn a_protected_project_inside_a_finished_worktree_holds_it() {
    let repository = Repository::new();
    let finished = repository.finished_checkout("finished");
    let storage = inspect_checkout_storage(
        &repository.root,
        std::slice::from_ref(&finished),
        &AtomicBool::new(false),
    )
    .unwrap();
    let entry = named(&storage, "finished");
    assert_eq!(
        entry.reclaim.as_ref().unwrap().hold,
        Some(GitCheckoutReclaimHold::ContainsCheckout)
    );
    assert_eq!(entry.reclaim.as_ref().unwrap().size_bytes, None);
    assert_eq!(entry.reclaim_reason, None);
}
