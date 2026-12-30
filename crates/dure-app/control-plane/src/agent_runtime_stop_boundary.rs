use crate::BackendDispatchError;
use crate::backend_log::{self, event};
use dure_app::{
    AgentIdV1, AgentRuntimeRetainedLoginV1, AgentRuntimeTransitionRecordV1, OperationIdV1,
};
use hmux_client::ManagedStopRefusalReason;

pub(crate) const SOURCE_RETAINED_CODE: &str = "agent_runtime_source_retained";

/// What kept a source when no reason a client words says it. It is for a
/// report and the log: a refusal names it beside its code, not as its
/// `reasonCode`, which a client takes for a cause waiting doesn't clear
/// (#4040).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum KeptCause {
    /// The Agent is bound to another session, or is gone.
    AgentMovedOn,
    /// The source had already ended, and the change takes only a running one.
    SourceEnded,
    /// Another session took the source's place.
    AnotherSession,
    /// The source is not what the change was planned for.
    NotAsPlanned,
    /// The Host reports no state the stop could check.
    StateNotReported,
    /// The provider holds other scheduled prompts than were agreed to.
    PromptsDiffer,
    /// The folder the Agent works in is gone.
    FolderMissing,
    /// No exact stop could be made from what is recorded of the source.
    RequestNotFormed,
    /// The Host says its runtime is not as the stop's reading had it, or could
    /// not compare them just then.
    HostReportsChange,
    /// The session's Host was still starting.
    HostStillStarting,
    /// The Host doesn't have what the stop needs.
    HostLacksCapability,
    /// The Host refused the stop for anything else.
    HostDeclined,
    /// Hmux refused the stop and didn't say why.
    HmuxDeclined,
}

impl KeptCause {
    const ALL: [Self; 13] = [
        Self::AgentMovedOn,
        Self::SourceEnded,
        Self::AnotherSession,
        Self::NotAsPlanned,
        Self::StateNotReported,
        Self::PromptsDiffer,
        Self::FolderMissing,
        Self::RequestNotFormed,
        Self::HostReportsChange,
        Self::HostStillStarting,
        Self::HostLacksCapability,
        Self::HostDeclined,
        Self::HmuxDeclined,
    ];

    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::AgentMovedOn => "agent_moved_on",
            Self::SourceEnded => "session_had_ended",
            Self::AnotherSession => "another_session_in_place",
            Self::NotAsPlanned => "session_not_as_planned",
            Self::StateNotReported => "session_state_not_reported",
            Self::PromptsDiffer => "scheduled_prompts_differ",
            Self::FolderMissing => "workspace_missing",
            Self::RequestNotFormed => "stop_request_not_formed",
            Self::HostReportsChange => "host_reports_change",
            Self::HostStillStarting => "host_still_starting",
            Self::HostLacksCapability => "host_lacks_capability",
            Self::HostDeclined => "host_declined",
            Self::HmuxDeclined => "hmux_declined",
        }
    }

    /// The cause a kept source's journal or answer names, when it is one.
    pub(crate) fn of(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|cause| cause.code() == code)
    }
}

impl From<Option<ManagedStopRefusalReason>> for KeptCause {
    fn from(reason: Option<ManagedStopRefusalReason>) -> Self {
        match reason {
            Some(ManagedStopRefusalReason::RuntimeChanged) => Self::HostReportsChange,
            Some(ManagedStopRefusalReason::StillStarting) => Self::HostStillStarting,
            Some(ManagedStopRefusalReason::HostLacksCapability) => Self::HostLacksCapability,
            Some(ManagedStopRefusalReason::HostRefused) => Self::HostDeclined,
            Some(ManagedStopRefusalReason::GenerationChanged) => Self::AnotherSession,
            Some(ManagedStopRefusalReason::Other) | None => Self::HmuxDeclined,
        }
    }
}

impl From<KeptCause> for SourceStopFailure {
    fn from(cause: KeptCause) -> Self {
        Self::SourceRetained(cause.code().into())
    }
}

/// Writes down what kept a source, when that is a [`KeptCause`]: the person
/// is told only that it was kept. They are told any other reason.
pub(crate) fn log_kept(agent: &AgentIdV1, change: &OperationIdV1, reason: &str) {
    if let Some(cause) = KeptCause::of(reason) {
        backend_log::record(event::source_kept(
            event::AgentId::of(agent),
            event::ChangeId::of(change),
            event::Reason::of(cause.code()),
        ));
    }
}

pub(crate) enum SourceStopFailure {
    /// The stop left the source running as it was, with why: a reason code a
    /// client can explain, or a [`KeptCause`].
    SourceRetained(String),
    /// The same, for a reason found on another login than the Agent's own:
    /// the one an account switch goes to (#2662).
    SourceRetainedFor {
        reason: String,
        login: AgentRuntimeRetainedLoginV1,
    },
    Failed(String),
}

/// Why a stop kept its source, as its journal keeps it: a reason code a
/// client can explain, and the login it is about when that isn't the
/// Agent's own (#2662).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct RetainedReason {
    pub code: Option<String>,
    pub login: Option<AgentRuntimeRetainedLoginV1>,
}

impl RetainedReason {
    pub(crate) fn of(journal: &AgentRuntimeTransitionRecordV1) -> Self {
        Self {
            code: journal.retained_reason.clone(),
            login: journal.retained_login,
        }
    }
}

impl From<String> for SourceStopFailure {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

/// The refusal of a stop whose process stays, with why when the stop said
/// (#2639, #2662): "source retained" alone tells a person nothing. It ends
/// its request, so the same idempotency key only repeats it.
pub(crate) fn source_retained(reason: Option<String>) -> BackendDispatchError {
    kept_source(RetainedReason {
        code: reason,
        login: None,
    })
}

/// The same refusal, naming beside the reason the login it is about when
/// that isn't the Agent's own, as `reasonLogin`: the codes are the same for
/// either login, and a client that doesn't read it words the Agent's own as
/// before (#2662).
pub(crate) fn kept_source(reason: RetainedReason) -> BackendDispatchError {
    let retained = BackendDispatchError::terminal(SOURCE_RETAINED_CODE);
    let Some(code) = reason.code else {
        return retained;
    };
    let details = match reason.login {
        _ if KeptCause::of(&code).is_some() => serde_json::json!({ "keptCause": code }),
        Some(login) => serde_json::json!({ "reasonCode": code, "reasonLogin": login.as_str() }),
        None => serde_json::json!({ "reasonCode": code }),
    };
    retained
        .with_message(&format!("the Agent's process was not stopped: {code}"))
        .with_details(details)
}

/// The reason a stop kept its process, when the refusal names one. Recovery
/// records this reason as its failure; the outer code describes only the
/// stop's outcome. Details on other failures do not have this meaning.
pub(crate) fn retained_reason(error: &BackendDispatchError) -> Option<&str> {
    if error.code != SOURCE_RETAINED_CODE {
        return None;
    }
    error
        .details
        .as_ref()?
        .get("reasonCode")?
        .as_str()
        .filter(|reason| !reason.is_empty())
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::BackendFailureDispositionV1;

    /// A stop whose process stays says why, when the stop said (#2639).
    #[test]
    fn a_retained_source_names_its_reason() {
        let named = source_retained(Some("agent_runtime_workspace_unavailable".into()));
        assert_eq!(named.code, SOURCE_RETAINED_CODE);
        assert!(
            named
                .message
                .contains("agent_runtime_workspace_unavailable")
        );
        assert_eq!(
            named.details,
            Some(serde_json::json!({ "reasonCode": "agent_runtime_workspace_unavailable" }))
        );
        assert_eq!(
            retained_reason(&named),
            Some("agent_runtime_workspace_unavailable")
        );
        assert_eq!(source_retained(None).details, None);
        assert_eq!(retained_reason(&source_retained(None)), None);
    }

    /// A reason found on the login a switch goes to says so beside its code,
    /// which stays the reason recovery reads (#2662).
    #[test]
    fn a_retained_source_names_the_login_its_reason_is_about() {
        let named = kept_source(RetainedReason {
            code: Some("codex_app_server_credential_unavailable".into()),
            login: Some(AgentRuntimeRetainedLoginV1::Target),
        });
        assert_eq!(
            named.details,
            Some(serde_json::json!({
                "reasonCode": "codex_app_server_credential_unavailable",
                "reasonLogin": "target",
            }))
        );
        assert_eq!(
            retained_reason(&named),
            Some("codex_app_server_credential_unavailable")
        );
        // Without a reason it names no login either.
        let bare = kept_source(RetainedReason {
            code: None,
            login: Some(AgentRuntimeRetainedLoginV1::Target),
        });
        assert_eq!(bare.details, None);
    }

    /// As a `reasonCode` the desktop would take it for a cause that waiting
    /// doesn't clear (#4040).
    #[test]
    fn a_kept_cause_is_never_the_refusals_reason_code() {
        for cause in KeptCause::ALL {
            let named = source_retained(Some(cause.code().into()));
            assert_eq!(
                named.details,
                Some(serde_json::json!({ "keptCause": cause.code() }))
            );
            assert_eq!(retained_reason(&named), None);
            assert!(event::Reason::of(cause.code()).is_some(), "{cause:?}");
        }
        assert_eq!(KeptCause::of("agent_working"), None);
    }

    #[test]
    fn only_a_retained_source_has_a_retained_reason() {
        let other = BackendDispatchError::terminal("another_failure")
            .with_details(serde_json::json!({ "reasonCode": "another_reason" }));
        assert_eq!(retained_reason(&other), None);
        for reason in [
            serde_json::Value::Null,
            serde_json::json!(7),
            serde_json::json!(""),
        ] {
            let retained =
                source_retained(None).with_details(serde_json::json!({ "reasonCode": reason }));
            assert_eq!(retained_reason(&retained), None);
        }
    }

    #[test]
    fn a_retained_source_is_terminal_for_transport_replay() {
        for reason in [None, Some("agent_working".to_owned())] {
            let error = source_retained(reason);
            assert_eq!(error.code, SOURCE_RETAINED_CODE);
            assert!(matches!(
                error.disposition,
                BackendFailureDispositionV1::Terminal
            ));
        }
    }
}
