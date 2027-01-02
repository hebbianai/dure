//! Brings the branch a cloud agent pushed into the project (#4429).
use super::*;
use dure_app::{
    AgentCloudRepositoryV1 as Repository, AgentCloudResultStateV1 as State, AgentCloudResultV1,
};
use process::git_fetch;
use std::collections::HashSet;
use std::time::Duration;

mod addresses;
pub use addresses::personal_address;

/// The commit Dure last gave the project's branch. It says that the commit came
/// from `origin`, also once the branch there is gone, and that nobody else has
/// moved the project's branch while the two are the same.
const GIVEN: &str = "refs/dure/cloud";
/// Where a fetch lands until it is compared.
const FETCHED: &str = "refs/dure/cloud-fetch";

/// The longest the fetch and local branch update take.
const LIMIT: Duration = Duration::from_secs(90);

/// Makes the project's `branch` the one on `origin`, only if that is exactly
/// `commit`. A branch that is checked out, or that holds commits of somebody
/// else, stays as it is.
pub(crate) async fn bring_branch(
    project_root: &Path,
    branch: &str,
    commit: &str,
    repository: Repository,
    reported: HashSet<String>,
) -> AgentCloudResultV1 {
    let check = repository != Repository::Private;
    let brought = bring(project_root, branch, commit, check);
    let (state, default) = match tokio::time::timeout(LIMIT, brought).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) | Err(_) => (State::NotFetched, None),
    };
    let mut result = AgentCloudResultV1 {
        branch: branch.to_owned(),
        commit: commit.to_owned(),
        state,
        address_warning: None,
    };
    if check && matches!(state, State::Here | State::CheckedOut | State::OwnCommits) {
        let root = project_root.to_owned();
        let branch = branch.to_owned();
        let commit = commit.to_owned();
        result.address_warning = tokio::task::spawn_blocking(move || {
            addresses::check(
                &root,
                &branch,
                &commit,
                default.as_deref(),
                repository,
                &reported,
            )
        })
        .await
        .ok()
        .flatten();
    }
    result
}

async fn bring(
    project_root: &Path,
    branch: &str,
    commit: &str,
    check: bool,
) -> Result<(State, Option<String>), WorkspaceFailure> {
    validate_branch(project_root, branch).await?;
    let local = format!("refs/heads/{branch}");
    let given = format!("{GIVEN}/{branch}");
    let fetched = format!("{FETCHED}/{branch}");
    let agent = format!("+{local}:{fetched}");
    let base = format!("refs/dure/cloud-default/{branch}");
    // HEAD follows origin's current default even if the clone is days behind.
    // An unborn or unavailable HEAD must not prevent the agent fetch.
    let both = check
        && git_fetch(project_root, &agent, Some(&format!("+HEAD:{base}")))
            .await
            .is_ok_and(|output| output.status.success());
    // Read and deleted before anything can return, so the ref never stays. The
    // commit is enough for the check that follows.
    let mut default = None;
    if check {
        let reference = if both {
            &base
        } else {
            "refs/remotes/origin/HEAD"
        };
        default = read_ref(project_root, reference).await.ok().flatten();
        let _ = git_output(project_root, ["update-ref", "-d", &base], None).await;
    }
    if !both
        && !git_fetch(project_root, &agent, None)
            .await?
            .status
            .success()
    {
        return Ok((State::NotFetched, None));
    }
    let found = read_ref(project_root, &fetched).await?;
    git_output(project_root, ["update-ref", "-d", &fetched], None).await?;
    if found.as_deref() != Some(commit) {
        return Ok((State::Different, None));
    }
    let state = move_branch(project_root, &local, &given, commit).await?;
    Ok((state, default))
}

async fn move_branch(
    project_root: &Path,
    local: &str,
    given: &str,
    commit: &str,
) -> Result<State, WorkspaceFailure> {
    let before = read_ref(project_root, local).await?;
    let change = match &before {
        Some(at) if at == commit => String::new(),
        Some(at) => {
            // An agent may also amend what it pushed before.
            let untouched = read_ref(project_root, given).await?.as_ref() == Some(at);
            if !untouched && !is_ancestor(project_root, at, commit).await? {
                return Ok(State::OwnCommits);
            }
            let checked_out = list_worktrees(project_root)
                .await?
                .iter()
                .any(|entry| entry.branch_ref.as_deref() == Some(local));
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
    let after = read_ref(project_root, local).await?;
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
