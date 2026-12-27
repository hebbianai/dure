//! What a phone showed when the person pressed Allow (#359, #1246).
//!
//! A phone sends it with Allow, for a chat agent's request and for a terminal
//! agent's alike, so the computer can take Allow only for a request the person
//! could see. A phone that predates it sends nothing, and each kind of request
//! says what such a phone had on its card. Deny never carries it.

use serde::{Deserialize, Serialize};

/// The scope of an Allow that holds for this request only.
pub const ALLOW_ONCE: &str = "once";

/// What the card showed with the Allow that was pressed.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AllowShown {
    /// How long the Allow holds, as the computer named it: `once`, `turn`, or
    /// a scope a later computer adds.
    pub scope: String,
    /// The card said that it does not show the whole request.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
    /// With "Always allow", the rule the card showed it saves: the Host's
    /// `AgentApprovalRequest::always`, relayed to the phone with the agent's
    /// state. The computer takes that answer only for this rule, and a phone
    /// that predates it sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    /// The card showed the requested file list, including every outside file
    /// (`AgentChatPendingKind::Permission`, `whole_with_files`). It does not
    /// repeat the list: what waits under a request's ID never changes. For any
    /// other request it says nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub files: bool,
    /// Every listed file's complete diff was available on the card (#2596).
    /// Separate from the older paths-only proof. Like the list, the changes
    /// are immutable under the request ID and never echoed in the greeting.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub diffs: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_whole_request_names_only_its_scope() {
        let once = AllowShown {
            scope: ALLOW_ONCE.to_string(),
            partial: false,
            rule: None,
            files: false,
            diffs: false,
        };
        assert_eq!(
            serde_json::to_value(&once).unwrap(),
            json!({"scope": "once"})
        );
        let with_files = AllowShown {
            files: true,
            ..once
        };
        assert_eq!(
            serde_json::to_value(&with_files).unwrap(),
            json!({"scope": "once", "files": true})
        );
        let partial: AllowShown =
            serde_json::from_value(json!({"scope": "turn", "partial": true, "later": 1})).unwrap();
        assert_eq!(
            partial,
            AllowShown {
                scope: "turn".to_string(),
                partial: true,
                rule: None,
                files: false,
                diffs: false,
            }
        );
    }

    #[test]
    fn showing_chat_diffs_is_distinct_from_showing_paths() {
        let wire = json!({"scope":"once", "files":true, "diffs":true});
        let shown: AllowShown = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(shown).unwrap(), wire);
    }

    #[test]
    fn always_allow_names_the_rule_its_card_showed() {
        let always = AllowShown {
            scope: "always".to_string(),
            partial: false,
            rule: Some("Bash(*)".to_string()),
            files: false,
            diffs: false,
        };
        let sent = serde_json::to_value(&always).unwrap();
        assert_eq!(sent, json!({"scope": "always", "rule": "Bash(*)"}));
        assert_eq!(serde_json::from_value::<AllowShown>(sent).unwrap(), always);
    }
}
