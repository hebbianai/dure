//! Pull request facts Dure observed on the code host for the Runs it started.
//!
//! The backend's observer asks the host about the branch each Run was given
//! and records what it saw as typed events: `pr.opened`, `pr.merged`. Each
//! event is the host's own fact (`evidence: observed`), named for the Run and
//! Agent whose branch it is. Its id is the kind plus the pull request's URL,
//! so recording the same fact again, after a restart or a repeated answer,
//! changes nothing.

use serde::{Deserialize, Serialize};

use crate::{AgentIdV1, DomainStoreErrorV1, OperationIdV1};

pub const PULL_REQUEST_EVENT_SCHEMA_VERSION_V1: u16 = 1;

const MAX_BRANCH_BYTES: usize = 256;
const MAX_NAME_BYTES: usize = 100;
const MAX_URL_BYTES: usize = 512;

/// What happened to a pull request.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub enum PullRequestEventKindV1 {
    #[serde(rename = "pr.opened")]
    Opened,
    #[serde(rename = "pr.merged")]
    Merged,
}

impl PullRequestEventKindV1 {
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Opened => "pr.opened",
            Self::Merged => "pr.merged",
        }
    }
}

/// How Dure knows a fact. Every event here is the host's own answer.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestEvidenceV1 {
    Observed,
}

/// Which pull request.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestRefV1 {
    /// `owner/name`, as the host names the repository.
    pub repository: String,
    pub number: u64,
    /// `https://<host>/<owner>/<name>/pull/<number>`.
    pub url: String,
    pub head_branch: String,
}

/// Whose branch it is.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestEventSubjectV1 {
    pub agent_id: AgentIdV1,
    pub run: OperationIdV1,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestEventV1 {
    pub schema_version: u16,
    pub event_id: String,
    pub kind: PullRequestEventKindV1,
    pub evidence: PullRequestEvidenceV1,
    pub pull_request: PullRequestRefV1,
    pub subject: PullRequestEventSubjectV1,
    /// When it happened, by the host's clock.
    pub occurred_at_ms: i64,
    /// When this backend saw it, by its own clock.
    pub observed_at_ms: i64,
}

impl PullRequestEventV1 {
    /// A fact the host reported, with the id it is recorded under.
    #[must_use]
    pub fn observed(
        kind: PullRequestEventKindV1,
        pull_request: PullRequestRefV1,
        subject: PullRequestEventSubjectV1,
        occurred_at_ms: i64,
        observed_at_ms: i64,
    ) -> Self {
        Self {
            schema_version: PULL_REQUEST_EVENT_SCHEMA_VERSION_V1,
            event_id: pull_request_event_id(kind, &pull_request.url),
            kind,
            evidence: PullRequestEvidenceV1::Observed,
            pull_request,
            subject,
            occurred_at_ms,
            observed_at_ms,
        }
    }

    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != PULL_REQUEST_EVENT_SCHEMA_VERSION_V1 {
            return Err(invalid(
                "schemaVersion",
                "unsupported pull request event schema",
            ));
        }
        let pull_request = &self.pull_request;
        let Some((owner, name)) = pull_request.repository.split_once('/') else {
            return Err(invalid("pullRequest.repository", "must be owner/name"));
        };
        if !host_name(owner) || !host_name(name) {
            return Err(invalid(
                "pullRequest.repository",
                "must be owner/name in letters, digits, '-', '_' and '.'",
            ));
        }
        if pull_request.number == 0 {
            return Err(invalid("pullRequest.number", "must be positive"));
        }
        if !canonical_url(pull_request) {
            return Err(invalid(
                "pullRequest.url",
                "must be https://<host>/<repository>/pull/<number>",
            ));
        }
        if pull_request.head_branch.is_empty()
            || pull_request.head_branch.len() > MAX_BRANCH_BYTES
            || pull_request.head_branch.chars().any(char::is_control)
        {
            return Err(invalid(
                "pullRequest.headBranch",
                "must be 1 to 256 bytes without control characters",
            ));
        }
        if self.event_id != pull_request_event_id(self.kind, &pull_request.url) {
            return Err(invalid(
                "eventId",
                "must be the kind and the pull request URL",
            ));
        }
        if self.occurred_at_ms < 0 || self.observed_at_ms < 0 {
            return Err(invalid("occurredAtMs", "times must be nonnegative"));
        }
        Ok(())
    }
}

/// The id a fact is recorded under: one per kind and pull request.
#[must_use]
pub fn pull_request_event_id(kind: PullRequestEventKindV1, url: &str) -> String {
    format!("{}:{url}", kind.code())
}

/// An event with its place in the store's append order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestEventRecordV1 {
    pub sequence: i64,
    pub event: PullRequestEventV1,
}

/// One pull request of a Run, folded from its events.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestFactV1 {
    pub number: u64,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_at_ms: Option<i64>,
}

/// The pull requests these events name, by number, each with the time of
/// every kind recorded for it.
#[must_use]
pub fn pull_request_facts<'a>(
    events: impl IntoIterator<Item = &'a PullRequestEventV1>,
) -> Vec<PullRequestFactV1> {
    let mut facts: Vec<PullRequestFactV1> = Vec::new();
    for event in events {
        let url = &event.pull_request.url;
        let index = match facts.iter().position(|fact| &fact.url == url) {
            Some(index) => index,
            None => {
                facts.push(PullRequestFactV1 {
                    number: event.pull_request.number,
                    url: url.clone(),
                    opened_at_ms: None,
                    merged_at_ms: None,
                });
                facts.len() - 1
            }
        };
        let time = match event.kind {
            PullRequestEventKindV1::Opened => &mut facts[index].opened_at_ms,
            PullRequestEventKindV1::Merged => &mut facts[index].merged_at_ms,
        };
        *time = Some(event.occurred_at_ms);
    }
    facts.sort_by(|left, right| {
        left.number
            .cmp(&right.number)
            .then(left.url.cmp(&right.url))
    });
    facts
}

/// A Run that was given its own branch, as the observer watches it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchRunV1 {
    pub run: OperationIdV1,
    pub agent_id: AgentIdV1,
    pub branch: String,
    /// The Run's own worktree.
    pub checkout_path: String,
    /// The Git directory every worktree of the repository shares.
    pub git_common_dir: String,
    pub started_at_ms: i64,
}

/// The branch Runs whose receipts changed since a reader last looked.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BranchRunChangesV1 {
    pub runs: Vec<BranchRunV1>,
    /// The newest receipt change in the store, where the next read starts.
    pub through_ms: Option<i64>,
}

fn host_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_NAME_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn canonical_url(pull_request: &PullRequestRefV1) -> bool {
    let Some(rest) = pull_request.url.strip_prefix("https://") else {
        return false;
    };
    let Some((host, path)) = rest.split_once('/') else {
        return false;
    };
    pull_request.url.len() <= MAX_URL_BYTES
        && !host.is_empty()
        && host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b':'))
        && path == format!("{}/pull/{}", pull_request.repository, pull_request.number)
}

fn invalid(field: &'static str, reason: &str) -> DomainStoreErrorV1 {
    DomainStoreErrorV1::InvalidRecord {
        field,
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pull_request(number: u64) -> PullRequestRefV1 {
        PullRequestRefV1 {
            repository: "example/app".into(),
            number,
            url: format!("https://github.com/example/app/pull/{number}"),
            head_branch: "agent/fix-login".into(),
        }
    }

    fn subject() -> PullRequestEventSubjectV1 {
        PullRequestEventSubjectV1 {
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            run: OperationIdV1::new("spawn-1").unwrap(),
        }
    }

    #[test]
    fn an_observed_event_is_recorded_under_its_kind_and_url() {
        let event = PullRequestEventV1::observed(
            PullRequestEventKindV1::Merged,
            pull_request(12),
            subject(),
            1_000,
            2_000,
        );
        event.validate().unwrap();
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            serde_json::json!({
                "schemaVersion": 1,
                "eventId": "pr.merged:https://github.com/example/app/pull/12",
                "kind": "pr.merged",
                "evidence": "observed",
                "pullRequest": {
                    "repository": "example/app",
                    "number": 12,
                    "url": "https://github.com/example/app/pull/12",
                    "headBranch": "agent/fix-login"
                },
                "subject": { "agentId": "agent-1", "run": "spawn-1" },
                "occurredAtMs": 1000,
                "observedAtMs": 2000
            })
        );
    }

    #[test]
    fn an_event_whose_url_id_or_names_disagree_is_refused() {
        let valid = PullRequestEventV1::observed(
            PullRequestEventKindV1::Opened,
            pull_request(12),
            subject(),
            1,
            1,
        );
        let mut cases = Vec::new();
        let mut other_number = valid.clone();
        other_number.pull_request.url = "https://github.com/example/app/pull/13".into();
        cases.push(other_number);
        let mut query = valid.clone();
        query.pull_request.url.push_str("?tab=files");
        cases.push(query);
        let mut plain = valid.clone();
        plain.pull_request.url = "http://github.com/example/app/pull/12".into();
        cases.push(plain);
        let mut repository = valid.clone();
        repository.pull_request.repository = "example".into();
        cases.push(repository);
        let mut id = valid.clone();
        id.event_id = "pr.merged:https://github.com/example/app/pull/12".into();
        cases.push(id);
        let mut branch = valid.clone();
        branch.pull_request.head_branch = String::new();
        cases.push(branch);
        for case in cases {
            assert!(case.validate().is_err(), "{case:?}");
        }
        // Another host the person's `gh` signs in to is fine.
        let mut enterprise = pull_request(12);
        enterprise.url = "https://git.example.com/example/app/pull/12".into();
        PullRequestEventV1::observed(PullRequestEventKindV1::Opened, enterprise, subject(), 1, 1)
            .validate()
            .unwrap();
    }

    #[test]
    fn facts_fold_each_pull_requests_kinds_in_number_order() {
        let events = [
            PullRequestEventV1::observed(
                PullRequestEventKindV1::Opened,
                pull_request(20),
                subject(),
                30,
                31,
            ),
            PullRequestEventV1::observed(
                PullRequestEventKindV1::Opened,
                pull_request(12),
                subject(),
                10,
                11,
            ),
            PullRequestEventV1::observed(
                PullRequestEventKindV1::Merged,
                pull_request(12),
                subject(),
                20,
                21,
            ),
        ];
        assert_eq!(
            pull_request_facts(&events),
            [
                PullRequestFactV1 {
                    number: 12,
                    url: "https://github.com/example/app/pull/12".into(),
                    opened_at_ms: Some(10),
                    merged_at_ms: Some(20),
                },
                PullRequestFactV1 {
                    number: 20,
                    url: "https://github.com/example/app/pull/20".into(),
                    opened_at_ms: Some(30),
                    merged_at_ms: None,
                },
            ]
        );
    }
}
