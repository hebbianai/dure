//! The installed Dure CLI channel a managed launch puts on PATH.
//!
//! A channel install keeps immutable versions under `versions/`, points
//! `current` at one of them and serves `bin/dure` through its verified
//! launcher, which runs the current version. A process that finds `dure` in
//! that `bin` keeps using the installed CLI across updates without a restart,
//! while a version's own directories pin the CLI it was installed with.

use std::fs;
use std::path::{Path, PathBuf};

use crate::managed_environment::managed_launch_with_command_directory;

/// A version's directory of user-facing commands, beside the `bin` directory
/// that holds its executables. That `bin` also holds the version's private
/// Node runtime and internal executables; on PATH they would shadow the user's
/// toolchain, and package managers that derive a global prefix from `node`
/// would then write into the immutable version.
const AGENT_COMMAND_DIRECTORY: &str = "commands";

/// The file name of the command.
#[cfg(not(windows))]
const COMMAND: &str = "dure";
#[cfg(windows)]
const COMMAND: &str = "dure.exe";

/// The directories of a version that earlier launches put on PATH and a
/// recorded recipe may still name: its command directory, and before that
/// (until 2026-10-17) its whole `bin`.
const RECORDED_VERSION_DIRECTORIES: &[&str] = &[AGENT_COMMAND_DIRECTORY, "bin"];

/// The directory a managed launch from `executable` puts first on PATH for
/// `dure`. From an installed channel it is the channel's command directory,
/// whose launcher runs the channel's current version: the agent, and the
/// rehost recipe recorded for it, then use the installed CLI after an update
/// without a restart, the way the desktop's own launches already do. A build
/// outside a channel install with a launcher keeps its version's command
/// directory.
pub fn agent_command_directory(executable: &Path) -> Option<PathBuf> {
    let channel = versioned_install_root(executable)
        .and_then(|root| channel_dure_command(&root).ok().flatten());
    if let Some(command) = channel {
        return Some(command.directory);
    }
    let directory = executable.parent()?.parent()?.join(AGENT_COMMAND_DIRECTORY);
    directory.join(COMMAND).is_file().then_some(directory)
}

/// A recorded managed launch with its `dure` PATH layer recomputed by
/// [`agent_command_directory`]'s rule. A launch recorded before that rule
/// names one of its version's own directories,
/// `<install root>/versions/<version>/{commands,bin}`, and keeps that
/// version's CLI; it gets the install's channel command directory when that
/// resolves to the channel's launcher. `None` when the launch already follows
/// the rule, names another directory, or its install has no channel command:
/// such a launch is replayed as recorded.
pub fn current_managed_launch(recorded: &[String]) -> Option<Vec<String>> {
    managed_launch_with_command_directory(recorded, |directory| {
        let name = directory.file_name()?.to_str()?;
        if !RECORDED_VERSION_DIRECTORIES.contains(&name) {
            return None;
        }
        // The version itself may already be removed, so its install is
        // read from the recorded path rather than resolved through it.
        let root = install_root_of_version(directory.parent()?)?;
        channel_dure_command(&root)
            .ok()
            .flatten()
            .map(|command| command.directory)
    })
}

/// The channel's `dure` command and the directory that holds it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DureChannelCommand {
    pub directory: PathBuf,
    pub executable: PathBuf,
}

/// The command directory of the channel installed at `install_root`, when its
/// `bin/dure` resolves to the channel's own launcher. On Windows `bin/dure.exe`
/// is a program of its own that starts the launcher beside it. `None` when the install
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
        canonicalize_optional(&canonical_directory.join(COMMAND), "Dure CLI command")?
    else {
        return Ok(None);
    };
    let own = if cfg!(windows) {
        canonical_directory.join(COMMAND)
    } else {
        canonical_launcher
    };
    if executable != own {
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
fn versioned_install_root(executable: &Path) -> Option<PathBuf> {
    let executable = dunce::canonicalize(executable).ok()?;
    install_root_of_version(executable.parent()?.parent()?)
}

/// `<install root>` of a version directory `<install root>/versions/<version>`.
fn install_root_of_version(version: &Path) -> Option<PathBuf> {
    let versions = version.parent()?;
    if versions.file_name()? != "versions" {
        return None;
    }
    versions.parent().map(Path::to_path_buf)
}

fn canonicalize_optional(path: &Path, label: &str) -> Result<Option<PathBuf>, String> {
    match dunce::canonicalize(path) {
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
    use crate::fixture_executable::write_fixture_executable;
    use std::os::unix::fs::symlink;

    fn executable(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        write_fixture_executable(path, "#!/bin/sh\nexit 0\n");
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

    /// The PATH a recorded launch gives its provider: `dure` as it resolves
    /// there, from running the launch's own wrapper layers.
    fn dure_on_path(launch: &[String]) -> String {
        let mut command = launch.to_vec();
        command.extend(["/bin/sh".into(), "-c".into(), "command -v dure".into()]);
        let output = std::process::Command::new(&command[0])
            .args(&command[1..])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    /// A launch recorded before the channel rule, with one of its version's
    /// own directories on PATH: `commands`, or before that its whole `bin`.
    fn recorded_under_a_version_rule(root: &Path, directory: &str) -> Vec<String> {
        let commands = root.join("versions/0.1.4+a/commands");
        if !commands.exists() {
            fs::create_dir_all(&commands).unwrap();
            symlink("../bin/dure", commands.join("dure")).unwrap();
            executable(&root.join("versions/0.1.4+a/bin/dure"));
        }
        crate::managed_environment::unix_managed_launch_prefix(
            "stable",
            Some(&root.join("versions/0.1.4+a").join(directory)),
        )
    }

    #[test]
    fn a_launch_recorded_with_a_version_directory_gets_the_channel_command() {
        for directory in ["commands", "bin"] {
            let temporary = tempfile::tempdir().unwrap();
            let root = temporary.path().canonicalize().unwrap().join("cli");
            channel(&root);
            let recorded = recorded_under_a_version_rule(&root, directory);
            assert_eq!(
                dure_on_path(&recorded),
                root.join("versions/0.1.4+a")
                    .join(directory)
                    .join("dure")
                    .display()
                    .to_string()
            );

            let current = current_managed_launch(&recorded).unwrap();
            assert_eq!(
                current,
                crate::managed_environment::unix_managed_launch_prefix(
                    "stable",
                    agent_command_directory(&root.join("versions/0.1.4+a/bin/dure-control-plane"))
                        .as_deref()
                ),
                "a launch recorded with the version's {directory} follows today's rule"
            );
            assert_eq!(
                dure_on_path(&current),
                root.join("bin/dure").display().to_string()
            );
            // Today's launch is already current.
            assert_eq!(current_managed_launch(&current), None);

            // A version removed after the launch leaves the channel command.
            fs::remove_dir_all(root.join("versions/0.1.4+a")).unwrap();
            assert_eq!(current_managed_launch(&recorded), Some(current));
        }
    }

    #[test]
    fn a_recorded_launch_without_a_channel_command_is_kept() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap().join("cli");
        channel(&root);
        // Another directory of a version is not one a launch put on PATH.
        assert_eq!(
            current_managed_launch(&recorded_under_a_version_rule(&root, "lib")),
            None
        );
        let recorded = recorded_under_a_version_rule(&root, "commands");
        // A development layout has versions but no launcher-served `bin/dure`.
        fs::remove_file(root.join("bin/dure")).unwrap();
        assert_eq!(current_managed_launch(&recorded), None);
        // A `bin/dure` that bypasses the launcher is never put on PATH.
        symlink("../versions/0.1.4+a/bin/dure", root.join("bin/dure")).unwrap();
        assert_eq!(current_managed_launch(&recorded), None);
        // A command directory outside a channel's versions.
        let build = crate::managed_environment::unix_managed_launch_prefix(
            "stable",
            Some(Path::new("/build/release/commands")),
        );
        assert_eq!(current_managed_launch(&build), None);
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

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    fn file(path: PathBuf) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"").unwrap();
    }

    #[test]
    fn a_channel_on_windows_has_a_program_of_its_own() {
        let temporary = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(temporary.path()).unwrap();
        let version = root.join("versions").join("1");
        let backend = version.join("bin").join("dure-control-plane.exe");
        let commands = version.join("commands");
        file(backend.clone());
        file(commands.join("dure.exe"));
        assert_eq!(agent_command_directory(&backend), Some(commands.clone()));

        let command = root.join("bin").join("dure.exe");
        file(command.clone());
        // Without the launcher it starts, the program is no command yet.
        assert_eq!(channel_dure_command(&root).unwrap(), None);
        file(root.join("launcher").join("dure.mjs"));
        assert_eq!(
            channel_dure_command(&root).unwrap().unwrap().executable,
            command
        );
        assert_eq!(agent_command_directory(&backend), Some(root.join("bin")));

        let launch = |directory: &Path| {
            let mut launch = crate::managed_environment::windows_managed_launch_prefix(
                backend.to_str().unwrap(),
                "stable",
                directory.to_str(),
            );
            launch.push("claude.exe".into());
            launch
        };
        assert_eq!(
            current_managed_launch(&launch(&commands)),
            Some(launch(&root.join("bin")))
        );
    }
}
