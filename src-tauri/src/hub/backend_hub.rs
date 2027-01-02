//! This app's client for the phone hub a Dure backend hosts (#1246, design
//! v2 4.5).
//!
//! [`BackendHub`] is this app's own hub: every call goes to the **local**
//! profile, never the default one, since the hub belongs to the backend on
//! this computer. A full Host's own hub is reached over that Host's profile
//! instead ([`super::host_hub`], #2247). Each call runs to its end in a task
//! of its own, so a caller that stops waiting never leaves an answer unread on
//! the connection the desktop's own requests share.

use dure_phone_hub::app_host::{BackendStatus, CannotHost, Home};
use dure_phone_hub::devices::PairedDevice;
use dure_phone_hub::host::LOCAL_PROFILE;
use dure_phone_hub::pairing::OfferGrant;
use dure_phone_hub::pairing_codes::Withdrawal;
use dure_phone_hub::permission::PhonePermission;
use dure_phone_hub::push::{PushEvent, ServiceInUse};
use dure_phone_hub::relay_dial::RelayStatus;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use std::future::Future;
use std::path::PathBuf;

use crate::dure_backend_transport::Wanted;

/// The one capability the backend's phone hub takes.
const CAPABILITY: &str = "phone_hub.v1";

/// What a backend lists in `phone_hub.status` when it draws one-time codes.
const ONE_TIME_CODES: &str = "one_time_codes.v1";

/// The backend has no identity yet, so no phone is paired.
const IDENTITY_ABSENT: &str = "phone_hub_identity_absent";
/// An answer that could not be read. The request may have been done.
pub(super) const ANSWER_INVALID: &str = "phone_hub_answer_invalid";

/// Why a `phone_hub.*` request got no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendHubError {
    /// The local profile does not declare `phone_hub.v1`.
    Unsupported,
    /// The backend has the capability but does not host the hub (yet): it
    /// hosts once it is the mutation authority and holds the host lock.
    NotHosted,
    /// The same, and the backend said what keeps it from hosting.
    CannotHost(CannotHost),
    /// Anything else, as the transport or the backend said it. It is logged,
    /// so of a route to a server only that it failed.
    Failed { code: String, message: String },
}

impl BackendHubError {
    pub(super) fn failed(code: &str, message: impl Into<String>) -> Self {
        Self::Failed {
            code: code.to_string(),
            message: message.into(),
        }
    }

    /// What the backend's refusal means for the hub, however the request
    /// reached it.
    pub(crate) fn from_transport(
        error: &crate::dure_backend_transport::DureBackendTransportError,
    ) -> Self {
        match error.code() {
            _ if error.missing_capability() == Some(CAPABILITY) => Self::Unsupported,
            "phone_hub_not_hosted" => error
                .details
                .as_ref()
                .and_then(CannotHost::from_details)
                .map_or(Self::NotHosted, Self::CannotHost),
            code => Self::failed(code, error.message_without_route()),
        }
    }

    fn code(&self) -> Option<&str> {
        match self {
            Self::Failed { code, .. } => Some(code),
            _ => None,
        }
    }

    /// The code the backend would give for it, also where it gave none.
    pub(crate) fn wire_code(&self) -> &str {
        match self {
            Self::Unsupported => "phone_hub_unsupported",
            Self::NotHosted | Self::CannotHost(_) => "phone_hub_not_hosted",
            Self::Failed { code, .. } => code,
        }
    }
}

impl std::fmt::Display for BackendHubError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => {
                formatter.write_str("The running Dure backend does not host phone connections")
            }
            Self::NotHosted | Self::CannotHost(_) => formatter.write_str(
                "The Dure backend is not hosting the phone connection yet. Try again in a moment",
            ),
            Self::Failed { message, .. } => formatter.write_str(message),
        }
    }
}

/// One `phone_hub.*` request to one backend. The app's transport in the app,
/// a script in tests.
pub trait PhoneHubRequests: Send + Sync {
    fn request(
        &self,
        operation: &'static str,
        body: Value,
    ) -> impl Future<Output = Result<Value, BackendHubError>> + Send;

    /// The hub said it is on, or that a phone may pair with it. Until then it
    /// kept nothing of how to reach the sidebar's servers, so the screen
    /// attached to it tells it the sidebar again (#1246).
    fn tell_sidebar_again(&self) {}
}

/// Ask `operation` of the hub `requests` reaches, and read its answer.
pub(crate) async fn ask<T: DeserializeOwned>(
    requests: &impl PhoneHubRequests,
    operation: &'static str,
    mut body: Value,
) -> Result<T, BackendHubError> {
    body["schemaVersion"] = json!(1);
    let answer = requests.request(operation, body).await?;
    serde_json::from_value(answer).map_err(|error| {
        BackendHubError::failed(
            ANSWER_INVALID,
            format!("The Dure backend's {operation} answer could not be read: {error}"),
        )
    })
}

/// Draw a code on the hub `requests` reaches, which registers the phone that
/// redeems it. Only a hub that lists what it takes is asked.
pub(super) async fn draw_code(
    requests: &impl PhoneHubRequests,
    label: &str,
) -> Result<BackendPairing, BackendHubError> {
    ask(requests, "phone_hub.draw_code", json!({ "label": label })).await
}

/// Take back a one-time code nobody redeemed.
pub(super) async fn withdraw_code(
    requests: &impl PhoneHubRequests,
    device_id: &str,
) -> Result<Withdrawal, BackendHubError> {
    #[derive(Deserialize)]
    struct Withdrawn {
        withdrawal: Withdrawal,
    }
    let body = json!({ "deviceId": device_id });
    ask::<Withdrawn>(requests, "phone_hub.withdraw_code", body)
        .await
        .map(|answer| answer.withdrawal)
}

/// The paired phones. A home without an identity has none.
pub(super) async fn devices(
    requests: &impl PhoneHubRequests,
) -> Result<Vec<PairedDevice>, BackendHubError> {
    #[derive(Deserialize)]
    struct Devices {
        devices: Vec<PairedDevice>,
    }
    match ask::<Devices>(requests, "phone_hub.devices", json!({})).await {
        Ok(answer) => Ok(answer.devices),
        Err(error) if error.code() == Some(IDENTITY_ABSENT) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Remove a phone and close its connections. `false` when it was not paired.
pub(super) async fn revoke(
    requests: &impl PhoneHubRequests,
    device_id: &str,
) -> Result<bool, BackendHubError> {
    #[derive(Deserialize)]
    struct Revoked {
        revoked: bool,
    }
    let body = json!({ "deviceId": device_id });
    ask::<Revoked>(requests, "phone_hub.revoke", body)
        .await
        .map(|answer| answer.revoked)
}

/// The app's own backend transport, on one backend profile.
pub struct ProfileBackend {
    app: tauri::AppHandle,
    profile_id: String,
    /// What a phone asks to have written needs its permission until it is.
    permission: Option<PhonePermission>,
}

impl ProfileBackend {
    pub(super) fn new(app: &tauri::AppHandle, profile_id: &str) -> Self {
        Self {
            app: app.clone(),
            profile_id: profile_id.to_owned(),
            permission: None,
        }
    }

    /// The same, for as long as `permission` holds. None: always.
    pub(super) fn permitted_by(self, permission: Option<PhonePermission>) -> Self {
        Self { permission, ..self }
    }
}

impl PhoneHubRequests for ProfileBackend {
    async fn request(
        &self,
        operation: &'static str,
        body: Value,
    ) -> Result<Value, BackendHubError> {
        let (app, profile_id) = (self.app.clone(), self.profile_id.clone());
        let mut guarded = dure_backend_client::Wiped::request(operation, body);
        let wanted = self.permission.clone();
        let wanted = wanted.map(|permission| move || permission.holds());
        tauri::async_runtime::spawn(async move {
            use tauri::Manager as _;
            app.state::<crate::dure_backend_transport::DureBackendTransportState>()
                .request_result_while(
                    &profile_id,
                    operation,
                    guarded.take(),
                    None,
                    wanted.as_ref().map(|wanted| wanted as &Wanted),
                )
                .await
        })
        .await
        .map_err(|_| {
            BackendHubError::failed(
                "backend_request_worker_failed",
                "The desktop's request ended early",
            )
        })?
        .map_err(|error| BackendHubError::from_transport(&error))
    }

    fn tell_sidebar_again(&self) {
        use tauri::Manager as _;
        let state = self.app.state::<super::commands::HubState>();
        state.screen.publish_layout_again(&state.layout);
    }
}

/// One connection to one machine's backend: nothing but the caller's own
/// requests goes over it, so each runs where it is awaited.
impl PhoneHubRequests for &crate::dure_backend_transport::OneMachine {
    async fn request(
        &self,
        operation: &'static str,
        body: Value,
    ) -> Result<Value, BackendHubError> {
        self.request_result(operation, body)
            .await
            .map_err(|error| BackendHubError::from_transport(&error))
    }
}

/// Display only. These names come from the retired host, never the old
/// client records or their keys.
#[derive(Clone, Debug, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TrialWorkspace {
    pub organization_id: dure_team::id::OrgId,
    pub name: Option<String>,
}

/// Bind each request to the selected host even if the backend restarts
/// between status and an operation. Older hubs refuse the extra field.
fn team_request(mut body: Value, protected: Option<bool>) -> Result<Value, BackendHubError> {
    if protected.ok_or(BackendHubError::Unsupported)? {
        body["protected"] = json!(true);
    }
    Ok(body)
}

const TEAM_PROTECT: &str = "team_protect.v1";

/// `phone_hub.status`, and what `enable` and `start_over` answer.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackendHubStatus {
    /// What decides where the phones live.
    #[serde(flatten)]
    pub hub: BackendStatus,
    /// It is a full Host's own hub, which no app is the screen of (#2247).
    #[serde(default)]
    pub host_hub: bool,
    pub relay: RelayStatus,
    /// The push service its alerts go to.
    #[serde(default, deserialize_with = "ServiceInUse::read_known")]
    pub push_service: Option<ServiceInUse>,
}

impl BackendHubStatus {
    pub(super) fn takes_server_keys(&self) -> bool {
        !self.host_hub
            && self
                .hub
                .features
                .iter()
                .any(|feature| feature == "server_key.v1")
    }
}

/// What the backend gives one phone, and what its QR says of this computer.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackendPairing {
    /// From the local status check, never from a pairing response.
    #[serde(skip)]
    pub(super) takes_server_keys: bool,
    pub device_id: String,
    /// `token` for a phone that is registered already, `secret` for one that
    /// redeems it.
    #[serde(flatten)]
    pub grant: OfferGrant,
    pub server_id: String,
    pub fingerprint: String,
    #[serde(default)]
    pub relay_endpoint: Option<String>,
    pub box_label: String,
    /// How long the backend takes a one-time code from now.
    #[serde(default)]
    pub redeemable_for_ms: Option<u64>,
}

/// The hub's team operations as the team space founds and seals through
/// them: each blocks on the hub, so call it off the async runtime.
pub(crate) struct BackendHosting<R = ProfileBackend>(pub BackendHub<R>);

impl<R: PhoneHubRequests> BackendHosting<R> {
    fn ask(
        &self,
        operation: &'static str,
        request: serde_json::Value,
    ) -> Result<serde_json::Value, crate::team::hosting::HostingError> {
        tauri::async_runtime::block_on(self.0.team(operation, request))
            .map_err(|error| crate::team::hosting::HostingError::Hub(error.wire_code().to_owned()))
    }
}

impl<R: PhoneHubRequests> crate::team::hosting::HostingHub for BackendHosting<R> {
    fn fingerprint(&self) -> Result<String, crate::team::hosting::HostingError> {
        use crate::team::hosting::HostingError;
        match tauri::async_runtime::block_on(self.0.fingerprint()) {
            Ok(Some(fingerprint)) => Ok(fingerprint),
            // No identity yet: it hosts nothing.
            Ok(None) => Err(HostingError::Hub("phone_hub_identity_absent".to_owned())),
            Err(error) => Err(HostingError::Hub(error.wire_code().to_owned())),
        }
    }

    fn team_create(
        &self,
        request: &serde_json::Value,
    ) -> Result<serde_json::Value, crate::team::hosting::HostingError> {
        self.ask("phone_hub.team_create", request.clone())
    }

    fn team_seal(
        &self,
        request: &serde_json::Value,
    ) -> Result<serde_json::Value, crate::team::hosting::HostingError> {
        self.ask("phone_hub.team_seal", request.clone())
    }

    fn team_delete(
        &self,
        organization: &dure_team::id::OrgId,
    ) -> Result<(), crate::team::hosting::HostingError> {
        self.ask(
            "phone_hub.team_delete",
            json!({ "schemaVersion": 1, "organizationId": organization }),
        )
        .map(drop)
    }

    fn team_list(&self) -> Result<Vec<serde_json::Value>, crate::team::hosting::HostingError> {
        tauri::async_runtime::block_on(self.0.team_list())
            .map_err(|error| crate::team::hosting::HostingError::Hub(error.wire_code().to_owned()))
    }
}

/// The phone hub of this computer's Dure backend.
pub struct BackendHub<R = ProfileBackend> {
    requests: R,
    /// This app's channel: the owner the home records when the app turns
    /// the hub on.
    owner_channel: String,
    /// Where this app kept the hub's identity. A backend without one takes it
    /// from there when the hub is turned on, so the phones paired with it stay.
    app_data: Option<PathBuf>,
}

impl BackendHub<ProfileBackend> {
    /// The hub of the backend this app runs with.
    pub fn local(app: &tauri::AppHandle) -> Result<Self, String> {
        Ok(Self::new(
            ProfileBackend::new(app, LOCAL_PROFILE),
            crate::app_instance::current()?.channel().name.clone(),
        )
        .with_app_data(super::commands::hub_root(app)?))
    }
}

impl<R: PhoneHubRequests> BackendHub<R> {
    pub fn new(requests: R, owner_channel: String) -> Self {
        Self {
            requests,
            owner_channel,
            app_data: None,
        }
    }

    pub fn with_app_data(mut self, app_data: PathBuf) -> Self {
        self.app_data = Some(app_data);
        self
    }

    pub(super) async fn call<T: DeserializeOwned>(
        &self,
        operation: &'static str,
        body: Value,
    ) -> Result<T, BackendHubError> {
        ask(&self.requests, operation, body).await
    }

    pub async fn status(&self) -> Result<BackendHubStatus, BackendHubError> {
        self.call("phone_hub.status", json!({})).await
    }

    /// Turn the hub on toward `relay_endpoint`. An absent home takes this
    /// app's identity, or a new one when the app has none. Every call restarts
    /// the relay link, which drops every phone for a moment.
    pub async fn enable(&self, relay_endpoint: &str) -> Result<BackendHubStatus, BackendHubError> {
        let mut body = json!({
            "relayEndpoint": relay_endpoint,
            "ownerChannel": self.owner_channel,
        });
        if let Some(app_data) = &self.app_data {
            body["appData"] = json!(app_data.to_string_lossy());
        }
        let status = self.call("phone_hub.enable", body).await?;
        self.requests.tell_sidebar_again();
        Ok(status)
    }

    /// Before enabling the link or showing a hosted workspace, stop the
    /// trial host. The desktop alone knows its keychain entitlement.
    pub(super) async fn team_status(
        &self,
        protected: Option<bool>,
    ) -> Result<BackendHubStatus, BackendHubError> {
        let mut status = self.status().await?;
        let switch = super::team_switch::TeamSwitch::of(&status.hub.features);
        if protected == Some(false) || !(switch.offered || switch.on) {
            return Ok(status);
        }
        // A lost reply leaves the choice unknown and the caller keeps
        // asking. A refusal hides only teams, leaving the phones usable.
        if status.hub.features.iter().any(|s| s == TEAM_PROTECT) {
            if protected == Some(true) {
                match self.protect(false).await {
                    Ok(_) => return Ok(status),
                    Err(error) if super::host::answer_lost(&error) => return Err(error),
                    Err(_) => {}
                }
            }
        } else if switch.on {
            // Older backends can only stop the old link.
            match self.team_link(false).await {
                Ok(off) => status = off,
                Err(error) if super::host::answer_lost(&error) => return Err(error),
                Err(_) => {}
            }
        }
        status.hub.features.retain(|s| {
            !matches!(
                s.as_str(),
                "team_link_choice.v1" | "team_link.v1" | "team_host.v1" | TEAM_PROTECT
            )
        });
        Ok(status)
    }

    /// Only Settings, behind the full-window check, asks for names.
    pub(super) async fn trial_workspaces(&self) -> Result<Vec<TrialWorkspace>, BackendHubError> {
        if crate::keystore::protects_teams() != Ok(true)
            || !self
                .status()
                .await?
                .hub
                .features
                .iter()
                .any(|s| s == TEAM_PROTECT)
        {
            return Ok(Vec::new());
        }
        self.protect(true).await
    }

    async fn protect(&self, list_trial: bool) -> Result<Vec<TrialWorkspace>, BackendHubError> {
        #[derive(Deserialize)]
        struct Retired {
            organizations: Vec<TrialWorkspace>,
        }
        let mut retired: Retired = self
            .call("phone_hub.team_protect", json!({"listTrial": list_trial}))
            .await?;
        for workspace in &mut retired.organizations {
            workspace.name = workspace
                .name
                .take()
                .filter(|name| dure_team::conversation::check_called(name).is_ok());
        }
        Ok(retired.organizations)
    }

    /// Turn team chat on or off for this computer. The answer is the status
    /// after it.
    pub async fn team_link(&self, on: bool) -> Result<BackendHubStatus, BackendHubError> {
        let mut request = json!({ "on": on });
        if on {
            request = team_request(request, crate::keystore::protects_teams().ok())?;
        }
        self.call("phone_hub.team_link", request).await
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

    /// Draw a code that registers the phone that redeems it. `None` when this
    /// backend predates them.
    pub async fn draw_code(&self, label: &str) -> Result<Option<BackendPairing>, BackendHubError> {
        let status = self.status().await?;
        if !status.hub.features.iter().any(|name| name == ONE_TIME_CODES) {
            return Ok(None);
        }
        let mut pairing = draw_code(&self.requests, label).await?;
        pairing.takes_server_keys = status.takes_server_keys();
        self.requests.tell_sidebar_again();
        Ok(Some(pairing))
    }

    /// Take back a one-time code nobody redeemed. Only a backend that drew
    /// one is asked.
    pub async fn withdraw_code(&self, device_id: &str) -> Result<Withdrawal, BackendHubError> {
        withdraw_code(&self.requests, device_id).await
    }

    /// The team organizations this backend hosts, as `phone_hub.team_list`
    /// lists them. Only the app's native side asks it.
    pub async fn team_list(&self) -> Result<Vec<serde_json::Value>, BackendHubError> {
        #[derive(Deserialize)]
        struct Listed {
            organizations: Vec<serde_json::Value>,
        }
        let body = team_request(json!({}), crate::keystore::protects_teams().ok())?;
        Ok(self
            .call::<Listed>("phone_hub.team_list", body)
            .await?
            .organizations)
    }

    /// This hub's certificate fingerprint, which the organizations it hosts
    /// name it by. None while it has no identity.
    pub async fn fingerprint(&self) -> Result<Option<String>, BackendHubError> {
        Ok(self.identities().await?.current)
    }

    /// The certificate its phones pin, by fingerprint. None only where the
    /// home is absent, so that no phone was ever paired. One that can't be
    /// read now may have phones, and is an error.
    pub async fn certificate(&self) -> Result<Option<String>, BackendHubError> {
        #[derive(Deserialize)]
        struct Named {
            home: Home,
            #[serde(default)]
            fingerprint: Option<String>,
        }
        let status: Named = self.call("phone_hub.status", json!({})).await?;
        match (status.home, status.fingerprint) {
            (Home::Absent, _) => Ok(None),
            (Home::Hosted | Home::Copied, Some(fingerprint)) => Ok(Some(fingerprint)),
            _ => Err(BackendHubError::failed(
                "phone_hub_identity_broken",
                "This computer's phone connection can't be read",
            )),
        }
    }

    /// This hub's identity now, and those Start over set aside in its home.
    /// A backend from before it kept them gives none.
    pub async fn identities(
        &self,
    ) -> Result<crate::team::commands::HubIdentities, BackendHubError> {
        let status: serde_json::Value = self.call("phone_hub.status", json!({})).await?;
        Ok(identities_of(&status))
    }

    /// A team operation of the hub's (`phone_hub.team_*`), as the hub answers
    /// it: the answer, or the core's refusal inside it.
    pub async fn team(
        &self,
        operation: &'static str,
        request: serde_json::Value,
    ) -> Result<serde_json::Value, BackendHubError> {
        let body = team_request(request, crate::keystore::protects_teams().ok())?;
        self.call(operation, body).await
    }

    /// The paired phones. A home without an identity has none.
    pub async fn devices(&self) -> Result<Vec<PairedDevice>, BackendHubError> {
        devices(&self.requests).await
    }

    /// Remove a phone and close its connections. `false` when it was not
    /// paired.
    pub async fn revoke(&self, device_id: &str) -> Result<bool, BackendHubError> {
        revoke(&self.requests, device_id).await
    }

    /// Send an alert to the phones that accept its kind, but those in
    /// `told_by_host`, which have it from the agent's own Host (#2247). A home
    /// without an identity has none.
    pub async fn alert(
        &self,
        event: &PushEvent,
        provider: Option<&str>,
        told_by_host: &[String],
    ) -> Result<(), BackendHubError> {
        let mut body = json!({ "event": event, "provider": provider });
        // Only a backend that lists held Hosts ever names one, and an older
        // one refuses the field.
        if !told_by_host.is_empty() {
            body["toldByHost"] = json!(told_by_host);
        }
        // phone_hub.v1 has no separate capability for Chat actions. An
        // older backend rejects the unknown field before raising the alert.
        // Never retry a missing receipt: the alert may already be on its way.
        let mut result = self.call::<Value>("phone_hub.alert", body.clone()).await;
        if result
            .as_ref()
            .is_err_and(|error| error.code() == Some("phone_hub_request_invalid"))
            && body["event"]
                .as_object_mut()
                .and_then(|event| event.remove("chatApproval"))
                .is_some()
        {
            result = self.call("phone_hub.alert", body).await;
        }
        match result {
            Err(error) if error.code() != Some(IDENTITY_ABSENT) => Err(error),
            _ => Ok(()),
        }
    }
}

/// The identities a hub's status names: its fingerprint, and the
/// fingerprints it set aside, each kept only as text.
pub(crate) fn identities_of(status: &serde_json::Value) -> crate::team::commands::HubIdentities {
    crate::team::commands::HubIdentities {
        current: status
            .get("fingerprint")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        retired: status
            .get("retiredFingerprints")
            .and_then(serde_json::Value::as_array)
            .map(|retired| {
                retired
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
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
        /// How often the screen was asked to tell the sidebar again.
        pub told_again: std::sync::atomic::AtomicUsize,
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
            // The app's transport sends only what it lists: one it does not
            // would be answered here, and never in the app.
            let listed = match operation {
                "backend.scope" => "backend.scope.v1",
                _ => super::CAPABILITY,
            };
            assert_eq!(
                crate::dure_backend_transport::operation_capability(operation),
                Some(listed),
                "the app's transport does not send {operation}"
            );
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

        fn tell_sidebar_again(&self) {
            self.told_again.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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
    use dure_phone_hub::app_host::{Home, ScreenAddress};

    fn hub(script: &ScriptedBackend) -> BackendHub<&ScriptedBackend> {
        BackendHub::new(script, "stable".to_string())
    }

    #[test]
    fn a_failure_does_not_name_the_jump_host_that_stopped_the_way_there() {
        let stopped = crate::hub::desktop_host::tests::stopped_at_jump_host();
        let failure = BackendHubError::from_transport(&stopped);
        assert_eq!(failure.wire_code(), stopped.code());
        for told in [failure.to_string(), format!("{failure:?}")] {
            assert!(!told.contains("bastion-2"), "{told}");
        }
    }

    /// A hub's identities as its status names them; a backend from before it
    /// kept those it set aside has none, which proves nothing.
    #[test]
    fn a_hub_s_identities_come_from_its_status() {
        use crate::team::commands::HubIdentities;
        let told = json!({
            "fingerprint": "SHA256:now",
            "retiredFingerprints": ["SHA256:before", 7, null],
        });
        assert_eq!(
            identities_of(&told),
            HubIdentities {
                current: Some("SHA256:now".into()),
                retired: vec!["SHA256:before".into()],
            }
        );
        let older = json!({ "fingerprint": null, "home": "absent" });
        assert_eq!(identities_of(&older), HubIdentities::default());
    }

    /// A home that can't be read now may have phones that know this computer,
    /// so it is never taken for one without an identity.
    #[tokio::test]
    async fn only_an_absent_home_has_no_certificate() {
        let at = |home: &str, fingerprint: Value| {
            let mut answer = status(Value::Null);
            answer["home"] = json!(home);
            answer["fingerprint"] = fingerprint;
            answer
        };
        for (home, fingerprint, named) in [
            ("absent", Value::Null, Ok(None)),
            ("hosted", json!("SHA256:now"), Ok(Some("SHA256:now"))),
            ("copied", json!("SHA256:now"), Ok(Some("SHA256:now"))),
            ("hosted", Value::Null, Err(())),
            ("broken", Value::Null, Err(())),
            ("a later state", Value::Null, Err(())),
        ] {
            let script =
                ScriptedBackend::default().then("phone_hub.status", Ok(at(home, fingerprint)));
            let read = hub(&script).certificate().await.map_err(drop);
            assert_eq!(read, named.map(|name| name.map(str::to_owned)), "{home}");
        }
    }

    /// A backend that can't host says why in the refusal's details. One from
    /// before that gives the code alone.
    #[test]
    fn a_refusal_that_names_what_keeps_the_hub_from_hosting_keeps_it() {
        use crate::dure_backend_transport::DureBackendTransportError;
        let refused = |details| {
            BackendHubError::from_transport(&DureBackendTransportError::with_details(
                "phone_hub_not_hosted",
                "phone_hub_not_hosted",
                details,
            ))
        };
        let why = CannotHost::ReadMutes {
            reason: "busy".into(),
        };
        let said = refused(Some(json!({ "cannotHost": why, "disposition": "failed" })));
        assert_eq!(said, BackendHubError::CannotHost(why));
        assert_eq!(said.wire_code(), "phone_hub_not_hosted");
        for silent in [None, Some(json!({ "disposition": "failed" }))] {
            assert_eq!(refused(silent), BackendHubError::NotHosted);
        }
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
        assert_eq!(hosted.hub.home, Home::Hosted);
        assert!(hosted.relay.registered);
        assert_eq!(
            hosted.hub.owner_channel, None,
            "an older backend leaves it out"
        );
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
    async fn enable_names_this_app_as_owner_and_where_its_identity_is() {
        let relay = json!({ "running": true, "registered": false, "endpoint": "relay:1", "server_id": null, "detail": null });
        let script = ScriptedBackend::default()
            .then("phone_hub.enable", Ok(status(relay.clone())))
            .then("phone_hub.enable", Ok(status(relay)));
        hub(&script).enable("relay:1").await.unwrap();
        hub(&script)
            .with_app_data("/app/data".into())
            .enable("relay:1")
            .await
            .unwrap();
        let asked = script.asked.lock().unwrap();
        assert_eq!(
            asked[0].1,
            json!({ "schemaVersion": 1, "relayEndpoint": "relay:1", "ownerChannel": "stable" })
        );
        assert_eq!(asked[1].1["appData"], "/app/data");
    }

    /// Whoever turns the hub on or begins a pairing, the hub is told the
    /// sidebar again once it said so, and not when it refused.
    #[tokio::test]
    async fn the_sidebar_is_told_again_once_the_hub_may_keep_it() {
        use std::sync::atomic::Ordering;
        let relay = json!({ "running": true, "registered": false, "endpoint": "relay:1", "server_id": null, "detail": null });
        let mut drawing = status(relay.clone());
        drawing["features"] = json!([ONE_TIME_CODES]);
        let refused = || Err(BackendHubError::failed("phone_hub_storage_failed", "full"));
        let script = ScriptedBackend::default()
            .then("phone_hub.enable", Err(BackendHubError::NotHosted))
            .then("phone_hub.status", Ok(drawing))
            .then("phone_hub.draw_code", refused())
            .then("phone_hub.enable", Ok(status(relay)));
        let hub = hub(&script);
        assert!(hub.enable("relay:1").await.is_err());
        assert!(hub.draw_code("phone").await.is_err());
        assert_eq!(script.told_again.load(Ordering::Relaxed), 0);
        hub.enable("relay:1").await.unwrap();
        assert_eq!(script.told_again.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn protected_team_operations_cannot_be_mistaken_for_trial_requests() {
        let body = json!({ "organizationId": "org-test" });
        assert_eq!(team_request(body.clone(), Some(false)).unwrap(), body);
        assert_eq!(
            team_request(body.clone(), None),
            Err(BackendHubError::Unsupported)
        );
        assert_eq!(
            team_request(body, Some(true)).unwrap(),
            json!({ "organizationId": "org-test", "protected": true })
        );
    }

    #[tokio::test]
    async fn only_the_protected_app_retires_trial_hosting_even_with_the_link_off() {
        let mut choice = status(json!({ "running": false, "registered": false }));
        choice["features"] = json!(["team_link_choice.v1", "team_protect.v1"]);
        let trial = json!({ "organizationId": "org-test", "name": "Harbor" });
        let invalid = json!({ "organizationId": "org-other", "name": "" });
        let replies = ScriptedBackend::default()
            .then("phone_hub.status", Ok(choice.clone()))
            .then("phone_hub.status", Ok(choice))
            .then("phone_hub.team_protect", Ok(json!({ "organizations": [] })))
            .then(
                "phone_hub.team_protect",
                Ok(json!({ "organizations": [trial, invalid] })),
            );
        let hub = hub(&replies);
        let old = hub.team_status(Some(false)).await.unwrap();
        let current = hub.team_status(Some(true)).await.unwrap();
        assert_eq!(old, current);
        let trials = hub.protect(true).await.unwrap();
        assert_eq!(trials[0].name.as_deref(), Some("Harbor"));
        assert_eq!(trials[1].name, None);
        assert_eq!(
            replies.asked.lock().unwrap()[2].1,
            json!({"schemaVersion": 1, "listTrial": false})
        );
        assert_eq!(
            replies.asked.lock().unwrap()[3].1,
            json!({"schemaVersion": 1, "listTrial": true})
        );
    }

    #[tokio::test]
    async fn a_team_storage_failure_does_not_hide_a_healthy_phone_hub() {
        let mut choice = status(json!({ "running": false, "registered": false }));
        choice["features"] = json!(["host.v1", "team_link_choice.v1", "team_protect.v1"]);
        let mut active = choice.clone();
        active["features"] = json!(["host.v1", "team_link.v1", "team_protect.v1"]);
        let replies = ScriptedBackend::default()
            .then("phone_hub.status", Ok(choice.clone()))
            .then("phone_hub.status", Ok(choice))
            .then(
                "phone_hub.team_protect",
                Err(BackendHubError::failed(
                    "phone_hub_storage_failed",
                    "closed",
                )),
            )
            .then("phone_hub.status", Ok(active))
            .then(
                "phone_hub.team_protect",
                Err(BackendHubError::failed("team_switch_not_kept", "full")),
            );
        for choice in [None, Some(true), Some(true)] {
            let current = hub(&replies).team_status(choice).await.unwrap();
            assert_eq!(current.hub.features, ["host.v1"]);
        }
    }

    #[tokio::test]
    async fn losing_the_protection_reply_preserves_the_choice_for_the_next_status() {
        let mut active = status(json!({ "running": true, "registered": true }));
        active["features"] = json!(["host.v1", "team_protect.v1", "team_link.v1"]);
        let lost = BackendHubError::failed("backend_transport_unavailable", "lost");
        let replies = ScriptedBackend::default()
            .then("phone_hub.status", Ok(active.clone()))
            .then("phone_hub.team_protect", Err(lost.clone()))
            .then("phone_hub.status", Ok(active))
            .then("phone_hub.team_protect", Ok(json!({ "organizations": [] })));
        let hub = hub(&replies);
        assert_eq!(hub.team_status(Some(true)).await, Err(lost));
        let next = hub.team_status(Some(true)).await.unwrap();
        assert!(next.hub.features.iter().any(|s| s == "team_link.v1"));
    }

    #[tokio::test]
    async fn a_protected_app_stops_a_legacy_team_link_and_keeps_phone_features() {
        let mut active = status(json!({ "running": true, "registered": true }));
        active["features"] = json!(["host.v1", "team_link_choice.v1", "team_link.v1"]);
        let mut off = active.clone();
        off["features"] = json!(["host.v1", "team_link_choice.v1"]);
        let lost = BackendHubError::failed(ANSWER_INVALID, "lost");
        let replies = ScriptedBackend::default()
            .then("phone_hub.status", Ok(active.clone()))
            .then("phone_hub.team_link", Err(lost.clone()))
            .then("phone_hub.status", Ok(active))
            .then("phone_hub.team_link", Ok(off));
        assert_eq!(hub(&replies).team_status(Some(true)).await, Err(lost));
        let current = hub(&replies).team_status(Some(true)).await.unwrap();
        assert_eq!(current.hub.features, ["host.v1"]);
        assert_eq!(
            replies.asked.lock().unwrap()[1].1,
            json!({"schemaVersion": 1, "on": false})
        );
    }

    /// Asked through the operations the app's transport sends, as every one
    /// of these is (`script`).
    #[tokio::test]
    async fn turning_team_chat_on_asks_the_hub_for_it() {
        let relay = json!({ "running": true, "registered": true });
        let script = ScriptedBackend::default().then("phone_hub.team_link", Ok(status(relay)));
        hub(&script).team_link(true).await.unwrap();
        assert_eq!(script.asked.lock().unwrap()[0].1["on"], json!(true));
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
        assert_eq!(started.hub.owner_channel.as_deref(), Some("stable"));
        assert_eq!(
            started.hub.screen,
            Some(ScreenAddress {
                socket: "/run/dure/screen.sock".into(),
                generation: "process-7".into(),
                attached: false
            })
        );
    }

    #[tokio::test]
    async fn only_an_older_backends_invalid_request_retries_the_same_alert_without_chat_buttons() {
        let plain = json!({"kind":"approval","eventId":"event-1","sessionId":"agent-1"});
        let mut current = plain.clone();
        current["chatApproval"] = json!({"interactionSessionId":"chat-1","requestId":"ask-1"});
        let invalid = BackendHubError::failed("phone_hub_request_invalid", "unknown field");
        let lost = BackendHubError::failed(ANSWER_INVALID, "unknown outcome");
        let script = ScriptedBackend::default()
            .then("phone_hub.alert", Err(invalid.clone()))
            .then("phone_hub.alert", Ok(json!({})))
            .then("phone_hub.alert", Err(lost.clone()))
            .then("phone_hub.alert", Err(invalid.clone()));
        let agent = hub(&script);
        let event: PushEvent = serde_json::from_value(current.clone()).unwrap();
        agent
            .alert(&event, Some("codex"), &["host".into()])
            .await
            .unwrap();
        assert_eq!(agent.alert(&event, None, &[]).await, Err(lost));
        let old = serde_json::from_value(plain.clone()).unwrap();
        assert_eq!(agent.alert(&old, None, &[]).await, Err(invalid));
        let asked = script.asked.lock().unwrap();
        assert_eq!(asked.len(), 4);
        for (index, event) in [current, plain].into_iter().enumerate() {
            assert_eq!(
                asked[index].1,
                json!({"schemaVersion":1,"event":event,"provider":"codex","toldByHost":["host"]})
            );
        }
    }

    #[tokio::test]
    async fn a_home_without_an_identity_has_no_phones_to_alert() {
        let alert = json!({ "kind": "done", "eventId": "event-1", "sessionId": "managed_1", "reply": { "terminalEpoch": "7" } });
        let alert: PushEvent = serde_json::from_value(alert).expect("an alert");
        let script = ScriptedBackend::default()
            .then(
                "phone_hub.alert",
                Err(BackendHubError::failed(IDENTITY_ABSENT, IDENTITY_ABSENT)),
            )
            .then(
                "phone_hub.alert",
                Err(BackendHubError::failed("phone_hub_home_copied", "copied")),
            );
        let hub = hub(&script);
        assert_eq!(hub.alert(&alert, None, &[]).await, Ok(()));
        assert!(hub.alert(&alert, None, &[]).await.is_err(), "a copy is not empty");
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
                connected: None,
                device_id: "phone-1".into(),
                label: "Phone".into(),
                redeemed: None,
                alerts: None,
                known_as: None,
                held_hosts: Vec::new(),
                server_key: None,
                direct_hosts: None,
                servers: Default::default(),
                paired_at_ms: None,
                answers_allowed: None,
                answers_declined: false,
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
