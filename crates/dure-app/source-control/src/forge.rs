//! The one way Dure asks the code host, through `gh`.
//!
//! Two programs ask GitHub about a branch: the desktop
//! (`src-tauri/src/forge.rs`) for its own worktrees and the phone it serves,
//! and `hmux mobile-gateway` (`hmux/crates/hmux-cli/src/source_control.rs`)
//! on a server. What they must agree on lives here once:
//!
//! - the environment that keeps `gh` from prompting or paging;
//! - which branch names may become argv;
//! - how `gh` runs: bounded, its process tree owned;
//! - how its refusals become a closed set of reasons;
//! - the review read both of them ask;
//! - the batched pull request read the backend's observer asks
//!   ([`HeadPullRequestQuery`]).
//!
//! Each caller keeps its own [`Budget`] and its own answer type, and decides
//! how a [`ForgeUnavailable`] reaches a person.
//!
//! # Why `gh` and not an API client
//!
//! `gh` already stores, refreshes and scopes the person's credentials. When it
//! is not signed in, that is its own reason rather than a 401 this code would
//! have to interpret. The observer resolves a token for each request through
//! `gh`, passes it only in that child's environment, and never caches it.

use std::ffi::OsStr;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hebbian_bounded_process::{CommandFailure, CommandOutput, CommandSpec, OutputLimitAction};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::Budget;

mod head_pull_requests;
mod host;

pub fn github_repository(origin: &str) -> Option<&str> {
    let name = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|prefix| origin.strip_prefix(prefix))?
    .trim_end_matches('/');
    let name = name.strip_suffix(".git").unwrap_or(name);
    valid_github_name(name).then_some(name)
}

pub fn valid_github_name(name: &str) -> bool {
    let Some((owner, repo)) = name.split_once('/') else {
        return false;
    };
    [owner, repo].into_iter().all(|s| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    })
}

/// The repository endpoint answers both a push review and a cloud launch.
pub fn repository_arguments(path: &str) -> [&str; 6] {
    [
        "api",
        "--hostname",
        "github.com",
        path,
        "--jq",
        "[.visibility, .permissions.push] | @tsv",
    ]
}

pub use host::repository_host;

pub use head_pull_requests::{
    ForgeRateLimit, HeadPullRequest, HeadPullRequestChecks, HeadPullRequestEvent,
    HeadPullRequestQuery, HeadPullRequestTimeline, HeadPullRequests, HeadReview, HeadReviews,
    HeadRevision, MAX_HEAD_BRANCHES,
};

/// Variables every `gh` Dure runs gets, so a prompt can never park a request
/// nobody is watching. `gh` does not page or colour output that is not a
/// terminal, but a person's own `GH_PAGER` or `core.pager` could still name a
/// pager. The last entry keeps credential prompts from grabbing a terminal
/// when `gh` shells out to git.
pub const NON_INTERACTIVE_ENVIRONMENT: [(&str, &str); 7] = [
    ("GH_PROMPT_DISABLED", "1"),
    ("GH_NO_UPDATE_NOTIFIER", "1"),
    ("GH_PAGER", "cat"),
    ("PAGER", "cat"),
    ("NO_COLOR", "1"),
    ("CLICOLOR", "0"),
    ("GIT_TERMINAL_PROMPT", "0"),
];

/// The longest branch name handed to `gh`. A name longer than this is not a
/// name anybody typed.
pub const MAX_BRANCH_BYTES: usize = 256;

/// Whether a branch name may be handed to `gh` as an argument.
///
/// `CommandSpec` already rules out shell injection, because nothing is ever
/// split by a shell. What it does not rule out is option injection: a ref
/// really can be called `-oops` (`git update-ref refs/heads/-oops` makes one,
/// and a clone carries it), and `gh pr list --head -oops` reads that as a
/// flag.
#[must_use]
pub fn is_argv_safe_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= MAX_BRANCH_BYTES
        && !branch.starts_with('-')
        && !branch.contains(|character: char| character.is_control())
}

/// Why the host could not be asked.
///
/// A closed set, because screens branch on it: "sign in", "install it" and
/// "this is not a GitHub repository" send somebody to three different places,
/// and none of them is "try again". Nothing from the host's own text travels.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ForgeUnavailable {
    /// `gh` is not on this computer.
    ReaderMissing,
    /// It is there and nobody is signed in.
    NotAuthenticated,
    /// The directory has no GitHub remote `gh` can name, or the branch is not
    /// one this module hands to another program.
    NotHosted,
    TimedOut,
    Failed,
}

impl ForgeUnavailable {
    /// The reason as it travels: the same token the serialized form carries.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReaderMissing => "reader_missing",
            Self::NotAuthenticated => "not_authenticated",
            Self::NotHosted => "not_hosted",
            Self::TimedOut => "timed_out",
            Self::Failed => "failed",
        }
    }
}

/// Why one `gh` run gave no answer.
///
/// A screen shows a [`ForgeUnavailable`]. A caller that schedules its own
/// requests also needs to know that the host refused because the person's
/// rate limit is spent, so it waits for the reset instead of asking again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ForgeRefusal {
    Unavailable(ForgeUnavailable),
    RateLimited,
}

impl ForgeRefusal {
    /// The reason a screen shows. Today's screens have no sentence for a
    /// rate limit, so it reads as [`ForgeUnavailable::Failed`] there.
    #[must_use]
    pub fn reason(self) -> ForgeUnavailable {
        match self {
            Self::Unavailable(reason) => reason,
            Self::RateLimited => ForgeUnavailable::Failed,
        }
    }
}

impl From<ForgeUnavailable> for ForgeRefusal {
    fn from(reason: ForgeUnavailable) -> Self {
        Self::Unavailable(reason)
    }
}

/// The `gh` a caller runs: the one on `PATH`, or a stand-in at a known path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Forge {
    program: PathBuf,
    background: bool,
}

impl Forge {
    /// The `gh` on this process's `PATH`.
    #[must_use]
    pub fn on_path() -> Self {
        Self::at("gh")
    }

    /// The program at `program`, which must answer as `gh` does.
    #[must_use]
    pub fn at(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            background: false,
        }
    }

    /// This `gh`, started at background priority, for reads nobody waits on.
    #[must_use]
    pub fn in_background(self) -> Self {
        Self {
            background: true,
            ..self
        }
    }

    /// Run `gh` with `arguments` in `directory` and return what it printed.
    ///
    /// The whole run fits in `budget`: a deadline that has passed refuses
    /// before anything starts, and output over the budget's ceiling ends `gh`
    /// and everything it started.
    pub fn run<S: AsRef<OsStr>>(
        &self,
        directory: &Path,
        arguments: &[S],
        budget: Budget,
    ) -> Result<String, ForgeRefusal> {
        let remaining = remaining(budget)?;
        let output = hebbian_bounded_process::run(
            &self.command(directory, arguments),
            remaining,
            budget.output_limit(),
        )
        .map_err(unavailable)?;
        answer(&output)
    }

    /// [`Forge::run`] on the caller's async timer. Dropping the future ends
    /// `gh` and everything it started.
    pub async fn run_async<S, Sleep, Slept>(
        &self,
        directory: &Path,
        arguments: &[S],
        budget: Budget,
        sleep: Sleep,
    ) -> Result<String, ForgeRefusal>
    where
        S: AsRef<OsStr>,
        Sleep: FnMut(Duration) -> Slept,
        Slept: Future<Output = ()>,
    {
        let remaining = remaining(budget)?;
        let command = self.command(directory, arguments);
        let output =
            hebbian_bounded_process::run_async(&command, remaining, budget.output_limit(), sleep)
                .await
                .map_err(unavailable)?;
        answer(&output)
    }

    /// The newest review whose head is `branch`, as rows of `fields`.
    ///
    /// `pr list` answers an empty array for "no review", where `pr view`
    /// exits non-zero. Telling "none" from "could not ask" is the point of
    /// every screen that reads this, so this is the shape asked for. A branch
    /// [`is_argv_safe_branch`] refuses is [`ForgeUnavailable::NotHosted`],
    /// and nothing runs.
    pub fn read_review<T: DeserializeOwned>(
        &self,
        directory: &Path,
        branch: &str,
        fields: &str,
        budget: Budget,
    ) -> Result<Option<T>, ForgeUnavailable> {
        if !is_argv_safe_branch(branch) {
            return Err(ForgeUnavailable::NotHosted);
        }
        let output = self
            .run(
                directory,
                &[
                    "pr", "list", "--head", branch, "--state", "all", "--limit", "1", "--json",
                    fields,
                ],
                budget,
            )
            .map_err(ForgeRefusal::reason)?;
        let rows: Vec<T> = serde_json::from_str(&output).map_err(|_| ForgeUnavailable::Failed)?;
        Ok(rows.into_iter().next())
    }

    fn command<S: AsRef<OsStr>>(&self, directory: &Path, arguments: &[S]) -> CommandSpec {
        let mut command = CommandSpec::new(&self.program);
        if let Some((key, path)) = hebbian_bounded_process::person_launch::path_override() {
            command.env(key, path);
        }
        command
            .current_dir(directory)
            .args(arguments)
            .capture_stderr(true)
            .background_priority(self.background)
            .on_output_limit(OutputLimitAction::TerminateProcessTree);
        for (name, value) in NON_INTERACTIVE_ENVIRONMENT {
            command.env(name, value);
        }
        command
    }
}

fn remaining(budget: Budget) -> Result<Duration, ForgeRefusal> {
    let remaining = budget.deadline().saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(ForgeUnavailable::TimedOut.into());
    }
    Ok(remaining)
}

fn unavailable(failure: CommandFailure) -> ForgeRefusal {
    match failure {
        CommandFailure::ProgramNotFound => ForgeUnavailable::ReaderMissing,
        CommandFailure::Timeout(_) => ForgeUnavailable::TimedOut,
        _ => ForgeUnavailable::Failed,
    }
    .into()
}

fn answer(output: &CommandOutput) -> Result<String, ForgeRefusal> {
    if output.exceeded_limit {
        return Err(ForgeUnavailable::Failed.into());
    }
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    Err(refusal(&output.stderr))
}

/// What a non-zero exit means. `gh` gives one exit code for all of these, and
/// the difference is exactly what the person needs: wait for the rate limit,
/// sign in, or this is not a hosted repository. The host's text is read only
/// to tell them apart.
fn refusal(stderr: &[u8]) -> ForgeRefusal {
    let stderr = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if stderr.contains("rate limit") {
        return ForgeRefusal::RateLimited;
    }
    if stderr.contains("not logged into") || stderr.contains("authentication") {
        return ForgeUnavailable::NotAuthenticated.into();
    }
    if stderr.contains("could not determine") || stderr.contains("no git remote") {
        return ForgeUnavailable::NotHosted.into();
    }
    ForgeUnavailable::Failed.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A branch really can be called `-x`, and `gh pr list --head -x` reads
    /// that as a flag. `CommandSpec` stops a shell from splitting it; it does
    /// not stop the receiving program from parsing it.
    #[test]
    fn a_branch_name_that_looks_like_a_flag_never_becomes_argv() {
        assert!(is_argv_safe_branch("fix/payment-retry"));
        assert!(is_argv_safe_branch(&"x".repeat(MAX_BRANCH_BYTES)));
        assert!(!is_argv_safe_branch("-oops"));
        assert!(!is_argv_safe_branch("--version"));
        assert!(!is_argv_safe_branch(""));
        assert!(!is_argv_safe_branch("has\nnewline"));
        assert!(!is_argv_safe_branch(&"x".repeat(MAX_BRANCH_BYTES + 1)));
    }

    #[test]
    fn a_refusal_is_told_apart_only_by_what_sends_someone_elsewhere() {
        for (stderr, reason) in [
            (
                "You are not logged into any GitHub hosts. To log in, run: gh auth login",
                ForgeUnavailable::NotAuthenticated,
            ),
            (
                "HTTP 401: Bad credentials\nauthentication required",
                ForgeUnavailable::NotAuthenticated,
            ),
            ("could not determine base repo", ForgeUnavailable::NotHosted),
            ("no git remotes found", ForgeUnavailable::NotHosted),
            ("HTTP 502: Bad Gateway", ForgeUnavailable::Failed),
            ("", ForgeUnavailable::Failed),
        ] {
            assert_eq!(refusal(stderr.as_bytes()), reason.into(), "{stderr:?}");
        }
        for stderr in [
            "GraphQL: API rate limit exceeded for user ID 1.",
            "gh: API rate limit exceeded for user ID 1. (HTTP 403)",
            "You have exceeded a secondary rate limit. Please wait a few minutes.",
        ] {
            assert_eq!(
                refusal(stderr.as_bytes()),
                ForgeRefusal::RateLimited,
                "{stderr:?}"
            );
        }
        // A screen has no sentence for a rate limit.
        assert_eq!(ForgeRefusal::RateLimited.reason(), ForgeUnavailable::Failed);
    }

    /// The serialized reasons are what screens and the phone branch on.
    #[test]
    fn reasons_travel_as_the_tokens_screens_branch_on() {
        for reason in [
            ForgeUnavailable::ReaderMissing,
            ForgeUnavailable::NotAuthenticated,
            ForgeUnavailable::NotHosted,
            ForgeUnavailable::TimedOut,
            ForgeUnavailable::Failed,
        ] {
            assert_eq!(
                serde_json::to_value(reason).unwrap(),
                serde_json::Value::from(reason.as_str())
            );
        }
    }

    #[test]
    fn a_missing_program_is_its_own_reason() {
        let directory = tempfile::tempdir().unwrap();
        let forge = Forge::at(directory.path().join("no-such-gh"));

        assert_eq!(
            forge.run(directory.path(), &["pr", "list"], budget()),
            Err(ForgeUnavailable::ReaderMissing.into())
        );
    }

    #[test]
    fn a_spent_budget_refuses_before_anything_runs() {
        let directory = tempfile::tempdir().unwrap();
        let forge = Forge::at(directory.path().join("no-such-gh"));
        let spent = Budget::until(Instant::now(), 1024);

        // A program that does not exist would answer `ReaderMissing` had it
        // been started.
        assert_eq!(
            forge.run(directory.path(), &["pr", "list"], spent),
            Err(ForgeUnavailable::TimedOut.into())
        );
    }

    #[test]
    fn a_review_on_a_branch_that_could_be_a_flag_runs_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let forge = Forge::at(directory.path().join("no-such-gh"));

        assert_eq!(
            forge.read_review::<serde_json::Value>(directory.path(), "-x", "number", budget()),
            Err(ForgeUnavailable::NotHosted)
        );
    }

    #[cfg(unix)]
    mod stand_in {
        use super::*;

        /// A stand-in `gh`.
        fn stand_in(directory: &Path, script: &str) -> Forge {
            let path = directory.join("gh");
            crate::fixture_executable::write_fixture_executable(
                &path,
                format!("#!/bin/sh\n{script}\n"),
            );
            Forge::at(path)
        }

        #[test]
        fn gh_runs_in_the_directory_without_prompts_and_its_answer_returns() {
            let directory = tempfile::tempdir().unwrap();
            let forge = stand_in(
                directory.path(),
                r#"printf '%s|%s|%s|%s|' "$PWD" "$GH_PROMPT_DISABLED" "$GIT_TERMINAL_PROMPT" "$GH_PAGER"; printf '%s,' "$@""#,
            );
            let canonical = directory.path().canonicalize().unwrap();

            assert_eq!(
                forge.run(&canonical, &["pr", "list", "--head", "main"], budget()),
                Ok(format!(
                    "{}|1|0|cat|pr,list,--head,main,",
                    canonical.display()
                ))
            );
        }

        #[test]
        fn a_signed_out_gh_is_not_authenticated() {
            let directory = tempfile::tempdir().unwrap();
            let forge = stand_in(
                directory.path(),
                "echo 'You are not logged into any GitHub hosts.' >&2; exit 4",
            );

            assert_eq!(
                forge.run(directory.path(), &["pr", "list"], budget()),
                Err(ForgeUnavailable::NotAuthenticated.into())
            );
        }

        #[test]
        fn a_gh_that_outlives_its_budget_times_out() {
            let directory = tempfile::tempdir().unwrap();
            let forge = stand_in(directory.path(), "sleep 10");

            assert_eq!(
                forge.run(
                    directory.path(),
                    &["pr", "list"],
                    Budget::new(Duration::from_millis(300), 1024)
                ),
                Err(ForgeUnavailable::TimedOut.into())
            );
        }

        /// An answer bigger than a pipe's buffer still arrives whole, and one
        /// over the ceiling is a failure rather than a cut answer.
        #[test]
        fn a_large_answer_arrives_and_one_over_the_ceiling_fails() {
            let directory = tempfile::tempdir().unwrap();
            let forge = stand_in(directory.path(), "head -c 400000 /dev/zero | tr '\\0' x");

            assert_eq!(
                forge
                    .run(
                        directory.path(),
                        &["api"],
                        Budget::new(Duration::from_secs(20), 1024 * 1024)
                    )
                    .map(|answer| answer.len()),
                Ok(400_000)
            );
            assert_eq!(
                forge.run(
                    directory.path(),
                    &["api"],
                    Budget::new(Duration::from_secs(20), 1024)
                ),
                Err(ForgeUnavailable::Failed.into())
            );
        }

        /// A background `gh` runs at nice 19; a foreground one keeps the
        /// caller's priority.
        #[test]
        fn a_background_gh_runs_lowered() {
            let directory = tempfile::tempdir().unwrap();
            let forge = stand_in(
                directory.path(),
                "if [ -r /proc/$$/stat ]; then cut -d ' ' -f 19 /proc/$$/stat; \
                 else ps -o nice= -p $$; fi",
            );
            let nice = |forge: &Forge| {
                forge
                    .run(directory.path(), &["api"], budget())
                    .unwrap()
                    .trim()
                    .parse::<i32>()
                    .unwrap()
            };

            assert_eq!(nice(&forge.clone().in_background()), 19);
            assert!(nice(&forge) < 19);
        }

        #[test]
        fn the_async_run_answers_as_the_blocking_one_does() {
            let directory = tempfile::tempdir().unwrap();
            let forge = stand_in(
                directory.path(),
                "echo 'GraphQL: API rate limit exceeded for user ID 1.' >&2; exit 1",
            );
            let sleep = |duration| async move { std::thread::sleep(duration) };

            assert_eq!(
                block_on(forge.run_async(directory.path(), &["api"], budget(), sleep)),
                Err(ForgeRefusal::RateLimited)
            );
            let forge = stand_in(directory.path(), "printf answered");
            assert_eq!(
                block_on(forge.run_async(directory.path(), &["api"], budget(), sleep)),
                Ok("answered".to_owned())
            );
        }

        /// Drives a future whose only waits are the runner's own sleeps.
        fn block_on<F: Future>(future: F) -> F::Output {
            use std::task::{Context, Poll, Waker};
            let mut future = std::pin::pin!(future);
            let mut context = Context::from_waker(Waker::noop());
            loop {
                if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
                    return output;
                }
            }
        }

        #[derive(Debug, Eq, PartialEq, serde::Deserialize)]
        struct Row {
            number: u64,
        }

        #[test]
        fn a_review_read_tells_one_from_none_from_unreadable() {
            let directory = tempfile::tempdir().unwrap();
            let forge = stand_in(
                directory.path(),
                r#"case "$4" in
                  open) echo '[{"number":12},{"number":9}]' ;;
                  none) echo '[]' ;;
                  *) echo 'not json' ;;
                esac"#,
            );

            assert_eq!(
                forge.read_review::<Row>(directory.path(), "open", "number", budget()),
                Ok(Some(Row { number: 12 }))
            );
            assert_eq!(
                forge.read_review::<Row>(directory.path(), "none", "number", budget()),
                Ok(None)
            );
            assert_eq!(
                forge.read_review::<Row>(directory.path(), "garbled", "number", budget()),
                Err(ForgeUnavailable::Failed)
            );
        }
    }

    fn budget() -> Budget {
        Budget::new(Duration::from_secs(20), 1024 * 1024)
    }
}
