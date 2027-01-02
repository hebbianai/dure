//! Where the changes of a cloud agent's turn are, which a timeline keeps in
//! that turn as [`AGENT_CLOUD_RESULT_EVIDENCE_KIND_V1`] evidence once Dure
//! has tried to bring its branch into the project (#4429).
//!
//! It is evidence rather than a body of its own, so a reader that does not
//! know it leaves it out. The desktop chat reads it in
//! `src/lib/agents/chat/cloudResult.ts`.

use serde::{Deserialize, Serialize};

use super::{AGENT_DURE_EVIDENCE_NAMESPACE_V1, AgentTimelineItemBodyV1};

pub const AGENT_CLOUD_RESULT_EVIDENCE_KIND_V1: &str = "cloud_result";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentCloudResultStateV1 {
    /// The project's branch is exactly the commit that was named.
    Here,
    /// The branch could not be brought in: the network, a login, a branch that
    /// isn't on `origin`, or a stop before it was here.
    NotFetched,
    /// `origin` holds another commit there than the one that was named.
    Different,
    /// The project's branch of that name is checked out, so it did not move.
    CheckedOut,
    /// The project's branch of that name holds commits of somebody else, so it
    /// stayed as it was.
    OwnCommits,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentCloudResultV1 {
    pub branch: String,
    pub commit: String,
    pub state: AgentCloudResultStateV1,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_address_warning"
    )]
    pub address_warning: Option<AgentCloudAddressWarningV1>,
}

/// Commits with an address Dure didn't find in the default branch's history.
/// Only the commit IDs leave the check.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentCloudAddressWarningV1 {
    #[serde(deserialize_with = "warning_repository")]
    pub repository: AgentCloudRepositoryV1,
    pub count: usize,
    /// Up to twenty full IDs, newest first.
    pub commits: Vec<String>,
}

/// A warning from a later writer cannot make the branch unreadable. Discard
/// malformed findings without reporting any of their contents.
fn read_address_warning<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<AgentCloudAddressWarningV1>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value::<AgentCloudAddressWarningV1>(value)
        .ok()
        .filter(|warning| {
            (1..=warning.count.min(20)).contains(&warning.commits.len())
                && warning
                    .commits
                    .iter()
                    .all(|id| crate::domain_store::validate_git_object_id("commits", id).is_ok())
        }))
}

fn warning_repository<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<AgentCloudRepositoryV1, D::Error> {
    Ok(
        AgentCloudRepositoryV1::deserialize(deserializer)
            .unwrap_or(AgentCloudRepositoryV1::Unknown),
    )
}

impl AgentCloudAddressWarningV1 {
    fn summary(&self) -> String {
        use AgentCloudRepositoryV1::{Internal, Private, Public, Unknown};
        let audience = match self.repository {
            Public => "Everyone can see the branch.",
            Internal => "Everyone in the company can see the branch.",
            Unknown => "Dure couldn't tell who can see this repository.",
            Private => return String::new(),
        };
        let mut ids = self
            .commits
            .iter()
            .filter_map(|id| id.get(..8))
            .collect::<Vec<_>>()
            .join(", ");
        if self.count > self.commits.len() {
            ids.push_str(", …");
        }
        let affected = if self.count == 1 {
            format!("1 commit ({ids}) contains")
        } else {
            format!("{} commits ({ids}) contain", self.count)
        };
        format!(
            " {affected} an email address Dure didn't find in the default branch's history. {audience} Tell the person. They can delete the branch on GitHub, rewrite the commits with a no-reply address and push under a new name. GitHub may still serve the old commits by ID, so GitHub Support may need to remove them. This is for the person to decide. Do not delete, rewrite or push anything on your own."
        )
    }
}

pub const AGENT_CLOUD_PUSH_REQUEST_EVIDENCE_KIND_V1: &str = "cloud_push_request";

/// What Dure added to a cloud agent's first message about its changes. It
/// stands in that turn, so nobody has to guess what the agent was told.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentCloudPushRequestV1 {
    pub branch: String,
    pub repository: AgentCloudRepositoryV1,
    /// The person lets agents push to this repository, so Dure asked for a
    /// push as in a private one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allowed: bool,
}

/// Who sees a push to the project's repository. Dure asks for one unless the
/// task says not to publish only when it is private; otherwise it asks to
/// publish only what the task asks for.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentCloudRepositoryV1 {
    Private,
    /// Everyone in the company that owns it.
    Internal,
    Public,
    Unknown,
}

pub const AGENT_CLOUD_CHANGES_WAITING_EVIDENCE_KIND_V1: &str = "cloud_changes_waiting";

/// A cloud agent's turn ended with changes that it did not push, so they are
/// only in the cloud. The person can have them pushed to `branch`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentCloudChangesWaitingV1 {
    pub branch: String,
    pub repository: AgentCloudRepositoryV1,
    /// Its `owner/name` on GitHub, which a lasting yes is given for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl AgentCloudChangesWaitingV1 {
    /// What `body` holds; `None` for any other body.
    #[must_use]
    pub fn read(body: &AgentTimelineItemBodyV1) -> Option<Self> {
        read_dure_evidence(body, AGENT_CLOUD_CHANGES_WAITING_EVIDENCE_KIND_V1)
    }

    #[must_use]
    pub fn into_body(self) -> AgentTimelineItemBodyV1 {
        dure_evidence(AGENT_CLOUD_CHANGES_WAITING_EVIDENCE_KIND_V1, self)
    }

    /// What the agent that started this one hears. It can't answer for the
    /// person, so it is told whose decision a push is.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "Its changes are still in the cloud: it didn't push them. If your own task calls for a push, ask it to push to `{}`. Otherwise that is for the person to decide.",
            self.branch
        )
    }
}

impl AgentCloudPushRequestV1 {
    #[must_use]
    pub fn into_body(self) -> AgentTimelineItemBodyV1 {
        dure_evidence(AGENT_CLOUD_PUSH_REQUEST_EVIDENCE_KIND_V1, self)
    }
}

fn dure_evidence(kind: &str, value: impl Serialize) -> AgentTimelineItemBodyV1 {
    AgentTimelineItemBodyV1::ProviderEvidence {
        namespace: AGENT_DURE_EVIDENCE_NAMESPACE_V1.to_owned(),
        kind: kind.to_owned(),
        value: serde_json::to_value(value).unwrap_or_default(),
    }
}

fn read_dure_evidence<T: serde::de::DeserializeOwned>(
    body: &AgentTimelineItemBodyV1,
    expected: &str,
) -> Option<T> {
    match body {
        AgentTimelineItemBodyV1::ProviderEvidence {
            namespace,
            kind,
            value,
        } if namespace == AGENT_DURE_EVIDENCE_NAMESPACE_V1 && kind == expected => {
            serde_json::from_value(value.clone()).ok()
        }
        _ => None,
    }
}

impl AgentCloudResultV1 {
    /// The result `body` holds; `None` for any other body.
    #[must_use]
    pub fn read(body: &AgentTimelineItemBodyV1) -> Option<Self> {
        read_dure_evidence(body, AGENT_CLOUD_RESULT_EVIDENCE_KIND_V1)
    }

    #[must_use]
    pub fn into_body(self) -> AgentTimelineItemBodyV1 {
        dure_evidence(AGENT_CLOUD_RESULT_EVIDENCE_KIND_V1, self)
    }

    /// What the agent that started this one hears.
    #[must_use]
    pub fn summary(&self) -> String {
        let Self { branch, commit, .. } = self;
        let mut summary = match self.state {
            AgentCloudResultStateV1::Here => {
                format!("Its changes are in this project, in branch `{branch}` at `{commit}`.")
            }
            AgentCloudResultStateV1::NotFetched => format!(
                "Dure couldn't bring in its branch `{branch}`, which should be on origin at `{commit}`. Check that it is there, then fetch it with `git fetch origin {branch}`."
            ),
            AgentCloudResultStateV1::Different => format!(
                "Dure didn't take its branch `{branch}`: on origin it isn't at `{commit}`, the commit that was named. Ask the agent what it pushed."
            ),
            AgentCloudResultStateV1::CheckedOut => format!(
                "Its changes are on origin, in branch `{branch}` at `{commit}`. The branch of that name in this project is checked out, so Dure didn't move it."
            ),
            AgentCloudResultStateV1::OwnCommits => format!(
                "Its changes are on origin, in branch `{branch}` at `{commit}`. The branch of that name in this project has commits of its own, so Dure left it as it was."
            ),
        };
        if let Some(warning) = &self.address_warning {
            summary.push_str(&warning.summary());
        }
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_finding_survives_a_round_trip_and_old_readers_keep_the_state() {
        #[derive(Deserialize)]
        struct OldResult {
            branch: String,
            commit: String,
            state: AgentCloudResultStateV1,
        }
        let old = json!({"branch":"codex/dure-1","commit":"a".repeat(40),"state":"here"});
        let plain: AgentCloudResultV1 = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(&plain).unwrap(), old);
        for (repository, audience) in [
            ("public", "Everyone can see"),
            ("internal", "Everyone in the company can see"),
            ("unknown", "Dure couldn't tell who can see this repository"),
        ] {
            let mut value = old.clone();
            value["addressWarning"] = json!({
                "repository":repository, "count":2, "commits":["a".repeat(40), "b".repeat(40)]
            });
            let result: AgentCloudResultV1 = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(serde_json::to_value(&result).unwrap(), value);
            let older: OldResult = serde_json::from_value(value).unwrap();
            assert_eq!(older.branch, plain.branch);
            assert_eq!(older.commit, plain.commit);
            assert_eq!(older.state, plain.state);
            let summary = result.summary();
            assert!(summary.starts_with(&plain.summary()));
            for words in [
                audience,
                "2 commits",
                "aaaaaaaa, bbbbbbbb",
                "Tell the person",
                "no-reply",
                "new name",
                "GitHub Support",
                "person to decide",
            ] {
                assert!(summary.contains(words), "{words}");
            }
        }
    }

    #[test]
    fn cloud_address_warnings_cannot_hide_the_result() {
        let mut value = json!({"branch":"codex/test","commit":"a".repeat(40),"state":"here",
            "addressWarning":{"repository":"partners","count":1,"commits":["b".repeat(40)]}});
        let result: AgentCloudResultV1 = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(
            result.address_warning.unwrap().repository,
            AgentCloudRepositoryV1::Unknown
        );
        value["addressWarning"]["count"] = json!("invalid");
        let result: AgentCloudResultV1 = serde_json::from_value(value).unwrap();
        assert_eq!(result.address_warning, None);
        assert_eq!(result.branch, "codex/test");
    }

    #[test]
    fn a_push_request_is_evidence_of_dures_own() {
        let request = AgentCloudPushRequestV1 {
            branch: "codex/dure-1".into(),
            repository: AgentCloudRepositoryV1::Private,
            allowed: false,
        };
        assert_eq!(
            serde_json::to_value(request.into_body()).unwrap(),
            json!({"type":"provider_evidence","namespace":"dure","kind":"cloud_push_request",
                "value":{"branch":"codex/dure-1","repository":"private"}})
        );
    }

    #[test]
    fn a_result_reads_only_from_dures_own_evidence() {
        let result = AgentCloudResultV1 {
            branch: "codex/dure-1".into(),
            commit: "a".repeat(40),
            state: AgentCloudResultStateV1::CheckedOut,
            address_warning: None,
        };
        let body = result.clone().into_body();
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            json!({"type":"provider_evidence","namespace":"dure","kind":"cloud_result",
                "value":{"branch":"codex/dure-1","commit":"a".repeat(40),"state":"checked_out"}})
        );
        assert_eq!(AgentCloudResultV1::read(&body), Some(result));
        let AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. } = body else {
            panic!("evidence");
        };
        assert_eq!(
            AgentCloudResultV1::read(&AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "provider.codex".into(),
                kind,
                value,
            }),
            None
        );
    }
}
