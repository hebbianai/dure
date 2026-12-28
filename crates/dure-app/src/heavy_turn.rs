//! Tauri-independent contracts, concurrency math, and FIFO queue for `dure turn` (#4860).

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AgentIdV1;

pub const HEAVY_TURN_ACQUIRE_OPERATION: &str = "heavy_turn.acquire";
pub const HEAVY_TURN_LIST_OPERATION: &str = "heavy_turn.list";
pub const HEAVY_TURN_CONFIGURE_OPERATION: &str = "heavy_turn.configure";
pub const HEAVY_TURN_MAX_CONCURRENT_LIMIT: usize = 64;
pub const HEAVY_TURN_MAX_ACTIVE_TURNS: usize = 128;
pub const HEAVY_TURN_PROGRAM_MAX_BYTES: usize = 64;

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

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeavyTurnWaitSummaryV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    pub ahead: u32,
    pub since_ms: u64,
}

/// Characters nobody sees or that reorder text — matches
/// `dure_hub_protocol::notice::is_unseen_character`.
fn is_unseen_character(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E00FF}'
            | '\u{E01F0}'..='\u{E0FFF}'
    )
}

/// Extracts only the executable's base name from a display command string so
/// Work, notices, and the phone never display command arguments or secrets.
#[must_use]
pub fn heavy_turn_program_name(command: &str) -> Option<String> {
    let trimmed = command.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    let token = if let Some(rest) = trimmed.strip_prefix('\'') {
        let mut out = String::new();
        let mut chars = rest.chars();
        let mut closed = false;
        while let Some(ch) = chars.next() {
            if ch == '\'' {
                if chars.as_str().starts_with("\\''") {
                    out.push('\'');
                    let _ = chars.next();
                    let _ = chars.next();
                    let _ = chars.next();
                    continue;
                }
                closed = true;
                break;
            }
            out.push(ch);
        }
        if !closed
            || (!chars.as_str().is_empty() && !chars.as_str().starts_with(char::is_whitespace))
        {
            return None;
        }
        out
    } else if let Some(rest) = trimmed.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.chars();
        let mut closed = false;
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                let mut slashes = 1_usize;
                while chars.as_str().starts_with('\\') {
                    let _ = chars.next();
                    slashes += 1;
                }
                if chars.as_str().starts_with('"') {
                    for _ in 0..(slashes / 2) {
                        out.push('\\');
                    }
                    if slashes % 2 == 1 {
                        let _ = chars.next();
                        out.push('"');
                    }
                } else {
                    for _ in 0..slashes {
                        out.push('\\');
                    }
                }
                continue;
            }
            if ch == '"' {
                closed = true;
                break;
            }
            out.push(ch);
        }
        if !closed
            || (!chars.as_str().is_empty() && !chars.as_str().starts_with(char::is_whitespace))
        {
            return None;
        }
        out
    } else {
        trimmed
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    let base = token.rsplit(['/', '\\']).next().unwrap_or_default().trim();
    if base.is_empty()
        || base == "."
        || base == ".."
        || base.len() > HEAVY_TURN_PROGRAM_MAX_BYTES
        || base.contains('=')
        || base
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || is_unseen_character(ch))
    {
        return None;
    }
    Some(base.to_owned())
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

    /// Per-agent waiting summaries carrying only the executable basename,
    /// count ahead, and queue start time — never arguments or paths.
    #[must_use]
    pub fn waiting_by_agent(&self) -> HashMap<String, HeavyTurnWaitSummaryV1> {
        let mut out = HashMap::new();
        for (index, entry) in self.waiting.iter().enumerate() {
            let Some(agent_id) = entry.info.agent_id.as_ref() else {
                continue;
            };
            let Ok(since_ms) = u64::try_from(entry.info.enqueued_at_ms) else {
                continue;
            };
            if since_ms == 0 {
                continue;
            }
            let ahead = u32::try_from((self.running.len() + index).max(1)).unwrap_or(u32::MAX);
            out.entry(agent_id.as_str().to_owned())
                .or_insert_with(|| HeavyTurnWaitSummaryV1 {
                    program: heavy_turn_program_name(&entry.info.command),
                    ahead,
                    since_ms,
                });
        }
        out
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
            "waitingByAgent": self.waiting_by_agent(),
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

    #[test]
    fn heavy_turn_program_name_keeps_only_safe_basename() {
        assert_eq!(
            heavy_turn_program_name("cargo test --token=supersecret"),
            Some("cargo".into())
        );
        assert_eq!(
            heavy_turn_program_name("/Users/dev/.cargo/bin/cargo build --release"),
            Some("cargo".into())
        );
        assert_eq!(
            heavy_turn_program_name(r"C:\tools\nodejs\node.exe script.mjs"),
            Some("node.exe".into())
        );
        assert_eq!(
            heavy_turn_program_name("'/opt/my tools/pytest' -k secret"),
            Some("pytest".into())
        );
        assert_eq!(
            heavy_turn_program_name(r"'/opt/o'\''clock/cargo' test"),
            Some("cargo".into())
        );
        assert_eq!(
            heavy_turn_program_name(r#""C:\Program Files\Rust\cargo.exe" test"#),
            Some("cargo.exe".into())
        );
        assert_eq!(heavy_turn_program_name("API_TOKEN=secret cargo test"), None);
        assert_eq!(
            heavy_turn_program_name("env API_TOKEN=secret node"),
            Some("env".into())
        );
        assert_eq!(heavy_turn_program_name(".."), None);
        assert_eq!(heavy_turn_program_name("   "), None);
        assert_eq!(heavy_turn_program_name("'unterminated"), None);
        assert_eq!(
            heavy_turn_program_name(&"a".repeat(HEAVY_TURN_PROGRAM_MAX_BYTES + 1)),
            None
        );
        // Reject bidi overrides, zero-width chars, trailing text after quotes,
        // and escaped-backslash closing quotes.
        assert_eq!(heavy_turn_program_name("cargo\u{202E}gpj.exe test"), None);
        assert_eq!(heavy_turn_program_name("car\u{200B}go test"), None);
        assert_eq!(heavy_turn_program_name("'API_TOKEN'=secret cargo"), None);
        assert_eq!(heavy_turn_program_name(r#""C:\dir\\"SECRET"#), None);
        assert_eq!(heavy_turn_program_name(r#""C:\dir\\" arg"#), None);
    }

    #[test]
    fn waiting_by_agent_summarizes_only_waiting_agent_turns_without_args() {
        let mut queue: HeavyTurnQueue<()> = HeavyTurnQueue::new(Some(1), true);
        let mk = |agent: Option<&str>, command: &str, at: i64| HeavyTurnInfoV1 {
            turn_id: String::new(),
            agent_id: agent.map(|id| AgentIdV1::new(id).unwrap()),
            holder: None,
            command: command.into(),
            cwd: Some("/private/repo".into()),
            enqueued_at_ms: at,
            started_at_ms: None,
            position: None,
        };
        let _ = queue.enter(
            mk(Some("agent-run"), "cargo build --password=abc", 1_000),
            None,
            1,
            |seq| format!("t-{seq}"),
            |_| true,
            || (),
        );
        let _ = queue.enter(
            mk(
                Some("agent-wait-1"),
                "/usr/bin/pnpm test --secret=xyz",
                2_000,
            ),
            None,
            1,
            |seq| format!("t-{seq}"),
            |_| true,
            || (),
        );
        let _ = queue.enter(
            mk(None, "pytest -q", 2_500),
            None,
            1,
            |seq| format!("t-{seq}"),
            |_| true,
            || (),
        );
        let _ = queue.enter(
            mk(Some("agent-wait-2"), "SECRET=123 cargo test", 3_000),
            None,
            1,
            |seq| format!("t-{seq}"),
            |_| true,
            || (),
        );
        let waiting = queue.waiting_by_agent();
        assert!(!waiting.contains_key("agent-run"));
        assert_eq!(
            waiting.get("agent-wait-1"),
            Some(&HeavyTurnWaitSummaryV1 {
                program: Some("pnpm".into()),
                ahead: 1,
                since_ms: 2_000,
            })
        );
        assert_eq!(
            waiting.get("agent-wait-2"),
            Some(&HeavyTurnWaitSummaryV1 {
                program: None,
                ahead: 3,
                since_ms: 3_000,
            })
        );
        let snap = queue.snapshot_json(
            HeavyTurnHardwareProfileV1 {
                logical_cores: Some(8),
                physical_memory_bytes: Some(16 * GIB),
            },
            1,
            "normal",
            false,
        );
        let wire = &snap["waitingByAgent"];
        assert_eq!(wire["agent-wait-1"]["program"], "pnpm");
        assert_eq!(wire["agent-wait-1"]["ahead"], 1);
        assert_eq!(wire["agent-wait-1"]["sinceMs"], 2_000);
        assert!(wire["agent-wait-2"].get("program").is_none());
        let wire_text = wire.to_string();
        assert!(!wire_text.contains("xyz"));
        assert!(!wire_text.contains("123"));
        assert!(!wire_text.contains("/private/repo"));
    }
}
