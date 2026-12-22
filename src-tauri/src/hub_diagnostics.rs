//! Read-only inspection of `<DURE_HOME>/backend/hub-runs/` for the desktop
//! diagnostics view (#327).
//!
//! Reads the owner-only per-run JSON records written by `dure-control-plane
//! serve` directly from disk without contacting the hub, so the view can show
//! the current hub's uptime and explain the previous hub's exit even when no
//! hub is currently answering.

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const HUB_RUNS_DIRECTORY: &str = "hub-runs";
const DESCRIPTOR_FILE: &str = "control-plane.json";
const RECORD_SCHEMA_VERSION: u16 = 1;
const MAX_RECORDS: usize = 64;
const MAX_RECORD_BYTES: u64 = 16 * 1024;
const MAX_TEXT_CHARS: usize = 512;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HubState {
    Running,
    RunningWithoutRecord,
    NotRunning,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HubLaunchReason {
    FirstStart,
    RestartUnreachable,
    Replacement,
    ActivationRecovery,
    #[serde(other)]
    Unspecified,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HubExitCause {
    Shutdown,
    Error,
    Signal,
    Panic,
    Unrecorded,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HubPanicSummary {
    pub(crate) at_ms: i64,
    pub(crate) message: Option<String>,
    pub(crate) location: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CurrentHubRun {
    pub(crate) process_id: u32,
    pub(crate) generation: String,
    pub(crate) build_id: Option<String>,
    pub(crate) started_at_ms: i64,
    pub(crate) uptime_ms: i64,
    pub(crate) last_alive_at_ms: i64,
    pub(crate) launch_reason: HubLaunchReason,
    pub(crate) launcher_process_id: Option<u32>,
    pub(crate) last_panic: Option<HubPanicSummary>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LastHubExit {
    pub(crate) process_id: u32,
    pub(crate) generation: String,
    pub(crate) build_id: Option<String>,
    pub(crate) started_at_ms: i64,
    pub(crate) last_alive_at_ms: i64,
    pub(crate) cause: HubExitCause,
    pub(crate) recorded_at_ms: Option<i64>,
    pub(crate) uptime_ms: i64,
    pub(crate) signal: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) last_panic: Option<HubPanicSummary>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HubDiagnosticsReport {
    pub(crate) state: HubState,
    pub(crate) current: Option<CurrentHubRun>,
    pub(crate) last_exit: Option<LastHubExit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDescriptor {
    process_id: Option<u32>,
    generation: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawLaunch {
    #[serde(default = "default_launch_reason")]
    reason: HubLaunchReason,
    launcher_process_id: Option<u32>,
}

fn default_launch_reason() -> HubLaunchReason {
    HubLaunchReason::Unspecified
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPanic {
    at_ms: i64,
    message: Option<String>,
    #[serde(default)]
    fixed_message: bool,
    location: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawExit {
    cause: HubExitCause,
    recorded_at_ms: i64,
    uptime_ms: i64,
    signal: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRunRecord {
    schema_version: u16,
    process_id: u32,
    generation: String,
    #[serde(default)]
    build_id: Option<String>,
    started_at_ms: i64,
    last_alive_at_ms: i64,
    launch: Option<RawLaunch>,
    last_panic: Option<RawPanic>,
    exit: Option<RawExit>,
}

fn bounded_text(value: Option<String>, max_chars: usize) -> Option<String> {
    let text = value?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(max_chars).collect())
}

fn normalize_panic(raw: Option<RawPanic>) -> Option<HubPanicSummary> {
    let panic = raw?;
    if panic.at_ms < 0 {
        return None;
    }
    // Only surface panics whose text is the program's own fixed message (#2570).
    let message = if panic.fixed_message {
        bounded_text(panic.message, MAX_TEXT_CHARS)
    } else {
        None
    };
    Some(HubPanicSummary {
        at_ms: panic.at_ms,
        message,
        location: bounded_text(panic.location, MAX_TEXT_CHARS),
    })
}

fn is_valid_record_name(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("run-")
        .and_then(|s| s.strip_suffix(".json"))
    else {
        return false;
    };
    let Some((timestamp, pid)) = rest.split_once('-') else {
        return false;
    };
    timestamp.len() == 13
        && timestamp.bytes().all(|byte| byte.is_ascii_digit())
        && (1..=10).contains(&pid.len())
        && pid.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_safe_directory(path: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return false;
    }
    owner_matches(&metadata)
}

#[cfg(unix)]
fn owner_matches(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.uid() == unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
fn owner_matches(_metadata: &fs::Metadata) -> bool {
    true
}

fn read_owner_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.len() > MAX_RECORD_BYTES
        || !owner_matches(&metadata)
    {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn read_records(directory: &Path) -> Vec<RawRunRecord> {
    if !is_safe_directory(directory) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| is_valid_record_name(name))
        .collect();
    names.sort();
    let start = names.len().saturating_sub(MAX_RECORDS);
    names[start..]
        .iter()
        .filter_map(|name| read_owner_json::<RawRunRecord>(&directory.join(name)))
        .filter(|record| {
            record.schema_version == RECORD_SCHEMA_VERSION
                && record.process_id > 0
                && !record.generation.trim().is_empty()
                && record.started_at_ms >= 0
                && record.last_alive_at_ms >= 0
                && record
                    .exit
                    .as_ref()
                    .is_none_or(|exit| exit.recorded_at_ms >= 0 && exit.uptime_ms >= 0)
        })
        .collect()
}

fn current_descriptor(backend_root: &Path) -> Option<(u32, String)> {
    let descriptor: RawDescriptor = read_owner_json(&backend_root.join(DESCRIPTOR_FILE))?;
    let pid = descriptor.process_id.filter(|pid| *pid > 0)?;
    let generation = bounded_text(descriptor.generation, 128)?;
    Some((pid, generation))
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

pub(crate) fn inspect_hub_runs(
    backend_root: &Path,
    now_ms: i64,
    is_alive: impl Fn(u32) -> bool,
) -> HubDiagnosticsReport {
    if !is_safe_directory(backend_root) {
        return HubDiagnosticsReport {
            state: HubState::NotRunning,
            current: None,
            last_exit: None,
        };
    }
    let records = read_records(&backend_root.join(HUB_RUNS_DIRECTORY));
    let descriptor = current_descriptor(backend_root);
    let descriptor_alive = descriptor.as_ref().is_some_and(|(pid, _)| is_alive(*pid));

    let current_index = if descriptor_alive {
        let (pid, generation) = descriptor.as_ref().expect("descriptor is present");
        records.iter().rposition(|record| {
            record.exit.is_none()
                && record.process_id == *pid
                && record.generation.trim() == generation
        })
    } else {
        None
    };

    let last_exit_index = records
        .iter()
        .enumerate()
        .filter(|(index, record)| {
            Some(*index) != current_index && (record.exit.is_some() || !is_alive(record.process_id))
        })
        .fold(None::<usize>, |latest, (index, record)| match latest {
            None => Some(index),
            Some(prev) if record.last_alive_at_ms >= records[prev].last_alive_at_ms => Some(index),
            Some(prev) => Some(prev),
        });

    let state = if current_index.is_some() {
        HubState::Running
    } else if descriptor_alive {
        HubState::RunningWithoutRecord
    } else {
        HubState::NotRunning
    };

    let current = current_index.map(|index| {
        let record = &records[index];
        let launch_reason = record
            .launch
            .as_ref()
            .map_or(HubLaunchReason::Unspecified, |launch| launch.reason);
        let launcher_process_id = record
            .launch
            .as_ref()
            .and_then(|launch| launch.launcher_process_id)
            .filter(|pid| *pid > 0);
        CurrentHubRun {
            process_id: record.process_id,
            generation: record.generation.trim().chars().take(128).collect(),
            build_id: bounded_text(record.build_id.clone(), 256),
            started_at_ms: record.started_at_ms,
            uptime_ms: now_ms.saturating_sub(record.started_at_ms).max(0),
            last_alive_at_ms: record.last_alive_at_ms,
            launch_reason,
            launcher_process_id,
            last_panic: normalize_panic(record.last_panic.as_ref().map(|panic| RawPanic {
                at_ms: panic.at_ms,
                message: panic.message.clone(),
                fixed_message: panic.fixed_message,
                location: panic.location.clone(),
            })),
        }
    });

    let last_exit = last_exit_index.map(|index| {
        let record = &records[index];
        let exit = record.exit.as_ref();
        LastHubExit {
            process_id: record.process_id,
            generation: record.generation.trim().chars().take(128).collect(),
            build_id: bounded_text(record.build_id.clone(), 256),
            started_at_ms: record.started_at_ms,
            last_alive_at_ms: record.last_alive_at_ms,
            cause: exit.map_or(HubExitCause::Unrecorded, |exit| exit.cause),
            recorded_at_ms: exit.map(|exit| exit.recorded_at_ms),
            uptime_ms: exit.map_or_else(
                || {
                    record
                        .last_alive_at_ms
                        .saturating_sub(record.started_at_ms)
                        .max(0)
                },
                |exit| exit.uptime_ms,
            ),
            signal: exit.and_then(|exit| bounded_text(exit.signal.clone(), 32)),
            error: exit.and_then(|exit| bounded_text(exit.error.clone(), MAX_TEXT_CHARS)),
            last_panic: normalize_panic(record.last_panic.as_ref().map(|panic| RawPanic {
                at_ms: panic.at_ms,
                message: panic.message.clone(),
                fixed_message: panic.fixed_message,
                location: panic.location.clone(),
            })),
        }
    });

    HubDiagnosticsReport {
        state,
        current,
        last_exit,
    }
}

#[tauri::command(async)]
pub(crate) fn dure_hub_diagnostics() -> Result<HubDiagnosticsReport, String> {
    let (app_root, _) = crate::app_home::app_root_resolution()?;
    let backend_root = app_root.join("backend");
    Ok(inspect_hub_runs(&backend_root, now_unix_ms(), |pid| {
        !crate::process_liveness::definitely_dead(pid)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write_json(path: &Path, value: serde_json::Value) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    }

    #[test]
    fn reports_running_uptime_and_previous_exit_record() {
        let dir = tempfile::tempdir().unwrap();
        let backend = dir.path().join("backend");
        write_json(
            &backend.join("control-plane.json"),
            json!({ "processId": 2222, "generation": "gen-2" }),
        );
        write_json(
            &backend.join("hub-runs/run-1700000000000-1111.json"),
            json!({
                "schemaVersion": 1,
                "processId": 1111,
                "generation": "gen-1",
                "buildId": "build-1",
                "startedAtMs": 1_700_000_000_000_i64,
                "lastAliveAtMs": 1_700_003_600_000_i64,
                "launch": { "reason": "first_start", "launcherProcessId": 100 },
                "exit": {
                    "cause": "signal",
                    "recordedAtMs": 1_700_003_600_500_i64,
                    "uptimeMs": 3_600_500_i64,
                    "signal": "SIGTERM"
                }
            }),
        );
        write_json(
            &backend.join("hub-runs/run-1700003605000-2222.json"),
            json!({
                "schemaVersion": 1,
                "processId": 2222,
                "generation": "gen-2",
                "buildId": "build-2",
                "startedAtMs": 1_700_003_605_000_i64,
                "lastAliveAtMs": 1_700_003_665_000_i64,
                "launch": { "reason": "restart_unreachable", "launcherProcessId": 200 }
            }),
        );

        let report = inspect_hub_runs(&backend, 1_700_003_725_000_i64, |pid| pid == 2222);
        assert_eq!(report.state, HubState::Running);
        let current = report.current.expect("current run");
        assert_eq!(current.process_id, 2222);
        assert_eq!(current.uptime_ms, 120_000);
        assert_eq!(current.launch_reason, HubLaunchReason::RestartUnreachable);

        let exit = report.last_exit.expect("last exit");
        assert_eq!(exit.process_id, 1111);
        assert_eq!(exit.cause, HubExitCause::Signal);
        assert_eq!(exit.signal.as_deref(), Some("SIGTERM"));
        assert_eq!(exit.uptime_ms, 3_600_500);
    }

    #[test]
    fn synthesizes_unrecorded_exit_when_hub_process_died_without_writing_ending() {
        let dir = tempfile::tempdir().unwrap();
        let backend = dir.path().join("backend");
        write_json(
            &backend.join("control-plane.json"),
            json!({ "processId": 3333, "generation": "gen-dead" }),
        );
        write_json(
            &backend.join("hub-runs/run-1700000000000-3333.json"),
            json!({
                "schemaVersion": 1,
                "processId": 3333,
                "generation": "gen-dead",
                "startedAtMs": 1_700_000_000_000_i64,
                "lastAliveAtMs": 1_700_000_180_000_i64,
                "lastPanic": {
                    "atMs": 1_700_000_179_000_i64,
                    "message": "private user text",
                    "fixedMessage": false,
                    "location": "src/main.rs:42"
                }
            }),
        );

        let report = inspect_hub_runs(&backend, 1_700_000_500_000_i64, |_| false);
        assert_eq!(report.state, HubState::NotRunning);
        assert_eq!(report.current, None);
        let exit = report.last_exit.expect("unrecorded exit");
        assert_eq!(exit.cause, HubExitCause::Unrecorded);
        assert_eq!(exit.recorded_at_ms, None);
        assert_eq!(exit.uptime_ms, 180_000);
        let panic = exit.last_panic.expect("panic metadata");
        assert_eq!(panic.message, None);
        assert_eq!(panic.location.as_deref(), Some("src/main.rs:42"));
    }

    #[test]
    fn keeps_fixed_panic_message_and_handles_missing_backend_directory() {
        let dir = tempfile::tempdir().unwrap();
        let missing = inspect_hub_runs(&dir.path().join("missing"), 1_700_000_000_000_i64, |_| {
            false
        });
        assert_eq!(missing.state, HubState::NotRunning);
        assert_eq!(missing.current, None);
        assert_eq!(missing.last_exit, None);

        let backend = dir.path().join("backend");
        write_json(
            &backend.join("hub-runs/run-1700000000000-4444.json"),
            json!({
                "schemaVersion": 1,
                "processId": 4444,
                "generation": "gen-panic",
                "startedAtMs": 1_700_000_000_000_i64,
                "lastAliveAtMs": 1_700_000_060_000_i64,
                "lastPanic": {
                    "atMs": 1_700_000_059_000_i64,
                    "message": "store invariant violated",
                    "fixedMessage": true,
                    "location": "src/serve.rs:9"
                },
                "exit": {
                    "cause": "panic",
                    "recordedAtMs": 1_700_000_060_000_i64,
                    "uptimeMs": 60_000_i64
                }
            }),
        );
        let report = inspect_hub_runs(&backend, 1_700_000_090_000_i64, |_| false);
        let panic = report
            .last_exit
            .expect("panic exit")
            .last_panic
            .expect("fixed panic");
        assert_eq!(panic.message.as_deref(), Some("store invariant violated"));
    }

    #[cfg(unix)]
    #[test]
    fn ignores_symlinked_hub_run_records() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let backend = dir.path().join("backend");
        let outside = dir.path().join("outside.json");
        write_json(
            &outside,
            json!({
                "schemaVersion": 1,
                "processId": 5555,
                "generation": "gen-link",
                "startedAtMs": 1_700_000_000_000_i64,
                "lastAliveAtMs": 1_700_000_060_000_i64,
                "exit": {
                    "cause": "shutdown",
                    "recordedAtMs": 1_700_000_060_000_i64,
                    "uptimeMs": 60_000_i64
                }
            }),
        );
        fs::create_dir_all(backend.join("hub-runs")).unwrap();
        symlink(
            &outside,
            backend.join("hub-runs/run-1700000000000-5555.json"),
        )
        .unwrap();

        let report = inspect_hub_runs(&backend, 1_700_000_090_000_i64, |_| false);
        assert_eq!(report.last_exit, None);
    }
}
