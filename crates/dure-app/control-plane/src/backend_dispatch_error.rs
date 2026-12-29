use dure_provider_adapter::CONTINUE_MODEL_UNSUPPORTED;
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

#[derive(Clone, Debug)]
pub(super) struct BackendDispatchError {
    pub(super) code: String,
    pub(super) message: String,
    pub(super) details: Option<Value>,
    pub(super) disposition: BackendFailureDispositionV1,
}

const CONTINUE_MODEL_GUIDANCE: &str =
    "Continue takes its model from its own configuration. Remove the model selection.";

pub(super) fn preflight_message(reason: &str) -> String {
    match reason {
        CONTINUE_MODEL_UNSUPPORTED => CONTINUE_MODEL_GUIDANCE.into(),
        _ => format!("provider preflight check failed: {reason}"),
    }
}

impl From<String> for BackendDispatchError {
    fn from(message: String) -> Self {
        if message == CONTINUE_MODEL_UNSUPPORTED {
            return Self {
                code: message,
                message: CONTINUE_MODEL_GUIDANCE.into(),
                details: None,
                disposition: BackendFailureDispositionV1::Terminal,
            };
        }
        let code = message
            .split(':')
            .next()
            .unwrap_or("backend_operation_failed")
            .to_string();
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
