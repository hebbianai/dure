//! Shared cloud destinations, eligibility and delivery of results to the project.
use crate::managed_provider_connection::unavailable;
use crate::provider_timeline_journal::ProviderTimelineJournal;
use crate::structured_provider_runtime::{
    StructuredProviderRuntimeErrorKindV1 as ErrorKind, StructuredProviderRuntimeErrorV1 as Error,
};
use dure_app::{
    AgentCloudResultV1, AgentIdV1, AgentInteractionBindingV1, AgentSpawnJournalReceiptV1,
    AgentSpawnJournalStore, AgentSpawnWorktreePolicyV1, ProviderIdV1,
};
use dure_app_sqlite::SqliteDomainStore;

pub mod push_request;
pub mod repository;

pub const TASK_LIMIT: &str = "Codex Cloud can't take more tasks on this login right now.";

/// What a cloud turn's error says to an agent that leads. A refused start
/// records Codex's own line alone, or nothing, so it gets the sentence that
/// the clients put around that line.
pub fn failure_words(code: &str, message: &str) -> String {
    match (code, message) {
        ("cloud_start_refused", "") => "Codex Cloud didn't start this task.".to_owned(),
        ("cloud_start_refused", line) => {
            format!("Codex Cloud didn't start this task. Codex said: “{line}”")
        }
        (_, message) => message.to_owned(),
    }
}

/// The branch a cloud agent's changes are pushed to, the same for its whole
/// conversation.
pub fn result_branch(binding: &AgentInteractionBindingV1) -> String {
    let session = crate::provider_timeline_journal::digest(binding.interaction_session_id.as_str());
    format!("{}/dure-{}", binding.provider_id.as_str(), &session[..20])
}

/// Brings that branch into the project at `directory` if it is at `commit`,
/// and says where the changes are.
pub async fn bring_result(
    directory: &std::path::Path,
    branch: &str,
    commit: &str,
    forge: &dure_source_control::forge::Forge,
    journal: &ProviderTimelineJournal<SqliteDomainStore>,
) -> AgentCloudResultV1 {
    // Visibility can change between launch and delivery. Never look up the
    // signed-in account here.
    let repository = repository::read(directory, forge, repository::Purpose::Visibility).await;
    let mut reported = std::collections::HashSet::new();
    if repository.seen_by != dure_app::AgentCloudRepositoryV1::Private
        && let Ok(snapshot) = journal.existing_rows().await
    {
        for row in snapshot.rows {
            if let Some(warning) =
                AgentCloudResultV1::read(&row.item.body).and_then(|result| result.address_warning)
            {
                reported.extend(warning.commits);
            }
        }
    }
    crate::workspace_git::bring_branch(directory, branch, commit, repository.seen_by, reported)
        .await
}

/// The code a cloud refusal is recorded under. Local providers use the bare
/// limit codes for their own words.
pub fn named(code: &str) -> &str {
    match code {
        "usage_limit" => "cloud_usage_limit",
        "rate_limit" => "cloud_rate_limit",
        code => code,
    }
}

/// Whether `provider` can stop a turn it runs in the cloud.
pub fn stops(provider: &ProviderIdV1) -> bool {
    match provider.as_str() {
        "claude" => crate::claude_structured_runtime::cloud::STOPS,
        _ => true,
    }
}

pub fn valid_project(id: &str) -> bool {
    id.len() <= 256
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'~'))
}

pub fn valid_environment(id: &str) -> bool {
    let valid = |s: &str| {
        s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    };
    let (scope, config) = id.split_once('~').map_or((None, id), |(s, c)| (Some(s), c));
    id.len() <= 256
        && scope.is_none_or(valid)
        && config != "asenvcfg_base"
        && config.strip_prefix("asenvcfg_").is_some_and(valid)
}

fn supports_cloud(capabilities: &[String]) -> bool {
    ["agent_spawn.cloud_reader.v1", "agent_spawn.cloud.v1"]
        .iter()
        .all(|required| capabilities.iter().any(|cap| cap == required))
}

pub fn validate(provider: &ProviderIdV1, environment_id: Option<&str>) -> Result<(), String> {
    validate_for(
        provider.as_str(),
        environment_id,
        crate::control_plane_build_identity::capabilities(),
    )
}

fn validate_for(
    provider: &str,
    environment_id: Option<&str>,
    capabilities: &[String],
) -> Result<(), String> {
    if !supports_cloud(capabilities) {
        return Err("cloud_runtime_unsupported".into());
    }
    let supports = |writer: &str| capabilities.iter().any(|cap| cap == writer);
    match provider {
        "antigravity" if !supports("agent_spawn.cloud_antigravity.v1") => {
            Err("cloud_runtime_unsupported".into())
        }
        "antigravity" if environment_id.is_some_and(valid_project) => Ok(()),
        "codex" if environment_id.is_none_or(valid_environment) => Ok(()),
        // Refusal harm (access): an unresolved remote project fell back to a machine default.
        "codex" | "antigravity" => Err("cloud_environment_invalid".into()),
        "claude" if supports("agent_spawn.cloud_claude.v1") && environment_id.is_none() => Ok(()),
        _ => Err("cloud_runtime_unsupported".into()),
    }
}

#[cfg(test)]
#[test]
fn cloud_writes_require_a_reader_and_writer() {
    assert!(!supports_cloud(&["agent_spawn.cloud_reader.v1".into()]));
    assert!(!supports_cloud(&["agent_spawn.cloud.v1".into()]));
    assert!(supports_cloud(
        crate::control_plane_build_identity::capabilities()
    ));
}

#[cfg(test)]
#[test]
fn remote_cloud_requires_a_distinct_unadvertised_writer_and_project() {
    let mut caps = crate::control_plane_build_identity::capabilities().to_vec();
    assert_eq!(
        validate_for("antigravity", Some("project_a"), &caps),
        Err("cloud_runtime_unsupported".into())
    );
    caps.push("agent_spawn.cloud_antigravity.v1".into());
    for id in [
        None,
        Some(""),
        Some("--help"),
        Some("Project Name"),
        Some("https://example.com"),
    ] {
        assert_eq!(
            validate_for("antigravity", id, &caps).unwrap_err(),
            "cloud_environment_invalid"
        );
    }
    assert!(validate_for("antigravity", Some("project_a"), &caps).is_ok());
    assert!(validate_for("codex", Some("project_a"), &caps).is_err());
    caps.retain(|cap| cap != "agent_spawn.cloud_reader.v1");
    assert!(validate_for("antigravity", Some("project_a"), &caps).is_err());
}

pub async fn run(
    store: &SqliteDomainStore,
    agent: &AgentIdV1,
) -> Result<Option<AgentSpawnJournalReceiptV1>, Error> {
    Ok(store
        .agent_spawn_receipt_by_agent_id(agent)
        .await
        .map_err(|_| unavailable())?
        .filter(|run| {
            matches!(
                run.plan.request.worktree,
                AgentSpawnWorktreePolicyV1::Cloud { .. }
            )
        }))
}

// Only IDs the cloud command can follow up on. Antigravity's remote
// writer isn't shipped. OpenCode and Pi have no cloud adapter.
pub fn resumable(provider: &str, thread: Option<&str>) -> bool {
    match (provider, thread) {
        ("codex", Some(id)) => dure_provider_adapter::exact_uuid_identity(id),
        ("claude", Some(id)) => crate::claude_structured_runtime::cloud::valid_session(id),
        _ => false,
    }
}

#[cfg(test)]
#[test]
fn cloud_resume_requires_a_thread_the_provider_can_continue() {
    let thread = "889433a9-049b-4b5a-af2f-8a8be49e0a34";
    assert!(resumable("codex", Some(thread)));
    assert!(resumable("claude", Some("cse_existing")));
    assert!(!resumable("antigravity", Some(thread)));
    assert!(!resumable("codex", None));
    assert!(!resumable("codex", Some("cse_existing")));
    assert!(!resumable("claude", Some(thread)));
}

// Moving a cloud Run to a local provider or another login cannot continue
// its conversation. Never give a cloud thread ID to a local server.
pub async fn require_local(store: &SqliteDomainStore, agent: &AgentIdV1) -> Result<(), Error> {
    if run(store, agent).await?.is_some() {
        return Err(unsupported());
    }
    Ok(())
}

pub fn unsupported() -> Error {
    Error::new(ErrorKind::RuntimeUnavailable, "cloud_runtime_unsupported")
}

pub fn github_repository(origin: &str) -> Option<&str> {
    let name = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|prefix| origin.strip_prefix(prefix))?
    .trim_end_matches('/');
    let name = name.strip_suffix(".git").unwrap_or(name);
    valid_github_name(name).then_some(name)
}

pub fn valid_github_name(name: &str) -> bool {
    let Some((owner, repo)) = name.split_once('/') else {
        return false;
    };
    [owner, repo].into_iter().all(|s| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    })
}

#[cfg(test)]
#[test]
fn an_agent_that_leads_gets_the_sentence_around_the_clouds_line() {
    assert_eq!(
        failure_words("cloud_start_refused", "try  later"),
        "Codex Cloud didn't start this task. Codex said: “try  later”"
    );
    assert_eq!(
        failure_words("cloud_start_refused", ""),
        "Codex Cloud didn't start this task."
    );
    assert_eq!(failure_words("cloud_task_limit", TASK_LIMIT), TASK_LIMIT);
}
