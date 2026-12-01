//! The installed Dure CLI channel a managed launch puts on PATH.
//!
//! A channel install keeps immutable versions under `versions/`, points
//! `current` at one of them and serves `bin/dure` through its verified
//! launcher, which runs the current version. A process that finds `dure` in
//! that `bin` keeps using the installed CLI across updates without a restart,
//! while a version's own directories pin the CLI it was installed with.

use std::fs;
use std::path::{Path, PathBuf};

/// The channel's `dure` command and the directory that holds it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DureChannelCommand {
    pub directory: PathBuf,
    pub executable: PathBuf,
}

/// The command directory of the channel installed at `install_root`, when its
/// `bin/dure` resolves to the channel's own launcher. `None` when the install
/// has no such command yet; an error when a link escapes the install or
/// bypasses the launcher, which a caller must never follow.
pub fn channel_dure_command(install_root: &Path) -> Result<Option<DureChannelCommand>, String> {
    let Some(canonical_root) = canonicalize_optional(install_root, "Dure CLI install root")? else {
        return Ok(None);
    };
    let directory = canonical_root.join("bin");
    let Some(canonical_directory) =
        canonicalize_optional(&directory, "Dure CLI command directory")?
    else {
        return Ok(None);
    };
    if canonical_directory != directory {
        return Err("Dure CLI command directory escaped its channel install".to_string());
    }
    let launcher = canonical_root.join("launcher").join("dure.mjs");
    let Some(canonical_launcher) = canonicalize_optional(&launcher, "Dure CLI launcher")? else {
        return Ok(None);
    };
    if canonical_launcher != launcher {
        return Err("Dure CLI launcher escaped its channel install".to_string());
    }
    let Some(executable) =
        canonicalize_optional(&canonical_directory.join("dure"), "Dure CLI command")?
    else {
        return Ok(None);
    };
    if executable != canonical_launcher {
        return Err("Dure CLI command bypassed its verified channel launcher".to_string());
    }
    require_executable_file(&executable, "channel-pinned Dure launcher")?;
    Ok(Some(DureChannelCommand {
        directory: canonical_directory,
        executable,
    }))
}

/// The channel install an installed executable belongs to, read from its real
/// path `<install root>/versions/<version>/bin/<executable>`.
pub fn versioned_install_root(executable: &Path) -> Option<PathBuf> {
    let executable = executable.canonicalize().ok()?;
    let versions = executable.parent()?.parent()?.parent()?;
    if versions.file_name()? != "versions" {
        return None;
    }
    versions.parent().map(Path::to_path_buf)
}

fn canonicalize_optional(path: &Path, label: &str) -> Result<Option<PathBuf>, String> {
    match path.canonicalize() {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("resolve {label} failed: {error}")),
    }
}

fn require_executable_file(path: &Path, label: &str) -> Result<(), String> {
    let metadata =
        fs::metadata(path).map_err(|error| format!("inspect {label} failed: {error}"))?;
    if !metadata.is_file() {
        return Err(format!("{label} is not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(format!("{label} is not executable"));
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn executable(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    /// A channel install as `dure install` lays it out, with one version.
    fn channel(root: &Path) -> PathBuf {
        let control_plane = root.join("versions/0.1.4+a/bin/dure-control-plane");
        executable(&control_plane);
        symlink("versions/0.1.4+a", root.join("current")).unwrap();
        executable(&root.join("launcher/dure.mjs"));
        fs::create_dir(root.join("bin")).unwrap();
        symlink("../launcher/dure.mjs", root.join("bin/dure")).unwrap();
        control_plane
    }

    #[test]
    fn an_installed_executable_names_its_channel_install() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap().join("cli");
        let control_plane = channel(&root);
        assert_eq!(versioned_install_root(&control_plane), Some(root.clone()));
        // Through `current`, the real path still names the same install.
        assert_eq!(
            versioned_install_root(&root.join("current/bin/dure-control-plane")),
            Some(root.clone())
        );
        let command = channel_dure_command(&root).unwrap().unwrap();
        assert_eq!(command.directory, root.join("bin"));
        assert_eq!(command.executable, root.join("launcher/dure.mjs"));
    }

    #[test]
    fn a_build_outside_a_channel_install_has_none() {
        let temporary = tempfile::tempdir().unwrap();
        let build = temporary.path().join("target/debug/dure-control-plane");
        executable(&build);
        assert_eq!(versioned_install_root(&build), None);
        assert_eq!(
            versioned_install_root(&temporary.path().join("missing")),
            None
        );
        assert_eq!(
            channel_dure_command(&temporary.path().join("cli")).unwrap(),
            None
        );
    }

    #[test]
    fn a_command_that_bypasses_the_launcher_is_refused() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap().join("cli");
        channel(&root);
        fs::remove_file(root.join("bin/dure")).unwrap();
        executable(&root.join("versions/0.1.4+a/bin/dure.mjs"));
        symlink("../versions/0.1.4+a/bin/dure.mjs", root.join("bin/dure")).unwrap();
        assert!(
            channel_dure_command(&root)
                .unwrap_err()
                .contains("bypassed")
        );
    }
}
