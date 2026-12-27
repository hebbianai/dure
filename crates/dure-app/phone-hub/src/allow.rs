//! The computer's one check of a phone's Allow, for a chat agent's request and
//! a terminal agent's alike (#359, #1246).
//!
//! The phone draws the card, but only the computer answers for every phone
//! ever released. It takes Allow only when the phone says what it showed
//! (`AllowShown`), under the scope the request has. What a phone that sends
//! nothing had on its card differs by kind of request, so each caller decides
//! what `None` stands for.

use dure_hub_protocol::allow::AllowShown;

/// What the computer sent the phone about a request.
pub(crate) struct Asked<'a> {
    /// The text it sent says everything that Allow allows.
    pub whole: bool,
    /// How long Allow holds (`dure_hub_protocol::allow::ALLOW_ONCE` unless the
    /// request says otherwise).
    pub scope: &'a str,
}

/// Whether to take a phone's Allow: it showed the request under the scope the
/// request has, and the request was whole or the card said that it was not.
pub(crate) fn takes_allow(asked: &Asked<'_>, shown: Option<&AllowShown>) -> bool {
    shown.is_some_and(|shown| shown.scope == asked.scope && (asked.whole || shown.partial))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::allow::ALLOW_ONCE;

    fn shown(scope: &str, partial: bool) -> AllowShown {
        AllowShown {
            scope: scope.to_string(),
            partial,
            rule: None,
            files: false,
            diffs: false,
        }
    }

    #[test]
    fn allow_is_taken_only_as_the_phone_showed_it() {
        let whole = Asked {
            whole: true,
            scope: ALLOW_ONCE,
        };
        assert!(takes_allow(&whole, Some(&shown("once", false))));
        assert!(takes_allow(&whole, Some(&shown("once", true))));
        assert!(!takes_allow(&whole, None));
        assert!(!takes_allow(&whole, Some(&shown("turn", false))));
        let part = Asked {
            whole: false,
            scope: "turn",
        };
        assert!(!takes_allow(&part, Some(&shown("turn", false))));
        assert!(takes_allow(&part, Some(&shown("turn", true))));
        assert!(!takes_allow(&part, Some(&shown("once", true))));
    }
}
