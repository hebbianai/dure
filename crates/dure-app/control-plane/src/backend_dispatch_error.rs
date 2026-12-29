use crate::backend_log::event::{SystemCode, SystemRefusal};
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

/// What a person is told where other accounts can change the folder: with
/// `account`, whom Dure counts on this computer. The app and the command line
/// word it themselves, from the details.
fn shared_project_advice(account: Option<&str>) -> String {
    match account {
        Some(account) => format!(
            "Other accounts can change this folder, and “{account}” can sign in to this computer. \
             To use the folder, choose it in Dure’s main window."
        ),
        None => {
            "To use a folder other accounts can change, choose it in Dure’s main window.".into()
        }
    }
}

/// Windows is asked only where a folder was refused.
fn another_accounts_name() -> Option<String> {
    #[cfg(windows)]
    return hmux_local_platform::other_accounts::another_accounts_name()
        .ok()
        .flatten();
    #[cfg(not(windows))]
    None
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
        if cfg!(windows) && code == SHARED_ROOT {
            let account = another_accounts_name();
            return Self {
                code,
                message: shared_project_advice(account.as_deref()),
                details: account.map(|account| json!({ "otherAccount": account })),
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

/// Its code is a text from run time, so the log has none for it.
impl SystemRefusal for BackendDispatchError {
    fn system_code(&self) -> Option<SystemCode> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_folders_refusal_names_the_account_that_counts() {
        assert_eq!(
            shared_project_advice(Some("second")),
            "Other accounts can change this folder, and “second” can sign in to this computer. \
             To use the folder, choose it in Dure’s main window."
        );
        assert_eq!(
            shared_project_advice(None),
            "To use a folder other accounts can change, choose it in Dure’s main window."
        );
    }

    #[test]
    fn only_the_windows_refusal_is_worded_here() {
        let shared = BackendDispatchError::from(SHARED_ROOT);
        assert_eq!(shared.message == SHARED_ROOT, cfg!(not(windows)));
        let account = shared
            .details
            .map(|details| details["otherAccount"].clone());
        assert_eq!(account, another_accounts_name().map(Value::from));
        let other = BackendDispatchError::from("backend_project_root_unsafe");
        assert_eq!(other.message, "backend_project_root_unsafe");
    }
}
