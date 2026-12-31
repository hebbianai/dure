//! Server values never leave the desktop store except on the dedicated
//! connection for the verified project. Revocation uses that same identity.
use super::*;
use sha2::{Digest as _, Sha256};
use std::future::Future;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Server {
    pub profile: String,
    pub identity: String,
    pub computer: String,
}

impl PartialEq for Server {
    fn eq(&self, other: &Self) -> bool {
        self.profile == other.profile && self.identity == other.identity
    }
}
impl Eq for Server {}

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
                let mut row = json!(entry);
                if let Some(server) = server {
                    row["computer"] = json!(server.computer);
                    if let Some(until) = until.filter(|until| entry.removing && *until > now_ms()) {
                        row["pendingUntilMs"] = json!(until);
                    }
                }
                row
            })
            .collect();
        let mut shown = json!({"project":project, "values":values});
        if let Some(server) = &self.server {
            shown["computer"] = json!(server.computer);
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
        let prepared = fill(Ok(self.clone()), body, action, project, choice)?;
        if let Some(id) = &prepared.1 {
            self.change(|entries| {
                let entry = entries
                    .iter_mut()
                    .find(|it| {
                        it.id == *id
                            && it.server == self.server
                            && it.project == project
                            && !it.removing
                    })
                    .ok_or(Trouble::Gone)?;
                entry.until_ms = Some(entry.until_ms.unwrap_or_default().max(until_ms));
                Ok::<_, Trouble>(())
            })??;
        }
        Ok(prepared)
    }
}

impl Server {
    /// First delete every value here, including when the server is away.
    /// Keep enough to retry the remote step after restarting the app.
    pub(super) async fn remove(self, desk: &impl Desk, ids: Vec<String>) -> Result<usize, Trouble> {
        let pending = on_disk(desk, {
            let server = self.clone();
            move |kept| {
                let kept = kept.at(Some(server));
                let mut pending = Vec::new();
                for entry in kept
                    .list()?
                    .into_iter()
                    .filter(|it| it.removing && ids.contains(&it.id))
                {
                    let deleted = entry.deleted
                        || kept.keystore.remove(Item::Kept(&entry.store_key())).is_ok();
                    let may_hold = entry.until_ms.is_some_and(|until| until > now_ms());
                    if deleted && !may_hold {
                        kept.drop_entry(&entry.id)?;
                    } else {
                        if deleted {
                            kept.edit(&entry.id, |it| it.deleted = true)?;
                        }
                        pending.push((entry.id, deleted, may_hold));
                    }
                }
                Ok(pending)
            }
        })
        .await?;
        let mut left = 0;
        for (id, deleted, may_hold) in pending {
            if may_hold && desk.end_server(&self, &id).await {
                let server = self.clone();
                on_disk(desk, move |kept| {
                    let kept = kept.at(Some(server));
                    if deleted {
                        kept.drop_entry(&id)
                    } else {
                        kept.edit(&id, |it| it.until_ms = None)
                    }
                })
                .await?;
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
    server: Server,
    project: String,
    agent: String,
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
    let _turn = TURN.lock().await;
    let (store, (body, id, not_kept)) = tauri::async_runtime::spawn_blocking(move || {
        let kept = KeptValues::open()?.at(Some(server));
        let prepared = kept.prepare(&project, choice, body, until_ms)?;
        Ok::<_, Trouble>((kept, prepared))
    })
    .await
    .map_err(|_| Trouble::Store)??;
    let mut answer = send(body).await?;
    if let Some(reason) = not_kept {
        answer["notKept"] = json!(reason);
    }
    if let Some(id) = id.filter(|_| {
        answer["accepted"]["seq"].is_u64()
            || matches!(answer["cards"][0]["state"].as_str(), Some("held" | "used"))
    }) {
        let at_ms = now_ms();
        let _ = tauri::async_runtime::spawn_blocking(move || {
            store.edit(&id, |it| it.last_given = Some(Given { at_ms, agent }))
        })
        .await;
    }
    Ok(answer)
}
