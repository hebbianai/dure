//! What a provider itself reported about a failed turn, which a timeline
//! keeps as [`AGENT_TURN_FAILURE_CAUSE_EVIDENCE_KIND_V1`] evidence in that
//! turn, before its failure.
//!
//! It is evidence rather than a body of its own, so a reader that does not
//! know it leaves it out. The provider's words follow as the turn's
//! [`AGENT_PROVIDER_ERROR_CODE_V1`] error row, which every reader shows as is;
//! a reader that knows this kind leads with its own sentence for the cause
//! and shows those words beneath it. The desktop chat reads it in
//! `src/lib/agents/chat/turnFailureCause.ts`, and the phone hub sends it as a
//! row of its own from [`AgentTurnFailureCauseV1::read`].

use serde::{Deserialize, Serialize};

use super::AgentTimelineItemBodyV1;

/// The provider evidence kind of a failed turn's cause, with an
/// [`AgentTurnFailureCauseV1`] as its value.
pub const AGENT_TURN_FAILURE_CAUSE_EVIDENCE_KIND_V1: &str = "turn_failure_cause";

/// The error row code for what the provider itself said about a failure, in
/// its own words.
pub const AGENT_PROVIDER_ERROR_CODE_V1: &str = "provider_assistant_error";

/// The cause's `error` when the quota of the model that ran is used up, while
/// the provider does not say whether its other models have room (#1925).
pub const AGENT_MODEL_QUOTA_CAUSE_V1: &str = "model_quota_exhausted";

/// Why a turn was cut off by a fault that passes by itself (#4529).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentPassingFaultCauseV1 {
    ConnectionLost,
    Overloaded,
    ServerError,
}

impl AgentPassingFaultCauseV1 {
    /// The word it is written as.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ConnectionLost => "connection_lost",
            Self::Overloaded => "overloaded",
            Self::ServerError => "server_error",
        }
    }
}

/// The provider's own class for a failure and the HTTP status of the request
/// that failed, each `null` when the provider gave none.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentTurnFailureCauseV1 {
    pub error: Option<String>,
    pub status: Option<u16>,
    /// The runtime version the provider required when it refused the model
    /// for the runtime Dure pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_runtime_version: Option<String>,
}

impl AgentTurnFailureCauseV1 {
    /// Why the turn was cut off, when the fault passes by itself, so that the
    /// same turn can go on (#4529): the provider answered with a server error or was overloaded,
    /// or the request got no answer, which Claude also calls a
    /// `server_error`, with no status. A request that was refused, or a class
    /// that says nothing, fails the same way again.
    #[must_use]
    pub fn passing(&self) -> Option<AgentPassingFaultCauseV1> {
        if self.required_runtime_version.is_some() {
            return None;
        }
        match (self.status, self.error.as_deref()) {
            (None, Some("server_error")) | (Some(408), _) => {
                Some(AgentPassingFaultCauseV1::ConnectionLost)
            }
            (None | Some(500..), Some("overloaded")) | (Some(529), _) => {
                Some(AgentPassingFaultCauseV1::Overloaded)
            }
            (Some(500..), _) => Some(AgentPassingFaultCauseV1::ServerError),
            _ => None,
        }
    }

    /// The cause `body` holds when it is a failed turn's cause evidence that
    /// reads as one; `None` for any other body.
    #[must_use]
    pub fn read(body: &AgentTimelineItemBodyV1) -> Option<Self> {
        let AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. } = body else {
            return None;
        };
        if kind != AGENT_TURN_FAILURE_CAUSE_EVIDENCE_KIND_V1 {
            return None;
        }
        serde_json::from_value(value.clone()).ok()
    }

    /// The evidence body of this cause under `namespace`.
    #[must_use]
    pub fn into_body(self, namespace: &str) -> AgentTimelineItemBodyV1 {
        AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: namespace.to_owned(),
            kind: AGENT_TURN_FAILURE_CAUSE_EVIDENCE_KIND_V1.to_owned(),
            value: serde_json::to_value(self).unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_cause_reads_only_from_its_own_evidence() {
        let cause = AgentTurnFailureCauseV1 {
            error: Some("model_not_found".into()),
            status: Some(404),
            required_runtime_version: None,
        };
        let body = cause.clone().into_body("provider.claude");
        assert_eq!(AgentTurnFailureCauseV1::read(&body), Some(cause));
        let evidence = |kind: &str, value| AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: "provider.claude".into(),
            kind: kind.into(),
            value,
        };
        assert_eq!(
            AgentTurnFailureCauseV1::read(&evidence("prompt_state", json!({ "error": null }))),
            None
        );
        assert_eq!(
            AgentTurnFailureCauseV1::read(&evidence(
                AGENT_TURN_FAILURE_CAUSE_EVIDENCE_KIND_V1,
                json!({ "error": 7, "status": null })
            )),
            None
        );
        assert_eq!(
            AgentTurnFailureCauseV1::read(&AgentTimelineItemBodyV1::Error {
                code: AGENT_PROVIDER_ERROR_CODE_V1.into(),
                message: "words".into(),
            }),
            None
        );
    }

    #[test]
    fn only_a_lost_connection_or_a_server_fault_passes_by_itself() {
        use AgentPassingFaultCauseV1::{ConnectionLost, Overloaded, ServerError};
        for (error, status, passing) in [
            (Some("server_error"), None, Some(ConnectionLost)),
            (None, Some(408), Some(ConnectionLost)),
            (Some("overloaded"), None, Some(Overloaded)),
            (Some("overloaded"), Some(529), Some(Overloaded)),
            (Some("server_error"), Some(529), Some(Overloaded)),
            (Some("server_error"), Some(500), Some(ServerError)),
            (Some("unknown"), Some(502), Some(ServerError)),
            (Some("server_error"), Some(400), None),
            (Some("overloaded"), Some(400), None),
            (Some("invalid_request"), Some(400), None),
            (Some("model_not_found"), Some(404), None),
            (None, Some(403), None),
            (Some("max_output_tokens"), None, None),
            (Some("unknown"), None, None),
            (None, None, None),
        ] {
            let cause = AgentTurnFailureCauseV1 {
                error: error.map(str::to_owned),
                status,
                required_runtime_version: None,
            };
            assert_eq!(cause.passing(), passing, "{cause:?}");
        }
    }

    /// The value keeps the shape released readers take: `error` and `status`
    /// as `null` when missing, the required version only when known.
    #[test]
    fn the_value_names_a_missing_class_and_status_as_null() {
        let AgentTimelineItemBodyV1::ProviderEvidence { value, .. } = AgentTurnFailureCauseV1 {
            error: None,
            status: Some(529),
            required_runtime_version: None,
        }
        .into_body("provider.claude") else {
            panic!("evidence");
        };
        assert_eq!(value, json!({ "error": null, "status": 529 }));
        let required = AgentTurnFailureCauseV1 {
            error: Some("unknown".into()),
            status: Some(400),
            required_runtime_version: Some("2.1.290".into()),
        };
        let AgentTimelineItemBodyV1::ProviderEvidence { value, .. } =
            required.clone().into_body("provider.claude")
        else {
            panic!("evidence");
        };
        assert_eq!(
            value,
            json!({ "error": "unknown", "status": 400, "requiredRuntimeVersion": "2.1.290" })
        );
        assert_eq!(
            AgentTurnFailureCauseV1::read(&AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "provider.claude".into(),
                kind: AGENT_TURN_FAILURE_CAUSE_EVIDENCE_KIND_V1.into(),
                value,
            }),
            Some(required)
        );
    }
}
