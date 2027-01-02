use super::WorkspaceFailure;
pub(super) use dure_git_checkout::ExecutionAnchor as Anchor;
use hebbian_bounded_process::{CommandFailure, CommandOutput, CommandSpec, OutputLimitAction};
use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

const GIT_TIMEOUT: Duration = Duration::from_secs(20);
/// A fetch waits on the network and on how much the branch holds.
const GIT_FETCH_TIMEOUT: Duration = Duration::from_secs(60);
const GIT_TIMEOUT_FAILURE: &str = "workspace_git_timeout";
const MAX_GIT_OUTPUT_BYTES: usize = 1024 * 1024;

/// A question to Git that changes nothing. Each builds its own command, so
/// no write can be asked through `git_read`, and a receipt names it by
/// `name`, never by its arguments, which carry branch names and paths.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GitRead<'a> {
    /// The commit `object` names, through `rev-parse --verify --quiet`.
    Reference {
        object: &'a str,
    },
    WorktreeList,
}

impl<'a> GitRead<'a> {
    fn arguments(self) -> [&'a str; 4] {
        match self {
            Self::Reference { object } => ["rev-parse", "--verify", "--quiet", object],
            Self::WorktreeList => ["worktree", "list", "--porcelain", "-z"],
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Reference { .. } => "reference read",
            Self::WorktreeList => "worktree list",
        }
    }
}

/// Asks a read once more when its answer timed out. The slow attempt changed
/// nothing, and the caller checks the second answer as it checks any, so a
/// branch or owner that did change still stops it. A second timeout ends the
/// wait and names the read. Commands that write, such as `update-ref` or
/// `worktree add`, are not reads and are never repeated.
pub(super) async fn git_read(
    project_root: &Path,
    read: GitRead<'_>,
) -> Result<CommandOutput, WorkspaceFailure> {
    let arguments = read.arguments();
    match ask(project_root, &arguments).await {
        Err(failure) if failure.code == GIT_TIMEOUT_FAILURE => {}
        answered => return answered,
    }
    ask(project_root, &arguments).await.map_err(|failure| {
        if failure.code != GIT_TIMEOUT_FAILURE {
            return failure;
        }
        WorkspaceFailure::with_detail(
            GIT_TIMEOUT_FAILURE,
            &format!(
                "Git {} timed out twice, {} seconds each",
                read.name(),
                GIT_TIMEOUT.as_secs()
            ),
        )
    })
}

async fn ask(project_root: &Path, arguments: &[&str]) -> Result<CommandOutput, WorkspaceFailure> {
    #[cfg_attr(not(test), cfg(feature = "test-support"))]
    if slow_reads::times_out(arguments) {
        return Err(WorkspaceFailure::new(GIT_TIMEOUT_FAILURE));
    }
    git_output(project_root, arguments, None).await
}

pub async fn git_output<I, S>(
    project_root: &Path,
    arguments: I,
    stdin: Option<&[u8]>,
) -> Result<CommandOutput, WorkspaceFailure>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    git_output_bound(project_root, arguments, stdin, &[]).await
}

/// Read local evidence without asking a partial clone for missing objects.
pub async fn git_output_local<'a>(
    project_root: &Path,
    arguments: impl IntoIterator<Item = &'a str>,
) -> Result<CommandOutput, WorkspaceFailure> {
    run(project_root, arguments, None, &[], GIT_TIMEOUT, true).await
}

/// Fetches the named refs from `origin`. Nobody watches it, so neither Git nor
/// SSH asks for a password: a login they can't use by themselves fails.
pub(super) async fn git_fetch(
    project_root: &Path,
    refspec: &str,
    default: Option<&str>,
) -> Result<CommandOutput, WorkspaceFailure> {
    let arguments = [
        "-c",
        "core.askPass=true",
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--no-recurse-submodules",
        "origin",
        refspec,
    ];
    run(
        project_root,
        arguments.into_iter().chain(default),
        None,
        &[],
        GIT_FETCH_TIMEOUT,
        false,
    )
    .await
}

pub(super) async fn git_output_bound<I, S>(
    project_root: &Path,
    arguments: I,
    stdin: Option<&[u8]>,
    anchors: &[Anchor<'_>],
) -> Result<CommandOutput, WorkspaceFailure>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run(project_root, arguments, stdin, anchors, GIT_TIMEOUT, false).await
}

async fn run<I, S>(
    project_root: &Path,
    arguments: I,
    stdin: Option<&[u8]>,
    anchors: &[Anchor<'_>],
    timeout: Duration,
    no_lazy_fetch: bool,
) -> Result<CommandOutput, WorkspaceFailure>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut command = CommandSpec::new("git");
    command
        .arg("-C")
        .arg(project_root)
        .args(arguments)
        .clear_env()
        .capture_stderr(true)
        .on_output_limit(OutputLimitAction::TerminateProcessTree);
    for (key, value) in hebbian_bounded_process::person_launch::environment() {
        if !key.to_string_lossy().starts_with("GIT_") {
            command.env(key, value);
        }
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("LC_ALL", "C");
    if no_lazy_fetch {
        command.env("GIT_NO_LAZY_FETCH", "1");
        // Git before 2.45 doesn't know that variable: no way to a server is left to it.
        command.env("GIT_ALLOW_PROTOCOL", "none");
    }
    if let Some(payload) = stdin {
        command.input(payload);
    }
    #[cfg(test)]
    let timeout = checkout_limit::of(command.arguments()).unwrap_or(timeout);
    bound(&command, anchors, timeout).await.map_err(|cause| {
        WorkspaceFailure::new(match cause {
            Some(CommandFailure::Timeout(_)) => GIT_TIMEOUT_FAILURE,
            Some(CommandFailure::OutputLimit) => "workspace_git_output_limit",
            _ => "workspace_git_unavailable",
        })
    })
}

/// Runs `command` while `anchors` keep naming their folders; none is why it
/// failed when they no longer do.
#[cfg(unix)]
async fn bound(
    command: &CommandSpec,
    anchors: &[Anchor<'_>],
    timeout: Duration,
) -> Result<CommandOutput, Option<CommandFailure>> {
    use hebbian_bounded_process::{UnixBoundCommandFailure, run_unix_bound_command_async};
    run_unix_bound_command_async(
        command,
        anchors,
        None,
        timeout,
        MAX_GIT_OUTPUT_BYTES,
        tokio::time::sleep,
    )
    .await
    .map_err(|cause| match cause {
        UnixBoundCommandFailure::Command(cause) => Some(cause),
        _ => None,
    })
}

/// An anchor says that the lease is held; a Job ends what the command started.
#[cfg(windows)]
async fn bound(
    command: &CommandSpec,
    _anchors: &[Anchor<'_>],
    timeout: Duration,
) -> Result<CommandOutput, Option<CommandFailure>> {
    hebbian_bounded_process::run_async(command, timeout, MAX_GIT_OUTPUT_BYTES, tokio::time::sleep)
        .await
        .map_err(Some)
}

/// Lets a test give `git worktree add`, whose filters it makes hang, less than
/// [`GIT_TIMEOUT`]. Every other command keeps the product's time.
#[cfg(test)]
pub(crate) mod checkout_limit {
    use std::ffi::OsString;
    use std::time::Duration;

    tokio::task_local! {
        // Only the task a test runs in: other tests check out as usual.
        pub(crate) static LIMIT: Duration;
    }

    pub(super) fn of(arguments: &[OsString]) -> Option<Duration> {
        arguments
            .windows(2)
            .any(|pair| pair == ["worktree", "add"])
            .then(|| LIMIT.try_with(|limit| *limit).ok())
            .flatten()
    }
}

/// Lets a test make chosen reads time out at once, without a slow Git.
#[cfg_attr(not(test), cfg(feature = "test-support"))]
pub mod slow_reads {
    use std::future::Future;

    type TimesOut = Box<dyn Fn(&[&str]) -> bool + Send + Sync>;

    tokio::task_local! {
        // Only the task a test runs in: other tests ask Git as usual.
        static TIMES_OUT: TimesOut;
    }

    /// Runs `work` with each read whose arguments `times_out` picks failing as
    /// a timed-out read does. `times_out` runs before that attempt would have
    /// started Git, so it may also change the repository, as another writer
    /// might while a read waits.
    pub async fn with<T>(
        times_out: impl Fn(&[&str]) -> bool + Send + Sync + 'static,
        work: impl Future<Output = T>,
    ) -> T {
        TIMES_OUT.scope(Box::new(times_out), work).await
    }

    pub(super) fn times_out(arguments: &[&str]) -> bool {
        TIMES_OUT
            .try_with(|times_out| times_out(arguments))
            .unwrap_or(false)
    }
}
