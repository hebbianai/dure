use crate::fixture_executable::write_fixture_executable;
use crate::push::{Push, Visibility, inspect, local_git};
use std::path::Path;
use std::process::Command;

const DEST: &str = "git@github.com:team/dest.git";
const NEW: &str = "new@example.org";
const KNOWN: &str = "known@example.com";

fn git(root: &Path, args: &[&str]) -> String {
    let result = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

fn commit(root: &Path, email: &str) -> String {
    let status = Command::new("git")
        .current_dir(root)
        .args(["commit", "--no-gpg-sign", "--allow-empty", "-qm", "work"])
        .env("GIT_AUTHOR_NAME", "Author")
        .env("GIT_AUTHOR_EMAIL", email)
        .env("GIT_COMMITTER_NAME", "Committer")
        .env("GIT_COMMITTER_EMAIL", email)
        .status()
        .unwrap();
    assert!(status.success());
    git(root, &["rev-parse", "HEAD"])
}

// Only SSH is a stand-in. Git itself chooses the push destinations, advertises
// their refs and transfers objects between the repositories.
fn checkout() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    git(
        root,
        &["init", "-q", "--bare", "-b", "main", "team/dest.git"],
    );
    write_fixture_executable(
        root.join("ssh"),
        "#!/bin/sh\nfor last do :; done\nexec sh -c \"$last\"\n",
    );
    git(root, &["config", "core.sshCommand", "./ssh"]);
    git(root, &["config", "ssh.variant", "ssh"]);
    git(root, &["remote", "add", "origin", DEST]);
    commit(root, KNOWN);
    git(root, &["push", "-qu", "origin", "main"]);
    dir
}

fn warnings(root: &Path, mode: Push, visibility: &str) -> Vec<String> {
    let result = inspect(
        mode,
        |args, input, budget| {
            assert!(!args.join(" ").contains(NEW));
            local_git(root, args, input, budget)
        },
        |args, _| {
            assert!(args.contains(&"repos/team/dest"));
            assert!(!visibility.is_empty(), "unnecessary visibility lookup");
            Some(visibility.to_owned())
        },
    );
    assert!(!format!("{result:?}").contains('@'));
    assert!(!serde_json::to_string(&result).unwrap().contains('@'));
    assert!(git(root, &["for-each-ref", "refs/dure"]).is_empty());
    let Some(warning) = result else {
        return Vec::new();
    };
    assert_eq!(warning.count, warning.commits.len());
    assert_eq!(
        warning.visibility,
        match visibility {
            "public" => Visibility::Public,
            "internal" => Visibility::Internal,
            _ => Visibility::Unknown,
        }
    );
    warning.commits
}

#[test]
fn push_sync_and_force_report_only_unpublished_commits() {
    let dir = checkout();
    let root = dir.path();
    commit(root, KNOWN);
    let tip = commit(root, NEW);
    for mode in [Push::Push, Push::Sync, Push::ForcePush] {
        for visibility in ["public", "internal", "unknown"] {
            assert_eq!(warnings(root, mode, visibility), [tip.as_str()]);
        }
        assert!(warnings(root, mode, "private").is_empty());
    }
    assert_ne!(
        git(root, &["--git-dir=team/dest.git", "rev-parse", "main"]),
        tip
    );
    git(root, &["push", "-q"]);
    git(root, &["reset", "-q", "--hard", "HEAD~1"]);
    let rewritten = commit(root, "another@example.org");
    assert!(warnings(root, Push::Push, "").is_empty());
    assert_eq!(warnings(root, Push::ForcePush, "public"), [rewritten]);
}

#[test]
fn new_branch_and_additional_tag_use_the_push_destination() {
    for key in [
        "branch.work.pushRemote",
        "remote.pushDefault",
        "remote.origin.pushurl",
    ] {
        let dir = checkout();
        let root = dir.path();
        git(root, &["remote", "rename", "origin", "target"]);
        git(root, &["remote", "add", "origin", "team/dest.git"]);
        git(root, &["switch", "-qc", "work"]);
        git(root, &["config", "push.default", "current"]);
        git(
            root,
            &[
                "config",
                key,
                if key.ends_with("url") { DEST } else { "target" },
            ],
        );
        let tip = commit(root, NEW);
        assert_eq!(warnings(root, Push::Push, "public"), [tip.as_str()]);
        git(root, &["tag", "release"]);
        git(root, &["reset", "-q", "--hard", "main"]);
        let remote = if key.ends_with("url") {
            "origin"
        } else {
            "target"
        };
        for name in ["work", "refs/tags/release"] {
            git(
                root,
                &["config", "--add", &format!("remote.{remote}.push"), name],
            );
        }
        assert_eq!(warnings(root, Push::Push, "public"), [tip]);
    }
}

#[test]
fn compares_current_remote_branches_without_moving_tracking_refs() {
    let dir = checkout();
    let root = dir.path();
    let stale = git(root, &["rev-parse", "origin/main"]);
    git(root, &["switch", "-qc", "topic"]);
    commit(root, NEW);
    git(root, &["push", "-qu", "origin", "topic"]);
    commit(root, NEW);
    assert!(warnings(root, Push::Push, "").is_empty());
    git(root, &["switch", "-qc", "next"]);
    git(root, &["config", "push.default", "current"]);
    let fresh = commit(root, "fresh@example.org");
    git(root, &["push", "-q", "team/dest.git", "HEAD:team"]);
    assert!(warnings(root, Push::Push, "").is_empty());
    git(root, &["push", "-q", "team/dest.git", "HEAD:main"]);
    commit(root, "fresh@example.org");
    assert!(warnings(root, Push::Push, "").is_empty());
    assert_eq!(git(root, &["rev-parse", "origin/main"]), stale);
    assert_ne!(stale, fresh);
}

#[test]
fn disk_and_no_reply_need_no_visibility_read() {
    let dir = checkout();
    let root = dir.path();
    commit(root, "noreply@openai.com");
    assert!(warnings(root, Push::Push, "").is_empty());
    commit(root, NEW);
    git(
        root,
        &["remote", "set-url", "--push", "origin", "team/dest.git"],
    );
    assert!(warnings(root, Push::Push, "").is_empty());
}

#[test]
fn missing_history_cannot_clear_a_warning_but_missing_new_commits_do_not_block() {
    let dir = checkout();
    let root = dir.path();
    let tip = commit(root, NEW);
    for fail_new in [false, true] {
        let mut logs = 0;
        let result = inspect(
            Push::Push,
            |args, input, budget| {
                if args.contains(&"log") {
                    logs += 1;
                    if fail_new || logs > 1 {
                        return None;
                    }
                }
                local_git(root, args, input, budget)
            },
            |_, _| None,
        );
        assert_eq!(logs, if fail_new { 1 } else { 2 });
        assert_eq!(
            result.map(|w| w.commits),
            (!fail_new).then(|| vec![tip.clone()])
        );
    }
}

#[test]
fn an_unseen_default_tip_is_fetched_without_changing_the_checkout() {
    let dir = checkout();
    let root = dir.path();
    let other = tempfile::tempdir().unwrap();
    git(
        other.path(),
        &[
            "clone",
            "-q",
            root.join("team/dest.git").to_str().unwrap(),
            ".",
        ],
    );
    // Distinct parents even if both clones commit in the same second.
    commit(other.path(), KNOWN);
    let fresh = commit(other.path(), NEW);
    git(other.path(), &["push", "-q"]);
    git(root, &["switch", "-qc", "work"]);
    git(root, &["config", "push.default", "current"]);
    commit(root, NEW);
    assert_ne!(fresh, git(root, &["rev-parse", "HEAD"]));
    assert!(
        local_git(
            root,
            &["cat-file", "-e", &fresh],
            None,
            crate::addresses::budget()
        )
        .is_none()
    );
    let before = git(root, &["for-each-ref"]);
    let fetch_head = root.join(".git/FETCH_HEAD");
    std::fs::write(&fetch_head, "keep").unwrap();
    assert!(warnings(root, Push::Push, "").is_empty());
    assert_eq!(git(root, &["cat-file", "-t", &fresh]), "commit");
    assert_eq!(git(root, &["for-each-ref"]), before);
    assert_eq!(std::fs::read_to_string(fetch_head).unwrap(), "keep");
}

#[test]
fn a_rejected_ref_does_not_hide_another_branch_being_sent() {
    let dir = checkout();
    let root = dir.path();
    let sent = commit(root, NEW);
    git(root, &["branch", "work"]);
    git(root, &["reset", "-q", "--hard", "main~1"]);
    commit(root, KNOWN);
    git(root, &["push", "-q"]);
    git(root, &["reset", "-q", "--hard", "main~1"]);
    commit(root, "refused@example.com");
    for name in ["work", "main"] {
        git(root, &["config", "--add", "remote.origin.push", name]);
    }
    assert_eq!(warnings(root, Push::Push, "public"), [sent]);
}

#[test]
fn git_diagnostics_never_enter_the_result() {
    let dir = checkout();
    let root = dir.path();
    std::fs::write(root.join("diagnostic"), NEW).unwrap();
    write_fixture_executable(
        root.join("refuse"),
        "#!/bin/sh\ncat diagnostic >&2\nexit 1\n",
    );
    git(root, &["config", "core.sshCommand", "./refuse"]);
    let refused = Command::new("git")
        .current_dir(root)
        .args(["push", "--dry-run"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&refused.stderr).contains(NEW));
    let result = inspect(
        Push::Push,
        |args, input, budget| local_git(root, args, input, budget),
        |_, _| None,
    );
    assert!(result.is_none());
    assert!(!format!("{result:?}").contains('@'));
    assert_eq!(serde_json::to_string(&result).unwrap(), "null");
}
