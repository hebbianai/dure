//! Ephemeral per-phone activity on this hub, used to keep answer alerts
//! (#3242) quiet on a phone that already reads the answer on its screen, and
//! to keep desktop pane visibility from silencing a phone that sent the turn's
//! prompt.
//!
//! Nothing here is written to disk, and a phone that reaches a remote server
//! directly over SSH does not pass through this hub.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_KEYS: usize = 256;
const MAX_READS: usize = 512;
const MAX_PROMPTS_PER_KEY: usize = 32;
/// How long reads and phone prompt timestamps are kept in memory.
const KEPT_FOR_MS: i64 = 15 * 60 * 1000;
/// Tolerance between when the hub accepted a phone prompt and when the
/// provider stamped the turn's `started_at_ms`.
const PROMPT_START_SKEW_MS: i64 = 5_000;

#[derive(Default)]
struct State {
    next_terminal: u64,
    /// `(agent_key, device_id) -> newest read timestamp (UTC ms)`.
    reads: HashMap<(String, String), i64>,
    /// `handle -> (session_id, device_id)` for currently open local terminals.
    open_terminals: HashMap<u64, (String, String)>,
    /// `agent_key -> accepted phone prompt timestamps (UTC ms)`, oldest first.
    prompts: HashMap<String, VecDeque<i64>>,
}

/// Ephemeral phone reads, open local terminal attachments, and phone-submitted
/// prompts observed by this hub.
#[derive(Default)]
pub struct PhoneActivity {
    state: Mutex<State>,
}

impl std::fmt::Debug for PhoneActivity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.lock();
        formatter
            .debug_struct("PhoneActivity")
            .field("reads", &state.reads.len())
            .field("open_terminals", &state.open_terminals.len())
            .field("prompt_keys", &state.prompts.len())
            .finish()
    }
}

fn wall_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

impl PhoneActivity {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A paired phone read the latest conversation/timeline of `key` now.
    pub fn record_read(&self, device_id: &str, key: &str) {
        self.record_read_at(device_id, key, wall_now_ms());
    }

    /// Deterministic variant of [`Self::record_read`] for tests.
    pub fn record_read_at(&self, device_id: &str, key: &str, at_ms: i64) {
        if device_id.is_empty() || key.is_empty() {
            return;
        }
        let mut state = self.lock();
        let cutoff = at_ms.saturating_sub(KEPT_FOR_MS);
        state.reads.retain(|_, ts| *ts >= cutoff);
        if state.reads.len() >= MAX_READS
            && let Some(oldest) = state
                .reads
                .iter()
                .min_by_key(|(_, ts)| **ts)
                .map(|(k, _)| k.clone())
        {
            state.reads.remove(&oldest);
        }
        let entry = state
            .reads
            .entry((key.to_string(), device_id.to_string()))
            .or_insert(at_ms);
        if at_ms > *entry {
            *entry = at_ms;
        }
    }

    /// A paired phone opened a local terminal attachment to `session_id`.
    /// Returns a handle to pass to [`Self::close_terminal`] when the stream ends.
    pub fn open_terminal(&self, device_id: &str, session_id: &str) -> u64 {
        let mut state = self.lock();
        state.next_terminal = state.next_terminal.wrapping_add(1).max(1);
        let handle = state.next_terminal;
        state
            .open_terminals
            .insert(handle, (session_id.to_string(), device_id.to_string()));
        handle
    }

    /// The local terminal attachment `handle` closed.
    pub fn close_terminal(&self, handle: u64) {
        self.lock().open_terminals.remove(&handle);
    }

    /// A paired phone submitted a prompt to `key` (`AgentPromptV1`/`V2` or
    /// `AgentChatSendV1`) now.
    pub fn record_prompt(&self, key: &str) {
        self.record_prompt_at(key, wall_now_ms());
    }

    /// Deterministic variant of [`Self::record_prompt`] for tests.
    pub fn record_prompt_at(&self, key: &str, at_ms: i64) {
        if key.is_empty() {
            return;
        }
        let mut state = self.lock();
        let cutoff = at_ms.saturating_sub(KEPT_FOR_MS);
        state.prompts.retain(|_, list| {
            while list.front().is_some_and(|ts| *ts < cutoff) {
                list.pop_front();
            }
            !list.is_empty()
        });
        if !state.prompts.contains_key(key) && state.prompts.len() >= MAX_KEYS {
            if let Some(oldest) = state
                .prompts
                .iter()
                .min_by_key(|(_, list)| list.back().copied().unwrap_or(0))
                .map(|(k, _)| k.clone())
            {
                state.prompts.remove(&oldest);
            }
        }
        let list = state.prompts.entry(key.to_string()).or_default();
        list.push_back(at_ms);
        while list.len() > MAX_PROMPTS_PER_KEY {
            list.pop_front();
        }
    }

    /// Paired device IDs that should stay quiet for an answer on `key` that
    /// finished at `finished_at_ms`: phones that read `key` at or after
    /// `finished_at_ms`, or currently hold a local terminal attachment to `key`.
    pub fn quiet_devices(&self, key: &str, finished_at_ms: i64) -> Vec<String> {
        let state = self.lock();
        let mut quiet = Vec::new();
        for ((read_key, device_id), at_ms) in &state.reads {
            if read_key == key && *at_ms >= finished_at_ms && !quiet.contains(device_id) {
                quiet.push(device_id.clone());
            }
        }
        for (session_id, device_id) in state.open_terminals.values() {
            if session_id == key && !quiet.contains(device_id) {
                quiet.push(device_id.clone());
            }
        }
        quiet
    }

    /// Whether a prompt for the turn `[started_at_ms, finished_at_ms]` on `key`
    /// came from a phone. Consumes prompts at or before `finished_at_ms` so a
    /// prior phone turn never leaks into a later desktop turn, while preserving
    /// prompts already submitted for a following turn after `finished_at_ms`.
    pub fn take_prompted_from_phone(
        &self,
        key: &str,
        started_at_ms: i64,
        finished_at_ms: i64,
    ) -> bool {
        let mut state = self.lock();
        let Some(list) = state.prompts.get_mut(key) else {
            return false;
        };
        let floor = started_at_ms.saturating_sub(PROMPT_START_SKEW_MS);
        let mut matched = false;
        list.retain(|&ts| {
            if ts <= finished_at_ms {
                if ts >= floor {
                    matched = true;
                }
                false
            } else {
                true
            }
        });
        if list.is_empty() {
            state.prompts.remove(key);
        }
        matched
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_devices_includes_phones_that_read_after_finish_or_hold_terminal_open() {
        let activity = PhoneActivity::default();
        // Phone A read before turn finished -> still rings.
        activity.record_read_at("phone-a", "sess-1", 9_999);
        assert!(activity.quiet_devices("sess-1", 10_000).is_empty());

        // Phone A reads after turn finished -> quiet; Phone B still rings.
        activity.record_read_at("phone-a", "sess-1", 10_000);
        assert_eq!(activity.quiet_devices("sess-1", 10_000), vec!["phone-a"]);

        // Phone B opens local terminal to sess-1 -> also quiet until closed.
        let handle = activity.open_terminal("phone-b", "sess-1");
        let mut quiet = activity.quiet_devices("sess-1", 10_000);
        quiet.sort();
        assert_eq!(quiet, vec!["phone-a", "phone-b"]);

        activity.close_terminal(handle);
        assert_eq!(activity.quiet_devices("sess-1", 10_000), vec!["phone-a"]);
        assert!(activity.quiet_devices("other-sess", 10_000).is_empty());
    }

    #[test]
    fn phone_prompt_matches_its_turn_and_does_not_leak_to_next_desktop_turn() {
        let activity = PhoneActivity::default();
        activity.record_prompt_at("agent-a", 10_000);
        // Next turn already submitted from phone after turn 1 ended.
        activity.record_prompt_at("agent-a", 14_000);

        // Turn 1: [10_200, 12_000] matches 10_000 (within skew) and consumes it.
        assert!(activity.take_prompted_from_phone("agent-a", 10_200, 12_000));
        // A desktop turn [12_500, 13_500] does not match 10_000 (consumed) or 14_000 (future).
        assert!(!activity.take_prompted_from_phone("agent-a", 12_500, 13_500));
        // Turn 3: [14_000, 15_000] still matches preserved 14_000.
        assert!(activity.take_prompted_from_phone("agent-a", 14_000, 15_000));
        assert!(!activity.take_prompted_from_phone("agent-a", 16_000, 17_000));
    }
}
