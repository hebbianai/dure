//! The argv shared by Dure's Windows launcher, its callers and the Host.

use std::ffi::OsString;
use std::path::PathBuf;

/// The command that starts one program with Dure's environment on Windows.
pub const WINDOWS_LAUNCH_COMMAND: &str = "managed-launch";
const WINDOWS_COMMAND_DIRECTORY: &str = "--commands";
const WINDOWS_HOOK: &str = "--hook";
const WINDOWS_SETUP: &str = "--setup";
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

/// The npm packages that install a provider's program, by its name. Another
/// package's command by the same name isn't the provider's.
const NPM_PACKAGES: [(&str, &str); 10] = [
    ("amp", "@ampcode/cli"),
    ("amp", "@sourcegraph/amp"),
    ("claude", "@anthropic-ai/claude-code"),
    ("codex", "@openai/codex"),
    ("gemini", "@google/gemini-cli"),
    ("kimi", "@moonshot-ai/kimi-code"),
    ("opencode", "opencode-ai"),
    ("pi", "@earendil-works/pi-coding-agent"),
    ("pi", "@mariozechner/pi-coding-agent"),
    ("qwen", "@qwen-code/qwen-code"),
];

/// Each npm package that installs `command`, beside the command's own name.
pub fn npm_packages(command: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
    NPM_PACKAGES
        .into_iter()
        .filter(move |(name, _)| name.eq_ignore_ascii_case(command))
}

/// Whether `file` belongs to a package that installs `command`. A file of a
/// package inside that one doesn't, and neither does a path that leaves it.
#[must_use]
pub fn is_of_npm_package(command: &str, file: &str) -> bool {
    let parts: Vec<_> = file.split(['/', '\\']).collect();
    let Some(folder) = parts.iter().rposition(|part| *part == "node_modules") else {
        return false;
    };
    let within = &parts[folder + 1..];
    within.iter().all(|part| !matches!(*part, "" | "." | ".."))
        && npm_packages(command).any(|(_, package)| {
            let package = package.split('/').collect::<Vec<_>>();
            within.len() > package.len()
                && within
                    .iter()
                    .zip(package)
                    .all(|(part, name)| part.eq_ignore_ascii_case(name))
        })
}

/// What [`windows_managed_launch_prefix`] asks its launcher to start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowsLaunch<'a> {
    pub channel: &'a str,
    /// Goes first on the provider's PATH.
    pub command_directory: Option<&'a str>,
    /// The channel file for the launcher's optional activity integration.
    pub hook: Option<&'a str>,
    /// A person's shell command that has to succeed before the program starts.
    pub setup: Option<&'a str>,
    pub program: &'a str,
    pub arguments: &'a [String],
}

impl<'a> WindowsLaunch<'a> {
    /// The whole command, which [`Self::from_command`] reads back.
    #[must_use]
    pub fn to_command(&self, launcher: &str) -> Vec<String> {
        let mut command =
            windows_managed_launch_prefix(launcher, self.channel, self.command_directory);
        for (option, value) in [(WINDOWS_HOOK, self.hook), (WINDOWS_SETUP, self.setup)] {
            if let Some(value) = value {
                let end = command.len() - 1;
                command.splice(end..end, [option.to_owned(), value.to_owned()]);
            }
        }
        command.push(self.program.to_owned());
        command.extend_from_slice(self.arguments);
        command
    }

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

    /// Reads what follows [`WINDOWS_LAUNCH_COMMAND`]. `None` for anything
    /// [`Self::to_command`] does not write.
    pub fn parse(arguments: &'a [String]) -> Option<Self> {
        let (channel, rest) = arguments.split_first()?;
        let (command_directory, rest) = match rest {
            [option, directory, rest @ ..] if option == WINDOWS_COMMAND_DIRECTORY => {
                (Some(directory.as_str()), rest)
            }
            _ => (None, rest),
        };
        let (hook, rest) = match rest {
            [option, file, rest @ ..] if option == WINDOWS_HOOK => (Some(file.as_str()), rest),
            _ => (None, rest),
        };
        let (setup, rest) = match rest {
            [option, script, rest @ ..] if option == WINDOWS_SETUP => (Some(script.as_str()), rest),
            _ => (None, rest),
        };
        if channel.is_empty()
            || command_directory == Some("")
            || hook == Some("")
            || setup == Some("")
        {
            return None;
        }
        match rest {
            [follows, program, arguments @ ..]
                if follows == WINDOWS_PROGRAM_FOLLOWS && !program.is_empty() =>
            {
                Some(Self {
                    channel,
                    command_directory,
                    hook,
                    setup,
                    program,
                    arguments,
                })
            }
            _ => None,
        }
    }
}
