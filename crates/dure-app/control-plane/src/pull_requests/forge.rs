//! Where the observer asks the code host: `gh` in production, a script in
//! tests.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::time::Duration;

use dure_source_control::Budget;
use dure_source_control::forge::{Forge, ForgeRefusal, HeadPullRequestQuery, HeadPullRequests};

/// How long one request may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// What one answer may print.
const MAX_ANSWER_BYTES: usize = 1024 * 1024;

pub(crate) type HeadPullRequestsFuture<'a> =
    Pin<Box<dyn Future<Output = Result<HeadPullRequests, ForgeRefusal>> + Send + 'a>>;

/// Answers a [`HeadPullRequestQuery`] for the repository whose shared Git
/// directory is `repository`.
pub(crate) trait PullRequestForge: Send + Sync {
    fn head_pull_requests<'a>(
        &'a self,
        repository: &'a Path,
        query: &'a HeadPullRequestQuery,
    ) -> HeadPullRequestsFuture<'a>;
}

/// The person's own `gh`, with their sign-in, bounded per request and started
/// at background priority: nobody waits on these answers.
pub(crate) struct GhPullRequestForge {
    forge: Forge,
}

impl GhPullRequestForge {
    pub(crate) fn new(forge: Forge) -> Self {
        Self {
            forge: forge.in_background(),
        }
    }
}

impl PullRequestForge for GhPullRequestForge {
    fn head_pull_requests<'a>(
        &'a self,
        repository: &'a Path,
        query: &'a HeadPullRequestQuery,
    ) -> HeadPullRequestsFuture<'a> {
        Box::pin(async move {
            let answer = self
                .forge
                .run_async(
                    repository,
                    &query.arguments(),
                    Budget::new(REQUEST_TIMEOUT, MAX_ANSWER_BYTES),
                    tokio::time::sleep,
                )
                .await?;
            query.parse(&answer).map_err(ForgeRefusal::from)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_executable::write_fixture_executable;

    /// The production adapter runs `gh` in the repository's shared Git
    /// directory with the query's arguments and reads its answer.
    #[tokio::test]
    async fn gh_is_asked_in_the_shared_git_directory_and_its_answer_read() {
        let root = tempfile::tempdir().unwrap();
        let repository = root.path().join("app.git");
        std::fs::create_dir(&repository).unwrap();
        let repository = repository.canonicalize().unwrap();
        let gh = root.path().join("gh");
        let argv = root.path().join("argv");
        write_fixture_executable(
            &gh,
            format!(
                "#!/bin/sh\n{{ pwd; printf '%s\\n' \"$@\"; }} > '{}'\n\
                 printf '%s' '{{\"data\":{{\"repository\":{{\"nameWithOwner\":\"example/app\",\"b0\":{{\"nodes\":[]}}}}}}}}'\n",
                argv.display()
            ),
        );
        let query = HeadPullRequestQuery::new(["agent/a"]);

        let answer = GhPullRequestForge::new(Forge::at(&gh))
            .head_pull_requests(&repository, &query)
            .await
            .unwrap();

        assert_eq!(answer.repository, "example/app");
        assert_eq!(answer.branches, [("agent/a".to_owned(), vec![])]);
        let recorded = std::fs::read_to_string(&argv).unwrap();
        let mut lines = recorded.lines();
        assert_eq!(lines.next(), repository.to_str());
        assert_eq!(
            lines.take(8).collect::<Vec<_>>(),
            [
                "api",
                "graphql",
                "-F",
                "owner={owner}",
                "-F",
                "name={repo}",
                "-f",
                "b0=agent/a"
            ]
        );
    }

    #[tokio::test]
    async fn a_rate_limited_gh_is_told_apart() {
        let root = tempfile::tempdir().unwrap();
        let gh = root.path().join("gh");
        write_fixture_executable(
            &gh,
            "#!/bin/sh\necho 'GraphQL: API rate limit exceeded for user ID 1.' >&2\nexit 1\n",
        );

        assert_eq!(
            GhPullRequestForge::new(Forge::at(&gh))
                .head_pull_requests(root.path(), &HeadPullRequestQuery::new(["agent/a"]))
                .await,
            Err(ForgeRefusal::RateLimited)
        );
    }
}
