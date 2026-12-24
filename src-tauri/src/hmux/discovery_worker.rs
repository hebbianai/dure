//! Private reader helpers are staged beside the desktop by Tauri and shipped
//! in its signed bundle. Independent Host installs and overrides may be older.

use std::path::{Path, PathBuf};

pub(super) fn resolve(executable: &Path) -> Result<PathBuf, String> {
    let executable = executable.canonicalize().map_err(|error| {
        format!("hmux_discovery_worker_unavailable: desktop executable is unavailable: {error}")
    })?;
    let directory = executable
        .parent()
        .ok_or("hmux_discovery_worker_unavailable: desktop directory is unavailable")?;
    let worker = directory.join(format!("hmux-runtime{}", std::env::consts::EXE_SUFFIX));
    let valid = std::fs::symlink_metadata(&worker).is_ok_and(|metadata| {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    });
    if !valid {
        return Err(
            "hmux_discovery_worker_unavailable: the desktop's bundled reader is missing or invalid"
                .into(),
        );
    }
    Ok(worker)
}

#[cfg(test)]
mod tests {
    use super::resolve;

    #[test]
    fn missing_or_symlinked_bundled_reader_is_not_replaced_by_an_independent_install() {
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("dure");
        std::fs::write(&executable, "owned desktop path fixture").unwrap();
        assert!(resolve(&executable).unwrap_err().contains("bundled reader"));
        // tauri-build stages the programs in the folder that holds `deps`,
        // where the desktop is built; this test's own program is in `deps`.
        let test_program = std::env::current_exe().unwrap();
        let staged = test_program
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("hmux");
        let real_worker = resolve(&staged).unwrap();
        std::os::unix::fs::symlink(real_worker, root.path().join("hmux-runtime")).unwrap();
        assert!(resolve(&executable).unwrap_err().contains("bundled reader"));
    }
}
