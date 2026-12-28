//! The argv shared by Dure's Windows launcher, its callers and the Host.

/// The command that starts one program with Dure's environment on Windows.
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

/// Windows executable names, including paths recorded on another host.
/// Only the optional executable suffix may be omitted.
#[must_use]
pub fn windows_executable_name(program: &str) -> &str {
    let file = program.rsplit(['/', '\\']).next().unwrap_or_default();
    match file.rsplit_once('.') {
        Some((name, extension)) if extension.eq_ignore_ascii_case("exe") => name,
        _ => file,
    }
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
    /// Recognize the complete invocation, including the launcher. Recorded
    /// Windows paths may be read on a host with different path separators.
    pub fn from_command(launcher: &str, arguments: &'a [String]) -> Option<Self> {
        let (command, rest) = arguments.split_first()?;
        if command != WINDOWS_LAUNCH_COMMAND
            || !windows_executable_name(launcher).eq_ignore_ascii_case("dure-control-plane")
        {
            return None;
        }
        Self::parse(rest)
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
        if channel.is_empty() || command_directory == Some("") {
            return None;
        }
        match rest {
            [follows, program, arguments @ ..]
                if follows == WINDOWS_PROGRAM_FOLLOWS && !program.is_empty() =>
            {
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
