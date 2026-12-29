//! App access belongs to the signed desktop. Only account labels, stable IDs and
//! project choices reach Settings. Only approved reads reach the service.

mod accounts;
mod oauth;
mod relay;

use crate::app_sign_in::SystemSignIns;
use accounts::{Accounts, Result, STORAGE};
use dure_app::app_sign_in::{
    relay::{ActionV1 as Action, QueryV1 as Query, ServiceV1 as Service},
    ConnectionIdV1,
};
use relay::Answer;
use serde_json::{json, Value};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, Webview};

// Never exchange the same refresh token twice or
// revoke its predecessor while the replacement is being saved.
static RENEWAL: Mutex<()> = Mutex::new(());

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
                service: a.service,
                connection_id: a.id.clone(),
                account: a.label(),
                address: (a.service == Service::Custom).then(|| a.address.clone()),
                projects: a.projects.clone(),
            })
            .collect())
    })
}

// The service call never holds the state lock. A grant or session change
// during the call discards even a successful result.
fn read(app: &AppHandle, query: Query) -> Answer {
    let id = &query.connection_id;
    let service = query.action.service();
    let mut revision = None;
    let mut load_failure = Answer::Retry;
    let prepare = |force| {
        let _guard = match service {
            Service::Mail => None,
            Service::Issues | Service::Custom => {
                Some(RENEWAL.lock().map_err(|_| oauth::Error::Unavailable)?)
            }
        };
        let (before, token) = access(
            app,
            || {},
            |book| {
                if revision.is_some_and(|previous| previous != book.revision) {
                    return Err("unavailable");
                }
                book.for_read(id, service, &query.project)
            },
        )
        .map_err(|cause| {
            if cause == "unavailable" {
                load_failure = Answer::Unavailable;
            }
            oauth::Error::Unavailable
        })?;
        revision = Some(before);
        let renewed = match service {
            Service::Mail => return Ok(token),
            Service::Issues => oauth::refresh_issues(&token, force)?,
            Service::Custom => oauth::custom::refresh(&token, force)?,
        };
        let Some(fresh) = renewed else {
            return Ok(token);
        };
        // A concurrent project change cancels this request but the rotated
        // grant must survive for the next read or a pending revocation.
        access(
            app,
            || {},
            |book| {
                let unchanged = book.revision == before;
                if book.renew(id, fresh).is_err() && !book.find(id)?.renewal_pending() {
                    return Err(STORAGE);
                }
                if !unchanged || !book.find(id)?.permits(service, &query.project) {
                    return Err("unavailable");
                }
                revision = Some(book.revision);
                book.token(id)
            },
        )
        .map_err(|_| oauth::Error::Unavailable)
    };
    let answer = with_token(
        service,
        prepare,
        |token: zeroize::Zeroizing<Vec<u8>>| match &query.action {
            Action::Read(thread) => oauth::get_thread(&token, thread).map(Answer::Messages),
            Action::Search(text) => oauth::search_threads(&token, text).map(Answer::Threads),
            action @ (Action::ListTools | Action::CallTool { .. }) => {
                oauth::custom::read(&token, action)
            }
            action => oauth::read_issues(&token, action).map(Answer::Issues),
        },
    );
    let Some(revision) = revision else {
        return load_failure;
    };
    finish(app, id, revision, answer)
}

// Only an unauthorized resource response merits one forced exchange.
// Never retry a failed token exchange or a workspace mismatch.
fn with_token<T>(
    service: Service,
    mut prepare: impl FnMut(bool) -> std::result::Result<T, oauth::Error>,
    mut call: impl FnMut(T) -> std::result::Result<Answer, oauth::Error>,
) -> std::result::Result<Answer, oauth::Error> {
    match call(prepare(false)?) {
        Err(oauth::Error::Reconnect) if !service.is_mail() => call(prepare(true)?),
        other => other,
    }
}

fn finish(
    app: &AppHandle,
    id: &ConnectionIdV1,
    revision: u64,
    answer: std::result::Result<Answer, oauth::Error>,
) -> Answer {
    // The relay writes the expiration refusal before dropping its registration.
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

fn reason(error: oauth::Error) -> &'static str {
    match error {
        oauth::Error::InvalidAddress => "custom_invalid_address",
        oauth::Error::NoSelfRegistration => "custom_no_self_registration",
        oauth::Error::NoReadOnlyTools => "custom_no_read_only_tools",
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
                        "service":row.service, "renewalPending": row.renewal_pending(),
                        "id": row.id, "name": row.name, "address": row.address,
                        "projects": row.projects, "temporary": row.temporary,
                        "needsSignIn": row.needs_sign_in, "removing": row.removing, "unsaved": row.unsaved
                    })
                })
                .collect();
            Ok(json!({"connections":connections,"missingSignIn":missing,"issuesHost":oauth::ISSUES_HOST}))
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
        with_accounts(app, |book| book.connect(Service::Mail, None, name, auth))
    })
    .await
}

fn sign_in_issues(app: &AppHandle, previous: Option<&ConnectionIdV1>) -> Result<()> {
    let confirmed = if let Some(id) = previous {
        // An expired access token can still have a valid refresh grant.
        // Keep the old row for retry until the service confirms revocation.
        let _guard = RENEWAL.lock().map_err(|_| STORAGE)?;
        let token = with_accounts(app, |book| {
            let row = book.find(id)?;
            if row.service != Service::Issues || !row.needs_sign_in || row.removing {
                return Err("unavailable");
            }
            book.token(id)
        })?;
        oauth::revoke_issues(&token).map_err(reason)?
    } else {
        true
    };
    let auth = oauth::connect_issues(app).map_err(reason)?;
    let issued = auth.token.clone();
    let result = with_accounts(app, |book| {
        book.connect(Service::Issues, previous, None, auth)
    });
    if result.is_err() {
        let _ = oauth::revoke_issues(&issued);
    } else if !confirmed {
        return Err("missing_sign_in");
    }
    result
}

#[tauri::command]
pub(crate) async fn issues_connect(app: AppHandle, webview: Webview) -> Result<Value> {
    settings(app, webview, |app| {
        with_accounts(app, |book| {
            if book.rows().iter().any(|row| row.service == Service::Issues) {
                return Err("duplicate");
            }
            Ok(())
        })?;
        sign_in_issues(app, None)
    })
    .await
}

#[tauri::command]
pub(crate) async fn custom_connect(
    app: AppHandle,
    webview: Webview,
    address: String,
) -> Result<Value> {
    settings(app, webview, move |app| sign_in_custom(app, &address, None)).await
}

fn sign_in_custom(app: &AppHandle, raw: &str, previous: Option<&ConnectionIdV1>) -> Result<()> {
    let (address, host) = oauth::custom::parse_custom_address(raw).map_err(reason)?;
    if let Some(id) = previous {
        let _guard = RENEWAL.lock().map_err(|_| STORAGE)?;
        let token = with_accounts(app, |book| {
            let row = book.find(id)?;
            if row.service != Service::Custom
                || !row.needs_sign_in
                || row.removing
                || row.address != address.as_str()
            {
                return Err("unavailable");
            }
            book.token(id)
        })?;
        oauth::custom::revoke(&token).map_err(reason)?;
    } else {
        with_accounts(app, |book| {
            book.check_new(Service::Custom, address.as_str())
        })?;
    }
    let (auth, name) = oauth::custom::connect(app, address, host).map_err(reason)?;
    let issued = auth.token.clone();
    let result = with_accounts(app, |book| {
        book.connect(Service::Custom, previous, Some(name), auth)
    });
    if result.is_err() {
        let _ = oauth::custom::revoke(&issued);
    }
    result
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
            if row.removing || row.unsaved || (allow && !row.service.is_mail() && row.needs_sign_in)
            {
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
        let target = with_accounts(app, |book| {
            let row = book.find(&id)?;
            if row.removing || row.unsaved {
                return Err(STORAGE);
            }
            if !row.service.is_mail() && !row.needs_sign_in {
                return Err("duplicate");
            }
            Ok((row.service, row.address.clone()))
        })?;
        match target {
            (Service::Issues, _) => return sign_in_issues(app, Some(&id)),
            (Service::Custom, address) => return sign_in_custom(app, &address, Some(&id)),
            (Service::Mail, _) => {}
        }
        let token = with_accounts(app, |book| book.token(&id))?;
        let auth = oauth::reconnect(app, &token).map_err(reason)?;
        with_accounts(app, |book| {
            book.connect(Service::Mail, Some(&id), None, auth)
        })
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
    // Persist the disabled row before waiting on any network operation.
    let Ok(service) = with_accounts(app, |book| book.persist_restriction(id)) else {
        return Ok(());
    };
    let _guard = match service {
        Service::Mail => None,
        Service::Issues | Service::Custom => Some(RENEWAL.lock().map_err(|_| STORAGE)?),
    };
    let ready = with_accounts(app, |book| {
        book.save_renewal(id)?;
        let row = book.find(id)?;
        if !row.removing {
            return Ok(None);
        }
        Ok(Some((row.revoked, book.revocation(id)?)))
    });
    let Ok(Some((revoked, token))) = ready else {
        return Ok(());
    };
    let confirmed = match token {
        None => Ok(revoked),
        Some(bytes) => match service {
            Service::Mail => oauth::revoke(&bytes).map(|()| true),
            Service::Issues => oauth::revoke_issues(&bytes),
            Service::Custom => oauth::custom::revoke(&bytes),
        },
    };
    let Ok(confirmed) = confirmed else {
        return Ok(());
    };
    let _ = with_accounts(app, |book| book.finish_removal(id));
    if !confirmed {
        return Err("missing_sign_in");
    }
    Ok(())
}

#[test]
fn a_tracker_unauthorized_response_gets_one_renewal_but_an_exchange_failure_gets_none() {
    use oauth::Error;
    let mut attempts = vec![];
    let result = with_token(
        Service::Issues,
        |force| {
            attempts.push(force);
            Ok(force)
        },
        |fresh| {
            if fresh {
                Ok(Answer::Issues(vec![]))
            } else {
                Err(Error::Reconnect)
            }
        },
    );
    assert!(matches!(result, Ok(Answer::Issues(_))));
    assert_eq!(attempts, [false, true]);
    for (service, exchange_fails, expected) in [
        (Service::Issues, false, 2),
        (Service::Issues, true, 1),
        (Service::Custom, false, 2),
        (Service::Custom, true, 1),
        (Service::Mail, false, 1),
    ] {
        let mut exchanges = 0;
        let result = with_token(
            service,
            |_| {
                exchanges += 1;
                if exchange_fails {
                    Err(Error::Reconnect)
                } else {
                    Ok(())
                }
            },
            |()| Err(Error::Reconnect),
        );
        assert!(matches!(result, Err(Error::Reconnect)));
        assert_eq!(exchanges, expected);
    }
}
