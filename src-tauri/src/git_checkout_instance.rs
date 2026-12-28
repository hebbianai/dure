use dure_git_checkout::{GitCheckoutCaptureRequestV1, GitCheckoutRemovalRequestV1};
pub use dure_git_checkout::{
    GitCheckoutInstanceError, GitCheckoutInstanceV1, GitCheckoutPathObservationV1,
    GitCheckoutReclaimOutcome, GitCheckoutReclaimScan, GitCheckoutRemovalPolicyV1,
    GitCheckoutRemovalReceiptV1, GitCheckoutStorage,
};

/// One confirmation removes at most this many checkouts.
const MAX_RECLAIM_BATCH: usize = 1024;

#[tauri::command(async)]
pub fn locate_git_checkout_paths(
    paths: Vec<String>,
) -> Result<Vec<Option<GitCheckoutPathObservationV1>>, GitCheckoutInstanceError> {
    dure_git_checkout::locate_checkouts(&paths)
}

#[tauri::command(async)]
pub fn capture_git_checkout_instance(
    repo: String,
    worktree_path: String,
) -> Result<GitCheckoutInstanceV1, GitCheckoutInstanceError> {
    dure_git_checkout::capture_git_checkout_instance(&GitCheckoutCaptureRequestV1 {
        repository_path: repo,
        checkout_path: worktree_path,
    })
}

#[tauri::command]
pub async fn remove_git_checkout_instance<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    repo: String,
    instance: GitCheckoutInstanceV1,
    policy: GitCheckoutRemovalPolicyV1,
) -> Result<GitCheckoutRemovalReceiptV1, GitCheckoutInstanceError> {
    crate::session_checkout::reconcile_checkout(
        app,
        dure_app::GitCheckoutRegistrationV1 {
            repository_path: repo.clone(),
            instance: instance.clone(),
        },
    )
    .await
    .map_err(|error| match error {
        dure_session_runtime::SessionCheckoutError::Checkout(error) => error,
        error => GitCheckoutInstanceError {
            code: "worktree_remove_failed",
            message: error.to_string(),
        },
    })?;
    tauri::async_runtime::spawn_blocking(move || {
        let removed =
            dure_git_checkout::remove_git_checkout_instance(&GitCheckoutRemovalRequestV1 {
                repository_path: repo,
                instance,
                policy,
            });
        prune_worktree_trust();
        removed
    })
    .await
    .map_err(|error| GitCheckoutInstanceError {
        code: "worktree_remove_failed",
        message: error.to_string(),
    })?
}

/// Takes back the folder trust Dure carried to worktrees that are gone now. What
/// can't be taken back here, the backend tries again.
fn prune_worktree_trust() {
    #[cfg(unix)]
    if let Err(error) = crate::app_home::app_root_resolution().and_then(|(dure_home, _)| {
        let home = dirs::home_dir().ok_or("home directory is unavailable")?;
        dure_provider_profile::prune_worktree_trust(&dure_home, &home)
    }) {
        eprintln!("worktree trust not removed: {error}");
    }
}

/// The linked worktrees the product created for one local project, each with
/// whether it may be removed and why not. `protected_roots` are every local
/// project folder the person registered; a worktree holding one is kept.
/// Read-only.
#[tauri::command(async)]
pub fn scan_reclaimable_worktrees(
    repo: String,
    protected_roots: Vec<std::path::PathBuf>,
) -> Result<GitCheckoutReclaimScan, GitCheckoutInstanceError> {
    dure_git_checkout::scan_reclaimable_checkouts(std::path::Path::new(&repo), &protected_roots)
}

/// Every checkout of one local project with its build output, the free space
/// of its volume, and for each worktree the product created whether it may
/// be removed and why, for Settings → Storage. Walks only when asked, at
/// background priority. Read-only.
#[tauri::command(async)]
pub fn inspect_checkout_storage(
    repo: String,
    protected_roots: Vec<std::path::PathBuf>,
) -> Result<GitCheckoutStorage, GitCheckoutInstanceError> {
    dure_git_checkout::inspect_checkout_storage(std::path::Path::new(&repo), &protected_roots)
}

/// Remove the offered checkouts one by one, each re-checked first. Outcomes
/// come back in request order; one refusal never stops the rest.
#[tauri::command(async)]
pub fn reclaim_worktrees(
    repo: String,
    instances: Vec<GitCheckoutInstanceV1>,
    protected_roots: Vec<std::path::PathBuf>,
    include_ignored: Option<Vec<String>>,
) -> Result<Vec<GitCheckoutReclaimOutcome>, GitCheckoutInstanceError> {
    let include_ignored = include_ignored.unwrap_or_default();
    if instances.len() > MAX_RECLAIM_BATCH || include_ignored.len() > MAX_RECLAIM_BATCH {
        return Err(GitCheckoutInstanceError {
            code: "worktree_request_invalid",
            message: "too many checkouts in one reclaim request".to_owned(),
        });
    }
    let repository = std::path::Path::new(&repo);
    let outcomes = instances
        .iter()
        .map(|instance| {
            dure_git_checkout::reclaim_checkout(
                repository,
                instance,
                &protected_roots,
                &include_ignored,
            )
        })
        .collect();
    prune_worktree_trust();
    Ok(outcomes)
}

const MAX_AUTO_REMOVE_REPOS: usize = 256;

fn auto_remove_dure_home() -> Result<std::path::PathBuf, GitCheckoutInstanceError> {
    crate::app_home::app_root_resolution()
        .map(|(home, _)| home)
        .map_err(|message| GitCheckoutInstanceError {
            code: "worktree_auto_remove_unavailable",
            message,
        })
}

/// Reads per-project automatic finished-worktree removal preferences and
/// quiet last-removed summaries for Settings → Storage (#4806).
#[tauri::command(async)]
pub fn read_worktree_auto_remove(
    repos: Vec<String>,
) -> Result<
    std::collections::BTreeMap<
        String,
        dure_git_checkout::auto_remove::WorktreeAutoRemoveProjectState,
    >,
    GitCheckoutInstanceError,
> {
    if repos.len() > MAX_AUTO_REMOVE_REPOS {
        return Err(GitCheckoutInstanceError {
            code: "worktree_request_invalid",
            message: "too many repositories in auto-remove read request".to_owned(),
        });
    }
    let dure_home = auto_remove_dure_home()?;
    Ok(dure_git_checkout::auto_remove::project_states(
        &dure_home, &repos,
    ))
}

/// Turns per-project automatic finished-worktree removal on or off (#4806).
/// Exposed only as a desktop Tauri command so only the person in the app can
/// enable it.
#[tauri::command(async)]
pub fn set_worktree_auto_remove(
    repo: String,
    enabled: bool,
) -> Result<dure_git_checkout::auto_remove::WorktreeAutoRemoveProjectState, GitCheckoutInstanceError>
{
    let dure_home = auto_remove_dure_home()?;
    dure_git_checkout::auto_remove::update_pref(&dure_home, std::path::Path::new(&repo), |pref| {
        pref.enabled = enabled;
        if enabled {
            pref.offer_dismissed = true;
        }
    })
}

/// Records that the person dismissed the one-time in-place auto-remove offer
/// for this project without turning it on (#4806).
#[tauri::command(async)]
pub fn dismiss_worktree_auto_remove_offer(
    repo: String,
) -> Result<dure_git_checkout::auto_remove::WorktreeAutoRemoveProjectState, GitCheckoutInstanceError>
{
    let dure_home = auto_remove_dure_home()?;
    dure_git_checkout::auto_remove::update_pref(&dure_home, std::path::Path::new(&repo), |pref| {
        pref.offer_dismissed = true;
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkout_location_requests_are_bounded_absolute_batches() {
        assert_eq!(
            locate_git_checkout_paths(vec![]).unwrap_err().code,
            "worktree_request_invalid"
        );
        assert_eq!(
            locate_git_checkout_paths(vec!["relative".to_string()])
                .unwrap_err()
                .code,
            "worktree_request_invalid"
        );
        assert_eq!(
            locate_git_checkout_paths(vec!["/tmp".to_string(); 257])
                .unwrap_err()
                .code,
            "worktree_request_invalid"
        );
    }

    #[test]
    fn auto_remove_read_requests_are_bounded() {
        assert_eq!(
            read_worktree_auto_remove(vec!["/tmp".to_string(); 257])
                .unwrap_err()
                .code,
            "worktree_request_invalid"
        );
    }
}
