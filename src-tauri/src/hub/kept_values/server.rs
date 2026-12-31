//! Server values never leave the desktop store except on the dedicated
//! connection for the verified project. Revocation uses that same identity.
use super::*;
use sha2::{Digest as _, Sha256};
use std::future::Future;

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub(crate) struct Server {
    pub profile: String,
    pub identity: String,
    pub login: String,
    pub host: String,
    pub port: u16,
}

impl Server {
    pub(crate) fn computer(&self) -> String {
        format!("{}@{}:{}", self.login, self.host, self.port)
    }
}

/// Forget entries for this login even if the server is offline or its key
/// has changed. A take-back still requires the original proved identity.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    pub(super) login: String,
    pub(super) host: String,
    pub(super) port: u16,
}

impl Login {
    pub(super) fn matches(&self, entry: &Entry) -> bool {
        entry.server.as_ref().is_some_and(|server| {
            self.login == server.login && self.host == server.host && self.port == server.port
        })
    }
}

pub(super) trait Revoke {
    async fn end_server(&self, server: &Server, id: &str) -> bool;
}

impl Revoke for AppHandle {
    async fn end_server(&self, server: &Server, id: &str) -> bool {
        self.state::<DureBackendTransportState>()
            .end_server_kept(server, id)
            .await
    }
}

impl Revoke for DureBackendTransportState {
    async fn end_server(&self, server: &Server, id: &str) -> bool {
        self.end_server_kept(server, id).await
    }
}

impl Entry {
    /// Changing the scope in the list cannot redirect a keystore read.
    /// Local entries retain their original names.
    pub(super) fn store_key(&self) -> String {
        let Some(server) = &self.server else {
            return self.id.clone();
        };
        let mut hash = Sha256::new();
        for field in [&server.profile, &server.identity, &self.project, &self.id] {
            hash.update((field.len() as u64).to_be_bytes());
            hash.update(field.as_bytes());
        }
        format!("server.{:x}", hash.finalize())
    }
}

impl KeptValues {
    pub(super) fn at(&self, server: Option<Server>) -> Self {
        Self {
            server,
            ..self.clone()
        }
    }

    pub(super) fn server_of(&self, id: &str) -> Result<Option<Server>, Trouble> {
        Ok(self
            .read(SERVERS)?
            .into_iter()
            .find(|it| it.id == id)
            .and_then(|it| it.server))
    }

    /// A scoped list goes to Work. Only Settings reads across computers.
    pub(super) fn listed(&self, project: Option<String>) -> Result<Value, Trouble> {
        let mut entries = self.list()?;
        if let Some(folder) = &project {
            entries.retain(|it| it.project == *folder && !it.removing);
        } else {
            let now = now_ms();
            let expired = |it: &Entry| {
                it.removing && it.deleted && it.until_ms.is_none_or(|until| until <= now)
            };
            let mut servers = self.read(SERVERS)?;
            if servers.iter().any(expired) {
                self.change_at(SERVERS, |all| all.retain(|it| !expired(it)))?;
                servers.retain(|it| !expired(it));
            }
            entries.extend(servers);
        }
        let values: Vec<_> = entries
            .into_iter()
            .map(|mut entry| {
                let server = entry.server.take();
                let until = entry.until_ms.take();
                entry.deleted = false;
                entry.pending = false;
                let mut row = json!(entry);
                if let Some(server) = server {
                    row["computer"] = json!(server.computer());
                    if let Some(until) = until.filter(|until| entry.removing && *until > now_ms()) {
                        row["pendingUntilMs"] = json!(until);
                    }
                }
                row
            })
            .collect();
        let mut shown = json!({"project":project, "values":values});
        if let Some(server) = &self.server {
            shown["computer"] = json!(server.computer());
        }
        Ok(shown)
    }

    /// Reserve the entire possible lifetime before a byte is sent. Re-read
    /// under the file lock: a second app could have retired this ID while
    /// the system asked the person for permission to read the value.
    pub(super) fn prepare(
        &self,
        project: &str,
        choice: Choice,
        body: Wiped,
        until_ms: u64,
    ) -> Result<(Wiped, Option<String>, Option<&'static str>), Trouble> {
        let action = if body.0.get("sendFirst").is_some() {
            "sendFirst"
        } else {
            "give"
        };
        let saving = choice.keep.is_some();
        let prepared = fill(Ok(self.clone()), body, action, project, choice)?;
        if let Some(id) = &prepared.1 {
            self.change(|entries| {
                let entry = entries
                    .iter_mut()
                    .find(|it| {
                        it.id == *id
                            && it.server == self.server
                            && it.project == project
                            && (if saving { it.pending } else { !it.removing })
                    })
                    .ok_or(Trouble::Gone)?;
                entry.until_ms = Some(entry.until_ms.unwrap_or_default().max(until_ms));
                Ok::<_, Trouble>(())
            })??;
        }
        Ok(prepared)
    }
}

impl KeptValues {
    /// Delete every local value before the first network call. Only an
    /// outstanding remote release or a store failure leaves a row to retry.
    pub(super) async fn remove_servers(
        &self,
        desk: &impl Revoke,
        ids: Vec<String>,
    ) -> Result<usize, Trouble> {
        let store = self.clone();
        let pending = tauri::async_runtime::spawn_blocking(move || {
            let _item = store.lock(SERVERS)?;
            let mut pending = Vec::new();
            for entry in store
                .read(SERVERS)?
                .into_iter()
                .filter(|it| it.removing && ids.contains(&it.id))
            {
                let deleted = entry.deleted
                    || store
                        .keystore
                        .remove(Item::Kept(&entry.store_key()))
                        .is_ok();
                let server = entry.server.ok_or(Trouble::Store)?;
                let kept = store.at(Some(server.clone()));
                let may_hold = entry.until_ms.is_some_and(|until| until > now_ms());
                if deleted && !may_hold {
                    kept.drop_entry(&entry.id)?;
                } else {
                    if deleted {
                        kept.edit(&entry.id, |it| {
                            it.pending = false;
                            it.deleted = true;
                        })?;
                    }
                    pending.push((server, entry.id, deleted, may_hold));
                }
            }
            Ok::<_, Trouble>(pending)
        })
        .await
        .map_err(|_| Trouble::Store)??;
        let mut left = 0;
        for (server, id, deleted, may_hold) in pending {
            if may_hold && desk.end_server(&server, &id).await {
                let kept = self.at(Some(server));
                tauri::async_runtime::spawn_blocking(move || {
                    if deleted {
                        kept.drop_entry(&id)
                    } else {
                        kept.edit(&id, |it| it.until_ms = None)
                    }
                })
                .await
                .map_err(|_| Trouble::Store)??;
                if deleted {
                    continue;
                }
            }
            left += 1;
        }
        Ok(left)
    }
}

pub(crate) async fn choices(server: Server, project: String) -> Result<Value, TeamError> {
    tauri::async_runtime::spawn_blocking(move || {
        KeptValues::open()?.at(Some(server)).listed(Some(project))
    })
    .await
    .map_err(|_| Trouble::Store)?
    .map_err(Into::into)
}

pub(crate) async fn give<F>(
    transport: &DureBackendTransportState,
    server: Server,
    target: (String, String),
    choice: Choice,
    body: Wiped,
    until_ms: u64,
    send: impl FnOnce(Wiped) -> F,
) -> Result<Value, TeamError>
where
    F: Future<Output = Result<Value, TeamError>> + Send,
{
    let kept = tauri::async_runtime::spawn_blocking(move || {
        KeptValues::open().map(|k| k.at(Some(server)))
    })
    .await
    .map_err(|_| Trouble::Store)??;
    kept.deliver(transport, target, choice, body, until_ms, send)
        .await
}

impl KeptValues {
    pub(super) async fn deliver<F>(
        self,
        desk: &impl Revoke,
        (project, agent): (String, String),
        choice: Choice,
        body: Wiped,
        until_ms: u64,
        send: impl FnOnce(Wiped) -> F,
    ) -> Result<Value, TeamError>
    where
        F: Future<Output = Result<Value, TeamError>> + Send,
    {
        if choice.entry.is_some() == choice.keep.is_some() || until_ms <= now_ms() {
            return Err(TeamError::not_allowed());
        }
        let saving = choice.keep.is_some();
        let store = self.clone();
        let (body, id, mut not_kept) = tauri::async_runtime::spawn_blocking(move || {
            store.prepare(&project, choice, body, until_ms)
        })
        .await
        .map_err(|_| Trouble::Store)??;
        let result = send(body).await;
        let confirmed = result.as_ref().is_ok_and(|answer| {
            answer["accepted"]["seq"].is_u64()
                || matches!(answer["cards"][0]["state"].as_str(), Some("held" | "used"))
        });
        if let Some(id) = id {
            let store = self.clone();
            let key = id.clone();
            let saved = tauri::async_runtime::spawn_blocking(move || {
                if !confirmed {
                    return Err(Trouble::Gone);
                }
                if saving {
                    store.promote(&key, None)?;
                }
                let _ = store.edit(&key, |it| {
                    it.last_given = Some(Given {
                        at_ms: now_ms(),
                        agent,
                    })
                });
                Ok(())
            })
            .await
            .unwrap_or(Err(Trouble::Store));
            if let Err(reason) = saved {
                if saving {
                    if confirmed {
                        not_kept = Some(reason.reason());
                    }
                    let _ = self.remove_servers(desk, vec![id]).await;
                }
            }
        }
        let mut answer = result?;
        if let Some(reason) = not_kept {
            answer["notKept"] = json!(reason);
        }
        Ok(answer)
    }
}
