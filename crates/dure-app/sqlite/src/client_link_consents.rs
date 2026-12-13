//! The consents a person gave for remote backends to reach this computer's
//! agents (#1799): one row per backend profile.

use dure_app::{ClientLinkConsentV1, DomainStoreErrorV1};

use crate::SqliteDomainStore;
use crate::error::{map_sqlx, serialization};

pub(crate) const CREATE_CONSENTS: &str = r#"
CREATE TABLE IF NOT EXISTS client_link_consents (
    profile_id TEXT PRIMARY KEY NOT NULL,
    record_json TEXT NOT NULL
)
"#;

impl SqliteDomainStore {
    /// Records `consent` for its profile, replacing any earlier one.
    pub async fn put_client_link_consent(
        &self,
        consent: &ClientLinkConsentV1,
    ) -> Result<(), DomainStoreErrorV1> {
        consent.validate()?;
        let record = serde_json::to_string(consent)
            .map_err(|error| serialization("client link consent", error))?;
        sqlx::query(
            "INSERT INTO client_link_consents (profile_id, record_json) VALUES (?1, ?2) \
            ON CONFLICT (profile_id) DO UPDATE SET record_json = excluded.record_json",
        )
        .bind(&consent.profile_id)
        .bind(record)
        .execute(&self.pool)
        .await
        .map_err(|error| map_sqlx("put_client_link_consent", error))?;
        Ok(())
    }

    /// Withdraws the consent for `profile_id`; whether there was one.
    pub async fn remove_client_link_consent(
        &self,
        profile_id: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        let removed = sqlx::query("DELETE FROM client_link_consents WHERE profile_id = ?1")
            .bind(profile_id)
            .execute(&self.pool)
            .await
            .map_err(|error| map_sqlx("remove_client_link_consent", error))?
            .rows_affected();
        Ok(removed > 0)
    }

    /// Every consent, by profile.
    pub async fn client_link_consents(
        &self,
    ) -> Result<Vec<ClientLinkConsentV1>, DomainStoreErrorV1> {
        sqlx::query_scalar::<_, String>(
            "SELECT record_json FROM client_link_consents ORDER BY profile_id LIMIT 64",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_client_link_consents", error))?
        .iter()
        .map(|record| {
            serde_json::from_str(record)
                .map_err(|error| serialization("client link consent", error))
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use dure_app::{
        CURRENT_STORE_SCHEMA_VERSION, ClientLinkDestinationV1, ClientLinkGrantedViaV1,
        ClientLinkScopeV1, DomainStore,
    };
    use tempfile::TempDir;

    use super::*;

    fn consent(profile: &str, scope: ClientLinkScopeV1) -> ClientLinkConsentV1 {
        ClientLinkConsentV1 {
            schema_version: 1,
            consent_id: "0".repeat(32),
            profile_id: profile.into(),
            destination: ClientLinkDestinationV1 {
                host: "build.example.test".into(),
                port: 22,
                user: "runner".into(),
            },
            host_key_pin: "a".repeat(64),
            scope,
            granted_via: ClientLinkGrantedViaV1::Terminal,
            granted_at_ms: 1,
        }
    }

    #[tokio::test]
    async fn one_consent_per_profile_is_kept_replaced_and_withdrawn() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        store
            .put_client_link_consent(&consent("build-box", ClientLinkScopeV1::Introduced))
            .await
            .unwrap();
        store
            .put_client_link_consent(&consent("build-box", ClientLinkScopeV1::Any))
            .await
            .unwrap();
        store
            .put_client_link_consent(&consent("gpu-box", ClientLinkScopeV1::Introduced))
            .await
            .unwrap();
        let consents = store.client_link_consents().await.unwrap();
        assert_eq!(consents.len(), 2);
        assert_eq!(consents[0].scope, ClientLinkScopeV1::Any);
        assert!(store.remove_client_link_consent("build-box").await.unwrap());
        assert!(!store.remove_client_link_consent("build-box").await.unwrap());
        assert_eq!(store.client_link_consents().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn schema_sixty_eight_gains_consents() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP TABLE client_link_consents",
            "UPDATE store_metadata SET schema_version = 68",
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
            .put_client_link_consent(&consent("build-box", ClientLinkScopeV1::Any))
            .await
            .unwrap();
    }
}
