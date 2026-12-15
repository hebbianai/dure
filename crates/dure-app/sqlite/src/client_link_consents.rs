//! The consents a person gave for remote backends to reach this computer's
//! agents (#1799): one row per backend profile, one per relay from one
//! profile to another, and the pause between the prompts that ask for them.

use dure_app::{
    ClientLinkConsentV1, ClientLinkPromptPauseV1, ClientLinkRelayConsentV1, ClientOutboxClientV1,
    DomainStoreErrorV1,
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

pub(crate) const CREATE_RELAY_CONSENTS: &str = r#"
CREATE TABLE IF NOT EXISTS client_link_relay_consents (
    from_profile_id TEXT NOT NULL,
    to_profile_id TEXT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (from_profile_id, to_profile_id)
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
    /// Makes `consents` and `relays` the whole set, in one transaction: the
    /// backend seals them all again under a new key whenever one changes.
    /// The Runs recorded for each profile in `withdrawn` are forgotten in
    /// the same transaction, so a consent given again doesn't bring them
    /// back.
    pub async fn replace_client_link_consents(
        &self,
        consents: &[ClientLinkConsentV1],
        relays: &[ClientLinkRelayConsentV1],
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
        let mut relay_records = Vec::with_capacity(relays.len());
        for relay in relays {
            relay.validate()?;
            relay_records.push((
                relay.from.profile_id.as_str(),
                relay.to.profile_id.as_str(),
                serde_json::to_string(relay)
                    .map_err(|error| serialization("client link relay consent", error))?,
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
        sqlx::query("DELETE FROM client_link_relay_consents")
            .execute(&mut *transaction)
            .await
            .map_err(|error| map_sqlx("replace_client_link_consents", error))?;
        for (from, to, record) in relay_records {
            sqlx::query(
                "INSERT INTO client_link_relay_consents (from_profile_id, to_profile_id, \
                 record_json) VALUES (?1, ?2, ?3)",
            )
            .bind(from)
            .bind(to)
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

    /// Takes out `profile_id`'s row alone, whatever the others hold, with
    /// every relay to or from it, and forgets its recorded Runs in the same
    /// transaction: a withdrawal once the key is retired.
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
        sqlx::query(
            "DELETE FROM client_link_relay_consents WHERE from_profile_id = ?1 OR to_profile_id \
             = ?1",
        )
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

    /// Takes out the relay row for `from` to `to` alone, whatever the others
    /// hold: a relay's withdrawal once the key is retired.
    pub async fn remove_client_link_relay_consent(
        &self,
        from: &str,
        to: &str,
    ) -> Result<(), DomainStoreErrorV1> {
        sqlx::query(
            "DELETE FROM client_link_relay_consents WHERE from_profile_id = ?1 AND \
             to_profile_id = ?2",
        )
        .bind(from)
        .bind(to)
        .execute(&self.pool)
        .await
        .map(|_| ())
        .map_err(|error| map_sqlx("remove_client_link_relay_consent", error))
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

    /// Every relay consent, by pair, read as [`Self::client_link_consents`]
    /// reads consents: a row whose record doesn't read, doesn't validate
    /// (a pair of one backend, kept before that was refused) or names
    /// another pair than the one it is kept under is left out, so that it
    /// never stops the whole set from being written again. The limit is every
    /// pair, one way, of the 64 profiles whose consents are read.
    pub async fn client_link_relay_consents(
        &self,
    ) -> Result<Vec<ClientLinkRelayConsentV1>, DomainStoreErrorV1> {
        let rows = sqlx::query_as::<_, (String, String, String)>(
            "SELECT from_profile_id, to_profile_id, record_json FROM client_link_relay_consents \
             ORDER BY from_profile_id, to_profile_id LIMIT 4032",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_client_link_relay_consents", error))?;
        let mut relays = Vec::with_capacity(rows.len());
        for (from, to, record) in rows {
            let Ok(relay) = serde_json::from_str::<ClientLinkRelayConsentV1>(&record) else {
                continue;
            };
            if relay.is_pair(&from, &to) && relay.validate().is_ok() {
                relays.push(relay);
            }
        }
        Ok(relays)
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
                &[],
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
            .replace_client_link_consents(&[consent("gpu-box", ClientLinkScopeV1::Any)], &[], &[])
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
        store
            .replace_client_link_consents(&[], &[], &[])
            .await
            .unwrap();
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
            .replace_client_link_consents(&[consent("build-box", ClientLinkScopeV1::Any)], &[], &[])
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

    fn relay(from: &str, to: &str) -> ClientLinkRelayConsentV1 {
        // Each profile reaches a backend of its own.
        let end = |profile: &str| dure_app::ClientLinkRelayEndV1 {
            profile_id: profile.into(),
            destination: ClientLinkDestinationV1 {
                host: format!("{profile}.example.test"),
                backend_id: format!("backend-{profile}"),
                ..consent(profile, ClientLinkScopeV1::Any).destination
            },
            host_key_pin: "a".repeat(64),
        };
        ClientLinkRelayConsentV1 {
            schema_version: 1,
            consent_id: "1".repeat(32),
            from: end(from),
            to: end(to),
            granted_via: ClientLinkGrantedViaV1::Terminal,
            granted_at_ms: 1,
            mac: String::new(),
        }
    }

    #[tokio::test]
    async fn relays_are_replaced_with_the_consents_and_go_with_either_profile() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let profiles = [
            consent("build-box", ClientLinkScopeV1::Any),
            consent("gpu-box", ClientLinkScopeV1::Any),
            consent("ci-box", ClientLinkScopeV1::Any),
        ];
        let relays = [
            relay("build-box", "gpu-box"),
            relay("gpu-box", "build-box"),
            relay("ci-box", "gpu-box"),
        ];
        store
            .replace_client_link_consents(&profiles, &relays, &[])
            .await
            .unwrap();
        assert_eq!(store.client_link_relay_consents().await.unwrap().len(), 3);
        // One way and the other are two pairs.
        store
            .replace_client_link_consents(&profiles, &relays[..1], &[])
            .await
            .unwrap();
        assert_eq!(
            store.client_link_relay_consents().await.unwrap(),
            relays[..1]
        );
        store
            .replace_client_link_consents(&profiles, &relays, &[])
            .await
            .unwrap();
        store.remove_client_link_consent("build-box").await.unwrap();
        assert_eq!(
            store.client_link_relay_consents().await.unwrap(),
            [relay("ci-box", "gpu-box")]
        );
        // A relay to another profile of the same backend is no pair.
        let mut one_backend = relay("ci-box", "gpu-box");
        one_backend.to.destination.backend_id = one_backend.from.destination.backend_id.clone();
        one_backend.to.destination.host = "gpu.example.test".into();
        assert!(
            store
                .replace_client_link_consents(&profiles, &[one_backend], &[])
                .await
                .is_err()
        );
        // A relay to its own profile is no pair.
        assert!(
            store
                .replace_client_link_consents(&profiles, &[relay("ci-box", "ci-box")], &[])
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_relay_row_kept_under_another_pair_is_left_out() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let copied = serde_json::to_string(&relay("build-box", "gpu-box")).unwrap();
        sqlx::query(
            "INSERT INTO client_link_relay_consents (from_profile_id, to_profile_id, \
             record_json) VALUES ('ci-box', 'gpu-box', ?1), ('gpu-box', 'ci-box', 'not json')",
        )
        .bind(copied)
        .execute(&store.pool)
        .await
        .unwrap();
        assert!(store.client_link_relay_consents().await.unwrap().is_empty());
        // A pair of one backend, kept before that was refused, is left out
        // too, so writing the set again still works.
        let mut one_backend = relay("build-box", "ci-box");
        one_backend.to.destination.backend_id = one_backend.from.destination.backend_id.clone();
        sqlx::query(
            "INSERT INTO client_link_relay_consents (from_profile_id, to_profile_id, \
             record_json) VALUES ('build-box', 'ci-box', ?1)",
        )
        .bind(serde_json::to_string(&one_backend).unwrap())
        .execute(&store.pool)
        .await
        .unwrap();
        let read = store.client_link_relay_consents().await.unwrap();
        assert!(read.is_empty());
        store
            .replace_client_link_consents(&[], &read, &[])
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn schema_seventy_four_gains_relay_consents() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for statement in [
            "DROP TABLE client_link_relay_consents",
            "UPDATE store_metadata SET schema_version = 74",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        store.close().await;
        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        let relays = [relay("build-box", "gpu-box")];
        migrated
            .replace_client_link_consents(&[], &relays, &[])
            .await
            .unwrap();
        assert_eq!(migrated.client_link_relay_consents().await.unwrap(), relays);
    }
}
