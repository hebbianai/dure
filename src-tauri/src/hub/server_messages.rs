//! What agents on a server say to the person, for the phones of this computer's
//! hub (`dure_phone_hub::screen_link::server_messages`, #2824).
//!
//! A phone asks as a window of this app does: the same list says what may go to
//! a server, and what comes back is read and made fit to show in the same way
//! ([`server_workspace`](super::server_workspace)). The server's status says
//! whether it supports messages and who the person is there. Only opening a
//! conversation may create the workspace before it names a person.

use std::sync::Arc;
use std::time::Duration;

use dure_phone_hub::agent_chat::{BackendFailure, ChatChanges};
use dure_phone_hub::layout::LayoutState;
use dure_phone_hub::permission::{Asks, PhonePermission};
use dure_phone_hub::personal::not_served;
use dure_phone_hub::screen_link::server_messages::ServerMessages;
use dure_team::frame::Cursor;
use dure_team::host::feature::{CONVERSATIONS_ASK, SEARCH};
use dure_team::host::{Answer, MAX_PAGE_ITEMS};
use dure_team::id::PrincipalId;
use serde_json::{json, Value};
use tauri::AppHandle;

use super::backend_hub::{PhoneHubRequests, ProfileBackend};
use super::desktop_host::wait_for;
use super::personal::PersonalOperation;
use super::server_workspace::{Backend, MESSAGE_FEATURES};
use crate::dure_backend_transport::now_ms;
use crate::team::commands::TeamError;

/// What a backend offers that keeps what its agents say to the person, and lists
/// it, by the names in its status: what this computer's own has to offer too.
const NEEDED: [&str; 2] = ["kept_notices.v1", "conversations.recent.v1"];

/// The servers this app reaches.
pub struct AppServers {
    pub app: AppHandle,
    /// What the main window published: each server, and the profile that
    /// reaches its backend.
    pub layout: Arc<LayoutState>,
}

impl AppServers {
    fn server(
        &self,
        host_id: &str,
        permission: Option<PhonePermission>,
    ) -> Result<Server<ProfileBackend>, BackendFailure> {
        let profile = self.layout.backend_of(host_id).ok_or_else(not_served)?;
        let requests = ProfileBackend::new(&self.app, &profile).permitted_by(permission);
        Ok(Server { profile, requests })
    }
}

impl ServerMessages for AppServers {
    fn request(
        &self,
        host_id: &str,
        operation: &str,
        body: Value,
        within: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        let operation = asked(operation)?;
        let server = self.server(host_id, asks.permission())?;
        wait_for(within, async move { server.ask(operation, body).await })
    }

    fn changes(&self, host_id: &str, within: Duration) -> Result<ChatChanges, BackendFailure> {
        let server = self.server(host_id, None)?;
        let (server, from) = wait_for(within, async move {
            let from = server.beginning().await?;
            Ok((server, from))
        })?;
        Ok(ChatChanges::told(|tell| {
            Following(tauri::async_runtime::spawn(async move {
                server.follow(from, || tell.changed()).await;
            }))
        }))
    }
}

/// A watch on a server, which ends with the phone's.
struct Following(tauri::async_runtime::JoinHandle<()>);

impl Drop for Following {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The operations a phone asks of a server.
fn asked(operation: &str) -> Result<PersonalOperation, BackendFailure> {
    [
        PersonalOperation::Query,
        PersonalOperation::Command,
        PersonalOperation::Open,
    ]
    .into_iter()
    .find(|known| known.name() == operation)
    .ok_or_else(not_served)
}

/// One server's backend, which `requests` reaches.
struct Server<R> {
    profile: String,
    requests: R,
}

impl<R: PhoneHubRequests> Server<R> {
    /// The answer to `operation`, as a window of this app would be given it.
    async fn ask(
        &self,
        operation: PersonalOperation,
        mut body: Value,
    ) -> Result<Value, BackendFailure> {
        // Each request says it itself.
        if let Some(body) = body.as_object_mut() {
            body.remove("schemaVersion");
        }
        let (backend, personal) = self.backend(operation).await?;
        // The hub can search its own messages even when a linked server
        // cannot. Distinguish that server from one with no workspace yet.
        if operation == PersonalOperation::Query
            && body.pointer("/query/read").and_then(Value::as_str) == Some("search")
            && !offers(&personal, SEARCH)
        {
            return Ok(json!({ "schemaVersion": 1, "refused": { "reason": "unsupported" } }));
        }
        // An older server without conversations.ask.v1 does not deny unknown
        // fields on Command::Post and would silently drop `answers`, turning a
        // targeted reply into a plain message (#4837). Refuse it here instead.
        if operation == PersonalOperation::Command
            && body.pointer("/command/answers").is_some()
            && !offers(&personal, CONVERSATIONS_ASK)
        {
            return Err(BackendFailure {
                private_kinds: None,
                code: "team_request_invalid".to_string(),
                message: "The server does not take answers".to_string(),
            });
        }
        // The phone may be newer than this app, and the server older: what
        // one of them doesn't know is left out, and the question still goes.
        if let Some(body) = body.as_object_mut() {
            if let Some(asked) = body.remove("reads") {
                let reads: Vec<_> = MESSAGE_FEATURES
                    .into_iter()
                    .filter(|feature| {
                        let named = asked.as_array().is_some_and(|names| {
                            names.iter().any(|name| name.as_str() == Some(*feature))
                        });
                        named && offers(&personal, feature)
                    })
                    .collect();
                if !reads.is_empty() {
                    body.insert("reads".to_owned(), json!(reads));
                }
            }
        }
        backend
            .ask(&self.requests, operation, &body, now)
            .await
            .map_err(why)
    }

    /// A window can open the first conversation without knowing the person
    /// yet. All other operations must wait for the workspace to exist. With it
    /// comes what the server says of its messages.
    async fn backend(
        &self,
        operation: PersonalOperation,
    ) -> Result<(Backend, Value), BackendFailure> {
        let unasked = Backend::server(&self.profile, None);
        let mut status = unasked
            .ask(&self.requests, PersonalOperation::Status, &json!({}), now)
            .await
            .map_err(why)?;
        let person = keeps(&status["personal"])?;
        if person.is_none() && operation != PersonalOperation::Open {
            return Err(not_served());
        }
        let backend = Backend::server(&self.profile, person);
        Ok((backend, status["personal"].take()))
    }

    /// From where on a watch that begins now follows what happens there.
    async fn beginning(&self) -> Result<Cursor, BackendFailure> {
        let (backend, _) = self.backend(PersonalOperation::Watch).await?;
        self.look(&backend, None).await.map(|(cursor, _)| cursor)
    }

    /// Tells of everything after `from` until nobody listens or the server can't
    /// be asked any more. The phone then watches again.
    async fn follow(&self, mut from: Cursor, tell: impl Fn() -> bool) {
        let backend = Backend::server(&self.profile, None);
        while let Ok((next, happened)) = self.look(&backend, Some(from)).await {
            if happened && !tell() {
                return;
            }
            from = next;
        }
    }

    /// What happened since `from`, which the server waits for a few seconds, and
    /// where to go on.
    async fn look(
        &self,
        backend: &Backend,
        from: Option<Cursor>,
    ) -> Result<(Cursor, bool), BackendFailure> {
        let mut body = json!({ "limit": MAX_PAGE_ITEMS });
        if let Some(from) = from {
            body["cursor"] = json!(from);
        }
        let mut looked = backend
            .ask(&self.requests, PersonalOperation::Watch, &body, now)
            .await
            .map_err(why)?;
        match serde_json::from_value(looked["answer"].take()) {
            Ok(Answer::Watched(watched)) => {
                let happened = watched.gap || !watched.events.is_empty();
                Ok((watched.cursor, happened))
            }
            // It refused: nothing there can be followed.
            _ => Err(unreachable()),
        }
    }
}

fn now() -> Result<i64, TeamError> {
    now_ms().map_err(|_| TeamError::unreachable())
}

/// Whether a server that says `personal` of its messages lists `feature`.
fn offers(personal: &Value, feature: &str) -> bool {
    let features = personal["features"].as_array();
    features.is_some_and(|features| features.iter().any(|listed| listed == feature))
}

/// A server that supports messages names the person once its workspace exists.
fn keeps(personal: &Value) -> Result<Option<PrincipalId>, BackendFailure> {
    if personal.get("unavailable").is_some() {
        return Err(unreachable());
    }
    if !NEEDED.into_iter().all(|needed| offers(personal, needed)) {
        return Err(not_served());
    }
    // Until something was kept there it names nobody.
    serde_json::from_value(personal["person"].clone()).map_err(|_| not_served())
}

/// What a phone hears of a server that can't be asked now.
fn unreachable() -> BackendFailure {
    BackendFailure::screen_unreachable()
}

/// Why a server did not answer, as the hub words it for a phone. A release from
/// before the messages has none to show.
fn why(error: TeamError) -> BackendFailure {
    let code = match error.because {
        Some("server_update") => return not_served(),
        Some("server_agent_unknown") => "team_agent_unknown",
        _ if error == TeamError::not_allowed() => "team_request_invalid",
        _ => return unreachable(),
    };
    BackendFailure {
        private_kinds: None,
        code: code.to_string(),
        message: "The server did not do it".to_string(),
    }
}

#[cfg(test)]
#[path = "server_messages_tests.rs"]
mod tests;
