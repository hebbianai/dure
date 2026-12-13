//! The account each desktop app selected per provider, for Runs started while
//! that app is closed.

use dure_app::{AppSelectedAccountV1, AppSelectedAccountsV1, DomainStoreErrorV1, ProviderIdV1};

use crate::SqliteDomainStore;
use crate::error::map_sqlx;

/// One row per provider an app selected an account for. A provider without
/// one uses its default login. The reference has no foreign key: a selected
/// account that is not registered, or no longer is, stays recorded, so a Run
/// names it instead of using another login.
pub(crate) const CREATE_APP_SELECTED_ACCOUNTS: &str = r#"
CREATE TABLE IF NOT EXISTS app_selected_accounts (
    app_channel TEXT NOT NULL,
    provider_id TEXT NOT NULL,
    reference_id TEXT NOT NULL,
    PRIMARY KEY (app_channel, provider_id)
)
"#;

impl SqliteDomainStore {
    /// The account each app selected for this provider, in channel order.
    pub async fn app_selected_accounts(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<Vec<AppSelectedAccountV1>, DomainStoreErrorV1> {
        Ok(sqlx::query_as::<_, (String, String)>(
            "SELECT app_channel, reference_id FROM app_selected_accounts \
            WHERE provider_id = ?1 ORDER BY app_channel",
        )
        .bind(provider_id.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_app_selected_accounts", error))?
        .into_iter()
        .map(|(app_channel, reference_id)| AppSelectedAccountV1 {
            app_channel,
            reference_id,
        })
        .collect())
    }

    /// Replaces everything this app channel selected with `selection`.
    pub async fn put_app_selected_accounts(
        &self,
        selection: &AppSelectedAccountsV1,
    ) -> Result<(), DomainStoreErrorV1> {
        selection.validate()?;
        let mut transaction = self
            .begin_immediate_with_retry("write_app_selected_accounts")
            .await?;
        sqlx::query("DELETE FROM app_selected_accounts WHERE app_channel = ?1")
            .bind(&selection.app_channel)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("write_app_selected_accounts", error))?;
        for (provider_id, reference_id) in &selection.accounts {
            sqlx::query(
                "INSERT INTO app_selected_accounts (app_channel, provider_id, reference_id) \
                VALUES (?1, ?2, ?3)",
            )
            .bind(&selection.app_channel)
            .bind(provider_id.as_str())
            .bind(reference_id)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("write_app_selected_accounts", error))?;
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("write_app_selected_accounts", error))
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{CURRENT_STORE_SCHEMA_VERSION, DomainStore};
    use tempfile::TempDir;

    use super::*;

    fn provider(id: &str) -> ProviderIdV1 {
        ProviderIdV1::new(id).unwrap()
    }

    fn selection(app_channel: &str, accounts: &[(&str, &str)]) -> AppSelectedAccountsV1 {
        AppSelectedAccountsV1 {
            schema_version: 1,
            app_channel: app_channel.into(),
            accounts: accounts
                .iter()
                .map(|(id, reference)| (provider(id), (*reference).into()))
                .collect(),
        }
    }

    async fn selected(store: &SqliteDomainStore, provider_id: &str) -> Vec<(String, String)> {
        store
            .app_selected_accounts(&provider(provider_id))
            .await
            .unwrap()
            .into_iter()
            .map(|account| (account.app_channel, account.reference_id))
            .collect()
    }

    fn pair(app_channel: &str, reference_id: &str) -> (String, String) {
        (app_channel.into(), reference_id.into())
    }

    /// Nothing is recorded until an app publishes; each publication replaces
    /// that app's whole selection, and choosing the default login clears it.
    /// The record outlives the store's process and stays per app channel.
    #[tokio::test]
    async fn each_app_channel_keeps_its_last_published_selection() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        assert!(selected(&store, "claude").await.is_empty());

        for published in [
            selection("stable", &[("claude", "acc-a"), ("codex", "acc-c")]),
            selection("dev-feature", &[("claude", "acc-dev")]),
            selection("stable", &[("claude", "acc-b")]),
        ] {
            store.put_app_selected_accounts(&published).await.unwrap();
        }
        store.close().await;
        let store = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            selected(&store, "claude").await,
            [pair("dev-feature", "acc-dev"), pair("stable", "acc-b")]
        );
        assert!(selected(&store, "codex").await.is_empty());

        store
            .put_app_selected_accounts(&selection("stable", &[]))
            .await
            .unwrap();
        assert_eq!(
            selected(&store, "claude").await,
            [pair("dev-feature", "acc-dev")]
        );
    }

    #[tokio::test]
    async fn an_invalid_selection_leaves_the_recorded_one() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        store
            .put_app_selected_accounts(&selection("stable", &[("claude", "acc-a")]))
            .await
            .unwrap();
        for invalid in [
            selection("", &[]),
            selection("Not A Channel", &[]),
            selection("stable", &[("claude", "")]),
            AppSelectedAccountsV1 {
                schema_version: 2,
                ..selection("stable", &[])
            },
        ] {
            assert!(store.put_app_selected_accounts(&invalid).await.is_err());
        }
        assert_eq!(selected(&store, "claude").await, [pair("stable", "acc-a")]);
    }

    #[tokio::test]
    async fn schema_sixty_five_gains_the_selection_table() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP TABLE app_selected_accounts",
            "UPDATE store_metadata SET schema_version = 65",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        store.close().await;

        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        migrated
            .put_app_selected_accounts(&selection("stable", &[("claude", "acc-a")]))
            .await
            .unwrap();
        assert_eq!(
            selected(&migrated, "claude").await,
            [pair("stable", "acc-a")]
        );
    }
}
