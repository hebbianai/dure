//! Single owner for decoding Claude Code's PID-scoped live session records
//! (`<claude_config>/sessions/<pid>.json`) and formatting `procStart` labels
//! across desktop adoption and conversation storage protection (#4898).

use serde::de::DeserializeOwned;

/// Upper bound on one `<claude_config>/sessions/<pid>.json` payload.
pub const MAX_LIVE_SESSION_BYTES: u64 = 64 * 1024;

/// Decodes a Claude Code live-session JSON payload.
///
/// Claude 2.1.220 can overwrite a shorter status record without truncating the
/// previous payload, leaving exactly one stale trailing `}`. Accept only that
/// observed one-byte residue.
pub fn decode_live_session<T: DeserializeOwned>(payload: &[u8]) -> Option<T> {
    serde_json::from_slice(payload).ok().or_else(|| {
        payload
            .strip_suffix(b"}")
            .and_then(|candidate| serde_json::from_slice(candidate).ok())
    })
}

/// Formats a Unix-millisecond timestamp into Claude Code's UTC `procStart`
/// label (`%a %b %e %H:%M:%S %Y`).
pub fn utc_proc_start_label(unix_ms: u64) -> Option<String> {
    let seconds = i64::try_from(unix_ms / 1_000).ok()?;
    chrono::DateTime::from_timestamp(seconds, 0)
        .map(|started| started.format("%a %b %e %H:%M:%S %Y").to_string())
}

/// Formats an OS process start time from `hebbian_process_sampler` into Claude
/// Code's platform-specific `procStart` label.
///
/// On Linux Claude writes the kernel's start ticks (`/proc/<pid>/stat`), which
/// the sampler reports directly; on macOS and other platforms it writes UTC.
pub fn proc_start_label(process_start_time: u64) -> Option<String> {
    if cfg!(target_os = "linux") {
        return Some(process_start_time.to_string());
    }
    let unix_ms = hebbian_process_sampler::process_start_unix_ms(process_start_time)?;
    utc_proc_start_label(unix_ms)
}
