//! Pull request facts Dure observed on the code host for the Runs it started.
//!
//! The backend's observer asks the host about the branch each Run was given
//! and records each change once, using the host's time to distinguish
//! repeated closes and reopenings across polls and backend restarts.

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
    #[serde(rename = "pr.closed")]
    Closed,
    #[serde(rename = "pr.reopened")]
    Reopened,
    #[serde(rename = "pr.merged")]
    Merged,
    #[serde(rename = "pr.checks")]
    Checks,
}

impl PullRequestEventKindV1 {
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Opened => "pr.opened",
            Self::Closed => "pr.closed",
            Self::Reopened => "pr.reopened",
            Self::Merged => "pr.merged",
            Self::Checks => "pr.checks",
        }
    }
}

/// The combined result for the head commit, as last observed on the host.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PullRequestCheckStateV1 {
    Failed,
    Passed,
    Running,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestChecksV1 {
    pub state: PullRequestCheckStateV1,
    pub head_commit: String,
}

impl PullRequestChecksV1 {
    // Two different observations can share the same clock tick.
    fn event_id(&self, url: &str, at_ms: i64) -> String {
        let state = match self.state {
            PullRequestCheckStateV1::Failed => "failed",
            PullRequestCheckStateV1::Passed => "passed",
            PullRequestCheckStateV1::Running => "running",
        };
        format!("pr.checks:{url}@{at_ms}:{state}:{}", self.head_commit)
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

/// Why a pull request is associated with an Agent. Older events are Run-owned.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestSourceV1 {
    #[default]
    Run,
    Claim,
}

impl PullRequestSourceV1 {
    fn is_run(&self) -> bool {
        *self == Self::Run
    }
}

/// Whose branch it is.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestEventSubjectV1 {
    pub agent_id: AgentIdV1,
    pub run: OperationIdV1,
}

impl PullRequestEventSubjectV1 {
    /// Each claimant can see the same URL without consuming a Run's event.
    #[must_use]
    pub fn claim_event_id(&self, id: &str) -> String {
        format!(
            "claim:{}/{}:{id}",
            self.agent_id.as_str(),
            self.run.as_str()
        )
    }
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
    #[serde(default, skip_serializing_if = "PullRequestSourceV1::is_run")]
    pub source: PullRequestSourceV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<PullRequestChecksV1>,
    /// When it happened, by the host's clock. A check rollup has no time
    /// of its own, so for pr.checks this is the observation time.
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
            event_id: pull_request_event_id(kind, &pull_request.url, occurred_at_ms),
            kind,
            evidence: PullRequestEvidenceV1::Observed,
            pull_request,
            subject,
            source: PullRequestSourceV1::Run,
            checks: None,
            occurred_at_ms,
            observed_at_ms,
        }
    }

    #[must_use]
    pub fn observed_checks(
        pull_request: PullRequestRefV1,
        subject: PullRequestEventSubjectV1,
        checks: PullRequestChecksV1,
        observed_at_ms: i64,
    ) -> Self {
        Self {
            event_id: checks.event_id(&pull_request.url, observed_at_ms),
            checks: Some(checks),
            ..Self::observed(
                PullRequestEventKindV1::Checks,
                pull_request,
                subject,
                observed_at_ms,
                observed_at_ms,
            )
        }
    }

    #[must_use]
    pub fn with_source(mut self, source: PullRequestSourceV1) -> Self {
        self.source = source;
        self.event_id = self.expected_id();
        self
    }

    fn expected_id(&self) -> String {
        let id = match &self.checks {
            Some(checks) => checks.event_id(&self.pull_request.url, self.observed_at_ms),
            None => pull_request_event_id(self.kind, &self.pull_request.url, self.occurred_at_ms),
        };
        match self.source {
            PullRequestSourceV1::Run => id,
            PullRequestSourceV1::Claim => self.subject.claim_event_id(&id),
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
        if self.occurred_at_ms < 0 || self.observed_at_ms < 0 {
            return Err(invalid("occurredAtMs", "times must be nonnegative"));
        }
        if self.checks.is_some() != (self.kind == PullRequestEventKindV1::Checks) {
            return Err(invalid("checks", "required only for pr.checks"));
        }
        if let Some(checks) = &self.checks {
            crate::domain_store::validate_git_object_id("checks.headCommit", &checks.head_commit)?;
            if self.occurred_at_ms != self.observed_at_ms {
                return Err(invalid("occurredAtMs", "checks use the observation time"));
            }
        }
        if self.event_id != self.expected_id() {
            return Err(invalid(
                "eventId",
                "must identify this pull request and occurrence",
            ));
        }
        Ok(())
    }
}

/// Keep the original IDs for the two facts that can only happen once.
#[must_use]
pub fn pull_request_event_id(
    kind: PullRequestEventKindV1,
    url: &str,
    occurred_at_ms: i64,
) -> String {
    match kind {
        PullRequestEventKindV1::Opened | PullRequestEventKindV1::Merged => {
            format!("{}:{url}", kind.code())
        }
        PullRequestEventKindV1::Closed
        | PullRequestEventKindV1::Reopened
        | PullRequestEventKindV1::Checks => {
            format!("{}:{url}@{occurred_at_ms}", kind.code())
        }
    }
}

/// An event with its place in the store's append order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestEventRecordV1 {
    pub sequence: i64,
    pub event: PullRequestEventV1,
}

/// The latest change the host reported for a pull request.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PullRequestStateV1 {
    Opened,
    Closed,
    Reopened,
    Merged,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestCheckFactV1 {
    pub state: PullRequestCheckStateV1,
    pub head_commit: String,
    pub at_ms: i64,
}

/// One pull request of a Run, folded from its events.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestFactV1 {
    #[serde(default)]
    pub source: PullRequestSourceV1,
    pub number: u64,
    pub url: String,
    pub state: PullRequestStateV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reopened_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<PullRequestCheckFactV1>,
}

/// A Run (or an Agent across its Runs) lists only pull requests it opened
/// or merged. Their history follows the URL even when another Run took over.
#[must_use]
pub fn listed_pull_request_facts(
    history: &[PullRequestEventRecordV1],
    belongs_to: impl Fn(&PullRequestEventSubjectV1) -> bool,
) -> Vec<PullRequestFactV1> {
    let events = history.iter().map(|record| &record.event);
    let mut sources = std::collections::BTreeMap::new();
    for event in events.clone().filter(|event| {
        matches!(
            event.kind,
            PullRequestEventKindV1::Opened | PullRequestEventKindV1::Merged
        ) && belongs_to(&event.subject)
    }) {
        let source = sources
            .entry(&event.pull_request.url)
            .or_insert(event.source);
        *source = (*source).min(event.source);
    }
    // State follows the URL, attribution follows the listing's subject.
    let mut facts =
        pull_request_facts(events.filter(|event| sources.contains_key(&event.pull_request.url)));
    for fact in &mut facts {
        fact.source = sources[&fact.url];
    }
    facts
}

/// Keep the latest host time of each lifecycle kind. Checks follow append
/// order because the observer's clock may repeat or move backwards.
#[must_use]
pub fn pull_request_facts<'a>(
    events: impl IntoIterator<Item = &'a PullRequestEventV1>,
) -> Vec<PullRequestFactV1> {
    let mut facts = std::collections::BTreeMap::new();
    for event in events {
        let pr = &event.pull_request;
        let fact = facts
            .entry((pr.number, &pr.url))
            .or_insert_with(|| PullRequestFactV1 {
                source: event.source,
                number: pr.number,
                url: pr.url.clone(),
                state: PullRequestStateV1::Opened,
                opened_at_ms: None,
                closed_at_ms: None,
                reopened_at_ms: None,
                merged_at_ms: None,
                checks: None,
            });
        let time = match event.kind {
            PullRequestEventKindV1::Opened => &mut fact.opened_at_ms,
            PullRequestEventKindV1::Closed => &mut fact.closed_at_ms,
            PullRequestEventKindV1::Reopened => &mut fact.reopened_at_ms,
            PullRequestEventKindV1::Merged => &mut fact.merged_at_ms,
            PullRequestEventKindV1::Checks => {
                if let Some(checks) = &event.checks {
                    fact.checks = Some(PullRequestCheckFactV1 {
                        state: checks.state,
                        head_commit: checks.head_commit.clone(),
                        at_ms: event.observed_at_ms,
                    });
                }
                continue;
            }
        };
        *time = (*time).max(Some(event.occurred_at_ms));
    }
    for fact in facts.values_mut() {
        // A merge is final. A reopen wins a tie at the host's time resolution.
        fact.state = if fact.merged_at_ms.is_some() {
            PullRequestStateV1::Merged
        } else if fact.closed_at_ms > fact.reopened_at_ms {
            PullRequestStateV1::Closed
        } else if fact.reopened_at_ms.is_some() {
            PullRequestStateV1::Reopened
        } else {
            PullRequestStateV1::Opened
        };
    }
    facts.into_values().collect()
}

/// One source of a branch in the pull request watch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchRunV1 {
    pub source: PullRequestSourceV1,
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
    fn a_claim_link_keeps_its_source_when_a_different_run_merges_it() {
        let opening = PullRequestEventV1::observed(
            PullRequestEventKindV1::Opened,
            pull_request(12),
            subject(),
            1,
            2,
        )
        .with_source(PullRequestSourceV1::Claim);
        let mut next = subject();
        next.run = OperationIdV1::new("next").unwrap();
        let history = [
            PullRequestEventRecordV1 {
                sequence: 1,
                event: opening,
            },
            PullRequestEventRecordV1 {
                sequence: 2,
                event: PullRequestEventV1::observed(
                    PullRequestEventKindV1::Merged,
                    pull_request(12),
                    next.clone(),
                    3,
                    4,
                ),
            },
        ];
        for (owner, source) in [(subject(), "claim"), (next, "run")] {
            let facts = listed_pull_request_facts(&history, |s| *s == owner);
            assert_eq!(serde_json::json!(facts)[0]["source"], source);
            assert_eq!(facts[0].state, PullRequestStateV1::Merged);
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
    fn checks_use_observation_time_and_do_not_change_the_pull_request_state() {
        let opened = PullRequestEventV1::observed(
            PullRequestEventKindV1::Opened,
            pull_request(12),
            subject(),
            1,
            2,
        );
        let head = "a".repeat(40);
        let check = |state: &str, at: i64| {
            let mut value = serde_json::to_value(&opened).unwrap();
            value["kind"] = serde_json::json!("pr.checks");
            value["eventId"] = serde_json::json!(format!(
                "pr.checks:{}@{at}:{state}:{head}",
                opened.pull_request.url
            ));
            value["occurredAtMs"] = at.into();
            value["observedAtMs"] = at.into();
            value["checks"] = serde_json::json!({"state": state, "headCommit": head});
            let event: PullRequestEventV1 = serde_json::from_value(value.clone()).unwrap();
            event.validate().unwrap();
            assert_eq!(serde_json::to_value(&event).unwrap(), value);
            event
        };
        let mut failed = check("failed", 3);
        let running = check("running", 4);
        let passed = check("passed", 5);
        let facts = pull_request_facts([&failed, &opened, &running, &passed]);
        assert_eq!(
            serde_json::to_value(facts).unwrap(),
            serde_json::json!([{
                "source":"run", "number":12, "url":opened.pull_request.url, "state":"opened", "openedAtMs":1,
                "checks":{"state":"passed","headCommit":head,"atMs":5}
            }])
        );
        failed.observed_at_ms += 1;
        assert!(failed.validate().is_err());
    }

    #[test]
    fn the_last_check_in_the_listing_wins_when_the_clock_goes_back() {
        let opened = PullRequestEventV1::observed(
            PullRequestEventKindV1::Opened,
            pull_request(12),
            subject(),
            1,
            2,
        );
        let check = |state, at| {
            PullRequestEventV1::observed_checks(
                pull_request(12),
                subject(),
                PullRequestChecksV1 {
                    state,
                    head_commit: "a".repeat(40),
                },
                at,
            )
        };
        let history = [
            PullRequestEventRecordV1 {
                sequence: 1,
                event: opened,
            },
            PullRequestEventRecordV1 {
                sequence: 2,
                event: check(PullRequestCheckStateV1::Failed, 10),
            },
            PullRequestEventRecordV1 {
                sequence: 3,
                event: check(PullRequestCheckStateV1::Passed, 9),
            },
        ];
        let facts = listed_pull_request_facts(&history, |_| true);
        let last = facts[0].checks.as_ref().unwrap();
        assert_eq!(
            (last.state, last.at_ms),
            (PullRequestCheckStateV1::Passed, 9)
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
    fn repeatable_ids_and_state_use_host_time_in_any_storage_order() {
        let observed = |kind: &str, at| {
            let kind = serde_json::from_value(serde_json::json!(kind)).unwrap();
            PullRequestEventV1::observed(kind, pull_request(12), subject(), at, 100)
        };
        let mut events = vec![observed("pr.opened", 10)];
        for (kind, at, state) in [
            ("pr.closed", 20, "closed"),
            ("pr.reopened", 30, "reopened"),
            ("pr.closed", 40, "closed"),
            ("pr.reopened", 50, "reopened"),
        ] {
            let mut event = observed(kind, at);
            event.validate().unwrap();
            assert_eq!(
                event.event_id,
                format!("{kind}:{}@{at}", event.pull_request.url)
            );
            events.push(event.clone());
            event.occurred_at_ms += 1;
            assert!(event.validate().is_err());
            let facts = pull_request_facts(&events);
            assert_eq!(serde_json::to_value(&facts[0]).unwrap()["state"], state);
            assert_eq!(pull_request_facts(events.iter().rev()), facts);
        }
        // Even a late transition cannot undo a merge.
        events.insert(0, observed("pr.merged", 45));
        assert_eq!(
            serde_json::to_value(pull_request_facts(events.iter().rev())).unwrap(),
            serde_json::json!([{
                "number": 12, "url": "https://github.com/example/app/pull/12",
                "source": "run", "state": "merged", "openedAtMs": 10, "closedAtMs": 40,
                "reopenedAtMs": 50, "mergedAtMs": 45
            }])
        );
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
                    source: PullRequestSourceV1::Run,
                    number: 12,
                    url: "https://github.com/example/app/pull/12".into(),
                    state: PullRequestStateV1::Merged,
                    closed_at_ms: None,
                    reopened_at_ms: None,
                    opened_at_ms: Some(10),
                    merged_at_ms: Some(20),
                    checks: None,
                },
                PullRequestFactV1 {
                    source: PullRequestSourceV1::Run,
                    number: 20,
                    url: "https://github.com/example/app/pull/20".into(),
                    state: PullRequestStateV1::Opened,
                    closed_at_ms: None,
                    reopened_at_ms: None,
                    opened_at_ms: Some(30),
                    merged_at_ms: None,
                    checks: None,
                },
            ]
        );
    }
}
