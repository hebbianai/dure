//! When an Agent ended, stopped, or rested without finishing its work (#4859).
//!
//! The backend is the one owner of these readings and of the person's
//! dismissal ("It's fine as it is"). Every reading carries an `episode`
//! identifier bound to the Agent's runtime and newest turn; dismissing that
//! episode hides it across desktop, phone and restarts until a new turn runs.

use serde::{Deserialize, Serialize};

use crate::{AgentIdV1, DomainStoreErrorV1};

pub const AGENT_UNFINISHED_SCHEMA_VERSION_V1: u16 = 1;
pub const MAX_UNFINISHED_EPISODE_BYTES_V1: usize = 256;
pub const MAX_UNFINISHED_LAST_SENTENCE_BYTES_V1: usize = 200;
pub const MAX_UNFINISHED_BRANCH_BYTES_V1: usize = 256;

/// How the Agent arrived at this unfinished state. Explicit stops stay distinct
/// so Work says "Stopped without a result" rather than "Ended without a result".
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentUnfinishedTriggerV1 {
    Ended,
    Rested,
    Stopped,
}

/// Structural turn-level evidence that the Agent ended without finishing.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentUnfinishedCauseV1 {
    Error,
    CutOff,
    NoCompletedTurn,
}

/// Uncommitted or unpushed work left in the Agent's dedicated worktree.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentUnfinishedWorktreeV1 {
    pub uncommitted_files: u32,
    pub unpushed_commits: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

impl AgentUnfinishedWorktreeV1 {
    #[must_use]
    pub fn has_work(&self) -> bool {
        self.uncommitted_files > 0 || self.unpushed_commits > 0
    }

    /// Plain English clauses for parent messages, e.g.
    /// `"4 changed files not committed · 2 commits not pushed on agent/fix"`.
    #[must_use]
    pub fn summary(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.uncommitted_files > 0 {
            let unit = if self.uncommitted_files == 1 {
                "file"
            } else {
                "files"
            };
            parts.push(format!(
                "{} changed {unit} not committed",
                self.uncommitted_files
            ));
        }
        if self.unpushed_commits > 0 {
            let unit = if self.unpushed_commits == 1 {
                "commit"
            } else {
                "commits"
            };
            let mut clause = format!("{} {unit} not pushed", self.unpushed_commits);
            if let Some(branch) = self.branch.as_deref().filter(|b| !b.is_empty()) {
                clause.push_str(&format!(" on {branch}"));
            }
            parts.push(clause);
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

/// One undismissed reading of an Agent that ended, stopped, or rested without a result.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentUnfinishedV1 {
    pub agent_id: AgentIdV1,
    pub episode: String,
    pub trigger: AgentUnfinishedTriggerV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<AgentUnfinishedCauseV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<AgentUnfinishedWorktreeV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sentence: Option<String>,
    pub observed_at_ms: i64,
}

/// The person's durable dismissal ("It's fine as it is") of one unfinished episode.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentUnfinishedDismissalV1 {
    pub agent_id: AgentIdV1,
    pub episode: String,
    pub dismissed_at_ms: i64,
}

impl AgentUnfinishedDismissalV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if !valid_episode(&self.episode) {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "episode",
                reason: "must be bounded, nonempty printable text".into(),
            });
        }
        if self.dismissed_at_ms < 0 {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "dismissedAtMs",
                reason: "must be nonnegative".into(),
            });
        }
        Ok(())
    }
}

#[must_use]
pub fn valid_episode(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_UNFINISHED_EPISODE_BYTES_V1
        && !value.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_summary_formats_singular_plural_and_branch() {
        let empty = AgentUnfinishedWorktreeV1 {
            uncommitted_files: 0,
            unpushed_commits: 0,
            branch: None,
        };
        assert!(!empty.has_work());
        assert_eq!(empty.summary(), None);

        let one = AgentUnfinishedWorktreeV1 {
            uncommitted_files: 1,
            unpushed_commits: 1,
            branch: Some("agent/fix".into()),
        };
        assert!(one.has_work());
        assert_eq!(
            one.summary().as_deref(),
            Some("1 changed file not committed · 1 commit not pushed on agent/fix")
        );

        let many = AgentUnfinishedWorktreeV1 {
            uncommitted_files: 4,
            unpushed_commits: 2,
            branch: None,
        };
        assert_eq!(
            many.summary().as_deref(),
            Some("4 changed files not committed · 2 commits not pushed")
        );
    }

    #[test]
    fn dismissal_validation_rejects_empty_control_and_negative_timestamp() {
        let ok = AgentUnfinishedDismissalV1 {
            agent_id: AgentIdV1::new("agent-1").unwrap(),
            episode: "stopped:op-1".into(),
            dismissed_at_ms: 100,
        };
        assert!(ok.validate().is_ok());

        for bad in [
            "",
            "\n",
            "a\0b",
            &"x".repeat(MAX_UNFINISHED_EPISODE_BYTES_V1 + 1),
        ] {
            let dismissal = AgentUnfinishedDismissalV1 {
                episode: bad.into(),
                ..ok.clone()
            };
            assert!(dismissal.validate().is_err(), "episode {bad:?} should fail");
        }
        assert!(
            AgentUnfinishedDismissalV1 {
                dismissed_at_ms: -1,
                ..ok
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn response_types_ignore_unknown_fields_for_forward_compatibility() {
        let parsed: AgentUnfinishedV1 = serde_json::from_value(serde_json::json!({
            "agentId": "agent-1",
            "episode": "rest:chat:item-1",
            "trigger": "rested",
            "cause": "error",
            "worktree": {
                "uncommittedFiles": 2,
                "unpushedCommits": 1,
                "branch": "agent/fix",
                "futureWorktreeField": true
            },
            "lastSentence": "Blocked on review.",
            "observedAtMs": 1234,
            "futureField": "ignored"
        }))
        .unwrap();
        assert_eq!(parsed.agent_id.as_str(), "agent-1");
        assert_eq!(parsed.worktree.as_ref().unwrap().uncommitted_files, 2);
    }
}
