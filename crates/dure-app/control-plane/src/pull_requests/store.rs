//! What the observer reads and records: the backend's store in production, a
//! counted stand-in in tests.

use std::future::Future;
use std::pin::Pin;

use dure_app::{
    BranchRunChangesV1, DomainStoreErrorV1, OperationIdV1, PullRequestEventRecordV1,
    PullRequestEventV1,
};
use dure_app_sqlite::SqliteDomainStore;

pub(crate) type StoreFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, DomainStoreErrorV1>> + Send + 'a>>;

pub(crate) trait PullRequestStore: Send + Sync {
    fn branch_claims<'a>(
        &'a self,
        since_ms: i64,
        agent: Option<&'a dure_app::AgentIdV1>,
    ) -> StoreFuture<'a, Vec<(dure_app::BranchRunV1, i64)>>;

    fn removed_branch_agents<'a>(
        &'a self,
        agents: &'a [&'a str],
    ) -> StoreFuture<'a, std::collections::BTreeSet<String>>;

    fn following_agents(&self) -> StoreFuture<'_, std::collections::BTreeSet<String>>;

    /// See [`SqliteDomainStore::branch_runs_changed_since`].
    fn branch_runs_changed_since(
        &self,
        changed_since_ms: i64,
        started_since_ms: i64,
    ) -> StoreFuture<'_, BranchRunChangesV1>;

    fn pull_request_events_of_runs<'a>(
        &'a self,
        runs: &'a [OperationIdV1],
    ) -> StoreFuture<'a, Vec<PullRequestEventRecordV1>>;

    fn record_pull_request_events<'a>(
        &'a self,
        events: &'a [PullRequestEventV1],
    ) -> StoreFuture<'a, Vec<&'a PullRequestEventV1>>;
}

impl PullRequestStore for SqliteDomainStore {
    fn removed_branch_agents<'a>(
        &'a self,
        agents: &'a [&'a str],
    ) -> StoreFuture<'a, std::collections::BTreeSet<String>> {
        Box::pin(self.removed_branch_agents(agents))
    }

    fn branch_claims<'a>(
        &'a self,
        since_ms: i64,
        agent: Option<&'a dure_app::AgentIdV1>,
    ) -> StoreFuture<'a, Vec<(dure_app::BranchRunV1, i64)>> {
        Box::pin(self.branch_claim_candidates(since_ms, agent))
    }

    fn following_agents(&self) -> StoreFuture<'_, std::collections::BTreeSet<String>> {
        Box::pin(self.following_agents())
    }

    fn branch_runs_changed_since(
        &self,
        changed_since_ms: i64,
        started_since_ms: i64,
    ) -> StoreFuture<'_, BranchRunChangesV1> {
        Box::pin(SqliteDomainStore::branch_runs_changed_since(
            self,
            changed_since_ms,
            started_since_ms,
        ))
    }

    fn pull_request_events_of_runs<'a>(
        &'a self,
        runs: &'a [OperationIdV1],
    ) -> StoreFuture<'a, Vec<PullRequestEventRecordV1>> {
        Box::pin(SqliteDomainStore::pull_request_events_of_runs(self, runs))
    }

    fn record_pull_request_events<'a>(
        &'a self,
        events: &'a [PullRequestEventV1],
    ) -> StoreFuture<'a, Vec<&'a PullRequestEventV1>> {
        Box::pin(SqliteDomainStore::record_pull_request_events(self, events))
    }
}
