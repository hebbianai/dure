//! The consents a person gave for remote backends to reach this computer's
//! agents (#1799): one row per backend profile, and the pause between the
//! prompts that ask for them.

use dure_app::{ClientLinkConsentV1, ClientLinkPromptPauseV1, DomainStoreErrorV1};

use crate::SqliteDomainStore;
use crate::error::{map_sqlx, serialization};

pub(crate) const CREATE_CONSENTS: &str = r#"
CREATE TABLE IF NOT EXISTS client_link_consents (
    profile_id TEXT PRIMARY KEY NOT NULL,
    record_json TEXT NOT NULL
)
"#;

pub(crate) const CREATE_PROMPT_PAUSE: &str = r#"
CREATE TABLE IF NOT EXISTS client_link_prompt_pause (
    id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
    in_a_row INTEGER NOT NULL,
    paused_until_ms INTEGER NOT NULL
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

    /// The pause between prompts, once a prompt has been shown.
    pub async fn client_link_prompt_pause(
        &self,
    ) -> Result<Option<ClientLinkPromptPauseV1>, DomainStoreErrorV1> {
        let row = sqlx::query_as::<_, (i64, i64)>(
            "SELECT in_a_row, paused_until_ms FROM client_link_prompt_pause WHERE id = 1",
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_client_link_prompt_pause", error))?;
        Ok(
            row.map(|(in_a_row, paused_until_ms)| ClientLinkPromptPauseV1 {
                in_a_row: u32::try_from(in_a_row).unwrap_or(u32::MAX),
                paused_until_ms,
            }),
        )
    }

    /// Replaces the pause with `next`, only if it is still `seen`: one
    /// conditional statement, so two processes on this store never both
    /// claim a prompt. Whether it was replaced.
    pub async fn replace_client_link_prompt_pause(
        &self,
        seen: Option<ClientLinkPromptPauseV1>,
        next: ClientLinkPromptPauseV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        let replaced = match seen {
            None => sqlx::query(
                "INSERT INTO client_link_prompt_pause (id, in_a_row, paused_until_ms) \
                 VALUES (1, ?1, ?2) ON CONFLICT (id) DO NOTHING",
            )
            .bind(i64::from(next.in_a_row))
            .bind(next.paused_until_ms),
            Some(seen) => sqlx::query(
                "UPDATE client_link_prompt_pause SET in_a_row = ?1, paused_until_ms = ?2 \
                 WHERE id = 1 AND in_a_row = ?3 AND paused_until_ms = ?4",
            )
            .bind(i64::from(next.in_a_row))
            .bind(next.paused_until_ms)
            .bind(i64::from(seen.in_a_row))
            .bind(seen.paused_until_ms),
        }
        .execute(&self.pool)
        .await
        .map_err(|error| map_sqlx("replace_client_link_prompt_pause", error))?
        .rows_affected();
        Ok(replaced == 1)
    }

    /// Drops every consent: none can hold under a new key.
    pub async fn clear_client_link_consents(&self) -> Result<(), DomainStoreErrorV1> {
        sqlx::query("DELETE FROM client_link_consents")
            .execute(&self.pool)
            .await
            .map_err(|error| map_sqlx("clear_client_link_consents", error))?;
        Ok(())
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
            mac: String::new(),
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
        store.clear_client_link_consents().await.unwrap();
        assert!(store.client_link_consents().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_pause_is_replaced_only_from_what_was_seen() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        assert_eq!(store.client_link_prompt_pause().await.unwrap(), None);
        let first = ClientLinkPromptPauseV1 {
            in_a_row: 1,
            paused_until_ms: 10,
        };
        let second = ClientLinkPromptPauseV1 {
            in_a_row: 2,
            paused_until_ms: 20,
        };
        assert!(
            store
                .replace_client_link_prompt_pause(None, first)
                .await
                .unwrap()
        );
        // Another claim from the same empty store loses.
        assert!(
            !store
                .replace_client_link_prompt_pause(None, second)
                .await
                .unwrap()
        );
        assert!(
            !store
                .replace_client_link_prompt_pause(Some(second), first)
                .await
                .unwrap()
        );
        assert!(
            store
                .replace_client_link_prompt_pause(Some(first), second)
                .await
                .unwrap()
        );
        assert_eq!(
            store.client_link_prompt_pause().await.unwrap(),
            Some(second)
        );
    }

    #[tokio::test]
    async fn schema_sixty_eight_gains_consents_and_the_prompt_pause() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP TABLE client_link_consents",
            "DROP TABLE client_link_prompt_pause",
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
        assert!(
            migrated
                .replace_client_link_prompt_pause(
                    None,
                    ClientLinkPromptPauseV1 {
                        in_a_row: 1,
                        paused_until_ms: 1
                    }
                )
                .await
                .unwrap()
        );
    }
}
