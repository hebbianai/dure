use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::time::Duration;

use dure_source_control::Budget;
use dure_source_control::forge::{
    Forge, ForgeRefusal, ForgeUnavailable, HeadPullRequestQuery, HeadPullRequests, repository_host,
};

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
            // Two pages per PR on up to forty followed branches can exceed 1 MiB.
            let limit = if query.has_followers() {
                4 * MAX_ANSWER_BYTES
            } else {
                MAX_ANSWER_BYTES
            };
            let budget = Budget::new(REQUEST_TIMEOUT, limit);
            let directory = repository.to_owned();
            let host = tokio::task::spawn_blocking(move || repository_host(&directory, budget))
                .await
                .map_err(|_| ForgeUnavailable::Failed)??;
            self.forge
                .head_pull_requests_async(repository, &host, query, budget, tokio::time::sleep)
                .await
        })
    }
}
