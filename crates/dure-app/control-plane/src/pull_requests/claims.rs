//! Claims are attribution for display and opt-in messages only. They prove
//! nothing about who owns a branch and must never authorize removal.
use super::*;
use dure_app::AgentIdV1;
use dure_source_control::{Budget, GitReader, ReadFailure, forge::is_argv_safe_branch};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

#[derive(Debug, Default)]
pub(super) struct Cache {
    learned: Mutex<Learned>,
    folders: Arc<Mutex<BTreeMap<String, Folder>>>,
}

#[derive(Debug)]
struct Folder {
    marker: PathBuf,
    modified: Option<SystemTime>,
    origin_head: Option<SystemTime>,
    dir: String,
    default: Option<String>,
}

fn modified(path: &Path) -> Option<SystemTime> {
    path.metadata().ok()?.modified().ok()
}

fn origin_head(dir: &str) -> Option<SystemTime> {
    modified(&Path::new(dir).join("refs/remotes/origin/HEAD"))
}

fn repository(folder: &Path, marker: PathBuf) -> Option<Folder> {
    let dir = dure_git_checkout::locate_checkout(folder)
        .ok()?
        .git_common_dir;
    let default = match GitReader::new(folder, Budget::new(Duration::from_secs(5), 4096)).read(&[
        "symbolic-ref",
        "--quiet",
        "refs/remotes/origin/HEAD",
    ]) {
        Ok(name) => name
            .trim()
            .strip_prefix("refs/remotes/origin/")
            .map(str::to_owned),
        Err(ReadFailure::Exited { code: Some(1), .. }) => None,
        Err(_) => return None,
    };
    Some(Folder {
        modified: modified(&marker),
        marker,
        origin_head: origin_head(&dir),
        dir,
        default,
    })
}

fn resolves(folders: &mut BTreeMap<String, Folder>, run: &BranchRunV1) -> bool {
    let path = Path::new(&run.checkout_path);
    if !path.is_absolute() || !path.is_dir() {
        folders.remove(&run.checkout_path);
        return false;
    }
    let Some(marker) = path.canonicalize().ok().and_then(|root| {
        root.ancestors()
            .map(|p| p.join(".git"))
            .find(|p| p.exists())
    }) else {
        folders.remove(&run.checkout_path);
        return false;
    };
    // Only the registered folder goes to Git. A failed read is not a release:
    // keep the last successful answer for this checkout and retry next time.
    let cached = folders
        .get(&run.checkout_path)
        .filter(|old| old.marker == marker);
    let unchanged = cached.is_some_and(|old| {
        old.modified == modified(&marker) && old.origin_head == origin_head(&old.dir)
    });
    if !unchanged && let Some(folder) = repository(path, marker.clone()) {
        folders.insert(run.checkout_path.clone(), folder);
    }
    folders.get(&run.checkout_path).is_some_and(|folder| {
        folder.marker == marker
            && folder.dir == run.git_common_dir
            && folder
                .default
                .as_deref()
                .map_or(!matches!(run.branch.as_str(), "main" | "master"), |name| {
                    run.branch != name
                })
    })
}

impl Cache {
    pub(super) fn learned(&self) -> std::sync::MutexGuard<'_, Learned> {
        self.learned.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // Single-agent reads use the observer's last verified ownership for
    // competing claims. They never resolve another agent's folder.
    pub(super) fn taken_by(&self, claim: &BranchRunV1) -> Option<AgentIdV1> {
        self.learned()
            .claims
            .iter()
            .find(|other| {
                other.agent_id != claim.agent_id
                    && other.git_common_dir == claim.git_common_dir
                    && other.branch == claim.branch
                    && other.started_at_ms >= claim.started_at_ms
            })
            .map(|other| other.agent_id.clone())
    }

    pub(super) async fn active(
        &self,
        store: &dyn PullRequestStore,
        now_ms: i64,
        agent: Option<&AgentIdV1>,
    ) -> Result<Vec<(BranchRunV1, i64)>, DomainStoreErrorV1> {
        let mut candidates = store.branch_claims(now_ms - WATCH_WINDOW_MS, agent).await?;
        {
            let learned = self.learned();
            candidates.retain(|(run, _)| {
                let branch = run.branch.as_str();
                learned.eligible(run)
                    && is_argv_safe_branch(branch)
                    && !branch.contains(char::is_whitespace)
                    && !matches!(branch, "(detached)" | "HEAD")
            });
        }
        if candidates.is_empty() {
            return Ok(candidates);
        }
        let folders = self.folders.clone();
        let all = agent.is_none();
        tokio::task::spawn_blocking(move || {
            let mut folders = folders.lock().unwrap_or_else(PoisonError::into_inner);
            if all {
                let paths: BTreeSet<_> = candidates.iter().map(|(c, _)| &c.checkout_path).collect();
                folders.retain(|path, _| paths.contains(path));
            }
            // Newest first, after excluding claims from unrelated folders.
            let mut seen = BTreeSet::new();
            candidates.retain(|(run, _)| {
                resolves(&mut folders, run)
                    && seen.insert((run.git_common_dir.clone(), run.branch.clone()))
            });
            candidates
        })
        .await
        .map_err(|_| DomainStoreErrorV1::Busy {
            operation: "resolve_branch_claims",
        })
    }
}
