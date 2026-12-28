use dure_provider_profile::shared_project::SHARED_ROOT;
use serde::Serialize;
use serde_json::Value;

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
