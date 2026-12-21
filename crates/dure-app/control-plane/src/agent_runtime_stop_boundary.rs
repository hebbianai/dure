use crate::BackendDispatchError;

pub(crate) const SOURCE_RETAINED_CODE: &str = "agent_runtime_source_retained";

pub(crate) enum SourceStopFailure {
    /// The stop left the source running as it was, with why when the stop
    /// said: a reason code a client can explain.
    SourceRetained(Option<String>),
    Failed(String),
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
    let retained = BackendDispatchError::terminal(SOURCE_RETAINED_CODE);
    match reason {
        Some(reason) => retained
            .with_message(&format!("the Agent's process was not stopped: {reason}"))
            .with_details(serde_json::json!({ "reasonCode": reason })),
        None => retained,
    }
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
