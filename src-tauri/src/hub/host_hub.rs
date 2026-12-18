//! This app's client for a full Host's own phone hub (#2247), which that
//! Host's backend serves with no app as its screen.
//!
//! Every call goes over that Host's backend profile, and so over its pinned
//! SSH connection. The hub answers for its own agents alone.

use super::backend_hub::{ask, BackendHubError, BackendHubStatus, PhoneHubRequests, ProfileBackend};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

/// The person's alert rules, and the agents of that Host they muted. A Host's
/// hub has no screen to hear them from, so this app tells it: otherwise an
/// agent muted here would still alert from there.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AlertChoices {
    managed_agent_done: bool,
    agent_messages: bool,
    /// By agent id.
    muted: Vec<String>,
}

/// The Host an agent of this app runs on, through its own backend.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OnHost {
    /// The Host as this computer's catalog names its box.
    pub(super) box_id: String,
    /// The backend profile that reaches it.
    pub(super) profile_id: String,
}

/// One turn at a time to tell each Host, by backend profile. Requests on one
/// profile may each go over a connection of their own, and the window that
/// sends them may change or connect again, so nothing else keeps an older
/// choice from landing after a newer one.
#[derive(Default)]
pub(super) struct HostTurns(Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

impl HostTurns {
    /// Run `tell` once every turn taken on `profile_id` before it has ended.
    pub(super) async fn take<T>(&self, profile_id: &str, tell: impl Future<Output = T>) -> T {
        let turns = {
            let mut profiles = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(profiles.entry(profile_id.to_owned()).or_default())
        };
        let _turn = turns.lock().await;
        tell.await
    }
}

/// The phone hub of the Host one backend profile reaches, if it has one.
pub(super) struct HostHub<R = ProfileBackend>(R);

impl HostHub {
    pub(super) fn on(app: &tauri::AppHandle, profile_id: &str) -> Self {
        Self(ProfileBackend::new(app, profile_id))
    }
}

impl<R: PhoneHubRequests> HostHub<R> {
    #[cfg(test)]
    pub(super) fn through(requests: R) -> Self {
        Self(requests)
    }

    /// Which of `phones`, by their device ids at the Host, have the alert
    /// `event_id` about the agent `key` from the Host's hub. An older backend
    /// fails.
    pub(super) async fn told(
        &self,
        event_id: &str,
        key: Option<&str>,
        phones: &[String],
    ) -> Result<Vec<String>, BackendHubError> {
        #[derive(Deserialize)]
        struct Told {
            devices: Vec<String>,
        }
        ask::<Told>(
            &self.0,
            "phone_hub.alert_told",
            json!({ "eventId": event_id, "sessionId": key, "devices": phones }),
        )
        .await
        .map(|told| told.devices)
    }

    /// The hub's status, or none when that backend serves no Host's hub: it
    /// predates one, nobody turned one on, or its hub is an app's.
    async fn status(&self) -> Result<Option<BackendHubStatus>, BackendHubError> {
        match ask::<BackendHubStatus>(&self.0, "phone_hub.status", json!({})).await {
            Ok(status) => Ok(Some(status).filter(|status| status.host_hub)),
            Err(BackendHubError::Unsupported) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Have the Host's hub follow `choices` from now on. They hold until it
    /// is told others, so with several computers the last to say wins. A Host
    /// without a hub of its own is told nothing.
    pub(super) async fn follow(&self, choices: &AlertChoices) -> Result<(), BackendHubError> {
        if self.status().await?.is_none() {
            return Ok(());
        }
        ask::<Value>(&self.0, "phone_hub.alert_rules", json!(choices))
            .await
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::super::backend_hub::script::{status, ScriptedBackend};
    use super::*;

    fn choices() -> AlertChoices {
        serde_json::from_value(json!({
            "managedAgentDone": true,
            "agentMessages": false,
            "muted": ["agent-1"],
        }))
        .unwrap()
    }

    fn host_status(host_hub: Option<bool>) -> Value {
        let mut answer = status(json!({ "running": true, "registered": true }));
        if let Some(host_hub) = host_hub {
            answer["hostHub"] = json!(host_hub);
        }
        answer
    }

    #[tokio::test]
    async fn a_host_s_own_hub_is_told_the_person_s_choices() {
        let script = ScriptedBackend::default()
            .then("phone_hub.status", Ok(host_status(Some(true))))
            .then("phone_hub.alert_rules", Ok(json!({ "schemaVersion": 1 })));
        assert_eq!(HostHub(&script).follow(&choices()).await, Ok(()));
        assert_eq!(
            script.asked.lock().unwrap()[1].1,
            json!({
                "schemaVersion": 1,
                "managedAgentDone": true,
                "agentMessages": false,
                "muted": ["agent-1"],
            })
        );
    }

    /// A backend from before Hosts had hubs, one whose hub is an app's or was
    /// never turned on, and one without a phone hub at all.
    #[tokio::test]
    async fn a_host_without_a_hub_of_its_own_is_told_nothing() {
        for answer in [
            Ok(host_status(None)),
            Ok(host_status(Some(false))),
            Err(BackendHubError::Unsupported),
        ] {
            let script = ScriptedBackend::default().then("phone_hub.status", answer);
            assert_eq!(HostHub(&script).follow(&choices()).await, Ok(()));
            assert_eq!(script.operations(), ["phone_hub.status"]);
        }
    }

    /// What one profile is told waits for what was sent there before it, and
    /// for no other profile.
    #[tokio::test]
    async fn a_host_is_told_in_the_order_the_choices_were_sent() {
        let turns = HostTurns::default();
        let landed = Mutex::new(Vec::new());
        let (slow, answered) = tokio::sync::oneshot::channel::<()>();
        let older = turns.take("build", async {
            let _ = answered.await;
            landed.lock().unwrap().push("older");
        });
        let newer = turns.take("build", async { landed.lock().unwrap().push("newer") });
        let elsewhere = async {
            turns
                .take("other", async { landed.lock().unwrap().push("other") })
                .await;
            let _ = slow.send(());
        };
        tokio::join!(older, newer, elsewhere);
        assert_eq!(*landed.lock().unwrap(), ["other", "older", "newer"]);
    }

    /// A backend that just started may not host yet: the caller tries again.
    #[tokio::test]
    async fn a_host_s_hub_that_could_not_be_told_is_a_failure() {
        let starting =
            ScriptedBackend::default().then("phone_hub.status", Err(BackendHubError::NotHosted));
        assert_eq!(
            HostHub(&starting).follow(&choices()).await,
            Err(BackendHubError::NotHosted)
        );
        let refusing = ScriptedBackend::default()
            .then("phone_hub.status", Ok(host_status(Some(true))))
            .then("phone_hub.alert_rules", Err(BackendHubError::NotHosted));
        assert_eq!(
            HostHub(&refusing).follow(&choices()).await,
            Err(BackendHubError::NotHosted)
        );
    }
}
