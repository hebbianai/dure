//! Effort is settled after allocation. Neither the projected usage nor the
//! identity used to avoid counting a login twice enters a launch record.

use std::collections::BTreeMap;

use dure_app::{AgentSpawnEffortSelectionV1, WorkEffortV1};

/// Keep projected overuse in the sum. Two models on a login share its
/// budget, so that login contributes only its tightest applicable window.
pub(super) fn plenty<K: Ord>(logins: impl IntoIterator<Item = (K, Option<f64>)>) -> bool {
    let mut room = BTreeMap::<K, f64>::new();
    for (key, reading) in logins {
        let Some(value) = reading.filter(|v| v.is_finite() && *v <= 100.0) else {
            return false;
        };
        room.entry(key)
            .and_modify(|v| *v = v.min(value))
            .or_insert(value);
    }
    !room.is_empty() && room.values().sum::<f64>() >= 20.0 * room.len() as f64
}

pub(super) fn choose(
    saved: &WorkEffortV1,
    explicit: Option<&AgentSpawnEffortSelectionV1>,
    plenty: bool,
) -> (AgentSpawnEffortSelectionV1, &'static str) {
    if let Some(effort) = explicit {
        return (effort.clone(), "override");
    }
    match saved {
        WorkEffortV1::Fixed { value } => (value.clone(), "fixed"),
        WorkEffortV1::Auto { low, high } => {
            if plenty {
                (high.clone(), "plenty")
            } else {
                (low.clone(), "low")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn work_levels_use_the_groups_weekly_pace_beside_an_idle_five_hour_window() {
        use crate::provider_login_observation::ProviderLoginObservationV1;
        use dure_provider_profile::login_usage::{GroupUsageWindowV1, UsageWindowV1};

        let now = 100_000_000;
        let mut login = ProviderLoginObservationV1::default();
        login.usage.pace = serde_json::from_value(json!([
            [{"group":{"group":"Gemini Models","window":"weekly"}},
             {"capturedAt":78400,"usedPercent":20,"resetsAt":121600}]
        ]))
        .unwrap();
        let window = |name: &str, used_percent, resets_at_ms| GroupUsageWindowV1 {
            group: "Gemini Models".into(),
            window: name.into(),
            usage: UsageWindowV1 {
                used_percent,
                resets_at_ms,
                captured_at_ms: now,
            },
        };
        login.usage.group_windows.push(window("5h", 0.0, None));
        let high = |login: &ProviderLoginObservationV1| {
            plenty([("one", login.projected_room("gemini-4-neon", now))])
        };
        assert!(!high(&login));
        login
            .usage
            .group_windows
            .push(window("weekly", 50.0, Some(now + 21_600_000)));
        assert!(high(&login));
        login.usage.group_windows[0].usage.used_percent = 0.01;
        assert!(!high(&login));
    }

    #[test]
    fn work_levels_count_each_login_once_without_rounding_or_clipping_overuse() {
        assert!(plenty([("a", Some(20.0))]));
        assert!(!plenty([("a", Some(19.999_999))]));
        assert!(plenty([("a", Some(5.0)), ("b", Some(35.0))]));
        assert!(plenty([("a", Some(-10.0)), ("b", Some(50.0))]));
        assert!(!plenty([("a", Some(-10.0)), ("b", Some(49.0))]));
        assert!(!plenty([
            ("a", Some(30.0)),
            ("a", Some(30.0)),
            ("b", Some(5.0))
        ]));
        assert!(!plenty([
            ("a", Some(30.0)),
            ("a", Some(0.0)),
            ("b", Some(35.0))
        ]));
        assert!(!plenty([("a", Some(90.0)), ("b", None)]));
        assert!(!plenty([("a", Some(f64::NAN))]));
    }

    #[test]
    fn work_levels_explicit_effort_is_for_one_run_only_and_fixed_effort_stays_fixed() {
        let auto =
            serde_json::from_value(json!({"kind":"auto","low":"medium","high":"high"})).unwrap();
        let fixed = serde_json::from_value(json!({"kind":"fixed","value":"high"})).unwrap();
        let manual = AgentSpawnEffortSelectionV1::parse("xhigh").unwrap();
        assert_eq!(choose(&auto, Some(&manual), true).0, manual);
        assert_eq!(choose(&auto, None, false).0.as_str(), "medium");
        assert_eq!(choose(&auto, None, true).0.as_str(), "high");
        assert_eq!(choose(&fixed, None, false).0.as_str(), "high");
    }
}
