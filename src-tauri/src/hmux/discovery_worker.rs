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
    // Only what ships with this desktop: its macOS bundle, its Debian
    // package's libraries, or else its own folder.
    let shipped = match directory.parent() {
        Some(contents) if directory.ends_with("Contents/MacOS") => contents.to_path_buf(),
        Some(prefix) if directory.ends_with("usr/bin") => prefix.join("lib"),
        _ => directory.to_path_buf(),
    };
    let valid = worker.canonicalize().is_ok_and(|program| {
        (program.starts_with(&shipped) || program.starts_with(directory))
            && std::fs::metadata(&program).is_ok_and(|metadata| {
                metadata.is_file() && may_run(&metadata)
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

/// Windows runs a program by its name, which the caller asked for.
fn may_run(metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(windows)]
    {
        let _ = metadata;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::resolve;

    #[test]
    fn a_bundled_reader_may_link_into_its_own_package_only() {
        for (programs, payload, link) in [
            (
                "Dure.app/Contents/MacOS",
                "Dure.app/Contents/Resources/resources/dure-cli",
                "../Resources/resources/dure-cli/current/bin/hmux-runtime",
            ),
            (
                "usr/bin",
                "usr/lib/Dure/resources/dure-cli",
                "../lib/Dure/resources/dure-cli/current/bin/hmux-runtime",
            ),
        ] {
            let root = tempfile::tempdir().unwrap();
            let base = root.path().canonicalize().unwrap();
            let (programs, payload) = (base.join(programs), base.join(payload));
            let runtime = payload.join("versions/1/bin/hmux-runtime");
            std::fs::create_dir_all(runtime.parent().unwrap()).unwrap();
            std::fs::create_dir_all(&programs).unwrap();
            let executable = programs.join("dure");
            std::fs::write(&executable, "owned desktop path fixture").unwrap();
            crate::fixture_executable::write_fixture_executable(&runtime, "#!/bin/sh\nexit 0\n");
            std::os::unix::fs::symlink("versions/1", payload.join("current")).unwrap();
            let worker = programs.join("hmux-runtime");
            std::os::unix::fs::symlink(link, &worker).unwrap();
            assert_eq!(resolve(&executable).unwrap(), worker);

            let outside = base.join("hmux-runtime");
            std::fs::rename(&runtime, &outside).unwrap();
            assert!(resolve(&executable).unwrap_err().contains("bundled reader"));
            std::fs::remove_file(&worker).unwrap();
            std::os::unix::fs::symlink(&outside, &worker).unwrap();
            assert!(resolve(&executable).unwrap_err().contains("bundled reader"));
            std::fs::remove_file(&worker).unwrap();
            std::fs::rename(&outside, &worker).unwrap();
            assert_eq!(resolve(&executable).unwrap(), worker);
        }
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
