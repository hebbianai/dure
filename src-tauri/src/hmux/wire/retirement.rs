use hmux_client::{
    SessionRetirementPolicy, SessionRetirementReceipt, SessionRetirementReceiptReason,
    SessionRetirementReceiptState,
};
use serde::Serialize;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRetirementPolicySummary {
    pub kind: &'static str,
    pub grace_period_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaneDepartureReceipt {
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<SessionRetirementPolicySummary>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaneAttachmentStatus {
    pub owner_id: String,
    pub session_id: String,
    pub workspace_id: String,
    pub state: &'static str,
    pub observer_attached: bool,
    pub controller_attached: bool,
}

pub(crate) fn preserved_receipt(
    reason: impl Into<String>,
    policy: Option<SessionRetirementPolicy>,
) -> PaneDepartureReceipt {
    PaneDepartureReceipt {
        state: "session_preserved",
        reason: Some(reason.into()),
        policy: policy.map(project_policy),
    }
}

pub(crate) fn project_receipt(
    receipt: SessionRetirementReceipt,
    fallback_policy: Option<SessionRetirementPolicy>,
) -> PaneDepartureReceipt {
    PaneDepartureReceipt {
        state: match receipt.state {
            SessionRetirementReceiptState::PolicyUpdated => "policy_updated",
            SessionRetirementReceiptState::RetirementArmed => "retirement_armed",
            SessionRetirementReceiptState::Eligible => "eligible",
            SessionRetirementReceiptState::SessionPreserved => "session_preserved",
            SessionRetirementReceiptState::Refused => "refused",
        },
        reason: receipt.reason.map(project_reason).map(str::to_string),
        policy: receipt.policy.or(fallback_policy).map(project_policy),
    }
}

pub(crate) fn project_policy(policy: SessionRetirementPolicy) -> SessionRetirementPolicySummary {
    match policy {
        SessionRetirementPolicy::AfterGracefulLastClientDepartureV1 { grace_period_ms } => {
            SessionRetirementPolicySummary {
                kind: "after_graceful_last_client_departure_v1",
                grace_period_ms,
            }
        }
    }
}

fn project_reason(reason: SessionRetirementReceiptReason) -> &'static str {
    match reason {
        SessionRetirementReceiptReason::PolicyNotConfigured => "policy_not_configured",
        SessionRetirementReceiptReason::OtherClientsAttached => "other_clients_attached",
        SessionRetirementReceiptReason::ProviderBusy => "provider_busy",
        SessionRetirementReceiptReason::ProviderIdentityChanged => "provider_identity_changed",
        SessionRetirementReceiptReason::ProcessObservationUnavailable => {
            "process_observation_unavailable"
        }
        SessionRetirementReceiptReason::PersistenceUnavailable => "persistence_unavailable",
        SessionRetirementReceiptReason::SessionExited => "session_exited",
        SessionRetirementReceiptReason::GenerationChanged => "generation_changed",
        SessionRetirementReceiptReason::HostExiting => "host_exiting",
        SessionRetirementReceiptReason::ManagedSession => "managed_session",
        SessionRetirementReceiptReason::UnsupportedAction => "unsupported_action",
    }
}
