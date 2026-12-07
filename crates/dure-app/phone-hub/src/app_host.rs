//! Where the desktop app's phone connection lives: in the app, as every release
//! before the backend could host it, or in the backend, with the app attached
//! as its screen. Never both: the relay keeps the last registration of one
//! identity, so two hosts would take the phones from each other.
//!
//! [`decide`] is the whole rule, as a table. It reads facts and does nothing.
//! [`task`] is the one task that acts on it, and [`app_data`] what the app's
//! data directory remembers of it.

pub mod app_data;
pub mod task;

use serde::{Deserialize, Serialize};

/// The features a backend must list before the app lets it host.
const NEEDED: [&str; 2] = ["host.v1", "screen.v1"];

/// What the local backend says about its phone hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendHub {
    /// It does not declare `phone_hub.v1`.
    Undeclared,
    /// It declares it and does not host yet, or could not say.
    NotYet,
    /// No backend answered, so nobody knows what it declares: it did not start,
    /// or it is gone.
    NoAnswer,
    Status(BackendStatus),
}

/// `phone_hub.status`, as far as the decision needs it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendStatus {
    pub features: Vec<String>,
    pub home: Home,
    /// Why a home is broken.
    pub detail: Option<String>,
    pub server_id: Option<String>,
    pub owner_channel: Option<String>,
    /// Where the screen attaches. None while the backend has no socket for it.
    pub screen: Option<ScreenAddress>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenAddress {
    pub socket: std::path::PathBuf,
    /// The backend generation to name there.
    pub generation: String,
    /// A screen is attached now.
    pub attached: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Home {
    #[default]
    Absent,
    Hosted,
    Copied,
    Broken,
    /// A state a later backend has.
    #[serde(other)]
    Unknown,
}

/// What the app knows about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppFacts {
    pub channel: String,
    /// This is the released app's channel, the only one that may create the
    /// backend's home or move its identity there. A home belongs to its first
    /// channel for good, and a development app that paired first would lock the
    /// released app's phones out.
    pub stable: bool,
    /// This app's phone connection moved to the backend, now or earlier. From
    /// then on the app hosts none and mints no identity, whatever it sees.
    pub handed_over: bool,
    /// The hub was turned on in the app, and its identity is still there.
    pub in_app_on: bool,
    /// The server id of that identity.
    pub in_app_server_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Host in the app, as before the backend could. What was never turned on
    /// stays off.
    InApp,
    /// Keep what is, and ask the backend again soon.
    AskAgain,
    /// The backend hosts this app's phones: attach as its screen.
    Attach,
    /// Move the app's hub to the backend, then attach.
    HandOver,
    /// Nothing runs until the person pairs a phone, which turns the backend's
    /// hub on.
    WaitForPairing,
    /// No hub can run. The person is told why, if there is something to do.
    Off(Option<Notice>),
}

/// What the person is told when the phone connection is off or could not move,
/// each with one way out ([`Notice::action`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "cause", rename_all = "snake_case")]
pub enum Notice {
    /// Dure's folder was copied or restored.
    Copied,
    /// The backend's home cannot be read.
    Broken { reason: String },
    /// The running backend does not host phones, and they moved to one that
    /// does.
    BackendUnsupported,
    /// The move failed, and the app hosts again.
    HandoverFailed { reason: String },
}

/// The one action of a [`Notice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// A copied home: make it this computer's.
    TurnOnHere,
    /// A broken home: set it aside and begin a new one.
    StartOver,
    /// A backend without phones: activate this app's own.
    UseThisAppsBackend,
    /// A failed move: move again.
    TryAgain,
}

impl Notice {
    #[must_use]
    pub fn action(&self) -> Action {
        match self {
            Self::Copied => Action::TurnOnHere,
            Self::Broken { .. } => Action::StartOver,
            Self::BackendUnsupported => Action::UseThisAppsBackend,
            Self::HandoverFailed { .. } => Action::TryAgain,
        }
    }
}

/// Who serves the phones: where pairing, the device list, revoking and alerts
/// go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    #[default]
    InApp,
    /// The hub is on its way to the backend. Nobody serves for a moment.
    Moving,
    Backend,
}

/// What the task publishes, for the Settings page and for alerts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostState {
    pub route: Route,
    pub notice: Option<Notice>,
}

#[must_use]
pub fn decide(app: &AppFacts, backend: &BackendHub) -> Decision {
    let unsupported = || {
        if app.handed_over {
            Decision::Off(Some(Notice::BackendUnsupported))
        } else {
            Decision::InApp
        }
    };
    let status = match backend {
        BackendHub::Undeclared => return unsupported(),
        BackendHub::NotYet => return Decision::AskAgain,
        // A computer whose backend does not start still serves its phones, as
        // it did before a backend could.
        BackendHub::NoAnswer if app.handed_over => return Decision::AskAgain,
        BackendHub::NoAnswer => return Decision::InApp,
        BackendHub::Status(status) => status,
    };
    if !NEEDED
        .iter()
        .all(|needed| status.features.iter().any(|feature| feature == needed))
    {
        return unsupported();
    }
    let owner = status.owner_channel.as_deref() == Some(&app.channel);
    match status.home {
        Home::Hosted if owner => Decision::Attach,
        Home::Absent if app.stable && app.in_app_on && !app.handed_over => Decision::HandOver,
        Home::Absent if app.stable || owner => Decision::WaitForPairing,
        Home::Copied if app.stable => Decision::Off(Some(Notice::Copied)),
        Home::Broken if app.stable => Decision::Off(Some(Notice::Broken {
            reason: status.detail.clone().unwrap_or_default(),
        })),
        // A later backend's state, of a home that is this app's or may become so.
        Home::Unknown if owner || (app.stable && status.owner_channel.is_none()) => {
            Decision::AskAgain
        }
        // Another channel's home, or one only the stable app may act on.
        Home::Absent | Home::Hosted | Home::Copied | Home::Broken | Home::Unknown => {
            let hosted_there =
                app.in_app_server_id.is_some() && app.in_app_server_id == status.server_id;
            // A channel that only once owned a home has none here to wait for.
            let moved = app.handed_over && (app.stable || owner);
            if moved || hosted_there {
                Decision::Off(None)
            } else {
                Decision::InApp
            }
        }
    }
}

#[cfg(test)]
#[path = "app_host_tests.rs"]
mod tests;
