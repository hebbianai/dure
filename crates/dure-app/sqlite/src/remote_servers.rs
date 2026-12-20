//! The servers this computer's SSH profiles reach, each under an ID this
//! computer made up, and what it keeps under that ID of the agents there
//! (#2823): which of its own agents a person put each under. The server is
//! never told.

use std::collections::BTreeMap;

use dure_app::{
    AgentIdV1, ClientLinkRelayEndV1, DomainStoreErrorV1, REMOTE_MANAGER_CHOICES_PER_SERVER_V1,
    RemoteServerV1,
};
use sqlx::SqliteConnection;

use crate::SqliteDomainStore;
use crate::error::{map_sqlx, serialization};

pub(crate) const CREATE_ALL: [&str; 2] = [
    r#"
CREATE TABLE IF NOT EXISTS remote_servers (
    profile_id TEXT PRIMARY KEY NOT NULL,
    server_id TEXT NOT NULL,
    destination_json TEXT NOT NULL,
    host_key_pin TEXT NOT NULL,
    recorded_at_ms INTEGER NOT NULL
)
"#,
    r#"
CREATE TABLE IF NOT EXISTS remote_manager_choices (
    server_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    manager_agent_id TEXT NOT NULL,
    chosen_at_ms INTEGER NOT NULL,
    PRIMARY KEY (server_id, agent_id)
)
"#,
];

/// Forgets what is kept under each server ID that no profile has any more.
/// An ID is never used again, so what is found later under an ended one is
/// forgotten too. Runs in the transaction that took the profiles' rows.
pub(crate) async fn forget_ended_servers(
    connection: &mut SqliteConnection,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "DELETE FROM remote_manager_choices \
         WHERE server_id NOT IN (SELECT server_id FROM remote_servers)",
    )
    .execute(connection)
    .await
    .map_err(|error| map_sqlx("forget_ended_servers", error))?;
    Ok(())
}

/// `agent_ids` as the JSON array a statement reads with `json_each`.
pub(crate) fn agent_ids_json(agent_ids: &[AgentIdV1]) -> Result<String, DomainStoreErrorV1> {
    let ids: Vec<&str> = agent_ids.iter().map(AgentIdV1::as_str).collect();
    serde_json::to_string(&ids).map_err(|error| serialization("agent ids", error))
}

/// Rows of an agent and another agent it names, by the first.
pub(crate) fn agent_pairs(
    rows: Vec<(String, String)>,
) -> Result<BTreeMap<AgentIdV1, AgentIdV1>, DomainStoreErrorV1> {
    let agent = |value| {
        AgentIdV1::new(value).map_err(|_| DomainStoreErrorV1::InvalidRecord {
            field: "agentId",
            reason: "is not an Agent ID".into(),
        })
    };
    rows.into_iter()
        .map(|(one, other)| Ok((agent(one)?, agent(other)?)))
        .collect()
}

impl SqliteDomainStore {
    /// The server each profile reached when its ID was recorded.
    pub async fn remote_servers(&self) -> Result<Vec<RemoteServerV1>, DomainStoreErrorV1> {
        sqlx::query_as::<_, (String, String, String, String, i64)>(
            "SELECT profile_id, server_id, destination_json, host_key_pin, recorded_at_ms \
             FROM remote_servers ORDER BY profile_id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_remote_servers", error))?
        .into_iter()
        .map(
            |(profile_id, server_id, destination, host_key_pin, recorded_at_ms)| {
                Ok(RemoteServerV1 {
                    server_id,
                    at: ClientLinkRelayEndV1 {
                        profile_id,
                        destination: serde_json::from_str(&destination)
                            .map_err(|error| serialization("remote server destination", error))?,
                        host_key_pin,
                    },
                    recorded_at_ms,
                })
            },
        )
        .collect()
    }

    /// Records the server a profile reaches, unless it has one already.
    pub async fn put_remote_server(
        &self,
        server: &RemoteServerV1,
    ) -> Result<(), DomainStoreErrorV1> {
        server.at.validate()?;
        let destination = serde_json::to_string(&server.at.destination)
            .map_err(|error| serialization("remote server destination", error))?;
        sqlx::query(
            "INSERT INTO remote_servers \
             (profile_id, server_id, destination_json, host_key_pin, recorded_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (profile_id) DO NOTHING",
        )
        .bind(&server.at.profile_id)
        .bind(&server.server_id)
        .bind(destination)
        .bind(&server.at.host_key_pin)
        .bind(server.recorded_at_ms)
        .execute(&self.pool)
        .await
        .map_err(|error| map_sqlx("write_remote_server", error))?;
        Ok(())
    }

    /// Takes `server`'s ID from its profile, which reaches another place now;
    /// what was kept under the ID goes with its last profile.
    pub async fn forget_remote_server(
        &self,
        server: &RemoteServerV1,
    ) -> Result<(), DomainStoreErrorV1> {
        let failed = |error| map_sqlx("forget_remote_server", error);
        let mut transaction = self.pool.begin().await.map_err(failed)?;
        sqlx::query("DELETE FROM remote_servers WHERE profile_id = ?1 AND server_id = ?2")
            .bind(&server.at.profile_id)
            .bind(&server.server_id)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        forget_ended_servers(&mut transaction).await?;
        transaction.commit().await.map_err(failed)
    }

    /// Which of `agent_ids`, agents of the server `server_id`, a person put
    /// under an agent of this computer, each with that agent.
    pub async fn remote_manager_choices(
        &self,
        server_id: &str,
        agent_ids: &[AgentIdV1],
    ) -> Result<BTreeMap<AgentIdV1, AgentIdV1>, DomainStoreErrorV1> {
        let rows = sqlx::query_as::<_, (String, String)>(
            "SELECT agent_id, manager_agent_id FROM remote_manager_choices \
             WHERE server_id = ?1 AND agent_id IN (SELECT value FROM json_each(?2))",
        )
        .bind(server_id)
        .bind(agent_ids_json(agent_ids)?)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_remote_manager_choices", error))?;
        agent_pairs(rows)
    }

    /// Puts `agent_ids`, agents of the server `server_id`, under this
    /// computer's agent `manager`, or under none of its agents: all of them or
    /// nothing. Past the bound, the server's oldest choice is forgotten.
    pub async fn put_remote_manager_choices(
        &self,
        server_id: &str,
        agent_ids: &[AgentIdV1],
        manager: Option<&AgentIdV1>,
        chosen_at_ms: i64,
    ) -> Result<(), DomainStoreErrorV1> {
        let failed = |error| map_sqlx("write_remote_manager_choices", error);
        let mut transaction = self
            .begin_immediate_with_retry("write_remote_manager_choices")
            .await?;
        sqlx::query(
            "DELETE FROM remote_manager_choices \
             WHERE server_id = ?1 AND agent_id IN (SELECT value FROM json_each(?2))",
        )
        .bind(server_id)
        .bind(agent_ids_json(agent_ids)?)
        .execute(&mut *transaction)
        .await
        .map_err(failed)?;
        if let Some(manager) = manager {
            sqlx::query(
                "INSERT INTO remote_manager_choices \
                 (server_id, agent_id, manager_agent_id, chosen_at_ms) \
                 SELECT ?1, value, ?3, ?4 FROM json_each(?2)",
            )
            .bind(server_id)
            .bind(agent_ids_json(agent_ids)?)
            .bind(manager.as_str())
            .bind(chosen_at_ms)
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
            sqlx::query(
                "DELETE FROM remote_manager_choices WHERE server_id = ?1 AND rowid NOT IN ( \
                   SELECT rowid FROM remote_manager_choices WHERE server_id = ?1 \
                   ORDER BY chosen_at_ms DESC, agent_id LIMIT ?2)",
            )
            .bind(server_id)
            .bind(i64::from(REMOTE_MANAGER_CHOICES_PER_SERVER_V1))
            .execute(&mut *transaction)
            .await
            .map_err(failed)?;
        }
        transaction.commit().await.map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use std::slice::from_ref;

    use dure_app::ClientLinkDestinationV1;

    use super::*;

    const ONE: &str = "11111111111111111111111111111111";
    const TWO: &str = "22222222222222222222222222222222";

    fn agent(id: &str) -> AgentIdV1 {
        AgentIdV1::new(id).unwrap()
    }

    fn server(profile: &str, server_id: &str, at: i64) -> RemoteServerV1 {
        RemoteServerV1 {
            server_id: server_id.into(),
            at: ClientLinkRelayEndV1 {
                profile_id: profile.into(),
                destination: ClientLinkDestinationV1 {
                    host: "build.example.test".into(),
                    port: 22,
                    user: "dev".into(),
                    endpoint: "unix /tmp/dure.sock".into(),
                    backend_id: "dure-local".into(),
                },
                host_key_pin: "a".repeat(64),
            },
            recorded_at_ms: at,
        }
    }

    async fn store() -> (tempfile::TempDir, SqliteDomainStore) {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("domain.sqlite"))
            .await
            .unwrap();
        (root, store)
    }

    /// What is kept under a server's ID outlives each of its profiles but the
    /// last, and goes with that one, however the profile went.
    #[tokio::test]
    async fn a_servers_choices_go_with_its_last_profile() {
        let (_root, store) = store().await;
        let (child, lead) = (agent("child"), agent("lead"));
        let put = async |server: &RemoteServerV1| {
            store.put_remote_server(server).await.unwrap();
            store
                .put_remote_manager_choices(&server.server_id, from_ref(&child), Some(&lead), 1)
                .await
                .unwrap();
        };
        let kept = async |server_id: &str| {
            let choices = store.remote_manager_choices(server_id, from_ref(&child));
            let choices = choices.await;
            !choices.unwrap().is_empty()
        };
        for end in ["forgotten", "removed", "gone from the catalog"] {
            let by_name = server("by-name", ONE, 10);
            put(&server("by-address", ONE, 10)).await;
            put(&by_name).await;
            put(&server("other-box", TWO, 10)).await;
            for ended in [server("by-address", ONE, 10), server("by-name", TWO, 10)] {
                store.forget_remote_server(&ended).await.unwrap();
            }
            // The profile has another ID by now than the second of them.
            assert_eq!(
                store.remote_servers().await.unwrap(),
                [by_name.clone(), server("other-box", TWO, 10)]
            );
            assert!(kept(ONE).await, "{end}");
            match end {
                "forgotten" => store.forget_remote_server(&by_name).await,
                "removed" => {
                    // Recorded again since it was removed, it is another's.
                    store
                        .forget_client_link_profiles(&[("other-box", 9)], 30)
                        .await
                        .unwrap();
                    store
                        .forget_client_link_profiles(&[("by-name", 10)], 30)
                        .await
                }
                _ => store.forget_client_link_profiles_but(&["other-box"]).await,
            }
            .unwrap();
            assert!(!kept(ONE).await && kept(TWO).await, "{end}");
        }
    }

    #[tokio::test]
    async fn a_choice_replaces_the_agents_earlier_one_and_the_oldest_past_the_bound_goes() {
        let (_root, store) = store().await;
        let agents: Vec<AgentIdV1> = (0..=REMOTE_MANAGER_CHOICES_PER_SERVER_V1)
            .map(|n| agent(&format!("child-{n}")))
            .collect();
        for (at, agent_ids, manager) in [
            (1, &agents[..1], Some("lead")),
            (2, &agents[..2], Some("other-lead")),
            (3, &agents[..1], None),
        ] {
            let manager = manager.map(agent);
            store
                .put_remote_manager_choices(ONE, agent_ids, manager.as_ref(), at)
                .await
                .unwrap();
        }
        let kept = store.remote_manager_choices(ONE, &agents).await.unwrap();
        assert_eq!(
            kept.into_iter().collect::<Vec<_>>(),
            [(agent("child-1"), agent("other-lead"))]
        );
        for (at, child) in agents.iter().enumerate() {
            let at = 10 + i64::try_from(at).unwrap();
            store
                .put_remote_manager_choices(ONE, from_ref(child), Some(&agent("lead")), at)
                .await
                .unwrap();
        }
        let kept = store.remote_manager_choices(ONE, &agents).await.unwrap();
        assert_eq!(kept.len() + 1, agents.len());
        assert!(!kept.contains_key(&agents[0]));
    }
}
