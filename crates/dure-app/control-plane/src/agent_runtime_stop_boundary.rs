use crate::BackendDispatchError;
use dure_app::{AgentRuntimeRetainedLoginV1, AgentRuntimeTransitionRecordV1};

pub(crate) const SOURCE_RETAINED_CODE: &str = "agent_runtime_source_retained";

pub(crate) enum SourceStopFailure {
    /// The stop left the source running as it was, with why when the stop
    /// said: a reason code a client can explain.
    SourceRetained(Option<String>),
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
