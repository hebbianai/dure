//! Tauri-independent contracts, concurrency math, and FIFO queue for `dure turn` (#4860).

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AgentIdV1;

pub const HEAVY_TURN_ACQUIRE_OPERATION: &str = "heavy_turn.acquire";
pub const HEAVY_TURN_LIST_OPERATION: &str = "heavy_turn.list";
pub const HEAVY_TURN_CONFIGURE_OPERATION: &str = "heavy_turn.configure";
pub const HEAVY_TURN_MAX_CONCURRENT_LIMIT: usize = 64;
pub const HEAVY_TURN_MAX_ACTIVE_TURNS: usize = 128;

const GIB: u64 = 1024 * 1024 * 1024;
const CORES_PER_TURN: usize = 6;
const MEMORY_GIB_PER_TURN: u64 = 12;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HeavyTurnHardwareProfileV1 {
    pub logical_cores: Option<usize>,
    pub physical_memory_bytes: Option<u64>,
}

/// Default concurrency from logical processors and physical memory: one heavy
/// command per 6 logical cores and per 12 GiB of RAM, at least 1.
#[must_use]
pub fn default_heavy_turn_limit(hardware: HeavyTurnHardwareProfileV1) -> usize {
    let cpu = hardware.logical_cores.map(|cores| cores / CORES_PER_TURN);
    let mem = hardware.physical_memory_bytes.map(|bytes| {
        usize::try_from(bytes / (MEMORY_GIB_PER_TURN * GIB))
            .unwrap_or(HEAVY_TURN_MAX_CONCURRENT_LIMIT)
    });
    match (cpu, mem) {
        (Some(cpu), Some(mem)) => cpu.min(mem),
        (Some(cpu), None) => cpu,
        (None, Some(mem)) => mem,
        (None, None) => 1,
    }
    .clamp(1, HEAVY_TURN_MAX_CONCURRENT_LIMIT)
}

/// Under Auto (`configured_limit == None`), a critically busy host caps new
/// concurrent heavy commands to 1; an explicit setting always wins.
#[must_use]
pub fn effective_heavy_turn_limit(
    configured_limit: Option<usize>,
    default_limit: usize,
    host_busy: bool,
) -> usize {
    configured_limit.unwrap_or(if host_busy { 1 } else { default_limit })
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HeavyTurnPolicyRecordV1 {
    pub schema_version: u16,
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeavyTurnInfoV1 {
    pub turn_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentIdV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub holder: Option<String>,
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub enqueued_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HeavyTurnListBodyV1 {
    pub schema_version: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HeavyTurnConfigureBodyV1 {
    pub schema_version: u16,
    #[serde(deserialize_with = "Option::deserialize")]
    pub limit: Option<usize>,
}

/// Strips control characters, trims whitespace, and bounds to `max_bytes` on a
/// UTF-8 character boundary.
#[must_use]
pub fn sanitize_heavy_turn_label(value: &str, max_bytes: usize) -> Option<String> {
    let cleaned: String = value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut end = trimmed.len().min(max_bytes);
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = trimmed[..end].trim_end();
    (!prefix.is_empty()).then(|| prefix.to_owned())
}

struct QueuedTurn<W> {
    info: HeavyTurnInfoV1,
    waiter: W,
}

pub enum HeavyTurnAdmission {
    Inherited(String),
    Granted {
        turn_id: String,
        limit: usize,
    },
    Waiting {
        turn_id: String,
        position: usize,
        ahead: usize,
        limit: usize,
        running: Vec<HeavyTurnInfoV1>,
        waiting_count: usize,
    },
}

impl HeavyTurnAdmission {
    #[must_use]
    pub fn to_reply_json(&self, load_level: &str, host_busy: bool) -> Value {
        match self {
            Self::Inherited(parent) => {
                json!({ "schemaVersion": 1, "state": "inherited", "turnId": parent })
            }
            Self::Granted { turn_id, limit } => {
                json!({ "schemaVersion": 1, "state": "granted", "turnId": turn_id, "limit": limit })
            }
            Self::Waiting {
                turn_id,
                position,
                ahead,
                limit,
                running,
                waiting_count,
            } => json!({
                "schemaVersion": 1,
                "state": "waiting",
                "turnId": turn_id,
                "position": position,
                "ahead": ahead,
                "limit": limit,
                "hostBusy": host_busy,
                "loadLevel": load_level,
                "running": running,
                "waitingCount": waiting_count,
            }),
        }
    }
}

/// Runtime-agnostic FIFO turn queue parameterized by waiter wake handle `W`.
pub struct HeavyTurnQueue<W> {
    next_seq: u64,
    configured_limit: Option<usize>,
    synced_with_authority: bool,
    running: Vec<HeavyTurnInfoV1>,
    waiting: VecDeque<QueuedTurn<W>>,
}

impl<W> HeavyTurnQueue<W> {
    #[must_use]
    pub fn new(configured_limit: Option<usize>, synced_with_authority: bool) -> Self {
        Self {
            next_seq: 0,
            configured_limit: configured_limit
                .filter(|limit| (1..=HEAVY_TURN_MAX_CONCURRENT_LIMIT).contains(limit)),
            synced_with_authority,
            running: Vec::new(),
            waiting: VecDeque::new(),
        }
    }

    #[must_use]
    pub fn configured_limit(&self) -> Option<usize> {
        self.configured_limit
    }

    #[must_use]
    pub fn synced_with_authority(&self) -> bool {
        self.synced_with_authority
    }

    pub fn sync_limit(&mut self, configured_limit: Option<usize>) {
        self.configured_limit =
            configured_limit.filter(|limit| (1..=HEAVY_TURN_MAX_CONCURRENT_LIMIT).contains(limit));
        self.synced_with_authority = true;
    }

    #[must_use]
    pub fn running(&self) -> &[HeavyTurnInfoV1] {
        &self.running
    }

    #[must_use]
    pub fn waiting_len(&self) -> usize {
        self.waiting.len()
    }

    #[must_use]
    pub fn waiting_snapshot(&self) -> Vec<HeavyTurnInfoV1> {
        self.waiting
            .iter()
            .enumerate()
            .map(|(index, entry)| HeavyTurnInfoV1 {
                position: Some(index + 1),
                ..entry.info.clone()
            })
            .collect()
    }

    pub fn promote(&mut self, limit: usize, now: i64, mut wake: impl FnMut(W) -> bool) {
        while self.running.len() < limit {
            let Some(mut next) = self.waiting.pop_front() else {
                break;
            };
            if wake(next.waiter) {
                next.info.started_at_ms = Some(now);
                next.info.position = None;
                self.running.push(next.info);
            }
        }
    }

    pub fn enter(
        &mut self,
        mut info: HeavyTurnInfoV1,
        parent_turn_id: Option<&str>,
        limit: usize,
        make_id: impl FnOnce(u64) -> String,
        wake: impl FnMut(W) -> bool,
        make_waiter: impl FnOnce() -> W,
    ) -> HeavyTurnAdmission {
        if let Some(parent) = parent_turn_id
            .filter(|parent| self.running.iter().any(|entry| entry.turn_id == *parent))
        {
            return HeavyTurnAdmission::Inherited(parent.to_owned());
        }
        self.next_seq = self.next_seq.saturating_add(1);
        info.turn_id = make_id(self.next_seq);
        let turn_id = info.turn_id.clone();
        self.promote(limit, info.enqueued_at_ms, wake);
        if self.waiting.is_empty() && self.running.len() < limit {
            info.started_at_ms = Some(info.enqueued_at_ms);
            self.running.push(info);
            return HeavyTurnAdmission::Granted { turn_id, limit };
        }
        let running = self.running.clone();
        let waiting_ahead = self.waiting.len();
        self.waiting.push_back(QueuedTurn {
            info,
            waiter: make_waiter(),
        });
        HeavyTurnAdmission::Waiting {
            turn_id,
            position: waiting_ahead + 1,
            ahead: running.len() + waiting_ahead,
            limit,
            running,
            waiting_count: self.waiting.len(),
        }
    }

    pub fn release(&mut self, turn_id: &str, limit: usize, now: i64, wake: impl FnMut(W) -> bool) {
        if let Some(index) = self.running.iter().position(|e| e.turn_id == turn_id) {
            self.running.remove(index);
        } else if let Some(index) = self.waiting.iter().position(|e| e.info.turn_id == turn_id) {
            self.waiting.remove(index);
        }
        self.promote(limit, now, wake);
    }

    #[must_use]
    pub fn snapshot_json(
        &self,
        hardware: HeavyTurnHardwareProfileV1,
        default_limit: usize,
        load_level: &str,
        host_busy: bool,
    ) -> Value {
        let limit = effective_heavy_turn_limit(self.configured_limit, default_limit, host_busy);
        json!({
            "schemaVersion": 1,
            "limit": limit,
            "defaultLimit": default_limit,
            "configuredLimit": self.configured_limit,
            "hostBusy": host_busy,
            "loadLevel": load_level,
            "hardware": hardware,
            "running": self.running,
            "waiting": self.waiting_snapshot(),
        })
    }

    #[must_use]
    pub fn configured_json(
        &self,
        hardware: HeavyTurnHardwareProfileV1,
        default_limit: usize,
        load_level: &str,
        host_busy: bool,
    ) -> Value {
        let limit = effective_heavy_turn_limit(self.configured_limit, default_limit, host_busy);
        json!({
            "schemaVersion": 1,
            "limit": limit,
            "defaultLimit": default_limit,
            "configuredLimit": self.configured_limit,
            "hostBusy": host_busy,
            "loadLevel": load_level,
            "hardware": hardware,
            "runningCount": self.running.len(),
            "waitingCount": self.waiting.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_limit_follows_logical_cores_and_physical_memory() {
        let profile = |cores, mem_gib: Option<u64>| HeavyTurnHardwareProfileV1 {
            logical_cores: cores,
            physical_memory_bytes: mem_gib.map(|gib| gib * GIB),
        };
        assert_eq!(default_heavy_turn_limit(profile(Some(4), Some(8))), 1);
        assert_eq!(default_heavy_turn_limit(profile(Some(8), Some(16))), 1);
        assert_eq!(default_heavy_turn_limit(profile(Some(12), Some(24))), 2);
        assert_eq!(default_heavy_turn_limit(profile(Some(14), Some(36))), 2);
        assert_eq!(default_heavy_turn_limit(profile(Some(16), Some(32))), 2);
        assert_eq!(default_heavy_turn_limit(profile(Some(24), Some(64))), 4);
        assert_eq!(default_heavy_turn_limit(profile(Some(32), Some(64))), 5);
        assert_eq!(default_heavy_turn_limit(profile(Some(64), Some(128))), 10);
        assert_eq!(default_heavy_turn_limit(profile(Some(32), Some(16))), 1);
        assert_eq!(default_heavy_turn_limit(profile(Some(18), None)), 3);
        assert_eq!(default_heavy_turn_limit(profile(None, Some(36))), 3);
        assert_eq!(default_heavy_turn_limit(profile(None, None)), 1);
    }
}
