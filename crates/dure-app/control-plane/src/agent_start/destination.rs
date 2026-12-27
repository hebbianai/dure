//! Whether a new task can run in the cloud, for a start that leaves the place
//! to Dure (#4429). A read: the start that follows is an ordinary one.
use super::*;
use crate::claude_structured_runtime::cloud as claude;
use crate::managed_structured_runtime::cloud;
use crate::provider_login_observation::ProviderLoginObservationV1;
use dure_app::{AgentExecutionProfileV1, AgentSpawnWorktreePolicyV1, ProviderIdV1};
use dure_source_control::{Budget, GitReader};
use serde::Serialize;
use std::time::Duration;

pub(crate) const CHOOSE_PLACE: &str = "agent_spawn.choose_place";

/// What a login must have left for a task nobody sent there by name.
const ROOM_PERCENT: f64 = 15.0;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    idempotency_key: String,
    provider_id: ProviderIdV1,
    execution_profile: AgentExecutionProfileV1,
    /// The person or agent named the account, so no other may take the task.
    account_fixed: bool,
    place: Place,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Destination {
    #[serde(rename_all = "camelCase")]
    Cloud {
        #[serde(skip_serializing_if = "Option::is_none")]
        environment_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        left_percent: Option<u8>,
        #[serde(skip_serializing_if = "Option::is_none")]
        resets_at_ms: Option<i64>,
    },
    Here {
        why: Why,
    },
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
enum Why {
    /// The same start was planned here before.
    Planned,
    /// Dure starts nothing in a cloud of this provider.
    Provider,
    /// The project has no repository on GitHub, where the cloud takes it from.
    Repository,
    /// Git couldn't say what the cloud would see.
    Unreadable,
    /// The cloud wouldn't see these.
    Unpublished { files: usize, commits: usize },
    /// Pushed, but not to the branch the cloud starts from.
    Branch { name: String, commits: usize },
    /// No cloud task of this project ran with this login yet, so nothing shows
    /// that one of its environments is for this project.
    Unused,
    /// Something is missing that the start itself would be refused for.
    Setup { code: String },
    /// No login that can run the project there has room.
    Room,
}

pub(crate) async fn choose_place(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let request: Request = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if request.schema_version != 1 {
        return Err(invalid());
    }
    request
        .execution_profile
        .validate()
        .map_err(|_| invalid())?;
    let chosen = match choose(state, &request).await? {
        Ok(cloud) => cloud,
        Err(why) => Destination::Here { why },
    };
    let mut answer = json!({ "schemaVersion": 1 });
    answer["destination"] = json!(chosen);
    Ok(answer)
}

async fn choose(
    state: &ServiceState,
    request: &Request,
) -> Result<Result<Destination, Why>, BackendDispatchError> {
    let (provider, login) = (&request.provider_id, &request.execution_profile);
    // A repeated start keeps its place, whatever changed since.
    if let Some(planned) = state
        .store
        .agent_spawn_receipt_by_idempotency_key(&request.idempotency_key)
        .await
        .map_err(crate::agent_spawn_support::store_error)?
    {
        return Ok(match planned.plan.request.worktree {
            AgentSpawnWorktreePolicyV1::Cloud { environment_id } => Ok(Destination::Cloud {
                environment_id,
                left_percent: None,
                resets_at_ms: None,
            }),
            _ => Err(Why::Planned),
        });
    }
    if !matches!(provider.as_str(), "claude" | "codex") {
        return Ok(Err(Why::Provider));
    }
    let Some(resolved) = place::lookup(state, &request.place).await? else {
        return Ok(Err(Why::Repository));
    };
    let root = resolved.project.root().to_path_buf();
    let seen = tokio::task::spawn_blocking({
        let root = root.clone();
        move || published(&root)
    })
    .await
    .unwrap_or(Err(Why::Unreadable));
    if let Err(why) = seen {
        return Ok(Err(why));
    }
    let setup = |code: String| Ok(Err(Why::Setup { code }));
    let Some(runtime) = state.structured_runtimes.resolve(provider) else {
        return setup("cloud_runtime_unsupported".into());
    };
    if let Err(error) = runtime.cloud_preflight().await {
        return setup(error.code);
    }
    let environment_id = if provider.as_str() == "codex" {
        let runs = state
            .store
            .recent_cloud_runs(provider, login, Some(&resolved.project.projection().id))
            .await
            .map_err(|_| invalid())?;
        let Some(run) = runs.into_iter().next() else {
            return Ok(Err(Why::Unused));
        };
        match run.plan.request.worktree {
            AgentSpawnWorktreePolicyV1::Cloud { environment_id } => environment_id,
            _ => return Ok(Err(Why::Unused)),
        }
    } else {
        if let Err(error) = claude::checkout(&root).await {
            return setup(error.code);
        }
        None
    };
    let now = crate::now_ms().map_err(|_| invalid())?;
    let observe = |login: AgentExecutionProfileV1| async move {
        state
            .credential_profiles
            .observe_profile_login(provider, &login, now)
            .await
    };
    let own = observe(login.clone()).await;
    let mut left = None;
    if has_room(own.as_ref(), now) {
        left = own.and_then(|login| login.week_left(None, now));
        if provider.as_str() == "claude"
            && let Err(error) = trusts(state, provider, login, &root).await?
        {
            return setup(error);
        }
    } else {
        // Only Claude's start can take another login: a Codex environment
        // belongs to its own. The start then chooses it by the same order.
        if provider.as_str() != "claude" || request.account_fixed {
            return Ok(Err(Why::Room));
        }
        let other =
            crate::agent_spawn_preview::candidate(state, provider, login, None, None, now, None)
                .await
                .map(|account| account.execution_profile());
        let Some(other) = other else {
            return Ok(Err(Why::Room));
        };
        if !has_room(observe(other.clone()).await.as_ref(), now)
            || trusts(state, provider, &other, &root).await?.is_err()
        {
            return Ok(Err(Why::Room));
        }
    }
    let (left_percent, resets_at_ms) = left.unzip();
    Ok(Ok(Destination::Cloud {
        environment_id: environment_id.filter(|id| cloud::validate(provider, Some(id)).is_ok()),
        left_percent,
        resets_at_ms: resets_at_ms.flatten(),
    }))
}

/// Whether Claude sends the folder with this login without asking first.
async fn trusts(
    state: &ServiceState,
    provider: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
    root: &Path,
) -> Result<Result<(), String>, BackendDispatchError> {
    let profile = state
        .credential_profiles
        .resolve(provider, login)
        .await
        .map_err(|error| BackendDispatchError::terminal(error.code()))?;
    let directory = profile.as_ref().map(|profile| profile.directory());
    Ok(claude::trusted(root, directory)
        .await
        .map_err(|error| error.code))
}

/// A login without a reading may be used: nothing says that it is near a limit.
fn has_room(login: Option<&ProviderLoginObservationV1>, now: i64) -> bool {
    login.is_none_or(|login| {
        let near = login
            .limit_reading()
            .and_then(|(used, _)| used)
            .is_some_and(|used| 100.0 - used < ROOM_PERCENT)
            && login.limit_resets_at_ms().is_none_or(|at| at > now);
        let week = login.week_left(None, now);
        login.launch_limit(None, now).is_none()
            && !near
            && week.is_none_or(|(left, _)| f64::from(left) >= ROOM_PERCENT)
    })
}

/// Whether the cloud would see the project as it is here.
fn published(root: &Path) -> Result<(), Why> {
    let git = GitReader::new(root, Budget::new(Duration::from_secs(10), 1024 * 1024));
    let read = |arguments: &[&str]| git.read(arguments).map(|out| out.trim().to_owned());
    let count = |arguments: &[&str]| -> Result<usize, Why> {
        read(arguments)
            .ok()
            .and_then(|out| out.parse().ok())
            .ok_or(Why::Unreadable)
    };
    let origin = read(&["remote", "get-url", "--all", "origin"]).unwrap_or_default();
    if cloud::github_repository(&origin).is_none() {
        return Err(Why::Repository);
    }
    let files = git
        .read(&[
            "status",
            "--porcelain",
            "--untracked-files=normal",
            "--ignore-submodules=none",
        ])
        .map_err(|_| Why::Unreadable)?
        .lines()
        .count();
    let commits = count(&["rev-list", "--count", "HEAD", "--not", "--remotes=origin"])?;
    if files > 0 || commits > 0 {
        return Err(Why::Unpublished { files, commits });
    }
    let branch = read(&["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .ok()
        .into_iter()
        .chain(["origin/main".into(), "origin/master".into()])
        .find(|name| {
            let reference = format!("refs/remotes/{name}");
            read(&["rev-parse", "--verify", "--quiet", &reference]).is_ok()
        })
        .ok_or(Why::Unreadable)?;
    let ahead = format!("refs/remotes/{branch}..HEAD");
    match count(&["rev-list", "--count", &ahead])? {
        0 => Ok(()),
        commits => Err(Why::Branch {
            name: branch.trim_start_matches("origin/").to_owned(),
            commits,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(root: &Path, arguments: &[&str]) {
        let done = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=Dure QA",
                "-c",
                "user.email=qa@example.invalid",
            ])
            .args(["-c", "commit.gpgsign=false"])
            .args(arguments)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
    }

    fn commit(root: &Path, name: &str) {
        std::fs::write(root.join(name), name).unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", name]);
    }

    #[test]
    fn a_project_goes_to_the_cloud_only_as_the_cloud_would_see_it() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        assert_eq!(published(root), Err(Why::Repository), "no repository");
        git(root, &["init", "-q", "-b", "main"]);
        commit(root, "one");
        assert_eq!(published(root), Err(Why::Repository), "no origin");
        git(
            root,
            &["remote", "add", "origin", "https://example.com/owner/name"],
        );
        assert_eq!(published(root), Err(Why::Repository), "not on GitHub");
        git(
            root,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/owner/name",
            ],
        );
        let unpublished = |files, commits| Err(Why::Unpublished { files, commits });
        assert_eq!(published(root), unpublished(0, 1));
        git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert_eq!(published(root), Ok(()));

        std::fs::write(root.join("one"), "changed").unwrap();
        std::fs::write(root.join("new"), "new").unwrap();
        assert_eq!(published(root), unpublished(2, 0));
        commit(root, "two");
        std::fs::write(root.join("new"), "again").unwrap();
        assert_eq!(published(root), unpublished(1, 1), "both are said");

        // Pushed to a branch of its own, which the cloud doesn't start from.
        git(root, &["checkout", "-q", "--", "."]);
        git(root, &["update-ref", "refs/remotes/origin/feature", "HEAD"]);
        assert_eq!(
            published(root),
            Err(Why::Branch {
                name: "main".into(),
                commits: 1
            })
        );
        // The repository's own default branch counts, whatever its name.
        git(
            root,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/feature",
            ],
        );
        assert_eq!(published(root), Ok(()));
    }
}
