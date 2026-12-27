//! Brings the branch a cloud agent pushed into the project (#4429).
use super::*;
use dure_app::AgentCloudResultStateV1 as State;
use process::git_fetch;
use std::time::Duration;

/// What was fetched stays under this name: it says that these commits came
/// from `origin`, also once the branch there is gone.
const FETCHED: &str = "refs/dure/cloud";

/// The longest [`bring_branch`] takes, so that a caller can wait for its end.
pub(crate) const BRING_BRANCH_LIMIT: Duration = Duration::from_secs(90);

/// Makes the project's `branch` the one on `origin`, only if that is exactly
/// `commit`. A branch the project already has moves forward alone: one that is
/// checked out, or that holds other commits, stays as it is.
pub(crate) async fn bring_branch(project_root: &Path, branch: &str, commit: &str) -> State {
    match tokio::time::timeout(BRING_BRANCH_LIMIT, bring(project_root, branch, commit)).await {
        Ok(Ok(state)) => state,
        Ok(Err(_)) | Err(_) => State::NotFetched,
    }
}

async fn bring(project_root: &Path, branch: &str, commit: &str) -> Result<State, WorkspaceFailure> {
    validate_branch(project_root, branch).await?;
    let local = format!("refs/heads/{branch}");
    let fetched = format!("{FETCHED}/{branch}");
    if !git_fetch(project_root, &format!("+{local}:{fetched}"))
        .await?
        .status
        .success()
    {
        return Ok(State::NotFetched);
    }
    if read_ref(project_root, &fetched).await?.as_deref() != Some(commit) {
        return Ok(State::Different);
    }
    let change = match read_ref(project_root, &local).await? {
        Some(at) if at == commit => return Ok(State::Here),
        Some(at) => {
            let checked_out = list_worktrees(project_root)
                .await?
                .iter()
                .any(|entry| entry.branch_ref.as_deref() == Some(local.as_str()));
            let forward = ["merge-base", "--is-ancestor", at.as_str(), commit];
            if checked_out
                || !git_output(project_root, forward, None)
                    .await?
                    .status
                    .success()
            {
                return Ok(State::LocalKept);
            }
            format!("update {local} {commit} {at}")
        }
        None => format!("create {local} {commit}"),
    };
    // The change names what the branch was, so one made meanwhile wins.
    let changed = git_output(
        project_root,
        ["update-ref", "--stdin"],
        Some(format!("{change}\n").as_bytes()),
    )
    .await?;
    Ok(if changed.status.success() {
        State::Here
    } else {
        State::LocalKept
    })
}
