//! Passwords and keys the person keeps on this computer for a project (#4625).
//!
//! The keystore holds each value under its entry's random ID. A list beside
//! it says what is kept: label, project and times, never the value or anything
//! made from it. Only this module reads a value back, after the person's
//! press, and it goes on to the backend the way a typed one does. A window gets
//! no value, and neither the backend, the command line nor a phone can ask.

use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use dure_backend_client::Wiped;
use dure_hub_protocol::secret::{label_ok, value_ok};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager as _, Webview};
use zeroize::Zeroizing;

use super::backend_hub::BackendHub;
use super::personal::{Failure, PersonalOperation};
use crate::dure_backend_transport::{alone::backend_program, DureBackendTransportState};
use crate::keystore::{Item, Keystore, KeystoreError};
use crate::team::commands::{caller, TeamError};

const LIST: &str = "kept-values.json";
// An older app ignores unknown entry fields. A separate list keeps it from
// offering a server's value to a local project with the same path.
const SERVERS: &str = "kept-server-values.json";
const SECRET: PersonalOperation = PersonalOperation::Secret;

mod server;
pub(crate) use server::{choices, give, Server};

/// One at a time, the backend's answer included: once a value is forgotten,
/// no give that began before it is still under way.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    /// Random, and new for each value: a replaced one never comes back.
    id: String,
    label: String,
    /// As the backend names the project of an agent.
    project: String,
    kept_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_given: Option<Given>,
    /// Not kept yet, or on its way out. It is never offered or given.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    removing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server: Option<Server>,
    /// Maximum local deadline of all possibly outstanding server grants.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    deleted: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Given {
    at_ms: u64,
    agent: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Trouble {
    /// The store is locked, refused or can't be reached.
    Store,
    /// Forgotten, replaced, or kept for another project.
    Gone,
    /// The agent is no longer in the project the person was shown.
    Moved,
    TooLong,
    /// The project has a kept value with this label.
    Taken,
    Invalid,
}

impl Trouble {
    fn reason(self) -> &'static str {
        match self {
            Self::Store => "kept_store",
            Self::Gone => "kept_gone",
            Self::Moved => "kept_moved",
            Self::TooLong => "kept_long",
            Self::Taken => "kept_taken",
            Self::Invalid => "kept_label",
        }
    }
}

impl From<KeystoreError> for Trouble {
    fn from(error: KeystoreError) -> Self {
        match error {
            KeystoreError::Missing => Self::Gone,
            KeystoreError::TooLong => Self::TooLong,
            KeystoreError::Exists | KeystoreError::Unavailable => Self::Store,
        }
    }
}

impl From<Trouble> for TeamError {
    fn from(trouble: Trouble) -> Self {
        Self::hosting(trouble.reason())
    }
}

#[derive(Clone)]
struct KeptValues {
    root: PathBuf,
    keystore: Keystore,
    server: Option<Server>,
}

impl KeptValues {
    fn open() -> Result<Self, Trouble> {
        let (root, _) = crate::app_home::app_root_resolution().map_err(|_| Trouble::Store)?;
        // Never the app's own store: that one may be a file.
        let keystore = Keystore::for_app_root(&root)?;
        Ok(Self {
            root,
            keystore,
            server: None,
        })
    }

    fn index(&self) -> &'static str {
        if self.server.is_some() {
            SERVERS
        } else {
            LIST
        }
    }

    fn read(&self, index: &str) -> Result<Vec<Entry>, Trouble> {
        match std::fs::read(self.root.join(index)) {
            Ok(bytes) => {
                let entries: Vec<Entry> =
                    serde_json::from_slice(&bytes).map_err(|_| Trouble::Store)?;
                if entries.iter().any(|e| {
                    e.server.is_some() != (index == SERVERS)
                        || e.id.len() != 32
                        || !e.id.bytes().all(|b| b.is_ascii_hexdigit())
                }) {
                    return Err(Trouble::Store);
                }
                Ok(entries)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            Err(_) => Err(Trouble::Store),
        }
    }

    fn list(&self) -> Result<Vec<Entry>, Trouble> {
        let mut entries = self.read(self.index())?;
        entries.retain(|it| it.server == self.server);
        Ok(entries)
    }

    /// Changes the list on the disk as a whole, one app at a time: two can share
    /// this folder. The lock is never held while a store or a backend is asked.
    fn change<T>(&self, change: impl FnOnce(&mut Vec<Entry>) -> T) -> Result<T, Trouble> {
        self.change_at(self.index(), change)
    }

    fn change_at<T>(
        &self,
        index: &str,
        change: impl FnOnce(&mut Vec<Entry>) -> T,
    ) -> Result<T, Trouble> {
        let _lock = self.lock().map_err(|_| Trouble::Store)?;
        let mut entries = self.read(index)?;
        let changed = change(&mut entries);
        let partial = self.root.join(format!("{index}.partial"));
        let _ = std::fs::remove_file(&partial);
        let write = || -> std::io::Result<()> {
            let mut file = dure_private_files::create_private_file(&partial)?;
            file.write_all(&serde_json::to_vec(&entries)?)?;
            file.sync_all()?;
            std::fs::rename(&partial, self.root.join(index))?;
            #[cfg(unix)]
            std::fs::File::open(&self.root)?.sync_all()?;
            Ok(())
        };
        write().map_err(|_| Trouble::Store)?;
        Ok(changed)
    }

    /// Let go when the file is closed.
    fn lock(&self) -> std::io::Result<std::fs::File> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(self.root.join(format!("{LIST}.lock")))?;
        fs2::FileExt::lock_exclusive(&file)?;
        Ok(file)
    }

    /// Keeps `value`. Its entry is on the list before the store has it, so a
    /// crash in between leaves something the person can remove.
    fn keep(&self, project: &str, label: &str, value: &str) -> Result<String, Trouble> {
        let label = label.trim();
        if !label_ok(label)
            || label == value
            || dure_team::redact::holds_known_key(label)
            || !value_ok(value.as_bytes())
        {
            return Err(Trouble::Invalid);
        }
        let same = |entry: &Entry| entry.project == project && entry.label == label;
        if self.list()?.iter().any(|it| same(it) && !it.removing) {
            return Err(Trouble::Taken);
        }
        let id = self.store(project, label, value)?;
        self.offer(&id, None)?;
        Ok(id)
    }

    /// Puts `value` in place of the one `id` names, which is ended.
    fn replace(&self, id: &str, value: &str) -> Result<Vec<String>, Trouble> {
        let entries = self.list()?;
        let old = entries.iter().find(|it| it.id == id && !it.removing);
        let old = old.ok_or(Trouble::Gone)?;
        if !value_ok(value.as_bytes()) || old.label == value {
            return Err(Trouble::Invalid);
        }
        let new = self.store(&old.project, &old.label, value)?;
        self.offer(&new, Some(id))?;
        Ok(vec![id.to_owned()])
    }

    /// Offers the stored `new` from now on and `old` no more, in one write, so
    /// that there are never two of them nor none. What another app changed
    /// since is looked at in that write.
    fn offer(&self, new: &str, old: Option<&str>) -> Result<(), Trouble> {
        let offered = self.change(|entries| {
            let is_old = |it: &Entry| Some(it.id.as_str()) == old && !it.removing;
            if old.is_some() && !entries.iter().any(is_old) {
                return Err(Trouble::Gone);
            }
            let added = entries.iter().find(|it| it.id == new);
            let added = added.ok_or(Trouble::Gone)?;
            let same = |it: &Entry| {
                it.project == added.project && it.server == added.server && it.label == added.label
            };
            if entries
                .iter()
                .any(|it| same(it) && !it.removing && !is_old(it))
            {
                return Err(Trouble::Taken);
            }
            for entry in entries.iter_mut() {
                if entry.id == new {
                    entry.removing = false;
                } else if Some(entry.id.as_str()) == old {
                    entry.removing = true;
                }
            }
            Ok(())
        });
        let offered = offered.and_then(|offered| offered);
        if offered.is_err() {
            let _ = self.drop_value(new);
        }
        offered
    }

    /// Stores `value`, not offered yet.
    fn store(&self, project: &str, label: &str, value: &str) -> Result<String, Trouble> {
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).map_err(|_| Trouble::Store)?;
        let id: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let entry = Entry {
            id: id.clone(),
            label: label.to_owned(),
            project: project.to_owned(),
            kept_at_ms: now_ms(),
            last_given: None,
            removing: true,
            server: self.server.clone(),
            until_ms: None,
            deleted: false,
        };
        let key = entry.store_key();
        self.change(|entries| entries.push(entry))?;
        if let Err(error) = self.keystore.add(Item::Kept(&key), value.as_bytes()) {
            let _ = self.drop_value(&id);
            return Err(error.into());
        }
        Ok(id)
    }

    fn edit(&self, id: &str, edit: impl FnOnce(&mut Entry)) -> Result<(), Trouble> {
        self.change(|entries| entries.iter_mut().find(|it| it.id == id).map(edit))?
            .ok_or(Trouble::Gone)
    }

    /// The value of an entry the agent's project still has.
    fn value(&self, id: &str, project: &str) -> Result<Zeroizing<Vec<u8>>, Trouble> {
        let entry = self
            .list()?
            .into_iter()
            .find(|it| it.id == id && it.project == project && !it.removing)
            .ok_or(Trouble::Gone)?;
        Ok(self.keystore.read(Item::Kept(&entry.store_key()))?)
    }

    /// Ends the entry's use at once, before anything that may fail.
    fn retire(&self, ended: impl Fn(&Entry) -> bool) -> Result<Vec<String>, Trouble> {
        self.change(|entries| {
            let ended = entries
                .iter_mut()
                .filter(|it| it.server == self.server && ended(it));
            ended
                .map(|entry| {
                    entry.removing = true;
                    entry.id.clone()
                })
                .collect()
        })
    }

    /// The entries that go when the app's project at `folder` does; `others`
    /// are the folders of those that stay.
    fn of_project(&self, folder: &str, others: &[String]) -> Result<Vec<String>, Trouble> {
        let entries = self.list()?;
        let project = project_of(folder);
        // Two projects of the app can be worktrees of one repository.
        if entries.is_empty() || others.iter().any(|other| project_of(other) == project) {
            return Ok(Vec::new());
        }
        // The folder may be gone, and Git with it.
        let git = Path::new(&project).join(".git");
        let of = |it: &&Entry| it.project == project || Path::new(&it.project) == git;
        Ok(entries.iter().filter(of).map(|it| it.id.clone()).collect())
    }

    fn drop_value(&self, id: &str) -> Result<(), Trouble> {
        if let Some(entry) = self.list()?.iter().find(|it| it.id == id) {
            self.keystore.remove(Item::Kept(&entry.store_key()))?;
        }
        self.drop_entry(id)
    }

    fn drop_entry(&self, id: &str) -> Result<(), Trouble> {
        self.change(|entries| entries.retain(|it| it.id != id))
    }
}

fn now_ms() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

/// Where values are kept, and the backend they are given through.
trait Desk: Clone + Send + 'static {
    fn store(&self) -> Result<KeptValues, Trouble>;
    fn server(&self, profile: &str) -> Result<Server, TeamError>;
    async fn end_server(&self, server: &Server, id: &str) -> bool;
    /// Asks this computer's backend, as the windows' own requests do.
    async fn ask(&self, body: Wiped) -> Result<Value, TeamError>;
}

impl Desk for AppHandle {
    fn store(&self) -> Result<KeptValues, Trouble> {
        KeptValues::open()
    }

    fn server(&self, profile: &str) -> Result<Server, TeamError> {
        self.state::<DureBackendTransportState>()
            .kept_server(profile)
    }

    async fn end_server(&self, server: &Server, id: &str) -> bool {
        self.state::<DureBackendTransportState>()
            .end_server_kept(server, id)
            .await
    }

    async fn ask(&self, mut body: Wiped) -> Result<Value, TeamError> {
        let failure = Failure::for_request(SECRET, &body.0);
        let hub = BackendHub::local(self).map_err(|_| TeamError::unreachable())?;
        hub.team(SECRET.name(), body.take())
            .await
            .map_err(|error| failure.of(error.wire_code()))
    }
}

/// The store can wait for the person, so nothing else waits for it.
async fn on_disk<T: Send + 'static>(
    desk: &impl Desk,
    act: impl FnOnce(&KeptValues) -> Result<T, Trouble> + Send + 'static,
) -> Result<T, Trouble> {
    let desk = desk.clone();
    tauri::async_runtime::spawn_blocking(move || act(&desk.store()?))
        .await
        .map_err(|_| Trouble::Store)?
}

/// What the backend says of the agent behind `target`: its project and name,
/// or its refusal as it gave it.
async fn agent_of(desk: &impl Desk, target: &Value) -> Result<Result<Agent, Value>, TeamError> {
    let body = json!({ "schemaVersion": 1, "preview": target, "kept": {} });
    let ready = desk.ask(Wiped::new(body)).await?;
    if ready["ready"] != true {
        return Ok(Err(ready));
    }
    let agent = ready["agentName"].as_str().unwrap_or_default().to_owned();
    let project = ready["project"].as_str().map(str::to_owned);
    Ok(Ok(Agent { agent, project }))
}

struct Agent {
    agent: String,
    project: Option<String>,
}

/// Whether the backend that gave no answer can't hold any kept value.
fn never_given(error: &TeamError) -> bool {
    // It is from before kept values, or this Windows app has no way yet to
    // prove its backend, which `request_alone` wants before a value goes out.
    error.because == Some("update") || (cfg!(windows) && backend_program().is_none())
}

/// Ends the open grants of `id` and takes its value out of the store. Each is
/// tried whatever became of the other, and the entry goes once both are done.
async fn remove(desk: &impl Desk, id: String) -> bool {
    let end = json!({ "schemaVersion": 1, "endKept": &id });
    let ended = match desk.ask(Wiped::new(end)).await {
        Ok(answer) => answer["ended"] == true,
        Err(error) => never_given(&error),
    };
    on_disk(desk, move |kept| {
        kept.keystore.remove(Item::Kept(&id))?;
        if ended {
            kept.drop_entry(&id)?;
        }
        Ok(ended)
    })
    .await
    .unwrap_or(false)
}

/// The project a folder of the app's belongs to, named as the backend does.
fn project_of(folder: &str) -> String {
    let folder = Path::new(folder);
    dure_git_checkout::locate_checkout(folder).map_or_else(
        |_| {
            std::fs::canonicalize(folder)
                .unwrap_or_else(|_| folder.to_path_buf())
                .to_string_lossy()
                .into_owned()
        },
        |checkout| checkout.git_common_dir,
    )
}

#[derive(Deserialize)]
#[serde(
    tag = "do",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum KeptRequest {
    /// Every entry, or with a target those of its agent's project.
    List {
        target: Option<Value>,
    },
    Add {
        folder: String,
        label: String,
        value: String,
    },
    Replace {
        id: String,
        value: String,
    },
    /// Also tries a removal again.
    Forget {
        id: String,
    },
    /// What goes with a project of the app; `others` are the folders of the
    /// projects that stay.
    ForgetProject {
        folder: String,
        others: Vec<String>,
        profile: Option<String>,
    },
}

/// Lists and changes what is kept. No answer holds a value.
#[tauri::command]
pub async fn kept_values(
    app: AppHandle,
    webview: Webview,
    request: KeptRequest,
) -> Result<Value, TeamError> {
    caller(&webview)?;
    manage(&app, request).await
}

async fn manage(desk: &impl Desk, request: KeptRequest) -> Result<Value, TeamError> {
    if let KeptRequest::List { target } = &request {
        let project = if let Some(target) = target {
            match agent_of(desk, target).await? {
                Ok(Agent {
                    project: Some(project),
                    ..
                }) => Some(project),
                _ => return Ok(json!({ "values": null })),
            }
        } else {
            None
        };
        return Ok(on_disk(desk, move |kept| kept.listed(project)).await?);
    }
    let _turn = TURN.lock().await;
    let (server, removed, mut left) = match request {
        KeptRequest::List { .. } => unreachable!(),
        KeptRequest::Add {
            folder,
            label,
            value,
        } => {
            let value = Zeroizing::new(value);
            on_disk(desk, move |kept| {
                kept.keep(&project_of(&folder), &label, &value)
            })
            .await?;
            (None, Vec::new(), 0)
        }
        KeptRequest::Replace { id, value } => {
            let value = Zeroizing::new(value);
            on_disk(desk, move |kept| {
                let server = kept.server_of(&id)?;
                let removed = kept.at(server.clone()).replace(&id, &value)?;
                Ok((server, removed, 0))
            })
            .await?
        }
        KeptRequest::Forget { id } => {
            on_disk(desk, move |kept| {
                let server = kept.server_of(&id)?;
                let removed = kept.at(server.clone()).retire(|it| it.id == id)?;
                Ok((server, removed, 0))
            })
            .await?
        }
        KeptRequest::ForgetProject {
            profile: Some(profile),
            folder,
            others,
        } => {
            if others.contains(&folder) {
                return Ok(json!({"removed":0,"left":0}));
            }
            // A reused profile can name a different server today. Report
            // unproved entries for manual removal in Settings.
            let server = desk.server(&profile).ok();
            on_disk(desk, move |kept| {
                let mut left = 0;
                let mut ids = Vec::new();
                for it in kept.read(SERVERS)? {
                    if it.project == folder
                        && it.server.as_ref().is_some_and(|s| s.profile == profile)
                    {
                        if it.server == server {
                            ids.push(it.id);
                        } else {
                            left += 1;
                        }
                    }
                }
                if !ids.is_empty() {
                    ids = kept.at(server.clone()).retire(|it| ids.contains(&it.id))?;
                }
                Ok((server, ids, left))
            })
            .await?
        }
        KeptRequest::ForgetProject {
            profile: None,
            folder,
            others,
        } => {
            on_disk(desk, move |kept| {
                let mut ids = kept.of_project(&folder, &others)?;
                if !ids.is_empty() {
                    ids = kept.retire(|it| ids.contains(&it.id))?;
                }
                Ok((None, ids, 0))
            })
            .await?
        }
    };
    let count = removed.len() + left;
    if let Some(server) = server.filter(|_| !removed.is_empty()) {
        left += server.remove(desk, removed).await?;
    } else {
        for id in removed {
            left += usize::from(!remove(desk, id).await);
        }
    }
    Ok(json!({ "removed": count - left, "left": left }))
}

/// What the person chose, and the project the page showed them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Choice {
    pub(crate) shown: String,
    pub(crate) entry: Option<String>,
    pub(crate) keep: Option<String>,
}

/// Puts the chosen value in `body`, or keeps the typed one there, with the
/// entry it has and why it has none. Nothing is stored or read once the agent
/// has left the project the person chose for, and the backend checks that
/// again as it takes the value, kept or not.
fn fill(
    kept: Result<KeptValues, Trouble>,
    mut body: Wiped,
    action: &str,
    project: &str,
    choice: Choice,
) -> Result<(Wiped, Option<String>, Option<&'static str>), Trouble> {
    if choice.shown != project {
        return Err(Trouble::Moved);
    }
    let payload = if body.0.get("action").is_some() {
        &mut body.0["action"]
    } else {
        &mut body.0
    };
    if !payload[action].is_object() {
        return Err(Trouble::Invalid);
    }
    let mut not_kept = None;
    let id = if let Some(id) = choice.entry {
        let value = kept?.value(&id, project)?;
        let text = std::str::from_utf8(&value).map_err(|_| Trouble::Store)?;
        payload[action]["value"] = json!(text);
        Some(id)
    } else {
        let label = choice.keep.unwrap_or_default();
        let value = payload[action]["value"].as_str().unwrap_or_default();
        // Not kept, it is still given as the person asked.
        kept.and_then(|kept| kept.keep(project, &label, value))
            .map_err(|trouble| not_kept = Some(trouble.reason()))
            .ok()
    };
    body.0["kept"] = json!({ "project": project });
    if let Some(id) = &id {
        body.0["kept"]["entry"] = json!(id);
    }
    Ok((body, id, not_kept))
}

/// Gives an agent a kept value, or the typed one in `body` while keeping it.
/// `body` is the window's `give` or `sendFirst` as `hub_personal` takes it,
/// without a value for a kept one, and `shown` the project it had on the page.
#[tauri::command]
pub async fn kept_value_give(
    app: AppHandle,
    webview: Webview,
    body: Value,
    shown: String,
    entry: Option<String>,
    keep: Option<String>,
) -> Result<Value, TeamError> {
    let body = Wiped::new(body);
    caller(&webview)?;
    hand_over(&app, body, Choice { shown, entry, keep }).await
}

async fn hand_over(desk: &impl Desk, body: Wiped, choice: Choice) -> Result<Value, TeamError> {
    let action: &'static str = if body.0.get("give").is_some() {
        "give"
    } else {
        "sendFirst"
    };
    let target = match action {
        "give" => json!({
            "conversation": body.0["give"]["conversation"], "seq": body.0["give"]["seq"],
        }),
        _ => body.0["sendFirst"]["target"].clone(),
    };
    if !body.0[action].is_object() || choice.entry.is_some() == choice.keep.is_some() {
        return Err(TeamError::not_allowed());
    }
    let _turn = TURN.lock().await;
    let (agent, project) = match agent_of(desk, &target).await? {
        Ok(Agent { agent, project }) => (agent, project.ok_or(Trouble::Moved)?),
        Err(refusal) => return Ok(refusal),
    };
    let typed = choice.keep.is_some();
    let store = desk.clone();
    let filled = tauri::async_runtime::spawn_blocking(move || {
        fill(store.store(), body, action, &project, choice)
    });
    let (body, id, not_kept) = filled.await.map_err(|_| Trouble::Store)??;
    let answer = desk.ask(body).await;
    let took = |answer: &Value| !answer["given"].is_null() || !answer["accepted"].is_null();
    // Refused, or nobody knows: what was typed for it is not kept, and any hold
    // of it ends. The person gives it again.
    if let Some(id) = id
        .clone()
        .filter(|_| typed && !answer.as_ref().is_ok_and(took))
    {
        let retired = id.clone();
        let _ = on_disk(desk, move |kept| kept.retire(|it| it.id == retired)).await;
        remove(desk, id).await;
    }
    let mut answer = answer?;
    if let Some(reason) = not_kept {
        answer["notKept"] = json!(reason);
    }
    if let Some(id) = id.filter(|_| took(&answer)) {
        let at_ms = now_ms();
        // The value is given whether or not that can be written down.
        let _ = on_disk(desk, move |kept| {
            kept.edit(&id, |it| it.last_given = Some(Given { at_ms, agent }))
        })
        .await;
    }
    Ok(answer)
}

#[cfg(test)]
#[path = "kept_values_tests.rs"]
mod tests;
