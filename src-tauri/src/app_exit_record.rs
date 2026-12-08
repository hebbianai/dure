//! One owner-only record of how the last app process ended, beside
//! `server.json`. `dure diagnostics` reads it, so a quit nobody remembers can
//! be traced. A process that was killed or crashed leaves no record of its own.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::durable_window_exit::ExitCause;

const FILE_NAME: &str = "app-exit.json";

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AppExitRecord<'a> {
    schema_version: u32,
    process_id: u32,
    package_version: &'static str,
    exited_at_ms: u64,
    #[serde(flatten)]
    cause: &'a ExitCause,
}

pub(crate) fn write(cause: &ExitCause) {
    let written = crate::app_channel::current()
        .map_err(|error| error.to_string())
        .and_then(|channel| {
            write_to(&channel.control_dir, cause).map_err(|error| error.to_string())
        });
    if let Err(error) = written {
        eprintln!("[app-exit-record] could not record the exit: {error}");
    }
}

fn write_to(control_dir: &Path, cause: &ExitCause) -> std::io::Result<()> {
    let exited_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(std::io::Error::other)?;
    let record = serde_json::to_vec(&AppExitRecord {
        schema_version: 1,
        process_id: std::process::id(),
        package_version: env!("CARGO_PKG_VERSION"),
        exited_at_ms: u64::try_from(exited_at.as_millis()).map_err(std::io::Error::other)?,
        cause,
    })?;
    crate::managed_hooks::write_owner_only_file(
        control_dir,
        &control_dir.join(FILE_NAME),
        &record,
        0o600,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latest_exit_replaces_the_previous_one() {
        let directory = tempfile::tempdir().unwrap();
        write_to(directory.path(), &ExitCause::Restart).unwrap();
        write_to(directory.path(), &ExitCause::outside_request()).unwrap();

        let path = directory.path().join(FILE_NAME);
        let record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(record["schemaVersion"], 1);
        assert_eq!(record["processId"], std::process::id());
        assert_eq!(record["cause"], "quit_requested");
        #[cfg(target_os = "macos")]
        assert_eq!(record["requestedBy"], serde_json::json!([]));
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
}
