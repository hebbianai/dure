//! This app's client for the phone hub its Dure backend hosts (#1246, design
//! v2 4.5).
//!
//! Every call goes to the **local** profile, never the default one: the hub
//! belongs to the backend on this computer. Each call runs to its end in a
//! task of its own, so a caller that stops waiting never leaves an answer
//! unread on the connection the desktop's own requests share.

use dure_phone_hub::devices::PairedDevice;
use dure_phone_hub::push::PushEvent;
use dure_phone_hub::relay_dial::RelayStatus;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use std::future::Future;
use std::path::Path;

/// The backend profile that runs on this computer.
const LOCAL_PROFILE: &str = "local";
/// The one capability the backend's phone hub takes.
const CAPABILITY: &str = "phone_hub.v1";

/// Why a `phone_hub.*` request got no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendHubError {
    /// The local profile does not declare `phone_hub.v1`.
    Unsupported,
    /// The backend has the capability but does not host the hub (yet): it
    /// hosts once it is the mutation authority and holds the host lock.
    NotHosted,
    /// Anything else, as the transport or the backend said it.
    Failed { code: String, message: String },
}

impl BackendHubError {
    fn failed(code: &str, message: impl Into<String>) -> Self {
        Self::Failed {
            code: code.to_string(),
            message: message.into(),
        }
    }

    fn code(&self) -> Option<&str> {
        match self {
            Self::Failed { code, .. } => Some(code),
            _ => None,
        }
    }
}

impl std::fmt::Display for BackendHubError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => {
                formatter.write_str("The running Dure backend does not host phone connections")
            }
            Self::NotHosted => formatter.write_str(
                "The Dure backend is not hosting the phone connection yet. Try again in a moment",
            ),
            Self::Failed { message, .. } => formatter.write_str(message),
        }
    }
}

/// One `phone_hub.*` request. The app's transport in the app, a script in
/// tests.
pub trait PhoneHubRequests: Send + Sync {
    fn request(
        &self,
        operation: &'static str,
        body: Value,
    ) -> impl Future<Output = Result<Value, BackendHubError>> + Send;
}

/// The app's own backend transport, on the local profile.
pub struct LocalBackend(tauri::AppHandle);

impl PhoneHubRequests for LocalBackend {
    async fn request(
        &self,
        operation: &'static str,
        body: Value,
    ) -> Result<Value, BackendHubError> {
        let app = self.0.clone();
        tauri::async_runtime::spawn(async move {
            use tauri::Manager as _;
            app.state::<crate::dure_backend_transport::DureBackendTransportState>()
                .request_result(LOCAL_PROFILE, operation, body)
                .await
        })
        .await
        .map_err(|_| {
            BackendHubError::failed(
                "backend_request_worker_failed",
                "The desktop's request ended early",
            )
        })?
        .map_err(|error| match error.code() {
            _ if error.missing_capability() == Some(CAPABILITY) => BackendHubError::Unsupported,
            "phone_hub_not_hosted" => BackendHubError::NotHosted,
            code => BackendHubError::failed(code, error.message()),
        })
    }
}

/// What the backend's home for the hub holds.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HubHome {
    /// No identity yet.
    Absent,
    /// An identity the backend cannot read. Only starting over leaves it.
    Broken,
    /// An identity copied or restored from another computer. It stays off
    /// until it is turned on here.
    Copied,
    Hosted,
}

/// Where the app dials as the hub's screen, and whether one is attached.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScreenStatus {
    pub socket: String,
    /// The backend generation the screen's control hello names.
    pub generation: String,
    pub attached: bool,
}

/// `phone_hub.status`, and what `enable` and `start_over` answer.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackendHubStatus {
    /// What the hub speaks inside its capability (`host.v1`, `screen.v1`).
    pub features: Vec<String>,
    pub home: HubHome,
    /// Why a home is broken or copied.
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub server_id: Option<String>,
    /// How many phones are paired.
    #[serde(default)]
    pub devices: Option<usize>,
    pub relay: RelayStatus,
    /// The app channel the home belongs to; null when it is absent, copied
    /// or broken. Older backends leave it out.
    #[serde(default)]
    pub owner_channel: Option<String>,
    /// Null while there is no socket; older backends leave it out. Read it
    /// again after a failed dial.
    #[serde(default)]
    pub screen: Option<ScreenStatus>,
}

/// A phone the backend has just registered, with what its QR carries.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackendPairing {
    pub device_id: String,
    pub token: String,
    pub server_id: String,
    pub fingerprint: String,
    #[serde(default)]
    pub relay_endpoint: Option<String>,
    pub box_label: String,
}

#[derive(Deserialize)]
struct Devices {
    devices: Vec<PairedDevice>,
}

#[derive(Deserialize)]
struct Revoked {
    revoked: bool,
}

/// The phone hub of this computer's Dure backend.
pub struct BackendHub<R = LocalBackend> {
    requests: R,
    /// This app's channel: the owner the home records when the app turns
    /// the hub on.
    owner_channel: String,
}

impl BackendHub<LocalBackend> {
    /// The hub of the backend this app runs with.
    pub fn local(app: &tauri::AppHandle) -> Result<Self, String> {
        Ok(Self::new(
            LocalBackend(app.clone()),
            crate::app_instance::current()?.channel().name.clone(),
        ))
    }
}

impl<R: PhoneHubRequests> BackendHub<R> {
    pub fn new(requests: R, owner_channel: String) -> Self {
        Self {
            requests,
            owner_channel,
        }
    }

    async fn call<T: DeserializeOwned>(
        &self,
        operation: &'static str,
        mut body: Value,
    ) -> Result<T, BackendHubError> {
        body["schemaVersion"] = json!(1);
        let answer = self.requests.request(operation, body).await?;
        serde_json::from_value(answer).map_err(|error| {
            BackendHubError::failed(
                "phone_hub_answer_invalid",
                format!("The Dure backend's {operation} answer could not be read: {error}"),
            )
        })
    }

    pub async fn status(&self) -> Result<BackendHubStatus, BackendHubError> {
        self.call("phone_hub.status", json!({})).await
    }

    /// Turn the hub on toward `relay_endpoint`. An absent home takes the
    /// identity in `app_data`, or a new one. Every call restarts the relay
    /// link, which drops every phone for a moment.
    pub async fn enable(
        &self,
        relay_endpoint: &str,
        app_data: Option<&Path>,
    ) -> Result<BackendHubStatus, BackendHubError> {
        let mut body = json!({
            "relayEndpoint": relay_endpoint,
            "ownerChannel": self.owner_channel,
        });
        if let Some(app_data) = app_data {
            body["appData"] = json!(app_data.to_string_lossy());
        }
        self.call("phone_hub.enable", body).await
    }

    /// Set a broken home aside, never deleting it, and mint a new identity
    /// owned by this app. The new home has no phones and its relay is off
    /// until the next pairing. Any other home is refused
    /// (`phone_hub_home_not_broken`).
    pub async fn start_over(&self) -> Result<BackendHubStatus, BackendHubError> {
        self.call(
            "phone_hub.start_over",
            json!({ "ownerChannel": self.owner_channel }),
        )
        .await
    }

    pub async fn pair(&self, label: &str) -> Result<BackendPairing, BackendHubError> {
        self.call("phone_hub.pair", json!({ "label": label })).await
    }

    /// The paired phones. A home without an identity has none.
    pub async fn devices(&self) -> Result<Vec<PairedDevice>, BackendHubError> {
        match self.call::<Devices>("phone_hub.devices", json!({})).await {
            Ok(answer) => Ok(answer.devices),
            Err(error) if error.code() == Some("phone_hub_identity_absent") => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    /// Remove a phone and close its connections. `false` when it was not
    /// paired.
    pub async fn revoke(&self, device_id: &str) -> Result<bool, BackendHubError> {
        self.call::<Revoked>("phone_hub.revoke", json!({ "deviceId": device_id }))
            .await
            .map(|answer| answer.revoked)
    }

    pub async fn alert(
        &self,
        event: &PushEvent,
        provider: Option<&str>,
    ) -> Result<(), BackendHubError> {
        self.call::<Value>(
            "phone_hub.alert",
            json!({ "event": event, "provider": provider }),
        )
        .await
        .map(drop)
    }
}

#[cfg(test)]
pub(super) mod script {
    //! A backend that answers from a script and records what it was asked.

    use super::{BackendHubError, PhoneHubRequests};
    use serde_json::{json, Value};
    use std::collections::VecDeque;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct ScriptedBackend {
        answers: Mutex<VecDeque<(&'static str, Result<Value, BackendHubError>)>>,
        pub asked: Mutex<Vec<(&'static str, Value)>>,
    }

    impl ScriptedBackend {
        /// Answer the next `operation` with `answer`.
        pub fn then(self, operation: &'static str, answer: Result<Value, BackendHubError>) -> Self {
            self.answers.lock().unwrap().push_back((operation, answer));
            self
        }

        pub fn operations(&self) -> Vec<&'static str> {
            self.asked
                .lock()
                .unwrap()
                .iter()
                .map(|(operation, _)| *operation)
                .collect()
        }
    }

    impl PhoneHubRequests for &ScriptedBackend {
        async fn request(
            &self,
            operation: &'static str,
            body: Value,
        ) -> Result<Value, BackendHubError> {
            self.asked.lock().unwrap().push((operation, body));
            let (expected, answer) = self
                .answers
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| panic!("nothing scripted for {operation}"));
            assert_eq!(expected, operation, "the script expected another operation");
            answer
        }
    }

    /// A `phone_hub.status` of a hosted home whose relay link is in `relay`.
    pub fn status(relay: Value) -> Value {
        json!({
            "schemaVersion": 1,
            "features": ["host.v1"],
            "home": "hosted",
            "detail": null,
            "fingerprint": format!("SHA256:{}", "A".repeat(43)),
            "serverId": "server-1",
            "devices": 0,
            "relay": relay,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::script::{status, ScriptedBackend};
    use super::*;

    fn hub(script: &ScriptedBackend) -> BackendHub<&ScriptedBackend> {
        BackendHub::new(script, "stable".to_string())
    }

    #[tokio::test]
    async fn status_keeps_its_four_outcomes_apart() {
        let relay = json!({ "running": true, "registered": true, "endpoint": "relay:1", "server_id": "server-1", "detail": null });
        let script = ScriptedBackend::default()
            .then("phone_hub.status", Ok(status(relay)))
            .then("phone_hub.status", Err(BackendHubError::NotHosted))
            .then("phone_hub.status", Err(BackendHubError::Unsupported))
            .then(
                "phone_hub.status",
                Err(BackendHubError::failed(
                    "backend_transport_unavailable",
                    "down",
                )),
            );
        let hub = hub(&script);

        let hosted = hub.status().await.expect("a status");
        assert_eq!(hosted.home, HubHome::Hosted);
        assert!(hosted.relay.registered);
        assert_eq!(hosted.owner_channel, None, "an older backend leaves it out");
        assert_eq!(hub.status().await, Err(BackendHubError::NotHosted));
        assert_eq!(hub.status().await, Err(BackendHubError::Unsupported));
        assert!(
            matches!(hub.status().await, Err(BackendHubError::Failed { code, .. }) if code == "backend_transport_unavailable")
        );
        assert!(script
            .asked
            .lock()
            .unwrap()
            .iter()
            .all(|(_, body)| body["schemaVersion"] == 1));
    }

    #[tokio::test]
    async fn enable_names_this_app_as_owner_and_moves_only_what_it_is_given() {
        let relay = json!({ "running": true, "registered": false, "endpoint": "relay:1", "server_id": null, "detail": null });
        let script = ScriptedBackend::default()
            .then("phone_hub.enable", Ok(status(relay.clone())))
            .then("phone_hub.enable", Ok(status(relay)));
        let hub = hub(&script);
        hub.enable("relay:1", None).await.unwrap();
        hub.enable("relay:1", Some(Path::new("/app/data")))
            .await
            .unwrap();
        let asked = script.asked.lock().unwrap();
        assert_eq!(
            asked[0].1,
            json!({ "schemaVersion": 1, "relayEndpoint": "relay:1", "ownerChannel": "stable" })
        );
        assert_eq!(asked[1].1["appData"], "/app/data");
    }

    #[tokio::test]
    async fn starting_over_names_this_app_as_owner_and_reads_the_screen_fields() {
        let mut answer = status(
            json!({ "running": false, "registered": false, "endpoint": null, "server_id": null, "detail": null }),
        );
        answer["ownerChannel"] = json!("stable");
        answer["screen"] = json!({ "socket": "/run/dure/screen.sock", "generation": "process-7", "attached": false });
        let script = ScriptedBackend::default().then("phone_hub.start_over", Ok(answer));
        let started = hub(&script).start_over().await.expect("a new home");
        assert_eq!(
            script.asked.lock().unwrap()[0].1,
            json!({ "schemaVersion": 1, "ownerChannel": "stable" })
        );
        assert_eq!(started.owner_channel.as_deref(), Some("stable"));
        assert_eq!(
            started.screen,
            Some(ScreenStatus {
                socket: "/run/dure/screen.sock".into(),
                generation: "process-7".into(),
                attached: false
            })
        );
    }

    #[tokio::test]
    async fn a_home_without_an_identity_has_no_devices() {
        let script = ScriptedBackend::default()
            .then("phone_hub.devices", Err(BackendHubError::failed("phone_hub_identity_absent", "phone_hub_identity_absent")))
            .then("phone_hub.devices", Err(BackendHubError::failed("phone_hub_identity_broken", "phone_hub_identity_broken")))
            .then("phone_hub.devices", Ok(json!({ "schemaVersion": 1, "devices": [{ "device_id": "phone-1", "label": "Phone" }] })));
        let hub = hub(&script);
        assert_eq!(hub.devices().await, Ok(Vec::new()));
        assert!(
            hub.devices().await.is_err(),
            "a broken home is not an empty one"
        );
        assert_eq!(
            hub.devices().await,
            Ok(vec![PairedDevice {
                device_id: "phone-1".into(),
                label: "Phone".into()
            }])
        );
    }

    #[tokio::test]
    async fn an_answer_it_cannot_read_is_a_failure_not_a_default() {
        let script =
            ScriptedBackend::default().then("phone_hub.revoke", Ok(json!({ "schemaVersion": 1 })));
        let hub = hub(&script);
        assert!(matches!(
            hub.revoke("phone-1").await,
            Err(BackendHubError::Failed { code, .. }) if code == "phone_hub_answer_invalid"
        ));
    }
}
