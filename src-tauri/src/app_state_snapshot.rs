use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_SNAPSHOTS: usize = 20;
const MIN_SNAPSHOT_INTERVAL_SECS: u64 = 600; // 10 minutes

pub(crate) fn snapshot_directory() -> Result<PathBuf, String> {
    let (app_root, _) = crate::app_home::app_root_resolution()?;
    snapshot_directory_in(&app_root)
}

fn snapshot_directory_in(app_root: &Path) -> Result<PathBuf, String> {
    let backup_dir = app_root.join("backups").join("app-state");
    dure_private_files::create_private_folders(&backup_dir).map_err(|error| error.to_string())?;
    Ok(backup_dir)
}

pub(crate) fn snapshot_directory_existing() -> Option<PathBuf> {
    let (app_root, _) = crate::app_home::app_root_resolution().ok()?;
    let backup_dir = app_root.join("backups").join("app-state");
    std::fs::symlink_metadata(&backup_dir)
        .is_ok_and(|metadata| metadata.is_dir())
        .then_some(backup_dir)
}

/// Returns `(file_name, contents)` for the newest valid non-empty snapshot JSON
/// in `directory`, refusing symlinks or files writable/readable by other
/// accounts. On Windows, older snapshots with inherited read ACLs are closed
/// via `Entry::closed_at` when only this account may write them. Empty-state
/// snapshots are skipped so they never shadow a populated WebKit copy.
pub(crate) fn read_newest_valid_snapshot_in(directory: &Path) -> Option<(String, String)> {
    let snapshots = list_snapshots(directory).ok()?;
    for (path, _) in snapshots.into_iter().rev() {
        let Ok(entry) = dure_private_files::Entry::closed_at(&path) else {
            continue;
        };
        if entry.is_link() || !entry.metadata().is_file() || !entry.owner_only() {
            continue;
        }
        let Ok(contents) = std::fs::read_to_string(&path) else {
            continue;
        };
        if contents.trim().is_empty() {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&contents) else {
            continue;
        };
        if is_empty_state_value(&parsed) {
            continue;
        }
        let Some(name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned)
        else {
            continue;
        };
        return Some((name, contents));
    }
    None
}

fn list_snapshots(directory: &Path) -> Result<Vec<(PathBuf, SystemTime)>, String> {
    let mut snapshots: Vec<(PathBuf, SystemTime)> = Vec::new();

    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(snapshots),
        Err(error) => return Err(error.to_string()),
    };

    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();

        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name.starts_with("agent-ide-") && name.ends_with(".json") {
                if let Ok(metadata) = std::fs::metadata(&path) {
                    if let Ok(modified) = metadata.modified() {
                        snapshots.push((path, modified));
                    }
                }
            }
        }
    }

    snapshots.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    Ok(snapshots)
}

fn should_take_snapshot(directory: &Path) -> Result<bool, String> {
    let snapshots = list_snapshots(directory)?;

    if let Some((_, last_time)) = snapshots.last() {
        let now = SystemTime::now();
        let elapsed = now
            .duration_since(*last_time)
            .map_err(|error| error.to_string())?;

        if elapsed.as_secs() < MIN_SNAPSHOT_INTERVAL_SECS {
            return Ok(false);
        }
    }

    Ok(true)
}

fn rotate_snapshots(directory: &Path) -> Result<(), String> {
    let mut snapshots = list_snapshots(directory)?;

    while snapshots.len() >= MAX_SNAPSHOTS {
        if let Some((oldest, _)) = snapshots.first() {
            std::fs::remove_file(oldest).map_err(|error| error.to_string())?;
            snapshots.remove(0);
        } else {
            break;
        }
    }

    Ok(())
}

fn is_empty_state_value(value: &serde_json::Value) -> bool {
    if let Some(obj) = value.as_object() {
        if let Some(state) = obj.get("state").and_then(|s| s.as_object()) {
            let has_agents = state
                .get("agents")
                .and_then(|a| a.as_array())
                .is_some_and(|a| !a.is_empty());
            let has_accounts = state
                .get("accounts")
                .and_then(|a| a.as_array())
                .is_some_and(|a| !a.is_empty());
            let has_projects = state
                .get("projects")
                .and_then(|p| p.as_array())
                .is_some_and(|p| !p.is_empty());
            let has_layouts = state
                .get("layouts")
                .and_then(|l| l.as_object())
                .is_some_and(|l| !l.is_empty());

            return !has_agents && !has_accounts && !has_projects && !has_layouts;
        }
    }
    true
}

fn is_empty_state(json: &str) -> bool {
    match serde_json::from_str::<serde_json::Value>(json) {
        Ok(value) => is_empty_state_value(&value),
        Err(_) => true,
    }
}

pub(crate) fn take_snapshot(value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err("Cannot snapshot empty value".to_string());
    }
    take_snapshot_in(&snapshot_directory()?, value)
}

fn take_snapshot_in(directory: &Path, value: &str) -> Result<(), String> {
    // Refuse to snapshot empty state over existing non-empty state
    if is_empty_state(value) {
        let snapshots = list_snapshots(directory)?;

        if let Some((last_path, _)) = snapshots.last() {
            let last_content =
                std::fs::read_to_string(last_path).map_err(|error| error.to_string())?;
            if !is_empty_state(&last_content) {
                return Err("Refusing to snapshot empty state over non-empty state".to_string());
            }
        }
    }

    if !should_take_snapshot(directory)? {
        return Ok(());
    }

    rotate_snapshots(directory)?;

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs();

    let snapshot_name = format!("agent-ide-{}.json", timestamp);
    let snapshot_path = directory.join(snapshot_name);
    crate::managed_hooks::write_owner_only_file(directory, &snapshot_path, value.as_bytes(), 0o600)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_empty_snapshot_over_non_empty() {
        let directory = tempfile::tempdir().unwrap();

        // Take initial non-empty snapshot
        let non_empty = r#"{"version":7,"state":{"agents":[{"id":"test"}],"accounts":[],"projects":[],"layouts":{}}}"#;
        take_snapshot_in(directory.path(), non_empty).unwrap();

        // Attempt to snapshot empty state should fail
        let empty =
            r#"{"version":7,"state":{"agents":[],"accounts":[],"projects":[],"layouts":{}}}"#;
        let result = take_snapshot_in(directory.path(), empty);

        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .contains("Refusing to snapshot empty state"));

        // Verify only the non-empty snapshot exists
        let snapshots = list_snapshots(directory.path()).unwrap();
        assert_eq!(snapshots.len(), 1);
    }

    /// A copy of the app's state holds the commands of its terminals.
    #[test]
    fn a_snapshot_opens_for_this_account_only() {
        #[cfg(windows)]
        let (directory, _) = crate::managed_hooks::windows_tests::folder_open_to_all("other");
        #[cfg(unix)]
        let directory = tempfile::tempdir().unwrap();
        let state = r#"{"version":7,"state":{"agents":[{"id":"test"}],"accounts":[],"projects":[],"layouts":{}}}"#;
        take_snapshot_in(directory.path(), state).unwrap();
        let (snapshot, _) = list_snapshots(directory.path()).unwrap().remove(0);
        assert!(dure_private_files::Entry::at(&snapshot)
            .unwrap()
            .owner_only());
        assert_eq!(std::fs::read_to_string(&snapshot).unwrap(), state);
    }

    #[test]
    fn the_folders_of_the_snapshots_open_for_this_account_only() {
        #[cfg(windows)]
        let (root, _) = crate::managed_hooks::windows_tests::folder_open_to_all("other");
        #[cfg(unix)]
        let root = tempfile::tempdir().unwrap();
        let directory = snapshot_directory_in(root.path()).unwrap();
        for folder in [directory.parent().unwrap(), &directory] {
            assert!(dure_private_files::Entry::at(folder).unwrap().owner_only());
        }
        // The next snapshot finds them there.
        assert_eq!(snapshot_directory_in(root.path()).unwrap(), directory);
    }

    #[test]
    fn rotates_old_snapshots() {
        let directory = tempfile::tempdir().unwrap();

        // Create MAX_SNAPSHOTS + 5 snapshot files
        for i in 0..(MAX_SNAPSHOTS + 5) {
            let name = format!("agent-ide-{}.json", 1000000 + i);
            let path = directory.path().join(name);
            let content = format!(
                r#"{{"version":7,"state":{{"agents":[{{"id":"test{}"}}],"accounts":[],"projects":[],"layouts":{{}}}}}}"#,
                i
            );
            std::fs::write(&path, content).unwrap();
        }

        rotate_snapshots(directory.path()).unwrap();

        let snapshots = list_snapshots(directory.path()).unwrap();
        assert_eq!(snapshots.len(), MAX_SNAPSHOTS - 1);
    }

    #[test]
    fn identifies_empty_state() {
        let empty =
            r#"{"version":7,"state":{"agents":[],"accounts":[],"projects":[],"layouts":{}}}"#;
        assert!(is_empty_state(empty));

        let non_empty_agents = r#"{"version":7,"state":{"agents":[{"id":"test"}],"accounts":[],"projects":[],"layouts":{}}}"#;
        assert!(!is_empty_state(non_empty_agents));

        let non_empty_accounts = r#"{"version":7,"state":{"agents":[],"accounts":[{"id":"test"}],"projects":[],"layouts":{}}}"#;
        assert!(!is_empty_state(non_empty_accounts));

        let non_empty_layouts = r#"{"version":7,"state":{"agents":[],"accounts":[],"projects":[],"layouts":{"desk-1":{}}}}"#;
        assert!(!is_empty_state(non_empty_layouts));
    }

    #[test]
    fn reads_newest_non_empty_valid_snapshot_skipping_corrupt_empty_and_links() {
        let directory = tempfile::tempdir().unwrap();
        let backup_dir =
            dure_private_files::ensure_owner_subdirectory(directory.path(), "app-state").unwrap();

        let older = r#"{"version":16,"state":{"agents":[{"id":"a1"}],"accounts":[],"projects":[],"layouts":{}}}"#;
        let newer = r#"{"version":16,"state":{"agents":[{"id":"a2"}],"accounts":[],"projects":[],"layouts":{}}}"#;
        let empty =
            r#"{"version":16,"state":{"agents":[],"accounts":[],"projects":[],"layouts":{}}}"#;

        crate::managed_hooks::write_owner_only_file(
            &backup_dir,
            &backup_dir.join("agent-ide-1000.json"),
            older.as_bytes(),
            0o600,
        )
        .unwrap();
        crate::managed_hooks::write_owner_only_file(
            &backup_dir,
            &backup_dir.join("agent-ide-2000.json"),
            newer.as_bytes(),
            0o600,
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        // Newer invalid JSON, missing-state JSON, and empty-state snapshot must all be skipped.
        crate::managed_hooks::write_owner_only_file(
            &backup_dir,
            &backup_dir.join("agent-ide-3000.json"),
            b"{corrupt",
            0o600,
        )
        .unwrap();
        crate::managed_hooks::write_owner_only_file(
            &backup_dir,
            &backup_dir.join("agent-ide-4000.json"),
            br#"{"not":"app-state"}"#,
            0o600,
        )
        .unwrap();
        crate::managed_hooks::write_owner_only_file(
            &backup_dir,
            &backup_dir.join("agent-ide-5000.json"),
            empty.as_bytes(),
            0o600,
        )
        .unwrap();

        #[cfg(unix)]
        {
            let external = directory.path().join("external.json");
            std::fs::write(&external, older).unwrap();
            std::os::unix::fs::symlink(&external, backup_dir.join("agent-ide-6000.json")).unwrap();
        }

        let (name, contents) = read_newest_valid_snapshot_in(&backup_dir).unwrap();
        assert_eq!(name, "agent-ide-2000.json");
        assert_eq!(contents, newer);

        // Directory with ONLY an empty snapshot returns None so it never shadows WebKit.
        let empty_only =
            dure_private_files::ensure_owner_subdirectory(directory.path(), "empty-only").unwrap();
        crate::managed_hooks::write_owner_only_file(
            &empty_only,
            &empty_only.join("agent-ide-1000.json"),
            empty.as_bytes(),
            0o600,
        )
        .unwrap();
        assert!(read_newest_valid_snapshot_in(&empty_only).is_none());
    }
}
