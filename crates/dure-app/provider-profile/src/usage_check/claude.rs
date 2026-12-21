//! The account usage request Claude Code's `/usage` view makes, as the usage
//! check makes it with an account's stored login (#3202). The host sends it
//! through its own HTTP client (`UsageHttp`): the desktop's, or a backend's.
//!
//! The token goes only into the request's bearer header; no error, log or
//! reading carries it.

use std::collections::BTreeMap;
use std::future::Future;

use serde_json::Value;

use super::snapshot::{
    ClaudeExtraUsage, ClaudeUsageReading, ClaudeUsageWindow, ClaudeUsageWindowKind,
};
use super::stored_login::{StoredLoginUnreadable, claude_oauth_login};

const USAGE_ENDPOINT: &str = "https://api.anthropic.com/api/oauth/usage";
/// The API accepts a Claude login's OAuth bearer under this beta.
const OAUTH_BETA: &str = "oauth-2025-04-20";
/// The request did not get a response: no network, or the service did not
/// answer in time.
pub const SERVICE_UNREACHABLE: &str = "claude_usage_unreachable";
/// The largest usage response the check reads.
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// The stored access token is past its expiry.
pub const LOGIN_EXPIRED: &str = "claude_usage_login_expired";
/// The stored login could not be read, so it says nothing.
const CREDENTIAL_UNREADABLE: &str = "claude_usage_credential_unreadable";
/// No Claude login is stored.
const NOT_SIGNED_IN: &str = "claude_usage_not_signed_in";

/// One GET of the usage check, as the host's HTTP client sends it: no
/// redirects, a deadline, and the token marked sensitive where the client
/// can mark it.
pub trait UsageHttp: Send + Sync {
    /// GET `url` with `bearer` as its bearer token and `headers`. The answer
    /// holds at most `max_bytes + 1` bytes of the body in
    /// [`UsageHttpBody::Read`], or [`UsageHttpBody::OverLimit`] once the body
    /// is known to be larger than `max_bytes`. For a status outside
    /// 200..=299 the port may answer an empty `Read` without reading the
    /// body. `Err` when no response came or its body could not be read.
    fn get<'a>(
        &'a self,
        url: &'a str,
        bearer: &'a str,
        headers: &'a [(&'a str, &'a str)],
        max_bytes: usize,
    ) -> impl Future<Output = Result<UsageHttpAnswer, Unreachable>> + Send + 'a;
}

/// A response to one GET: its status and what the port read of its body.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UsageHttpAnswer {
    pub status: u16,
    pub body: UsageHttpBody,
}

/// What a port read of a response's body. The check itself decides whether
/// it is larger than it reads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UsageHttpBody {
    Read(Vec<u8>),
    /// The port stopped reading once the body was larger than allowed.
    OverLimit,
}

/// No response came: no network, or the service did not answer in time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unreachable;

/// The account's usage, read at `now_ms` with the Claude login the host read
/// from the account's stores (`Ok(None)` when none holds one). The
/// credential is dropped before the request goes out.
pub async fn read_usage<H: UsageHttp>(
    http: &H,
    stored: Result<Option<Vec<u8>>, StoredLoginUnreadable>,
    now_ms: u64,
) -> Result<ClaudeUsageReading, &'static str> {
    let credential = stored
        .map_err(|StoredLoginUnreadable| CREDENTIAL_UNREADABLE)?
        .ok_or(NOT_SIGNED_IN)?;
    let token = access_token(&credential, now_ms)?;
    drop(credential);
    let response = request_usage(http, &token).await?;
    parse_usage(&response)
}

/// The access token of the Claude login a stored credential holds, while it
/// is unexpired at `now_ms`.
fn access_token(credential: &[u8], now_ms: u64) -> Result<String, &'static str> {
    let login = claude_oauth_login(credential)
        .map_err(|_| CREDENTIAL_UNREADABLE)?
        .ok_or(NOT_SIGNED_IN)?;
    if login
        .expires_at_ms
        .is_some_and(|expires_at| expires_at <= now_ms)
    {
        return Err(LOGIN_EXPIRED);
    }
    Ok(login.access_token)
}

/// The usage response, as JSON, for the login `token` names.
async fn request_usage<H: UsageHttp>(http: &H, token: &str) -> Result<Value, &'static str> {
    let answer = http
        .get(
            USAGE_ENDPOINT,
            token,
            &[
                ("anthropic-beta", OAUTH_BETA),
                ("accept", "application/json"),
            ],
            MAX_RESPONSE_BYTES,
        )
        .await
        .map_err(|Unreachable| SERVICE_UNREACHABLE)?;
    match answer.status {
        200..=299 => {}
        401 => return Err("claude_usage_login_rejected"),
        // Claude Code reads a 403 here as the endpoint limiting requests too.
        403 | 429 => return Err("claude_usage_rate_limited"),
        _ => return Err("claude_usage_unavailable"),
    }
    let body = match answer.body {
        UsageHttpBody::Read(body) if body.len() <= MAX_RESPONSE_BYTES => body,
        UsageHttpBody::Read(_) | UsageHttpBody::OverLimit => {
            return Err("claude_usage_response_too_large");
        }
    };
    serde_json::from_slice(&body).map_err(|_| "claude_usage_invalid_response")
}

/// Every limit window the response reports, typed, and the account's extra
/// usage. A top-level entry with a `utilization` and a `resets_at` is a
/// window; `limits` lists scoped ones, where `weekly_scoped` with a model is
/// that model's weekly window. Windows Dure does not know are kept as `Other`
/// under the response's name.
fn parse_usage(response: &Value) -> Result<ClaudeUsageReading, &'static str> {
    let entries = response
        .as_object()
        .ok_or("claude_usage_invalid_response")?;
    let mut windows = BTreeMap::new();
    for (name, entry) in entries {
        if matches!(name.as_str(), "limits" | "extra_usage")
            || !valid_name(name)
            || entry.get("resets_at").is_none()
        {
            continue;
        }
        let (kind, model) = match name.as_str() {
            "five_hour" => (ClaudeUsageWindowKind::FiveHour, None),
            "seven_day" => (ClaudeUsageWindowKind::Weekly, None),
            "seven_day_opus" => (ClaudeUsageWindowKind::ModelWeekly, Some("Opus")),
            "seven_day_sonnet" => (ClaudeUsageWindowKind::ModelWeekly, Some("Sonnet")),
            _ => (ClaudeUsageWindowKind::Other, None),
        };
        if let Some(window) = window(name.clone(), kind, model, entry, "utilization") {
            windows.insert(window.id.clone(), window);
        }
    }
    for entry in entries
        .get("limits")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(scope) = entry
            .get("kind")
            .and_then(Value::as_str)
            .filter(|kind| valid_name(kind))
        else {
            continue;
        };
        let model = entry
            .pointer("/scope/model/display_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|model| !model.is_empty() && model.len() <= 128);
        let (id, kind) = match (scope, model) {
            ("weekly_scoped", Some(model)) => (
                format!("seven_day_{}", name_part(model)),
                ClaudeUsageWindowKind::ModelWeekly,
            ),
            (scope, Some(model)) => (
                format!("{scope}_{}", name_part(model)),
                ClaudeUsageWindowKind::Other,
            ),
            (scope, None) => (scope.to_owned(), ClaudeUsageWindowKind::Other),
        };
        if let Some(window) = window(id, kind, model, entry, "percent") {
            windows.insert(window.id.clone(), window);
        }
    }
    let mut windows: Vec<_> = windows.into_values().collect();
    windows.sort_by(|left, right| (left.kind, &left.id).cmp(&(right.kind, &right.id)));
    if windows.is_empty() {
        return Err("claude_usage_no_windows");
    }
    Ok(ClaudeUsageReading {
        windows,
        extra_usage: entries.get("extra_usage").and_then(extra_usage),
    })
}

/// `extra_usage` is `{is_enabled, utilization, ...}`: `is_enabled` is false
/// while extra usage cannot cover sends, and `utilization` is the share of
/// the billing period's spend limit used, null without a limit.
fn extra_usage(entry: &Value) -> Option<ClaudeExtraUsage> {
    Some(ClaudeExtraUsage {
        is_enabled: entry.get("is_enabled")?.as_bool()?,
        used_percent: used_percent(entry.get("utilization")),
    })
}

fn window(
    id: String,
    kind: ClaudeUsageWindowKind,
    model: Option<&str>,
    entry: &Value,
    used_field: &str,
) -> Option<ClaudeUsageWindow> {
    Some(ClaudeUsageWindow {
        id,
        kind,
        model: model.map(str::to_owned),
        used_percent: used_percent(entry.get(used_field))?,
        resets_at: reset_seconds(entry.get("resets_at")),
    })
}

/// A share used, from 0 to 100.
fn used_percent(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|used| used.is_finite())
        .map(|used| used.clamp(0.0, 100.0))
}

/// `resets_at` is an RFC 3339 time, or null when the window has not started.
fn reset_seconds(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::String(at) => chrono::DateTime::parse_from_rfc3339(at)
            .ok()
            .and_then(|at| u64::try_from(at.timestamp()).ok()),
        Value::Number(seconds) => seconds.as_u64(),
        _ => None,
    }
}

fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// A model's display name as a window name part: `Fable 5.1` → `fable_5_1`.
fn name_part(model: &str) -> String {
    let mut part = String::new();
    for character in model.chars() {
        if character.is_ascii_alphanumeric() {
            part.push(character.to_ascii_lowercase());
        } else if !part.ends_with('_') && !part.is_empty() {
            part.push('_');
        }
    }
    part.trim_end_matches('_').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn kinds(reading: &ClaudeUsageReading) -> Vec<(&str, ClaudeUsageWindowKind, Option<&str>)> {
        reading
            .windows
            .iter()
            .map(|window| (window.id.as_str(), window.kind, window.model.as_deref()))
            .collect()
    }

    #[test]
    fn parses_every_window_with_its_reset_and_keeps_unknown_ones_by_name() {
        let reading = parse_usage(&json!({
            "five_hour": {"utilization": 12.5, "resets_at": "2026-11-26T12:00:00.123456+00:00"},
            "seven_day": {"utilization": 40, "resets_at": "2026-11-30T00:00:00Z"},
            "seven_day_oauth_apps": null,
            "seven_day_opus": {"utilization": 0, "resets_at": null},
            "seven_day_sonnet": {"utilization": 130, "resets_at": "2026-11-30T00:00:00Z"},
            "seven_day_lantern": {"utilization": 7, "resets_at": "2026-11-29T00:00:00Z"},
            "extra_usage": {"is_enabled": true, "utilization": 50},
            "limits": [
                {"kind": "weekly_scoped", "scope": {"model": {"display_name": "Fable 5.1"}},
                    "percent": 100, "resets_at": "2026-11-28T06:00:00Z"},
                {"kind": "daily_scoped", "scope": {"model": {"display_name": "Fable"}},
                    "percent": 3, "resets_at": null},
                {"kind": "weekly_scoped", "percent": 9, "resets_at": null},
                {"kind": "Not A Name", "percent": 9, "resets_at": null},
                {"kind": "weekly_scoped", "scope": {"model": {"display_name": "Haiku"}}},
            ],
        }))
        .unwrap();
        assert_eq!(
            kinds(&reading),
            [
                ("five_hour", ClaudeUsageWindowKind::FiveHour, None),
                ("seven_day", ClaudeUsageWindowKind::Weekly, None),
                (
                    "seven_day_fable_5_1",
                    ClaudeUsageWindowKind::ModelWeekly,
                    Some("Fable 5.1")
                ),
                (
                    "seven_day_opus",
                    ClaudeUsageWindowKind::ModelWeekly,
                    Some("Opus")
                ),
                (
                    "seven_day_sonnet",
                    ClaudeUsageWindowKind::ModelWeekly,
                    Some("Sonnet")
                ),
                (
                    "daily_scoped_fable",
                    ClaudeUsageWindowKind::Other,
                    Some("Fable")
                ),
                ("seven_day_lantern", ClaudeUsageWindowKind::Other, None),
                ("weekly_scoped", ClaudeUsageWindowKind::Other, None),
            ]
        );
        let by_id = |id: &str| {
            reading
                .windows
                .iter()
                .find(|window| window.id == id)
                .unwrap()
        };
        assert_eq!(by_id("five_hour").used_percent, 12.5);
        assert_eq!(by_id("five_hour").resets_at, Some(1_795_694_400));
        assert_eq!(by_id("seven_day_fable_5_1").used_percent, 100.0);
        assert_eq!(by_id("seven_day_fable_5_1").resets_at, Some(1_795_845_600));
        assert_eq!(by_id("seven_day_opus").resets_at, None);
        assert_eq!(by_id("seven_day_sonnet").used_percent, 100.0);
        assert_eq!(
            reading.extra_usage,
            Some(ClaudeExtraUsage {
                is_enabled: true,
                used_percent: Some(50.0)
            })
        );

        // Unknown kinds round-trip as `other`, as an older reader sees them.
        let stored = serde_json::to_value(&reading).unwrap();
        assert_eq!(stored["windows"][2]["kind"], "modelWeekly");
        assert_eq!(stored["windows"][2]["model"], "Fable 5.1");
        let mut future = stored.clone();
        future["windows"][0]["kind"] = json!("someNewKind");
        let decoded: ClaudeUsageReading = serde_json::from_value(future).unwrap();
        assert_eq!(decoded.windows[0].kind, ClaudeUsageWindowKind::Other);
    }

    /// Extra usage rides beside the windows; it is never read as one, and a
    /// reading stored before Dure kept it decodes without it.
    #[test]
    fn keeps_the_accounts_extra_usage_beside_its_windows() {
        let extra = |entry: Value| {
            parse_usage(&json!({
                "seven_day": {"utilization": 100, "resets_at": "2026-11-30T00:00:00Z"},
                "extra_usage": entry,
            }))
            .unwrap()
        };
        let enabled = extra(json!({"is_enabled": true, "monthly_limit": 5000,
            "used_credits": 1000, "utilization": 20.0, "currency": "USD",
            "resets_at": "2026-12-01T00:00:00Z"}));
        assert_eq!(
            kinds(&enabled),
            [("seven_day", ClaudeUsageWindowKind::Weekly, None)]
        );
        assert_eq!(
            enabled.extra_usage,
            Some(ClaudeExtraUsage {
                is_enabled: true,
                used_percent: Some(20.0)
            })
        );
        // Without a spend limit nothing is used up.
        assert_eq!(
            extra(json!({"is_enabled": true, "monthly_limit": null,
                "used_credits": 700, "utilization": null}))
            .extra_usage,
            Some(ClaudeExtraUsage {
                is_enabled: true,
                used_percent: None
            })
        );
        assert_eq!(
            extra(json!({"is_enabled": true, "utilization": 140})).extra_usage,
            Some(ClaudeExtraUsage {
                is_enabled: true,
                used_percent: Some(100.0)
            })
        );
        assert_eq!(
            extra(json!({"is_enabled": false, "monthly_limit": null,
                "used_credits": null, "utilization": null, "disabled_reason": "out_of_credits"}))
            .extra_usage,
            Some(ClaudeExtraUsage {
                is_enabled: false,
                used_percent: None
            })
        );
        assert_eq!(extra(Value::Null).extra_usage, None);
        assert_eq!(extra(json!({"utilization": 5})).extra_usage, None);

        let stored = serde_json::to_value(&enabled).unwrap();
        assert_eq!(
            stored["extraUsage"],
            json!({"isEnabled": true, "usedPercent": 20.0})
        );
        let without = extra(Value::Null);
        assert!(
            serde_json::to_value(&without)
                .unwrap()
                .get("extraUsage")
                .is_none()
        );
        let older: ClaudeUsageReading =
            serde_json::from_value(json!({"windows": stored["windows"]})).unwrap();
        assert_eq!(older.extra_usage, None);
    }

    #[test]
    fn a_response_without_windows_is_a_failed_check() {
        assert_eq!(
            parse_usage(&json!({"five_hour": null, "limits": []})),
            Err("claude_usage_no_windows")
        );
        assert_eq!(
            parse_usage(&json!([])),
            Err("claude_usage_invalid_response")
        );
    }

    /// One GET a port was asked for: its URL, bearer, headers and body cap.
    type Asked = (String, String, Vec<(String, String)>, usize);

    /// A port that answers every GET the same way and keeps what it was
    /// asked.
    struct FakeHttp {
        answer: Result<UsageHttpAnswer, Unreachable>,
        asked: std::sync::Mutex<Vec<Asked>>,
    }

    impl FakeHttp {
        fn answering(status: u16, body: UsageHttpBody) -> Self {
            Self {
                answer: Ok(UsageHttpAnswer { status, body }),
                asked: std::sync::Mutex::default(),
            }
        }
    }

    impl UsageHttp for FakeHttp {
        fn get<'a>(
            &'a self,
            url: &'a str,
            bearer: &'a str,
            headers: &'a [(&'a str, &'a str)],
            max_bytes: usize,
        ) -> impl Future<Output = Result<UsageHttpAnswer, Unreachable>> + Send + 'a {
            let headers = headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect();
            self.asked.lock().unwrap().push((
                url.to_owned(),
                bearer.to_owned(),
                headers,
                max_bytes,
            ));
            std::future::ready(self.answer.clone())
        }
    }

    /// The check run to its end: every port here answers at once.
    fn run<T>(check: impl Future<Output = T>) -> T {
        let mut check = std::pin::pin!(check);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        match check.as_mut().poll(&mut context) {
            std::task::Poll::Ready(value) => value,
            std::task::Poll::Pending => panic!("a fake port answers at once"),
        }
    }

    fn signed_in() -> Vec<u8> {
        serde_json::to_vec(&json!({"claudeAiOauth": {"accessToken": "fixture-token"}})).unwrap()
    }

    #[test]
    fn asks_the_usage_endpoint_with_the_login_and_reads_its_windows() {
        let http = FakeHttp::answering(
            200,
            UsageHttpBody::Read(br#"{"seven_day":{"utilization":5,"resets_at":null}}"#.to_vec()),
        );
        let reading = run(read_usage(&http, Ok(Some(signed_in())), 1_000)).unwrap();
        assert_eq!(
            kinds(&reading),
            [("seven_day", ClaudeUsageWindowKind::Weekly, None)]
        );
        assert_eq!(
            *http.asked.lock().unwrap(),
            [(
                USAGE_ENDPOINT.to_owned(),
                "fixture-token".to_owned(),
                vec![
                    ("anthropic-beta".to_owned(), OAUTH_BETA.to_owned()),
                    ("accept".to_owned(), "application/json".to_owned()),
                ],
                MAX_RESPONSE_BYTES,
            )]
        );
    }

    /// The status decides before the body is looked at, and the check caps
    /// the body whatever its port read.
    #[test]
    fn types_each_refusal_and_caps_the_body_itself() {
        let empty = || UsageHttpBody::Read(Vec::new());
        for (status, body, expected) in [
            (401, UsageHttpBody::OverLimit, "claude_usage_login_rejected"),
            (403, empty(), "claude_usage_rate_limited"),
            (429, empty(), "claude_usage_rate_limited"),
            (500, empty(), "claude_usage_unavailable"),
            (
                200,
                UsageHttpBody::OverLimit,
                "claude_usage_response_too_large",
            ),
            (
                200,
                UsageHttpBody::Read(vec![b' '; MAX_RESPONSE_BYTES + 1]),
                "claude_usage_response_too_large",
            ),
            (
                200,
                UsageHttpBody::Read(b"not json".to_vec()),
                "claude_usage_invalid_response",
            ),
        ] {
            let http = FakeHttp::answering(status, body);
            assert_eq!(
                run(read_usage(&http, Ok(Some(signed_in())), 1_000)),
                Err(expected),
                "{status}"
            );
        }
        // A body of exactly the cap is read, to its windows.
        let mut at_cap = br#"{"seven_day":{"utilization":5,"resets_at":null}}"#.to_vec();
        at_cap.resize(MAX_RESPONSE_BYTES, b' ');
        let http = FakeHttp::answering(200, UsageHttpBody::Read(at_cap));
        let reading = run(read_usage(&http, Ok(Some(signed_in())), 1_000)).unwrap();
        assert_eq!(
            kinds(&reading),
            [("seven_day", ClaudeUsageWindowKind::Weekly, None)]
        );
        assert_eq!(reading.windows[0].used_percent, 5.0);
        let http = FakeHttp {
            answer: Err(Unreachable),
            asked: std::sync::Mutex::default(),
        };
        assert_eq!(
            run(read_usage(&http, Ok(Some(signed_in())), 1_000)),
            Err(SERVICE_UNREACHABLE)
        );
    }

    #[test]
    fn a_missing_unreadable_or_expired_login_sends_nothing() {
        let http = FakeHttp::answering(200, UsageHttpBody::Read(b"{}".to_vec()));
        let expired = serde_json::to_vec(
            &json!({"claudeAiOauth": {"accessToken": "fixture-token", "expiresAt": 1_000}}),
        )
        .unwrap();
        for (stored, expected) in [
            (Ok(Some(expired)), LOGIN_EXPIRED),
            (Ok(None), NOT_SIGNED_IN),
            (Err(StoredLoginUnreadable), CREDENTIAL_UNREADABLE),
        ] {
            assert_eq!(run(read_usage(&http, stored, 1_000)), Err(expected));
        }
        assert!(http.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn uses_only_an_unexpired_oauth_login() {
        let login = |oauth: Value| serde_json::to_vec(&json!({"claudeAiOauth": oauth})).unwrap();
        assert_eq!(
            access_token(
                &login(json!({"accessToken": "fixture-token", "expiresAt": 2_000})),
                1_000
            ),
            Ok("fixture-token".into())
        );
        assert_eq!(
            access_token(&login(json!({"accessToken": "fixture-token"})), 1_000),
            Ok("fixture-token".into())
        );
        assert_eq!(
            access_token(
                &login(json!({"accessToken": "fixture-token", "expiresAt": 1_000})),
                1_000
            ),
            Err("claude_usage_login_expired")
        );
        assert_eq!(
            access_token(&login(json!({"accessToken": ""})), 1_000),
            Err("claude_usage_not_signed_in")
        );
        assert_eq!(
            access_token(br#"{"mcpOAuth":{}}"#, 1_000),
            Err("claude_usage_not_signed_in")
        );
        assert_eq!(
            access_token(b"not json", 1_000),
            Err("claude_usage_credential_unreadable")
        );
    }
}
