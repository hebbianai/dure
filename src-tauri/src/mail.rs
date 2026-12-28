//! Mail belongs to the signed desktop. Only account labels, stable IDs and
//! project choices reach Settings. Only approved reads reach the service.

mod accounts;
mod oauth;
mod relay;

use crate::app_sign_in::SystemSignIns;
use accounts::{Accounts, Result, STORAGE};
use dure_app::app_sign_in::ConnectionIdV1;
use relay::Answer;
use serde_json::{json, Value};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, Webview};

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
    access(app, relay::changed, f)
}

fn access<T>(
    app: &AppHandle,
    notify: impl FnOnce(),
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
        notify();
        let _ = app.emit("mail-connections-changed", ());
    }
    result
}

fn snapshot(app: &AppHandle) -> Result<Vec<relay::Grant>> {
    with_accounts(app, |book| {
        Ok(book
            .rows()
            .iter()
            .filter(|a| a.active())
            .map(|a| relay::Grant {
                connection_id: a.id.clone(),
                account: a.label(),
                projects: a.projects.clone(),
            })
            .collect())
    })
}

// The service call never holds the state lock. A grant or session change
// during the call discards even a successful result.
fn read(
    app: &AppHandle,
    id: &ConnectionIdV1,
    project: &relay::Project,
    call: impl FnOnce(&[u8]) -> std::result::Result<Answer, oauth::Error>,
) -> Answer {
    // The relay itself writes an expiration refusal before dropping its
    // registration. Waking it here would cancel that reply. Settings
    // changes still interrupt a read immediately.
    let loaded = access(
        app,
        || {},
        |book| {
            let row = book.find(id)?;
            if !row.active() || !row.projects.contains(project) {
                return Err("unavailable");
            }
            Ok((book.revision, book.token(id)?))
        },
    );
    let (revision, token) = match loaded {
        Ok(pair) => pair,
        Err("unavailable") => return Answer::Unavailable,
        Err(_) => return Answer::Retry,
    };
    let answer = call(&token);
    access(
        app,
        || {},
        |book| {
            if revision != book.revision {
                return Err("unavailable");
            }
            Ok(match answer {
                Ok(response) => response,
                Err(oauth::Error::Reconnect | oauth::Error::WrongAccount) => {
                    book.edit(id, |a| a.needs_sign_in = true)?;
                    Answer::Unavailable
                }
                Err(oauth::Error::TooLong) => Answer::TooLong,
                Err(_) => Answer::Retry,
            })
        },
    )
    .unwrap_or(Answer::Retry)
}

fn get_thread(
    app: &AppHandle,
    id: &ConnectionIdV1,
    project: &relay::Project,
    thread: &str,
) -> Answer {
    read(app, id, project, |token| {
        oauth::get_thread(token, thread).map(Answer::Messages)
    })
}

fn search_threads(
    app: &AppHandle,
    id: &ConnectionIdV1,
    project: &relay::Project,
    query: &str,
) -> Answer {
    read(app, id, project, |token| {
        oauth::search_threads(token, query).map(Answer::Threads)
    })
}

fn reason(error: oauth::Error) -> &'static str {
    match error {
        oauth::Error::Cancelled => "cancelled",
        oauth::Error::InvalidClient => "invalid_client",
        oauth::Error::TooLong => "too_long",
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
        let missing = match action(&app) {
            Err("cancelled") => return Ok(Value::Null),
            Err("missing_sign_in") => true,
            other => { other?; false },
        };
        with_accounts(&app, |book| {
            let connections: Vec<_> = book
                .rows()
                .iter()
                .map(|row| {
                    json!({
                        "id": row.id, "name": row.name, "address": row.address,
                        "projects": row.projects, "temporary": row.temporary,
                        "needsSignIn": row.needs_sign_in, "removing": row.removing, "unsaved": row.unsaved
                    })
                })
                .collect();
            Ok(json!({"connections":connections,"missingSignIn":missing}))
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
pub(crate) async fn mail_projects(webview: Webview) -> Result<Value> {
    if !mail_supported(webview) {
        return Err("unavailable");
    }
    let projects = relay::projects()
        .await
        .ok_or("unavailable")?
        .into_iter()
        .map(|(project, name)| json!({"project":project,"name":name}))
        .collect::<Vec<_>>();
    Ok(json!({"projects":projects,"complete":true}))
}

#[tauri::command]
pub(crate) async fn mail_project(
    app: AppHandle,
    webview: Webview,
    id: ConnectionIdV1,
    project: relay::Project,
    allow: bool,
) -> Result<Value> {
    if allow
        && (crate::full_window::caller(&webview).is_none()
            || !relay::supported()
            || !relay::projects()
                .await
                .ok_or("unavailable")?
                .iter()
                .any(|(item, _)| item == &project))
    {
        return Err("unavailable");
    }
    settings(app, webview, move |app| {
        with_accounts(app, |book| {
            let row = book.find(&id)?;
            if row.removing || row.unsaved {
                return Err(STORAGE);
            }
            if allow {
                book.edit(&id, |row| {
                    row.projects.insert(project);
                })
            } else {
                book.restrict(&id, |row| {
                    row.projects.remove(&project);
                })
            }
        })?;
        if !allow {
            let _ = with_accounts(app, |book| book.save_restrictions(&id));
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub(crate) async fn mail_reconnect(
    app: AppHandle,
    webview: Webview,
    id: ConnectionIdV1,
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
    id: ConnectionIdV1,
) -> Result<Value> {
    settings(app, webview, move |app| {
        with_accounts(app, |book| book.begin_removal(&id))?;
        persist_restriction(app, &id)
    })
    .await
}

#[tauri::command]
pub(crate) async fn mail_retry(
    app: AppHandle,
    webview: Webview,
    id: ConnectionIdV1,
) -> Result<Value> {
    settings(app, webview, move |app| persist_restriction(app, &id)).await
}

// Keep a retry row on an inconclusive service or storage failure. The
// account is already disabled, so a slow service never blocks other reads.
fn persist_restriction(app: &AppHandle, id: &ConnectionIdV1) -> Result<()> {
    let ready = with_accounts(app, |book| {
        book.save_restrictions(id)?;
        let row = book.find(id)?;
        if !row.removing {
            return Ok(None);
        }
        Ok(Some((row.revoked, book.revocation(id)?)))
    });
    let Ok(Some((revoked, token))) = ready else {
        return Ok(());
    };
    let missing = !revoked && token.is_none();
    if token.is_some_and(|bytes| oauth::revoke(&bytes).is_err()) {
        return Ok(());
    }
    let _ = with_accounts(app, |book| book.finish_removal(id));
    if missing {
        return Err("missing_sign_in");
    }
    Ok(())
}
