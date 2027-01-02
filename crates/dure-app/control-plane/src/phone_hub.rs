//! The phone hub, hosted by this backend (#1246).
//!
//! The hub itself is `dure-phone-hub`. This backend hosts it only in a build
//! that advertises [`CAPABILITY`]: until then the desktop app hosts it
//! as before, and nothing here runs.
//!
//! # One capability
//!
//! The phone hub takes one slot in the control-plane manifest, [`CAPABILITY`].
//! What it speaks inside that is negotiated in its own contract:
//! `phone_hub.status` lists [`features`], and a client checks a feature there
//! before it relies on it. A new feature adds a name to that list, not a slot
//! to the manifest.
//!
//! # When it hosts
//!
//! Only the backend that is the mutation authority hosts, and only while it
//! is and holds the host lock ([`home::HubHome::try_lock_host`]). A
//! replacement starts staged while the backend it replaces still serves, so
//! it waits for authority and then for the lock. The old backend lets go of
//! the hub as soon as it is no longer the authority, also when its process
//! goes on running, and only after its relay link has stopped and been
//! joined ([`PhoneHubService::shutdown`]). Otherwise a replaced backend that
//! did not exit would keep the phones, with no screen to show them what the
//! agents do (#1750). The team organizations this backend hosts
//! ([`crate::team`]) are open exactly while it holds the lock: opened when it
//! begins and closed before the lock goes.
//!
//! # What it serves
//!
//! It reaches phones through the relay only: shipped phones never dial a
//! listener. It serves this box's sessions and their conversations, read with
//! the toolchain this backend validated, and this backend's own chat agents
//! (`chats.rs`), and it sends phone alerts (`alerts.rs`): the screen's, and
//! those its own watch raises for this computer's terminal agents
//! (`watch.rs`). On the rows no screen holds, while a paired phone looks,
//! its catalog shows what each of those agents' Hosts showed in the last two
//! passes: its state, the approval or question it waits on, and when a turn the hub
//! saw move ended or began. Beside them it says what recovery does for the
//! agent, from recovery's records (`live_states.rs`).
//!
//! # The screen
//!
//! The desktop app attaches as the hub's screen over a socket of its own
//! (`screen.rs`), whose address `phone_hub.status` hands out. Only the app
//! channel the home belongs to may. It publishes the sidebar's layout, the
//! launch offer and the person's alert rules (kept in the alert record), is
//! told the phones' terminal widths, and answers what only
//! it can: source control, patches, launches, accounts, settings and staged
//! files. Remote servers and the chat agents of other backends are reached
//! through it. With no screen attached, the hub refuses all of those itself,
//! at once.
//!
//! It keeps the sidebar layout the screen last published (`kept_layout.rs`),
//! and seats this backend's running agents that layout does not place
//! (`unplaced.rs`), so a phone that remembers the sidebar lists an agent
//! started while the app was closed. How to reach the sidebar's remote servers
//! it keeps apart, without a secret, and only while the hub is on and a phone
//! is paired or may still redeem a code (`kept_boxes.rs`).

mod agent_context;
mod alerts;
mod answer_block;
pub(crate) mod answer_files;
mod chat_watch;
mod chats;
pub(crate) mod fault_choices;
mod follow_pr;
mod held_pushes;
mod home;
mod inbox_wakes;
mod kept_boxes;
mod kept_file;
mod kept_layout;
mod lead_wait;
mod library_troubles;
mod live_states;
mod local_box;
pub(crate) mod unfinished;
#[cfg(test)]
pub(crate) use local_box::terminal_prompt;
mod mutes;
mod new_agents;
pub(crate) mod notice_record;
pub(crate) mod notices;
pub(crate) mod personal_delivery;
mod personal_direct;
mod personal_files;
pub(crate) mod personal_nudges;
pub(crate) mod personal_ops;
pub(crate) mod personal_passed;
mod personal_phones;
pub(crate) mod personal_progress;
mod personal_receipts;
pub(crate) mod personal_replies;
pub(crate) mod personal_route;
pub(crate) mod personal_secret;
mod reads;
pub(crate) mod reconcile_wakes;
mod recorded_conversations;
pub(crate) mod recovery;
mod registrations;
mod removals;
pub(crate) mod resumes;
mod screen;
pub(crate) mod signed_answers;
mod team_ops;
mod team_switch;
#[cfg(test)]
pub(crate) mod test_support;
mod unplaced;
mod watch;

use crate::backend_log::event::{self, Event, FileStep, HostingStep, OwnFile, SystemRefusal as _};
use crate::backend_log::{record, record_file_failed};
use crate::backend_runtime_root::BackendRuntimeRoot;
use crate::host_pass::Nudges;
use crate::team::{self, TeamHome, TeamHost};
use crate::{BackendDispatchError, HmuxToolchainIdentity, ServiceState};
use alerts::AlertOwner;
use dure_agent_transcripts::TranscriptLocations;
use dure_app::AgentRecordV1;
use dure_app_sqlite::SqliteDomainStore;
use dure_hub_protocol::push::PushId;
use dure_phone_hub::agent_chat::BackendAgentChats;
use dure_phone_hub::agent_read::AgentReads;
use dure_phone_hub::alerts::{AgentFacts, Alert, AlertRules, Producer, Raised};
use dure_phone_hub::app_host::CannotHost;
use dure_phone_hub::conversation::LocalConversations;
use dure_phone_hub::devices::{DeviceRegistry, REMOVAL_UNSAVED};
use dure_phone_hub::host::{
    AgentRecovery, ChatAgents, LocalBox, THIS_BOX_ID, UnplacedAgents, this_box_label,
};
use dure_phone_hub::layout::LayoutState;
use dure_phone_hub::own_boxes::{KnownBoxes, OwnReach, PersonsSsh};
use dure_phone_hub::pairing_codes::{self, PairingCodes, Whom};
use dure_phone_hub::push::{PushEvent, PushService};
use dure_phone_hub::relay_dial::{self, RelayLink, RelayStatus};
use dure_phone_hub::roundtrip::ROUND_TRIP_DEADLINE;
use dure_phone_hub::screen_link::chats::ChatsByProfile;
use dure_phone_hub::screen_link::hub::HubLink;
use dure_phone_hub::screen_link::remote_boxes::{HubBoxes, ScreenBoxes};
use dure_phone_hub::server::{GatewayProcess, HubServices, LocalSessions};
use dure_phone_hub::session_file::{LocalPastes, PasteBudget};
use dure_phone_hub::untold::Untold;
use dure_phone_hub::watched_rows::{self, WatchedRows};
pub(crate) use home::HostLock;
use home::{Adoption, HomeOwner, HomeState, HostedIdentity, HubHome};
use kept_boxes::{BoxesOfPhones, KeptBoxes};
use kept_file::Switch;
use kept_layout::KeptLayout;
pub(crate) use library_troubles::record_library_troubles;
pub(crate) use live_states::LiveStates;
use local_box::NudgedConversations;
use registrations::Registrations;
use screen::ScreenHost;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Digest as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, Weak};
use std::time::{Duration, Instant};
use team_switch::{Choice, Offers, SwitchHome, TeamSwitch, Unsaved};
use tokio::sync::{Mutex, Notify};
use tokio::task::JoinSet;
pub(crate) use watch::{AlertWatch, LimitMoves, owns_limit};

/// The phone hub's one control-plane capability, advertised when this backend
/// hosts the phone hub.
pub(crate) const CAPABILITY: &str = "phone_hub.v1";

/// What this hub speaks inside [`CAPABILITY`], as `phone_hub.status` lists it.
/// - `host.v1`: it hosts the hub on the relay, with pairing, devices, phone
///   alerts and the operations below.
/// - `screen.v1`: the desktop app attaches as its screen. An app lets this
///   backend host only when it lists both.
/// - `alerts.v1`: the hub raises phone alerts itself for this computer's
///   terminal agents, with the app open or closed (`watch.rs`). A screen's
///   alert about one of them waits for the watch to look and goes out once
///   by its event id, and the hub takes the person's rule in `alert_rules`
///   (#1246 S3).
/// - `one_time_codes.v1`: it draws codes that register the phone that redeems
///   them, and takes back one nobody redeemed ([`DRAW_CODE`],
///   [`WITHDRAW_CODE`], #1407).
/// - `host_hub.v1`: it hosts a full Host's own hub (#2247), which a computer
///   turns on over SSH with `host` in [`ENABLE`]. No app is its screen, its
///   relay link runs only while a phone is paired or may pair
///   ([`Hosting::link_wanted`]), phones join it only by a code, and it takes
///   the person's alert choices by [`ALERT_RULES`].
/// - `live_states.v1`: with the app open or closed, the catalog gives each
///   terminal agent's row no screen holds its state, the time a turn the hub
///   saw moved, and what recovery does for it, from the hub's recent
///   readings of its Host and recovery's records (`live_states.rs`, #1246
///   S4). It does while a paired phone takes alerts or asked for the
///   catalog in the last day. No request needs it.
/// - `host_off.v1`: a full Host's own hub can be turned off, which gives up all
///   its phones, and the status names those that have not heard so (#2247).
/// - `held_mutes.v1`: it goes by the mutes this backend holds for the agents it
///   runs (`agent_mute.v1`, #2247), and a phone changes one through it with no
///   screen. A computer pairs a phone with a full Host only where its hub does:
///   otherwise an agent the person muted would alert from there.
/// - `server_key.v1`: the computer takes a phone's key with a code or on request.
pub(crate) const FEATURES: [&str; 9] = [
    "host.v1",
    "screen.v1",
    "alerts.v1",
    "one_time_codes.v1",
    HOST_HUB,
    "host_off.v1",
    "held_mutes.v1",
    live_states::FEATURE,
    "server_key.v1",
];

const HOST_HUB: &str = "host_hub.v1";

/// Listed beside [`FEATURES`] where the person may turn team chat on or off
/// ([`team_switch`]): the app shows the switch only then.
pub(crate) const TEAM_LINK_CHOICE: &str = "team_link_choice.v1";

/// The app may retire trial hosting before the person turns the link on.
const TEAM_PROTECT: &str = "team_protect.v1";

/// Listed beside [`FEATURES`] while the switch is on ([`TeamSwitch::on`]), so
/// the team organizations' link may start here. The app shows the team space,
/// and the ways into it, only then: one switch, so nothing shows that cannot
/// work, and turning it on brings everything in at once.
pub(crate) const TEAM_LINK: &str = "team_link.v1";

/// Listed with [`TEAM_LINK`]: this backend hosts team organizations, with the
/// host operations of D0 6. So a client offers to host a workspace only where
/// its members can reach it.
pub(crate) const TEAM_HOST: &str = "team_host.v1";

/// What `phone_hub.status` lists now.
fn features(switch: TeamSwitch, notices_on: bool) -> Vec<&'static str> {
    let mut features = FEATURES.to_vec();
    if cfg!(windows) {
        // `requested_owner` refuses a hub of the computer's own there.
        features.retain(|feature| *feature != HOST_HUB);
        features.push(dure_phone_hub::app_host::ON_WINDOWS);
    }
    if notices_on {
        features.extend([
            notices::FEATURE,
            dure_hub_protocol::notice::LIMIT_COUNT_FEATURE,
            dure_hub_protocol::notice::LIMIT_FACTS_FEATURE,
        ]);
    }
    if switch.offered.is_some() {
        features.extend([TEAM_LINK_CHOICE, TEAM_PROTECT]);
    }
    if switch.on() {
        features.extend([TEAM_LINK, TEAM_HOST]);
    }
    features
}

const STATUS: &str = "phone_hub.status";
const ENABLE: &str = "phone_hub.enable";
const DISABLE: &str = "phone_hub.disable";
/// Registers a phone before any has the code, for phone apps that cannot
/// redeem one. It goes once those are gone (#1407).
const PAIR: &str = "phone_hub.pair";
const DRAW_CODE: &str = "phone_hub.draw_code";
const WITHDRAW_CODE: &str = "phone_hub.withdraw_code";
const DEVICES: &str = "phone_hub.devices";
const REVOKE: &str = "phone_hub.revoke";
const ALERT: &str = "phone_hub.alert";
/// A computer asks a full Host's own hub which of its phones it told of one
/// alert, so it does not tell them again (`alert_told.rs`, #2247).
const ALERT_TOLD: &str = "phone_hub.alert_told";
const START_OVER: &str = "phone_hub.start_over";
/// The person turns team chat on or off for this computer (`team_switch`).
const TEAM_LINK_SET: &str = "phone_hub.team_link";
/// A maintainer offers this computer the switch for an internal trial, takes
/// the offer back, or asks how it stands.
const TEAM_TRIAL: &str = "phone_hub.team_trial";
/// A computer tells a full Host's own hub the person's alert rules, which no
/// screen tells it (#2247).
const ALERT_RULES: &str = "phone_hub.alert_rules";
/// A computer tells a full Host's own hub whether one of its phones may answer
/// for the person, signed by that computer's app (`signed_answers.rs`, #3460).
const PHONE_ANSWERS: &str = "phone_hub.phone_answers";

/// Refused: a full Host's own hub where an app's home is, or in a Dure home
/// an app has used, whose identity its phones may already trust. That app
/// pairs its phones itself.
const APP_HOME: &str = "phone_hub_home_used_by_app";
/// Refused: an app's hub in a full Host's own hub's home.
const HOST_HOME: &str = "phone_hub_home_is_a_host_hub";
/// Refused: registering a phone ahead on a full Host's own hub, or on Windows.
const CODES_ONLY: &str = "phone_hub_pairs_by_code";
/// Refused: giving up the phones of a hub whose device list is lost.
const PHONES_UNKNOWN: &str = "phone_hub_phones_unknown";
/// Refused: alert choices, or whom the person allows to answer, told to a hub
/// whose app says so itself.
const CHOICES_FROM_SCREEN: &str = "phone_hub_choices_from_screen";

/// Refused: a hub of the computer's own on Windows. Another computer turns that
/// one on over SSH, which Windows doesn't take yet (#1954).
const UNSUPPORTED_ON_WINDOWS: &str = "unsupported_on_windows";

/// The operations this service answers.
pub(crate) const OPERATIONS: [&str; 22] = [
    STATUS,
    ENABLE,
    DISABLE,
    PAIR,
    DRAW_CODE,
    WITHDRAW_CODE,
    DEVICES,
    REVOKE,
    ALERT,
    ALERT_TOLD,
    START_OVER,
    TEAM_LINK_SET,
    TEAM_TRIAL,
    ALERT_RULES,
    PHONE_ANSWERS,
    team_ops::CREATE,
    team_ops::SEAL,
    team_ops::LIST,
    team_ops::PROTECT,
    team_ops::FREEZE,
    team_ops::UNFREEZE,
    team_ops::DELETE,
];

/// The waits between tries to host that failed: the first, and the longest
/// they grow to.
const FIRST_REST: Duration = Duration::from_secs(1);
const LONGEST_REST: Duration = Duration::from_secs(30);

/// How long the relay link outlives a phone's removal. A phone that was connected
/// is cut off at once and comes back within seconds; only then does it hear that
/// it was removed (#1413). Nobody else is let in meanwhile.
const LAST_WORDS: Duration = Duration::from_secs(45);

/// How often the hub looks whether this backend is still the authority, and
/// tries the host lock while another process holds it. A replaced backend
/// lets go of the phones within this, and the next one takes them within
/// this after that.
const FOLLOW_PACE: Duration = Duration::from_secs(2);

/// Allow one second for delivery and recording, then one for cancellation.
pub(crate) const PERSONAL_TASK_GRACE: Duration = Duration::from_secs(1);

/// How often a stop that could not be saved is tried again.
const SAVED_AGAIN: Duration = Duration::from_secs(30);

/// Whether this build hosts the phone hub.
pub(crate) fn hosts() -> bool {
    crate::control_plane_capabilities()
        .iter()
        .any(|capability| capability == CAPABILITY)
}

pub(crate) struct PhoneHubService {
    home: HubHome,
    /// Where the pictures a phone attaches to a prompt are saved: the app's
    /// chat attachments, beside the desktop composer's (`prompt_images`).
    attachments: PathBuf,
    switch: SwitchHome,
    team: TeamHome,
    /// Where its person's personal workspace is kept (#2651).
    personal: TeamHome,
    hmux: HmuxToolchainIdentity,
    /// Where this user's agents keep their transcripts.
    transcripts: TranscriptLocations,
    /// This person's SSH files.
    ssh: PersonsSsh,
    push: Arc<PushService>,
    /// How long one request of a phone to a chat agent may take.
    pub(crate) chat_deadline: Duration,
    runtime_root: BackendRuntimeRoot,
    /// This backend's generation, which a screen must name.
    generation: String,
    /// The pace of [`Self::host_while`]: [`FOLLOW_PACE`], but in a test.
    follow_pace: Duration,
    hosting: Mutex<Option<Hosting>>,
    /// What the watch raises through, kept beside `hosting` for a reader
    /// that cannot wait for it.
    alerting: std::sync::Mutex<Option<Alerting>>,
    /// The sidebar layout of this hosting, beside `hosting` for the same
    /// reason: it names this backend's agents as the desktop shows them
    /// ([`Self::agent_name`]), also to a phone's request.
    layout: std::sync::Mutex<Option<Arc<LayoutState>>>,
    /// The Host pass's nudges: through them the watch reads at once an agent
    /// the screen alerted about, or one a phone wrote to through this hub.
    /// Made with the hub, which may nudge before the pass starts.
    nudges: Nudges,
    /// Told when something was stopped and could not be saved.
    stopped_unsaved: tokio::sync::Notify,
    /// Set as the backend ends: hosting stops, and does not begin again
    /// ([`PhoneHubService::host_while`]).
    closing: tokio::sync::watch::Sender<bool>,
    /// What kept the last try to host from it, for whoever asks this hub.
    cannot_host: std::sync::Mutex<Option<CannotHost>>,
    /// The notices this backend takes, also with no hub hosted here.
    pub(crate) notices: notices::Notices,
    /// The values the person gave its agents' commands (#2843).
    pub(crate) secrets: personal_secret::Secrets,
    /// Quiet interim progress updates for unanswered direct conversations (#3568).
    pub(crate) personal_progress: personal_progress::PersonalProgressStore,
    /// The files agents' answers carry, while they are read (#4479).
    pub(crate) answer_files: answer_files::Reads,
    /// The clock of the rows the hub's readers keep: the wall clock, but in
    /// a test.
    rows_clock: watched_rows::Clock,
}

/// What the hub's own watch raises alerts through, while this backend hosts
/// a home of its own.
#[derive(Clone)]
struct Alerting {
    owner: Arc<AlertOwner>,
    registry: Arc<DeviceRegistry>,
    push: Arc<PushService>,
    /// The sidebar, with each agent's mute.
    layout: Arc<LayoutState>,
    /// The link to the desktop's screen, which tells whether one is attached.
    screen: Arc<HubLink>,
    /// What the hub's readers read of each agent, which the catalog serves
    /// for the rows no screen holds (`live_states.rs`).
    rows: Arc<WatchedRows>,
    /// The phones the push service has not taken yet.
    registrations: Arc<Registrations>,
    /// Silent background wake scheduler for settled alerts (#5689).
    wakes: Arc<reconcile_wakes::ReconcileWakes>,
    /// The service that holds the mutes of the agents it runs.
    backend: Weak<ServiceState>,
}

impl Alerting {
    /// Whether the person muted the agent `agent_id`, listed under `key`: as
    /// this backend holds it, where anybody set it here. Otherwise, as for an
    /// agent of another backend, by its seat in the screen's sidebar.
    fn muted(&self, key: &str, agent_id: &str) -> bool {
        self.backend
            .upgrade()
            .and_then(|backend| backend.agent_mutes.held(agent_id))
            .unwrap_or_else(|| watch::muted(&self.layout.get(), key, agent_id))
    }
}

/// While this backend holds the host lock.
struct Hosting {
    /// Declared before the lock, so that however hosting ends, the stores
    /// are told to let go of their files before the lock goes.
    team: Arc<TeamHost>,
    /// Its person's personal workspace, with its own switch. Declared before
    /// the lock for the same reason.
    personal: Arc<team::PersonalWorkspace>,
    personal_tasks: JoinSet<()>,
    stop_sweep: Arc<Notify>,
    /// Whether members may reach the team organizations here.
    switch: TeamSwitch,
    /// What turned it off and is not kept yet: tried again at each request, by
    /// itself (`save_what_was_stopped`), and as this backend ends.
    unsaved: Unsaved,
    /// The team organizations' own link to the relay, and the route it was
    /// started with, while it runs.
    team_link: Arc<RelayLink>,
    team_route: Option<dure_team::host::Route>,
    /// Who the link's connections are let in by, while it runs.
    team_gate: Option<Arc<team::Gate>>,
    /// The organizations whose stores failed to judge a member's hello, for
    /// as long as this hosting lasts.
    team_faults: Arc<dure_phone_hub::team_gate::TeamFaults>,
    state: HomeState,
    /// The identities Start over set aside in this home.
    retired: Vec<String>,
    link: Arc<RelayLink>,
    /// The sidebar layout this hub keeps for its phones.
    kept: Arc<KeptLayout>,
    /// How its remote servers are reached, while a phone may use it.
    boxes: Arc<KeptBoxes>,
    /// What it signs in to them with, and whom it trusts, while no app is open.
    ssh: PersonsSsh,
    /// What it has under way with them.
    reach: Arc<OwnReach>,
    /// The one way an alert leaves this backend.
    alerts: Arc<AlertOwner>,
    /// Silent background wake scheduler for settled alerts (#5689).
    wakes: Arc<reconcile_wakes::ReconcileWakes>,
    /// What the hub's readers read of each agent, in memory only.
    rows: Arc<WatchedRows>,
    /// When the push service is asked again about a phone it has not taken.
    registrations: Arc<Registrations>,
    /// Whether this backend takes notices (`notices.rs`).
    notices_on: bool,
    screen: ScreenHost,
    /// The one-time codes drawn while this backend hosts.
    codes: Arc<PairingCodes>,
    /// The phones removed while this backend hosts that have not heard so.
    untold: Arc<Untold>,
    /// Each phone's paste budget while this backend hosts.
    pastes: Arc<PasteBudget>,
    /// Until when the link stays up for the code that whoever turned the hub on
    /// draws next. A drawn code ends it.
    wanted_until: Option<Instant>,
    /// Until when the link stays up for a phone that was removed while it ran,
    /// which comes back to hear so ([`LAST_WORDS`]).
    last_words_until: Option<Instant>,
    /// Whether the phone list held none when it was last read. The home notes
    /// it too, for the next host.
    no_phone: bool,
    /// The service this hub answers for.
    backend: Weak<ServiceState>,
    /// Last, so that it goes last: whatever above still writes to the home does
    /// so before another process may host it.
    lock: Arc<HostLock>,
}

/// Each link's thread holds what the link serves, so nothing here would go
/// while one runs. A hub that is only dropped ends both here, but does not
/// wait for them: only [`PhoneHubService::shutdown`], which has, lets go of the
/// host lock after their last write.
impl Drop for Hosting {
    fn drop(&mut self) {
        self.link.stop();
        self.team_link.stop();
        if let Some(gate) = self.team_gate.take() {
            gate.end();
        }
    }
}

impl Hosting {
    /// Remove the phones `whom` names, with the codes drawn for them. Each is cut
    /// off at once, and the link stays for it to come back and hear so
    /// ([`LAST_WORDS`]). Whether there was anything to remove.
    ///
    /// Fails with [`REMOVAL_UNSAVED`] when all that is done and the list could
    /// not be saved.
    fn remove_phones(&mut self, whom: Whom<'_>) -> Result<bool, BackendDispatchError> {
        let registry = &hosted(self)?.registry;
        let revoked = self
            .untold
            .removing(|| self.codes.revoke(registry, whom))
            .map_err(|error| BackendDispatchError::from(error.to_string()))?;
        // Also one the list no longer named.
        if let Whom::One(device_id) = whom {
            self.link.disconnect_device(device_id);
            self.wakes.forget_phone(device_id);
        }
        if matches!(whom, Whom::Everyone) {
            self.wakes.clear();
        }
        for phone in &revoked.phones {
            self.link.disconnect_device(&phone.device_id);
            self.wakes.forget_phone(&phone.device_id);
        }
        if matches!(hosted(self)?.registry.recorded(), Ok(Some(list)) if list.devices.is_empty()) {
            // Also a phone that came and went between two looks.
            self.reach.leave();
        }
        // Whatever it was turned on for has come and gone, or is not wanted.
        if revoked.any() || matches!(whom, Whom::Everyone) {
            self.wanted_until = None;
        }
        if revoked.any() && self.link.status().running {
            self.last_words_until = Some(Instant::now() + LAST_WORDS);
        }
        if !hosted(self)?.registry.is_saved() {
            return Err(BackendDispatchError::from(REMOVAL_UNSAVED));
        }
        Ok(revoked.any())
    }

    /// What the home holds now. One that can't be read is logged as it is found.
    fn read_state(&mut self, home: &HubHome) {
        let was_broken = matches!(self.state, HomeState::Broken(_));
        self.state = home.state(&self.lock);
        if !was_broken && matches!(self.state, HomeState::Broken(_)) {
            record(event::phone_home_broken());
        }
    }

    /// Read the home again, after something changed it.
    fn read(&mut self, home: &HubHome) {
        self.read_state(home);
        self.retired = home.retired(&self.lock);
        self.look_for_phones(home);
        // Before a screen may attach, which tells it at once.
        self.tend_kept();
        self.screen.link.set_owner(self.screen_channel());
    }

    /// See whether a phone is paired, while the list says so. One that is gone or
    /// can't be read changes nothing: it counts as it last was. A phone may also
    /// pair over a link that runs while the home reads broken.
    fn look_for_phones(&mut self, home: &HubHome) {
        let list = match &self.state {
            HomeState::Absent => return,
            HomeState::Broken(_) => {
                if !kept_file::is_own_folder(&home.directory()).unwrap_or(false) {
                    return;
                }
                home.devices.recorded()
            }
            HomeState::Hosted(identity) => identity.registry.recorded(),
        };
        if let Ok(Some(list)) = list {
            let had_one = !self.no_phone;
            self.no_phone = list.devices.is_empty();
            if had_one && self.no_phone {
                // The person just turned it off, also where a code is still live.
                self.reach.leave();
            }
        }
        // Nothing is written into a home that can't be read.
        if matches!(self.state, HomeState::Broken(_)) || home.notes_no_phone() == self.no_phone {
            return;
        }
        if let Err(error) = home.note_no_phone(&self.lock, self.no_phone) {
            record_file_failed(OwnFile::PhoneNote, FileStep::Write, &error);
        }
    }

    /// Whether a phone is paired with this identity. A list that is gone or can't
    /// be read holds one unless it last held none: an error ends nothing, and
    /// opens nothing that was turned off.
    fn paired(&self, identity: &HostedIdentity) -> bool {
        match identity.registry.recorded() {
            Ok(Some(list)) => !list.devices.is_empty(),
            Ok(None) | Err(_) => !self.no_phone,
        }
    }

    /// Whether the home can't say what to do for its phones, while it may have
    /// one: it reads broken, or it has no record. A copy of a home has none
    /// either: its phones come once the person turns it on here, and go by what
    /// was kept for them. Then everything stays as it is.
    fn cannot_say(&self) -> bool {
        match &self.state {
            HomeState::Absent => false,
            HomeState::Broken(_) => !self.no_phone,
            HomeState::Hosted(identity) => identity.record.is_none() && self.paired(identity),
        }
    }

    /// The relay a full Host's own hub keeps once a phone is paired: its phones
    /// reach it there, and a second computer that turns it on uses the same one.
    fn kept_relay(&self, identity: &HostedIdentity, owner: &HomeOwner) -> Option<String> {
        let record = identity.record.as_ref()?;
        (owner.is_host() && self.paired(identity))
            .then(|| record.relay_endpoint.clone())
            .flatten()
    }

    /// Keep what is there for phones alone exactly while one may come: the
    /// sidebar, the person's alert choices and how servers are reached (#2485).
    /// Phones come and go without the hub being asked, so this is looked at
    /// again after every request and at the backend's own pace.
    fn tend_kept(&self) {
        let switch = self.kept_switch();
        self.kept.tend(switch);
        // A computer tells a full Host's own hub its choices once and is gone.
        let told_here = self.is_host() || self.screen.link.attached();
        self.alerts.tend(switch, told_here);
        if switch == Switch::Off {
            self.wakes.clear();
        }
        // No screen tells a full Host's own hub of servers, and what a copy says
        // of them is another computer's.
        let copied = matches!(&self.state, HomeState::Hosted(identity) if identity.copied);
        let servers = if copied || (switch == Switch::On && self.is_host()) {
            Switch::Off
        } else {
            switch
        };
        self.boxes.tend(servers);
    }

    /// Whether anything may be kept for phones.
    fn kept_switch(&self) -> Switch {
        let broken = matches!(self.state, HomeState::Broken(_));
        if self.cannot_say() || (broken && self.codes.any_open()) {
            Switch::Unknown
        } else if self.phone_may_come() {
            Switch::On
        } else {
            Switch::Off
        }
    }

    /// Whether a phone may come to this hub: the hub is on, and a phone is
    /// paired or may still redeem a code drawn here ([`Self::paired`]).
    fn phone_may_come(&self) -> bool {
        let HomeState::Hosted(identity) = &self.state else {
            return false;
        };
        // A copy of a home has no record.
        let on = identity
            .record
            .as_ref()
            .is_some_and(|record| record.relay_endpoint.is_some());
        on && (self.codes.any_open() || self.paired(identity))
    }

    /// Whose home this is, as its record names it, also for a copy.
    fn owner(&self) -> Option<&HomeOwner> {
        match &self.state {
            HomeState::Hosted(identity) => identity.owner.as_ref(),
            HomeState::Absent | HomeState::Broken(_) => None,
        }
    }

    /// The app channel whose app may attach as the screen: the owner of a
    /// home that is no copy, and only an app's.
    fn screen_channel(&self) -> Option<String> {
        match &self.state {
            HomeState::Hosted(identity) => identity
                .record
                .as_ref()
                .and_then(|record| record.owner().screen_channel().map(str::to_string)),
            HomeState::Absent | HomeState::Broken(_) => None,
        }
    }

    /// Whether this is a full Host's own hub (#2247).
    fn is_host(&self) -> bool {
        self.owner().is_some_and(HomeOwner::is_host)
    }

    /// Whether the relay link should run now: while a phone may come, while
    /// whoever turned the hub on may draw a code, and for a moment after a phone
    /// was removed. Removing the last phone is what turns the connection off
    /// (#2485), and an unused hub holds no place at the relay.
    fn link_wanted(&self) -> bool {
        let still = |until: Option<Instant>| until.is_some_and(|until| Instant::now() < until);
        let may_come = match self.state {
            HomeState::Absent => return false,
            // Nothing is started there, and it had no phone (`tend_link`).
            HomeState::Broken(_) => self.codes.any_open(),
            HomeState::Hosted(_) => self.phone_may_come(),
        };
        may_come || still(self.wanted_until) || still(self.last_words_until)
    }

    /// Stop the relay link and wait for it. The threads that serve phones may
    /// be waiting for the screen or for a server, so that is ended first.
    async fn stop_link(&self) {
        let _held = self.screen.link.hold();
        let _ended = self.reach.hold();
        stop_link(&self.link).await;
    }

    /// Stop the team organizations' link and wait for it: its connections are
    /// closed first, so that a watch woken then finds its own gone.
    async fn stop_team_link(&mut self) {
        self.team.set_closer(None);
        self.team_route = None;
        let (link, gate) = (Arc::clone(&self.team_link), self.team_gate.take());
        let _ = tokio::task::spawn_blocking(move || {
            link.stop();
            if let Some(gate) = gate {
                gate.end();
            }
            link.join();
        })
        .await;
    }

    /// Keep the workspace open during the grace to record the whole decision.
    /// Let outstanding work finish under the host lock so a blocking Host call
    /// keeps its typing claim and a Chat steer can still record a refusal.
    /// A receipt that outlasts the grace cannot be recorded in the closed
    /// workspace. A typed Work message keeps its unconfirmed notice.
    async fn stop_personal(&mut self) {
        self.stop_sweep.notify_one();
        let drain = async { while self.personal_tasks.join_next().await.is_some() {} };
        let drained = tokio::time::timeout(PERSONAL_TASK_GRACE, drain)
            .await
            .is_ok();
        self.personal.close().await;
        if !drained {
            if self.personal.work_in_flight() {
                self.personal_tasks.detach_all();
            } else {
                let _ =
                    tokio::time::timeout(PERSONAL_TASK_GRACE, self.personal_tasks.shutdown()).await;
            }
        }
    }

    /// The remote servers this hub reaches itself, for the phones it has.
    fn boxes_of_phones(&self) -> Arc<dyn KnownBoxes> {
        let phones = match &self.state {
            HomeState::Hosted(identity) => Some(Arc::clone(&identity.registry)),
            HomeState::Absent | HomeState::Broken(_) => None,
        };
        let boxes = Arc::clone(&self.boxes);
        Arc::new(BoxesOfPhones { boxes, phones })
    }

    /// This box's sessions as a phone lists them, counted by `local`, with
    /// what `recovery` does for its agents.
    fn local_sessions(
        &self,
        local: Arc<dyn LocalBox>,
        chats: Arc<dyn ChatAgents>,
        unplaced: Arc<dyn UnplacedAgents>,
        recovery: Arc<dyn AgentRecovery>,
    ) -> LocalSessions {
        LocalSessions {
            box_id: THIS_BOX_ID.to_string(),
            box_label: this_box_label(),
            layout: self.kept.layout(),
            chats,
            local,
            remotes: Arc::new(HubBoxes::new(
                ScreenBoxes::new(Arc::clone(&self.screen.link)).on(this_box_label()),
                self.boxes_of_phones(),
                self.ssh.clone(),
                Arc::clone(&self.reach),
            )),
            unplaced,
            rows: Some(Arc::clone(&self.rows)),
            live_states: true,
            recovery,
            reads: None,
            questions: Default::default(),
        }
    }
}

impl PhoneHubService {
    pub(crate) fn new(
        dure_home: &Path,
        hmux: HmuxToolchainIdentity,
        transcripts: TranscriptLocations,
        push: PushService,
        runtime_root: BackendRuntimeRoot,
        generation: &str,
    ) -> Self {
        Self {
            home: HubHome::in_dure_home(dure_home),
            attachments: dure_home.join("chat-attachments"),
            switch: SwitchHome::new(dure_home.to_path_buf(), Offers::of_this_build()),
            team: TeamHome::in_dure_home(dure_home),
            personal: TeamHome::personal_in(dure_home),
            hmux,
            transcripts,
            ssh: persons_ssh(dure_home),
            push: Arc::new(push),
            chat_deadline: ROUND_TRIP_DEADLINE,
            runtime_root,
            generation: generation.to_string(),
            follow_pace: FOLLOW_PACE,
            hosting: Mutex::new(None),
            alerting: std::sync::Mutex::new(None),
            layout: std::sync::Mutex::new(None),
            nudges: Nudges::default(),
            stopped_unsaved: tokio::sync::Notify::new(),
            closing: tokio::sync::watch::Sender::new(false),
            cannot_host: std::sync::Mutex::new(None),
            notices: notices::Notices::new(dure_home, notices::offered()),
            secrets: personal_secret::Secrets::default(),
            personal_progress: personal_progress::PersonalProgressStore::new(dure_home),
            answer_files: answer_files::Reads::default(),
            rows_clock: Arc::new(alerts::now_ms),
        }
    }

    /// The rows the hub's readers keep go by `clock` from the next hosting
    /// on, as a test's watch does.
    #[cfg(test)]
    pub(crate) fn time_rows_by(&mut self, clock: watched_rows::Clock) {
        self.rows_clock = clock;
    }

    /// As a build with `offers` would be.
    #[cfg(test)]
    fn offering(mut self, offers: Offers) -> Self {
        self.switch.offers = offers;
        self
    }

    /// What the Host pass reads between two passes for the watch.
    pub(crate) fn nudges(&self) -> Nudges {
        self.nudges.clone()
    }

    /// What the watch raises through now: none without a home, or with a
    /// copied one, which sends nothing.
    fn alerting(&self) -> Option<Alerting> {
        self.alerting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Background wake scheduler while this backend hosts a non-copied home.
    pub(crate) fn wakes(&self) -> Option<Arc<reconcile_wakes::ReconcileWakes>> {
        self.alerting().map(|alerting| alerting.wakes)
    }

    /// The chat agents whose last turn in a cloud the hub's feed told as
    /// unconfirmed ([`WatchedRows::unconfirmed`]).
    fn unconfirmed_cloud_turns(&self) -> Vec<String> {
        self.alerting()
            .map(|alerting| alerting.rows.unconfirmed())
            .unwrap_or_default()
    }

    /// Whether any watched terminal row currently shows an expired sign-in
    /// ([`WatchedRows::has_signed_out`]).
    pub(super) fn has_signed_out_terminal(&self) -> bool {
        self.alerting()
            .is_some_and(|alerting| alerting.rows.has_signed_out())
    }

    /// The name the person knows one of this backend's Agents by (#3088),
    /// wherever the hub names it to them: the title the desktop's sidebar
    /// shows for it, as the attached screen published it to this hosting. With
    /// no screen, the name somebody gave it (#1978), then the title the last
    /// screen left. Else the name it is registered by, which stays an
    /// address. So a phone names an agent as the desktop does. Read without
    /// waiting for the hub.
    pub(crate) async fn agent_name(
        &self,
        store: &SqliteDomainStore,
        record: AgentRecordV1,
    ) -> String {
        let given = store
            .given_agent_names(std::slice::from_ref(&record.agent_id))
            .await
            .ok()
            .and_then(|named| named.into_iter().next()?.1);
        let layout = self
            .layout
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match layout {
            Some(layout) => layout.agent_title(record.agent_id.as_str(), given),
            None => given,
        }
        .unwrap_or(record.display_name)
    }

    /// Keep what the watch raises through, and the layout agents are named
    /// by, as `hosting` now has them.
    fn hold_readers(&self, hosting: Option<&Hosting>) {
        if let Some(hosting) = hosting {
            let registry = match &hosting.state {
                HomeState::Hosted(identity) if !identity.copied => {
                    Some(Arc::clone(&identity.registry))
                }
                _ => None,
            };
            hosting.wakes.set_registry(registry);
        }
        let alerting = hosting.and_then(|hosting| match &hosting.state {
            HomeState::Hosted(identity) if !identity.copied => Some(Alerting {
                owner: Arc::clone(&hosting.alerts),
                registry: Arc::clone(&identity.registry),
                push: Arc::clone(&self.push),
                layout: hosting.kept.layout(),
                screen: Arc::clone(&hosting.screen.link),
                rows: Arc::clone(&hosting.rows),
                registrations: Arc::clone(&hosting.registrations),
                wakes: Arc::clone(&hosting.wakes),
                backend: Weak::clone(&hosting.backend),
            }),
            _ => None,
        });
        *self.alerting.lock().unwrap_or_else(PoisonError::into_inner) = alerting;
        *self.layout.lock().unwrap_or_else(PoisonError::into_inner) =
            hosting.map(|hosting| hosting.kept.layout());
    }

    pub(crate) async fn dispatch(
        &self,
        operation: &str,
        body: &Value,
    ) -> Result<Value, BackendDispatchError> {
        if operation == ALERT {
            let request: AlertRequest = parse(body)?;
            let (registry, owner) = self.alert_owner().await?;
            let alert = Alert::from_screen(&request.event, request.provider)
                .ok_or_else(|| BackendDispatchError::from("phone_hub_request_invalid"))?;
            if let Some(subject) = &alert.about {
                self.let_the_watch_look(&owner, subject.key.as_str()).await;
                if owner.rules().agent_messages
                    && matches!(
                        alert.occasion,
                        dure_phone_hub::alerts::Occasion::Question
                            | dure_phone_hub::alerts::Occasion::Failure
                    )
                    && let Some(backend) = self.alerting().and_then(|a| a.backend.upgrade())
                    && Box::pin(watch::owns_limit_for_session(
                        &backend,
                        subject.key.as_str(),
                        &alert.event_id,
                        crate::now_ms().unwrap_or(0),
                    ))
                    .await
                {
                    return Ok(json!({ "schemaVersion": 1 }));
                }
            }
            let raised = owner
                .raise(
                    registry,
                    Arc::clone(&self.push),
                    alert,
                    Producer::Screen,
                    AgentFacts::default(),
                    &request.told_by_host,
                )
                .await;
            return match raised {
                Raised::Failed(why) => Err(BackendDispatchError::from(format!(
                    "phone_hub_alert_failed: {why}"
                ))),
                Raised::NotHosted => Err(not_hosted()),
                Raised::Sent { .. } | Raised::AlreadySent | Raised::Held(_) | Raised::NoPhone => {
                    Ok(json!({ "schemaVersion": 1 }))
                }
            };
        }
        if operation == ALERT_TOLD {
            let request: AlertToldRequest = parse(body)?;
            let devices = self.told_of(&request).await?;
            return Ok(json!({ "schemaVersion": 1, "devices": devices }));
        }
        let mut hosting = self.hosting.lock().await;
        let hosting = hosting.as_mut().ok_or_else(|| {
            // Only the answer to an app that asks how the hub is says why.
            if operation == STATUS {
                self.why_not_hosted()
            } else {
                not_hosted()
            }
        })?;
        self.switch
            .keep_stopped(&hosting.lock, &mut hosting.unsaved);
        let answer = if team_ops::OPERATIONS.contains(&operation) {
            team_ops::dispatch(hosting, self, operation, body).await
        } else {
            self.hub_operation(hosting, operation, body).await
        };
        if hosting.unsaved.any() {
            self.stopped_unsaved.notify_one();
        }
        self.tend_link(hosting).await;
        hosting.tend_kept();
        // What changed the hub changes how members reach this host.
        self.refresh_team(hosting).await;
        self.hold_readers(Some(hosting));
        answer
    }

    /// Which of the phones a computer asks about have the alert from this hub.
    /// None while its relay link is down: a phone that opened the alert could
    /// not reach the agent here, and the computer's copy can. An alert this
    /// hub has not told yet has its watch look at the agent first, as a
    /// screen's does, and one being sent is waited for, together for three
    /// quarters of a look's budget: the computer waits a whole one in all, and
    /// an answer it no longer waits for tells it nothing.
    async fn told_of(
        &self,
        request: &AlertToldRequest,
    ) -> Result<Vec<String>, BackendDispatchError> {
        let (_, owner) = self.alert_owner().await?;
        let linked = self
            .hosting
            .lock()
            .await
            .as_ref()
            .is_some_and(|hosting| hosting.link.status().registered);
        if !linked {
            return Ok(Vec::new());
        }
        let (event, devices) = (request.event_id.as_str(), request.devices.as_slice());
        let told = async {
            if owner.told_by_now(event, devices).len() < devices.len()
                && let Some(key) = &request.session_id
            {
                self.let_the_watch_look(&owner, key.as_str()).await;
            }
            owner.told(event, devices).await
        };
        Ok(tokio::time::timeout(self.nudges.budget() * 3 / 4, told)
            .await
            .unwrap_or_else(|_| owner.told_by_now(event, devices)))
    }

    /// While the watch runs, the screen's alert about the agent `key`, and a
    /// computer's question about one ([`Self::told_of`]), wait for it to look
    /// at what the agent's Host on this computer shows now (design 4.1): the
    /// pass reads the session at once, and what the watch tells, with an
    /// approval's answer, goes first. The screen's alert then goes on as
    /// always, and finds that episode sent by its shared event id. Nothing
    /// is held back: what the watch did not tell, as a wait its first look
    /// recorded or one the hub's own rules hold, the screen's alert tells.
    /// The wait is bounded by the probe's budget, and ends at once when no
    /// Host here has a state the watch can read.
    async fn let_the_watch_look(&self, owner: &AlertOwner, key: &str) {
        if !owner.watch_runs() {
            return;
        }
        let mut look = owner.await_look(key);
        let _ = tokio::time::timeout(self.nudges.budget(), async {
            if self.nudges.here(key).await == Some(true) {
                look.looked().await;
            }
        })
        .await;
    }

    /// Hosts the team organizations by the route the hub now gives, and
    /// keeps their own link to the relay registered under it while there is
    /// one, organizations or not: with none, the gate admits nobody, after
    /// the same work as for anyone else (#1452 review). Only while the switch
    /// is on: off, the link is gone and members find this computer offline,
    /// as when it sleeps, not a host that does not know them (the lead's
    /// addendum to D0 3.4, #1286).
    async fn refresh_team(&self, hosting: &mut Hosting) {
        let route = team_ops::route(&hosting.state);
        hosting.team.set_route(route.clone()).await;
        let serving = route.filter(|_| hosting.switch.on() && !hosting.team.closed());
        if serving == hosting.team_route && hosting.team_link.status().running {
            return;
        }
        hosting.stop_team_link().await;
        let (Some(route), HomeState::Hosted(identity)) = (serving, &hosting.state) else {
            return;
        };
        let digest = sha2::Sha256::digest(&identity.certificate.der);
        let fingerprint = dure_team::identity::HostFingerprint::new(digest.into());
        let gate = Arc::new(team::Gate::new(
            Arc::clone(&hosting.team),
            fingerprint,
            tokio::runtime::Handle::current(),
        ));
        hosting.team_gate = Some(Arc::clone(&gate));
        dure_phone_hub::team_gate::start(
            &hosting.team_link,
            route.relay.clone(),
            route.server_id.clone(),
            Arc::clone(&identity.certificate),
            Arc::clone(&identity.tls),
            gate,
            Arc::clone(&hosting.team_faults),
        );
        // A removed device's connections end once the store has the removal
        // (#1405 point 11). Held weakly: the link holds the gate, which
        // holds the host.
        let link = Arc::downgrade(&hosting.team_link);
        hosting
            .team
            .set_closer(Some(Arc::new(move |organization, device| {
                if let Some(link) = link.upgrade() {
                    link.close_team_device(organization.as_str(), device.as_str());
                }
            })));
        hosting.team_route = Some(route);
    }

    async fn hub_operation(
        &self,
        hosting: &mut Hosting,
        operation: &str,
        body: &Value,
    ) -> Result<Value, BackendDispatchError> {
        match operation {
            STATUS => {
                expect_schema(body)?;
                self.open_home(hosting);
                hosting.screen.listen();
                Ok(status(hosting, &self.push))
            }
            ENABLE => self.enable(hosting, body).await,
            DISABLE => {
                let request: DisableRequest = parse(body)?;
                // One put right since it was last read is off only once its
                // record says so. One that was good is gone by as it was: it
                // may have broken since, and its record still has to.
                if matches!(hosting.state, HomeState::Broken(_)) {
                    hosting.read(&self.home);
                }
                if request.host {
                    self.give_up_phones(hosting)?;
                    return Ok(status(hosting, &self.push));
                }
                if hosting.is_host() {
                    return Err(BackendDispatchError::from(HOST_HOME));
                }
                hosting.stop_link().await;
                // Without a record there is no relay to forget. A copy has
                // none, and only turning the hub on may make it a home.
                if let HomeState::Hosted(identity) = &hosting.state
                    && let Some(record) = &identity.record
                {
                    self.home
                        .remember_relay(&hosting.lock, identity, None, &record.owner())
                        .map_err(storage_failure)?;
                }
                // Also where the home is broken and can't say that it is off.
                // The link has stopped either way, and the caller hears what
                // stayed.
                let forgotten = hosting.boxes.follow(Switch::Off);
                hosting.read(&self.home);
                forgotten.map_err(storage_failure)?;
                Ok(status(hosting, &self.push))
            }
            START_OVER => {
                let request: StartOverRequest = parse(body)?;
                let owner = requested_owner(request.owner_channel, request.host)?;
                self.open_home(hosting);
                if !matches!(hosting.state, HomeState::Broken(_)) {
                    return Err(BackendDispatchError::from("phone_hub_home_not_broken"));
                }
                if owner.is_host() {
                    self.host_hub_may_begin(hosting)?;
                }
                // It may have broken while its hub was on.
                hosting.stop_link().await;
                // The folder is kept aside, so this goes first.
                hosting.boxes.leave_home().map_err(storage_failure)?;
                let begun = self.home.start_over(&hosting.lock, &owner);
                // The notices were read under the identity that is gone.
                self.notices.store.clear();
                // No phone comes with it: what is kept for them begins with the
                // next one that pairs.
                hosting.read(&self.home);
                begun.map_err(storage_failure)?;
                Ok(status(hosting, &self.push))
            }
            TEAM_LINK_SET => {
                let request: TeamLinkRequest = parse(body)?;
                if request.on
                    && (hosting.team.closed() || request.protected && !hosting.team.protected())
                {
                    return Err(BackendDispatchError::from("phone_hub_request_invalid"));
                }
                // Off is never refused, and stops the link also where it can't
                // be kept: the caller is told, since a backend that starts
                // before it could be reads what was kept before. On is what
                // the file says after.
                if request.on && hosting.switch.offered.is_none() {
                    return Err(BackendDispatchError::from("team_link_not_offered"));
                }
                // Kept before the link follows it (`dispatch`), so that a
                // stop in between comes back as it was chosen.
                let choice = if !request.on {
                    Choice::Off
                } else if hosting.team.protected() {
                    Choice::Protected
                } else {
                    Choice::Trial
                };
                let kept = self.switch.choose(&hosting.lock, choice);
                hosting.switch.choice = if request.on {
                    self.switch.read(&hosting.lock).choice
                } else {
                    Choice::Off
                };
                hosting.unsaved.choice = !request.on && kept.is_err();
                kept.map_err(switch_not_kept)?;
                Ok(status(hosting, &self.push))
            }
            TEAM_TRIAL => {
                let request: TeamTrialRequest = parse(body)?;
                if let Some(offer) = request.offer {
                    if offer && !self.switch.offers.trial {
                        return Err(BackendDispatchError::from("team_trial_unavailable"));
                    }
                    let kept = self.switch.offer_trial(&hosting.lock, offer);
                    // As for the choice: taken back, it ends here anyway.
                    hosting.switch.offered = if offer {
                        self.switch.read(&hosting.lock).offered
                    } else {
                        self.switch.offered(false)
                    };
                    hosting.unsaved.trial = !offer && kept.is_err();
                    kept.map_err(switch_not_kept)?;
                }
                Ok(json!({
                    "schemaVersion": 1,
                    "offeredBy": hosting.switch.offered,
                    "chosen": hosting.switch.choice != Choice::Off,
                    "on": hosting.switch.on(),
                    // Until it is saved, what was stopped comes back with the
                    // next backend.
                    "unsaved": hosting.unsaved.any(),
                }))
            }
            PAIR => {
                let request: PairRequest = parse(body)?;
                // A Host's codes are drawn over SSH by a computer that checked the
                // Host's key, and name the account a phone tells its rows by.
                // Windows draws one-time codes only: this kind holds a token that
                // lasts, for a phone that is registered before it came.
                if hosting.is_host() || cfg!(windows) {
                    return Err(BackendDispatchError::from(CODES_ONLY));
                }
                let identity = hosted(hosting)?;
                let device = identity
                    .registry
                    .register(request.label)
                    .map_err(|error| BackendDispatchError::from(error.to_string()))?;
                let mut answer = computer(hosting, identity);
                answer["deviceId"] = json!(device.device_id);
                answer["token"] = json!(device.token);
                // It was turned on for this phone, which keeps it on from now.
                hosting.wanted_until = None;
                Ok(answer)
            }
            DRAW_CODE => {
                let request: PairRequest = parse(body)?;
                let identity = hosted(hosting)?;
                let code = hosting
                    .codes
                    .draw(request.label)
                    .map_err(|error| BackendDispatchError::from(error.to_string()))?;
                // A hub without a phone has no link: the code names the relay it
                // registers with now.
                self.start_wanted_link(hosting);
                let mut answer = computer(hosting, identity);
                answer["deviceId"] = json!(code.device_id);
                answer["secret"] = json!(code.secret);
                answer["redeemableForMs"] = json!(
                    u64::try_from(pairing_codes::CODE_LIFETIME.as_millis()).unwrap_or(u64::MAX)
                );
                // From now on the code keeps the link up.
                hosting.wanted_until = None;
                Ok(answer)
            }
            WITHDRAW_CODE => {
                let request: RevokeRequest = parse(body)?;
                let withdrawal = hosting
                    .codes
                    .withdraw(&hosted(hosting)?.registry, &request.device_id)
                    .map_err(|error| BackendDispatchError::from(error.to_string()))?;
                Ok(json!({ "schemaVersion": 1, "withdrawal": withdrawal }))
            }
            DEVICES => {
                expect_schema(body)?;
                let devices = hosted(hosting)?
                    .registry
                    .list(self.push.origin().as_deref())
                    .map_err(|error| BackendDispatchError::from(error.to_string()))?;
                Ok(json!({ "schemaVersion": 1, "devices": devices }))
            }
            PHONE_ANSWERS => {
                let answer: signed_answers::SignedAnswer = parse(body)?;
                if !hosting.is_host() {
                    return Err(BackendDispatchError::from(CHOICES_FROM_SCREEN));
                }
                signed_answers::follow(self.home.dure_home(), hosted(hosting)?, &answer)?;
                Ok(json!({ "schemaVersion": 1 }))
            }
            ALERT_RULES => {
                let request: AlertRulesRequest = parse(body)?;
                // An app's home takes them from its screen, in its sidebar.
                if !hosting.is_host() {
                    return Err(BackendDispatchError::from(CHOICES_FROM_SCREEN));
                }
                hosting.alerts.follow_choices(AlertRules {
                    agent_messages: request.agent_messages,
                });
                Ok(json!({ "schemaVersion": 1 }))
            }
            REVOKE => {
                let request: RevokeRequest = parse(body)?;
                let revoked = hosting.remove_phones(Whom::One(&request.device_id))?;
                Ok(json!({ "schemaVersion": 1, "revoked": revoked }))
            }
            _ => Err(BackendDispatchError::from("phone_hub_operation_unknown")),
        }
    }

    /// The registry and the alert owner of the hub this backend serves.
    /// None without a hosted home, and none for a copied home, which sends
    /// nothing.
    ///
    /// The hub answers its other operations while the push service is slow to
    /// answer. A phone revoked meanwhile is not sent to, and a subscription
    /// the service retires is removed under the registry's own writer lock,
    /// so a send that outlives this host changes nothing the next one wrote.
    async fn alert_owner(
        &self,
    ) -> Result<(Arc<DeviceRegistry>, Arc<AlertOwner>), BackendDispatchError> {
        let hosting = self.hosting.lock().await;
        let hosting = hosting.as_ref().ok_or_else(not_hosted)?;
        let identity = hosted(hosting)?;
        if identity.copied {
            return Err(BackendDispatchError::from("phone_hub_home_copied"));
        }
        Ok((Arc::clone(&identity.registry), Arc::clone(&hosting.alerts)))
    }

    /// Host for `backend` while `current` says it is the mutation authority,
    /// until [`Self::close`]: take the host lock once another process lets go
    /// of it, and let go once another backend is the authority, each within a
    /// pace or two ([`FOLLOW_PACE`]). Returns once it has let go after `close`.
    ///
    /// Every change of hosting is made here, one at a time, and runs to its
    /// end: `close` is seen between two of them. So a hand-over that has
    /// begun is never cut off with its relay link still running.
    ///
    /// It lets go only when two looks in a row say this backend is not the
    /// authority: one may be a descriptor that could not be read, such as
    /// with no file descriptor left, and letting go drops every phone.
    pub(crate) async fn host_while(&self, backend: Weak<ServiceState>, current: impl Fn() -> bool) {
        let mut closing = self.closing.subscribe();
        let mut rest = FIRST_REST;
        let mut was_current = false;
        while !*closing.borrow_and_update() {
            let is_current = current();
            let replaced = !is_current && !was_current;
            was_current = is_current;
            let followed = self.follow(&backend, is_current, replaced).await;
            let (wait, cannot_host) = match followed {
                Ok(()) => {
                    rest = FIRST_REST;
                    (self.follow_pace, None)
                }
                Err(failed) => {
                    record(failed.event);
                    let wait = rest;
                    rest = (rest * 2).min(LONGEST_REST);
                    (wait, Some(failed.why))
                }
            };
            *self
                .cannot_host
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = cannot_host;
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                _ = closing.changed() => {}
            }
        }
        self.shutdown().await;
    }

    /// [`not_hosted`], with what keeps the hub from being hosted where a try
    /// failed.
    fn why_not_hosted(&self) -> BackendDispatchError {
        let refusal = not_hosted();
        let cannot_host = self
            .cannot_host
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match &*cannot_host {
            Some(why) => refusal.with_details(json!({ (CannotHost::DETAIL): why })),
            None => refusal,
        }
    }

    /// One step toward hosting while this backend is the authority: take
    /// the hub when it is `current`, let go of it once it was `replaced`. What
    /// kept it from hosting is the error.
    async fn follow(
        &self,
        backend: &Weak<ServiceState>,
        current: bool,
        replaced: bool,
    ) -> Result<(), HostingFailed> {
        let hosting = self.hosting.lock().await.is_some();
        if current && !hosting {
            self.try_host(backend).await?;
        } else if replaced && hosting {
            record(event::phones_let_go());
            self.shutdown().await;
        } else if let Some(hosting) = self.hosting.lock().await.as_mut() {
            self.tend_link(hosting).await;
            hosting.tend_kept();
        }
        Ok(())
    }

    /// Keep the relay link up exactly while it is wanted
    /// ([`Hosting::link_wanted`]): a code runs out and a phone is removed
    /// with nobody asking the hub anything. The relay stays in its record, so
    /// the next pairing goes where the last one did. Where the home can't say
    /// ([`Hosting::cannot_say`]), the link goes on as it is.
    async fn tend_link(&self, hosting: &mut Hosting) {
        hosting.look_for_phones(&self.home);
        if hosting.cannot_say() {
            return;
        }
        if hosting.link_wanted() {
            self.start_wanted_link(hosting);
        } else if hosting.link.status().running {
            hosting.stop_link().await;
        }
    }

    /// Stop hosting, and never begin again: the backend ends. Hosting stops
    /// in [`Self::host_while`], which returns once it has.
    pub(crate) fn close(&self) {
        self.closing.send_replace(true);
    }

    /// Saves what was stopped here and could not be saved, `every` so often
    /// until it is, also while nobody asks the hub for anything: a computer
    /// that restarts gives this backend no time to. Never returns.
    async fn save_what_was_stopped(&self, every: Duration) {
        loop {
            self.stopped_unsaved.notified().await;
            loop {
                tokio::time::sleep(every).await;
                let mut hosting = self.hosting.lock().await;
                let Some(hosting) = hosting.as_mut() else {
                    break;
                };
                self.switch
                    .keep_stopped(&hosting.lock, &mut hosting.unsaved);
                if !hosting.unsaved.any() {
                    break;
                }
            }
        }
    }

    /// Host for `backend` unless another process holds the host lock: open
    /// the home and restore what it records. Whether it hosts now. It doesn't
    /// while the person's mutes can't be read: it would alert about them all.
    async fn try_host(&self, backend: &Weak<ServiceState>) -> Result<bool, HostingFailed> {
        let locked = self.home.try_lock_host().map_err(|error| HostingFailed {
            event: event::phones_not_hosted(HostingStep::Lock, error.system_code()),
            why: CannotHost::Lock {
                file: self.home.lock_file().to_string_lossy().into_owned(),
                reason: one_line(&error),
            },
        })?;
        let Some(lock) = locked else {
            return Ok(false);
        };
        if let Some(backend) = backend.upgrade() {
            let recalled = backend.agent_mutes.recall().await;
            recalled.map_err(|error| HostingFailed {
                event: event::phones_not_hosted(HostingStep::ReadMutes, None),
                why: CannotHost::ReadMutes {
                    reason: one_line(&error),
                },
            })?;
        }
        self.begin(lock, Weak::clone(backend)).await;
        Ok(true)
    }

    /// Host for `backend`, as [`Self::host_while`] does once it holds the
    /// lock, for tests in which no other backend holds it. A process another
    /// test forks holds the lock's descriptor until it executes, so the lock
    /// may be taken for a moment: this tries for a while.
    #[cfg(test)]
    pub(crate) async fn host(&self, backend: Weak<ServiceState>) -> Result<(), String> {
        for _ in 0..400 {
            let hosted = self.try_host(&backend).await;
            if hosted.map_err(|not_hosted| format!("{not_hosted:?}"))? {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Err("another process hosts the phone hub".to_string())
    }

    async fn begin(&self, lock: HostLock, backend: Weak<ServiceState>) {
        let directory = self.home.directory();
        let boxes = Arc::new(KeptBoxes::new(&directory, Box::new(|_| {})));
        let kept = Arc::new(KeptLayout::new(&directory));
        let wakes = reconcile_wakes::ReconcileWakes::new(Arc::clone(&self.push));
        let alerts = AlertOwner::with_wakes(&directory, Arc::clone(&wakes));
        let switch = self.switch.read(&lock);
        let team = Arc::new(TeamHost::open(
            self.team.selected(switch.choice == Choice::Protected),
            &lock,
            team::system_clock(),
        ));
        let secrets = self.secrets.clone();
        let personal = Arc::new(team::PersonalWorkspace::open(
            self.personal.clone(),
            &lock,
            team::system_clock(),
            self.switch.personal(&lock),
            {
                let holder = self.secrets.clone();
                move |id, opened| holder.waiting(id, opened)
            },
            move |conversation, seq| {
                drop(secrets.take_back(conversation, seq));
            },
        ));
        let lock = Arc::new(lock);
        let mut personal_tasks = JoinSet::new();
        let stop_sweep = Arc::new(Notify::new());
        personal_tasks.spawn(personal_route::follow(
            Weak::clone(&backend),
            Arc::clone(&personal),
            Arc::clone(&lock),
        ));
        personal_tasks.spawn(personal_route::sweep_files(
            Arc::downgrade(&personal),
            Arc::clone(&stop_sweep),
            Arc::clone(&lock),
        ));
        let screen = ScreenHost::new(
            self.runtime_root.clone(),
            &self.generation,
            Arc::clone(&kept),
            Arc::clone(&boxes),
            Arc::clone(&alerts),
        );
        let rows = Arc::new(WatchedRows::timed(
            kept.layout(),
            Arc::clone(&self.rows_clock),
        ));
        // A phone that comes to look after a quiet stretch gets its rows
        // read within the pass that starts now, not the next one.
        let nudges = self.nudges.clone();
        rows.wakes(Arc::new(move || nudges.pass_now()));
        let mut hosting = Hosting {
            team,
            personal,
            personal_tasks,
            stop_sweep,
            switch,
            unsaved: Unsaved::default(),
            team_link: Arc::new(RelayLink::default()),
            team_route: None,
            team_gate: None,
            team_faults: Arc::default(),
            lock,
            state: HomeState::Absent,
            retired: Vec::new(),
            link: Arc::new(RelayLink::default()),
            screen,
            kept,
            boxes,
            ssh: self.ssh.clone(),
            reach: Arc::default(),
            alerts,
            wakes,
            rows,
            registrations: Arc::default(),
            notices_on: self.notices.on(),
            codes: Arc::default(),
            untold: Arc::default(),
            pastes: Arc::default(),
            wanted_until: None,
            last_words_until: None,
            no_phone: self.home.notes_no_phone(),
            backend,
        };
        hosting.read_state(&self.home);
        hosting.look_for_phones(&self.home);
        // A phone that remembers the sidebar is sent it from the first catalog
        // on, so this waits for the disk before the link starts.
        let (kept, switch) = (Arc::clone(&hosting.kept), hosting.kept_switch());
        let _ = tokio::task::spawn_blocking(move || kept.follow(switch)).await;
        self.open_home(&mut hosting);
        hosting.screen.listen();
        self.refresh_team(&mut hosting).await;
        let mut hosted = self.hosting.lock().await;
        self.hold_readers(Some(&hosting));
        *hosted = Some(hosting);
    }

    /// Read the home, and dial the relay it records if nothing does. The person
    /// may put a broken one right while this backend runs, and a request may
    /// fail after it stopped the link or made the home.
    fn open_home(&self, hosting: &mut Hosting) {
        hosting.read(&self.home);
        self.start_wanted_link(hosting);
    }

    /// Dial the relay the home records, if nothing does and the link is
    /// wanted ([`Hosting::link_wanted`]).
    fn start_wanted_link(&self, hosting: &Hosting) {
        if !hosting.link.status().running
            && hosting.link_wanted()
            && let HomeState::Hosted(identity) = &hosting.state
            && let Some(record) = &identity.record
            && let Some(endpoint) = record.relay_endpoint.clone()
        {
            self.start_link(hosting, identity, endpoint);
        }
    }

    async fn enable(
        &self,
        hosting: &mut Hosting,
        body: &Value,
    ) -> Result<Value, BackendDispatchError> {
        let request: EnableRequest = parse(body)?;
        let owner = requested_owner(request.owner_channel, request.host)?;
        if owner.is_host() {
            if request.app_data.is_some() {
                return Err(BackendDispatchError::from("phone_hub_request_invalid"));
            }
            self.host_hub_may_begin(hosting)?;
        }
        if matches!(hosting.state, HomeState::Absent) {
            let adopted = match (&owner, request.app_data.as_deref()) {
                // No app on Windows ever hosted a hub, so a list of phones in its
                // folder came from elsewhere, with tokens that would let them in.
                _ if cfg!(windows) => Adoption::NothingToMove,
                (HomeOwner::App(channel), Some(app_data)) => self
                    .home
                    .adopt(&hosting.lock, Path::new(app_data), channel)
                    .map_err(storage_failure)?,
                _ => Adoption::NothingToMove,
            };
            if adopted == Adoption::NothingToMove {
                self.home
                    .create(&hosting.lock, &owner)
                    .map_err(storage_failure)?;
            }
            hosting.read(&self.home);
        }
        let identity = hosted(hosting)?;
        if let Some(recorded) = &identity.owner
            && recorded.is_host() != owner.is_host()
        {
            return Err(BackendDispatchError::from(if owner.is_host() {
                APP_HOME
            } else {
                HOST_HOME
            }));
        }
        let endpoint = hosting
            .kept_relay(identity, &owner)
            .unwrap_or(request.relay_endpoint);
        self.home
            .remember_relay(&hosting.lock, identity, Some(endpoint.clone()), &owner)
            .map_err(storage_failure)?;
        // Registering again drops every phone for a moment. Several computers
        // may turn a full Host's own hub on: one whose link already runs
        // there goes on as it is.
        let relay = hosting.link.status();
        if !(owner.is_host() && relay.running && relay.endpoint.as_deref() == Some(&endpoint)) {
            hosting.stop_link().await;
            self.start_link(hosting, identity, endpoint);
        }
        // Whoever turns it on draws a code next: a computer over SSH, or the app
        // as a person pairs a phone. An older app registers the phone instead.
        hosting.wanted_until = Some(Instant::now() + pairing_codes::CODE_LIFETIME);
        hosting.read(&self.home);
        Ok(status(hosting, &self.push))
    }

    /// Turn a full Host's own hub off (#2247). It is on for its phones, so off is
    /// without any: each is removed, whichever computer paired it, and so is each
    /// code that may still bring one. Only for the person's own confirmation,
    /// never because another hub says so. A copy has nothing to give up: its
    /// phones are the original's.
    ///
    /// It answers that they are gone only where it could look: not in a home that
    /// can't be read, nor with a device list that is lost, whose phones it could
    /// neither tell nor name.
    fn give_up_phones(&self, hosting: &mut Hosting) -> Result<(), BackendDispatchError> {
        if matches!(hosting.state, HomeState::Absent) {
            return Ok(());
        }
        let identity = hosted(hosting)?;
        self.host_hub_may_begin(hosting)?;
        if hosting.owner().is_some_and(|owner| !owner.is_host()) {
            return Err(BackendDispatchError::from(APP_HOME));
        }
        if identity.copied {
            return Ok(());
        }
        if !hosting.no_phone && matches!(identity.registry.recorded(), Ok(None)) {
            return Err(BackendDispatchError::from(PHONES_UNKNOWN));
        }
        hosting.remove_phones(Whom::Everyone).map(drop)
    }

    /// Whether a full Host's own hub may begin here. Not in a Dure home an
    /// app has used: that app may hold an identity its phones already trust,
    /// and pairs them itself. A home whose record names its owner, a copy's
    /// too, is compared with the request instead.
    fn host_hub_may_begin(&self, hosting: &Hosting) -> Result<(), BackendDispatchError> {
        if hosting.owner().is_some() {
            return Ok(());
        }
        match self.home.app_has_used() {
            Ok(false) => Ok(()),
            Ok(true) => Err(BackendDispatchError::from(APP_HOME)),
            Err(error) => Err(storage_failure(error)),
        }
    }

    fn start_link(&self, hosting: &Hosting, identity: &HostedIdentity, endpoint: String) {
        relay_dial::start_with_gateway(
            &hosting.link,
            endpoint,
            identity.server_id.clone(),
            Arc::clone(&identity.certificate),
            Arc::clone(&identity.tls),
            Arc::clone(&identity.registry),
            self.services(hosting),
        );
    }

    /// What a phone reaches through this backend.
    fn services(&self, hosting: &Hosting) -> HubServices {
        let own_chats = Arc::new(chats::BackendChats::new(Weak::clone(&hosting.backend)));
        let new_agents = Arc::new(new_agents::NewAgents::new(Arc::clone(&own_chats)));
        let local = Arc::new(local_box::BackendBox {
            hmux: self.hmux.clone(),
            records: Arc::clone(&own_chats),
        });
        let screen = &hosting.screen;
        let inbox = Arc::clone(&own_chats);
        // This backend keeps its agents' read marks: the hub raises them.
        let reads = Arc::clone(&own_chats);
        let resumes = Arc::clone(&own_chats);
        // And holds their mutes and pull request following.
        let mutes = Arc::clone(&own_chats);
        let follows = Arc::clone(&own_chats);
        // And takes a phone's choice for those that go on after a fault.
        let faults = Arc::clone(&own_chats);
        let unfinished = Arc::clone(&own_chats);
        let contexts = Arc::clone(&own_chats);
        // And removes its own agents when asked from a paired phone.
        let removals = Arc::clone(&own_chats);
        // And keeps what they say to the person.
        let personal = Arc::new(personal_phones::PersonalPhones::new(
            Arc::clone(&own_chats),
            Arc::clone(&hosting.personal),
        ));
        let chats = Arc::new(ChatsByProfile::new(
            Arc::clone(&own_chats),
            Arc::clone(&screen.link),
            hosting.kept.layout(),
        ));
        let check_identity = self.hmux.clone();
        let services = HubServices::with_gateway(
            Arc::new(LocalSessions {
                // The rows no screen holds say how far they were read.
                reads: Some(Arc::clone(&reads) as Arc<dyn AgentReads>),
                ..hosting.local_sessions(
                    local.clone(),
                    chats.clone(),
                    Arc::clone(&own_chats) as Arc<dyn UnplacedAgents>,
                    own_chats,
                )
            }),
            GatewayProcess::new(
                THIS_BOX_ID.to_string(),
                self.hmux.executable_path.clone(),
                self.hmux.discovery_root.clone(),
            )
            .verified_by(Arc::new(
                move || match crate::hmux_toolchain_metadata_matches(&check_identity) {
                    Ok(true) => Ok(()),
                    _ => Err("the hmux toolchain changed since this backend started".into()),
                },
            )),
        )
        .saving_pastes_with(
            Arc::new(LocalPastes::new(local.clone())),
            Arc::clone(&hosting.pastes),
        )
        .serving_agent_spawn(new_agents)
        .marking_reads(reads)
        .resuming_sessions(resumes)
        .holding_mutes(mutes)
        .following_pull_requests(follows)
        .settling_faults(faults)
        .serving_unfinished(unfinished)
        .removing_agents(removals)
        .serving_conversations(Arc::new(NudgedConversations {
            sink: LocalConversations::new(local, self.transcripts.clone())
                .reading_attachments_in(self.attachments.clone())
                .naming_wakes_from(inbox),
            owner: Arc::clone(&hosting.alerts),
            nudges: self.nudges.clone(),
        }))
        .observing_alert_wakes(
            Arc::clone(&hosting.wakes) as Arc<dyn dure_phone_hub::alerts::AlertWakeObserver>,
        )
        .serving_agent_contexts(contexts)
        .serving_agent_chats(Arc::new(BackendAgentChats {
            agents: chats.clone(),
            backend: chats,
            // As the app's hub: the backend refuses a zero.
            now_ms: || crate::provider_timeline_journal::now_ms().unwrap_or(0),
            deadline: self.chat_deadline,
            context_backoff: Default::default(),
        }))
        .observing_terminal_widths(Arc::clone(&screen.widths))
        .asking_screen(
            &screen.link,
            Arc::clone(&screen.published.launch),
            Arc::clone(&screen.published.key_asks),
            Arc::clone(&screen.published.folder_questions),
        )
        .redeeming(Arc::clone(&hosting.codes))
        .telling_removed(Arc::clone(&hosting.untold))
        .registering_push_with(Arc::clone(&self.push))
        .saving_attachments_in(self.attachments.clone());
        let services = if matches!(hosting.owner(), Some(HomeOwner::App(_))) {
            services.accepting_server_keys()
        } else {
            services
        };
        // Dark until `notices.v1`: a phone's question reads as unknown.
        let services = if self.notices.on() {
            services.keeping_notices(Arc::clone(&self.notices.store))
        } else {
            services
        };
        // Dark until this backend keeps what its agents say to the person.
        let services = if personal_phones::kept() {
            let services = if personal_secret::served() {
                services.serving_local_secrets(personal.clone())
            } else {
                services
            };
            services
                .serving_personal(personal)
                .serving_server_messages(&screen.link)
        } else {
            services
        };
        match user_home() {
            Some(home) => services.browsing_folders_in(home),
            None => services,
        }
    }

    /// Whether a phone's permission to write ends as its request comes.
    #[cfg(test)]
    pub(crate) async fn permit_nothing(&self, nothing: bool) {
        let hosting = self.hosting.lock().await;
        hosting
            .as_ref()
            .expect("hosting")
            .link
            .permit_nothing(nothing);
    }

    /// Stop new deliveries and close the screen first to answer waiting
    /// phones. Join both relay links and close the stores before releasing
    /// the host lock. The next host reads the final alerts and layout once
    /// any outstanding delivery has also released its share of the lock.
    pub(crate) async fn shutdown(&self) {
        let Some(mut hosting) = self.hosting.lock().await.take() else {
            return;
        };
        hosting.personal.stop_route();
        hosting.wakes.close();
        self.hold_readers(None);
        hosting.screen.close();
        hosting.reach.close();
        stop_link(&hosting.link).await;
        hosting.stop_team_link().await;
        hosting.team.close().await;
        hosting.stop_personal().await;
        let own_home = matches!(&hosting.state, HomeState::Hosted(identity) if !identity.copied);
        let alerts = Arc::clone(&hosting.alerts);
        let _ = tokio::task::spawn_blocking(move || alerts.close(own_home)).await;
        let kept = Arc::clone(&hosting.kept);
        let _ = tokio::task::spawn_blocking(move || kept.close()).await;
        let boxes = Arc::clone(&hosting.boxes);
        let _ = tokio::task::spawn_blocking(move || boxes.close()).await;
        self.switch
            .keep_stopped(&hosting.lock, &mut hosting.unsaved);
    }

    /// What names the messages behind this backend's inbox wakes, as the
    /// hub asks.
    #[cfg(test)]
    pub(crate) fn inbox_wakes(
        backend: Weak<ServiceState>,
    ) -> Arc<dyn dure_phone_hub::host::InboxWakes> {
        Arc::new(chats::BackendChats::new(backend))
    }

    /// What this backend recorded of its ended sessions' conversations, as
    /// the hub asks.
    #[cfg(test)]
    pub(crate) fn recorded_conversations(
        backend: Weak<ServiceState>,
    ) -> Arc<dyn dure_phone_hub::host::RecordedConversations> {
        Arc::new(chats::BackendChats::new(backend))
    }

    /// Who names this backend's agents that no seat names, as the hub asks.
    #[cfg(test)]
    pub(crate) fn unplaced_agents(
        backend: Weak<ServiceState>,
    ) -> Arc<dyn dure_phone_hub::host::UnplacedAgents> {
        Arc::new(chats::BackendChats::new(backend))
    }

    /// Whether an alert about the agent would be kept quiet.
    #[cfg(test)]
    pub(crate) fn keeps_quiet(&self, key: &str, agent_id: &str) -> bool {
        self.alerting().expect("the hub hosts").muted(key, agent_id)
    }

    /// What the hub's own pace does for a phone a test put on the list itself.
    #[cfg(test)]
    pub(crate) fn sees_its_phones(&self) {
        let hosting = self.hosting.try_lock().expect("nobody asks the hub now");
        hosting.as_ref().expect("the hub hosts").tend_kept();
    }

    /// What this hub keeps of how servers are reached, while it hosts.
    #[cfg(test)]
    async fn kept_boxes(&self) -> Option<Arc<KeptBoxes>> {
        let hosting = self.hosting.lock().await;
        hosting.as_ref().map(|hosting| Arc::clone(&hosting.boxes))
    }

    /// The sidebar layout this hub keeps, while it hosts.
    #[cfg(test)]
    pub(crate) async fn kept_layout(&self) -> Option<Arc<KeptLayout>> {
        self.hosting
            .lock()
            .await
            .as_ref()
            .map(|hosting| Arc::clone(&hosting.kept))
    }
}

/// Host the phone hub while this backend is the mutation authority and holds
/// the host lock, and save what was stopped here while it does, until
/// [`PhoneHubService::close`]. The backend tells it to close rather than
/// aborting it, and waits for it to return.
pub(crate) async fn host_when_active(state: Arc<ServiceState>) {
    if !hosts() {
        return;
    }
    let hub = &state.phone_hub;
    tokio::select! {
        () = hub.host_while(Arc::downgrade(&state), || state.is_mutation_authority()) => {}
        () = hub.save_what_was_stopped(SAVED_AGAIN) => {}
    }
}

async fn stop_link(link: &Arc<RelayLink>) {
    let link = Arc::clone(link);
    let _ = tokio::task::spawn_blocking(move || {
        link.stop();
        link.join();
    })
    .await;
}

fn status(hosting: &Hosting, push: &PushService) -> Value {
    let mut relay: RelayStatus = hosting.link.status();
    if !relay.running
        && let HomeState::Hosted(identity) = &hosting.state
    {
        // Off, with no phone, the hub still has its relay: the next phone comes
        // there, and members of a team do now.
        relay.endpoint = identity
            .record
            .as_ref()
            .and_then(|record| record.relay_endpoint.clone());
    }
    let (home, detail, identity) = match &hosting.state {
        HomeState::Absent => ("absent", None, None),
        HomeState::Broken(detail) => ("broken", Some(detail.clone()), None),
        HomeState::Hosted(identity) if identity.copied => (
            "copied",
            Some("This home was copied from another; turn the hub on to use it here".to_string()),
            Some(identity),
        ),
        HomeState::Hosted(identity) => ("hosted", None, Some(identity)),
    };
    json!({
        "schemaVersion": 1,
        "features": features(hosting.switch, hosting.notices_on),
        "home": home,
        "detail": detail,
        "fingerprint": identity.map(|identity| identity.certificate.fingerprint()),
        // What this home hosted before Start over: the app forgets at once
        // only what this device founded at one of these.
        "retiredFingerprints": hosting.retired,
        "serverId": identity.map(|identity| identity.server_id.clone()),
        "ownerChannel": hosting.screen_channel(),
        // A full Host's own hub (#2247): no app is its screen.
        "hostHub": hosting.is_host(),
        "screen": hosting.screen.status(),
        // The phones removed while this backend hosts that have not been back
        // to hear so, for a person to be told by name. The backend that replaces
        // this one knows of none.
        "untoldPhones": hosting.untold.list(),
        "devices": identity.and_then(|identity| identity.registry.load().ok()).map(|devices| devices.len()),
        "relay": relay,
        // Read again each time: the person may name another service, or
        // break the file that does, while this backend runs.
        "pushService": push.in_use(),
    })
}

/// Why a try to host failed: for the log, which takes no words of the
/// system's, and for the person.
#[derive(Debug)]
struct HostingFailed {
    event: Event,
    why: CannotHost,
}

/// A reason the person is told, bounded as a refusal's message is.
fn one_line(error: &impl std::fmt::Display) -> String {
    crate::wire_error_message(&error.to_string(), "")
}

/// What a pairing code says about the computer that drew it.
fn computer(hosting: &Hosting, identity: &HostedIdentity) -> Value {
    json!({
        "schemaVersion": 1,
        "serverId": identity.server_id,
        "fingerprint": identity.certificate.fingerprint(),
        "relayEndpoint": hosting.link.status().endpoint,
        "boxLabel": this_box_label(),
    })
}

/// Whose home a request turns on or begins again: an app channel's, or a
/// full Host's own hub's (`host`). Exactly one is named, and a channel has a
/// channel's shape, so no request names the Host's owner as a channel.
fn requested_owner(channel: Option<String>, host: bool) -> Result<HomeOwner, BackendDispatchError> {
    match (channel, host) {
        (Some(channel), false) => HomeOwner::app(channel),
        (None, true) if cfg!(windows) => {
            return Err(BackendDispatchError::from(UNSUPPORTED_ON_WINDOWS));
        }
        (None, true) => Some(HomeOwner::Host),
        _ => None,
    }
    .ok_or_else(|| BackendDispatchError::from("phone_hub_request_invalid"))
}

fn not_hosted() -> BackendDispatchError {
    BackendDispatchError::from("phone_hub_not_hosted")
}

fn hosted(hosting: &Hosting) -> Result<&HostedIdentity, BackendDispatchError> {
    match &hosting.state {
        HomeState::Hosted(identity) => Ok(identity),
        HomeState::Absent => Err(BackendDispatchError::from("phone_hub_identity_absent")),
        HomeState::Broken(_) => Err(BackendDispatchError::from("phone_hub_identity_broken")),
    }
}

/// The SSH files this hub reaches remote servers with while no app is open. A
/// test has none, and no client to read the person's own with.
fn persons_ssh(dure_home: &Path) -> PersonsSsh {
    match user_home().filter(|_| !cfg!(test)) {
        Some(home) => PersonsSsh::of("ssh", home, dure_home),
        // Without a home there is no knowing whom the person trusts or refuses.
        None => PersonsSsh::of(dure_home.join("no-ssh"), dure_home.to_path_buf(), dure_home),
    }
}

fn user_home() -> Option<PathBuf> {
    std::env::var_os(crate::person_home::VARIABLE)
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

fn switch_not_kept(error: crate::ControlPlaneError) -> BackendDispatchError {
    record_file_failed(OwnFile::TeamSwitch, FileStep::Write, &error);
    BackendDispatchError::from("team_switch_not_kept")
}

fn storage_failure(error: crate::ControlPlaneError) -> BackendDispatchError {
    BackendDispatchError::from(format!("phone_hub_storage_failed: {error}"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SchemaOnly {
    schema_version: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DisableRequest {
    schema_version: u16,
    /// A full Host's own hub, with all its phones. An app's switch never names
    /// one, so it can't give them up by mistake.
    #[serde(default)]
    host: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EnableRequest {
    schema_version: u16,
    relay_endpoint: String,
    /// The desktop app's data directory, to move its identity from.
    #[serde(default)]
    app_data: Option<String>,
    /// The app channel whose home it is ([`requested_owner`]).
    #[serde(default)]
    owner_channel: Option<String>,
    /// A full Host's own hub, which a computer turns on over SSH (#2247).
    #[serde(default)]
    host: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TeamLinkRequest {
    schema_version: u16,
    on: bool,
    #[serde(default)]
    protected: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TeamTrialRequest {
    schema_version: u16,
    /// Absent, it only asks.
    #[serde(default)]
    offer: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StartOverRequest {
    schema_version: u16,
    #[serde(default)]
    owner_channel: Option<String>,
    #[serde(default)]
    host: bool,
}

/// The person's alert rules, as a computer tells a full Host's own hub (#2247).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AlertRulesRequest {
    schema_version: u16,
    /// What an older app sends for the finished turns of managed agents.
    /// Taken and left: a finished turn alerts nothing by itself (#3124).
    #[serde(default, rename = "managedAgentDone")]
    _managed_agent_done: bool,
    agent_messages: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PairRequest {
    schema_version: u16,
    label: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RevokeRequest {
    schema_version: u16,
    device_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AlertRequest {
    schema_version: u16,
    event: PushEvent,
    /// The agent's provider: a reply is offered only where this hub serves
    /// its prompts.
    #[serde(default)]
    provider: Option<String>,
    /// The phones that have it from the agent's own Host, by device id: they
    /// are not sent it again (#2247).
    #[serde(default)]
    told_by_host: Vec<String>,
}

/// One alert a computer is about to send, and the phones it would send it to,
/// by their device ids here.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AlertToldRequest {
    schema_version: u16,
    event_id: String,
    /// The phone's key for the agent it is about.
    #[serde(default)]
    session_id: Option<PushId>,
    devices: Vec<String>,
}

trait Versioned {
    fn schema_version(&self) -> u16;
}

macro_rules! versioned {
    ($($request:ty),*) => {$(impl Versioned for $request {
        fn schema_version(&self) -> u16 { self.schema_version }
    })*};
}
versioned!(
    SchemaOnly,
    DisableRequest,
    EnableRequest,
    StartOverRequest,
    TeamLinkRequest,
    TeamTrialRequest,
    PairRequest,
    RevokeRequest,
    signed_answers::SignedAnswer,
    AlertRequest,
    AlertToldRequest,
    AlertRulesRequest
);

fn parse<T: serde::de::DeserializeOwned + Versioned>(
    body: &Value,
) -> Result<T, BackendDispatchError> {
    serde_json::from_value::<T>(body.clone())
        .ok()
        .filter(|request| request.schema_version() == 1)
        .ok_or_else(|| BackendDispatchError::from("phone_hub_request_invalid"))
}

fn expect_schema(body: &Value) -> Result<(), BackendDispatchError> {
    parse::<SchemaOnly>(body).map(|_| ())
}

#[cfg(test)]
#[path = "phone_hub_tests.rs"]
mod tests;
