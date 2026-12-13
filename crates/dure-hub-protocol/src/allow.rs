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
        };
        assert_eq!(
            serde_json::to_value(&once).unwrap(),
            json!({"scope": "once"})
        );
        let partial: AllowShown =
            serde_json::from_value(json!({"scope": "turn", "partial": true, "later": 1})).unwrap();
        assert_eq!(
            partial,
            AllowShown {
                scope: "turn".to_string(),
                partial: true,
            }
        );
    }
}
