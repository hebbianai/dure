use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutputLimitAction {
    /// Stop capturing the overflowing stream, but still await the command outcome.
    CloseStream,
    /// Terminate the owned process tree and return `CommandFailure::OutputLimit`.
    TerminateProcessTree,
}

#[derive(Clone, Eq, PartialEq)]
pub struct CommandSpec {
    program: PathBuf,
    arguments: Vec<OsString>,
    current_directory: Option<PathBuf>,
    clear_environment: bool,
    environment: Vec<(OsString, OsString)>,
    input: Option<Vec<u8>>,
    capture_stderr: bool,
    output_limit_action: OutputLimitAction,
    background: bool,
    leaves_a_service: bool,
}

impl fmt::Debug for CommandSpec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let environment: Vec<_> = self
            .environment
            .iter()
            .map(|(key, _)| (key, "[REDACTED]"))
            .collect();
        formatter
            .debug_struct("CommandSpec")
            .field("program", &self.program)
            .field("arguments", &self.arguments)
            .field("current_directory", &self.current_directory)
            .field("clear_environment", &self.clear_environment)
            .field("environment", &environment)
            .field("input", &self.input)
            .field("capture_stderr", &self.capture_stderr)
            .field("output_limit_action", &self.output_limit_action)
            .field("background", &self.background)
            .field("leaves_a_service", &self.leaves_a_service)
            .finish()
    }
}

impl CommandSpec {
    #[must_use]
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            arguments: Vec::new(),
            current_directory: None,
            clear_environment: false,
            environment: Vec::new(),
            input: None,
            capture_stderr: false,
            output_limit_action: OutputLimitAction::CloseStream,
            background: false,
            leaves_a_service: false,
        }
    }

    pub fn arg(&mut self, argument: impl AsRef<OsStr>) -> &mut Self {
        self.arguments.push(argument.as_ref().to_owned());
        self
    }

    pub fn args<I, S>(&mut self, arguments: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.arguments.extend(
            arguments
                .into_iter()
                .map(|argument| argument.as_ref().to_owned()),
        );
        self
    }

    pub fn current_dir(&mut self, directory: impl Into<PathBuf>) -> &mut Self {
        self.current_directory = Some(directory.into());
        self
    }

    pub fn clear_env(&mut self) -> &mut Self {
        self.clear_environment = true;
        self
    }

    pub fn env(&mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> &mut Self {
        self.environment
            .push((key.as_ref().to_owned(), value.as_ref().to_owned()));
        self
    }

    /// Supplies a finite stdin snapshot through a private, seekable temporary file.
    /// No pipe writer can block execution when the child does not read its input.
    pub fn input(&mut self, bytes: impl Into<Vec<u8>>) -> &mut Self {
        self.input = Some(bytes.into());
        self
    }

    /// Captures stderr separately with the same per-stream bound as stdout.
    /// Existing probes discard stderr unless they explicitly select capture.
    pub fn capture_stderr(&mut self, capture: bool) -> &mut Self {
        self.capture_stderr = capture;
        self
    }

    pub fn on_output_limit(&mut self, action: OutputLimitAction) -> &mut Self {
        self.output_limit_action = action;
        self
    }

    /// Starts the program at background priority, for work nobody waits on:
    /// Darwin's background band (which also throttles its disk and network)
    /// and nice 19 on macOS, nice 19 and idle IO on Linux, and below-normal
    /// priority on Windows. What it starts inherits the priority. A refusal
    /// leaves it at normal priority.
    pub fn background_priority(&mut self, background: bool) -> &mut Self {
        self.background = background;
        self
    }

    /// The command may start a service that stays when it ends normally. On
    /// Unix such a service leaves the process group. Windows has no way for it
    /// to leave this command's Job by itself, so there everything the command
    /// started stays. A command that is stopped while it runs takes all of it
    /// along.
    pub fn leaves_a_service(&mut self, leaves: bool) -> &mut Self {
        self.leaves_a_service = leaves;
        self
    }

    #[cfg(windows)]
    pub(crate) fn may_leave_a_service(&self) -> bool {
        self.leaves_a_service
    }

    pub(crate) fn runs_in_background(&self) -> bool {
        self.background
    }

    pub(crate) fn output_limit_action(&self) -> OutputLimitAction {
        self.output_limit_action
    }

    pub(crate) fn input_bytes(&self) -> Option<&[u8]> {
        self.input.as_deref()
    }
    pub(crate) fn captures_stderr(&self) -> bool {
        self.capture_stderr
    }

    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }
    #[must_use]
    pub fn arguments(&self) -> &[OsString] {
        &self.arguments
    }
    #[must_use]
    pub fn current_directory(&self) -> Option<&Path> {
        self.current_directory.as_deref()
    }
    #[must_use]
    pub fn clears_environment(&self) -> bool {
        self.clear_environment
    }
    #[must_use]
    pub fn environment(&self) -> &[(OsString, OsString)] {
        &self.environment
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_debug_names_environment_keys_without_exposing_values() {
        let mut command = CommandSpec::new("gh");
        command
            .env("GH_TOKEN", "fixture-secret-token")
            .env("GH_HOST", "fixture-host");
        for diagnostic in [format!("{command:?}"), format!("{command:#?}")] {
            assert!(diagnostic.contains("GH_TOKEN") && diagnostic.contains("GH_HOST"));
            assert!(diagnostic.contains("[REDACTED]"));
            assert!(!diagnostic.contains("fixture-secret-token"));
            assert!(!diagnostic.contains("fixture-host"));
        }
    }
}
