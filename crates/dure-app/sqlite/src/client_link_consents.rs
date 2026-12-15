//! The consents a person gave for remote backends to reach this computer's
//! agents (#1799): one row per backend profile, and the pause between the
//! prompts that ask for them.

use dure_app::{
    ClientLinkConsentV1, ClientLinkPromptPauseV1, ClientOutboxClientV1, DomainStoreErrorV1,
};

use crate::SqliteDomainStore;
use crate::client_link_delivery::forget_client_link_runs;
use crate::error::{map_sqlx, serialization};

pub(crate) const CREATE_CONSENTS: &str = r#"
CREATE TABLE IF NOT EXISTS client_link_consents (
    profile_id TEXT PRIMARY KEY NOT NULL,
    record_json TEXT NOT NULL
)
"#;

pub(crate) const CREATE_CLIENT: &str = r#"
CREATE TABLE IF NOT EXISTS client_link_client (
    id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
    client_id TEXT NOT NULL,
    label TEXT NOT NULL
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
    /// Makes `consents` the whole set, in one transaction: the backend seals
    /// them all again under a new key whenever one changes. The Runs
    /// recorded for each profile in `withdrawn` are forgotten in the same
    /// transaction, so a consent given again doesn't bring them back.
    pub async fn replace_client_link_consents(
        &self,
        consents: &[ClientLinkConsentV1],
        withdrawn: &[String],
    ) -> Result<(), DomainStoreErrorV1> {
        let mut records = Vec::with_capacity(consents.len());
        for consent in consents {
            consent.validate()?;
            records.push((
                consent.profile_id.as_str(),
                serde_json::to_string(consent)
                    .map_err(|error| serialization("client link consent", error))?,
            ));
        }
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|error| map_sqlx("replace_client_link_consents", error))?;
        sqlx::query("DELETE FROM client_link_consents")
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("replace_client_link_consents", error))?;
        for (profile_id, record) in records {
            sqlx::query(
                "INSERT INTO client_link_consents (profile_id, record_json) VALUES (?1, ?2)",
            )
            .bind(profile_id)
            .bind(record)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("replace_client_link_consents", error))?;
        }
        for profile_id in withdrawn {
            forget_client_link_runs(&mut transaction, profile_id).await?;
        }
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("replace_client_link_consents", error))
    }

    /// Takes out `profile_id`'s row alone, whatever the others hold, and
    /// forgets its recorded Runs in the same transaction: a withdrawal once
    /// the key is retired.
    pub async fn remove_client_link_consent(
        &self,
        profile_id: &str,
    ) -> Result<(), DomainStoreErrorV1> {
        let mut transaction = self
            .pool
            .begin()
            .await
            .map_err(|error| map_sqlx("remove_client_link_consent", error))?;
        sqlx::query("DELETE FROM client_link_consents WHERE profile_id = ?1")
            .bind(profile_id)
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("remove_client_link_consent", error))?;
        forget_client_link_runs(&mut transaction, profile_id).await?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx("remove_client_link_consent", error))
    }

    /// This computer as the remote backends it links to know it: kept the
    /// first time it is asked for, as `candidate`, and the same ever after.
    pub async fn client_link_client(
        &self,
        candidate: &ClientOutboxClientV1,
    ) -> Result<ClientOutboxClientV1, DomainStoreErrorV1> {
        candidate.validate()?;
        sqlx::query(
            "INSERT INTO client_link_client (id, client_id, label) VALUES (1, ?1, ?2) \
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(&candidate.client_id)
        .bind(&candidate.label)
        .execute(&self.pool)
        .await
        .map_err(|error| map_sqlx("keep_client_link_client", error))?;
        let (client_id, label) = sqlx::query_as::<_, (String, String)>(
            "SELECT client_id, label FROM client_link_client WHERE id = 1",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_client_link_client", error))?;
        let kept = ClientOutboxClientV1 { client_id, label };
        kept.validate()?;
        Ok(kept)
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

    /// Every consent, by profile. A row this store didn't write, whose
    /// record doesn't read or names another profile than the one it is kept
    /// under, is left out, so that one such row never stops the person from
    /// reading or withdrawing the others.
    pub async fn client_link_consents(
        &self,
    ) -> Result<Vec<ClientLinkConsentV1>, DomainStoreErrorV1> {
        let rows = sqlx::query_as::<_, (String, String)>(
            "SELECT profile_id, record_json FROM client_link_consents ORDER BY profile_id LIMIT 64",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_client_link_consents", error))?;
        let mut consents = Vec::with_capacity(rows.len());
        for (profile_id, record) in rows {
            let Ok(consent) = serde_json::from_str::<ClientLinkConsentV1>(&record) else {
                continue;
            };
            if consent.profile_id == profile_id {
                consents.push(consent);
            }
        }
        Ok(consents)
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
                endpoint: "tcp 127.0.0.1:4681".into(),
                backend_id: "backend-1".into(),
            },
            host_key_pin: "a".repeat(64),
            scope,
            granted_via: ClientLinkGrantedViaV1::Terminal,
            granted_at_ms: 1,
            mac: String::new(),
        }
    }

    #[tokio::test]
    async fn the_consents_are_replaced_as_a_whole() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        store
            .replace_client_link_consents(
                &[
                    consent("build-box", ClientLinkScopeV1::Any),
                    consent("gpu-box", ClientLinkScopeV1::Introduced),
                ],
                &[],
            )
            .await
            .unwrap();
        let consents = store.client_link_consents().await.unwrap();
        assert_eq!(consents.len(), 2);
        assert_eq!(consents[0].scope, ClientLinkScopeV1::Any);
        let run = |profile: &str| dure_app::ClientLinkRunV1 {
            profile_id: profile.into(),
            backend_id: "backend-1".into(),
            operation_id: dure_app::OperationIdV1::new("operation-1").unwrap(),
            parent_agent_id: dure_app::AgentIdV1::new("claude-1").unwrap(),
            child_agent_id: dure_app::AgentIdV1::new("child-1").unwrap(),
            recorded_at_ms: 1,
        };
        for profile in ["build-box", "gpu-box"] {
            store.record_client_link_run(&run(profile)).await.unwrap();
        }
        let recorded = |profile: &'static str| {
            let store = &store;
            async move {
                store
                    .client_link_run(
                        profile,
                        "backend-1",
                        &dure_app::OperationIdV1::new("operation-1").unwrap(),
                    )
                    .await
                    .unwrap()
            }
        };
        // Withdrawing build-box forgets its Runs with the consent; gpu-box
        // keeps its own.
        store
            .replace_client_link_consents(
                &[consent("gpu-box", ClientLinkScopeV1::Any)],
                &["build-box".to_owned()],
            )
            .await
            .unwrap();
        assert_eq!(
            store.client_link_consents().await.unwrap(),
            vec![consent("gpu-box", ClientLinkScopeV1::Any)]
        );
        assert_eq!(recorded("build-box").await, None);
        assert_eq!(recorded("gpu-box").await, Some(run("gpu-box")));
        store.remove_client_link_consent("gpu-box").await.unwrap();
        assert_eq!(recorded("gpu-box").await, None);
        store
            .replace_client_link_consents(&[consent("gpu-box", ClientLinkScopeV1::Any)], &[])
            .await
            .unwrap();
        // A row copied under another profile's key is left out.
        let copied = serde_json::to_string(&consent("gpu-box", ClientLinkScopeV1::Any)).unwrap();
        sqlx::query("INSERT INTO client_link_consents (profile_id, record_json) VALUES ('zz', ?1)")
            .bind(copied)
            .execute(&store.pool)
            .await
            .unwrap();
        assert_eq!(store.client_link_consents().await.unwrap().len(), 1);
        store.remove_client_link_consent("zz").await.unwrap();
        assert_eq!(store.client_link_consents().await.unwrap().len(), 1);
        // So is a row that doesn't read.
        sqlx::query(
            "INSERT INTO client_link_consents (profile_id, record_json) VALUES ('yy', 'nonsense')",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        assert_eq!(store.client_link_consents().await.unwrap().len(), 1);
        store.replace_client_link_consents(&[], &[]).await.unwrap();
        assert!(store.client_link_consents().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn this_computer_is_kept_once() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let first = ClientOutboxClientV1 {
            client_id: "a".repeat(32),
            label: "this computer 3fa2".into(),
        };
        let second = ClientOutboxClientV1 {
            client_id: "b".repeat(32),
            label: "this computer 0000".into(),
        };
        assert_eq!(store.client_link_client(&first).await.unwrap(), first);
        assert_eq!(store.client_link_client(&second).await.unwrap(), first);
        let unnamed = ClientOutboxClientV1 {
            label: String::new(),
            ..second
        };
        assert!(store.client_link_client(&unnamed).await.is_err());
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
    async fn schema_sixty_eight_gains_consents_the_prompt_pause_and_this_computer() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP TABLE client_link_consents",
            "DROP TABLE client_link_prompt_pause",
            "DROP TABLE client_link_client",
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
            .replace_client_link_consents(&[consent("build-box", ClientLinkScopeV1::Any)], &[])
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
