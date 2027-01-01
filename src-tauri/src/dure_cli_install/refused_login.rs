use serde::{Deserialize, Serialize};

/// Why a server that is on took no key, as the CLI says it and the app words
/// it: the case, and the key file other accounts may open with the command that
/// closes it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RefusedLogin {
    pub(super) reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) key_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) command: Option<String>,
}

impl RefusedLogin {
    /// The same without the parts that aren't `shown`. It stays a refused login:
    /// the app then shows the CLI's own sentence for it.
    pub(super) fn keeping(self, shown: impl Fn(&String) -> bool) -> Self {
        Self {
            reason: self.reason.filter(&shown),
            key_file: self.key_file.filter(&shown),
            command: self.command.filter(&shown),
        }
    }
}
