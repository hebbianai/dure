use std::time::{SystemTime, UNIX_EPOCH};

use dure_app::{
    AgentIdV1, DomainStore, DomainStoreErrorV1, ReviewIdV1, ReviewTargetRecordV1,
    ReviewTargetRetentionPolicyV1, ReviewTargetRootSnapshotV1, ReviewTargetSweepReceiptV1,
};
use dure_app_sqlite::SqliteDomainStore;
use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use tokio::sync::OnceCell;

use crate::diff::{self, AgentDiffReview, CapturedReviewTarget};

const DOMAIN_DATABASE_NAME: &str = "application-state.sqlite3";
const INACTIVE_REVIEW_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1_000;
const MAX_INACTIVE_REVIEW_TARGETS: u32 = 128;

#[derive(Default)]
pub struct ReviewStoreState {
    store: OnceCell<SqliteDomainStore>,
}

impl ReviewStoreState {
    async fn store(&self, app: &AppHandle) -> Result<&SqliteDomainStore, String> {
        self.store
            .get_or_try_init(|| async {
                let app_data_dir = app
                    .path()
                    .app_data_dir()
                    .map_err(|error| error.to_string())?;
                std::fs::create_dir_all(&app_data_dir).map_err(|error| error.to_string())?;
                SqliteDomainStore::open(app_data_dir.join(DOMAIN_DATABASE_NAME))
                    .await
                    .map_err(|error| error.to_string())
            })
            .await
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSnapshotV1 {
    target: ReviewTargetRecordV1,
    review: AgentDiffReview,
}

fn created_at_ms() -> Result<i64, String> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_millis();
    i64::try_from(millis).map_err(|_| "The current time exceeds the storage range".to_string())
}

/// What a reader says about a review besides its Git target.
struct ReviewOrigin {
    review_id: ReviewIdV1,
    source_session_id: Option<String>,
    feedback_agent_id: Option<AgentIdV1>,
}

impl ReviewOrigin {
    fn new(
        review_id: String,
        source_session_id: Option<String>,
        feedback_agent_id: Option<String>,
    ) -> Result<Self, String> {
        Ok(Self {
            review_id: ReviewIdV1::new(review_id).map_err(|error| error.to_string())?,
            source_session_id,
            feedback_agent_id: feedback_agent_id
                .map(AgentIdV1::new)
                .transpose()
                .map_err(|error| error.to_string())?,
        })
    }

    /// The review's target as captured on `ssh_host_id`, none for this
    /// computer.
    fn target(
        self,
        ssh_host_id: Option<String>,
        captured: CapturedReviewTarget,
    ) -> Result<ReviewTargetRecordV1, String> {
        Ok(ReviewTargetRecordV1 {
            review_id: self.review_id,
            ssh_host_id,
            worktree_path: captured.worktree_path,
            worktree_git_dir: captured.worktree_git_dir,
            base_ref: captured.base_ref,
            base_commit_sha: captured.base_commit_sha,
            head_commit_sha: captured.head_commit_sha,
            source_session_id: self.source_session_id,
            feedback_agent_id: self.feedback_agent_id,
            created_at_ms: created_at_ms()?,
        })
    }
}

async fn stored_target(
    store: &SqliteDomainStore,
    review_id: &ReviewIdV1,
) -> Result<Option<ReviewTargetRecordV1>, String> {
    store
        .review_target(review_id)
        .await
        .map_err(|error| error.to_string())
}

/// Records a review's first target. A read that raced this one and recorded
/// first keeps its target, and this one answers with it.
async fn record_target(
    store: &SqliteDomainStore,
    record: ReviewTargetRecordV1,
) -> Result<ReviewTargetRecordV1, String> {
    match store.create_review_target(&record).await {
        Ok(()) => Ok(record),
        Err(DomainStoreErrorV1::IdentityConflict { .. }) => stored_target(store, &record.review_id)
            .await?
            .ok_or_else(|| "Could not find the review target created concurrently".to_string()),
        Err(error) => Err(error.to_string()),
    }
}

/// The review's stored target, wherever it was captured; none before its
/// first read.
#[tauri::command]
pub async fn diff_review_target(
    app: AppHandle,
    state: State<'_, ReviewStoreState>,
    review_id: String,
) -> Result<Option<ReviewTargetRecordV1>, String> {
    let review_id = ReviewIdV1::new(review_id).map_err(|error| error.to_string())?;
    stored_target(state.store(&app).await?, &review_id).await
}

/// The review's target, captured on this computer by its first read.
#[tauri::command]
pub async fn diff_review_target_create(
    app: AppHandle,
    state: State<'_, ReviewStoreState>,
    review_id: String,
    path: String,
    source_session_id: Option<String>,
    feedback_agent_id: Option<String>,
) -> Result<ReviewTargetRecordV1, String> {
    let origin = ReviewOrigin::new(review_id, source_session_id, feedback_agent_id)?;
    let store = state.store(&app).await?;
    if let Some(existing) = stored_target(store, &origin.review_id).await? {
        return Ok(existing);
    }
    let captured = tauri::async_runtime::spawn_blocking(move || diff::capture_review_target(&path))
        .await
        .map_err(|error| error.to_string())??;
    record_target(store, origin.target(None, captured)?).await
}

/// Records the target a review's first read captured on an SSH Host, whose
/// git this backend does not run.
#[tauri::command]
pub async fn diff_review_target_record(
    app: AppHandle,
    state: State<'_, ReviewStoreState>,
    review_id: String,
    ssh_host_id: String,
    captured: CapturedReviewTarget,
    source_session_id: Option<String>,
    feedback_agent_id: Option<String>,
) -> Result<ReviewTargetRecordV1, String> {
    let origin = ReviewOrigin::new(review_id, source_session_id, feedback_agent_id)?;
    let store = state.store(&app).await?;
    record_target(store, origin.target(Some(ssh_host_id), captured)?).await
}

/// Reads a review captured on this computer. One captured on an SSH Host is
/// read there.
#[tauri::command]
pub async fn diff_review_snapshot(
    app: AppHandle,
    state: State<'_, ReviewStoreState>,
    review_id: String,
) -> Result<ReviewSnapshotV1, String> {
    let review_id = ReviewIdV1::new(review_id).map_err(|error| error.to_string())?;
    let target = stored_target(state.store(&app).await?, &review_id)
        .await?
        .ok_or_else(|| format!("Review target {review_id:?} was not found"))?;
    if target.ssh_host_id.is_some() {
        return Err(format!(
            "Review target {review_id:?} is a worktree on an SSH Host"
        ));
    }
    let target_for_diff = target.clone();
    let review = tauri::async_runtime::spawn_blocking(move || {
        diff::agent_diff_review_at_target(
            &target_for_diff.worktree_path,
            &target_for_diff.worktree_git_dir,
            &target_for_diff.base_ref,
            &target_for_diff.base_commit_sha,
        )
    })
    .await
    .map_err(|error| error.to_string())??;
    Ok(ReviewSnapshotV1 { target, review })
}

#[tauri::command]
pub async fn diff_review_targets_reconcile(
    app: AppHandle,
    state: State<'_, ReviewStoreState>,
    active_review_ids: Vec<String>,
    observed_at_ms: i64,
) -> Result<ReviewTargetSweepReceiptV1, String> {
    let active_review_ids = active_review_ids
        .into_iter()
        .map(ReviewIdV1::new)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let snapshot = ReviewTargetRootSnapshotV1 {
        active_review_ids,
        observed_at_ms,
    };
    let policy = ReviewTargetRetentionPolicyV1 {
        inactive_retention_ms: INACTIVE_REVIEW_RETENTION_MS,
        max_inactive_targets: MAX_INACTIVE_REVIEW_TARGETS,
    };
    state
        .store(&app)
        .await?
        .reconcile_review_target_roots(&snapshot, &policy)
        .await
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn captured(base: char) -> CapturedReviewTarget {
        CapturedReviewTarget {
            worktree_path: "/home/dev/project".into(),
            worktree_git_dir: "/home/dev/project/.git".into(),
            base_ref: "main".into(),
            base_commit_sha: base.to_string().repeat(40),
            head_commit_sha: "f".repeat(40),
        }
    }

    fn origin() -> ReviewOrigin {
        ReviewOrigin::new("review-ssh".into(), None, Some("agent-1".into())).unwrap()
    }

    #[tokio::test]
    async fn a_host_review_keeps_the_first_target_recorded_for_it() {
        let root = tempfile::TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join(DOMAIN_DATABASE_NAME))
            .await
            .unwrap();
        let first = origin()
            .target(Some("host-a".into()), captured('a'))
            .unwrap();
        assert_eq!(
            record_target(&store, first.clone()).await,
            Ok(first.clone())
        );

        // A read that captured later, after the base moved, gets the first.
        let later = origin()
            .target(Some("host-a".into()), captured('b'))
            .unwrap();
        assert_eq!(record_target(&store, later).await, Ok(first.clone()));
        assert_eq!(
            stored_target(&store, &first.review_id).await,
            Ok(Some(first))
        );
    }

    #[tokio::test]
    async fn a_target_names_its_host_by_the_app_ssh_host_id() {
        let root = tempfile::TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join(DOMAIN_DATABASE_NAME))
            .await
            .unwrap();
        let unnamed = origin()
            .target(Some("host a".into()), captured('a'))
            .unwrap();
        assert!(record_target(&store, unnamed).await.is_err());
    }
}
