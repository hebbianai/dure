//! Bounded evidence of dictation faults: which closed `DictationFault` kind
//! occurred, when it was first/last seen, and how often. Never records sound,
//! transcript text, paths, or free-text OS error messages.
//!
//! The existing native diagnostic journal (`hmux_diagnostics`) owns
//! persistence. The CLI reads the rows back through `dure diagnostics`.
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dure_dictation::DictationFault;
use serde::{Deserialize, Serialize};

pub(crate) const JOURNAL_KEY: &str = "dictationEvents";
const MAX_EVENTS: usize = 64;
const MAX_PER_INTERVAL: usize = 32;
const INTERVAL: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Event {
    fault: String,
    first_seen_ms: u64,
    last_seen_ms: u64,
    count: u32,
}

struct RateLimit {
    since: Instant,
    total: usize,
}

impl RateLimit {
    fn admit(&mut self, now: Instant) -> bool {
        if now.duration_since(self.since) >= INTERVAL {
            self.since = now;
            self.total = 0;
        }
        if self.total >= MAX_PER_INTERVAL {
            return false;
        }
        self.total += 1;
        true
    }
}

/// Records `count` occurrences of one closed dictation fault into the shared
/// diagnostics journal. Best-effort: a journal failure never interrupts dictation.
pub(crate) fn record_fault(fault: DictationFault, count: u32) {
    if count == 0 {
        return;
    }
    static RATE: OnceLock<Mutex<RateLimit>> = OnceLock::new();
    let Ok(mut limit) = RATE
        .get_or_init(|| {
            Mutex::new(RateLimit {
                since: Instant::now(),
                total: 0,
            })
        })
        .lock()
    else {
        return;
    };
    if !limit.admit(Instant::now()) {
        return;
    }
    drop(limit);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let _ = crate::hmux_diagnostics::with_journal(|raw| {
        Ok(((), Some(append_json(raw, fault, count, now)?)))
    });
}

fn append_json(raw: &str, fault: DictationFault, count: u32, now: u64) -> Result<String, String> {
    let mut journal = serde_json::from_str::<serde_json::Value>(raw)
        .ok()
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(
            || serde_json::json!({ "schemaVersion": 2, "events": [], "incidents": [] }),
        );
    let mut events = retained_events(Some(&journal));
    let code = fault.code();
    let existing = events.iter().position(|event| event.fault == code);
    // A repeat moves to the end, so eviction drops the stalest fault first.
    let event = if let Some(index) = existing {
        let mut event = events.remove(index);
        event.last_seen_ms = now.max(event.last_seen_ms);
        event.count = event.count.saturating_add(count);
        event
    } else {
        Event {
            fault: code.into(),
            first_seen_ms: now,
            last_seen_ms: now,
            count,
        }
    };
    events.push(event);
    bound_events(&mut events);
    journal[JOURNAL_KEY] = serde_json::to_value(events)
        // Not a refusal: dictation_diagnostics_unavailable
        .map_err(|_| "dictation_diagnostics_unavailable")?;
    serde_json::to_string(&journal)
        .map(|content| format!("{content}\n"))
        // Not a refusal: dictation_diagnostics_unavailable
        .map_err(|_| "dictation_diagnostics_unavailable".into())
}

fn bound_events(events: &mut Vec<Event>) {
    if events.len() > MAX_EVENTS {
        events.drain(..events.len() - MAX_EVENTS);
    }
}

/// Every journal writer carries the retained rows forward; any row whose fault
/// is not in the closed `DictationFault` set or carries unknown fields is
/// dropped rather than re-published.
pub(crate) fn retained_events(journal: Option<&serde_json::Value>) -> Vec<Event> {
    let mut events: Vec<Event> = journal
        .and_then(|journal| journal.get(JOURNAL_KEY))
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| serde_json::from_value::<Event>(value.clone()).ok())
        .filter(|event| {
            DictationFault::parse(&event.fault).is_some()
                && event.first_seen_ms <= event.last_seen_ms
                && event.count > 0
        })
        .collect();
    bound_events(&mut events);
    events
}

#[tauri::command(async)]
pub(crate) fn read_dictation_diagnostics() -> Result<serde_json::Value, String> {
    crate::hmux_diagnostics::with_journal(|raw| {
        let journal = serde_json::from_str::<serde_json::Value>(raw).ok();
        Ok((
            serde_json::json!({
                "schemaVersion": 1,
                "state": "available",
                "events": retained_events(journal.as_ref()),
            }),
            None,
        ))
    })
    // Not a refusal: dictation_diagnostics_unavailable
    .map_err(|_| "dictation_diagnostics_unavailable".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(content: &str) -> Vec<Event> {
        retained_events(Some(&serde_json::from_str(content).unwrap()))
    }

    #[test]
    fn coalesces_repeated_faults_and_keeps_other_journal_content() {
        let seed = r#"{"schemaVersion":2,"events":[{"code":"hmux_transport_closed"}],"incidents":[],"webviewEvents":[{"kept":true}],"paneRecoveryEvents":[{"kept":true}]}"#;
        let first = append_json(seed, DictationFault::Xrun, 1, 10).unwrap();
        let second = append_json(&first, DictationFault::SoundTimeout, 1, 20).unwrap();
        let third = append_json(&second, DictationFault::Xrun, 2, 30).unwrap();
        let journal: serde_json::Value = serde_json::from_str(&third).unwrap();
        assert_eq!(journal["events"][0]["code"], "hmux_transport_closed");
        assert_eq!(journal["webviewEvents"][0]["kept"], true);
        assert_eq!(journal["paneRecoveryEvents"][0]["kept"], true);
        let events = rows(&third);
        assert_eq!(
            events,
            vec![
                Event {
                    fault: "sound_timeout".into(),
                    first_seen_ms: 20,
                    last_seen_ms: 20,
                    count: 1,
                },
                Event {
                    fault: "xrun".into(),
                    first_seen_ms: 10,
                    last_seen_ms: 30,
                    count: 3,
                },
            ]
        );
    }

    #[test]
    fn drops_unknown_faults_tampered_rows_and_extra_fields() {
        let tampered = serde_json::json!({ JOURNAL_KEY: [
            { "fault": "private spoken words", "firstSeenMs": 1, "lastSeenMs": 1, "count": 1 },
            { "fault": "xrun", "firstSeenMs": 2, "lastSeenMs": 1, "count": 1 },
            { "fault": "xrun", "firstSeenMs": 1, "lastSeenMs": 1, "count": 0 },
            { "fault": "xrun", "firstSeenMs": 1, "lastSeenMs": 1, "count": 1, "transcript": "secret" },
            { "fault": "device_not_available", "firstSeenMs": 1, "lastSeenMs": 5, "count": 2 },
        ]});
        let kept = retained_events(Some(&tampered));
        assert_eq!(
            kept,
            vec![Event {
                fault: "device_not_available".into(),
                first_seen_ms: 1,
                last_seen_ms: 5,
                count: 2,
            }]
        );
    }

    #[test]
    fn rate_limits_appends_per_interval() {
        let now = Instant::now();
        let mut limit = RateLimit {
            since: now,
            total: 0,
        };
        for _ in 0..MAX_PER_INTERVAL {
            assert!(limit.admit(now));
        }
        assert!(!limit.admit(now));
        assert!(limit.admit(now + INTERVAL));
    }
}
