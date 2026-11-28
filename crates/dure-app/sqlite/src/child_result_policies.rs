use dure_app::{ChildResultPolicyV1, DomainStoreErrorV1, OperationIdV1};

use crate::SqliteDomainStore;
use crate::error::{map_sqlx, serialization};

/// One row per Run whose policy was set; a Run without one uses the default.
pub(crate) const CREATE_CHILD_RESULT_POLICIES: &str = r#"
CREATE TABLE IF NOT EXISTS child_result_policies (
    operation_id TEXT PRIMARY KEY,
    record_json TEXT NOT NULL
)
"#;

impl SqliteDomainStore {
    /// The Run's recorded policy, or `None` when it was never set.
    pub async fn child_result_policy(
        &self,
        operation_id: &OperationIdV1,
    ) -> Result<Option<ChildResultPolicyV1>, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, String>(
            "SELECT record_json FROM child_result_policies WHERE operation_id = ?1",
        )
        .bind(operation_id.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_child_result_policy", error))?
        .map(|source| {
            serde_json::from_str(&source)
                .map_err(|error| serialization("child result policy", error))
        })
        .transpose()
    }

    /// Replaces the Run's policy. The latest write wins, so writing the same
    /// policy again changes nothing but its time.
    pub async fn put_child_result_policy(
        &self,
        policy: &ChildResultPolicyV1,
    ) -> Result<(), DomainStoreErrorV1> {
        policy.validate()?;
        let record = serde_json::to_string(policy)
            .map_err(|error| serialization("child result policy", error))?;
        sqlx::query(
            "INSERT INTO child_result_policies (operation_id, record_json) VALUES (?1, ?2) \
            ON CONFLICT(operation_id) DO UPDATE SET record_json = excluded.record_json",
        )
        .bind(policy.operation_id.as_str())
        .bind(record)
        .execute(&self.pool)
        .await
        .map_err(|error| map_sqlx("write_child_result_policy", error))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{CURRENT_STORE_SCHEMA_VERSION, ChildResultNotifyV1, DomainStore};
    use tempfile::TempDir;

    use super::*;

    fn policy(operation: &str, notify: ChildResultNotifyV1, at_ms: i64) -> ChildResultPolicyV1 {
        ChildResultPolicyV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new(operation).unwrap(),
            notify,
            updated_at_ms: at_ms,
        }
    }

    #[tokio::test]
    async fn a_runs_policy_is_replaced_by_its_latest_write() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let run = OperationIdV1::new("run-1").unwrap();
        assert_eq!(store.child_result_policy(&run).await.unwrap(), None);

        let quiet = policy("run-1", ChildResultNotifyV1::None, 10);
        store.put_child_result_policy(&quiet).await.unwrap();
        assert_eq!(store.child_result_policy(&run).await.unwrap(), Some(quiet));

        let attention = policy("run-1", ChildResultNotifyV1::Attention, 20);
        store.put_child_result_policy(&attention).await.unwrap();
        store
            .put_child_result_policy(&policy("run-2", ChildResultNotifyV1::None, 30))
            .await
            .unwrap();
        assert_eq!(
            store.child_result_policy(&run).await.unwrap(),
            Some(attention)
        );

        let mut invalid = policy("run-1", ChildResultNotifyV1::All, 40);
        invalid.schema_version = 2;
        assert!(store.put_child_result_policy(&invalid).await.is_err());
        assert_eq!(
            store
                .child_result_policy(&run)
                .await
                .unwrap()
                .unwrap()
                .notify,
            ChildResultNotifyV1::Attention
        );
    }

    #[tokio::test]
    async fn schema_fifty_four_gains_the_policy_table() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        sqlx::query("DROP TABLE child_result_policies")
            .execute(&store.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE store_metadata SET schema_version = 54")
            .execute(&store.pool)
            .await
            .unwrap();
        store.close().await;

        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        let quiet = policy("run-1", ChildResultNotifyV1::None, 1);
        migrated.put_child_result_policy(&quiet).await.unwrap();
        assert_eq!(
            migrated
                .child_result_policy(&quiet.operation_id)
                .await
                .unwrap(),
            Some(quiet)
        );
    }
}
