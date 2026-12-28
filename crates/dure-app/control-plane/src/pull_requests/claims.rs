//! Claims are attribution for display and opt-in messages only. They prove
//! nothing about who owns a branch and must never authorize removal.
use super::*;
use dure_source_control::{Budget, GitReader, forge::is_argv_safe_branch};

fn repository(path: &str) -> Option<(String, Option<String>)> {
    let folder = Path::new(path);
    if !folder.is_absolute() || !folder.is_dir() {
        return None;
    }
    let dir = dure_git_checkout::locate_checkout(folder)
        .ok()?
        .git_common_dir;
    let default = GitReader::new(folder, Budget::new(Duration::from_secs(5), 4096))
        .read(&["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"])
        .ok()
        .and_then(|name| {
            name.trim()
                .strip_prefix("refs/remotes/origin/")
                .map(str::to_owned)
        });
    Some((dir, default))
}

pub(super) async fn active(
    store: &dyn PullRequestStore,
    now_ms: i64,
) -> Result<Vec<BranchRunV1>, DomainStoreErrorV1> {
    let candidates = store.branch_claims(now_ms - WATCH_WINDOW_MS).await?;
    if candidates.is_empty() {
        return Ok(vec![]);
    }
    Ok(tokio::task::spawn_blocking(move || {
        let mut folders = BTreeMap::new();
        let mut seen = BTreeSet::new();
        // Newest first. Only the registered folder is ever passed to Git.
        candidates
            .into_iter()
            .filter_map(|mut run| {
                let branch = run.branch.as_str();
                if !is_argv_safe_branch(branch)
                    || branch.contains(char::is_whitespace)
                    || matches!(branch, "(detached)" | "HEAD")
                {
                    return None;
                }
                let (dir, default) = folders
                    .entry(run.checkout_path.clone())
                    .or_insert_with(|| repository(&run.checkout_path))
                    .as_ref()?;
                if dir != &run.git_common_dir
                    || default
                        .as_deref()
                        .map_or(matches!(branch, "main" | "master"), |name| branch == name)
                    || !seen.insert((dir.clone(), run.branch.clone()))
                {
                    return None;
                }
                run.git_common_dir.clone_from(dir);
                Some(run)
            })
            .collect()
    })
    .await
    .unwrap_or_default())
}
