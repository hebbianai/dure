use super::*;
use dure_provider_profile::login_usage::{ModelUsageWindowV1, UsageCreditsV1, UsageWindowV1};
use serde_json::Value;

const HOUR_MS: i64 = 60 * 60 * 1000;

/// The table the desktop's card is tested with too
/// (`src/lib/agents/chat/failureLimit.test.ts`), so the phone's card never
/// names another time.
#[test]
fn a_card_names_the_reset_the_desktops_names() {
    let table: Value =
        serde_json::from_str(include_str!("../../testdata/chat-limit-reset.json")).unwrap();
    let now_ms = table["nowMs"].as_i64().unwrap();
    for case in table["cases"].as_array().unwrap() {
        let window = |used: &Value, hours: &Value| UsageWindowV1 {
            used_percent: used.as_f64().unwrap(),
            resets_at_ms: hours.as_i64().map(|hours| now_ms + hours * HOUR_MS),
            captured_at_ms: now_ms - HOUR_MS,
        };
        let general = |key: &str| {
            let read = case.get(key)?;
            Some(window(&read[0], &read[1]))
        };
        let mut login = ProviderLoginObservationV1::default();
        login.usage.captured_at_ms = Some(now_ms - HOUR_MS);
        login.usage.five_hour = general("fiveHour");
        login.usage.weekly = general("weekly");
        login.usage.model_weekly = case["models"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|read| ModelUsageWindowV1 {
                model: read[0].as_str().unwrap().into(),
                window: window(&read[1], &read[2]),
            })
            .collect();
        login.usage.credits = case["balance"].as_f64().map(|balance| UsageCreditsV1 {
            unlimited: false,
            balance: Some(balance),
        });
        assert_eq!(
            card_reset(
                &login,
                case["words"].as_str(),
                case["model"].as_str(),
                now_ms
            ),
            case["resetsInHours"]
                .as_i64()
                .map(|hours| now_ms + hours * HOUR_MS),
            "{}",
            case["name"]
        );
    }
}
