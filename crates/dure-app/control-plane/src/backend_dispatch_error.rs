use dure_provider_profile::shared_project::SHARED_ROOT;
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum BackendFailureDispositionV1 {
    Unassigned,
    StaleGeneration,
    RetrySame,
    Terminal,
}

fn shared_project_advice(code: &str, windows: bool) -> Option<&'static str> {
    (windows && code == SHARED_ROOT)
        .then_some("To use a folder other accounts can change, choose it in Dure’s main window.")
}

#[derive(Clone, Debug)]
pub(super) struct BackendDispatchError {
    pub(super) code: String,
    pub(super) message: String,
    pub(super) details: Option<Value>,
    pub(super) disposition: BackendFailureDispositionV1,
}

impl From<String> for BackendDispatchError {
    fn from(message: String) -> Self {
        let code = message
            .split(':')
            .next()
            .unwrap_or("backend_operation_failed")
            .to_string();
        if let Some(advice) = shared_project_advice(&code, cfg!(windows)) {
            return Self {
                code,
                message: advice.into(),
                details: None,
                disposition: BackendFailureDispositionV1::Terminal,
            };
        }
        Self {
            code,
            message,
            details: None,
            disposition: BackendFailureDispositionV1::RetrySame,
        }
    }
}

impl From<&str> for BackendDispatchError {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

impl BackendDispatchError {
    /// Nothing is known to have changed: the same request may be sent again.
    pub(super) fn retry_same(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
            disposition: BackendFailureDispositionV1::RetrySame,
        }
    }

    pub(super) fn deadline_exceeded() -> Self {
        Self::retry_same(
            "backend_request_deadline_exceeded",
            "backend request deadline exceeded",
        )
    }

    pub(super) fn terminal(code: &str) -> Self {
        Self::from(code).with_disposition(BackendFailureDispositionV1::Terminal)
    }

    /// Whether its message is a sentence for the person. Any other begins with
    /// the code, and may name the reason behind it.
    pub(super) fn is_worded(&self) -> bool {
        !self.message.starts_with(&self.code)
    }

    /// Its code, with the reason where the message names one.
    pub(super) fn into_coded(self) -> String {
        if self.is_worded() {
            self.code
        } else {
            self.message
        }
    }

    pub(super) fn with_message(mut self, message: &str) -> Self {
        self.message = message.into();
        self
    }

    pub(super) fn with_disposition(mut self, disposition: BackendFailureDispositionV1) -> Self {
        self.disposition = disposition;
        self
    }

    pub(super) fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    /// A provider refused to plan a launch. Its typed failure code names the
    /// check (integration, executable, permission, model) for the caller.
    pub(super) fn provider_preflight(code: &str, reason: &str) -> Self {
        Self {
            code: code.into(),
            message: format!("provider preflight check failed: {reason}"),
            details: Some(json!({ "reasonCode": reason })),
            disposition: BackendFailureDispositionV1::RetrySame,
        }
    }

    pub(super) fn stale_as_terminal(mut self) -> Self {
        if matches!(
            self.disposition,
            BackendFailureDispositionV1::Unassigned | BackendFailureDispositionV1::StaleGeneration
        ) {
            self.disposition = BackendFailureDispositionV1::Terminal;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_project_advice_only_replaces_the_windows_refusal() {
        assert_eq!(
            shared_project_advice(SHARED_ROOT, true),
            Some("To use a folder other accounts can change, choose it in Dure’s main window.")
        );
        assert_eq!(shared_project_advice(SHARED_ROOT, false), None);
        assert_eq!(
            shared_project_advice("backend_project_root_unsafe", true),
            None
        );
    }
}
