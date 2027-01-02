//! The one way either reader runs git.
//!
//! # What bounds it
//!
//! - **A repository cannot make a read run something else.** Hooks,
//!   `diff.external`, the pager, the ask-pass helpers, signature display and
//!   an fsmonitor *hook command* are forced off on the command line, which
//!   beats `.git/config`. git's own fsmonitor daemon stays on where the owner
//!   turned it on: it is git, not a program of anyone's choosing, and on a
//!   large repository it is most of a status read's speed. The environment that could re-enable them, or point git at
//!   another repository, is cleared: every `GIT_*` variable (`GIT_CONFIG_COUNT`
//!   included, because it outranks `-c`) and `SSH_ASKPASS`.
//! - **One wall clock for a whole read**, and a byte ceiling per command, both
//!   chosen by the caller. A repository with a million changed files cannot
//!   turn one request into an unbounded answer, and a hung git does not hold a
//!   thread forever.
//! - **The process tree is owned.** git runs under `hebbian-bounded-process`,
//!   so a deadline or a ceiling ends git and anything it started.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use hebbian_bounded_process::{CommandFailure, CommandSpec, OutputLimitAction, run};

/// The reader's own name. A literal, never composed.
const READER: &str = "git";

/// Hooks resolve against a directory that cannot hold any.
const NO_HOOKS: &str = if cfg!(windows) {
    "core.hooksPath=NUL"
} else {
    "core.hooksPath=/dev/null"
};

/// Settings forced on the command line, where `.git/config` cannot reach them.
///
/// Every one of these is a way a repository — or the machine's own owner —
/// could otherwise run a program of its choosing when someone merely *reads*
/// it.
///
/// `log.showSignature` is the one that is not about a hostile repository.
/// `.git/config` does not travel with a clone, so the realistic trigger is the
/// owner having turned signature display on for themselves. `git log` then
/// spawns `gpg.program` on whatever signature bytes are in the commit object —
/// bytes a remote phone just asked to have read. The log argv refuses it too
/// (`log_arguments`).
///
/// `diff.external=` does not switch external diffs off: it names an empty
/// program, so a patch read that forgets `--no-ext-diff` fails instead of
/// running whatever the configuration named. Every patch argv passes
/// `--no-ext-diff`; the setting is what keeps a missing one closed.
const HARDENING: &[&str] = &[
    "--no-pager",
    "--no-optional-locks",
    "-c",
    NO_HOOKS,
    "-c",
    "core.alternateRefsCommand=",
    "-c",
    "core.askPass=",
    "-c",
    "core.pager=cat",
    "-c",
    "diff.external=",
    "-c",
    "log.showSignature=false",
];

/// What `core.fsmonitor` becomes for a read whose repository does not ask for
/// git's own daemon: a hook command there is a program a mere read would run.
const NO_FSMONITOR_HOOK: &[&str] = &["-c", "core.fsmonitor=false"];

/// Set after the inherited environment is cleared, so nothing can prompt or
/// page a read nobody is watching.
const FORCED_ENVIRONMENT: &[(&str, &str)] = &[
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_PAGER", "cat"),
];

/// Whether an inherited variable stays out of git's environment.
fn is_cleared(name: &OsString) -> bool {
    let name = name.to_string_lossy();
    name.starts_with("GIT_") || name == "SSH_ASKPASS"
}

/// How long one read may take, and how much one of its commands may print.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Budget {
    deadline: Instant,
    output_limit: usize,
}

impl Budget {
    /// A read that starts now and may take `timeout` in total.
    #[must_use]
    pub fn new(timeout: Duration, output_limit: usize) -> Self {
        Self::until(Instant::now() + timeout, output_limit)
    }

    /// A read that must finish by `deadline`.
    #[must_use]
    pub fn until(deadline: Instant, output_limit: usize) -> Self {
        Self {
            deadline,
            output_limit,
        }
    }

    #[must_use]
    pub fn deadline(self) -> Instant {
        self.deadline
    }

    pub fn output_limit(self) -> usize {
        self.output_limit
    }
}

/// Why a command did not produce an answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReadFailure {
    /// git is not installed, or not on `PATH`.
    ReaderMissing,
    /// Windows refuses to run git ([`CommandFailure::Blocked`]).
    ReaderBlocked,
    /// The read's deadline passed before or during this command.
    TimedOut,
    /// The command printed more than the budget allows.
    OutputTooLarge,
    /// git could not be launched or supervised.
    ReaderFailed,
    /// The directory is in no repository ([`GitReader::root`]).
    NotVersioned,
    /// The directory is not there, or is not an absolute path
    /// ([`GitReader::root`]).
    DirectoryMissing,
    /// git ran and refused. `stderr` is git's own text; a caller that must
    /// not repeat a repository's words drops it.
    Exited { code: Option<i32>, stderr: String },
}

impl From<CommandFailure> for ReadFailure {
    fn from(failure: CommandFailure) -> Self {
        match failure {
            CommandFailure::ProgramNotFound => Self::ReaderMissing,
            CommandFailure::Blocked => Self::ReaderBlocked,
            CommandFailure::Timeout(_) => Self::TimedOut,
            CommandFailure::OutputLimit => Self::OutputTooLarge,
            _ => Self::ReaderFailed,
        }
    }
}

impl ReadFailure {
    /// A stable name for the reader's own refusals, which a caller says in its
    /// own words. `None` for git's refusal: those words are git's.
    #[must_use]
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::ReaderMissing => Some("reader_missing"),
            Self::ReaderBlocked => Some("reader_blocked"),
            Self::TimedOut => Some("timed_out"),
            Self::OutputTooLarge => Some("output_too_large"),
            Self::ReaderFailed => Some("reader_failed"),
            Self::NotVersioned => Some("not_versioned"),
            Self::DirectoryMissing => Some("directory_missing"),
            Self::Exited { .. } => None,
        }
    }

    /// git's fatal exit (128): not a repository, a directory it cannot
    /// enter, an unknown revision. Which one it is depends on the command
    /// that asked.
    #[must_use]
    pub fn is_fatal(&self) -> bool {
        matches!(
            self,
            Self::Exited {
                code: Some(128),
                ..
            }
        )
    }
}

/// The reader's own refusals print as `git_read:<code>`, a token the
/// desktop's screens translate (`testdata/git-read-failures-v1.json` holds the
/// set both sides agree on); git's refusals print git's own words.
impl fmt::Display for ReadFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(code) = self.code() {
            return write!(formatter, "git_read:{code}");
        }
        match self {
            Self::Exited { stderr, .. } if !stderr.trim().is_empty() => formatter.write_str(stderr),
            Self::Exited {
                code: Some(code), ..
            } => write!(formatter, "git exited with status {code}"),
            _ => formatter.write_str("git was stopped"),
        }
    }
}

impl std::error::Error for ReadFailure {}

/// What a non-zero exit means for one argv.
///
/// `diff --no-index` and push porcelain need the second value, and it is chosen by name
/// rather than inferred: relaxing the rule for every shape would turn a failed
/// read into an empty patch, which draws as a file that did not change.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Exits {
    Strict,
    DifferencesAreAnswers,
}

/// Runs git, hardened and bounded, in one directory.
#[derive(Clone, Debug)]
pub struct GitReader {
    directory: PathBuf,
    budget: Budget,
    index_file: Option<PathBuf>,
    /// Whether this repository asks for git's own fsmonitor daemon, read once
    /// per reader.
    builtin_fsmonitor: OnceLock<bool>,
}

impl GitReader {
    #[must_use]
    pub fn new(directory: impl Into<PathBuf>, budget: Budget) -> Self {
        Self {
            directory: directory.into(),
            budget,
            index_file: None,
            builtin_fsmonitor: OnceLock::new(),
        }
    }

    /// The same reader at the repository root, which every path in a `--raw`
    /// answer is relative to. A directory that is not there, or that is in no
    /// repository, is a refusal of its own rather than git's words.
    pub fn root(&self) -> Result<Self, ReadFailure> {
        if !self.directory.is_absolute() || !self.directory.is_dir() {
            return Err(ReadFailure::DirectoryMissing);
        }
        // rev-parse never consults fsmonitor, so it is asked with the hook off
        // instead of spending a probe on it.
        let root = match self.spawn(
            NO_FSMONITOR_HOOK,
            &["rev-parse", "--show-toplevel"],
            Exits::Strict,
            None,
        ) {
            Ok(output) => output,
            Err(failure) if failure.is_fatal() => return Err(ReadFailure::NotVersioned),
            Err(failure) => return Err(failure),
        };
        let root = root.trim_end_matches(['\r', '\n']);
        if root.is_empty() {
            return Err(ReadFailure::NotVersioned);
        }
        Ok(Self {
            directory: PathBuf::from(root),
            budget: self.budget,
            index_file: None,
            // The same repository, so the same configuration.
            builtin_fsmonitor: self.builtin_fsmonitor.clone(),
        })
    }

    /// The same reader, reading through a private index instead of the
    /// repository's own.
    #[must_use]
    pub fn with_index_file(&self, index_file: impl Into<PathBuf>) -> Self {
        Self {
            index_file: Some(index_file.into()),
            ..self.clone()
        }
    }

    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    #[must_use]
    pub fn budget(&self) -> Budget {
        self.budget
    }

    /// Run `git <arguments>`; anything but exit 0 is a failure.
    pub fn read(&self, arguments: &[&str]) -> Result<String, ReadFailure> {
        self.run(arguments, Exits::Strict)
    }

    /// Run a comparison that exits 1 for "they differ", which is every call
    /// that has anything to report (`diff --no-index`).
    pub fn read_differences(&self, arguments: &[&str]) -> Result<String, ReadFailure> {
        self.run(arguments, Exits::DifferencesAreAnswers)
    }

    fn run(&self, arguments: &[&str], exits: Exits) -> Result<String, ReadFailure> {
        let fsmonitor: &[&str] = if self.uses_builtin_fsmonitor() {
            &[]
        } else {
            NO_FSMONITOR_HOOK
        };
        self.spawn(fsmonitor, arguments, exits, None)
    }

    /// `core.fsmonitor` as a boolean `true` names git's own daemon; any other
    /// value (a path) names a hook command. `git config` itself never consults
    /// fsmonitor, so asking runs nothing. Anything but a clear `true` —
    /// unset, false, a path, a failed read — keeps the hook off.
    fn uses_builtin_fsmonitor(&self) -> bool {
        *self.builtin_fsmonitor.get_or_init(|| {
            matches!(
                self.spawn(
                    &[],
                    &["config", "--type=bool", "--get", "core.fsmonitor"],
                    Exits::Strict,
                    None,
                ),
                Ok(value) if value.trim() == "true"
            )
        })
    }

    /// The dry run reports every ref even if a different ref was refused.
    /// All other commands must succeed. Never copy stderr into a push review.
    pub(crate) fn push_read(&self, args: &[&str], input: Option<&str>) -> Option<String> {
        let exits = if args.contains(&"--dry-run") {
            Exits::DifferencesAreAnswers
        } else {
            Exits::Strict
        };
        self.spawn(NO_FSMONITOR_HOOK, args, exits, input).ok()
    }

    fn spawn(
        &self,
        settings: &[&str],
        arguments: &[&str],
        exits: Exits,
        input: Option<&str>,
    ) -> Result<String, ReadFailure> {
        let remaining = self
            .budget
            .deadline
            .saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(ReadFailure::TimedOut);
        }
        let mut command = CommandSpec::new(READER);
        command
            .arg("-C")
            .arg(&self.directory)
            .args(HARDENING)
            .args(settings)
            .args(arguments)
            .clear_env()
            .capture_stderr(true)
            .on_output_limit(OutputLimitAction::TerminateProcessTree);
        for (name, value) in hebbian_bounded_process::person_launch::environment()
            .filter(|(name, _)| !is_cleared(name))
        {
            command.env(name, value);
        }
        for (name, value) in FORCED_ENVIRONMENT {
            command.env(name, value);
        }
        if let Some(input) = input {
            command.input(input.as_bytes());
        }
        // A push review probes local tips before deciding whether to fetch.
        // Otherwise a partial clone can fetch each missing tip in cat-file.
        if arguments.first() == Some(&"cat-file") {
            command.env("GIT_NO_LAZY_FETCH", "1");
        }
        if arguments.contains(&"--dry-run") || arguments == ["remote", "-v"] {
            command.env("LC_ALL", "C");
        }
        if let Some(index_file) = &self.index_file {
            command.env("GIT_INDEX_FILE", index_file);
        }

        let output =
            run(&command, remaining, self.budget.output_limit).map_err(ReadFailure::from)?;
        let code = output.status.code();
        if code == Some(0) || (exits == Exits::DifferencesAreAnswers && code == Some(1)) {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        Err(ReadFailure::Exited {
            code,
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Budget, CommandFailure, GitReader, ReadFailure};
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    fn budget() -> Budget {
        Budget::new(Duration::from_secs(30), 1024 * 1024)
    }

    /// The fixture's own git. Deliberately *not* the hardened one: a fixture
    /// that cannot set `core.fsmonitor` could not test that it is ignored.
    fn fixture_git(repository: &Path, arguments: &[&str]) {
        let status = Command::new("git")
            .current_dir(repository)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("the fixture needs git");
        assert!(status.success(), "fixture git {arguments:?} failed");
    }

    fn repository() -> (tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().expect("temp dir");
        let repository = dunce::canonicalize(root.path()).expect("canonical");
        fixture_git(&repository, &["init", "--initial-branch=main"]);
        fixture_git(
            &repository,
            &["config", "user.email", "reader@example.invalid"],
        );
        fixture_git(&repository, &["config", "user.name", "reader"]);
        std::fs::write(repository.join("kept.txt"), "one\n").expect("write");
        fixture_git(&repository, &["add", "."]);
        fixture_git(&repository, &["commit", "-m", "first"]);
        (root, repository)
    }

    /// The frontend translates these tokens; the shared table is what keeps
    /// the two sides naming the same set.
    #[test]
    fn the_readers_own_refusals_print_as_the_shared_tokens() {
        let table: serde_json::Value =
            serde_json::from_str(include_str!("../testdata/git-read-failures-v1.json"))
                .expect("table");
        let prefix = table["prefix"].as_str().expect("prefix");
        let expected: Vec<String> = table["codes"]
            .as_array()
            .expect("codes")
            .iter()
            .map(|code| format!("{prefix}{}", code.as_str().expect("code")))
            .collect();
        let printed: Vec<String> = [
            ReadFailure::ReaderMissing,
            ReadFailure::ReaderBlocked,
            ReadFailure::TimedOut,
            ReadFailure::OutputTooLarge,
            ReadFailure::ReaderFailed,
            ReadFailure::NotVersioned,
            ReadFailure::DirectoryMissing,
        ]
        .iter()
        .map(ToString::to_string)
        .collect();

        assert_eq!(printed, expected);
        assert_eq!(
            ReadFailure::from(CommandFailure::Blocked),
            ReadFailure::ReaderBlocked
        );
        let git_refusal = ReadFailure::Exited {
            code: Some(128),
            stderr: "fatal: not a git repository\n".to_string(),
        };
        assert_eq!(git_refusal.code(), None);
        assert_eq!(git_refusal.to_string(), "fatal: not a git repository\n");
    }

    #[test]
    fn a_read_answers_with_what_git_printed() {
        let (_root, repository) = repository();

        let answer = GitReader::new(&repository, budget())
            .read(&["ls-files"])
            .expect("read");

        assert_eq!(answer, "kept.txt\n");
    }

    /// **The sentinel.** A repository can name a program in its own config and
    /// have a mere read run it. Asserting the argv would only prove what this
    /// module intends; this proves what git actually did.
    #[cfg(unix)]
    #[test]
    fn a_repository_cannot_make_a_read_run_its_own_program() {
        use std::os::unix::fs::PermissionsExt as _;

        let (_root, repository) = repository();
        let sentinel = repository.join("fsmonitor-ran");
        let hook = repository.join("hook.sh");
        std::fs::write(
            &hook,
            format!("#!/bin/sh\ntouch {}\nexit 1\n", sentinel.display()),
        )
        .expect("write hook");
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        fixture_git(
            &repository,
            &["config", "core.fsmonitor", hook.to_str().expect("utf8")],
        );
        std::fs::write(repository.join("kept.txt"), "one\ntwo\n").expect("write");

        let git = GitReader::new(&repository, budget());
        git.read(&["status", "--porcelain=v2"]).expect("status");
        git.read(&["diff", "--no-ext-diff", "HEAD"]).expect("diff");

        assert!(
            !sentinel.exists(),
            "the repository's own program ran during a read"
        );
    }

    /// The fsmonitor setting a read actually runs with, per what the repository
    /// configured: git's own daemon (`true`) stays, a hook command is turned
    /// off, and nothing configured stays off.
    #[test]
    fn only_gits_own_fsmonitor_daemon_survives_the_hardening() {
        for (configured, effective) in [
            (Some("true"), "true"),
            (Some("/usr/local/bin/watchman-hook"), "false"),
            (Some("false"), "false"),
            (None, "false"),
        ] {
            let (_root, repository) = repository();
            if let Some(value) = configured {
                fixture_git(&repository, &["config", "core.fsmonitor", value]);
            }

            let seen = GitReader::new(&repository, budget())
                .read(&["config", "--get", "core.fsmonitor"])
                .expect("the setting the read ran with");

            assert_eq!(seen.trim(), effective, "configured {configured:?}");
        }
    }

    /// A configured external diff never runs: with `--no-ext-diff` git uses its
    /// own, and without it the read refuses rather than running the program.
    #[cfg(unix)]
    #[test]
    fn a_configured_external_diff_never_runs() {
        use std::os::unix::fs::PermissionsExt as _;

        let (root, repository) = repository();
        let sentinel = root.path().join("external-diff-ran");
        let program = root.path().join("external.sh");
        std::fs::write(
            &program,
            format!("#!/bin/sh\ntouch {}\n", sentinel.display()),
        )
        .expect("write");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        fixture_git(
            &repository,
            &["config", "diff.external", program.to_str().expect("utf8")],
        );
        std::fs::write(repository.join("kept.txt"), "one\ntwo\n").expect("write");
        let git = GitReader::new(&repository, budget());

        let patch = git
            .read(&["diff", "--no-ext-diff", "HEAD"])
            .expect("git's own diff");
        let forgot = git.read(&["diff", "HEAD"]);

        assert!(patch.contains("+two"), "{patch}");
        assert!(forgot.is_err(), "a patch without --no-ext-diff must refuse");
        assert!(!sentinel.exists(), "the configured external diff ran");
    }

    /// git's own refusal keeps its words, and 128 says it was fatal.
    #[test]
    fn a_directory_that_is_not_a_repository_is_a_fatal_exit() {
        let root = tempfile::tempdir().expect("temp dir");

        let failure = GitReader::new(root.path(), budget())
            .read(&["rev-parse", "--show-toplevel"])
            .expect_err("not a repository");

        assert!(failure.is_fatal(), "{failure:?}");
        assert!(
            failure.to_string().contains("not a git repository"),
            "{failure}"
        );
    }

    /// The root of a repository, from anywhere inside it; a directory in no
    /// repository, or not there at all, is named rather than left to git's
    /// words.
    #[test]
    fn the_root_is_found_from_a_subdirectory_and_refusals_are_named() {
        let (root, repository) = repository();
        let nested = repository.join("nested/deep");
        std::fs::create_dir_all(&nested).expect("mkdir");
        let elsewhere = tempfile::tempdir().expect("temp dir");
        let plain = elsewhere.path();

        let found = GitReader::new(&nested, budget()).root().expect("root");

        assert_eq!(found.directory(), repository);
        assert_eq!(found.read(&["ls-files"]).expect("read"), "kept.txt\n");
        assert_eq!(
            GitReader::new(plain, budget()).root().map(|_| ()),
            Err(ReadFailure::NotVersioned)
        );
        assert_eq!(
            GitReader::new(root.path().join("gone"), budget())
                .root()
                .map(|_| ()),
            Err(ReadFailure::DirectoryMissing)
        );
        assert_eq!(
            GitReader::new("relative/path", budget()).root().map(|_| ()),
            Err(ReadFailure::DirectoryMissing)
        );
    }

    /// A directory that does not exist is git's refusal too, not a missing git.
    #[test]
    fn a_directory_that_does_not_exist_is_not_a_missing_reader() {
        let root = tempfile::tempdir().expect("temp dir");

        let failure = GitReader::new(root.path().join("gone"), budget())
            .read(&["rev-parse", "--show-toplevel"])
            .expect_err("no such directory");

        assert!(failure.is_fatal(), "{failure:?}");
    }

    #[test]
    fn a_spent_budget_runs_nothing() {
        let (_root, repository) = repository();
        let spent = Budget::new(Duration::ZERO, 1024);

        assert_eq!(
            GitReader::new(&repository, spent).read(&["ls-files"]),
            Err(ReadFailure::TimedOut)
        );
    }

    #[test]
    fn an_answer_over_the_ceiling_is_refused_rather_than_cut() {
        let (_root, repository) = repository();
        let tiny = Budget::new(Duration::from_secs(30), 4);

        assert_eq!(
            GitReader::new(&repository, tiny).read(&["ls-files"]),
            Err(ReadFailure::OutputTooLarge)
        );
    }

    /// `diff --no-index` exits 1 for "they differ". Only the reader asked for
    /// that shape treats it as an answer.
    #[test]
    fn differences_are_answers_only_where_asked() {
        let (_root, repository) = repository();
        std::fs::write(repository.join("other.txt"), "two\n").expect("write");
        let git = GitReader::new(&repository, budget());
        let arguments = [
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-index",
            "--",
            "kept.txt",
            "other.txt",
        ];

        let patch = git.read_differences(&arguments).expect("differences");
        let strict = git.read(&arguments).expect_err("strict");

        assert!(patch.contains("+two"), "{patch}");
        assert!(matches!(strict, ReadFailure::Exited { code: Some(1), .. }));
    }

    /// A private index is what the read sees; the repository's own is not
    /// consulted.
    #[test]
    fn a_private_index_replaces_the_repositorys_own() {
        let (root, repository) = repository();
        let private = root.path().join("private-index");
        let git = GitReader::new(&repository, budget());

        let listed = git
            .with_index_file(&private)
            .read(&["ls-files"])
            .expect("read");

        assert_eq!(listed, "", "a missing private index lists nothing");
        assert_eq!(git.read(&["ls-files"]).expect("read"), "kept.txt\n");
    }
}
