//! Private reader helpers are staged beside the desktop by Tauri and shipped
//! in its signed bundle, where they are links to the one copy in the CLI
//! payload (#4117). Independent Host installs and overrides may be older.

use std::path::{Path, PathBuf};

pub(super) fn resolve(executable: &Path) -> Result<PathBuf, String> {
    let executable = executable.canonicalize().map_err(|error| {
        format!("hmux_discovery_worker_unavailable: desktop executable is unavailable: {error}")
    })?;
    let directory = executable
        .parent()
        .ok_or("hmux_discovery_worker_unavailable: desktop directory is unavailable")?;
    let worker = directory.join(format!("hmux-runtime{}", std::env::consts::EXE_SUFFIX));
    // Only what ships with this desktop: its bundle, or else its own folder.
    let shipped = match directory.parent() {
        Some(contents) if directory.ends_with("Contents/MacOS") => contents,
        _ => directory,
    };
    let valid = worker.canonicalize().is_ok_and(|program| {
        use std::os::unix::fs::PermissionsExt;
        program.starts_with(shipped)
            && std::fs::metadata(&program).is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            })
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
    fn a_bundled_reader_may_link_into_its_own_app_bundle_only() {
        let root = tempfile::tempdir().unwrap();
        let contents = root
            .path()
            .canonicalize()
            .unwrap()
            .join("Dure.app/Contents");
        let programs = contents.join("Resources/resources/dure-cli/versions/1/bin");
        std::fs::create_dir_all(&programs).unwrap();
        std::fs::create_dir(contents.join("MacOS")).unwrap();
        let executable = contents.join("MacOS/dure");
        std::fs::write(&executable, "owned desktop path fixture").unwrap();
        crate::fixture_executable::write_fixture_executable(
            &programs.join("hmux-runtime"),
            "#!/bin/sh\nexit 0\n",
        );
        std::os::unix::fs::symlink(
            "versions/1",
            contents.join("Resources/resources/dure-cli/current"),
        )
        .unwrap();
        let worker = contents.join("MacOS/hmux-runtime");
        std::os::unix::fs::symlink(
            "../Resources/resources/dure-cli/current/bin/hmux-runtime",
            &worker,
        )
        .unwrap();
        assert_eq!(resolve(&executable).unwrap(), worker);

        let outside = root.path().join("hmux-runtime");
        std::fs::rename(programs.join("hmux-runtime"), &outside).unwrap();
        assert!(resolve(&executable).unwrap_err().contains("bundled reader"));
        std::fs::remove_file(&worker).unwrap();
        std::os::unix::fs::symlink(&outside, &worker).unwrap();
        assert!(resolve(&executable).unwrap_err().contains("bundled reader"));
    }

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
