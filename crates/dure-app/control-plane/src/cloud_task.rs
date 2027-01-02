//! Private details in a first cloud prompt. Only Finding crosses the check:
//! never a substring, a byte position, or even the size of a match.
//!
//! Built-in detail scanning is shared with `private_details` so cloud task
//! checks and redaction share one owner, and per-project redaction profiles
//! are enforced alongside built-in rules.

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use dure_app::{ProjectIdV1, ProjectRedactionProfileV1, find_all_pattern_spans, unmasked_segments};
use serde::Serialize;
use serde_json::json;
use tokio::io::AsyncWriteExt as _;

use crate::private_details::{Facts, email_spans, home_spans, host_spans, named_spans, path_end};
use crate::{BackendDispatchError, ServiceState};

pub(crate) use dure_backend_client::CLOUD_TASK_PRIVATE_CAPABILITY as CAPABILITY;
pub(crate) const CODE: &str = "cloud_task_private";
const LIMIT: Duration = Duration::from_secs(6);
const MAX: usize = 20;
/// How long a start may take from the question about its place to its launch.
const CLEAN_FOR: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    HomePath,
    Email,
    Login,
    PrivateHost,
    Key,
    ProjectRule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Finding {
    kind: Kind,
    line: usize,
}

fn line_number_at(text: &str, byte_offset: usize) -> usize {
    1 + text.as_bytes()[..byte_offset.min(text.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
}

// The rules share one table. Only matches that are not keys or explicit
// project redaction rules may be compared with the repository. A key block is
// recognized even with just its first line.
fn candidates<'a>(
    text: &'a str,
    facts: &Facts,
    profile: Option<&ProjectRedactionProfileV1>,
) -> Vec<(Finding, Option<&'a str>)> {
    let mut out = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let start = out.len();
        let mut add = |kind, value| {
            out.push((
                Finding {
                    kind,
                    line: index + 1,
                },
                value,
            ))
        };
        for (_, segment) in unmasked_segments(line, profile) {
            home_spans(segment, facts.home.as_deref(), |from, to| {
                add(Kind::HomePath, Some(&segment[from..to]))
            });
            email_spans(segment, |from, to| {
                add(Kind::Email, Some(&segment[from..to]))
            });
            for login in &facts.logins {
                named_spans(segment, login, |from, to| {
                    add(Kind::Login, Some(&segment[from..to]))
                });
            }
            host_spans(segment, facts.host.as_deref(), |from, to| {
                add(Kind::PrivateHost, Some(&segment[from..to]))
            });
        }
        if dure_team::redact::holds_known_key(line) {
            add(Kind::Key, None);
        }
        out[start..].sort_by_key(|(_, s)| s.map(|v| v.as_ptr()));
    }
    if let Some(profile) = profile {
        let mut profile_lines: Vec<usize> = find_all_pattern_spans(text, profile)
            .into_iter()
            .map(|span| line_number_at(text, span.start))
            .collect();
        profile_lines.sort_unstable();
        profile_lines.dedup();
        for line in profile_lines {
            out.push((
                Finding {
                    kind: Kind::ProjectRule,
                    line,
                },
                None,
            ));
        }
        out.sort_by_key(|(finding, _)| finding.line);
    }
    out.dedup_by_key(|(finding, v)| (finding.kind, v.map(|s| s.as_ptr()), finding.line));
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Search<'a> {
    Contents(&'a str),
    Path(&'a str),
}

// A committed path exempts only the occurrence in that path. An absolute home is never a tree entry.
fn searches<'a>(text: &'a str, kind: Kind, value: &'a str) -> impl Iterator<Item = Search<'a>> {
    let path = (kind != Kind::HomePath).then(|| {
        let at = value.as_ptr() as usize - text.as_ptr() as usize;
        let end = at + value.len();
        let boundary = |c| path_end(c) || c == '=';
        let before = text[..at].rsplit(boundary).next().unwrap_or_default();
        let after = text[end..]
            .split(boundary)
            .next()
            .unwrap_or_default()
            .trim_end_matches('.');
        &text[at - before.len()..end + after.len()]
    });
    // One tree entry is read at once. Searching all contents can take the time that is left.
    path.map(Search::Path)
        .into_iter()
        .chain(std::iter::once(Search::Contents(value)))
}

fn is_known(text: &str, kind: Kind, value: &str, known: &HashSet<Search<'_>>) -> bool {
    searches(text, kind, value).any(|search| known.contains(&search))
}

fn findings(
    text: &str,
    facts: &Facts,
    profile: Option<&ProjectRedactionProfileV1>,
    published: &HashSet<Search<'_>>,
) -> Vec<Finding> {
    let mut found = Vec::new();
    for (finding, value) in candidates(text, facts, profile) {
        if !value.is_some_and(|v| is_known(text, finding.kind, v, published)) {
            keep(&mut found, finding);
        }
    }
    found
}

fn keep(found: &mut Vec<Finding>, finding: Finding) {
    if found.len() == MAX {
        if found.iter().any(|f| f.kind == finding.kind) {
            return;
        }
        // Keep the first line of every kind even in a long list of repeats.
        if let Some(i) = (1..MAX)
            .rev()
            .find(|&i| found[..i].iter().any(|f| f.kind == found[i].kind))
        {
            found.remove(i);
        }
    }
    found.push(finding);
}

// Never pass a match in argv, capture matching lines, invoke a textconv
// filter, or let a partial clone fetch missing objects on demand.
fn git(root: &Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("git");
    command
        .current_dir(root)
        .args(["--no-replace-objects", "-c", "core.fsmonitor=false"])
        .env_clear()
        .envs(
            hebbian_bounded_process::person_launch::environment()
                .filter(|(name, _)| !name.to_string_lossy().starts_with("GIT_")),
        )
        .env("GIT_NO_LAZY_FETCH", "1")
        // Git before 2.45 doesn't know that variable: no way to a server is left to it.
        .env("GIT_ALLOW_PROTOCOL", "none")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

async fn contains(root: &Path, commit: &str, search: Search<'_>) -> bool {
    let mut command = git(root);
    let query;
    let value = match search {
        Search::Contents(value) => {
            command.args(["grep", "--no-textconv", "-q", "-F", "-f", "-", commit, "--"]);
            value
        }
        Search::Path(path) => {
            // Resolve one tree entry on stdin. A range or a second revision could also exit zero.
            if path.starts_with('/') || path.contains("..") || path.contains(['\0', '\n', '\r']) {
                return false;
            }
            command.args(["rev-list", "--quiet", "--no-walk", "--stdin"]);
            query = format!("{commit}:{path}\n");
            &query
        }
    };
    let Ok(mut child) = command.stdin(Stdio::piped()).stdout(Stdio::null()).spawn() else {
        return false;
    };
    let Some(mut input) = child.stdin.take() else {
        return false;
    };
    if input.write_all(value.as_bytes()).await.is_err() {
        return false;
    }
    drop(input);
    child.wait().await.is_ok_and(|s| s.success())
}

async fn base(root: &Path, provider: &str) -> Option<String> {
    let from = match provider {
        "codex" => "refs/remotes/origin/HEAD^{commit}",
        "claude" => "HEAD^{commit}",
        _ => return None,
    };
    let out = git(root)
        .args(["rev-parse", "--verify", from])
        .output()
        .await
        .ok()?;
    let sha = std::str::from_utf8(&out.stdout).ok()?.trim();
    (out.status.success()
        && matches!(sha.len(), 40 | 64)
        && sha.bytes().all(|b| b.is_ascii_hexdigit()))
    .then(|| sha.to_owned())
}

async fn against_repository(
    text: &str,
    facts: &Facts,
    profile: Option<&ProjectRedactionProfileV1>,
    root: Option<&Path>,
    provider: &str,
    limit: Duration,
) -> Vec<Finding> {
    let mut published = HashSet::new();
    if let Some(root) = root {
        let deadline = tokio::time::Instant::now() + limit;
        let mut checked = HashSet::new();
        let mut commit = None;
        let mut remaining = MAX;
        'candidate: for (finding, value) in candidates(text, facts, profile) {
            if remaining == 0 || tokio::time::Instant::now() >= deadline {
                break;
            }
            if let Some(value) = value {
                if commit.is_none() {
                    commit = tokio::time::timeout_at(deadline, base(root, provider))
                        .await
                        .ok()
                        .flatten();
                }
                let Some(commit) = &commit else { break };
                for search in searches(text, finding.kind, value) {
                    if checked.insert(search)
                        && tokio::time::Instant::now() < deadline
                        && tokio::time::timeout_at(deadline, contains(root, commit, search))
                            .await
                            .unwrap_or(false)
                    {
                        published.insert(search);
                    }
                    if published.contains(&search) {
                        continue 'candidate;
                    }
                }
            }
            remaining -= 1;
        }
    }
    findings(text, facts, profile, &published)
}

async fn check(
    state: &ServiceState,
    project_id: Option<&ProjectIdV1>,
    root: Option<&Path>,
    provider: &str,
    text: &str,
) -> Result<Vec<Finding>, BackendDispatchError> {
    let profile = match project_id {
        Some(project_id) => crate::project_redaction::read_profile(&state.home, project_id)?,
        None => None,
    };
    let facts = Facts::read(&state.store, &state.agent_providers).await;
    Ok(against_repository(text, &facts, profile.as_ref(), root, provider, LIMIT).await)
}

pub(crate) fn refusal(provider: &str, findings: &[Finding]) -> BackendDispatchError {
    let mut message = explain("task", provider, findings);
    message.push_str(" Change the text or start here on this computer.");
    BackendDispatchError::terminal(CODE)
        .with_message(&message)
        .with_details(json!({"findings":findings}))
}

impl Kind {
    fn words(self) -> &'static str {
        match self {
            Kind::HomePath => "a home folder path",
            Kind::Email => "an email address",
            Kind::Login => "a Dure login",
            Kind::PrivateHost => "a private host",
            Kind::Key => "a key or token",
            Kind::ProjectRule => "a project redaction match",
        }
    }
}

fn explain(subject: &str, provider: &str, findings: &[Finding]) -> String {
    let cloud = match provider {
        "codex" => "Codex Cloud",
        "claude" => "Claude's cloud",
        "antigravity" => "Antigravity Remote",
        _ => "the cloud",
    };
    let mut message = format!("This {subject} wasn't sent to {cloud}.");
    // The transport accepts a message of at most 512 bytes. The clients
    // have all the locations in the structured details.
    for (i, finding) in findings.iter().take(3).enumerate() {
        let what = finding.kind.words();
        let line = finding.line;
        message.push_str(&if i == 0 {
            format!(" Line {line} has {what}")
        } else {
            format!(", line {line} {what}")
        });
    }
    if findings.len() > 3 {
        message.push_str(&format!(", and {} more", findings.len() - 3));
    }
    message.push('.');
    message
}

/// Applies to one start. Only an explicit confirmation can survive a folder
/// question. A clean check never becomes the person's consent.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Checked {
    digest: dure_app::AgentSpawnPromptDigestV1,
    provider: String,
    project: String,
    confirmed: bool,
}

impl Checked {
    fn new(
        digest: dure_app::AgentSpawnPromptDigestV1,
        provider: &str,
        project: &crate::project_catalog::ProjectAuthority,
    ) -> Self {
        Self {
            digest,
            provider: provider.to_owned(),
            project: project.projection().id.clone(),
            confirmed: false,
        }
    }

    pub(crate) fn confirmation(&self) -> Option<dure_app::AgentSpawnPromptDigestV1> {
        self.confirmed.then(|| self.digest.clone())
    }

    /// The operation identifies the immutable plan. Apply still authorizes
    /// the actual text and checks that the saved digest covers that plan.
    pub(crate) fn after_wait(
        state: &ServiceState,
        receipt: &dure_app::AgentSpawnJournalReceiptV1,
    ) -> Option<Self> {
        let request = &receipt.plan.request;
        if !matches!(
            request.worktree,
            dure_app::AgentSpawnWorktreePolicyV1::Cloud { .. }
        ) {
            return None;
        }
        let folder = state
            .folder_questions
            .folders
            .of(&state.home, &receipt.operation_id)?;
        Some(Self {
            digest: folder.confirmed_prompt_digest?,
            provider: request.provider_id.as_str().to_owned(),
            project: request.project_id.as_str().to_owned(),
            confirmed: true,
        })
    }

    pub(crate) fn covers(&self, request: &dure_app::AgentSpawnPreviewRequestV1) -> bool {
        request.prompt_digest.as_ref() == Some(&self.digest)
            && request.provider_id.as_str() == self.provider
            && request.project_id.as_str() == self.project
    }
}

#[derive(Default)]
struct CleanState {
    revision: u64,
    entries: VecDeque<(Checked, Instant)>,
}

/// What the check before a start found clean. The start itself has to decide
/// the same: Git may answer the first time and be too slow the second, and the
/// person would read a refusal of a task that Dure sent to the cloud itself.
/// Tracks a revision bumped on every [`Clean::forget`] so an in-flight check
/// that started before a profile update can never store a stale clean entry.
#[derive(Default)]
pub(crate) struct Clean(Mutex<CleanState>);

impl Clean {
    pub(crate) fn revision(&self) -> u64 {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .revision
    }

    fn keep_if_revision(&self, checked: Checked, expected_revision: u64) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.revision != expected_revision {
            return;
        }
        state
            .entries
            .retain(|(other, at)| *other != checked && at.elapsed() < CLEAN_FOR);
        if state.entries.len() == 32 {
            state.entries.pop_front();
        }
        state.entries.push_back((checked, Instant::now()));
    }

    fn holds(&self, checked: &Checked) -> bool {
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state
            .entries
            .iter()
            .any(|(other, at)| other == checked && at.elapsed() < CLEAN_FOR)
    }

    pub(crate) fn forget(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.entries.clear();
        state.revision = state.revision.wrapping_add(1);
    }
}

fn project_id_of(project: &crate::project_catalog::ProjectAuthority) -> Option<ProjectIdV1> {
    ProjectIdV1::new(project.projection().id.clone()).ok()
}

/// The check before a start, which the start then goes by.
pub(crate) async fn first_check(
    state: &ServiceState,
    project: Option<&crate::project_catalog::ProjectAuthority>,
    provider: &str,
    text: &str,
) -> Result<Vec<Finding>, BackendDispatchError> {
    let revision = state.cloud_tasks.revision();
    let project_id = project.and_then(project_id_of);
    let found = check(
        state,
        project_id.as_ref(),
        project.map(|p| p.root()),
        provider,
        text,
    )
    .await?;
    if found.is_empty()
        && let Some(project) = project
    {
        let digest = dure_app::AgentSpawnPromptDigestV1::sha256(text);
        state
            .cloud_tasks
            .keep_if_revision(Checked::new(digest, provider, project), revision);
    }
    Ok(found)
}

/// Whether the cloud was given this start's task already, or may have been.
/// The conversation records that first and never sends the same message again.
pub(crate) async fn handed_over(
    state: &ServiceState,
    receipt: &dure_app::AgentSpawnJournalReceiptV1,
) -> bool {
    crate::agent_start::structured_prompt(state, receipt)
        .await
        .is_some()
}

pub(crate) async fn before_note(
    state: &ServiceState,
    project: &crate::project_catalog::ProjectAuthority,
    owned: bool,
    provider: &str,
    text: &str,
    confirmed: Option<&str>,
) -> Result<Checked, BackendDispatchError> {
    let digest = dure_app::AgentSpawnPromptDigestV1::sha256(text);
    let confirmed = confirmed == Some(digest.as_str());
    let checked = Checked::new(digest, provider, project);
    if !confirmed && !state.cloud_tasks.holds(&checked) {
        let project_id = (!owned).then(|| project_id_of(project)).flatten();
        let found = check(
            state,
            project_id.as_ref(),
            (!owned).then(|| project.root()),
            provider,
            text,
        )
        .await?;
        if !found.is_empty() {
            return Err(refusal(provider, &found));
        }
    }
    Ok(Checked {
        confirmed,
        ..checked
    })
}

pub(crate) async fn discard(
    state: &ServiceState,
    authority: &crate::BackendRequestAuthority,
    receipt: &dure_app::AgentSpawnJournalReceiptV1,
) -> Result<(), BackendDispatchError> {
    if receipt.last_sequence == 1 {
        crate::agent_spawn_discard::discard_as(state, authority, &receipt.operation_id, CODE)
            .await?;
    }
    Ok(())
}

pub(crate) async fn guard_apply(
    state: &ServiceState,
    authority: &crate::BackendRequestAuthority,
    receipt: &dure_app::AgentSpawnJournalReceiptV1,
    text: &str,
) -> Result<(), BackendDispatchError> {
    if handed_over(state, receipt).await {
        return Ok(());
    }
    let project = crate::projects_catalog_before_effects(state)
        .await
        .ok()
        .filter(|_| receipt.plan.authority.project_id.as_str() != receipt.plan.agent_id.as_str())
        .and_then(|catalog| crate::agent_start::execution_project(state, &catalog, receipt).ok())
        .filter(|p| crate::agent_spawn_apply::validate_project_authority(receipt, p).is_ok());
    let provider = receipt.plan.request.provider_id.as_str();
    let project_id = project.as_ref().and_then(project_id_of).or_else(|| {
        (receipt.plan.authority.project_id.as_str() != receipt.plan.agent_id.as_str())
            .then(|| ProjectIdV1::new(receipt.plan.authority.project_id.as_str()).ok())
            .flatten()
    });
    let found = check(
        state,
        project_id.as_ref(),
        project.as_ref().map(|p| p.root()),
        provider,
        text,
    )
    .await?;
    if found.is_empty() {
        return Ok(());
    }
    discard(state, authority, receipt).await?;
    Err(refusal(provider, &found))
}

#[cfg(test)]
mod tests;

pub(crate) mod later;
