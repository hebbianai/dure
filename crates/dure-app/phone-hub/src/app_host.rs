//! Where the desktop app's phone connection lives: in the backend, with the app
//! attached as its screen, or nowhere while it can't (#1246). The app hosts no
//! hub of its own any more. An app from before that hosted one; its identity is
//! moved to the backend once ([`Decision::HandOver`]).
//!
//! [`decide`] is the whole rule, as a table. It reads facts and does nothing.
//! [`task`] is the one task that acts on it, and [`app_data`] what the app's
//! data directory remembers of it.

pub mod app_data;
pub mod task;

use serde::{Deserialize, Serialize};

/// The feature a backend on Windows lists once phones can come to it (#1954).
/// The ones before it list the others too, and never let a phone in.
pub const ON_WINDOWS: &str = "phones_on_windows.v1";

/// The features a backend must list before the app lets it host.
const NEEDED: &[&str] = if cfg!(windows) {
    &["host.v1", "screen.v1", ON_WINDOWS]
} else {
    &["host.v1", "screen.v1"]
};

/// What the local backend says about its phone hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendHub {
    /// It does not declare `phone_hub.v1`.
    Undeclared,
    /// It declares it and does not host yet, or could not say.
    NotYet,
    /// It tried to host and could not. It goes on trying.
    CannotHost(CannotHost),
    /// No backend answered, so nobody knows what it declares: it did not start,
    /// or it is gone.
    NoAnswer,
    Status(BackendStatus),
}

/// What keeps a backend that should host the phones from it. Its refusal of
/// `phone_hub.*` carries this in its details, under [`CannotHost::DETAIL`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum CannotHost {
    /// The lock that one backend holds can't be taken: `file` is its path.
    Lock { file: String, reason: String },
    /// Which Agents are muted can't be read. It would alert about them all.
    ReadMutes { reason: String },
}

impl CannotHost {
    pub const DETAIL: &str = "cannotHost";

    /// What a refusal's details say. None from a backend that says nothing of
    /// it, or that names a step this app does not know.
    #[must_use]
    pub fn from_details(details: &serde_json::Value) -> Option<Self> {
        Self::deserialize(details.get(Self::DETAIL)?).ok()
    }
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
    /// then on nothing waits to move, whatever the app sees.
    pub handed_over: bool,
    /// An earlier version turned a hub on in the app, and its identity is still
    /// there, to move.
    pub in_app_on: bool,
}

impl AppFacts {
    /// An earlier version's identity waits in the app's data to move. Until it
    /// has, nothing reaches the backend's hub for this app: a pairing could give
    /// the backend a second identity and leave the phones of the first behind.
    #[must_use]
    pub fn waits_to_move(&self) -> bool {
        self.in_app_on && !self.handed_over
    }

    /// Whether the backend's hub may serve this app's phones before the
    /// backend says whose its home is: the released app's, with nothing left
    /// to move. Its pairing may make the home, and that home is its own.
    /// Another channel's would lock the released app's phones out.
    #[must_use]
    pub fn may_pair_first(&self) -> bool {
        self.stable && !self.waits_to_move()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Keep what is, and ask the backend again soon.
    AskAgain,
    /// The same, and tell the person what the backend waits for.
    Blocked(Notice),
    /// The backend hosts this app's phones: attach as its screen.
    Attach,
    /// Move the identity an earlier version hosted in the app to the backend,
    /// then attach.
    HandOver,
    /// Nothing runs until the person pairs a phone, which turns the backend's
    /// hub on.
    WaitForPairing,
    /// No hub serves this app's phones. The person is told why, and what to
    /// do. Without a notice the home is not this app's to reach at all.
    Off(Option<Notice>),
}

/// What the person is told when the phone connection is off or could not move,
/// each with one way out ([`Notice::action`]), or none where the backend goes
/// on trying by itself.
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
    /// The move failed. The identity stays whole in the app's data, and the
    /// phones are off until it moves.
    HandoverFailed { reason: String },
    /// The backend can't take the lock at `file`.
    LockFailed { file: String, reason: String },
    /// The backend can't read which Agents are muted.
    MutesUnreadable { reason: String },
}

impl From<CannotHost> for Notice {
    fn from(why: CannotHost) -> Self {
        match why {
            CannotHost::Lock { file, reason } => Self::LockFailed { file, reason },
            CannotHost::ReadMutes { reason } => Self::MutesUnreadable { reason },
        }
    }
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
    /// None for what ends by itself once the backend can host.
    #[must_use]
    pub fn action(&self) -> Option<Action> {
        match self {
            Self::Copied => Some(Action::TurnOnHere),
            Self::Broken { .. } => Some(Action::StartOver),
            Self::BackendUnsupported => Some(Action::UseThisAppsBackend),
            Self::HandoverFailed { .. } => Some(Action::TryAgain),
            Self::LockFailed { .. } | Self::MutesUnreadable { .. } => None,
        }
    }
}

/// Who serves the phones: where pairing, the device list, revoking and alerts
/// go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    /// Nothing reaches the backend's hub for this app: the task has not said
    /// yet whose the phones are, an identity waits to move or is on its way, or
    /// the home is another channel's. A pairing now could make the backend a
    /// new identity and leave the phones of the old one behind.
    #[default]
    Waiting,
    /// The backend's hub serves this app's phones, or will once the person
    /// pairs one.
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
    let unsupported = Decision::Off(Some(Notice::BackendUnsupported));
    let status = match backend {
        BackendHub::Undeclared => return unsupported,
        // The app starts its own backend at every launch, so one that does not
        // answer is a failure, and the phones are off until it does. Nothing
        // stands in for it: a second hub would be a second owner of the phones'
        // identity.
        BackendHub::NotYet | BackendHub::NoAnswer => return Decision::AskAgain,
        BackendHub::CannotHost(why) => return Decision::Blocked(why.clone().into()),
        BackendHub::Status(status) => status,
    };
    if !NEEDED
        .iter()
        .all(|needed| status.features.iter().any(|feature| feature == needed))
    {
        return unsupported;
    }
    let owner = status.owner_channel.as_deref() == Some(&app.channel);
    match status.home {
        Home::Hosted if owner => Decision::Attach,
        Home::Absent if app.stable && app.waits_to_move() => Decision::HandOver,
        Home::Absent if app.stable || owner => Decision::WaitForPairing,
        Home::Copied if app.stable => Decision::Off(Some(Notice::Copied)),
        Home::Broken if app.stable => Decision::Off(Some(Notice::Broken {
            reason: status.detail.clone().unwrap_or_default(),
        })),
        // A later backend's state, of a home that is this app's or may become so.
        Home::Unknown if owner || (app.stable && status.owner_channel.is_none()) => {
            Decision::AskAgain
        }
        // Another channel's home, or one only the stable app may act on. Such an
        // app serves no phones and reaches no hub: only the released app makes
        // the backend's home.
        Home::Absent | Home::Hosted | Home::Copied | Home::Broken | Home::Unknown => {
            Decision::Off(None)
        }
    }
}

#[cfg(test)]
#[path = "app_host_tests.rs"]
mod tests;
