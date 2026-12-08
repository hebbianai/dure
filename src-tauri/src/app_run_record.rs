//! This channel's latest app run and the one before it, owner-only, in
//! `app-runs.json` beside `server.json`. A run is written down when it starts
//! and completed when it ends, so a run that was killed or crashed stays
//! without an exit. `dure diagnostics` reads it to say how the app last ended.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::durable_window_exit::ExitCause;

const FILE_NAME: &str = "app-runs.json";
const SCHEMA_VERSION: u32 = 1;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AppRuns {
    schema_version: u32,
    latest: AppRun,
    /// The previous file's `latest`, carried over as it was written.
    previous: Option<serde_json::Value>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AppRun {
    process_id: u32,
    package_version: &'static str,
    started_at_ms: u64,
    exit: Option<AppExit>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AppExit {
    at_ms: u64,
    #[serde(flatten)]
    cause: ExitCause,
}

/// The record of this process's own run.
pub(crate) struct AppRunRecord {
    path: PathBuf,
    runs: AppRuns,
}

impl AppRunRecord {
    /// Call only while this process owns the channel: it replaces the record.
    pub(crate) fn begin(control_dir: &Path) -> Self {
        let path = control_dir.join(FILE_NAME);
        let record = Self {
            runs: AppRuns {
                schema_version: SCHEMA_VERSION,
                latest: AppRun {
                    process_id: std::process::id(),
                    package_version: env!("CARGO_PKG_VERSION"),
                    started_at_ms: now_ms(),
                    exit: None,
                },
                previous: latest_run(&path),
            },
            path,
        };
        record.write();
        record
    }

    pub(crate) fn end(&mut self, cause: ExitCause) {
        self.runs.latest.exit = Some(AppExit {
            at_ms: now_ms(),
            cause,
        });
        self.write();
    }

    /// A failure only costs the diagnostic, so it never stops the app.
    fn write(&self) {
        let control_dir = self.path.parent().unwrap_or(Path::new("."));
        let written = serde_json::to_vec(&self.runs)
            .map_err(std::io::Error::from)
            .and_then(|contents| {
                crate::managed_hooks::write_owner_only_file(
                    control_dir,
                    &self.path,
                    &contents,
                    0o600,
                )
            });
        if let Err(error) = written {
            eprintln!("[app-run-record] could not write the record: {error}");
        }
    }
}

fn latest_run(path: &Path) -> Option<serde_json::Value> {
    let mut runs: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (runs["schemaVersion"] == SCHEMA_VERSION)
        .then(|| runs["latest"].take())
        .filter(serde_json::Value::is_object)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(directory: &Path) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(directory.join(FILE_NAME)).unwrap()).unwrap()
    }

    #[test]
    fn a_run_is_on_record_from_its_start_and_gains_its_exit() {
        let directory = tempfile::tempdir().unwrap();
        let mut run = AppRunRecord::begin(directory.path());
        let started = read(directory.path());
        assert_eq!(started["latest"]["processId"], std::process::id());
        assert!(started["latest"]["exit"].is_null());
        assert!(started["previous"].is_null());

        run.end(ExitCause::Quit);
        let ended = read(directory.path());
        assert_eq!(ended["latest"]["exit"]["cause"], "quit");
        assert_eq!(
            ended["latest"]["startedAtMs"],
            started["latest"]["startedAtMs"]
        );
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = directory.path().join(FILE_NAME).metadata().unwrap();
            assert_eq!(mode.permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn the_next_run_keeps_only_the_run_before_it() {
        let directory = tempfile::tempdir().unwrap();
        AppRunRecord::begin(directory.path()).end(ExitCause::Restart);
        let restarted = read(directory.path())["latest"].take();

        let killed = AppRunRecord::begin(directory.path());
        assert_eq!(read(directory.path())["previous"], restarted);
        drop(killed);

        AppRunRecord::begin(directory.path());
        let runs = read(directory.path());
        assert!(runs["previous"].is_object());
        assert!(runs["previous"]["exit"].is_null());
    }

    #[test]
    fn an_unreadable_record_is_replaced() {
        let directory = tempfile::tempdir().unwrap();
        for contents in ["{", r#"{"schemaVersion":2,"latest":{}}"#] {
            std::fs::write(directory.path().join(FILE_NAME), contents).unwrap();
            AppRunRecord::begin(directory.path());
            assert!(read(directory.path())["previous"].is_null());
        }
    }

    /// `scripts/dure-cli-app-exit.test.mjs` reads the same file.
    #[test]
    fn the_record_matches_what_the_cli_reads() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/app-runs-v1.json")).unwrap();
        // Only macOS names who asked.
        #[cfg(not(target_os = "macos"))]
        let fixture = {
            let mut fixture = fixture;
            let asked = fixture["exits"][3].as_object_mut().unwrap();
            asked.remove("requestedBy");
            fixture
        };
        let causes = [
            ExitCause::Quit,
            ExitCause::Restart,
            ExitCause::WindowsClosed,
            ExitCause::QuitRequested {
                #[cfg(target_os = "macos")]
                requested_by: [(900, "osascript"), (800, "zsh")]
                    .map(|(process_id, name)| {
                        crate::durable_window_exit::quit_request::RequestingProcess {
                            process_id,
                            name: name.into(),
                        }
                    })
                    .into(),
            },
        ];
        let exits = causes.map(|cause| AppExit {
            at_ms: 1_796_679_574_000,
            cause,
        });
        assert_eq!(serde_json::to_value(exits).unwrap(), fixture["exits"]);

        let previous = AppRun {
            process_id: 41,
            package_version: "0.2.98",
            started_at_ms: 1_796_670_000_000,
            exit: Some(AppExit {
                at_ms: 1_796_675_999_000,
                cause: ExitCause::Restart,
            }),
        };
        let runs = AppRuns {
            schema_version: SCHEMA_VERSION,
            latest: AppRun {
                process_id: 42,
                package_version: "0.2.99",
                started_at_ms: 1_796_676_000_000,
                exit: None,
            },
            previous: Some(serde_json::to_value(previous).unwrap()),
        };
        assert_eq!(serde_json::to_value(runs).unwrap(), fixture["runs"]);
        assert_eq!(FILE_NAME, fixture["fileName"]);
    }
}
