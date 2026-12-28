//! Mail belongs to the signed desktop. Only account labels, stable IDs and
//! project choices reach Settings. Only approved reads reach the service.

mod accounts;
mod oauth;
mod relay;

use crate::app_sign_in::SystemSignIns;
use accounts::{Accounts, Result, STORAGE};
use dure_app::{app_sign_in::ConnectionId, ProjectIdV1};
use serde_json::{json, Value};
use std::sync::Mutex;
use tauri::{AppHandle, Manager, Webview};

struct Owner {
    accounts: Accounts<SystemSignIns>,
    _lock: std::fs::File,
}

#[derive(Default)]
pub(crate) struct Mail(Mutex<Option<Owner>>);

pub(crate) fn start(app: &AppHandle) {
    if relay::supported() {
        relay::start(app.clone());
    }
}

fn with_accounts<T>(
    app: &AppHandle,
    f: impl FnOnce(&mut Accounts<SystemSignIns>) -> Result<T>,
) -> Result<T> {
    let state = app.state::<Mail>();
    let mut guard = state.0.lock().map_err(|_| STORAGE)?;
    if guard.is_none() {
        let (root, _) = crate::app_home::app_root_resolution().map_err(|_| STORAGE)?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(root.join("mail.lock"))
            .map_err(|_| STORAGE)?;
        fs2::FileExt::try_lock_exclusive(&lock).map_err(|_| STORAGE)?;
        *guard = Some(Owner {
            accounts: Accounts::open(SystemSignIns::open())?,
            _lock: lock,
        });
    }
    let accounts = &mut guard.as_mut().ok_or(STORAGE)?.accounts;
    let before = accounts.revision;
    let result = f(accounts);
    if accounts.revision != before {
        relay::changed();
    }
    result
}

fn snapshot(app: &AppHandle) -> Vec<relay::Grant> {
    with_accounts(app, |book| {
        Ok(book
            .rows()
            .iter()
            .filter(|a| a.active())
            .map(|a| relay::Grant {
                connection_id: a.id.clone(),
                account: a.label(),
                projects: a.project_ids.clone(),
            })
            .collect())
    })
    .unwrap_or_default()
}

// The service call never holds the state lock. A grant or session change
// during the call discards even a successful result.
fn read<T>(
    app: &AppHandle,
    id: &ConnectionId,
    project: &ProjectIdV1,
    call: impl FnOnce(&[u8]) -> std::result::Result<T, oauth::Error>,
) -> Option<T> {
    let (revision, token) = with_accounts(app, |book| {
        let row = book.find(id)?;
        if !row.active() || !row.project_ids.contains(project) {
            return Err("unavailable");
        }
        Ok((book.revision, book.token(id)?))
    })
    .ok()?;
    let answer = call(&token);
    with_accounts(app, |book| {
        if revision != book.revision {
            return Err("unavailable");
        }
        if matches!(
            answer,
            Err(oauth::Error::Reconnect | oauth::Error::WrongAccount)
        ) {
            book.edit(id, |a| a.needs_sign_in = true)?;
        }
        answer.map_err(reason)
    })
    .ok()
}

fn get_thread(
    app: &AppHandle,
    id: &ConnectionId,
    project: &ProjectIdV1,
    thread: &str,
) -> Option<String> {
    read(app, id, project, |token| oauth::get_thread(token, thread))
}

fn search_threads(
    app: &AppHandle,
    id: &ConnectionId,
    project: &ProjectIdV1,
    query: &str,
) -> Option<Vec<oauth::Thread>> {
    read(app, id, project, |token| {
        oauth::search_threads(token, query)
    })
}

fn reason(error: oauth::Error) -> &'static str {
    match error {
        oauth::Error::Cancelled => "cancelled",
        oauth::Error::InvalidClient => "invalid_client",
        oauth::Error::Timeout => "timeout",
        oauth::Error::SignIn => "sign_in",
        oauth::Error::WrongAccount => "wrong_account",
        oauth::Error::Reconnect => "reconnect",
        oauth::Error::Unavailable => "unavailable",
    }
}

#[tauri::command]
pub(crate) fn mail_supported(webview: Webview) -> bool {
    crate::full_window::caller(&webview).is_some() && relay::supported()
}

async fn settings(
    app: AppHandle,
    webview: Webview,
    action: impl FnOnce(&AppHandle) -> Result<()> + Send + 'static,
) -> Result<Value> {
    if !mail_supported(webview) {
        return Err("unavailable");
    }
    tauri::async_runtime::spawn_blocking(move || {
        match action(&app) {
            Err("cancelled") => return Ok(Value::Null),
            other => other?,
        }
        with_accounts(&app, |book| {
            let connections: Vec<_> = book
                .rows()
                .iter()
                .map(|row| {
                    json!({
                        "id": row.id, "name": row.name, "address": row.address,
                        "projectIds": row.project_ids, "temporary": row.temporary,
                        "needsSignIn": row.needs_sign_in, "removing": row.removing
                    })
                })
                .collect();
            Ok(json!({"connections":connections}))
        })
    })
    .await
    .map_err(|_| "unavailable")?
}

#[tauri::command]
pub(crate) async fn mail_connections(app: AppHandle, webview: Webview) -> Result<Value> {
    settings(app, webview, |_| Ok(())).await
}

#[tauri::command]
pub(crate) async fn mail_connect(
    app: AppHandle,
    webview: Webview,
    name: Option<String>,
) -> Result<Value> {
    settings(app, webview, move |app| {
        with_accounts(app, |_| Ok(()))?;
        let auth = oauth::connect(app).map_err(reason)?;
        with_accounts(app, |book| book.connect(None, name, auth))
    })
    .await
}

#[tauri::command]
pub(crate) async fn mail_project(
    app: AppHandle,
    webview: Webview,
    id: ConnectionId,
    project_id: ProjectIdV1,
    allow: bool,
) -> Result<Value> {
    settings(app, webview, move |app| {
        with_accounts(app, |book| {
            if book.find(&id)?.removing {
                return Err(STORAGE);
            }
            book.edit(&id, |row| {
                if allow {
                    row.project_ids.insert(project_id);
                } else {
                    row.project_ids.remove(&project_id);
                }
            })
        })
    })
    .await
}

#[tauri::command]
pub(crate) async fn mail_reconnect(
    app: AppHandle,
    webview: Webview,
    id: ConnectionId,
) -> Result<Value> {
    settings(app, webview, move |app| {
        let token = with_accounts(app, |book| {
            if book.find(&id)?.removing {
                return Err(STORAGE);
            }
            book.token(&id)
        })?;
        let auth = oauth::reconnect(app, &token).map_err(reason)?;
        with_accounts(app, |book| book.connect(Some(&id), None, auth))
    })
    .await
}

#[tauri::command]
pub(crate) async fn mail_disconnect(
    app: AppHandle,
    webview: Webview,
    id: ConnectionId,
) -> Result<Value> {
    settings(app, webview, move |app| {
        with_accounts(app, |book| book.begin_removal(&id))?;
        // Leave an explicit retry row after either a service or store failure.
        let _ = with_accounts(app, |book| book.finish_removal(&id, oauth::revoke));
        Ok(())
    })
    .await
}
