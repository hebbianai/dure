//! What Codex App Server's own `account/read` answer says of its login.
//!
//! Everything that asks App Server about its login reads the answer here. A
//! Chat launch starts only on a login the answer confirms. The native driver
//! shows Codex's sign-in gate, and the account usage check lists a login
//! signed out, only on an answer that says outright there is none.

use serde_json::Value;

/// Whether an `account/read` result confirms a login a session can run on:
/// it names an account, or says App Server needs no OpenAI sign-in.
#[must_use]
pub fn codex_account_confirmed(result: &Value) -> bool {
    result
        .get("account")
        .is_some_and(|account| !account.is_null())
        || result.get("requiresOpenaiAuth").and_then(Value::as_bool) == Some(false)
}

/// Whether an `account/read` result says App Server has no usable login: no
/// account, where it requires an OpenAI sign-in. A missing login and one
/// whose token Codex can no longer refresh (its refresh token expired, was
/// already used or was revoked) answer alike (Codex 0.178.0). A refresh that
/// failed for a passing reason, such as an unreachable server, makes App
/// Server answer with an error instead, which is no result.
#[must_use]
pub fn codex_account_signed_out(result: &Value) -> bool {
    result.get("account") == Some(&Value::Null)
        && result.get("requiresOpenaiAuth").and_then(Value::as_bool) == Some(true)
}

#[cfg(test)]
mod tests {
    use super::{codex_account_confirmed, codex_account_signed_out};
    use serde_json::{Value, json};

    /// Each answer with whether it confirms a login and whether it says
    /// there is none. A malformed answer does neither.
    #[test]
    fn an_answer_confirms_a_login_says_there_is_none_or_neither() {
        let answers: [(Value, bool, bool); 7] = [
            // As Codex 0.178.0 answers after its refresh token was already used.
            (
                json!({"account": null, "userId": null, "requiresOpenaiAuth": true,
                    "workspaceRouting": null}),
                false,
                true,
            ),
            (
                json!({"account": {"type": "chatgpt", "email": "person@example.invalid",
                    "planType": "pro"}, "requiresOpenaiAuth": true}),
                true,
                false,
            ),
            // A provider that needs no OpenAI login has no account to sign in.
            (
                json!({"account": null, "requiresOpenaiAuth": false}),
                true,
                false,
            ),
            (json!({"requiresOpenaiAuth": true}), false, false),
            (json!({"account": null}), false, false),
            (json!({}), false, false),
            (json!(null), false, false),
        ];
        for (answer, confirmed, signed_out) in answers {
            assert_eq!(codex_account_confirmed(&answer), confirmed, "{answer}");
            assert_eq!(codex_account_signed_out(&answer), signed_out, "{answer}");
        }
    }
}
