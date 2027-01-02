//! Whether a new task can run in the cloud, for a start that leaves the place
//! to Dure (#4429). A read: the start that follows is an ordinary one.
use super::*;
use crate::agent_spawn_parent_claim::{self, AgentSpawnParentClaimV1};
use crate::claude_structured_runtime::cloud as claude;
use crate::managed_structured_runtime::cloud;
use crate::provider_login_observation::{ProviderLoginObservationV1, ROOM_PERCENT, measured};
use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentSpawnPreviewIntentV1, AgentSpawnWorktreePolicyV1,
    OperationIdV1, ProviderIdV1, ProviderRecoveryStore,
};
use dure_source_control::{Budget, GitReader};
use serde::Serialize;
use std::path::PathBuf;
use std::time::Duration;

pub(crate) const CHOOSE_PLACE: &str = "agent_spawn.choose_place";

/// The task is better off here than waiting longer for an answer.
pub(crate) const CHOOSE_PLACE_CHECKS: Duration = Duration::from_secs(45);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Request {
    schema_version: u16,
    idempotency_key: String,
    pub(super) provider_id: ProviderIdV1,
    execution_profile: AgentExecutionProfileV1,
    /// The person or agent named the account, so no other may take the task.
    account_fixed: bool,
    #[serde(default)]
    parent_claim: Option<AgentSpawnParentClaimV1>,
    pub(super) place: Place,
    /// The start names no place: only the person's choice for the repository
    /// may send it to the cloud. Known since `agent_spawn.cloud_choice.v1`.
    #[serde(default)]
    only_if_chosen: bool,
    /// Read only for this choice. Never included in the place or the offer.
    note: Option<String>,
    #[serde(default)]
    check_only: bool,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Destination {
    #[serde(rename_all = "camelCase")]
    Cloud {
        #[serde(skip_serializing_if = "Option::is_none")]
        environment_id: Option<String>,
        /// The login the task was checked for, for the start to take: it may be
        /// another than the one asked with. None when only that one can.
        #[serde(skip_serializing_if = "Option::is_none")]
        execution_profile: Option<AgentExecutionProfileV1>,
        #[serde(skip_serializing_if = "Option::is_none")]
        left_percent: Option<u8>,
        #[serde(skip_serializing_if = "Option::is_none")]
        resets_at_ms: Option<i64>,
        /// The repository whose person chose this, for a start without a place.
        #[serde(skip_serializing_if = "Option::is_none")]
        set_for: Option<String>,
        /// This start went there and the cloud surely took nothing of it, so
        /// its task may go on here. An older client starts it again as it was.
        #[serde(skip_serializing_if = "Option::is_none")]
        refused: Option<Box<Refused>>,
        /// What the cloud doesn't get of the folder the start was asked from,
        /// where that is another checkout than the project's.
        #[serde(skip_serializing_if = "Option::is_none")]
        unsent: Option<Unsent>,
    },
    Here {
        why: Why,
    },
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Refused {
    code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    alternative: Option<String>,
    /// The login it was refused for.
    execution_profile: AgentExecutionProfileV1,
    /// The agent that never got its task, and the start that made it.
    agent_id: AgentIdV1,
    operation_id: OperationIdV1,
}

#[derive(Debug, PartialEq, Serialize)]
struct Unsent {
    files: usize,
    commits: usize,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(
    tag = "reason",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum Why {
    CloudTaskPrivate {
        #[serde(flatten)]
        finding: crate::cloud_task::Finding,
    },
    /// The start names no place, and the person didn't choose this provider's
    /// cloud for the repository: an ordinary start.
    NotChosen,
    /// Dure can't tell what the login's plan has left, so a start that nobody
    /// sent to the cloud might use paid usage there.
    Unmeasured,
    /// The same start was planned here before, or waits in line here. That
    /// one's own base then, for the repeat to be the same request.
    Planned {
        #[serde(skip_serializing_if = "Option::is_none")]
        base_commit_sha: Option<String>,
    },
    /// Dure starts nothing in a cloud of this provider.
    Provider,
    /// The project has no repository on GitHub, where the cloud takes it from.
    Repository,
    /// Git couldn't say what the cloud would see, or the checks took too long.
    Unreadable,
    /// The cloud wouldn't see these.
    Unpublished {
        files: usize,
        commits: usize,
        /// They are in the folder the start was asked from, another checkout
        /// than the project's, which is at this commit: a worktree for the
        /// task starts there.
        #[serde(skip_serializing_if = "Option::is_none")]
        base_commit_sha: Option<String>,
    },
    /// Git doesn't know which branch GitHub starts from.
    DefaultBranch,
    /// Pushed, but this checkout isn't at the branch the cloud starts from:
    /// it has `ahead` commits of its own and lacks `behind`. Lacking some is
    /// no reason on that branch itself.
    Branch {
        name: String,
        ahead: usize,
        behind: usize,
    },
    /// No cloud task of this project ran with a login Dure may take yet, so
    /// nothing shows that an environment is for this project.
    Unused,
    /// This account ran the project there and has room, but Dure may not or
    /// can't take it by itself.
    Account { id: String },
    /// Something is missing that the start itself would be refused for.
    Setup { code: String },
    /// This project's allowed account set forbids the account (or leaves no
    /// allowed login for the cloud).
    ProjectAccounts,
    /// No login that can run the project there has room.
    Room,
}

pub(super) fn parse(body: &Value) -> Result<Request, BackendDispatchError> {
    let request: Request = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if request.schema_version != 1 {
        return Err(invalid());
    }
    request
        .execution_profile
        .validate()
        .map_err(|_| invalid())?;
    Ok(request)
}

pub(crate) async fn choose_place(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let request = parse(body)?;
    if request.note.as_ref().is_some_and(|s| s.len() > 16 * 1024) {
        return Err(invalid());
    }
    if request.check_only {
        if request.note.is_none() || request.only_if_chosen {
            return Err(invalid());
        }
        private_reason(state, &request).await?;
        return Ok(json!({"schemaVersion":1}));
    }
    let chosen = tokio::time::timeout(CHOOSE_PLACE_CHECKS, choose(state, &request)).await;
    let chosen = match chosen.unwrap_or(Ok(Err(Why::Unreadable)))? {
        Ok(cloud) => cloud,
        Err(why) => Destination::Here { why },
    };
    let mut answer = json!({ "schemaVersion": 1 });
    answer["destination"] = json!(chosen);
    Ok(answer)
}

async fn private_reason(
    state: &ServiceState,
    request: &Request,
) -> Result<Option<Why>, BackendDispatchError> {
    let Some(note) = request.note.as_deref() else {
        return Ok(None);
    };
    let project = place::lookup(state, &request.place).await?;
    let provider = request.provider_id.as_str();
    let findings = match crate::cloud_task::first_check(
        state,
        project.as_ref().map(|p| &p.project),
        provider,
        note,
    )
    .await
    {
        Ok(findings) => findings,
        Err(_) if request.only_if_chosen => return Ok(Some(Why::Unreadable)),
        Err(error) => return Err(error),
    };
    let Some(&finding) = findings.first() else {
        return Ok(None);
    };
    if request.only_if_chosen {
        Ok(Some(Why::CloudTaskPrivate { finding }))
    } else {
        Err(crate::cloud_task::refusal(provider, &findings))
    }
}

async fn choose(
    state: &ServiceState,
    request: &Request,
) -> Result<Result<Destination, Why>, BackendDispatchError> {
    let provider = &request.provider_id;
    // Read before the plan: a start leaves the line only once it has one.
    let waiting = waiting(state, &request.idempotency_key).await?;
    // A repeated start keeps its place, whatever changed since.
    if let Some(planned) = state
        .store
        .agent_spawn_receipt_by_idempotency_key(&request.idempotency_key)
        .await
        .map_err(crate::agent_spawn_support::store_error)?
    {
        let refusal = (state.store.refused_cloud_start(&planned).await)
            .map_err(crate::agent_spawn_support::store_error)?;
        let original = &planned.plan.request;
        let alternative = match refusal.as_deref() {
            Some("cloud_task_limit" | "cloud_start_refused") => alternative(state, original).await,
            _ => None,
        };
        let detail = match &planned.recovery {
            dure_app::AgentSpawnRecoveryDirectiveV1::RetryRequired {
                error_code,
                error_detail,
                ..
            } if error_code == "cloud_start_refused" => error_detail.clone(),
            _ => None,
        };
        let refused = refusal.map(|code| Refused {
            code,
            detail,
            alternative,
            execution_profile: original.execution_profile.clone(),
            agent_id: planned.plan.agent_id.clone(),
            operation_id: planned.operation_id.clone(),
        });
        let made_by_dure = has_own_worktree(&planned);
        return Ok(match planned.plan.request.worktree {
            AgentSpawnWorktreePolicyV1::Cloud { environment_id } => Ok(Destination::Cloud {
                environment_id,
                // The account Dure took then, which may be another than the
                // one selected now.
                execution_profile: (!request.account_fixed)
                    .then_some(planned.plan.request.execution_profile),
                left_percent: None,
                resets_at_ms: None,
                set_for: None,
                refused: refused.map(Box::new),
                unsent: None,
            }),
            // An ordinary start, which names its checkout itself.
            _ if request.only_if_chosen && !made_by_dure => Err(Why::NotChosen),
            _ => Err(Why::Planned {
                base_commit_sha: waiting.and_then(|start| start.base_commit_sha),
            }),
        });
    }
    if let Some(start) = waiting {
        return Ok(Err(if request.only_if_chosen && start.worktree.is_some() {
            Why::NotChosen
        } else {
            Why::Planned {
                base_commit_sha: start.base_commit_sha,
            }
        }));
    }
    let set_for = if request.only_if_chosen {
        match cloud_choice::chosen_for(state, &request.place, provider).await? {
            None => return Ok(Err(Why::NotChosen)),
            repository => repository,
        }
    } else {
        None
    };
    if let Some(why) = private_reason(state, request).await? {
        return Ok(Err(why));
    }
    check(state, request, request.only_if_chosen, set_for).await
}

/// What a start that waits in line says of its checkout.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Waiting {
    worktree: Option<Value>,
    base_commit_sha: Option<String>,
}

async fn waiting(
    state: &ServiceState,
    idempotency_key: &str,
) -> Result<Option<Waiting>, BackendDispatchError> {
    let Ok(id) = dure_app::queue_id_for_key(&state.descriptor.backend_id, idempotency_key) else {
        return Ok(None);
    };
    let entry = (state.store.queued_agent_start(&id).await)
        .map_err(crate::agent_spawn_support::store_error)?;
    Ok(match entry {
        Some(dure_app::QueuedStartEntryV1::Ready(entry)) => {
            serde_json::from_value(entry.request.start_body).ok()
        }
        _ => None,
    })
}

/// The usage reading knows the login, but only this start knows which
/// project and parent must allow it, including accounts kept elsewhere.
async fn alternative(state: &ServiceState, start: &AgentSpawnPreviewRequestV1) -> Option<String> {
    let provider = &start.provider_id;
    let profiles = &state.credential_profiles;
    let id = profiles
        .cloud_task_advice(provider, &start.execution_profile)
        .await
        .0?;
    let login = profiles
        .registered_reference(provider, &id)
        .await
        .ok()?
        .profile()
        .execution_profile();
    let allowed = crate::project_accounts::effective_set_for_start(
        state,
        &start.project_id,
        start.parent_agent.as_ref(),
        start.parent.as_ref(),
    )
    .await
    .ok()?;
    crate::project_accounts::check_account_start(
        state,
        &allowed.set,
        provider,
        &login,
        crate::now_ms().ok()?,
        allowed.cross_project_helper,
    )
    .await
    .ok()?;
    Some(id)
}

/// Whether the cloud would take the task now, had the person chosen it.
pub(super) async fn suits(
    state: &ServiceState,
    request: &Request,
) -> Result<bool, BackendDispatchError> {
    Ok(check(state, request, true, None).await?.is_ok())
}

/// The checks of a start that has no place yet. `unasked`: nobody sent it to
/// the cloud by name.
async fn check(
    state: &ServiceState,
    request: &Request,
    unasked: bool,
    set_for: Option<String>,
) -> Result<Result<Destination, Why>, BackendDispatchError> {
    let (provider, login) = (&request.provider_id, &request.execution_profile);
    if !matches!(provider.as_str(), "claude" | "codex") {
        return Ok(Err(Why::Provider));
    }
    let Some(resolved) = place::lookup(state, &request.place).await? else {
        return Ok(Err(Why::Repository));
    };
    let root = resolved.project.root().to_path_buf();
    // Claude's own check compares the checkout with GitHub itself.
    let starts_from_default = provider.as_str() == "codex";
    let asked_from = request.place.path().map(PathBuf::from);
    let seen = tokio::task::spawn_blocking({
        let (root, asked_from) = (root.clone(), asked_from.clone());
        move || seen(&root, asked_from.as_deref(), starts_from_default, unasked)
    })
    .await
    .unwrap_or(Err(Why::Unreadable));
    let unsent = match seen {
        Ok(unsent) => unsent,
        Err(why) => return Ok(Err(why)),
    };
    let setup = |code: String| Ok(Err(Why::Setup { code }));
    let Some(runtime) = state.structured_runtimes.resolve(provider) else {
        return setup("cloud_runtime_unsupported".into());
    };
    if let Err(error) = runtime.cloud_preflight().await {
        return setup(error.code);
    }
    let project = resolved.project.projection().id.clone();
    let start_intent = start_as(state, request, &project).await?;
    let crate::project_accounts::StartAccountSet {
        set: project_set,
        cross_project_helper,
    } = crate::project_accounts::effective_set_for_start(
        state,
        &start_intent.project_id,
        start_intent.parent_agent.as_ref(),
        start_intent.parent.as_ref(),
    )
    .await?;
    let codex = provider.as_str() == "codex";
    if !codex && let Err(error) = claude::checkout(&root).await {
        if !unasked
            && error.code == "cloud_claude_checkout"
            && let Some(folder) = asked_from
        {
            let root = root.clone();
            let held = tokio::task::spawn_blocking(move || held_by(&root, &folder)).await;
            if let Ok(Some(why)) = held {
                return Ok(Err(why));
            }
        }
        return setup(error.code);
    }
    let now = crate::now_ms().map_err(|_| invalid())?;
    let login_allowed = crate::project_accounts::check_account_start(
        state,
        &project_set,
        provider,
        login,
        now,
        cross_project_helper,
    )
    .await;
    if let Err(ref error) = login_allowed
        && request.account_fixed
    {
        return Err(error.clone());
    }
    let own = observe(state, provider, login, now).await;
    let unused = codex
        && proven_environment(state, provider, login, &project)
            .await
            .is_none();
    let mut why = if login_allowed.is_err() {
        Some(Why::ProjectAccounts)
    } else if unused {
        Some(Why::Unused)
    } else if !has_room(own.as_ref())
        || (codex
            && !request.account_fixed
            && state
                .store
                .codex_cloud_task_limited(login, now)
                .await
                .unwrap_or(true))
    {
        Some(Why::Room)
    } else {
        (unasked && !measured(own.as_ref(), now)).then_some(Why::Unmeasured)
    };
    let profiles = &state.credential_profiles;
    if why.is_none() && profiles.login_signed_out(provider, login, now).await {
        let code = match provider.as_str() {
            "claude" => "cloud_claude_login",
            _ => "cloud_sign_in",
        };
        why = Some(Why::Setup { code: code.into() });
    }
    if why.is_none() && !codex {
        why = trust(state, provider, login, &root)
            .await?
            .map(|code| Why::Setup { code });
    }
    let mut taken = (None, own);
    if !request.account_fixed {
        let may_leave = login_allowed.is_err()
            || (taken.1.as_ref()).is_none_or(|own| own.allows_alternative(login));
        let stays = why.is_none();
        if may_leave
            && let Some(other) = crate::agent_spawn_preview::for_cloud(
                state,
                &start_intent,
                now,
                &root,
                stays,
                ROOM_PERCENT,
            )
            .await
        {
            let observed = observe(state, provider, &other, now).await;
            why = (unasked && !measured(observed.as_ref(), now)).then_some(Why::Unmeasured);
            taken = (Some(other), observed);
        } else {
            // Named too, so that the start doesn't choose again by other rules.
            taken.0 = Some(login.clone());
        }
    }
    if let Some(why) = why {
        let elsewhere = why == Why::Unused && !request.account_fixed;
        let blocked = match elsewhere {
            true => blocked_account(state, provider, &project, &project_set, now).await,
            false => None,
        };
        return Ok(Err(blocked.unwrap_or(why)));
    }
    let (execution_profile, observed) = taken;
    // An environment belongs to its login, so it is the taken login's own.
    let environment_id = if codex {
        let login = execution_profile.as_ref().unwrap_or(login);
        match proven_environment(state, provider, login, &project).await {
            Some(environment_id) => environment_id,
            None => return Ok(Err(Why::Unused)),
        }
    } else {
        None
    };
    let left = observed.and_then(|login| login.week_left(None, now));
    let (left_percent, resets_at_ms) = left.unzip();
    Ok(Ok(Destination::Cloud {
        environment_id,
        execution_profile,
        left_percent,
        resets_at_ms: resets_at_ms.flatten(),
        set_for,
        refused: None,
        unsent,
    }))
}

/// The environment of this project's last cloud task that ran with `login`:
/// the only proof that Codex Cloud can run the project with it. The inner
/// `None` is the login's default environment.
pub(crate) async fn proven_environment(
    state: &ServiceState,
    provider: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
    project: &str,
) -> Option<Option<String>> {
    let runs = state
        .store
        .recent_cloud_runs(provider, login, Some(project))
        .await
        .ok()?;
    match runs.into_iter().next()?.plan.request.worktree {
        AgentSpawnWorktreePolicyV1::Cloud { environment_id } => Some(environment_id),
        _ => None,
    }
}

/// Why no listed account that did run the project in the cloud was taken, when
/// there is one.
async fn blocked_account(
    state: &ServiceState,
    provider: &ProviderIdV1,
    project: &str,
    project_set: &dure_app::EffectiveAccountSetV1,
    now: i64,
) -> Option<Why> {
    let policy = state
        .store
        .provider_recovery_policy(provider)
        .await
        .ok()??;
    let accounts = if project_set.needs_check() {
        crate::project_accounts::build_effective_policy(state, project_set, &policy, now)
            .await
            .ok()?
            .accounts
    } else {
        policy.accounts
    };
    let mut blocked = None;
    for account in accounts.iter().filter(|_| policy.enabled) {
        let login = account.execution_profile();
        if proven_environment(state, provider, &login, project)
            .await
            .is_none()
        {
            continue;
        }
        if has_room(observe(state, provider, &login, now).await.as_ref())
            && !state
                .store
                .codex_cloud_task_limited(&login, now)
                .await
                .unwrap_or(true)
        {
            let id = login.reference_id()?.to_owned();
            return Some(Why::Account { id });
        }
        blocked = Some(Why::Room);
    }
    blocked
}

async fn observe(
    state: &ServiceState,
    provider: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
    now: i64,
) -> Option<ProviderLoginObservationV1> {
    state
        .credential_profiles
        .observe_profile_login(provider, login, now)
        .await
}

/// The start as the account choice of a real one sees it.
async fn start_as(
    state: &ServiceState,
    request: &Request,
    project: &str,
) -> Result<AgentSpawnPreviewIntentV1, BackendDispatchError> {
    let mut start: AgentSpawnPreviewIntentV1 = serde_json::from_value(json!({
        "schemaVersion": 1,
        "idempotencyKey": request.idempotency_key,
        "projectId": project,
        "providerId": request.provider_id,
        "executionProfile": request.execution_profile,
        "agentName": "cloud",
        "worktree": { "kind": "cloud" },
        "promptDigest": null,
    }))
    .map_err(|_| invalid())?;
    // The lead's own login comes after the others.
    if let Some(claim) = &request.parent_claim {
        let lead = agent_spawn_parent_claim::for_preview(state, claim, None).await?;
        (start.parent, start.parent_agent) = (lead.parent, lead.parent_agent);
    }
    Ok(start)
}

/// Why Claude wouldn't send the folder with this login without asking first.
async fn trust(
    state: &ServiceState,
    provider: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
    root: &Path,
) -> Result<Option<String>, BackendDispatchError> {
    let profile = state
        .credential_profiles
        .resolve(provider, login)
        .await
        .map_err(|error| BackendDispatchError::terminal(error.code()))?;
    let directory = profile.as_ref().map(|profile| profile.directory());
    let trusted = claude::trusted(root, directory).await;
    Ok(trusted.err().map(|error| error.code))
}

/// A login without a reading may be used: nothing says that it is near a limit.
fn has_room(login: Option<&ProviderLoginObservationV1>) -> bool {
    login.is_none_or(|login| login.has_included_room(ROOM_PERCENT))
}

fn reader(folder: &Path) -> GitReader {
    GitReader::new(folder, Budget::new(Duration::from_secs(10), 1024 * 1024))
}

fn count(git: &GitReader, arguments: &[&str]) -> Result<usize, Why> {
    git.read(arguments)
        .ok()
        .and_then(|out| out.trim().parse().ok())
        .ok_or(Why::Unreadable)
}

fn changed_files(git: &GitReader) -> Result<usize, Why> {
    Ok(git
        .read(&[
            "status",
            "--porcelain",
            "--untracked-files=normal",
            "--ignore-submodules=none",
        ])
        .map_err(|_| Why::Unreadable)?
        .lines()
        .count())
}

/// Nothing in this checkout is only here.
fn pushed(git: &GitReader) -> Result<(), Why> {
    let files = changed_files(git)?;
    let commits = count(
        git,
        &["rev-list", "--count", "HEAD", "--not", "--remotes=origin"],
    )?;
    if files > 0 || commits > 0 {
        return Err(Why::Unpublished {
            files,
            commits,
            base_commit_sha: None,
        });
    }
    Ok(())
}

/// Whether the cloud would see the task's work, and what it wouldn't get of
/// the folder where somebody asked for the cloud.
fn seen(
    root: &Path,
    folder: Option<&Path>,
    starts_from_default: bool,
    unasked: bool,
) -> Result<Option<Unsent>, Why> {
    let project = published(root, starts_from_default);
    let Some(folder) = folder else {
        return project.map(|()| None);
    };
    if !unasked {
        project?;
        return Ok(unsent(root, folder, starts_from_default));
    }
    // Nobody named the cloud, so what the caller has only here must not be
    // missed: an agent often works in a worktree of its own in the project.
    // It also goes before what is only in the project's folder, because the
    // task is about the caller's work.
    match project {
        Ok(()) => published_beside(root, folder)?,
        Err(why @ (Why::Unpublished { .. } | Why::Branch { .. })) => {
            return Err(match published_beside(root, folder) {
                Err(beside @ Why::Unpublished { .. }) => beside,
                _ => why,
            });
        }
        Err(why) => return Err(why),
    }
    // All of it is pushed, but maybe to a branch the cloud doesn't start from.
    Ok(unsent(root, folder, starts_from_default))
}

/// What `name` prints for this checkout when it is a folder.
fn folder_of(git: &GitReader, name: &str) -> Result<PathBuf, Why> {
    git.read(&["rev-parse", "--path-format=absolute", name])
        .ok()
        .and_then(|path| dunce::canonicalize(path.trim_end_matches(['\r', '\n'])).ok())
        .ok_or(Why::Unreadable)
}

/// The folder a start was asked from, where that is another checkout than the
/// project's.
fn beside(root: &Path, folder: &Path) -> Result<Option<GitReader>, Why> {
    let git = reader(folder);
    let same = folder_of(&git, "--show-toplevel")? == folder_of(&reader(root), "--show-toplevel")?;
    Ok((!same).then_some(git))
}

/// A worktree of the project can start from `git`'s commits.
fn same_repository(root: &Path, git: &GitReader) -> bool {
    let common = |git: &GitReader| folder_of(git, "--git-common-dir").ok();
    common(git).is_some_and(|folder| common(&reader(root)) == Some(folder))
}

/// The same as [`pushed`] for that folder, with the commit it is at.
fn published_beside(root: &Path, folder: &Path) -> Result<(), Why> {
    let Some(git) = beside(root, folder)? else {
        return Ok(());
    };
    // Read first, so that a commit made meanwhile is missed and not its files.
    let head = git.read(&["rev-parse", "--verify", "HEAD^{commit}"]);
    pushed(&git).map_err(|why| match why {
        Why::Unpublished { files, commits, .. } => Why::Unpublished {
            files,
            commits,
            base_commit_sha: head
                .ok()
                .map(|head| head.trim().to_owned())
                .filter(|_| same_repository(root, &git)),
        },
        why => why,
    })
}

/// Claude's check refuses a project with commits on any local branch that
/// aren't on GitHub. Where that folder's branch has some, this says so and
/// where the task starts from, as for a start that nobody sent to the cloud.
fn held_by(root: &Path, folder: &Path) -> Option<Why> {
    let git = beside(root, folder).ok()??;
    git.read(&["symbolic-ref", "--quiet", "HEAD"]).ok()?;
    let commits = count(
        &git,
        &[
            "rev-list",
            "--count",
            "HEAD",
            "--not",
            "--remotes=origin",
            "--glob=refs/dure/cloud/*",
        ],
    )
    .ok()?;
    if commits == 0 {
        return None;
    }
    published_beside(root, folder).err().filter(|why| {
        matches!(
            why,
            Why::Unpublished {
                base_commit_sha: Some(_),
                ..
            }
        )
    })
}

/// What the cloud wouldn't get of that folder. It is no reason to stay, so
/// one that Git can't read is left out.
fn unsent(root: &Path, folder: &Path, starts_from_default: bool) -> Option<Unsent> {
    let git = beside(root, folder).ok()??;
    let files = changed_files(&git).ok()?;
    // A branch that is only pushed isn't there. Claude's cloud takes a project
    // on `main` alone.
    let sent = match starts_from_default {
        true => "refs/remotes/origin/HEAD",
        false => "refs/remotes/origin/main",
    };
    let commits = count(&git, &["rev-list", "--count", "HEAD", "--not", sent]).ok()?;
    (files > 0 || commits > 0).then_some(Unsent { files, commits })
}

/// Whether the cloud would see the project as it is here, or a newer state of
/// the same branch.
fn published(root: &Path, starts_from_default: bool) -> Result<(), Why> {
    let git = reader(root);
    let read = |arguments: &[&str]| git.read(arguments).map(|out| out.trim().to_owned());
    let origin = read(&["remote", "get-url", "--all", "origin"]).unwrap_or_default();
    if cloud::github_repository(&origin).is_none() {
        return Err(Why::Repository);
    }
    pushed(&git)?;
    if !starts_from_default {
        return Ok(());
    }
    // Never a guess: the name is what the clone or a later fetch recorded.
    let branch = read(&["symbolic-ref", "refs/remotes/origin/HEAD"])
        .ok()
        .filter(|name| read(&["rev-parse", "--verify", "--quiet", name]).is_ok())
        .ok_or(Why::DefaultBranch)?;
    let name = branch
        .strip_prefix("refs/remotes/origin/")
        .ok_or(Why::DefaultBranch)?;
    let ahead = count(&git, &["rev-list", "--count", &format!("{branch}..HEAD")])?;
    let behind = count(&git, &["rev-list", "--count", &format!("HEAD..{branch}")])?;
    // An older commit on another branch, or on none, can be a choice. On the
    // default branch it only waits for the next pull.
    let on_default = || {
        read(&["symbolic-ref", "--quiet", "HEAD"])
            .is_ok_and(|head| head.strip_prefix("refs/heads/") == Some(name))
    };
    if ahead == 0 && (behind == 0 || on_default()) {
        return Ok(());
    }
    Err(Why::Branch {
        name: name.to_owned(),
        ahead,
        behind,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_provider_profile::login_usage::{ModelUsageWindowV1, UsageWindowV1};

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
    fn the_cloud_can_start_from_a_newer_default_branch() {
        check_published("main");
        check_published("release/stable");
    }

    fn check_published(name: &str) {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        assert_eq!(published(root, true), Err(Why::Repository), "no repository");
        git(root, &["init", "-q", "-b", name]);
        commit(root, "one");
        assert_eq!(published(root, true), Err(Why::Repository), "no origin");
        git(
            root,
            &["remote", "add", "origin", "https://example.com/owner/name"],
        );
        assert_eq!(published(root, true), Err(Why::Repository), "not on GitHub");
        git(
            root,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/owner/name",
            ],
        );
        let unpublished = |files, commits| {
            Err(Why::Unpublished {
                files,
                commits,
                base_commit_sha: None,
            })
        };
        assert_eq!(published(root, true), unpublished(0, 1));
        let target = format!("refs/remotes/origin/{name}");
        git(root, &["update-ref", &target, "HEAD"]);
        assert_eq!(published(root, true), Err(Why::DefaultBranch), "no guess");
        assert_eq!(published(root, false), Ok(()));
        let default = |name: &str| {
            let target = format!("refs/remotes/origin/{name}");
            git(root, &["symbolic-ref", "refs/remotes/origin/HEAD", &target]);
        };
        default(name);
        assert_eq!(published(root, true), Ok(()));

        std::fs::write(root.join("one"), "changed").unwrap();
        std::fs::write(root.join("new"), "new").unwrap();
        assert_eq!(published(root, true), unpublished(2, 0));
        commit(root, "two");
        assert_eq!(published(root, true), unpublished(0, 1));
        std::fs::write(root.join("new"), "again").unwrap();
        assert_eq!(published(root, true), unpublished(1, 1), "both are said");

        // Pushed to a branch of its own, which the cloud doesn't start from.
        git(root, &["checkout", "-q", "--", "."]);
        git(root, &["update-ref", "refs/remotes/origin/feature", "HEAD"]);
        let branch = |name: &str, ahead, behind| {
            let name = name.into();
            Err(Why::Branch {
                name,
                ahead,
                behind,
            })
        };
        assert_eq!(published(root, true), branch(name, 1, 0));
        git(root, &["update-ref", &target, "HEAD"]);
        git(root, &["reset", "-q", "--hard", "HEAD~1"]);
        assert_eq!(published(root, true), Ok(()), "{name} is only behind");
        std::fs::write(root.join("one"), "changed").unwrap();
        assert_eq!(published(root, true), unpublished(1, 0));
        git(root, &["checkout", "-q", "--", "one"]);
        std::fs::write(root.join("new"), "untracked").unwrap();
        assert_eq!(published(root, true), unpublished(1, 0));
        std::fs::remove_file(root.join("new")).unwrap();

        commit(root, "diverged");
        git(root, &["update-ref", "refs/remotes/origin/other", "HEAD"]);
        assert_eq!(published(root, true), branch(name, 1, 1));
        git(root, &["checkout", "-q", "--detach", &target]);
        assert_eq!(published(root, true), Ok(()));
        git(root, &["checkout", "-q", "--detach", "HEAD~1"]);
        assert_eq!(published(root, true), branch(name, 0, 1));

        git(root, &["checkout", "-qb", "feature"]);
        assert_eq!(published(root, true), branch(name, 0, 1));
        git(root, &["reset", "-q", "--hard", &target]);
        assert_eq!(published(root, true), Ok(()), "the same commit");
        default("feature");
        assert_eq!(published(root, true), Ok(()));
        git(root, &["checkout", "-q", "--detach", "HEAD~1"]);
        assert_eq!(published(root, true), branch("feature", 0, 1));
    }

    #[test]
    fn claudes_cloud_gets_only_what_is_on_main() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        git(root, &["init", "-q", "-b", "main"]);
        commit(root, "one");
        git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(root, &["worktree", "add", "-q", "-b", "own", ".own"]);
        let own = root.join(".own");
        assert_eq!(unsent(root, &own, false), None);
        assert_eq!(held_by(root, &own), None);
        commit(&own, "two");
        let missing = || {
            Some(Unsent {
                files: 0,
                commits: 1,
            })
        };
        assert_eq!(unsent(root, &own, false), missing());
        let base = reader(&own).read(&["rev-parse", "HEAD"]).unwrap();
        let held = Some(Why::Unpublished {
            files: 0,
            commits: 1,
            base_commit_sha: Some(base.trim().to_owned()),
        });
        assert_eq!(held_by(root, &own), held);
        // Without a branch it doesn't stop Claude.
        git(&own, &["checkout", "-q", "--detach"]);
        assert_eq!(held_by(root, &own), None);
        git(&own, &["checkout", "-q", "own"]);
        // Pushed to a branch of its own, it stops nothing and isn't there.
        git(root, &["update-ref", "refs/remotes/origin/own", "own"]);
        assert_eq!(held_by(root, &own), None);
        assert_eq!(unsent(root, &own, false), missing());
        let origin = "https://github.com/owner/name";
        git(root, &["remote", "add", "origin", origin]);
        std::fs::write(root.join(".git/info/exclude"), ".own\n").unwrap();
        for unasked in [true, false] {
            let seen = seen(root, Some(&own), false, unasked);
            assert_eq!(seen, Ok(missing()), "unasked: {unasked}");
        }
        git(root, &["update-ref", "refs/remotes/origin/main", "own"]);
        assert_eq!(unsent(root, &own, false), None);
    }

    #[test]
    fn paid_usage_and_a_used_up_model_are_no_room() {
        let observed = |five_hour: f64, model: f64| {
            let window = |used_percent| UsageWindowV1 {
                used_percent,
                resets_at_ms: Some(1),
                captured_at_ms: 0,
            };
            let mut login = ProviderLoginObservationV1::default();
            login.usage.five_hour = Some(window(five_hour));
            login.usage.weekly = Some(window(50.0));
            login.usage.model_weekly = vec![ModelUsageWindowV1 {
                model: "opus".into(),
                window: window(model),
            }];
            login
        };
        assert!(has_room(None), "no reading says nothing");
        assert!(has_room(Some(&observed(85.0, 85.0))));
        assert!(!has_room(Some(&observed(100.0, 0.0))));
        assert!(!has_room(Some(&observed(86.0, 0.0))));
        assert!(!has_room(Some(&observed(0.0, 100.0))));
    }
}
