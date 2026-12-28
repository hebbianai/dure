use super::codeowners::Owners;
use hebbian_bounded_process::CommandSpec;
use std::path::Path;
use std::time::{Duration, Instant};

fn valid(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn review_command(checkout: &Path) -> CommandSpec {
    let mut cmd = super::git_process::git_command(checkout);
    cmd.env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .args(["-c", "protocol.allow=never"]);
    cmd
}

fn output(mut cmd: CommandSpec, args: &[&str], end: Instant) -> Option<String> {
    cmd.args(args);
    let out = hebbian_bounded_process::run(
        &cmd,
        end.checked_duration_since(Instant::now())?,
        3 * 1024 * 1024,
    )
    .ok()?;
    if !out.status.success() || out.exceeded_limit {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

fn owners(checkout: &Path, base: &str, end: Instant) -> Option<Option<Owners>> {
    let files = [".github/CODEOWNERS", "CODEOWNERS", "docs/CODEOWNERS"];
    let tree = output(
        review_command(checkout),
        &[
            "ls-tree",
            "--full-tree",
            "-z",
            base,
            "--",
            files[0],
            files[1],
            files[2],
        ],
        end,
    )?;
    for file in files {
        if let Some(entry) = tree.split('\0').find(|s| s.ends_with(&format!("\t{file}"))) {
            if !entry.starts_with("100") {
                return None;
            }
            let text = output(
                review_command(checkout),
                &["cat-file", "blob", &format!("{base}:{file}")],
                end,
            )?;
            return Some(Some(Owners::parse(&text)));
        }
    }
    Some(None)
}

/// The project's default base for display. Each review uses its actual target.
pub fn review_paths(checkout: &Path) -> Vec<String> {
    let end = Instant::now() + Duration::from_secs(5);
    let rules = super::disposable::default_branch_tips(checkout)
        .ok()
        .and_then(|refs| owners(checkout, refs.first()?, end));
    match rules {
        Some(Some(owners)) => owners.paths(),
        Some(None) => vec!["all files (no CODEOWNERS)".into()],
        None => vec!["all files (Git could not read the base branch)".into()],
    }
}

/// Only a complete comparison can exempt a pull request. With rename
/// detection off a move is a deletion and an addition, so both names count.
pub fn changes_owned_file(checkout: &Path, base: &str, branch: &str, head: &str) -> bool {
    let end = Instant::now() + Duration::from_secs(5);
    let compare = || {
        if !valid(base) || !valid(head) {
            return None;
        }
        // A partial checkout may not have the forge's latest base. Pin
        // its tracking ref once so both reads compare the same local commit.
        let tracked;
        let (base, rules) = if let Some(rules) = owners(checkout, base, end) {
            (base, rules)
        } else {
            if output(review_command(checkout), &["cat-file", "-e", base], end).is_some() {
                return None;
            }
            tracked = output(
                review_command(checkout),
                &[
                    "show-ref",
                    "--verify",
                    "--hash",
                    &format!("refs/remotes/origin/{branch}"),
                ],
                end,
            )?;
            let id = tracked.trim();
            if !valid(id) {
                return None;
            }
            (id, owners(checkout, id, end)?)
        };
        let names = output(
            review_command(checkout),
            &[
                "diff",
                "--name-only",
                "-z",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=none",
                "--merge-base",
                base,
                head,
                "--",
            ],
            end,
        )?;
        Some(
            names
                .split_terminator('\0')
                .any(|name| rules.as_ref().is_none_or(|r| r.owns(name))),
        )
    };
    compare().unwrap_or(true)
}

/// Git proves the resulting tree is the clean merge of these ordered parents
/// and the second is on the remote base. We trust the author's object store.
/// This helps agents that follow the rules and proves nothing against an
/// author who forges objects. Git also cannot say who made the merge or how.
pub fn clean_review_merge(
    checkout: &Path,
    scratch: &Path,
    approved: &str,
    head: &str,
    remote_base: &str,
) -> Option<(String, String)> {
    if ![approved, head, remote_base].into_iter().all(valid) {
        return None;
    }
    let end = Instant::now() + Duration::from_secs(5);
    let run = |args: &[&str], objects: Option<&std::ffi::OsStr>| {
        let mut cmd = review_command(checkout);
        if let Some(alternate) = objects {
            cmd.env("GIT_DIR", scratch)
                .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", alternate);
        }
        output(cmd, args, end).map(|s| s.trim_end().to_owned())
    };
    let path = run(
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ],
        None,
    )?;
    let alternate = std::env::join_paths([path]).ok()?;
    // Write only into an isolated object store. Do not run local merge
    // drivers, consult replacement refs, or let a partial clone fetch.
    let format = if head.len() == 40 {
        "--object-format=sha1"
    } else {
        "--object-format=sha256"
    };
    run(&["init", "--bare", "--template=", format], Some(&alternate))?;
    let git = |args: &[&str]| run(args, Some(&alternate));
    let raw = git(&["cat-file", "commit", head])?;
    let mut lines = raw.lines();
    let tree = lines.next()?.strip_prefix("tree ")?;
    let first = lines.next()?.strip_prefix("parent ")?;
    let second = lines.next()?.strip_prefix("parent ")?;
    if first != approved || !valid(second) || lines.next()?.starts_with("parent ") {
        return None;
    }
    git(&["merge-base", "--is-ancestor", second, remote_base])?;
    let merged = git(&["merge-tree", "--write-tree", approved, second])?;
    (merged == tree).then(|| (second.into(), merged))
}

#[cfg(test)]
mod review_tests {
    use super::*;
    #[test]
    fn pull_request_only_an_exact_merge_from_the_remote_base_carries_a_yes() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(dir)
                .args([
                    "-c",
                    "user.name=Example",
                    "-c",
                    "user.email=example@example.com",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {:?}", out.stderr);
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        let commit = |file: &str| {
            std::fs::write(dir.join(file), file).unwrap();
            git(&["add", file]);
            git(&["commit", "-qm", file]);
            git(&["rev-parse", "HEAD"])
        };
        git(&["init", "-q", "-b", "main"]);
        let root = commit("initial");
        git(&["checkout", "-qb", "topic"]);
        let approved = commit("feature");
        git(&["checkout", "-q", "main"]);
        let base = commit("base");
        let tip = commit("later");
        git(&["checkout", "-q", "topic"]);
        git(&["merge", "--no-edit", &base]);
        let merged = git(&["rev-parse", "HEAD"]);
        let tree = git(&["rev-parse", "HEAD^{tree}"]);
        let objects = tempfile::tempdir().unwrap();
        let proof = |head: &str, remote: &str| {
            clean_review_merge(dir, objects.path(), &approved, head, remote)
        };
        assert_eq!(proof(&merged, &tip), Some((base.clone(), tree.clone())));
        assert_eq!(proof(&merged, &root), None, "foreign second parent");
        let reversed = git(&[
            "commit-tree",
            &tree,
            "-p",
            &base,
            "-p",
            &approved,
            "-m",
            "reverse",
        ]);
        assert_eq!(proof(&reversed, &tip), None);
        let edited = git(&[
            "commit-tree",
            "main^{tree}",
            "-p",
            &approved,
            "-p",
            &base,
            "-m",
            "hand edit",
        ]);
        assert_eq!(proof(&edited, &tip), None);
        let rebased = git(&["commit-tree", &tree, "-p", &base, "-m", "rebase"]);
        assert_eq!(proof(&rebased, &tip), None);
        assert_eq!(proof(&"e".repeat(40), &tip), None);
        assert_eq!(git(&["status", "--porcelain"]), "");
        assert_eq!(git(&["rev-parse", "HEAD"]), merged);
    }
}
