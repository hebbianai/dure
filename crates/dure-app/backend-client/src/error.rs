//! The one error a backend request fails with: a stable code, a message and,
//! for some codes, details.
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DureBackendTransportError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl DureBackendTransportError {
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details: None,
        }
    }

    /// The backend's or the transport's code, for a native caller to branch on.
    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// The capability the selected backend does not declare, when that is
    /// why the request was refused before it was sent.
    pub fn missing_capability(&self) -> Option<&str> {
        (self.code == "backend_transport_capability_missing")
            .then(|| self.details.as_ref()?.get("capability")?.as_str())
            .flatten()
    }

    pub fn with_details(code: &str, message: &str, details: Option<Value>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details,
        }
    }
}
