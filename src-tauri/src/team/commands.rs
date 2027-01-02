//! The team space's commands for the app's own windows: what the Channels
//! view asks of the organizations this device belongs to.
//!
//! A window names an organization and says what the person asked for, and
//! nothing else it sends is trusted. The record, the device and its keys
//! come from this app's own state. A command is built and signed here from
//! its typed fields, and what goes back is typed: never a key, a seal, an
//! attestation, a cursor or a host's document as it came. Whether a key or
//! a record exists, or holds, is never told apart from any other trouble
//! with them.
//!
//! The commands are a plugin's, `plugin:team|<command>`, so that only the
//! windows of the `team` capability reach them. A window's watches end when
//! its page loads again or the window closes.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use dure_team::admission::spec_of;
use dure_team::conversation::{check_called, ConversationKind, Message, Range, Visibility};
use dure_team::host::{ChannelMembersPage, Command, Event, Listed, Query, Refusal, Reply};
use dure_team::id::{Action, ClientId, OrgId, ResourceId};
use dure_team::identity::Use;
use dure_team::principal::Standing;
use dure_team::resource::Scope;
use serde::Serialize;
use tauri::ipc::Channel;
use tauri::plugin::{Builder, TauriPlugin};
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Manager, RunEvent, Runtime, Webview, WindowEvent};

use super::client::{ClientError, DeviceClient, Failed, Silence};
use super::keystore::{Class, Keystore};
use super::lock;
use super::management::NotManaged;
use super::membership::{revocation, Reading};
use super::messages::{Shown, Target};
use super::now_ms;
use super::pending::{command_of, fresh_client_id, Unsent};
use super::presence::{self, PresenceError, Request};
use super::reading::{
    most_telling, Change, Conflicting, ConversationsRead, MessagesRead, Missing, RootShown,
    ShownEvent,
};
use super::record::{Kept, Organizations, RecordError};
use super::switch::Switch;
use super::watch::{WatchEnd, WatchNews, WatchStop, WatchedPage};
use super::went_back::{
    Back, CannotWhy, LostAction, LostKind, Named, OwnAgain, OwnChange, OwnKind, Restored, SendBack,
};

#[path = "join_commands.rs"]
mod join_commands;
#[path = "joiner_commands.rs"]
mod joiner_commands;
#[path = "membership_commands.rs"]
mod membership_commands;

/// The plugin's name.
pub(crate) const NAME: &str = "team";

/// This device has no usable record or keys for the organization, for
/// whatever reason: none, one that fails its check, a keystore that will not
/// answer. Which is never told apart.
const UNAVAILABLE: &str = "team_unavailable";
/// A command the app's windows do not send.
const NOT_ALLOWED: &str = "team_not_allowed";
const REFUSED: &str = "team_refused";
/// The host was not reached, or the call ended without its answer.
const UNREACHABLE: &str = "team_unreachable";
/// The host wrote what does not belong there.
const HOST_ERROR: &str = "team_host_error";
const TOO_LARGE: &str = "team_too_large";
const STOPPED: &str = "team_stopped";
/// The membership log this device follows shows its person removed: the
/// organization's keys and record are gone (D0 11).
const REMOVED: &str = "team_removed";
/// The workspace is gone by this device's own leave.
const LEFT: &str = "team_left";
/// The host sent a removal that its own membership log does not show, or a
/// log that does not hold: it shows this device another membership. The
/// workspace stays (D0 11).
const CONFLICT: &str = "team_membership_conflict";

/// How many times a sender giving a host back what it lost tries again after
/// the host was not reached, and how long it waits each time.
const GIVE_BACK_TRIES: u32 = 5;
const GIVE_BACK_PAUSE: Duration = if cfg!(test) {
    Duration::from_millis(10)
} else {
    Duration::from_secs(30)
};

/// How long a sender waits between its turns, for the reading after one.
const GIVE_BACK_TURN: Duration = if cfg!(test) {
    Duration::from_millis(10)
} else {
    Duration::from_secs(2)
};

/// Gives a host that went back what it lost, in turns, until nothing is left
/// to give. The turns are taken again only for a decision newer than the one
/// they began with: a host not reached, or one that answers and keeps
/// nothing, ends this sender, and a later reading starts it again. Then the
/// organization leaves `giving_back`, under its lock, unless a decision came
/// meanwhile.
fn give_back_until_done(device: &Device, kept: &Kept, giving_back: &Mutex<HashSet<String>>) {
    loop {
        let began = device.client.giving(kept);
        give_back_turns(device, kept);
        let mut giving = lock(giving_back);
        let newer = device.client.giving(kept) != began;
        if !newer || !device.client.gives_back(kept) {
            giving.remove(kept.id());
            return;
        }
    }
}

/// Turns of giving a host that went back what it lost, until nothing is left
/// to give. Turns that gave nothing in a row, and calls that failed in a row,
/// end it; a later reading starts it again. A reading that finds this device
/// removed ends it too.
fn give_back_turns(device: &Device, kept: &Kept) {
    let (mut idle, mut failed) = (0, 0);
    loop {
        match device.client.send_back(kept, Instant::now()) {
            Ok(SendBack::Done) => return,
            Ok(SendBack::Wait(delay)) => std::thread::sleep(delay),
            Ok(turn) => {
                failed = 0;
                idle = match turn {
                    SendBack::Sent(given) if given > 0 => 0,
                    _ => idle + 1,
                };
                if idle > GIVE_BACK_TRIES {
                    return;
                }
                std::thread::sleep(GIVE_BACK_TURN);
                if device.client.follow(kept) == Ok(Reading::Removed) {
                    return;
                }
            }
            Err(_) if failed < GIVE_BACK_TRIES => {
                failed += 1;
                std::thread::sleep(GIVE_BACK_PAUSE);
            }
            Err(_) => return,
        }
    }
}
/// Too much is already under way for this organization.
const BUSY: &str = "team_busy";
/// What the command names is not there as the host shows it and the app
/// checks it, or is not the person's own: the app did not sign it.
const NOT_SIGNED: &str = "team_not_signed";
/// A conversation the window has not listed: it lists the conversations
/// first, and the app reads only those.
const UNKNOWN_CONVERSATION: &str = "team_unknown_conversation";
/// A change went out and no answer came, for the reason in `because`: it is
/// kept, and trying again sends the same bytes (D0 8.1). Not a failure to
/// discard: the host may hold it.
const NOT_SENT: &str = "team_not_sent";
/// As many changes as `unsent` are not sent yet: no other is made until the
/// host answers some.
const TOO_MANY_UNSENT: &str = "team_too_many_unsent";
/// A post's client id names a message this app already holds.
const CLIENT_ID_USED: &str = "team_client_id_used";
/// An earlier change to the message is not sent yet, for the reason in
/// `because`: this one was not made, and the window keeps what the person
/// wrote.
const EARLIER_NOT_SENT: &str = "team_earlier_not_sent";
/// The changes kept unsent do not hold: no change to a message is made.
const UNSENT_BROKEN: &str = "team_unsent_broken";
/// This app's memory holds: there is nothing to reset.
const MEMORY_HOLDS: &str = "team_memory_holds";
/// The person did not confirm at the system's prompt, for the reason in
/// `because`: `cancelled`, `failed`, `unavailable`, `busy` or `unnamed`.
const NOT_CONFIRMED: &str = "team_not_confirmed";
/// Only an owner may do this, by the log this app read just before.
const NOT_AN_OWNER: &str = "team_not_an_owner";

/// The most calls one organization has under way at once, a watch's
/// included: well under the relay's 64 places for a host, so that one page
/// can keep neither the relay nor the app's threads from everyone else.
const MAX_IN_FLIGHT: usize = 8;

/// The least time between two watches of one organization started anew. A
/// stopped watch's thread ends by itself within the call deadline and holds
/// its place in flight until then.
const RESTART_FLOOR: Duration = Duration::from_secs(1);

/// One organization this device belongs to, as a window is told of it.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamWorkspace {
    pub id: String,
    /// The name the person saw when they created or joined it, as the
    /// device's record keeps it, when a window may show it. A record kept
    /// before names were has none: the host's hello names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Who this device's person is there.
    pub principal: String,
    /// How often the device's key was seen used somewhere else. `told`
    /// takes it once the person was told.
    pub noticed: u64,
    /// Of those, how many the person was not told of yet.
    pub untold_uses: u64,
    /// Whether the system asks the person to confirm it's them before what
    /// needs their presence, such as a reset of the memory. Elsewhere the
    /// window's own confirm is all there is.
    pub prompts: bool,
    /// Whether this device can sign management there: its keys are bound to
    /// this app, or a disposable test root's. Elsewhere it reads, posts and
    /// leaves only, owner or not (D0 section 7).
    pub manages: bool,
    /// Whether this device's person created it, and so is an owner: known
    /// before its log is read, or where that says nothing.
    pub founded: bool,
}

impl TeamWorkspace {
    fn of(joined: &super::record::Joined) -> Self {
        Self {
            id: joined.organization.as_str().to_owned(),
            name: Some(joined.name.clone()).filter(|name| check_called(name).is_ok()),
            principal: joined.principal.as_str().to_owned(),
            noticed: joined.progress.noticed,
            untold_uses: joined.progress.untold(),
            prompts: Class::named(&joined.keystore_class).is_some_and(Class::asks),
            manages: Class::named(&joined.keystore_class)
                .is_some_and(|class| class != Class::OsUnbound),
            founded: joined.founded_here(),
        }
    }
}

/// What the host's count said about this device's key.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyUse {
    Own,
    Elsewhere,
    HostWentBack,
}

impl From<Use> for KeyUse {
    fn from(key_use: Use) -> Self {
        match key_use {
            Use::Own => Self::Own,
            Use::Elsewhere => Self::Elsewhere,
            Use::HostWentBack => Self::HostWentBack,
        }
    }
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamReplied {
    pub reply: Reply,
    pub key_use: KeyUse,
}

/// A change the person made that the host has not answered, as a window
/// shows it on its message: not sent yet, and tried again only as it went.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamUnsent {
    pub conversation: ResourceId,
    /// `post`, `edit` or `delete`.
    pub change: &'static str,
    /// The client id of the message it changes: the person's own.
    pub message: ClientId,
    /// The number of the message an edit or a deletion changes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    /// The thread a post answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<u64>,
    /// What a post or an edit says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Whom a post mentions.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<dure_team::id::PrincipalId>,
    pub revision: u64,
}

/// What became of the changes not sent yet, sent again together.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamAgain {
    pub answered: usize,
    /// Kept no longer: the window tells the person of each, with its words.
    pub refused: Vec<TeamRefusedAgain>,
    /// Still not sent: the host gave no answer, and they stay as they are.
    pub unsent: usize,
}

/// The change to the person's message `message`, which the host refused.
#[derive(Debug, PartialEq, Serialize)]
pub struct TeamRefusedAgain {
    pub message: ClientId,
    #[serde(flatten)]
    pub refused: TeamError,
}

/// What a window read, as the person may see it.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamRead {
    pub read: ShownAnswer,
    pub key_use: KeyUse,
}

/// An answer in the contract's form, rebuilt from what this app checked:
/// nothing of the host's document passes as it came.
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "answer", content = "with", rename_all = "snake_case")]
pub enum ShownAnswer {
    Conversations {
        /// Each with its name only when it is one a window may show: one
        /// line, short, nothing undrawn or that turns the reading.
        items: Vec<Listed>,
        #[serde(skip_serializing_if = "Option::is_none")]
        next: Option<ResourceId>,
        /// Items past what a page holds, not shown.
        #[serde(skip_serializing_if = "is_zero")]
        dropped: usize,
        /// The conversations this app holds that the host lists as another
        /// place, as it lists them. An item among them says what the
        /// conversation is as this app holds it; one that is no item is one
        /// the app can't say that of.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        conflicting: Vec<ShownConflict>,
        /// Direct conversations this app has no ground for that hold
        /// messages, none of which verified: not among the items (D0 8.3).
        #[serde(skip_serializing_if = "Vec::is_empty")]
        unchecked: Vec<ResourceId>,
        /// Direct conversations without a ground this listing did not read:
        /// a later listing does.
        #[serde(skip_serializing_if = "is_zero")]
        unasked: usize,
    },
    Messages(ShownPage),
    Granted(Vec<Action>),
    /// Who is in a conversation: the host's word.
    ChannelMembers(ChannelMembersPage),
}

/// The messages of a page that may be shown, oldest first.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShownPage {
    /// Each message as the contract writes it, without its signature and
    /// device, and with `shownAs`:
    /// - `signed`: its author signed its place, thread, text, mentions,
    ///   sending time and when it was edited or deleted, which are as they
    ///   signed them. Its id, number, reactions, replies and the time the
    ///   host took it are the host's word.
    /// - `agent`: an agent's, which nobody signs; all of it is the host's
    ///   word, except that it is in this conversation and thread.
    pub messages: Vec<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub agent_deliveries: Vec<dure_team::host::AgentDelivery>,
    /// The conversation as this app checked the page in it: a window draws
    /// its kind, visibility and parties from here.
    pub place: ShownPlace,
    /// For a thread: the message its replies were checked under, shown as a
    /// message of the timeline, or as `{ seq, author, shownAs: "unverified"
    /// }`. A window draws the replies under this one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<Value>,
    pub more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub following: Option<bool>,
    /// How many messages of the page were not shown.
    pub dropped: usize,
    /// The newest number among those the check let nothing of show.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing: Option<u64>,
    /// The host shows another membership than the log this app follows.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub membership_conflict: bool,
    /// The conversation is another place than this app holds it as: nothing
    /// there shows as signed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub place_conflict: bool,
    /// This app's own memory of what it verified does not hold: a fault of
    /// this app's files, not the host's. Nothing signed shows.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub memory_broken: bool,
}

/// What makes a conversation's place.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShownPlace {
    pub id: ResourceId,
    pub kind: ConversationKind,
    pub visibility: Visibility,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parties: Option<[dure_team::id::PrincipalId; 2]>,
}

/// A conversation that is another place to the host than to this app: its
/// kind, who may read it or who it is between, as the host tells them now.
/// Only its id where the host told nothing of it, and this app's own memory
/// holds it as another place than this process does.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShownConflict {
    pub id: ResourceId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub told: Option<ShownPlace>,
}

impl From<Conflicting> for ShownConflict {
    fn from(conflicting: Conflicting) -> Self {
        Self {
            id: conflicting.id,
            told: conflicting.told.map(shown_place),
        }
    }
}

/// Where messages of a watch page were not shown.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShownMissing {
    pub conversation: ResourceId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<u64>,
    /// The newest one's number.
    pub seq: u64,
}

impl From<Missing> for ShownMissing {
    fn from(missing: Missing) -> Self {
        Self {
            conversation: missing.conversation,
            thread: missing.thread,
            seq: missing.seq,
        }
    }
}

impl From<MessagesRead> for ShownPage {
    fn from(read: MessagesRead) -> Self {
        Self {
            place: shown_place(read.place),
            agent_deliveries: read.agent_deliveries,
            root: read.root.map(shown_root),
            messages: read.checked.shown.into_iter().map(shown_message).collect(),
            more: read.more,
            following: read.following,
            dropped: read.checked.dropped,
            missing: read.checked.missing,
            membership_conflict: read.checked.conflict,
            place_conflict: read.checked.place_conflict,
            memory_broken: read.checked.memory_broken,
        }
    }
}

/// What a window is told of a watch page.
enum PageShown {
    News(Vec<TeamWatchNews>),
    /// Checking it found this device's person removed.
    Removed,
}

/// A watch page as a window is told it, its messages checked first. A
/// page that could not be checked is told as a gap with nothing in it: the
/// window reads again, through what this app checks.
/// `owed` says a page before could not be checked: the memory takes this one
/// as after a gap, and it is set again when this one cannot be either.
fn show_page(
    client: &DeviceClient,
    kept: &Kept,
    page: WatchedPage,
    stop: &WatchStop,
    owed: &mut bool,
) -> PageShown {
    let WatchedPage {
        gap,
        events,
        more,
        unread,
    } = page;
    let mut news = Vec::new();
    let mut key_use_told = |key_use: Option<Use>| {
        if let Some(key_use) = key_use.filter(|key_use| *key_use != Use::Own) {
            news.push(TeamWatchNews::KeyUse {
                key_use: key_use.into(),
            });
        }
    };
    let watched = match client.check_watched(kept, events, stop, gap || unread > 0 || *owed) {
        Ok(shown) => {
            *owed = false;
            key_use_told(shown.key_use);
            TeamWatchNews::Watched {
                gap: gap || shown.incomplete,
                events: shown.events.into_iter().map(shown_event).collect(),
                more,
                dropped: shown.dropped + unread,
                membership_conflict: shown.membership_conflict,
                conflicting: shown.conflicting.into_iter().map(Into::into).collect(),
                missing: shown.missing.into_iter().map(Into::into).collect(),
                memory_broken: shown.memory_broken,
            }
        }
        Err(Failed {
            error: ClientError::Removed,
            ..
        }) => return PageShown::Removed,
        Err(failed) => {
            *owed = true;
            key_use_told(failed.key_use);
            TeamWatchNews::Watched {
                gap: true,
                events: Vec::new(),
                more,
                dropped: unread,
                membership_conflict: false,
                conflicting: Vec::new(),
                missing: Vec::new(),
                memory_broken: false,
            }
        }
    };
    news.push(watched);
    PageShown::News(news)
}

/// An event of a watch page as a window gets it.
fn shown_event(event: ShownEvent) -> Value {
    match event {
        ShownEvent::Message {
            change,
            shown,
            place,
            root,
        } => {
            let mut written = shown_message(shown);
            if let Some(fields) = written.as_object_mut() {
                fields.insert(
                    "place".into(),
                    serde_json::to_value(shown_place(place)).unwrap_or_default(),
                );
                if let Some(root) = root {
                    fields.insert("root".into(), shown_root(*root));
                }
            }
            let change = match change {
                Change::Posted => "posted",
                Change::Edited => "edited",
                Change::Deleted => "deleted",
            };
            if let Some(fields) = written.as_object_mut() {
                fields.insert("event".into(), change.into());
            }
            written
        }
        // A conversation's name, as a listed one's.
        ShownEvent::Other(Event::Conversation(mut conversation)) => {
            conversation.name = conversation.name.filter(|name| check_called(name).is_ok());
            serde_json::to_value(Event::Conversation(conversation)).unwrap_or_default()
        }
        ShownEvent::Other(event) => serde_json::to_value(event).unwrap_or_default(),
    }
}

/// What makes `conversation`'s place, as a window is shown it.
fn shown_place(conversation: dure_team::conversation::Conversation) -> ShownPlace {
    ShownPlace {
        id: conversation.id,
        kind: conversation.kind,
        visibility: conversation.visibility,
        parties: conversation.parties,
    }
}

/// The message a thread's replies were checked under, as a window is shown
/// it.
fn shown_root(root: RootShown) -> Value {
    match root {
        RootShown::Checked(shown) => shown_message(*shown),
        RootShown::Unverified { seq, author } => {
            serde_json::json!({ "seq": seq, "author": author, "shownAs": "unverified" })
        }
    }
}

/// A listed conversation with its name only when a window may show it.
fn named(mut listed: Listed) -> Listed {
    listed.conversation.name = listed
        .conversation
        .name
        .filter(|name| check_called(name).is_ok());
    listed
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// A shown message as a window gets it.
fn shown_message(shown: Shown) -> Value {
    let (message, shown_as) = match shown {
        Shown::Signed { message, .. } => (message, "signed"),
        Shown::Agent { message } => (message, "agent"),
        // The host's word: a window replaces only a copy it holds with it.
        Shown::Removed { message } => (message, "removed"),
    };
    // Its signature and device were checked here; the window has no use
    // for them. No signature covers suggested replies, so a host could put
    // its own words in the person's mouth: a team's message has none.
    let message = Message {
        signed: None,
        device: None,
        choices: Vec::new(),
        ..message
    };
    let mut written = serde_json::to_value(&message).unwrap_or_default();
    if let Some(fields) = written.as_object_mut() {
        fields.insert("shownAs".into(), shown_as.into());
    }
    written
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamError {
    /// The name a window branches on.
    pub code: &'static str,
    /// The host's refusal, by its typed reason: see [`shown`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Value>,
    /// What the host's count said, when it was read before the call failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_use: Option<KeyUse>,
    /// For `team_not_sent`: why no answer came, as its own code. For
    /// `team_not_allowed` from a join's command: what the owner's record of
    /// invites does not allow (D0 4.7).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub because: Option<&'static str>,
    /// For `team_too_many_unsent`: how many changes are not sent yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsent: Option<usize>,
}

impl TeamError {
    /// This computer did not do what its own hub was asked, and why.
    pub(crate) fn hosting(because: &'static str) -> Self {
        Self {
            because: Some(because),
            ..Self::code(HOSTING_FAILED)
        }
    }

    /// The host, or this computer's hub, could not be reached.
    pub(crate) fn unreachable() -> Self {
        Self::code(UNREACHABLE)
    }

    /// The host wrote what does not belong there.
    pub(crate) fn host_error() -> Self {
        Self::code(HOST_ERROR)
    }

    /// A post has a private detail, and a cloud agent would have got it. The
    /// backend kept nothing of it.
    pub(crate) fn private_details() -> Self {
        Self::code("cloud_task_private")
    }

    /// What the window asked for is not one this app takes.
    pub(crate) fn not_allowed() -> Self {
        Self::code(NOT_ALLOWED)
    }

    /// What the host would refuse, by the core's own rule, before it is sent.
    pub(crate) fn refused(refusal: &Refusal) -> Self {
        Self {
            refusal: Some(shown(refusal)),
            ..Self::code(REFUSED)
        }
    }

    /// The hub refused, with the core's refusal it answered (shown as any
    /// refusal is), when it reads as one.
    pub(crate) fn refused_by_hub(refusal: &Value) -> Self {
        Self {
            refusal: serde_json::from_value::<Refusal>(refusal.clone())
                .ok()
                .map(|refusal| shown(&refusal)),
            ..Self::code(REFUSED)
        }
    }

    fn code(code: &'static str) -> Self {
        Self {
            code,
            refusal: None,
            key_use: None,
            because: None,
            unsent: None,
        }
    }
}

impl From<Failed> for TeamError {
    fn from(Failed { error, key_use }: Failed) -> Self {
        let mut because = None;
        let mut unsent = None;
        let (code, refusal) = match error {
            ClientError::NotSent(cause) => {
                because = Some(TeamError::from(Failed::from(*cause)).code);
                (NOT_SENT, None)
            }
            ClientError::EarlierNotSent(cause) => {
                because = Some(TeamError::from(Failed::from(*cause)).code);
                (EARLIER_NOT_SENT, None)
            }
            ClientError::TooManyUnsent(count) => {
                unsent = Some(count);
                (TOO_MANY_UNSENT, None)
            }
            ClientError::ClientIdUsed => (CLIENT_ID_USED, None),
            ClientError::UnsentBroken => (UNSENT_BROKEN, None),
            ClientError::MemoryHolds => (MEMORY_HOLDS, None),
            // Why a change was not managed, by its own name: the person's
            // prompt, or what this app's sealed log and record allow.
            ClientError::Management(why) => {
                let (code, why) = not_managed(&why);
                because = why;
                (code, None)
            }
            ClientError::Record(_)
            | ClientError::Keys(_)
            | ClientError::NotSigned
            | ClientError::Host => (UNAVAILABLE, None),
            ClientError::TooLarge => (TOO_LARGE, None),
            ClientError::Frame => (HOST_ERROR, None),
            ClientError::Hub(_) => (UNREACHABLE, None),
            ClientError::Removed => (REMOVED, None),
            ClientError::Unsignable => (NOT_SIGNED, None),
            ClientError::UnknownConversation => (UNKNOWN_CONVERSATION, None),
            // Read as the core's refusal, which keeps only its reason. One
            // that is not a refusal at all is the host's error.
            ClientError::Refused(document) => match serde_json::from_value::<Refusal>(document) {
                // That a person is gone is never the host's word: a removal
                // the log proved is told as `team_removed`, and any other is
                // the host's error.
                Ok(Refusal::Revoked { .. }) | Err(_) => (HOST_ERROR, None),
                Ok(refusal) => (REFUSED, Some(shown(&refusal))),
            },
        };
        Self {
            code,
            refusal,
            key_use: key_use.map(KeyUse::from),
            because,
            unsent,
        }
    }
}

/// What a watch tells its window.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(
    tag = "news",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum TeamWatchNews {
    /// A stream opened, and the host's count said this about the key.
    KeyUse { key_use: KeyUse },
    /// A page of what the watcher may see, rebuilt from what this app
    /// checked: each message event as [`ShownPage`] shows a message, with
    /// its `event`, and every other event as the core writes it. With
    /// `gap`, the window reads again what it shows.
    Watched {
        gap: bool,
        events: Vec<Value>,
        more: bool,
        /// How many message events were not shown.
        dropped: usize,
        /// The host shows another membership than the log this app follows.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        membership_conflict: bool,
        /// The conversations that are another place to the host than to this
        /// app: an event that told so was dropped.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        conflicting: Vec<ShownConflict>,
        /// Where messages were not shown since the check let nothing of them
        /// show.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        missing: Vec<ShownMissing>,
        /// This app's own memory of what it verified does not hold.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        memory_broken: bool,
    },
    /// The host closed a stream without a word. Heard again and again, the
    /// host may no longer serve this device; a stream that opens counts anew.
    Silent,
    /// The watch ended.
    Ended {
        code: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        refusal: Option<Value>,
    },
}

/// A refusal as a window is shown it: the core's written form, read and
/// written again, so only the contract's fields are in it. Its reason is
/// kept only when every text in it is a name; the host's own words never
/// reach a window. A limit this app doesn't know loses its name, by which a
/// window finds its sentence, and is told as a plain limit.
pub(crate) fn shown(refusal: &Refusal) -> Value {
    let mut written = serde_json::to_value(refusal).unwrap_or(Value::Null);
    if matches!(refusal, Refusal::Limited { limit, .. } if spec_of(limit).is_none()) {
        if let Some(why) = written.get_mut("why").and_then(Value::as_object_mut) {
            why.remove("limit");
        }
    }
    let only_names = written.get("why").is_none_or(names_only);
    if let (false, Some(fields)) = (only_names, written.as_object_mut()) {
        fields.remove("why");
    }
    written
}

/// Why a change was not managed, as a window branches on it: the person's
/// prompt as `team_not_confirmed`, as a reset's is; someone this app's log
/// does not show as an owner as `team_not_an_owner`; a message whose author
/// is not the one the sealed log has as `team_not_signed`; anything else the
/// sealed record and log do not allow as `team_not_allowed`, by its reason.
fn not_managed(why: &NotManaged) -> (&'static str, Option<&'static str>) {
    use dure_team::identity::{InvalidEntry, NoAuthority};
    let not_allowed = |because| (NOT_ALLOWED, Some(because));
    match why {
        NotManaged::Presence(error) => (NOT_CONFIRMED, Some(unconfirmed(*error))),
        NotManaged::Log(InvalidEntry::NoAuthority(NoAuthority::NotAnOwner)) => (NOT_AN_OWNER, None),
        NotManaged::UnknownAuthor => (NOT_SIGNED, None),
        NotManaged::HandleTaken => not_allowed("handle_taken"),
        NotManaged::OtherJoin => not_allowed("another_join"),
        NotManaged::OwnerUnbound => not_allowed("invalid_invite.role"),
        NotManaged::Log(InvalidEntry::NoAuthority(missing)) => not_allowed(match missing {
            NoAuthority::NotAnOwner | NoAuthority::SeenGone => "invalid_entry.not_an_owner",
            NoAuthority::AlreadyIn => "invalid_entry.already_in",
            NoAuthority::NotIn => "invalid_entry.not_in",
            NoAuthority::LastOwner => "invalid_entry.last_owner",
            NoAuthority::Themselves => "invalid_entry.self",
        }),
        NotManaged::Log(InvalidEntry::Broken(_)) => not_allowed("invalid_entry.broken"),
        NotManaged::Signing(_) => not_allowed("not_signed"),
    }
}

/// Whether `text` is written as the contract's names are, such as
/// `too_long`: no sentence is.
pub(crate) fn is_name(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_.".contains(&byte))
}

fn names_only(value: &Value) -> bool {
    match value {
        Value::String(text) => is_name(text),
        Value::Array(items) => items.iter().all(names_only),
        Value::Object(fields) => fields.values().all(names_only),
        Value::Null | Value::Bool(_) | Value::Number(_) => true,
    }
}

impl From<WatchEnd> for TeamWatchNews {
    fn from(end: WatchEnd) -> Self {
        let TeamError { code, refusal, .. } = match end {
            WatchEnd::Stopped => TeamError::code(STOPPED),
            WatchEnd::Refused(document) => Failed::from(ClientError::Refused(document)).into(),
            WatchEnd::Failed(error) => Failed::from(error).into(),
        };
        Self::Ended { code, refusal }
    }
}

/// Where this device's records are.
pub(crate) enum Root {
    /// The app's home, found when the records are first used.
    App,
    /// A directory of its own: a test's, so that no test reads or changes
    /// the records, keys or keystore of the person who runs it.
    #[cfg(test)]
    At(std::path::PathBuf),
}

/// The team space's state in the app: this device's records under `root`,
/// made on first use, and the watches the windows asked for.
pub struct TeamState {
    root: Root,
    /// Asks the person in a native dialog where the system can't.
    native: presence::Native,
    /// Whether anything here may reach a host.
    switch: Switch,
    device: Mutex<Option<Arc<Device>>>,
    /// One per organization, by its id: the host ends the older of two. Its
    /// news goes to every page that asked for it.
    watches: Mutex<HashMap<String, Arc<Shared>>>,
    /// The calls under way for each organization, by its id.
    in_flight: Mutex<HashMap<String, usize>>,
    /// When each organization's watch was last started anew.
    started: Mutex<HashMap<String, Instant>>,
    /// The token the next subscription is given.
    tokens: std::sync::atomic::AtomicU64,
    /// The answers to waiting joins the host took in this process (D0 4.7).
    answers: super::join_record::Sent,
    /// The joins this device runs as the joiner (D0 5.2-5.5).
    joins: super::join::JoinState,
    /// The organizations whose host this device gives back what it lost now,
    /// by id: one sender each (D0 4.7 rule 3).
    giving_back: Arc<Mutex<HashSet<String>>>,
    /// The organizations this process left, by id.
    left: Mutex<HashSet<String>>,
}

/// One call under way for an organization, until it is dropped.
struct Flight<'a> {
    state: &'a TeamState,
    organization: String,
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        let mut in_flight = lock(&self.state.in_flight);
        if let Some(count) = in_flight.get_mut(&self.organization) {
            *count -= 1;
            if *count == 0 {
                in_flight.remove(&self.organization);
            }
        }
    }
}

struct Device {
    organizations: Organizations,
    client: DeviceClient,
}

/// One watch, and the pages it tells.
#[derive(Default)]
struct Shared {
    stop: WatchStop,
    pages: Mutex<Vec<Subscriber>>,
}

/// A page that asked for a watch's news, by the token it was given.
struct Subscriber {
    page: String,
    token: u64,
    channel: Channel<TeamWatchNews>,
}

impl Shared {
    /// Tells every page. A page whose channel is gone is let go; says
    /// whether any is left.
    fn tell(&self, news: &TeamWatchNews) -> bool {
        let mut pages = lock(&self.pages);
        pages.retain(|subscriber| subscriber.channel.send(news.clone()).is_ok());
        !pages.is_empty()
    }

    /// Lets `page` go: its subscription named `token`, or all of them.
    /// Says whether any is left.
    fn leave(&self, page: &str, token: Option<u64>) -> bool {
        let mut pages = lock(&self.pages);
        pages.retain(|subscriber| {
            subscriber.page != page || token.is_some_and(|token| subscriber.token != token)
        });
        !pages.is_empty()
    }
}

impl TeamState {
    fn new(root: Root, native: presence::Native) -> Self {
        Self {
            root,
            native,
            switch: Switch::default(),
            device: Mutex::default(),
            watches: Mutex::default(),
            in_flight: Mutex::default(),
            started: Mutex::default(),
            tokens: std::sync::atomic::AtomicU64::default(),
            answers: super::join_record::Sent::default(),
            joins: super::join::JoinState::default(),
            giving_back: Arc::default(),
            left: Mutex::default(),
        }
    }

    /// Gives a host that went back what it lost, on its own clock and outside
    /// any reading (D0 4.7 rule 3): one sender an organization, until the
    /// newest decision has nothing left to give. A reading after each turn
    /// decides what is left, or decides anew.
    fn give_back(&self, device: Arc<Device>, kept: Kept) {
        let organization = kept.id().to_owned();
        if !lock(&self.giving_back).insert(organization.clone()) {
            return;
        }
        let giving_back = Arc::clone(&self.giving_back);
        std::thread::spawn(move || give_back_until_done(&device, &kept, &giving_back));
    }

    /// This process left `organization`: its record is gone by its own leave.
    pub(super) fn left_here(&self, organization: &str) {
        lock(&self.left).insert(organization.to_owned());
    }

    /// This device is in `organization` again, as a watch that found its
    /// record shows: a later end is no longer its own leave (K2's review).
    fn in_again(&self, organization: &str) {
        lock(&self.left).remove(organization);
    }

    /// What the watch says of `organization` once its record is gone:
    /// `team_left` after this process left it, `team_removed` otherwise.
    fn gone_word(&self, organization: &str) -> &'static str {
        match lock(&self.left).contains(organization) {
            true => LEFT,
            false => REMOVED,
        }
    }

    /// Starts giving a host that went back what it lost, when a reading of
    /// `kept` decided there is something to give.
    fn give_back_if_due(&self, device: &Arc<Device>, kept: &Kept) {
        if device.client.gives_back(kept) {
            self.give_back(Arc::clone(device), kept.clone());
        }
    }

    /// This device's records. One that could not be made is tried again at
    /// the next call: a keystore can be locked for a while.
    fn device(&self) -> Result<Arc<Device>, TeamError> {
        let mut device = lock(&self.device);
        if let Some(device) = device.as_ref() {
            return Ok(Arc::clone(device));
        }
        let unavailable = |_| TeamError::code(UNAVAILABLE);
        let root = match &self.root {
            Root::App => {
                crate::app_home::app_root_resolution()
                    .map_err(unavailable)?
                    .0
            }
            #[cfg(test)]
            Root::At(root) => root.clone(),
        };
        let keystore = Keystore::for_teams(&root).map_err(|_| TeamError::code(UNAVAILABLE))?;
        let organizations = Organizations::new(&root, keystore);
        let made = Arc::new(Device {
            client: DeviceClient::switched(organizations.clone(), self.switch.clone())
                .with_native(self.native.clone()),
            organizations,
        });
        *device = Some(Arc::clone(&made));
        Ok(made)
    }

    /// A call for `organization` begins, unless as many as it may have are
    /// under way.
    fn take_off(&self, organization: &OrgId) -> Result<Flight<'_>, TeamError> {
        let mut in_flight = lock(&self.in_flight);
        let count = in_flight
            .entry(organization.as_str().to_owned())
            .or_default();
        if *count >= MAX_IN_FLIGHT {
            return Err(TeamError::code(BUSY));
        }
        *count += 1;
        Ok(Flight {
            state: self,
            organization: organization.as_str().to_owned(),
        })
    }

    /// `page` asks for the news of `organization`. Gives the watch to start
    /// when there is none yet; otherwise the page joins the one there is. A
    /// watch is not started anew sooner than [`RESTART_FLOOR`] after the
    /// last one.
    /// The subscription is named by the token it gives back, and replaces the
    /// page's earlier one for the organization.
    fn subscribe(
        &self,
        organization: &OrgId,
        page: &str,
        channel: Channel<TeamWatchNews>,
        now: Instant,
    ) -> Result<(u64, Option<Arc<Shared>>), TeamError> {
        let token = self
            .tokens
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        let subscriber = Subscriber {
            page: page.to_owned(),
            token,
            channel,
        };
        let mut watches = lock(&self.watches);
        if let Some(shared) = watches.get(organization.as_str()) {
            let mut pages = lock(&shared.pages);
            pages.retain(|held| held.page != page);
            pages.push(subscriber);
            return Ok((token, None));
        }
        let mut started = lock(&self.started);
        if started
            .get(organization.as_str())
            .is_some_and(|last| now.saturating_duration_since(*last) < RESTART_FLOOR)
        {
            return Err(TeamError::code(BUSY));
        }
        started.insert(organization.as_str().to_owned(), now);
        let shared = Arc::new(Shared::default());
        lock(&shared.pages).push(subscriber);
        watches.insert(organization.as_str().to_owned(), Arc::clone(&shared));
        Ok((token, Some(shared)))
    }

    /// [`Self::subscribe`] for the page of `generation`, which has to be the
    /// window's page now (`current`, the transcript follows' count): one
    /// asked for by a page that has since loaded again is refused, also when
    /// it loads again while this subscribes.
    fn subscribe_page(
        &self,
        organization: &OrgId,
        page: &str,
        generation: u64,
        channel: Channel<TeamWatchNews>,
        now: Instant,
        current: impl Fn(&str) -> Option<u64>,
    ) -> Result<(u64, Option<Arc<Shared>>), TeamError> {
        let stale = || TeamError::code(NOT_ALLOWED);
        if current(page) != Some(generation) {
            return Err(stale());
        }
        let (token, shared) = self.subscribe(organization, page, channel, now)?;
        if current(page) != Some(generation) {
            self.unsubscribe(page, organization.as_str(), token);
            return Err(stale());
        }
        Ok((token, shared))
    }

    /// This computer's hub hosts `organizations` again.
    fn hosted_again(&self, organizations: &[String]) {
        for organization in organizations {
            self.host_is_there(organization);
        }
    }

    /// The host of `organization` is there: its watch, when it waits to try a
    /// lost connection again, tries now.
    fn host_is_there(&self, organization: &str) {
        if let Some(shared) = lock(&self.watches).get(organization) {
            shared.stop.nudge();
        }
    }

    /// Does what the person asked for in `organization`. Once its host `took`
    /// it, the host is there ([`Self::host_is_there`]): its watch may wait up
    /// to a minute and a half for one long away, and what the person wrote
    /// would be nowhere on screen until then.
    fn person_does<T>(
        &self,
        organization: &OrgId,
        does: impl FnOnce(&Device, &Kept) -> Result<T, TeamError>,
        took: impl FnOnce(&T) -> bool,
    ) -> Result<T, TeamError> {
        let _flight = self.take_off(organization)?;
        let device = self.device()?;
        let kept = device.kept(organization.as_str())?;
        let done = does(&device, &kept)?;
        if took(&done) {
            self.host_is_there(organization.as_str());
        }
        Ok(done)
    }

    /// Makes `command` in `organization`, as [`send`] sends it. A read mark
    /// is the window's own: it follows each time the watch comes back, and
    /// would bring it back time and again where a host takes marks and cuts
    /// every watch.
    fn change(
        &self,
        organization: &OrgId,
        command: Command,
        thread: Option<u64>,
        target: Option<&Target>,
        now_ms: u64,
    ) -> Result<TeamReplied, TeamError> {
        let person = !matches!(command, Command::MarkRead { .. });
        self.person_does(
            organization,
            |device, kept| send(device, kept, command, thread, target, now_ms),
            |_| person,
        )
    }

    /// A watch ended: it is let go, unless a newer one took its place.
    fn ended(&self, organization: &str, shared: &Arc<Shared>) {
        let mut watches = lock(&self.watches);
        if watches
            .get(organization)
            .is_some_and(|held| Arc::ptr_eq(held, shared))
        {
            watches.remove(organization);
        }
    }

    /// Tells every page that watches `organization` of conversations one
    /// page's own read found in conflict: what is closed in one window is
    /// closed in all.
    fn tell_conflicts(&self, organization: &OrgId, conflicting: &[ShownConflict]) {
        if conflicting.is_empty() {
            return;
        }
        let shared = lock(&self.watches).get(organization.as_str()).cloned();
        if let Some(shared) = shared {
            shared.tell(&TeamWatchNews::Watched {
                gap: false,
                events: Vec::new(),
                more: false,
                dropped: 0,
                membership_conflict: false,
                conflicting: conflicting.to_vec(),
                missing: Vec::new(),
                memory_broken: false,
            });
        }
    }

    /// `page`'s subscription `token` to `organization` ends; an older token
    /// than the page's newest ends nothing. A watch no page wants ends.
    fn unsubscribe(&self, page: &str, organization: &str, token: u64) {
        let mut watches = lock(&self.watches);
        let unwanted = watches
            .get(organization)
            .is_some_and(|shared| !shared.leave(page, Some(token)));
        if unwanted {
            if let Some(shared) = watches.remove(organization) {
                shared.stop.stop();
            }
        }
    }

    /// `page` loads again, or its window closed: it wants no news, and a
    /// watch nobody else wants ends.
    fn stop_page(&self, page: &str) {
        let unwanted: Vec<Arc<Shared>> = {
            let mut watches = lock(&self.watches);
            let organizations: Vec<String> = watches
                .iter()
                .filter(|(_, shared)| !shared.leave(page, None))
                .map(|(organization, _)| organization.clone())
                .collect();
            organizations
                .iter()
                .filter_map(|organization| watches.remove(organization))
                .collect()
        };
        for shared in unwanted {
            shared.stop.stop();
        }
    }

    fn stop_all(&self) {
        let all: Vec<Arc<Shared>> = lock(&self.watches)
            .drain()
            .map(|(_, shared)| shared)
            .collect();
        for shared in all {
            shared.stop.stop();
        }
    }
}

impl Device {
    /// The record of `organization`, by the id a window named.
    fn kept(&self, organization: &str) -> Result<Kept, TeamError> {
        let organization = OrgId::new(organization).map_err(|_| TeamError::code(UNAVAILABLE))?;
        match self.organizations.find(&organization) {
            Ok(Some(kept)) => Ok(kept),
            Ok(None) | Err(_) => Err(TeamError::code(UNAVAILABLE)),
        }
    }
}

/// The window page that calls, when it is one of the app's full workspace
/// windows showing the app's own page. The capability grants the commands
/// by label pattern; a page that may create windows can choose such a label,
/// so the window must also be one Rust opened as a full window.
pub(crate) fn caller<R: Runtime>(webview: &Webview<R>) -> Result<String, TeamError> {
    crate::full_window::caller(webview).ok_or_else(|| TeamError::code(NOT_ALLOWED))
}

/// A window's command, read as the core reads one and written out again:
/// refused when the window said anything the written command does not, so
/// that a misspelled field is never a different command signed.
fn read_command(document: Value) -> Result<Command, TeamError> {
    strictly(document)
}

/// A query a window sends, read as [`read_command`] reads a command.
fn read_query(document: Value) -> Result<Query, TeamError> {
    strictly(document)
}

/// `document` as a `T`, when it says nothing more than the `T` read from
/// it: a field the contract does not know is refused, not dropped.
pub(crate) fn strictly<T: serde::de::DeserializeOwned + Serialize>(
    document: Value,
) -> Result<T, TeamError> {
    let not_allowed = |_| TeamError::code(NOT_ALLOWED);
    let read: T = serde_json::from_value(document.clone()).map_err(not_allowed)?;
    let written = serde_json::to_value(&read).map_err(|_| TeamError::code(NOT_ALLOWED))?;
    if says_no_more(&document, &written) {
        Ok(read)
    } else {
        Err(TeamError::code(NOT_ALLOWED))
    }
}

/// Whether `query` asks only of `organization`: a host is told nothing of
/// any other.
fn only_here(query: &Query, organization: &OrgId) -> bool {
    match query {
        Query::Granted { resource } => resource.scope == Scope::Organization(organization.clone()),
        _ => true,
    }
}

/// Reads for the person's team window. Personal DM lookups stay on the
/// personal link. Search awaits per-conversation message checks.
fn person_reads(query: &Query) -> bool {
    let known = |range: &Range| !matches!(range, Range::Unknown);
    match query {
        Query::Conversations { .. } | Query::Granted { .. } | Query::ChannelMembers { .. } => true,
        Query::Timeline { range, .. }
        | Query::Thread { range, .. }
        | Query::Messages { range, .. } => known(range),
        Query::Hello
        | Query::Members { .. }
        | Query::PendingJoins { .. }
        | Query::Attachment { .. }
        | Query::Search { .. }
        | Query::Notifications
        | Query::Watch { .. }
        | Query::Audit { .. }
        | Query::Recent { .. }
        | Query::DirectWith { .. }
        | Query::Decisions { .. }
        | Query::Quote { .. }
        | Query::Unsupported => false,
    }
}

/// Whether every field of `given` is in `written`, all the way down.
fn says_no_more(given: &Value, written: &Value) -> bool {
    match (given, written) {
        (Value::Object(given), Value::Object(written)) => given.iter().all(|(key, value)| {
            written
                .get(key)
                .is_some_and(|written| says_no_more(value, written))
        }),
        (Value::Array(given), Value::Array(written)) => {
            given.len() == written.len()
                && given
                    .iter()
                    .zip(written)
                    .all(|(given, written)| says_no_more(given, written))
        }
        (Value::Object(_) | Value::Array(_), _) => false,
        _ => true,
    }
}

/// The organization a window named, read as an id before anything keys on
/// it.
fn organization_id(organization: &str) -> Result<OrgId, TeamError> {
    OrgId::new(organization).map_err(|_| TeamError::code(UNAVAILABLE))
}

/// Runs `run` off the async runtime, with the app's team state.
async fn blocking<R: Runtime, T: Send + 'static>(
    app: AppHandle<R>,
    run: impl FnOnce(&TeamState) -> Result<T, TeamError> + Send + 'static,
) -> Result<T, TeamError> {
    tauri::async_runtime::spawn_blocking(move || run(&app.state::<TeamState>()))
        .await
        .map_err(|_| TeamError::code(UNAVAILABLE))?
}

/// Someone in an organization as a window is shown them: from the log this
/// app followed and checked, never the host's word.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamPerson {
    pub principal: dure_team::id::PrincipalId,
    /// Their display name, when it is one a person can read; the window
    /// shows the handle instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub handle: dure_team::id::Handle,
    pub role: dure_team::id::RoleName,
    /// Gone by the log, or because this app saw them go.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
}

impl TeamPerson {
    fn of(person: super::membership::Person) -> Self {
        let member = person.member;
        Self {
            principal: member.principal,
            name: Some(member.display_name).filter(|name| check_called(name).is_ok()),
            handle: member.handle,
            role: member.role,
            gone: person.gone,
        }
    }
}

/// Who is in an organization, as a window is told it.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamPeople {
    /// Empty only where the host shows another membership, and this process
    /// followed no log before: the window keeps who it shows.
    pub people: Vec<TeamPerson>,
    /// Whether the host shows another membership than the log this app
    /// followed. Not said by a reading that stopped short: that shows
    /// neither, and the window keeps what it knew.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub membership_conflict: Option<bool>,
    /// What the window tells about a host that went back (D0 4.1 rule 4),
    /// while there is something to tell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restored: Option<TeamRestored>,
    /// `people` come from the log this app kept, while the host is behind:
    /// the window says the list may be out of date (the lead's ruling on
    /// #1402). Nothing is managed on it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub out_of_date: bool,
}

/// A host that went back, as a window is told it.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamRestored {
    /// What the host lost can't be told: the log this app kept does not
    /// reach what it followed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cannot_tell: bool,
    /// What the host lost that someone signed, as this app had it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lost: Vec<TeamLost>,
    /// This app gives the host back what it lost.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sending: bool,
    /// The host keeps no more of what this app set aside beside its log.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub set_aside_refused: bool,
    /// What the person may sign again of their own changes the host lost.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own: Option<TeamOwnAgain>,
    /// Nobody this app counts as an owner is an owner on the host's log.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_owner_left: bool,
}

/// What the person may sign again of their own changes, as a window is told.
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum TeamOwnAgain {
    /// As they will be signed, removals first; and those that can't be.
    Sign {
        changes: Vec<TeamOwnChange>,
        cannot: Vec<TeamCannot>,
    },
    /// The person is no owner on the host's log; how they come back.
    NotAnOwner {
        #[serde(skip_serializing_if = "Option::is_none")]
        back: Option<TeamBack>,
    },
    /// Not everything beside the host's log was read yet.
    Unread,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamOwnChange {
    pub kind: OwnKind,
    pub person: TeamNamed,
    /// The role an admission gives, as the log names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamCannot {
    pub change: TeamOwnChange,
    pub why: CannotWhy,
}

/// How the person comes back as this app's log had them.
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "by", rename_all = "camelCase")]
pub enum TeamBack {
    /// The owner who signed their certificate signs it again.
    Owner { owner: TeamNamed },
    /// Only a new invite.
    NewInvite,
}

/// One change the host lost.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamLost {
    pub kind: LostKind,
    pub person: TeamNamed,
    /// Who made it. None for a leave: its person made it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<TeamNamed>,
    /// What the window's person may do about it with the ordinary actions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<LostAction>,
}

/// Someone a lost change names, by the display name and handle of the entry
/// that let them in (the lead's ruling on #1402: no ids on screen).
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamNamed {
    /// For the ordinary actions only; never shown.
    pub principal: String,
    pub handle: String,
    /// Their display name, when it is one a person can read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl TeamRestored {
    fn of(restored: Restored) -> Self {
        let named = |named: Named| TeamNamed {
            principal: named.principal.as_str().to_owned(),
            handle: named.handle,
            name: Some(named.name).filter(|name| check_called(name).is_ok()),
        };
        Self {
            cannot_tell: restored.cannot_tell,
            lost: restored
                .lost
                .into_iter()
                .map(|lost| TeamLost {
                    kind: lost.kind,
                    person: named(lost.person),
                    by: lost.by.map(named),
                    action: Some(lost.action).filter(|action| *action != LostAction::None),
                })
                .collect(),
            sending: restored.sending,
            set_aside_refused: restored.set_aside_refused,
            own: restored.own.map(|own| {
                let change = |change: OwnChange| TeamOwnChange {
                    kind: change.kind,
                    person: named(change.person),
                    role: change.role.map(|role| role.as_str().to_owned()),
                };
                match own {
                    OwnAgain::Sign { changes, cannot } => TeamOwnAgain::Sign {
                        changes: changes.into_iter().map(change).collect(),
                        cannot: cannot
                            .into_iter()
                            .map(|(changed, why)| TeamCannot {
                                change: change(changed),
                                why,
                            })
                            .collect(),
                    },
                    OwnAgain::NotAnOwner { back } => TeamOwnAgain::NotAnOwner {
                        back: back.map(|back| match back {
                            Back::SignedBy(owner) => TeamBack::Owner {
                                owner: named(owner),
                            },
                            Back::NewInvite => TeamBack::NewInvite,
                        }),
                    },
                    OwnAgain::Unread => TeamOwnAgain::Unread,
                }
            }),
            no_owner_left: restored.no_owner_left,
        }
    }
}

/// Who is in `organization` and who has gone, by its log as the host has it
/// now (`people_now`).
#[tauri::command]
async fn people<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
) -> Result<TeamPeople, TeamError> {
    caller(&webview)?;
    let organization = organization_id(&organization)?;
    blocking(app, move |state| {
        let _flight = state.take_off(&organization)?;
        let device = state.device()?;
        let kept = device.kept(organization.as_str())?;
        let told = people_now(&device, &kept)?;
        state.give_back_if_due(&device, &kept);
        Ok(told)
    })
    .await
}

/// Who is in `kept`'s organization, by its log read on to the host's end
/// first: a window asks as soon as it opens, when this process may have read
/// nothing, and again when the host tells only that the membership changed
/// (D0 9.3). What the app followed before would leave out whoever came
/// since. A reading that stops short shows who the app knew before.
///
/// Nobody is never an answer: its reader is always in an organization. Only
/// where the host shows another membership, and this process followed none
/// before, is the window told that and nobody. Otherwise the window keeps what it shows over an error, and asks again after one that
/// says the host was not reached. So is another reading that saved its own
/// between this one and its people; a log that does not hold is the host's
/// fault, and asking again soon would not help.
fn people_now(device: &Device, kept: &Kept) -> Result<TeamPeople, TeamError> {
    let reading = device.client.follow(kept).map_err(TeamError::from)?;
    if reading == Reading::Removed {
        return Err(TeamError::code(REMOVED));
    }
    // Every reading asks for the newest entry this app holds again first:
    // one that read on to the host's end found nothing went back.
    let membership_conflict = reading.shows_another();
    let mut people = device.client.people(kept).map_err(TeamError::from)?;
    // While the host is behind, the log this app kept names who is in, for
    // display only.
    let mut out_of_date = false;
    if people.is_empty() {
        if let Some(kept_people) = device.client.people_kept(kept).map_err(TeamError::from)? {
            people = kept_people;
            out_of_date = true;
        }
    }
    if people.is_empty() && membership_conflict != Some(true) {
        return Err(match reading {
            Reading::Read { .. } => TeamError::unreachable(),
            _ => TeamError::code(HOST_ERROR),
        });
    }
    let restored = device
        .client
        .restored(kept)
        .map_err(TeamError::from)?
        .map(TeamRestored::of);
    Ok(TeamPeople {
        people: people.into_iter().map(TeamPerson::of).collect(),
        membership_conflict,
        restored,
        out_of_date,
    })
}

/// The organizations this device belongs to. A record that fails its check
/// is not among them.
#[tauri::command]
async fn workspaces<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
) -> Result<Vec<TeamWorkspace>, TeamError> {
    caller(&webview)?;
    blocking(app, |state| {
        let device = state.device()?;
        let listed = device
            .organizations
            .list()
            .map_err(|_| TeamError::code(UNAVAILABLE))?;
        Ok(listed
            .into_iter()
            .filter_map(Result::ok)
            .map(|kept| TeamWorkspace::of(kept.joined()))
            .collect())
    })
    .await
}

/// Makes one change the person asked for. Only what a person does in the
/// Channels view is taken, and the features it relies on are this app's to
/// name.
#[tauri::command]
async fn command<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
    command: Value,
    thread: Option<u64>,
    target: Option<Target>,
) -> Result<TeamReplied, TeamError> {
    caller(&webview)?;
    let command = read_command(command)?;
    person_requires(&command).ok_or(TeamError::code(NOT_ALLOWED))?;
    let organization = organization_id(&organization)?;
    blocking(app, move |state| {
        state.change(&organization, command, thread, target.as_ref(), now_ms())
    })
    .await
}

/// The changes the person made that the host has not answered, the one made
/// first first: each is shown on its message as not sent yet.
#[tauri::command]
async fn unsent<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
) -> Result<Vec<TeamUnsent>, TeamError> {
    caller(&webview)?;
    let organization = organization_id(&organization)?;
    blocking(app, move |state| {
        let device = state.device()?;
        let kept = device.kept(organization.as_str())?;
        let all = device.client.all_unsent(&kept).map_err(TeamError::from)?;
        Ok(all.into_iter().filter_map(shown_unsent).collect())
    })
    .await
}

/// The window's name for an organization founded here, once sealed.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamFounded {
    pub organization: String,
}

/// A founding that did not go through, as a window is told it.
const NOT_FOUNDED: &str = "team_not_founded";

/// A founding whose seal went unanswered, which the hub can't say yet it
/// took.
const FOUNDING_UNSETTLED: &str = "team_founding_unsettled";

/// Founds an organization this computer's backend hosts, through `hub`, with
/// this device's person as its first owner (`hosting::found`). The names are
/// the person's, checked as the core takes names; everything signed is made
/// here. Blocks while the system asks the person: call it off the runtime.
pub(crate) fn found_here<R: Runtime>(
    app: &AppHandle<R>,
    hub: &dyn super::hosting::HostingHub,
    name: &dure_team::host::FoundingName,
    display_name: &str,
) -> Result<TeamFounded, TeamError> {
    use super::hosting::{found, seal_window, Founding, HostingError, NotFounded};
    if check_called(name.as_str()).is_err() || check_called(display_name).is_err() {
        return Err(TeamError::code(NOT_ALLOWED));
    }
    let state = app.state::<TeamState>();
    let device = state.device()?;
    // What an earlier founding left is settled before another begins.
    super::hosting::settle_foundings(&device.client, hub);
    let founding = Founding {
        name: name.to_owned(),
        display_name: display_name.to_owned(),
        device_kind: dure_team::id::DeviceKind::new(dure_team::id::DeviceKind::DESKTOP)
            .map_err(|_| TeamError::code(UNAVAILABLE))?,
        client_id: fresh_client_id().map_err(|error| TeamError::from(Failed::from(error)))?,
    };
    match found(&device.client, hub, &founding, seal_window()) {
        Ok(kept) => Ok(TeamFounded {
            organization: kept.joined().organization.as_str().to_owned(),
        }),
        // At the system's prompt, as any change the person confirms.
        Err(NotFounded::Seal(error)) => Err(TeamError::from(Failed::from(error))),
        Err(NotFounded::Hub(HostingError::Refused(refusal))) => {
            Err(TeamError::refused_by_hub(&refusal))
        }
        Err(NotFounded::Hub(HostingError::Hub(code))) => Err(hosting_failed(&code)),
        Err(NotFounded::Late | NotFounded::Kept | NotFounded::Answer) => {
            Err(TeamError::code(NOT_FOUNDED))
        }
        // Not known yet: Settings lists it once the hub says it was sealed.
        Err(NotFounded::Unsettled) => Err(TeamError::code(FOUNDING_UNSETTLED)),
    }
}

/// Finishes or undoes what foundings a stop cut short left noted
/// (`hosting::settle_foundings`). Blocks on the hub: call it off the runtime.
pub(crate) fn settle_here<R: Runtime>(app: &AppHandle<R>, hub: &dyn super::hosting::HostingHub) {
    if let Ok(device) = app.state::<TeamState>().device() {
        super::hosting::settle_foundings(&device.client, hub);
    }
}

/// The person did not confirm, as the window is told it.
fn not_confirmed(error: PresenceError) -> TeamError {
    TeamError {
        because: Some(unconfirmed(error)),
        ..TeamError::code(NOT_CONFIRMED)
    }
}

/// Asks the person to confirm deleting `organization` at this computer's
/// hub, where no page can answer for them (`presence::confirm`): it is gone
/// for everyone, history and all. Named as this device founded it, or by
/// its id. Blocks while they are asked: call it off the runtime.
pub(crate) fn confirm_delete<R: Runtime>(
    app: &AppHandle<R>,
    organization: &OrgId,
) -> Result<(), TeamError> {
    let state = app.state::<TeamState>();
    let device = state.device()?;
    let class = device.organizations.class();
    confirm_delete_with(&device, organization, |request| {
        presence::confirm(class, request, &*device.client.native)
    })
}

/// The confirmation of a delete, asked about with `confirm`.
fn confirm_delete_with(
    device: &Device,
    organization: &OrgId,
    confirm: impl FnOnce(&Request<'_>) -> Result<(), PresenceError>,
) -> Result<(), TeamError> {
    let name = device
        .organizations
        .find(organization)
        .ok()
        .flatten()
        .filter(|kept| kept.joined().founded_here())
        .map(|kept| kept.joined().name.clone())
        .unwrap_or_default();
    confirm(&Request {
        organization,
        workspace: &name,
        action: presence::Action::Delete,
    })
    .map_err(not_confirmed)
}

/// Shows `asked` in the system's own dialog, which no page can click, and
/// says whether the person confirmed: with the confirm button only. Its
/// buttons go as `native_buttons` orders them, Cancel the default (Return);
/// closing (Escape, the close button) cancels too. Shown from the main
/// thread, never holding it up, and waited on here: call it off the main
/// thread. Where this app has no dialogs, nobody can confirm.
#[cfg(any(target_os = "macos", windows, target_os = "linux"))]
fn native_confirm<R: Runtime>(app: &AppHandle<R>, asked: &presence::NativeConfirm) -> bool {
    native_answer(app, asked).unwrap_or(false)
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn native_confirm<R: Runtime>(_app: &AppHandle<R>, _asked: &presence::NativeConfirm) -> bool {
    false
}

/// The native confirm's buttons, in order, each with whether it confirms:
/// Cancel first, which every system's dialog makes its default (GTK by the
/// default response given it, NSAlert and the Windows task dialog by
/// place), then the confirm.
fn native_buttons(asked: &presence::NativeConfirm) -> [(&str, bool); 2] {
    [(&asked.cancel, false), (&asked.confirm, true)]
}

/// GTK: a dialog of the app's own, on its main loop, which it never holds
/// up as a blocking one would. Cancel is its default response, and only
/// the confirm's (`Accept`) confirms: closing answers `DeleteEvent`. On
/// the focused window, when there is one. None when it was never answered.
#[cfg(target_os = "linux")]
fn native_answer<R: Runtime>(app: &AppHandle<R>, asked: &presence::NativeConfirm) -> Option<bool> {
    use gtk::prelude::*;
    let (answered, answer) = std::sync::mpsc::channel();
    let (message, buttons) = (
        asked.message.clone(),
        native_buttons(asked).map(|(label, confirms)| (label.to_owned(), confirms)),
    );
    let windows = app.clone();
    app.run_on_main_thread(move || {
        let parent = windows
            .webview_windows()
            .into_values()
            .find(|window| window.is_focused().unwrap_or(false))
            .and_then(|window| window.gtk_window().ok());
        let dialog = gtk::MessageDialog::new(
            parent.as_ref(),
            gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
            gtk::MessageType::Warning,
            gtk::ButtonsType::None,
            &message,
        );
        dialog.set_title("Dure");
        for (label, confirms) in &buttons {
            let response = if *confirms {
                gtk::ResponseType::Accept
            } else {
                gtk::ResponseType::Cancel
            };
            dialog.add_button(label, response);
        }
        dialog.set_default_response(gtk::ResponseType::Cancel);
        let answered = std::cell::Cell::new(Some(answered));
        dialog.connect_response(move |dialog, response| {
            if let Some(answered) = answered.take() {
                let _ = answered.send(response == gtk::ResponseType::Accept);
            }
            // SAFETY: the dialog is this closure's alone; nothing uses it
            // after it is destroyed.
            unsafe { dialog.destroy() };
        });
        dialog.show_all();
        if let Some(cancel) = dialog.widget_for_response(gtk::ResponseType::Cancel) {
            cancel.grab_focus();
        }
    })
    .ok()?;
    answer.recv().ok()
}

/// Windows: the task dialog (rfd 0.17, which tauri-plugin-dialog wraps),
/// asked blocking on this thread, which it runs its own loop on. Its first
/// button is its default; each button answers its label, and closing
/// answers `Cancel`. The plugin's own answers turn closing into its second
/// button, so it is asked directly.
#[cfg(windows)]
fn native_answer<R: Runtime>(_app: &AppHandle<R>, asked: &presence::NativeConfirm) -> Option<bool> {
    let [(first, _), (second, _)] = native_buttons(asked);
    let answer = rfd::MessageDialog::new()
        .set_title("Dure")
        .set_description(asked.message.clone())
        .set_level(rfd::MessageLevel::Warning)
        .set_buttons(rfd::MessageButtons::OkCancelCustom(
            first.to_owned(),
            second.to_owned(),
        ))
        .show();
    Some(native_confirmed(&answer, asked))
}

/// macOS: an alert (NSAlert, through rfd) on the focused window: its first
/// button is the default (Return), only a button titled "Cancel" takes
/// Escape, each button answers its label, and an alert ended any other way
/// answers `Cancel`. Shown from the main thread, never holding it up. None
/// without a focused window, where the alert could go unseen.
#[cfg(target_os = "macos")]
fn native_answer<R: Runtime>(app: &AppHandle<R>, asked: &presence::NativeConfirm) -> Option<bool> {
    let (answered, answer) = std::sync::mpsc::channel();
    let [(first, _), (second, _)] = native_buttons(asked);
    let buttons = rfd::MessageButtons::OkCancelCustom(first.to_owned(), second.to_owned());
    let (message, windows) = (asked.message.clone(), app.clone());
    app.run_on_main_thread(move || {
        let Some(window) = windows
            .webview_windows()
            .into_values()
            .find(|window| window.is_focused().unwrap_or(false))
        else {
            return;
        };
        let dialog = rfd::AsyncMessageDialog::new()
            .set_title("Dure")
            .set_description(message)
            .set_level(rfd::MessageLevel::Warning)
            .set_buttons(buttons)
            .set_parent(&window)
            .show();
        std::thread::spawn(move || {
            let _ = answered.send(tauri::async_runtime::block_on(dialog));
        });
    })
    .ok()?;
    let answer = answer.recv().ok()?;
    Some(native_confirmed(&answer, asked))
}

/// Whether rfd's `answer` is the confirm button: its label, and nothing
/// else, closing included.
#[cfg(any(target_os = "macos", windows))]
fn native_confirmed(answer: &rfd::MessageDialogResult, asked: &presence::NativeConfirm) -> bool {
    matches!(answer, rfd::MessageDialogResult::Custom(label) if *label == asked.confirm)
}

/// Whether this device founded the organization `joined` names at the hub
/// whose fingerprint is `hub` (`Joined::founded_at`), when that is known.
fn founded_at(joined: &super::record::Joined, hub: Option<&str>) -> bool {
    hub.is_some_and(|hub| joined.founded_at(hub))
}

/// This computer's hub hosts `organizations` again: their watches need not
/// wait out a connection they lost with it.
pub(crate) fn hosted_again_here<R: Runtime>(app: &AppHandle<R>, organizations: &[String]) {
    app.state::<TeamState>().hosted_again(organizations);
}

/// The organizations this device founded at the hub whose fingerprint is
/// `hub`, as their records say.
pub(crate) fn founded_here<R: Runtime>(
    app: &AppHandle<R>,
    hub: Option<&str>,
) -> Result<HashSet<String>, TeamError> {
    let state = app.state::<TeamState>();
    let device = state.device()?;
    let listed = device
        .organizations
        .list()
        .map_err(|_| TeamError::code(UNAVAILABLE))?;
    Ok(listed
        .into_iter()
        .filter_map(Result::ok)
        .filter(|kept| founded_at(kept.joined(), hub))
        .map(|kept| kept.joined().organization.as_str().to_owned())
        .collect())
}

/// Whether deleting `organization` at this computer's hub, whose
/// fingerprint is `hub`, may go on: not while this device holds a record of
/// it that it did not found there. Deleting must never take a membership
/// away with no prompt and nothing sent to its host; the person leaves it
/// instead.
pub(crate) fn may_delete_here<R: Runtime>(
    app: &AppHandle<R>,
    organization: &OrgId,
    hub: Option<&str>,
) -> Result<(), TeamError> {
    let state = app.state::<TeamState>();
    let device = state.device()?;
    let kept = device
        .organizations
        .find(organization)
        .map_err(|_| TeamError::code(UNAVAILABLE))?;
    match kept {
        Some(kept) if !founded_at(kept.joined(), hub) => Err(TeamError::code(NOT_ALLOWED)),
        _ => Ok(()),
    }
}

/// An unfreeze this device signed, as the hub carries it.
pub(crate) struct SignedUnfreeze {
    pub client_id: String,
    pub command: String,
    pub attestation: Value,
}

/// Signs the unfreeze of `organization`, frozen as `freeze`, as an owner of
/// it on this device, once the person confirmed it at the system's prompt.
/// Blocks while they are asked: call it off the runtime.
pub(crate) fn sign_unfreeze<R: Runtime>(
    app: &AppHandle<R>,
    organization: &OrgId,
    freeze: u64,
) -> Result<SignedUnfreeze, TeamError> {
    let state = app.state::<TeamState>();
    let _flight = state.take_off(organization)?;
    let device = state.device()?;
    let kept = device.kept(organization.as_str())?;
    let client_id = fresh_client_id().map_err(|error| TeamError::from(Failed::from(error)))?;
    let attested = device
        .client
        .unfreeze(&kept, freeze, &client_id)
        .map_err(|failed| standing(&device, &kept, failed))?;
    Ok(SignedUnfreeze {
        client_id: attested.client_id.as_str().to_owned(),
        command: String::from_utf8(attested.frame).map_err(|_| TeamError::code(NOT_SIGNED))?,
        attestation: serde_json::to_value(&attested.attestation)
            .map_err(|_| TeamError::code(NOT_SIGNED))?,
    })
}

/// Forgets this device's record of `organization`, its keys and what this
/// app held of it, once the hub whose fingerprint is `hub` hosts it no
/// more, when this device founded it there. Any other record stays
/// (`may_delete_here` let none through).
pub(crate) fn forget_founded<R: Runtime>(
    app: &AppHandle<R>,
    organization: &OrgId,
    hub: Option<&str>,
) -> Result<(), TeamError> {
    let state = app.state::<TeamState>();
    let device = state.device()?;
    let kept = device
        .organizations
        .find(organization)
        .map_err(|_| TeamError::code(UNAVAILABLE))?;
    match kept {
        Some(kept) if founded_at(kept.joined(), hub) => {
            device.client.gone(&kept).map_err(TeamError::from)
        }
        Some(_) => Err(TeamError::code(NOT_ALLOWED)),
        None => Ok(()),
    }
}

/// How long a host stays silent before this device may forget what it
/// keeps of the workspace: a host briefly down invites no wipe.
const FORGET_AFTER_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// How lately the host must have been silent too: a silence that began a
/// week ago says nothing of now.
const STILL_SILENT_MS: u64 = 60 * 60 * 1000;

/// Why this device can't manage a workspace any more, which is why it may
/// forget it here: Settings says it beside the offer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(
    tag = "because",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Stranded {
    /// This device founded it at a hub identity this home had before Start
    /// over set it aside.
    HostedElsewhere,
    /// Its host has not answered since `since_ms`, for `FORGET_AFTER_MS` or
    /// longer, and was silent lately too.
    Silent { since_ms: u64 },
}

/// This computer's hub as it says of itself: the identity it runs now, and
/// those Start over set aside in its home. Nothing when it can't say.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HubIdentities {
    pub current: Option<String>,
    pub retired: Vec<String>,
}

/// Why this device may forget its record of `joined` on its own, if it may.
/// Then it can't manage it any more, and the person must never be stuck
/// with it.
///
/// One it founded goes by where: at once only at an identity this home
/// hosted and Start over set aside (`hub.retired`), the proof that this
/// computer hosted it; never on its own otherwise, silent or not. At this
/// hub, Delete is the way out; one founded at another channel's hub, or on
/// another device, is not this computer's to forget. One it joined, once
/// its host has not answered for `FORGET_AFTER_MS` and was silent within
/// `STILL_SILENT_MS`, at a call in this run.
fn stranded(
    joined: &super::record::Joined,
    silence: Silence,
    hub: &HubIdentities,
    now: u64,
) -> Option<Stranded> {
    if joined.founded_here() {
        let founded_at = &joined.host.fingerprint;
        return (hub.current.as_ref() != Some(founded_at) && hub.retired.contains(founded_at))
            .then_some(Stranded::HostedElsewhere);
    }
    let since_ms = silence.since_ms?;
    let latest_ms = silence.latest_ms?;
    (since_ms <= now
        && now - since_ms >= FORGET_AFTER_MS
        && now.saturating_sub(latest_ms) <= STILL_SILENT_MS)
        .then_some(Stranded::Silent { since_ms })
}

/// An organization this device may forget on its own now, and why.
#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Forgettable {
    pub organization: String,
    #[serde(flatten)]
    pub why: Stranded,
}

/// The organizations this device may forget on its own now (`stranded`), in
/// id order.
pub(crate) fn forgettable_here<R: Runtime>(
    app: &AppHandle<R>,
    hub: &HubIdentities,
) -> Result<Vec<Forgettable>, TeamError> {
    forgettable_in(&*app.state::<TeamState>().device()?, hub)
}

/// `forgettable_here` on `device`.
fn forgettable_in(device: &Device, hub: &HubIdentities) -> Result<Vec<Forgettable>, TeamError> {
    let listed = device
        .organizations
        .list()
        .map_err(|_| TeamError::code(UNAVAILABLE))?;
    let now = now_ms();
    let mut forgettable: Vec<Forgettable> = listed
        .into_iter()
        .filter_map(Result::ok)
        .filter_map(|kept| {
            let why = stranded(kept.joined(), device.client.silence(&kept), hub, now)?;
            Some(Forgettable {
                organization: kept.joined().organization.as_str().to_owned(),
                why,
            })
        })
        .collect();
    forgettable.sort_by(|a, b| a.organization.cmp(&b.organization));
    Ok(forgettable)
}

/// Forgets this device's record of `organization`, its keys and what this
/// app held of it, when it may (`stranded`) and the person confirmed it
/// where no page can answer: the system's prompt, or a native dialog that
/// says the workspace may still exist for the others in it. Nothing is
/// sent anywhere. Blocks while they are asked: call it off the runtime.
pub(crate) fn forget_stranded<R: Runtime>(
    app: &AppHandle<R>,
    organization: &OrgId,
    hub: &HubIdentities,
) -> Result<(), TeamError> {
    let state = app.state::<TeamState>();
    let _flight = state.take_off(organization)?;
    let device = state.device()?;
    let kept = device.kept(organization.as_str())?;
    forget_kept(&device, &kept, hub, |class, request| {
        presence::confirm(class, request, &*device.client.native)
    })
}

/// `forget_stranded` for `kept`, with `approve` asking the person.
fn forget_kept(
    device: &Device,
    kept: &Kept,
    hub: &HubIdentities,
    approve: impl FnOnce(Class, &Request<'_>) -> Result<(), PresenceError>,
) -> Result<(), TeamError> {
    let may = || stranded(kept.joined(), device.client.silence(kept), hub, now_ms()).is_some();
    // A host silent for long enough is asked once more first: one that
    // answers now has its silence dropped, and nothing is forgotten; one
    // still silent is so lately.
    let since = device.client.silence(kept).since_ms;
    if !kept.joined().founded_here()
        && since.is_some_and(|since| now_ms().saturating_sub(since) >= FORGET_AFTER_MS)
    {
        device.client.try_host(kept);
    }
    if !may() {
        return Err(TeamError::code(NOT_ALLOWED));
    }
    let joined = kept.joined();
    let class = Class::named(&joined.keystore_class).ok_or(TeamError::code(UNAVAILABLE))?;
    let request = Request {
        organization: &joined.organization,
        workspace: &joined.name,
        action: presence::Action::Forget,
    };
    approve(class, &request).map_err(not_confirmed)?;
    // The host may have answered while the person was asked.
    if !may() {
        return Err(TeamError::code(NOT_ALLOWED));
    }
    device.client.forget(kept).map_err(TeamError::from)
}

/// A hosting request this computer's hub did not do, by why.
const HOSTING_FAILED: &str = "team_hosting_failed";

/// What the window is told when this computer's hub did not do a hosting
/// request, by the hub's code: why, as one word, when the hub said one this
/// app knows; else that it could not be reached.
pub(crate) fn hosting_failed(code: &str) -> TeamError {
    let because = match code {
        "team_route_unavailable" => "route",
        "team_host_full" => "full",
        "phone_hub_home_copied" => "copied",
        "phone_hub_not_hosted" | "phone_hub_identity_absent" => "not_hosted",
        "phone_hub_identity_broken" => "broken",
        "team_storage_failed" | "phone_hub_storage_failed" | "team_organization_unavailable" => {
            "storage"
        }
        // Turned off from elsewhere since the window last heard.
        "team_link_off" | "team_link_not_offered" => "off",
        "team_organization_unknown" => "unknown",
        // A backend from before the operation, or one that reads it otherwise.
        "phone_hub_operation_unknown" | "phone_hub_request_invalid" | "phone_hub_unsupported" => {
            "update"
        }
        _ => return TeamError::code(UNREACHABLE),
    };
    TeamError::hosting(because)
}

/// Sends the change kept unsent to the person's message `message` (its
/// client id) again, as it went: "Try again" on one message. Nothing when
/// nothing is kept for it.
#[tauri::command]
async fn try_again<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
    message: String,
) -> Result<Option<TeamReplied>, TeamError> {
    caller(&webview)?;
    let organization = organization_id(&organization)?;
    let client_id = ClientId::new(message).map_err(|_| TeamError::code(NOT_ALLOWED))?;
    blocking(app, move |state| {
        state.person_does(
            &organization,
            |device, kept| {
                let replied = device
                    .client
                    .try_again(kept, &client_id)
                    .map_err(|failed| standing(device, kept, failed))?;
                Ok(replied.map(|replied| TeamReplied {
                    reply: replied.document,
                    key_use: replied.key_use.into(),
                }))
            },
            Option::is_some,
        )
    })
    .await
}

/// Takes message `seq` of channel `conversation` down, a reply under
/// `thread`'s root, as an owner of `organization`, once the person confirmed
/// it at the system's prompt. The window names the message it shows by
/// `target`; what the prompt says of it is read from what this app checks,
/// never from the window. An owner who gets no answer asks again: the host
/// takes a message down once.
#[tauri::command]
async fn take_down<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
    conversation: String,
    seq: u64,
    thread: Option<u64>,
    target: Target,
) -> Result<TeamReplied, TeamError> {
    caller(&webview)?;
    let organization = organization_id(&organization)?;
    let conversation =
        ResourceId::new(conversation).map_err(|_| TeamError::code(UNKNOWN_CONVERSATION))?;
    blocking(app, move |state| {
        state.person_does(
            &organization,
            |device, kept| {
                let client_id =
                    fresh_client_id().map_err(|error| TeamError::from(Failed::from(error)))?;
                let replied = device
                    .client
                    .take_down(kept, &conversation, seq, thread, &target, &client_id)
                    .map_err(|failed| standing(device, kept, failed))?;
                Ok(TeamReplied {
                    reply: replied.document,
                    key_use: replied.key_use.into(),
                })
            },
            |_| true,
        )
    })
    .await
}

/// Resets this app's memory of `organization`, while it does not hold, once
/// the person confirmed it: at the system's prompt where the device can ask,
/// and in the window alone where it cannot.
#[tauri::command]
async fn reset_memory<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
) -> Result<(), TeamError> {
    caller(&webview)?;
    let organization = organization_id(&organization)?;
    blocking(app, move |state| {
        let _flight = state.take_off(&organization)?;
        let device = state.device()?;
        let kept = device.kept(organization.as_str())?;
        reset(&device, &kept, |class, request| {
            presence::confirm(class, request, &*device.client.native)
        })
    })
    .await
}

/// Why the person did not confirm at the system's prompt, as `because` says
/// it.
fn unconfirmed(error: PresenceError) -> &'static str {
    match error {
        PresenceError::Cancelled => "cancelled",
        PresenceError::Failed => "failed",
        PresenceError::Busy => "busy",
        PresenceError::Unnamed => "unnamed",
        PresenceError::Unavailable | PresenceError::Unbound => "unavailable",
    }
}

/// The reset of a memory that does not hold, asked about with `approve`.
///
/// A reset gives up what the memory kept against a host going back, and a
/// program that changed its files could drive a window to finish the job: so
/// the person is asked where no page can answer for them, by the system
/// where the device can ask (os_bound), and in a native dialog with the same
/// words where it can't (os_unbound). Nobody is asked while the memory
/// holds. Afterwards the log is read again.
fn reset(
    device: &Device,
    kept: &Kept,
    approve: impl FnOnce(Class, &Request<'_>) -> Result<(), PresenceError>,
) -> Result<(), TeamError> {
    if device.client.memory_holds(kept).map_err(TeamError::from)? {
        return Err(TeamError::code(MEMORY_HOLDS));
    }
    let joined = kept.joined();
    let Some(class) = Class::named(&joined.keystore_class) else {
        return Err(TeamError::code(UNAVAILABLE));
    };
    // A record kept before its name was gives none: the prompt names the
    // organization's id instead.
    let request = Request {
        organization: &joined.organization,
        workspace: &joined.name,
        action: presence::Action::ResetMemory,
    };
    approve(class, &request).map_err(not_confirmed)?;
    device
        .client
        .reset_memory(kept)
        .map_err(|failed| standing(device, kept, failed))?;
    // Learned again from the log on: one that cannot be read now is read
    // with the next page.
    match device.client.follow(kept) {
        Ok(Reading::Removed) => Err(TeamError::code(REMOVED)),
        _ => Ok(()),
    }
}

/// Sends every change not sent yet again, as it went: "Try all again". Not
/// those in the conversations `except`, where the window lets the person
/// write nothing before they said so.
#[tauri::command]
async fn try_all_again<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
    except: Vec<ResourceId>,
) -> Result<TeamAgain, TeamError> {
    caller(&webview)?;
    let organization = organization_id(&organization)?;
    blocking(app, move |state| {
        state.person_does(
            &organization,
            |device, kept| {
                let again = device
                    .client
                    .send_all_again(kept, &except)
                    .map_err(|failed| standing(device, kept, failed))?;
                Ok(TeamAgain {
                    answered: again.answered,
                    refused: again
                        .refused
                        .into_iter()
                        .map(|(message, document)| TeamRefusedAgain {
                            message,
                            refused: Failed::from(ClientError::Refused(document)).into(),
                        })
                        .collect(),
                    unsent: again.unsent,
                })
            },
            |again| again.answered > 0,
        )
    })
    .await
}

/// A kept change as a window is told of it: what the person wrote, and
/// nothing of how it was signed.
pub(super) fn shown_unsent(unsent: Unsent) -> Option<TeamUnsent> {
    let shown = |conversation, change, seq, thread, body| TeamUnsent {
        conversation,
        change,
        message: unsent.message.clone(),
        seq,
        thread,
        body,
        mentions: Vec::new(),
        revision: unsent.revision,
    };
    Some(match command_of(&unsent.attested)? {
        Command::Post {
            conversation,
            thread,
            body,
            mentions,
            ..
        } => TeamUnsent {
            mentions,
            ..shown(conversation, "post", None, thread, Some(body))
        },
        Command::Edit {
            conversation,
            seq,
            body,
            ..
        } => shown(conversation, "edit", Some(seq), None, Some(body)),
        Command::Delete {
            conversation, seq, ..
        } => shown(conversation, "delete", Some(seq), None, None),
        _ => return None,
    })
}

/// Signs what the person writes, over what the host shows now, and sends
/// the command. Only an edit or a deletion is looked for in a `thread`.
fn send(
    device: &Device,
    kept: &Kept,
    command: Command,
    thread: Option<u64>,
    target: Option<&Target>,
    now_ms: u64,
) -> Result<TeamReplied, TeamError> {
    // An edit or a deletion names the message the window shows, and a reply
    // names the root it answers; nothing else names one. Only an edit or a
    // deletion is looked for in a thread.
    let changes = matches!(command, Command::Edit { .. } | Command::Delete { .. });
    let replies = matches!(
        command,
        Command::Post {
            thread: Some(_),
            ..
        }
    );
    if thread.is_some() && !changes || target.is_some() != (changes || replies) {
        return Err(TeamError::code(NOT_ALLOWED));
    }
    // Kept until the host answers it, and sent again as it went.
    let (replied, said) = device
        .client
        .send_change(kept, command, thread, target, now_ms)
        .map_err(|failed| standing(device, kept, failed))?;
    Ok(TeamReplied {
        reply: replied.document,
        key_use: most_telling(replied.key_use, said).into(),
    })
}

/// What a window reads of an organization: only what [`person_reads`]
/// allows, and each message checked before it is shown.
#[tauri::command]
async fn query<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
    query: Value,
) -> Result<TeamRead, TeamError> {
    caller(&webview)?;
    let query = read_query(query)?;
    let organization = organization_id(&organization)?;
    if !person_reads(&query) || !only_here(&query, &organization) {
        return Err(TeamError::code(NOT_ALLOWED));
    }
    blocking(app, move |state| {
        let _flight = state.take_off(&organization)?;
        let device = state.device()?;
        let kept = device.kept(organization.as_str())?;
        let client = &device.client;
        let failed = |failed| standing(&device, &kept, failed);
        let (read, key_use) = match query {
            Query::Conversations { after, limit } => {
                let read = client.conversations(&kept, after, limit).map_err(failed)?;
                let ConversationsRead {
                    items,
                    next,
                    dropped,
                    conflicting,
                    unchecked,
                    unasked,
                } = read.document;
                let items = items.into_iter().map(named).collect();
                let conflicting: Vec<ShownConflict> =
                    conflicting.into_iter().map(Into::into).collect();
                state.tell_conflicts(&organization, &conflicting);
                let shown = ShownAnswer::Conversations {
                    items,
                    next,
                    dropped,
                    conflicting,
                    unchecked,
                    unasked,
                };
                (shown, read.key_use)
            }
            Query::Timeline {
                conversation,
                range,
                limit,
            } => {
                let read = client
                    .timeline(&kept, &conversation, range, limit)
                    .map_err(failed)?;
                (ShownAnswer::Messages(read.document.into()), read.key_use)
            }
            Query::Thread {
                conversation,
                root,
                range,
                limit,
            } => {
                let read = client
                    .thread(&kept, &conversation, root, range, limit)
                    .map_err(failed)?;
                (ShownAnswer::Messages(read.document.into()), read.key_use)
            }
            Query::Messages {
                conversation,
                range,
                limit,
            } => {
                let read = client
                    .all_messages(&kept, &conversation, range, limit)
                    .map_err(failed)?;
                (ShownAnswer::Messages(read.document.into()), read.key_use)
            }
            Query::Granted { resource } => {
                let read = client.granted(&kept, resource).map_err(failed)?;
                (ShownAnswer::Granted(read.document), read.key_use)
            }
            Query::ChannelMembers {
                conversation,
                after,
                limit,
            } => {
                let read = client
                    .channel_members(&kept, &conversation, after, limit)
                    .map_err(failed)?;
                (ShownAnswer::ChannelMembers(read.document), read.key_use)
            }
            _ => return Err(TeamError::code(NOT_ALLOWED)),
        };
        state.give_back_if_due(&device, &kept);
        Ok(TeamRead {
            read,
            key_use: key_use.into(),
        })
    })
    .await
}

/// The person was told of the uses of the key somewhere else, up to the
/// `noticed` count they were shown.
#[tauri::command]
async fn told<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
    through: u64,
) -> Result<(), TeamError> {
    caller(&webview)?;
    blocking(app, move |state| {
        let device = state.device()?;
        let kept = device.kept(&organization)?;
        device
            .client
            .told(&kept, through)
            .map_err(|_| TeamError::code(UNAVAILABLE))
    })
    .await
}

/// Tells the calling window the news of an organization's watch until it
/// asks no more, loads again or closes, or the host ends the watch. There
/// is one watch per organization: a window that asks while another watches
/// is told the same news from then on.
#[tauri::command]
async fn watch<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
    generation: u64,
    on_news: Channel<TeamWatchNews>,
) -> Result<u64, TeamError> {
    let page = caller(&webview)?;
    let organization_id = organization_id(&organization)?;
    let organization = organization_id.as_str().to_owned();
    // Held before anything waits, so that a page that loads again or closes
    // meanwhile ends it, and only for the page that is there now.
    // The page's generation is asked of another thread and waited for: off
    // the async runtime.
    let (token, shared) = tauri::async_runtime::spawn_blocking({
        let app = app.clone();
        let organization_id = organization_id.clone();
        let page = page.clone();
        move || {
            app.state::<TeamState>().subscribe_page(
                &organization_id,
                &page,
                generation,
                on_news,
                Instant::now(),
                page_generation,
            )
        }
    })
    .await
    .map_err(|_| TeamError::code(UNAVAILABLE))??;
    let Some(shared) = shared else {
        return Ok(token);
    };
    let found = blocking(app.clone(), {
        let organization = organization.clone();
        move |state| {
            let device = state.device()?;
            let kept = device.kept(&organization)?;
            state.in_again(&organization);
            Ok((device, kept))
        }
    })
    .await;
    let (device, kept) = match found {
        Ok(found) => found,
        Err(error) => {
            shared.tell(&TeamWatchNews::Ended {
                code: error.code,
                refusal: None,
            });
            app.state::<TeamState>().ended(&organization, &shared);
            return Err(error);
        }
    };
    let started = std::thread::Builder::new()
        .name("team-watch".into())
        .spawn({
            let (app, organization, shared) =
                (app.clone(), organization.clone(), Arc::clone(&shared));
            move || {
                let state = app.state::<TeamState>();
                // The watch's thread holds a place in flight until it ends,
                // also after it was stopped.
                let Ok(_flight) = state.take_off(&organization_id) else {
                    shared.tell(&TeamWatchNews::Ended {
                        code: BUSY,
                        refusal: None,
                    });
                    state.ended(&organization, &shared);
                    return;
                };
                // The log first: what this app has seen grows with an honest
                // host too, and a device whose person is gone does not watch.
                if removed(&device, &kept) {
                    shared.tell(&TeamWatchNews::Ended {
                        code: REMOVED,
                        refusal: None,
                    });
                    state.ended(&organization, &shared);
                    return;
                }
                let mut gone = false;
                let mut owed = false;
                let end = device.client.watch(&kept, &shared.stop, &mut |news| {
                    // What the watcher may see reaches a window once its
                    // messages are checked against the membership log the
                    // device follows.
                    let told = match news {
                        WatchNews::KeyUse(key_use) => vec![TeamWatchNews::KeyUse {
                            key_use: key_use.into(),
                        }],
                        WatchNews::Silent => vec![TeamWatchNews::Silent],
                        WatchNews::Watched(page) => {
                            let shown =
                                show_page(&device.client, &kept, page, &shared.stop, &mut owed);
                            state.give_back_if_due(&device, &kept);
                            match shown {
                                PageShown::News(news) => news,
                                PageShown::Removed => {
                                    gone = true;
                                    shared.stop.stop();
                                    return;
                                }
                            }
                        }
                    };
                    for told in &told {
                        if !shared.tell(told) {
                            shared.stop.stop();
                            return;
                        }
                    }
                });
                let mut revoked_proof = match &end {
                    WatchEnd::Refused(document) => {
                        revocation(&Failed::from(ClientError::Refused(document.clone())))
                            .map(|(proof, _)| proof)
                    }
                    _ => None,
                };
                let mut ended = if gone {
                    TeamWatchNews::Ended {
                        code: REMOVED,
                        refusal: None,
                    }
                } else {
                    TeamWatchNews::from(end)
                };
                if let Some(proof) = revoked_proof.take() {
                    {
                        let code = match device.client.follow_after(&kept, Some(proof)) {
                            Ok(Reading::Removed) => Some(REMOVED),
                            Ok(Reading::Conflict { .. }) => Some(CONFLICT),
                            // Another reading found the removal first and
                            // dropped the record (K2's review of #1773); or
                            // this process left it.
                            Err(Failed {
                                error: ClientError::Record(RecordError::Missing),
                                ..
                            }) => Some(state.gone_word(organization_id.as_str())),
                            _ => None,
                        };
                        if let Some(code) = code {
                            ended = TeamWatchNews::Ended {
                                code,
                                refusal: None,
                            };
                        }
                    }
                }
                shared.tell(&ended);
                state.ended(&organization, &shared);
            }
        });
    if started.is_err() {
        app.state::<TeamState>().ended(&organization, &shared);
        return Err(TeamError::code(UNAVAILABLE));
    }
    Ok(token)
}

/// The calling window asks no more for an organization's news. A watch no
/// window wants ends.
#[tauri::command]
async fn watch_stop<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
    token: u64,
) -> Result<(), TeamError> {
    let page = caller(&webview)?;
    if let Ok(organization) = OrgId::new(organization) {
        app.state::<TeamState>()
            .unsubscribe(&page, organization.as_str(), token);
    }
    Ok(())
}

/// A page ended on its own: its web content process stopped. Its watches
/// end as when it loads again.
pub(crate) fn end_page<R: Runtime>(app: &AppHandle<R>, page: &str) {
    if let Some(state) = app.try_state::<TeamState>() {
        state.stop_page(page);
    }
}

/// What the host says of an organization: its name, this device's standing
/// there, its log's newest entry and the features it speaks. All of it is
/// the host's word.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamHello {
    pub name: String,
    /// `active` or `pending`, as the host says. That the device's person is
    /// gone is never the host's word: only the log says so, and then the
    /// window is told `team_removed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub standing: Option<Standing>,
    pub log: u64,
    /// The features of the contract the host says it speaks. Any other name
    /// is left out.
    pub features: Vec<String>,
}

impl TeamHello {
    /// What a window is shown of `hello`, when it is about this device in
    /// this organization.
    fn shown(hello: dure_team::host::Hello, kept: &Kept) -> Result<Self, TeamError> {
        let joined = kept.joined();
        let ours = hello.organization.id == joined.organization
            && hello.you.principal == joined.principal
            && hello.you.device == joined.device;
        let name = hello.organization.name;
        let readable = !name.is_empty()
            && name.len() <= dure_team::conversation::MAX_NAME_BYTES
            && !name.chars().any(char::is_control);
        if !ours || !readable {
            return Err(TeamError::code(HOST_ERROR));
        }
        Ok(Self {
            name,
            standing: matches!(hello.you.standing, Standing::Active | Standing::Pending)
                .then_some(hello.you.standing),
            log: hello.log,
            features: hello
                .features
                .into_iter()
                .filter(|feature| dure_team::host::FEATURES.contains(&feature.as_ref()))
                .map(String::from)
                .collect(),
        })
    }
}

#[tauri::command]
async fn hello<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
) -> Result<TeamHello, TeamError> {
    caller(&webview)?;
    let organization = organization_id(&organization)?;
    blocking(app, move |state| {
        let _flight = state.take_off(&organization)?;
        let device = state.device()?;
        let kept = device.kept(organization.as_str())?;
        let hello = device
            .client
            .hello(&kept)
            .map_err(|failed| standing(&device, &kept, failed))?
            .document;
        TeamHello::shown(hello, &kept)
    })
    .await
}

/// After a refusal that says this device's person is gone, the log it
/// follows decides (D0 11): only when it says so are the keys and the
/// record dropped, and the window told. Otherwise it is told the refusal.
fn standing(device: &Device, kept: &Kept, failed: Failed) -> TeamError {
    let Some((proof, _)) = revocation(&failed) else {
        return failed.into();
    };
    match device.client.follow_after(kept, Some(proof)) {
        Ok(Reading::Removed) => TeamError::code(REMOVED),
        Ok(Reading::Conflict { .. }) => TeamError::code(CONFLICT),
        _ => failed.into(),
    }
}

fn removed(device: &Device, kept: &Kept) -> bool {
    matches!(device.client.follow(kept), Ok(Reading::Removed))
}

/// The features a command relies on (D0 10), for the commands a person
/// gives in the Channels view, and `None` for every other.
fn person_requires(command: &Command) -> Option<Vec<&'static str>> {
    let persons = match command {
        // What the person writes the app signs itself, from its own bytes:
        // a signature a window sends is never one.
        Command::Post {
            signed: Some(_), ..
        }
        | Command::Edit {
            signed: Some(_), ..
        }
        | Command::Delete {
            signed: Some(_), ..
        } => false,
        Command::CreateChannel { .. }
        | Command::OpenDm { .. }
        | Command::Join { .. }
        | Command::Leave { .. }
        | Command::AddMember { .. }
        | Command::Edit { .. }
        | Command::Delete { .. }
        | Command::React { .. }
        | Command::MarkRead { .. } => true,
        // A file's bytes reach the host through an adapter of their own.
        Command::Post { attachments, .. } => attachments.is_empty(),
        // The membership and the organization's own: signed at the
        // system's presence prompt from the sealed record (K3's approve),
        // never as a document a window sends.
        Command::Seal { .. }
        | Command::Unfreeze { .. }
        | Command::Invite { .. }
        | Command::CancelInvite { .. }
        | Command::AnswerJoin { .. }
        | Command::RevealJoin { .. }
        | Command::ConfirmMember { .. }
        | Command::RefuseJoin { .. }
        | Command::RemoveMember { .. }
        | Command::LeaveOrganization { .. }
        | Command::ExtendLog { .. }
        | Command::KeepSuperseded { .. }
        // A person's own settings, once a host serves notifications (D0 10).
        | Command::SetNotifications { .. }
        | Command::MutePerson { .. }
        | Command::FollowThread { .. }
        // What the person decided for a project: only their own
        // workspace keeps it, through its backend (#2846).
        | Command::KeepDecision { .. }
        | Command::RemoveDecision { .. }
        | Command::Quote { .. }
        // An agent's backend's, the host's adapter's, a moderator's and an
        // owner's: never what a window sends for its person.
        | Command::RegisterAgent { .. }
        | Command::SetManagers { .. }
        | Command::SeatAgent { .. }
        | Command::UnseatAgent { .. }
        | Command::Upload { .. }
        | Command::Settle { .. }
        | Command::SetAsk { .. }
        | Command::Moderate { .. }
        | Command::SetLimit { .. }
        | Command::SetRetention { .. }
        | Command::Unsupported => false,
    };
    persons.then(|| command.requires())
}

/// The generation of the page a window has now, from the app's one page
/// registry. Only the Unix app keeps one; elsewhere no page is known, and
/// the plugin is not registered there.
#[cfg(unix)]
fn page_generation(page: &str) -> Option<u64> {
    dure_agent_transcripts::follow::page_generation(page).ok()
}

#[cfg(not(unix))]
fn page_generation(_page: &str) -> Option<u64> {
    None
}

/// The backend said whether team chat is on for this computer. Turned off,
/// every watch ends and nothing here reaches a host any more; a call under
/// way ends within its own deadline. Turned on, what waited for a host goes
/// on: joins, and leaves that had no answer. Said again, it changes nothing.
pub(crate) fn turned<R: Runtime>(app: &AppHandle<R>, on: bool) {
    let Some(state) = app.try_state::<TeamState>() else {
        return;
    };
    if !state.switch.turn(on) {
        return;
    }
    if !on {
        state.stop_all();
        // A wait for the next look at a join ends, and finds it off.
        state.joins.wake();
        return;
    }
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("team-on".into())
        .spawn(move || {
            let Ok(device) = app.state::<TeamState>().device() else {
                return;
            };
            // Joins that waited when the app last ran, or it was turned off.
            if device
                .organizations
                .joinings()
                .is_ok_and(|joins| !joins.is_empty())
            {
                joiner_commands::run_joins(&app);
            }
            // A leave the host took, or did not answer, before a stop is
            // finished, or sent again as it went.
            device.client.settle_leaves();
        });
}

/// The plugin, with its state and the end of a window's watches, over the
/// records in the app's home.
pub(crate) fn plugin<R: Runtime>() -> TauriPlugin<R> {
    plugin_in(Root::App)
}

/// The plugin, with its records under `root`. As it is set up, it finishes
/// what a drop cut short left there, on a thread of its own.
fn plugin_in<R: Runtime>(root: Root) -> TauriPlugin<R> {
    Builder::new(NAME)
        .invoke_handler(tauri::generate_handler![
            workspaces,
            query,
            command,
            unsent,
            try_all_again,
            try_again,
            reset_memory,
            take_down,
            people,
            told,
            watch,
            watch_stop,
            hello,
            join_commands::invite,
            join_commands::invites,
            join_commands::cancel_invite,
            join_commands::waiting,
            join_commands::admit,
            join_commands::refuse,
            joiner_commands::read_link,
            joiner_commands::join,
            joiner_commands::joins,
            joiner_commands::confirm_match,
            joiner_commands::cancel_join,
            joiner_commands::dismiss_join,
            membership_commands::remove_member,
            membership_commands::leave,
            membership_commands::sign_again
        ])
        .setup(move |app, _api| {
            let dialogs = app.clone();
            let native: presence::Native =
                Arc::new(move |asked: &presence::NativeConfirm| native_confirm(&dialogs, asked));
            app.manage(TeamState::new(root, native));
            // What a drop cut short left goes now, off the launch's way.
            // What waits for a host goes on once team chat is known to be on
            // ([`turned`]).
            let app = app.clone();
            let _ = std::thread::Builder::new()
                .name("team-tidy".into())
                .spawn(move || {
                    if let Ok(device) = app.state::<TeamState>().device() {
                        let _ = device.organizations.tidy_at_start();
                    }
                });
            Ok(())
        })
        .on_page_load(|webview, payload| {
            if payload.event() == PageLoadEvent::Started {
                webview.state::<TeamState>().stop_page(webview.label());
            }
        })
        .on_event(|app, event| match event {
            RunEvent::WindowEvent {
                label,
                event: WindowEvent::Destroyed,
                ..
            } => app.state::<TeamState>().stop_page(label),
            // Only at the end: a quit that a window's close barrier holds
            // back keeps that window, and its watches.
            RunEvent::Exit => app.state::<TeamState>().stop_all(),
            _ => {}
        })
        .build()
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
