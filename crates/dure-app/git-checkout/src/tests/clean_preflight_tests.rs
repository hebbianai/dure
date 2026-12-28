use super::*;
#[cfg(unix)]
use std::time::{Duration, Instant};

#[test]
fn plain_removal_keeps_a_detached_commit_until_a_branch_holds_it() {
    let fixture = fixture();
    let instance = capture(&fixture.repository, &fixture.linked).unwrap();
    git(&fixture.linked, &["switch", "--detach"]);
    std::fs::write(fixture.linked.join("tracked.txt"), "only here\n").unwrap();
    git(&fixture.linked, &["commit", "-am", "detached work"]);
    let commit = git(&fixture.linked, &["rev-parse", "HEAD"]);

    let error = remove(&fixture.repository, &instance).unwrap_err();
    assert_eq!(error.code, "checkout_use_git_failed");
    assert!(error.message.contains("detached commit"));
    assert_eq!(git(&fixture.linked, &["rev-parse", "HEAD"]), commit);

    git(&fixture.linked, &["branch", "saved"]);
    assert_eq!(
        remove(&fixture.repository, &instance).unwrap().outcome,
        GitCheckoutRemovalOutcomeV1::Removed
    );
    assert_eq!(git(&fixture.repository, &["rev-parse", "saved"]), commit);
}

#[test]
fn clean_preflight_keeps_an_apply_rebase_autostash_in_the_main_checkout() {
    let fixture = fixture();
    let root = &fixture.repository;
    let tracked = root.join("tracked.txt");
    std::fs::write(fixture.linked.join("tracked.txt"), "upstream\n").unwrap();
    git(&fixture.linked, &["commit", "-am", "upstream"]);
    std::fs::write(&tracked, "topic\n").unwrap();
    git(root, &["commit", "-am", "topic"]);
    std::fs::write(&tracked, "local edits\n").unwrap();

    let conflict = git_process::capture_git_output(
        root,
        &["rebase", "--apply", "--autostash", "agent/original"],
        None,
        git_process::GIT_TIMEOUT,
    )
    .unwrap();
    assert!(!conflict.status.success());
    assert!(root.join(".git/rebase-apply/autostash").is_file());
    // Resolve the conflict by accepting the upstream version.
    git(
        root,
        &[
            "restore",
            "--source=HEAD",
            "--staged",
            "--worktree",
            "tracked.txt",
        ],
    );
    assert_eq!(git(root, &["status", "--porcelain"]), "");
    assert!(!checkout_is_clean_for_plain_remove(root).unwrap());
    assert!(checkout_is_clean_for_plain_remove(&fixture.linked).unwrap());

    git(root, &["rebase", "--abort"]);
    assert_eq!(std::fs::read_to_string(tracked).unwrap(), "local edits\n");
}

#[test]
fn clean_preflight_keeps_an_interrupted_switch_autostash() {
    let fixture = fixture();
    let checkout = &fixture.linked;
    let tracked = checkout.join("tracked.txt");
    std::fs::write(&tracked, "local edits\n").unwrap();
    // Reproduce the state after switch --merge saves edits and resets the
    // tree, before a failed checkout can reapply them, even on older Git.
    let stash = git(checkout, &["stash", "create"]);
    git(checkout, &["update-ref", "CHECKOUT_AUTOSTASH_HEAD", &stash]);
    git(checkout, &["restore", "tracked.txt"]);
    assert_eq!(git(checkout, &["status", "--porcelain"]), "");
    assert!(!checkout_is_clean_for_plain_remove(checkout).unwrap());
    git(checkout, &["branch", "MERGE_AUTOSTASH"]);
    assert!(!checkout_is_clean_for_plain_remove(checkout).unwrap());
    git(checkout, &["branch", "CHECKOUT_AUTOSTASH_HEAD"]);
    assert!(
        !checkout_is_clean_for_plain_remove(checkout).unwrap(),
        "an ambiguous name still holds the checkout"
    );
    assert!(checkout_is_clean_for_plain_remove(&fixture.repository).unwrap());
    git(checkout, &["stash", "apply", &stash]);
    assert_eq!(std::fs::read_to_string(tracked).unwrap(), "local edits\n");
}

#[test]
fn clean_preflight_distinguishes_clean_tracked_and_untracked_changes() {
    let fixture = fixture();
    assert!(checkout_is_clean_for_plain_remove(&fixture.linked).unwrap());
    let untracked = fixture.linked.join("untracked.txt");
    std::fs::write(&untracked, "keep this file\n").unwrap();
    assert!(!checkout_is_clean_for_plain_remove(&fixture.linked).unwrap());
    std::fs::remove_file(untracked).unwrap();
    std::fs::write(fixture.linked.join("tracked.txt"), "changed\n").unwrap();
    assert!(!checkout_is_clean_for_plain_remove(&fixture.linked).unwrap());
}

#[test]
fn clean_preflight_keeps_non_regenerable_ignored_files_and_allows_caches() {
    let fixture = fixture();
    std::fs::write(
        fixture.repository.join(".gitignore"),
        ".env\noutput/\n*.log\nnode_modules/\n__pycache__/\ntarget/\ncustom-cache/\n.DS_Store\n",
    )
    .unwrap();
    git(&fixture.repository, &["add", ".gitignore"]);
    git(&fixture.repository, &["commit", "-m", "ignore rules"]);
    git(&fixture.linked, &["merge", "--ff-only", "main"]);

    // Regenerable caches, packages, build output, valid CACHEDIR.TAG, and OS metadata keep it clean.
    std::fs::create_dir_all(fixture.linked.join("node_modules/pkg")).unwrap();
    std::fs::write(fixture.linked.join("node_modules/pkg/index.js"), "ok\n").unwrap();
    std::fs::create_dir_all(fixture.linked.join("__pycache__")).unwrap();
    std::fs::write(fixture.linked.join("__pycache__/a.pyc"), "bin\n").unwrap();
    std::fs::create_dir_all(fixture.linked.join("target/debug")).unwrap();
    std::fs::write(fixture.linked.join("target/debug/out"), "bin\n").unwrap();
    std::fs::create_dir_all(fixture.linked.join("custom-cache")).unwrap();
    std::fs::write(
        fixture.linked.join("custom-cache/CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
    std::fs::write(fixture.linked.join("custom-cache/item"), "data\n").unwrap();
    std::fs::write(fixture.linked.join(".DS_Store"), "finder\n").unwrap();
    assert!(
        checkout_is_clean_for_plain_remove(&fixture.linked).unwrap(),
        "regenerable ignored entries must not block plain removal"
    );

    // An invalid CACHEDIR.TAG counts as the person's.
    std::fs::write(
        fixture.linked.join("custom-cache/CACHEDIR.TAG"),
        "not a tag\n",
    )
    .unwrap();
    let CheckoutCleanliness::IgnoredFiles(invalid_tag) =
        checkout_cleanliness(&fixture.linked, "instance-a").unwrap()
    else {
        panic!("invalid CACHEDIR.TAG must hold");
    };
    assert_eq!(invalid_tag.entries, vec!["custom-cache/"]);
    assert_eq!(invalid_tag.more, 0);
    assert_eq!(invalid_tag.digest.len(), 64);
    std::fs::remove_dir_all(fixture.linked.join("custom-cache")).unwrap();

    // A tracked source folder named `target` must not hide an ignored `.env` inside it.
    std::fs::create_dir_all(fixture.repository.join("src/target")).unwrap();
    std::fs::write(fixture.repository.join("src/target/mod.rs"), "// tracked\n").unwrap();
    git(&fixture.repository, &["add", "-f", "src/target/mod.rs"]);
    git(&fixture.repository, &["commit", "-m", "tracked target dir"]);
    git(&fixture.linked, &["merge", "--ff-only", "main"]);
    std::fs::write(fixture.linked.join("src/target/.env"), "NESTED=1\n").unwrap();
    let CheckoutCleanliness::IgnoredFiles(nested_env) =
        checkout_cleanliness(&fixture.linked, "instance-a").unwrap()
    else {
        panic!("ignored .env in tracked src/target must hold");
    };
    assert_eq!(nested_env.entries, vec!["src/target/.env"]);
    assert_eq!(nested_env.more, 0);
    std::fs::remove_file(fixture.linked.join("src/target/.env")).unwrap();

    // Non-regenerable ignored files are named (first two plus remaining count).
    std::fs::write(fixture.linked.join(".env"), "SECRET=1\n").unwrap();
    std::fs::create_dir_all(fixture.linked.join("output")).unwrap();
    std::fs::write(fixture.linked.join("output/shot.png"), "png\n").unwrap();
    std::fs::write(fixture.linked.join("a.log"), "log\n").unwrap();
    std::fs::write(fixture.linked.join("b.log"), "log\n").unwrap();
    let CheckoutCleanliness::IgnoredFiles(many) =
        checkout_cleanliness(&fixture.linked, "instance-a").unwrap()
    else {
        panic!("non-regenerable ignored files must hold");
    };
    assert_eq!(many.entries, vec![".env", "a.log"]);
    assert_eq!(many.more, 2);
    assert_eq!(many.digest.len(), 64);
    assert_ne!(many.digest, nested_env.digest);
    let CheckoutCleanliness::IgnoredFiles(other_instance) =
        checkout_cleanliness(&fixture.linked, "instance-b").unwrap()
    else {
        panic!("non-regenerable ignored files must hold");
    };
    assert_ne!(many.digest, other_instance.digest);
    assert!(!checkout_is_clean_for_plain_remove(&fixture.linked).unwrap());

    // Plain RequireClean removal refuses and preserves the ignored files.
    let instance = capture_git_checkout_instance_at(&fixture.repository, &fixture.linked).unwrap();
    let error = remove_git_checkout_instance_at(&fixture.repository, &instance).unwrap_err();
    assert_eq!(error.code, "worktree_remove_failed");
    assert!(error.message.contains(".env"), "{}", error.message);
    assert_eq!(
        std::fs::read_to_string(fixture.linked.join(".env")).unwrap(),
        "SECRET=1\n"
    );

    // Dirty tracked/untracked changes still take precedence over ignored files.
    std::fs::write(fixture.linked.join("tracked.txt"), "edited\n").unwrap();
    assert_eq!(
        checkout_cleanliness(&fixture.linked, "instance-a").unwrap(),
        CheckoutCleanliness::Dirty
    );
}

#[test]
fn clean_preflight_rejects_a_non_repository_without_removing_files() {
    let temporary = tempfile::tempdir().unwrap();
    let file = temporary.path().join("keep.txt");
    std::fs::write(&file, "keep\n").unwrap();
    let failure = checkout_is_clean_for_plain_remove(temporary.path()).unwrap_err();
    assert_eq!(failure.code, "worktree_git_failed");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "keep\n");
}

#[cfg(unix)]
#[test]
fn clean_preflight_deadline_stops_git_and_its_fsmonitor_child() {
    use crate::fixture_executable::write_fixture_executable;

    let fixture = fixture();
    let hook = fixture._temporary.path().join("stall-fsmonitor.sh");
    // The fixture eventually exits even under the old blocking implementation.
    // All recorded PIDs belong to this Git invocation in a disposable repository.
    write_fixture_executable(
        &hook,
        "#!/bin/sh\nsleep 6 &\nchild=$!\nprintf '%s\\n' \"$PPID\" \"$$\" \"$child\" > ../status-pids\nwait \"$child\"\nprintf 'fixture-token\\0/\\0'\n",
    );
    git(
        &fixture.repository,
        &["config", "core.fsmonitor", hook.to_str().unwrap()],
    );
    git(
        &fixture.repository,
        &["config", "core.fsmonitorHookVersion", "2"],
    );

    let result = checkout_is_clean_with_timeout(&fixture.linked, Duration::from_secs(2));
    let pids = std::fs::read_to_string(fixture._temporary.path().join("status-pids"))
        .expect("the real Git fsmonitor hook must have started");
    assert!(
        result
            .as_ref()
            .is_err_and(|cause| cause.code == "worktree_git_failed"
                && cause.message.contains("process_exit")),
        "the status preflight must return its deadline failure, not wait for the hook: {result:?}"
    );
    for pid in pids.lines().map(|pid| pid.parse::<i32>().unwrap()) {
        // Observe only the fixture's recorded processes; the bounded runner owns cleanup.
        // Unix reaping may follow the kill asynchronously. This observation window
        // ends well before the fixture's natural six-second sleep could finish.
        let deadline = Instant::now() + Duration::from_secs(1);
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(
                Instant::now() < deadline,
                "fixture process {pid} survived cleanup"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
        eprintln!("status preflight fixture process {pid} is absent after deadline cleanup");
    }
    assert_eq!(
        std::fs::read_to_string(fixture.linked.join("tracked.txt")).unwrap(),
        "base\n"
    );
}
