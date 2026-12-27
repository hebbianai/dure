//! Brings the branch a cloud agent pushed into the project (#4429).
use super::*;
use dure_app::AgentCloudResultStateV1 as State;
use process::git_fetch;
use std::time::Duration;

/// The commit Dure last gave the project's branch. It says that the commit came
/// from `origin`, also once the branch there is gone, and that nobody else has
/// moved the project's branch while the two are the same.
const GIVEN: &str = "refs/dure/cloud";
/// Where a fetch lands until it is compared.
const FETCHED: &str = "refs/dure/cloud-fetch";

/// The longest [`bring_branch`] takes.
const LIMIT: Duration = Duration::from_secs(90);

/// Makes the project's `branch` the one on `origin`, only if that is exactly
/// `commit`. A branch that is checked out, or that holds commits of somebody
/// else, stays as it is.
pub(crate) async fn bring_branch(project_root: &Path, branch: &str, commit: &str) -> State {
    match tokio::time::timeout(LIMIT, bring(project_root, branch, commit)).await {
        Ok(Ok(state)) => state,
        Ok(Err(_)) | Err(_) => State::NotFetched,
    }
}

async fn bring(project_root: &Path, branch: &str, commit: &str) -> Result<State, WorkspaceFailure> {
    validate_branch(project_root, branch).await?;
    let local = format!("refs/heads/{branch}");
    let given = format!("{GIVEN}/{branch}");
    let fetched = format!("{FETCHED}/{branch}");
    let fetch = git_fetch(project_root, &format!("+{local}:{fetched}")).await?;
    if !fetch.status.success() {
        return Ok(State::NotFetched);
    }
    let found = read_ref(project_root, &fetched).await?;
    git_output(project_root, ["update-ref", "-d", &fetched], None).await?;
    if found.as_deref() != Some(commit) {
        return Ok(State::Different);
    }
    let before = read_ref(project_root, &local).await?;
    let change = match &before {
        Some(at) if at == commit => String::new(),
        Some(at) => {
            // An agent may also amend what it pushed before.
            let untouched = read_ref(project_root, &given).await?.as_ref() == Some(at);
            if !untouched && !is_ancestor(project_root, at, commit).await? {
                return Ok(State::OwnCommits);
            }
            let checked_out = list_worktrees(project_root)
                .await?
                .iter()
                .any(|entry| entry.branch_ref.as_deref() == Some(local.as_str()));
            if checked_out {
                return Ok(State::CheckedOut);
            }
            format!("update {local} {commit} {at}\n")
        }
        None => format!("create {local} {commit}\n"),
    };
    // The change names what the branch was, so one made meanwhile wins.
    let changed = git_output(
        project_root,
        ["update-ref", "--stdin"],
        Some(format!("{change}update {given} {commit}\n").as_bytes()),
    )
    .await?;
    if changed.status.success() {
        return Ok(State::Here);
    }
    let after = read_ref(project_root, &local).await?;
    Ok(if after.is_some() && after != before {
        State::OwnCommits
    } else {
        // Such as a branch whose name is the first part of this one.
        State::NotFetched
    })
}

async fn is_ancestor(
    project_root: &Path,
    earlier: &str,
    later: &str,
) -> Result<bool, WorkspaceFailure> {
    let arguments = ["merge-base", "--is-ancestor", earlier, later];
    let output = git_output(project_root, arguments, None).await?;
    Ok(output.status.success())
}
