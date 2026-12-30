// Compile the unfinished-agent git reader with its tests in a separate test program (#3323).
// The nested module keeps the library's test names for existing filters.
#[path = "../src/agent_unfinished/git.rs"]
#[allow(
    dead_code,
    reason = "the library uses the async entry point these tests don't read"
)]
mod git;

mod agent_unfinished {
    mod git {
        mod tests {
            use crate::git::{GIT_TIMEOUT, WorktreeProbe, inspect_sync_probe, parse_porcelain_v2};
            use dure_app::AgentUnfinishedWorktreeV1;
            use std::path::{Path, PathBuf};
            use std::process::Command;

            fn inspect_sync(
                root: &Path,
                base_commit_sha: Option<&str>,
            ) -> Option<AgentUnfinishedWorktreeV1> {
                match inspect_sync_probe(root, base_commit_sha, GIT_TIMEOUT) {
                    WorktreeProbe::Observed(worktree) => worktree,
                    WorktreeProbe::TimedOut | WorktreeProbe::Failed => None,
                }
            }

            fn run_git(dir: &Path, args: &[&str]) -> String {
                let out = Command::new("git")
                    .current_dir(dir)
                    .args(args)
                    .env("GIT_AUTHOR_NAME", "Test")
                    .env("GIT_AUTHOR_EMAIL", "test@example.com")
                    .env("GIT_COMMITTER_NAME", "Test")
                    .env("GIT_COMMITTER_EMAIL", "test@example.com")
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "git {args:?} failed: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
                String::from_utf8_lossy(&out.stdout).trim().to_owned()
            }

            fn init_repo_with_origin() -> (tempfile::TempDir, PathBuf, PathBuf, String) {
                let tmp = tempfile::tempdir().unwrap();
                let origin = tmp.path().join("origin.git");
                let work = tmp.path().join("work");
                std::fs::create_dir_all(&origin).unwrap();
                std::fs::create_dir_all(&work).unwrap();
                run_git(&origin, &["init", "--bare"]);
                run_git(&work, &["init", "-b", "main"]);
                run_git(
                    &work,
                    &["remote", "add", "origin", origin.to_str().unwrap()],
                );
                std::fs::write(work.join("a.txt"), "one\n").unwrap();
                run_git(&work, &["add", "a.txt"]);
                run_git(&work, &["commit", "-m", "initial"]);
                run_git(&work, &["push", "-u", "origin", "main"]);
                let base = run_git(&work, &["rev-parse", "HEAD"]);
                (tmp, origin, work, base)
            }

            #[test]
            fn porcelain_parser_ignores_untracked_and_mass_deletions() {
                let status = "\
# branch.oid 0123456789abcdef0123456789abcdef01234567
# branch.head agent/work
1 .M N... 100644 100644 100644 aaa bbb src/lib.rs
? output/capture.png
! target/
";
                let (files, branch) = parse_porcelain_v2(status);
                assert_eq!(files, 1);
                assert_eq!(branch.as_deref(), Some("agent/work"));

                let mut emptied = String::from("# branch.head agent/done\n");
                for i in 0..25 {
                    emptied.push_str(&format!("1 .D N... 100644 100644 000000 aaa 000 f{i}.rs\n"));
                }
                assert_eq!(parse_porcelain_v2(&emptied).0, 0);
            }

            #[test]
            fn reports_uncommitted_tracked_and_unpushed_commits_and_skips_pushed_or_cherry_picked()
            {
                let (_tmp, _origin, work, base) = init_repo_with_origin();
                run_git(&work, &["checkout", "-b", "agent/feature"]);
                assert_eq!(inspect_sync(&work, Some(&base)), None);

                std::fs::write(work.join("scratch.tmp"), "ignore\n").unwrap();
                assert_eq!(inspect_sync(&work, Some(&base)), None);

                std::fs::write(work.join("a.txt"), "two\n").unwrap();
                let dirty = inspect_sync(&work, Some(&base)).unwrap();
                assert_eq!(dirty.uncommitted_files, 1);
                assert_eq!(dirty.unpushed_commits, 0);
                assert_eq!(dirty.branch, None);

                run_git(&work, &["add", "a.txt"]);
                run_git(&work, &["commit", "-m", "work"]);
                let unpushed = inspect_sync(&work, Some(&base)).unwrap();
                assert_eq!(unpushed.uncommitted_files, 0);
                assert_eq!(unpushed.unpushed_commits, 1);
                assert_eq!(unpushed.branch.as_deref(), Some("agent/feature"));

                run_git(&work, &["push", "-u", "origin", "agent/feature"]);
                assert_eq!(inspect_sync(&work, Some(&base)), None);

                run_git(&work, &["checkout", "-b", "agent/cherry", &base]);
                std::fs::write(work.join("a.txt"), "three\n").unwrap();
                run_git(&work, &["add", "a.txt"]);
                run_git(&work, &["commit", "-m", "cherry"]);
                let cherry_sha = run_git(&work, &["rev-parse", "HEAD"]);
                run_git(&work, &["checkout", "main"]);
                run_git(&work, &["cherry-pick", &cherry_sha]);
                run_git(&work, &["push", "origin", "main"]);
                run_git(&work, &["checkout", "agent/cherry"]);
                assert_eq!(inspect_sync(&work, Some(&base)), None);
            }

            #[test]
            fn large_untracked_tree_does_not_overflow_status_or_hide_tracked_edits() {
                let (_tmp, _origin, work, base) = init_repo_with_origin();
                run_git(&work, &["checkout", "-b", "agent/untracked-heavy"]);
                let dir = work.join("untracked_dump");
                std::fs::create_dir_all(&dir).unwrap();
                for i in 0..1500 {
                    let name = format!("very-long-untracked-fixture-artifact-filename-{i:04}.tmp");
                    std::fs::write(dir.join(name), "").unwrap();
                }
                std::fs::write(work.join("a.txt"), "tracked edit\n").unwrap();
                let dirty = inspect_sync(&work, Some(&base)).unwrap();
                assert_eq!(dirty.uncommitted_files, 1);
            }

            #[test]
            fn unpushed_base_commit_with_zero_agent_commits_is_not_reported() {
                let (_tmp, _origin, work, _base) = init_repo_with_origin();
                std::fs::write(work.join("a.txt"), "local-base\n").unwrap();
                run_git(&work, &["add", "a.txt"]);
                run_git(&work, &["commit", "-m", "local base"]);
                let unpushed_base = run_git(&work, &["rev-parse", "HEAD"]);
                run_git(&work, &["checkout", "-b", "agent/from-local-base"]);
                assert_eq!(inspect_sync(&work, Some(&unpushed_base)), None);
            }

            #[test]
            fn repo_without_remote_reports_no_unpushed_commits() {
                let tmp = tempfile::tempdir().unwrap();
                let work = tmp.path().join("local");
                std::fs::create_dir_all(&work).unwrap();
                run_git(&work, &["init", "-b", "main"]);
                std::fs::write(work.join("a.txt"), "one\n").unwrap();
                run_git(&work, &["add", "a.txt"]);
                run_git(&work, &["commit", "-m", "initial"]);
                let base = run_git(&work, &["rev-parse", "HEAD"]);
                run_git(&work, &["checkout", "-b", "agent/local"]);
                std::fs::write(work.join("a.txt"), "two\n").unwrap();
                run_git(&work, &["add", "a.txt"]);
                run_git(&work, &["commit", "-m", "local commit"]);
                assert_eq!(inspect_sync(&work, Some(&base)), None);
            }
        }
    }
}
