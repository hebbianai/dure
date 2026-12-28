//! Dure-owned process routing, independent of the Hmux broker's environment.
//! Provider authentication, user tool configuration and isolation roots survive.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Ambient launcher/build state must not select a different app or runtime in
/// the provider's descendants. The caller binds DURE_APP_CHANNEL explicitly.
pub const INHERITED_LAUNCH_KEYS: &[&str] = &[
    "DURE_APP_CHANNEL",
    "HEBBIAN_APP_CHANNEL",
    "DURE_HMUX_BIN",
    "HEBBIAN_HMUX_BIN",
    "DURE_HMUX_RUNTIME_BIN",
    "HMUX_RUNTIME",
    "HEBBIAN_HMUX_RUNTIME",
    "DURE_BUILD_ID",
    "DURE_DEV_LAUNCH_GENERATION",
    "DURE_BACKEND_RUNTIME_FINGERPRINT",
    "HMUX_INSTALL_DIR",
    "HMUX_INSTALL_ROOT",
    "HMUX_INSTALL_LOCK_WAIT_SECONDS",
    "TAURI_CONFIG",
    "INIT_CWD",
    "OUT_DIR",
    "CARGO_MANIFEST_DIR",
    "CARGO_MANIFEST_PATH",
    "CARGO_PKG_NAME",
    "CARGO_PKG_VERSION",
    "CARGO_PKG_VERSION_MAJOR",
    "CARGO_PKG_VERSION_MINOR",
    "CARGO_PKG_VERSION_PATCH",
    "CARGO_PKG_VERSION_PRE",
    "CARGO_CRATE_NAME",
    "CARGO_PRIMARY_PACKAGE",
    "npm_lifecycle_event",
    "npm_lifecycle_script",
    "npm_package_json",
    "npm_package_name",
    "npm_package_version",
    "npm_execpath",
    "npm_node_execpath",
];

/// `$0` of every Dure launch wrapper layer, which also names it in process lists.
const WRAPPER_NAME: &str = "dure-managed-environment";
/// Prepends the agent command directory that serves `dure`, when one is given,
/// to PATH.
const COMMAND_PATH_SCRIPT: &str =
    "if [ -n \"$1\" ]; then PATH=\"$1:${PATH:-}\"; export PATH; fi; shift; exec \"$@\"";
/// The fixed end of the environment layer. Its `unset` list grows between
/// releases, so a recorded launch is recognized by this tail alone.
const ENVIRONMENT_SCRIPT_TAIL: &str = "; export DURE_APP_CHANNEL=\"$1\"; shift; exec \"$@\"";

/// Unix desktop/control-plane adapters use the same argv prefix. No provider
/// credentials or caller-provided strings are interpolated into shell source.
pub fn unix_managed_environment_prefix(channel: &str) -> Vec<String> {
    wrapper_layer(
        format!(
            "unset {}{ENVIRONMENT_SCRIPT_TAIL}",
            INHERITED_LAUNCH_KEYS.join(" ")
        ),
        channel,
    )
}

/// The argv a Unix control-plane launch puts before its provider program: the
/// agent command PATH layer, then [`unix_managed_environment_prefix`].
pub fn unix_managed_launch_prefix(channel: &str, command_directory: Option<&Path>) -> Vec<String> {
    let directory = command_directory
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut prefix = wrapper_layer(COMMAND_PATH_SCRIPT.into(), &directory);
    prefix.extend(unix_managed_environment_prefix(channel));
    prefix
}

/// The command of Dure's own program that starts a provider on Windows, where
/// no shell can stand in for the layers of [`unix_managed_launch_prefix`]: the
/// arguments would be read as part of a command line of `cmd.exe`.
pub const WINDOWS_LAUNCH_COMMAND: &str = "managed-launch";
const WINDOWS_COMMAND_DIRECTORY: &str = "--commands";
const WINDOWS_PROGRAM_FOLLOWS: &str = "--";

/// What a launch on Windows puts before its provider program: `launcher`,
/// which reads the rest with [`WindowsLaunch::parse`].
pub fn windows_managed_launch_prefix(
    launcher: &str,
    channel: &str,
    command_directory: Option<&str>,
) -> Vec<String> {
    let mut prefix = vec![
        launcher.to_owned(),
        WINDOWS_LAUNCH_COMMAND.into(),
        channel.into(),
    ];
    if let Some(directory) = command_directory {
        prefix.extend([WINDOWS_COMMAND_DIRECTORY.into(), directory.into()]);
    }
    prefix.push(WINDOWS_PROGRAM_FOLLOWS.into());
    prefix
}

/// What [`windows_managed_launch_prefix`] asks its launcher to start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowsLaunch<'a> {
    pub channel: &'a str,
    /// Goes first on the provider's PATH.
    pub command_directory: Option<&'a str>,
    pub program: &'a str,
    pub arguments: &'a [String],
}

impl<'a> WindowsLaunch<'a> {
    /// The agent gets the current search path even without a channel directory.
    pub fn command_path(
        &self,
        path: Option<OsString>,
    ) -> Result<Option<OsString>, std::env::JoinPathsError> {
        let Some(directory) = self.command_directory else {
            return Ok(path);
        };
        let entries = path.iter().flat_map(std::env::split_paths);
        std::env::join_paths(std::iter::once(PathBuf::from(directory)).chain(entries)).map(Some)
    }

    /// Reads what follows [`WINDOWS_LAUNCH_COMMAND`]. `None` for anything the
    /// prefix does not write.
    pub fn parse(arguments: &'a [String]) -> Option<Self> {
        let (channel, rest) = arguments.split_first()?;
        let (command_directory, rest) = match rest {
            [option, directory, rest @ ..] if option == WINDOWS_COMMAND_DIRECTORY => {
                (Some(directory.as_str()), rest)
            }
            _ => (None, rest),
        };
        match rest {
            [follows, program, arguments @ ..] if follows == WINDOWS_PROGRAM_FOLLOWS => {
                Some(Self {
                    channel,
                    command_directory,
                    program,
                    arguments,
                })
            }
            _ => None,
        }
    }
}

/// The program a recorded launch finally executes: argv[0] once the layers of
/// [`unix_managed_launch_prefix`] or [`windows_managed_launch_prefix`] are
/// removed. A command without those layers executes its own argv[0].
pub fn managed_launch_program(command: &[String]) -> Option<&str> {
    if let [_, name, launch @ ..] = command
        && name == WINDOWS_LAUNCH_COMMAND
        && let Some(launch) = WindowsLaunch::parse(launch)
    {
        return Some(launch.program);
    }
    let mut command = command;
    if let Some((_, rest)) = strip_wrapper_layer(command, |script| script == COMMAND_PATH_SCRIPT) {
        command = rest;
    }
    if let Some((_, rest)) = strip_wrapper_layer(command, |script| {
        script.starts_with("unset ") && script.ends_with(ENVIRONMENT_SCRIPT_TAIL)
    }) {
        command = rest;
    }
    command.first().map(String::as_str)
}

/// A recorded launch whose agent command PATH layer names a directory that
/// `current` maps to another one, rebuilt with that directory and otherwise
/// unchanged. `None` when the launch has no directory in that layer, or
/// `current` keeps it.
pub fn managed_launch_with_command_directory(
    command: &[String],
    current: impl FnOnce(&Path) -> Option<PathBuf>,
) -> Option<Vec<String>> {
    if let [launcher, name, launch @ ..] = command
        && name == WINDOWS_LAUNCH_COMMAND
        && let Some(launch) = WindowsLaunch::parse(launch)
    {
        let recorded = launch.command_directory?;
        let directory = current(Path::new(recorded))?;
        let directory = directory.to_str().filter(|current| *current != recorded)?;
        let mut refreshed =
            windows_managed_launch_prefix(launcher, launch.channel, Some(directory));
        refreshed.push(launch.program.to_owned());
        refreshed.extend_from_slice(launch.arguments);
        return Some(refreshed);
    }
    let (recorded, rest) = strip_wrapper_layer(command, |script| script == COMMAND_PATH_SCRIPT)
        .filter(|(directory, _)| !directory.is_empty())?;
    let directory = current(Path::new(recorded))?
        .into_os_string()
        .into_string()
        .ok()?;
    if directory == recorded {
        return None;
    }
    let mut refreshed = wrapper_layer(COMMAND_PATH_SCRIPT.into(), &directory);
    refreshed.extend_from_slice(rest);
    Some(refreshed)
}

fn wrapper_layer(script: String, argument: &str) -> Vec<String> {
    vec![
        "/bin/sh".into(),
        "-c".into(),
        script,
        WRAPPER_NAME.into(),
        argument.into(),
    ]
}

/// A leading wrapper layer's own argument and the argv it executes.
fn strip_wrapper_layer(
    command: &[String],
    script: impl Fn(&str) -> bool,
) -> Option<(&str, &[String])> {
    match command {
        [shell, flag, body, name, argument, rest @ ..]
            if shell == "/bin/sh" && flag == "-c" && name == WRAPPER_NAME && script(body) =>
        {
            Some((argument, rest))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn windows_launch_keeps_the_current_path_with_or_without_a_command_directory() {
        let path = std::env::join_paths(["/system", "/installed", "/inherited"]).unwrap();
        for directory in [None, Some("/commands")] {
            let mut command = windows_managed_launch_prefix("dure.exe", "stable", directory);
            command.push("agent.exe".into());
            let launch = WindowsLaunch::parse(&command[2..]).unwrap();
            let expected = directory
                .into_iter()
                .chain(["/system", "/installed", "/inherited"]);
            assert_eq!(
                launch.command_path(Some(path.clone())).unwrap(),
                Some(std::env::join_paths(expected).unwrap())
            );
            assert_eq!(
                launch.command_path(None).unwrap(),
                directory.map(Into::into)
            );
        }
    }

    #[test]
    fn a_launch_on_windows_says_what_its_launcher_starts() {
        let provider = strings(&[r"C:\Program Files\claude.exe", "--", "a & b", ""]);
        for directory in [None, Some(r"C:\Users\a b\bin")] {
            let mut command = windows_managed_launch_prefix("dure.exe", "stable", directory);
            command.extend(provider.clone());
            assert_eq!(managed_launch_program(&command), Some(provider[0].as_str()));
            assert_eq!(
                WindowsLaunch::parse(&command[2..]),
                Some(WindowsLaunch {
                    channel: "stable",
                    command_directory: directory,
                    program: &provider[0],
                    arguments: &provider[1..],
                })
            );
        }
        for broken in [
            &["stable"][..],
            &["stable", "--"],
            &["stable", "claude.exe"],
            &[],
        ] {
            assert_eq!(WindowsLaunch::parse(&strings(broken)), None, "{broken:?}");
        }
    }

    #[test]
    fn a_wrapped_launch_names_the_provider_program_after_its_layers() {
        let mut command =
            unix_managed_launch_prefix("stable", Some(Path::new("/cli/versions/0.2.70/commands")));
        command.extend(strings(&["/opt/homebrew/bin/claude", "--resume", "id"]));
        assert_eq!(
            managed_launch_program(&command),
            Some("/opt/homebrew/bin/claude")
        );

        let mut without_directory = unix_managed_launch_prefix("stable", None);
        without_directory.push("/usr/local/bin/codex".into());
        assert_eq!(
            managed_launch_program(&without_directory),
            Some("/usr/local/bin/codex")
        );
    }

    #[test]
    fn a_recorded_launch_with_an_older_unset_list_is_still_recognized() {
        // The shape of a rehost recipe recorded by 0.2.68, with a shorter
        // `unset` list than this release builds.
        let recorded = strings(&[
            "/bin/sh",
            "-c",
            "if [ -n \"$1\" ]; then PATH=\"$1:${PATH:-}\"; export PATH; fi; shift; exec \"$@\"",
            "dure-managed-environment",
            "/cli/versions/0.2.68/commands",
            "/bin/sh",
            "-c",
            "unset DURE_APP_CHANNEL HEBBIAN_APP_CHANNEL; export DURE_APP_CHANNEL=\"$1\"; shift; exec \"$@\"",
            "dure-managed-environment",
            "stable",
            "/opt/homebrew/Caskroom/claude-code@latest/2.1.325/claude",
            "--dangerously-skip-permissions",
            "--resume",
            "__HMUX_EXACT_CONVERSATION_ID__",
        ]);
        assert_eq!(
            managed_launch_program(&recorded),
            Some("/opt/homebrew/Caskroom/claude-code@latest/2.1.325/claude")
        );
    }

    #[test]
    fn a_recorded_launch_is_rebuilt_with_the_directory_its_path_layer_maps_to() {
        let mut recorded =
            unix_managed_launch_prefix("stable", Some(Path::new("/cli/versions/0.2.70/commands")));
        recorded.extend(strings(&["/opt/provider", "--resume", "id"]));
        let refreshed = managed_launch_with_command_directory(&recorded, |directory| {
            assert_eq!(directory, Path::new("/cli/versions/0.2.70/commands"));
            Some(PathBuf::from("/cli/bin"))
        })
        .unwrap();
        let mut expected = unix_managed_launch_prefix("stable", Some(Path::new("/cli/bin")));
        expected.extend(strings(&["/opt/provider", "--resume", "id"]));
        assert_eq!(refreshed, expected);
        assert_eq!(managed_launch_program(&refreshed), Some("/opt/provider"));
    }

    #[test]
    fn a_launch_recorded_on_windows_is_rebuilt_as_well() {
        let launch = |directory| {
            let mut command = windows_managed_launch_prefix("dure.exe", "stable", directory);
            command.extend(strings(&["claude.exe", "--resume", "a & b"]));
            command
        };
        let recorded = launch(Some("old"));
        assert_eq!(
            managed_launch_with_command_directory(&recorded, |directory| {
                assert_eq!(directory, Path::new("old"));
                Some("new".into())
            }),
            Some(launch(Some("new")))
        );
        for (recorded, current) in [(&recorded, "old"), (&launch(None), "new")] {
            assert_eq!(
                managed_launch_with_command_directory(recorded, |_| Some(current.into())),
                None
            );
        }
    }

    #[test]
    fn a_launch_keeps_its_command_when_no_directory_changes() {
        let mut recorded =
            unix_managed_launch_prefix("stable", Some(Path::new("/cli/versions/0.2.70/commands")));
        recorded.push("/opt/provider".into());
        let unchanged = |directory: &Path| Some(directory.to_path_buf());
        assert_eq!(
            managed_launch_with_command_directory(&recorded, unchanged),
            None
        );
        assert_eq!(
            managed_launch_with_command_directory(&recorded, |_| None),
            None
        );
        // No directory recorded, or no PATH layer at all: nothing to map.
        let mut without_directory = unix_managed_launch_prefix("stable", None);
        without_directory.push("/opt/provider".into());
        let mut environment_only = unix_managed_environment_prefix("stable");
        environment_only.push("/opt/provider".into());
        for command in [without_directory, environment_only] {
            assert_eq!(
                managed_launch_with_command_directory(&command, |_| {
                    panic!("a launch without a recorded directory has nothing to map")
                }),
                None
            );
        }
    }

    #[test]
    fn other_commands_execute_their_own_first_argument() {
        assert_eq!(
            managed_launch_program(&strings(&["/usr/local/bin/codex", "resume"])),
            Some("/usr/local/bin/codex")
        );
        // A shell running some other script is not a Dure wrapper layer.
        let foreign = strings(&[
            "/bin/sh",
            "-c",
            "exec \"$@\"",
            "dure-managed-environment",
            "x",
            "/opt/provider",
        ]);
        assert_eq!(managed_launch_program(&foreign), Some("/bin/sh"));
        assert_eq!(managed_launch_program(&[]), None);
    }
}
