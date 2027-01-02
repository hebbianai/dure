//! What this backend's agents say to the person, as its phones read and answer
//! it (`dure_phone_hub::personal`, #2824).
//!
//! A phone's request is served by the code that serves the desktop's
//! ([`personal_ops::serve`]), admitted as its chat requests are. It is given the
//! workspace its hub hosts, and never asks the hub for it: whoever turns a hub
//! on or off holds the hub while its phones are let go, and would wait for a
//! request that waits for them.

use std::sync::Arc;
use std::time::Duration;

use dure_phone_hub::agent_chat::{BackendFailure, ChatChanges};
use dure_phone_hub::permission::Asks;
use dure_phone_hub::personal::PersonalBackend;
use serde_json::Value;

use super::chats::{BackendChats, failure};
use super::{personal_ops, personal_secret};
use crate::team::PersonalWorkspace;
use dure_hub_protocol::secret::{Refusal, Request};
use dure_phone_hub::secret::{LocalSecrets, Outcome, SecretPhone};

/// What a backend offers that keeps what its agents say to the person, and
/// lists it (#2651), by the names in `team.status`.
const NEEDED: [&str; 2] = ["kept_notices.v1", "conversations.recent.v1"];

/// How long one wait for a change lasts. It only bounds how long a thread stays
/// after its phone has gone.
const LOOKS_AGAIN: Duration = Duration::from_secs(6);

/// Whether this backend has what a phone asks for.
pub(super) fn kept() -> bool {
    let offered = personal_ops::features();
    NEEDED.iter().all(|name| offered.contains(name))
}

pub(crate) struct PersonalPhones {
    phones: Arc<BackendChats>,
    workspace: Arc<PersonalWorkspace>,
}

impl PersonalPhones {
    pub(super) fn new(phones: Arc<BackendChats>, workspace: Arc<PersonalWorkspace>) -> Self {
        Self { phones, workspace }
    }
}

impl LocalSecrets for PersonalPhones {
    #[cfg(test)]
    fn budget(&self) -> Duration {
        self.phones
            .backend()
            .ok()
            .and_then(|state| state.phone_hub.secrets.test().phone_budget)
            .unwrap_or(dure_phone_hub::secret::REQUEST_BUDGET)
    }

    fn request(&self, phone: &SecretPhone<'_>, request: Request) -> Outcome {
        let (state, _permit) = self
            .phones
            .admit(personal_secret::OPERATION)
            .map_err(|_| Refusal::TargetUnavailable)?;
        personal_secret::phone::serve(&self.phones, &state, &self.workspace, phone, request)
    }
}

impl PersonalBackend for PersonalPhones {
    fn supports_search(&self) -> bool {
        personal_ops::features().contains(&dure_team::host::feature::SEARCH)
    }

    fn has_any(&self) -> bool {
        self.workspace.founded()
    }

    fn request(
        &self,
        operation: &str,
        body: Value,
        within: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        self.request_for("", operation, body, within, asks)
    }

    fn request_for(
        &self,
        device_id: &str,
        operation: &str,
        body: Value,
        within: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        let (workspace, asked) = (Arc::clone(&self.workspace), operation.to_string());
        let acting_phone = (!device_id.is_empty()).then(|| device_id.to_owned());
        self.phones
            .run(operation, within, asks, |state| async move {
                personal_ops::serve_for(
                    &state,
                    Some(&workspace),
                    acting_phone.as_deref(),
                    Some(dure_team::conversation::PersonOrigin::Phone),
                    &asked,
                    &body,
                )
                .await
            })
    }

    /// It ends when the workspace closes: the phone asks the next backend.
    fn changes(&self, within: Duration) -> Result<ChatChanges, BackendFailure> {
        let opened = self
            .phones
            .wait(within, self.workspace.opened())
            .ok_or_else(BackendFailure::deadline_exceeded)?
            .map_err(|error| failure(personal_ops::personal_error(error)))?;
        let workspace = Arc::clone(&self.workspace);
        let state = self.phones.backend()?;
        // Read before the phone is told that it is watching.
        let mut seen = opened.changed();
        let mut updates = state.phone_hub.personal_progress.changes();
        Ok(self.phones.told(|tell| async move {
            loop {
                let delivery_changed = tokio::select! {
                    changed = opened.changed_past(seen, LOOKS_AGAIN) => {
                        if changed.is_err() { return; }
                        false
                    }
                    changed = super::personal_delivery::changed(&state, &mut updates) => {
                        if changed.is_err() { return; }
                        true
                    }
                };
                if workspace.opened().await.is_err() {
                    return;
                }
                let now = opened.changed();
                if (delivery_changed || now != seen) && !tell.changed() {
                    return;
                }
                seen = now;
            }
        }))
    }
}
