//! Short-lived comparisons for effort selection. The collector owns the
//! rolling samples. Only the oldest comparable point accompanies a reading
//! across processes, never the login fence or the series.

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    AntigravityUsageReading, ClaudeUsageReading, ClaudeUsageWindowKind, CodexUsageReading,
};
use crate::login_usage::UsageWindowV1;

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
const RESET_DRIFT: u64 = 5;
const MAX_WINDOWS: usize = 32;
const BUCKET: u64 = 600;

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
enum Window {
    FiveHour,
    Weekly,
    ModelWeekly(String),
    Group { group: String, window: String },
}

impl Window {
    fn spans(&self) -> Option<(u64, u64)> {
        let kind = match self {
            Self::FiveHour => "5h",
            Self::Weekly | Self::ModelWeekly(_) => "weekly",
            Self::Group { window, .. } => window.as_str(),
        };
        match kind {
            "5h" => Some((HOUR, 5 * HOUR)),
            "weekly" => Some((6 * HOUR, DAY)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Point {
    captured_at: u64,
    used_percent: f64,
    resets_at: u64,
}

impl Point {
    fn valid(self) -> bool {
        self.captured_at < self.resets_at && (0.0..=100.0).contains(&self.used_percent)
    }

    fn precedes(self, next: Self) -> bool {
        self.valid()
            && next.valid()
            && self.captured_at < next.captured_at
            && self.resets_at > next.captured_at
            && self.resets_at.abs_diff(next.resets_at) <= RESET_DRIFT
            && self.used_percent <= next.used_percent
    }
}

/// This field is optional, even when written by another version of the
/// collector. One malformed comparison must never cost a login its reading.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct UsageComparison(Vec<(Window, Point)>);

impl<'de> Deserialize<'de> for UsageComparison {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self::from_value(&Value::deserialize(d)?))
    }
}

impl UsageComparison {
    pub(crate) fn from_value(value: &Value) -> Self {
        if !value
            .as_array()
            .is_some_and(|rows| rows.len() <= MAX_WINDOWS)
        {
            return Self::default();
        }
        Self(serde_json::from_value(value.clone()).unwrap_or_default())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn add(&mut self, key: Window, captured_at: u64, used_percent: f64, reset: Option<u64>) {
        let Some(resets_at) = reset else { return };
        let point = Point {
            captured_at,
            used_percent,
            resets_at,
        };
        if point.valid() && key.spans().is_some() && self.0.len() <= MAX_WINDOWS {
            self.0.push((key, point));
        }
    }

    pub(super) fn claude(reading: &ClaudeUsageReading, at: u64) -> Self {
        let mut samples = Self::default();
        for w in &reading.windows {
            let key = match w.kind {
                ClaudeUsageWindowKind::FiveHour => Window::FiveHour,
                ClaudeUsageWindowKind::Weekly => Window::Weekly,
                ClaudeUsageWindowKind::ModelWeekly => {
                    let Some(model) = w.model.as_ref().filter(|name| name.len() <= 128) else {
                        continue;
                    };
                    Window::ModelWeekly(model.clone())
                }
                ClaudeUsageWindowKind::Other => continue,
            };
            samples.add(key, at, w.used_percent, w.resets_at);
        }
        samples
    }

    pub(super) fn codex(reading: &CodexUsageReading, at: u64) -> Self {
        let mut samples = Self::default();
        for w in reading.rate_limits.iter().filter(|w| w.limit_id == "codex") {
            if let Some(used) = w.used_percent {
                samples.add(Window::FiveHour, at, used, w.resets_at);
            }
            if let Some(used) = w.used_percent_weekly {
                samples.add(Window::Weekly, at, used, w.weekly_resets_at);
            }
        }
        samples
    }

    pub(super) fn antigravity(reading: &AntigravityUsageReading, at: u64) -> Self {
        let mut samples = Self::default();
        for w in &reading.buckets {
            if !w.group.is_empty() && w.group.len() <= 128 && w.window.len() <= 32 {
                let key = Window::Group {
                    group: w.group.clone(),
                    window: w.window.clone(),
                };
                samples.add(key, at, w.used_percent, w.resets_at);
            }
        }
        samples
    }

    /// Use the same freshness rule as login selection.
    /// A negative projection counts against the other logins' room.
    fn project(&self, key: &Window, latest: UsageWindowV1, now_ms: i64) -> Option<f64> {
        if latest.captured_at_ms < 0
            || !dure_app::ProviderRecoveryUsageV1::is_recent(latest.captured_at_ms, now_ms)
        {
            return None;
        }
        let mut matching = self.0.iter().filter(|(window, _)| window == key);
        let (_, first) = *matching.next()?;
        let seconds = |ms| u64::try_from(ms).ok().map(|ms| ms / 1000);
        let current = Point {
            captured_at: seconds(latest.captured_at_ms)?,
            used_percent: latest.used_percent,
            resets_at: seconds(latest.resets_at_ms?)?,
        };
        let now = seconds(now_ms)?;
        if matching.next().is_some()
            || !first.precedes(current)
            || now < current.captured_at
            || now >= current.resets_at
            || now >= first.resets_at
        {
            return None;
        }
        let (minimum, maximum) = key.spans()?;
        let span = current.captured_at - first.captured_at;
        if span < minimum || span > maximum {
            return None;
        }
        let left = (current.resets_at - current.captured_at) as f64;
        let growth = (current.used_percent - first.used_percent) * left / span as f64;
        Some(100.0 - current.used_percent - growth)
    }

    pub fn five_hour(&self, latest: UsageWindowV1, now_ms: i64) -> Option<f64> {
        self.project(&Window::FiveHour, latest, now_ms)
    }

    pub fn weekly(&self, latest: UsageWindowV1, now_ms: i64) -> Option<f64> {
        self.project(&Window::Weekly, latest, now_ms)
    }

    pub fn model_weekly(&self, model: &str, latest: UsageWindowV1, now_ms: i64) -> Option<f64> {
        self.project(&Window::ModelWeekly(model.into()), latest, now_ms)
    }

    pub fn group(
        &self,
        group: &str,
        window: &str,
        latest: UsageWindowV1,
        now_ms: i64,
    ) -> Option<f64> {
        self.project(
            &Window::Group {
                group: group.into(),
                window: window.into(),
            },
            latest,
            now_ms,
        )
    }
}

pub(super) struct History<L> {
    login: L,
    windows: BTreeMap<Window, VecDeque<Point>>,
}

impl<L: PartialEq> History<L> {
    pub(super) fn belongs_to(&self, login: &L) -> bool {
        &self.login == login
    }

    pub(super) fn observe(
        histories: &mut BTreeMap<String, Self>,
        key: &str,
        login: Option<L>,
        reading: UsageComparison,
    ) -> UsageComparison {
        let mut earlier = UsageComparison::default();
        let Some(login) = login.filter(|_| !reading.is_empty() && reading.0.len() <= MAX_WINDOWS)
        else {
            histories.remove(key);
            return earlier;
        };
        let mut history = histories
            .remove(key)
            .filter(|old| old.belongs_to(&login))
            .unwrap_or_else(|| Self {
                login,
                windows: BTreeMap::new(),
            });
        let mut old = std::mem::take(&mut history.windows);
        for (window, point) in reading.0 {
            // Repeated names make the identity of a window ambiguous.
            if history.windows.contains_key(&window) {
                return UsageComparison::default();
            }
            let mut points = old.remove(&window).unwrap_or_default();
            if points.back().is_some_and(|last| !last.precedes(point)) {
                points.clear();
            }
            let Some((minimum, maximum)) = window.spans() else {
                continue;
            };
            while points.front().is_some_and(|first| {
                !first.precedes(point) || point.captured_at - first.captured_at > maximum
            }) {
                points.pop_front();
            }
            if let Some(&first) = points
                .front()
                .filter(|first| point.captured_at - first.captured_at >= minimum)
            {
                earlier.0.push((window.clone(), first));
            }
            // Keep the first point of each bucket and the newest observation
            // for monotonicity checks, even during repeated manual refreshes.
            if points.len() > 1
                && points[points.len() - 2].captured_at / BUCKET
                    == points[points.len() - 1].captured_at / BUCKET
            {
                points.pop_back();
            }
            points.push_back(point);
            history.windows.insert(window, points);
        }
        histories.insert(key.to_owned(), history);
        earlier
    }
}

#[cfg(test)]
mod tests;
