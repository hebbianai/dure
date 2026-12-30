//! Why the observer is not asking about a repository right now, kept in
//! memory and shown by `dure runs list`. A repository that answers has no
//! notice.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use dure_source_control::forge::{ForgeRefusal, ForgeUnavailable};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ObservationReason {
    ReaderMissing,
    NotAuthenticated,
    NotHosted,
    TimedOut,
    Failed,
    RateLimited,
}

impl From<ForgeRefusal> for ObservationReason {
    fn from(refusal: ForgeRefusal) -> Self {
        match refusal {
            ForgeRefusal::RateLimited => Self::RateLimited,
            ForgeRefusal::Unavailable(reason) => match reason {
                ForgeUnavailable::ReaderMissing => Self::ReaderMissing,
                ForgeUnavailable::NotAuthenticated => Self::NotAuthenticated,
                ForgeUnavailable::NotHosted => Self::NotHosted,
                ForgeUnavailable::TimedOut => Self::TimedOut,
                ForgeUnavailable::Failed => Self::Failed,
            },
        }
    }
}

/// One repository's notice.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Notice {
    pub(super) reason: ObservationReason,
    /// When the observer asks again.
    pub(super) retry_at_ms: i64,
}

#[derive(Debug)]
struct Entry {
    notice: Notice,
    since_ms: i64,
}

/// The current notices, by shared Git directory.
#[derive(Debug, Default)]
pub(crate) struct PullRequestObservations {
    pub(crate) failures: super::follow::Failures,
    notices: Mutex<BTreeMap<String, Entry>>,
    // Optional host facts alongside the default branch. A restart leaves
    // the durable merge intact until its commit is observed again.
    merges: Mutex<BTreeMap<String, String>>,
    pub(crate) releases: super::releases::ReleaseCache,
}

impl PullRequestObservations {
    pub(crate) fn observe_merge(&self, url: &str, commit: &str) -> bool {
        self.merges
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(url.to_owned(), commit.to_owned())
            .as_deref()
            != Some(commit)
    }

    pub(crate) fn merge_commit(&self, url: &str) -> Option<String> {
        self.merges
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(url)
            .cloned()
    }

    pub(super) fn learned(&self) -> std::sync::MutexGuard<'_, super::Learned> {
        self.failures.claims.learned()
    }

    #[cfg(test)]
    pub(crate) fn learn_default_branch(&self, repository: &str, branch: &str) {
        self.learned()
            .default_branches
            .insert(repository.to_owned(), branch.to_owned());
    }

    /// Replace a repository's notice; `None` clears it. A notice with the
    /// same reason keeps the time it started.
    pub(super) fn set(&self, repository: &str, notice: Option<Notice>, now_ms: i64) {
        let mut notices = self.notices.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(notice) = notice else {
            notices.remove(repository);
            return;
        };
        let since_ms = notices
            .get(repository)
            .filter(|entry| entry.notice.reason == notice.reason)
            .map_or(now_ms, |entry| entry.since_ms);
        notices.insert(repository.to_owned(), Entry { notice, since_ms });
    }

    /// Clear the notices of refusals that held every repository: an answer
    /// just came, so `gh` is there, signed in and within its rate limit.
    pub(super) fn clear_host_wide(&self) {
        self.notices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, entry| {
                !matches!(
                    entry.notice.reason,
                    ObservationReason::ReaderMissing
                        | ObservationReason::NotAuthenticated
                        | ObservationReason::RateLimited
                )
            });
    }

    /// Forget every repository that is no longer watched.
    pub(super) fn retain(&self, watched: impl Fn(&str) -> bool) {
        self.notices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|repository, _| watched(repository));
    }

    /// The notices as the Run listing carries them.
    pub(crate) fn to_json(&self) -> Vec<Value> {
        self.notices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(repository, entry)| {
                json!({
                    "repository": repository,
                    "reason": entry.notice.reason,
                    "sinceMs": entry.since_ms,
                    "retryAtMs": entry.notice.retry_at_ms,
                })
            })
            .collect()
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    fn refused(reason: ObservationReason, retry_at_ms: i64) -> Option<Notice> {
        Some(Notice {
            reason,
            retry_at_ms,
        })
    }

    #[test]
    fn a_notice_keeps_its_start_until_its_reason_changes_or_it_clears() {
        let observations = PullRequestObservations::default();
        observations.set(
            "/app/.git",
            refused(ObservationReason::NotAuthenticated, 50),
            10,
        );
        observations.set(
            "/app/.git",
            refused(ObservationReason::NotAuthenticated, 90),
            60,
        );
        observations.set("/lib/.git", refused(ObservationReason::RateLimited, 99), 20);
        assert_eq!(
            observations.to_json(),
            [
                json!({ "repository": "/app/.git", "reason": "not_authenticated", "sinceMs": 10, "retryAtMs": 90 }),
                json!({ "repository": "/lib/.git", "reason": "rate_limited", "sinceMs": 20, "retryAtMs": 99 }),
            ]
        );

        observations.set("/app/.git", refused(ObservationReason::Failed, 120), 70);
        observations.clear_host_wide();
        assert_eq!(observations.to_json().len(), 1);
        observations.set("/lib/.git", None, 70);
        observations.retain(|repository| repository != "/gone/.git");
        assert_eq!(
            observations.to_json(),
            [
                json!({ "repository": "/app/.git", "reason": "failed", "sinceMs": 70, "retryAtMs": 120 })
            ]
        );
        observations.retain(|_| false);
        assert!(observations.to_json().is_empty());
    }

    #[test]
    fn every_refusal_has_its_own_reason() {
        assert_eq!(
            ObservationReason::from(ForgeRefusal::RateLimited),
            ObservationReason::RateLimited
        );
        assert_eq!(
            serde_json::to_value(ObservationReason::from(ForgeRefusal::from(
                ForgeUnavailable::ReaderMissing
            )))
            .unwrap(),
            json!("reader_missing")
        );
    }
}
