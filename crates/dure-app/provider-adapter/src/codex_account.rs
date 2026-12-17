//! What Codex App Server's own `account/read` answer says of its login.
//!
//! Everything that asks App Server whether its login is usable reads the
//! answer here: the native driver before Codex shows its sign-in screen, and
//! the account usage check after a limits read failed.

use serde_json::Value;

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
    use super::codex_account_signed_out;
    use serde_json::json;

    #[test]
    fn only_an_absent_account_that_requires_a_sign_in_is_signed_out() {
        // As Codex 0.178.0 answers after its refresh token was already used.
        assert!(codex_account_signed_out(&json!({
            "account": null,
            "userId": null,
            "requiresOpenaiAuth": true,
            "workspaceRouting": null
        })));
        assert!(!codex_account_signed_out(&json!({
            "account": {"type": "chatgpt", "email": "person@example.invalid", "planType": "pro"},
            "requiresOpenaiAuth": true
        })));
        // A provider that needs no OpenAI login has no account to sign in.
        assert!(!codex_account_signed_out(
            &json!({"account": null, "requiresOpenaiAuth": false})
        ));
        assert!(!codex_account_signed_out(
            &json!({"requiresOpenaiAuth": true})
        ));
        assert!(!codex_account_signed_out(&json!({"account": null})));
        assert!(!codex_account_signed_out(&json!(null)));
    }
}
