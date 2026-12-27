//! This device's calls to the host of an organization it belongs to
//! (contract D0, section 9): a question and a change.
//!
//! Every call opens a TLS session of its own through the relay and proves
//! the device with a `dk1` credential signed over that session's exported
//! value, so a credential seen once opens nothing else. Before each hello
//! goes out, the device's count of its own hellos is saved in its sealed
//! record (3.2). The host's count in its `open` frame then tells the app
//! whether its key was used somewhere else.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use base64::Engine as _;
use dure_hub_client::team::{CommandCall, QueryCall, TeamClocks, TeamHost, Watch, WatchFrame};
use dure_hub_client::{HubAddress, HubClientError, HubPin};
use dure_hub_protocol::relay::RelayUnavailable;
use dure_hub_protocol::team::{SessionValue, MAX_TEAM_REQUEST_BYTES, MAX_TEAM_SMALL_BYTES};
use dure_team::frame::{FromHost, ToHost};
use dure_team::host::{Command, Query, Reply};
use dure_team::id::{ClientId, OrgId};
use dure_team::identity::{Credential, HostFingerprint, KeyUses, Opener, SentHello, Session, Use};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::command::{Attested, Sender};
use super::keys::{KeysError, OrganizationKeys};
use super::management::{Management, NotManaged, SealedState, Workspace};
use super::membership::Followed;
use super::record::{Host, Joined, Kept, Organizations, Progress, RecordError};
use super::switch::{Switch, Switched};
use super::{lock, now_ms};

/// Signs the hello of one call over the session's exported value. The hub
/// client calls it last, just before the hello goes out.
pub(super) type Signer<'a> = Box<dyn FnOnce(&SessionValue) -> Result<String, String> + 'a>;

/// How far one session came.
pub(super) struct Called<E = Vec<u8>> {
    /// The host's `open` frame, once the session came that far.
    pub(super) opened: Option<Vec<u8>>,
    /// The frame that ended the exchange (for a watch, the stream that goes
    /// on), or why there is none.
    pub(super) ended: Result<E, HubClientError>,
}

/// An open watch, frame by frame. Frames of a kind this client does not
/// know are passed over already.
pub(super) trait Watching: Send {
    fn next_frame(&mut self) -> Result<WatchFrame, HubClientError>;

    /// Ends the stream from another thread: the waiting `next_frame`
    /// returns a lost connection.
    fn closer(&self) -> Option<Box<dyn FnOnce() + Send>>;
}

/// The calls of a device, as frames of bytes: the hub client's in the app,
/// and a host of a test's own in the tests.
pub(super) trait Calls: Send + Sync {
    fn query(&self, host: &TeamHost, sign: Signer<'_>, query: &[u8]) -> Called;

    fn command(
        &self,
        host: &TeamHost,
        client_id: &str,
        sign: Signer<'_>,
        command: &[u8],
        attestation: &[u8],
    ) -> Called;

    fn watch(&self, host: &TeamHost, sign: Signer<'_>, watch: &[u8]) -> Called<Box<dyn Watching>>;
}

/// The calls, through the relay to the host.
struct Hub;

impl Calls for Hub {
    fn query(&self, host: &TeamHost, sign: Signer<'_>, query: &[u8]) -> Called {
        match QueryCall::open(host, sign) {
            Ok(call) => Called {
                opened: Some(call.opened().to_vec()),
                ended: call.ask(query),
            },
            Err(error) => Called {
                opened: None,
                ended: Err(error),
            },
        }
    }

    fn command(
        &self,
        host: &TeamHost,
        client_id: &str,
        sign: Signer<'_>,
        command: &[u8],
        attestation: &[u8],
    ) -> Called {
        match CommandCall::open(host, client_id, sign) {
            Ok(call) => Called {
                opened: Some(call.opened().to_vec()),
                ended: call.send(command, attestation),
            },
            Err(error) => Called {
                opened: None,
                ended: Err(error),
            },
        }
    }

    fn watch(&self, host: &TeamHost, sign: Signer<'_>, watch: &[u8]) -> Called<Box<dyn Watching>> {
        match Watch::open(host, watch, sign) {
            Ok(watch) => Called {
                opened: Some(watch.opened().to_vec()),
                ended: Ok(Box::new(watch)),
            },
            Err(error) => Called {
                opened: None,
                ended: Err(error),
            },
        }
    }
}

impl Watching for Watch {
    fn next_frame(&mut self) -> Result<WatchFrame, HubClientError> {
        Watch::next_frame(self)
    }

    fn closer(&self) -> Option<Box<dyn FnOnce() + Send>> {
        let closer = Watch::closer(self).ok()?;
        Some(Box::new(move || {
            closer.close();
        }))
    }
}

/// What a call brought back, and what the host's count said about this
/// device's key.
#[derive(Debug, Eq, PartialEq)]
pub struct Answered<T> {
    pub document: T,
    pub key_use: Use,
}

/// A call that brought nothing back.
///
/// The host may have opened the session and said its count before the call
/// failed. What the count said about the key is here too: it is said once,
/// and a connection cut right after the `open` frame must not hide it.
#[derive(Debug, PartialEq)]
pub struct Failed {
    pub error: ClientError,
    pub key_use: Option<Use>,
}

impl fmt::Display for Failed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(formatter)
    }
}

impl std::error::Error for Failed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

impl From<ClientError> for Failed {
    fn from(error: ClientError) -> Self {
        Self {
            error,
            key_use: None,
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum ClientError {
    /// The record could not be read or written, or failed its check.
    Record(RecordError),
    Keys(KeysError),
    /// The device's key could not sign.
    NotSigned,
    /// What a command names is not there as the host shows it and this app
    /// checks it, or is not the person's own: this device does not sign it.
    Unsignable,
    /// A change that needs this person's approval was not made.
    Management(NotManaged),
    /// The record names no host a call can reach.
    Host,
    /// A frame this device would write is over its bound. Nothing was sent.
    TooLarge,
    /// The host wrote a frame that does not belong where it came.
    Frame,
    /// The host refused, and said why in this document.
    Refused(Value),
    /// The host was not reached, or the call ended without its last frame.
    Hub(HubClientError),
    /// A conversation the host did not list to this app: the app does not
    /// look for one, and the window lists the conversations first.
    UnknownConversation,
    /// The log this device follows shows its person removed: the
    /// organization's keys and record are gone (D0 11).
    Removed,
    /// A change to a message went out and no answer came, for the reason
    /// given: it is kept, and sent again as it is (`pending.rs`).
    NotSent(Box<ClientError>),
    /// As many changes as are kept unsent: no other is signed until the host
    /// answers some.
    TooManyUnsent(usize),
    /// A post's client id names a message this app already holds.
    ClientIdUsed,
    /// An earlier change to the message is not sent yet, for the reason
    /// given: this one was not made.
    EarlierNotSent(Box<ClientError>),
    /// The changes kept unsent do not hold: no change to a message is
    /// signed, since one of them may be kept there.
    UnsentBroken,
    /// This app's memory holds: there is nothing to reset.
    MemoryHolds,
}

impl fmt::Display for ClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Record(error) => error.fmt(formatter),
            Self::Keys(error) => error.fmt(formatter),
            Self::NotSigned => formatter.write_str("the device's key could not sign"),
            Self::Unsignable => formatter.write_str("this device does not sign that"),
            Self::Management(error) => error.fmt(formatter),
            Self::Host => formatter.write_str("the workspace's host cannot be reached as kept"),
            Self::TooLarge => formatter.write_str("the request is too large to send"),
            Self::Frame => formatter.write_str("the host wrote something else"),
            Self::Refused(_) => formatter.write_str("the host refused"),
            Self::Hub(error) => formatter.write_str(error.code()),
            Self::Removed => formatter.write_str("this device is no longer in the workspace"),
            Self::UnknownConversation => {
                formatter.write_str("a conversation this app was not listed")
            }
            Self::NotSent(error) => write!(formatter, "not sent yet: {error}"),
            Self::TooManyUnsent(count) => write!(formatter, "{count} changes are not sent yet"),
            Self::ClientIdUsed => formatter.write_str("that client id names another message"),
            Self::EarlierNotSent(error) => {
                write!(formatter, "an earlier change is not sent yet: {error}")
            }
            Self::UnsentBroken => formatter.write_str("the changes not yet sent do not hold"),
            Self::MemoryHolds => formatter.write_str("this app's memory holds"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<RecordError> for ClientError {
    fn from(error: RecordError) -> Self {
        Self::Record(error)
    }
}

impl From<NotManaged> for ClientError {
    fn from(error: NotManaged) -> Self {
        Self::Management(error)
    }
}

impl From<KeysError> for ClientError {
    fn from(error: KeysError) -> Self {
        Self::Keys(error)
    }
}

/// What the app knows of one record's key while it runs. The record keeps
/// it while the app does not.
#[derive(Clone, Copy)]
struct Count {
    uses: KeyUses,
    /// Uses somewhere else noticed so far, saved or about to be.
    noticed: u64,
}

impl Count {
    fn of(progress: &Progress) -> Self {
        Self {
            uses: progress.uses,
            noticed: progress.noticed,
        }
    }

    fn save(self, progress: &mut Progress) {
        progress.uses = self.uses;
        progress.noticed = progress.noticed.max(self.noticed);
    }
}

/// Each record's count while the app runs, by record id.
type Counts = HashMap<String, Count>;

/// What the app holds of one directory of records while it runs. Every
/// client over one directory shares it: two that kept their own counts would
/// each take the other's hellos for someone else's, and two that followed a
/// log each would save less than the other had seen.
#[derive(Default)]
pub(super) struct Home {
    counts: Mutex<Counts>,
    /// The membership log the app follows for each record, by record id.
    pub(super) logs: Mutex<HashMap<String, Arc<Mutex<Followed>>>>,
    /// The conversations the hosts listed, for each record.
    pub(super) conversations: Mutex<super::reading::Conversations>,
    /// What the app remembers of the messages it verified, for each record.
    pub(super) held: Mutex<super::held::Memories>,
    /// The changes sent and not yet answered, for each record.
    pub(super) pending: Mutex<super::pending::Pendings>,
    /// The messages a change is being made to now, by record id and the
    /// message's client id: one change at a time to each.
    pub(super) changing: Mutex<super::pending::Changing>,
    /// What this run knows of each record's host being silent, by record
    /// id. Also what keeps the writing of a silence one at a time.
    pub(super) silence: Mutex<HashMap<String, Silence>>,
}

/// Whether a record's host has been silent.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Silence {
    /// Since when, in ms, as the record keeps it.
    pub since_ms: Option<u64>,
    /// When, in ms, it was last silent at a call in this run: none until a
    /// call since the app started heard it silent, and again at an answer.
    pub latest_ms: Option<u64>,
}

/// How long a try of the host before it is forgotten here waits for its
/// answer once it took the hello.
const TRY_HOST: std::time::Duration = std::time::Duration::from_secs(10);

/// What one call says of a record's host: it answered, in any way, a
/// refusal too; it is silent; or nothing either way.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Heard {
    Answered,
    Silent,
    Nothing,
}

impl Heard {
    /// A call that ended with `error`. Silent only where the way to the host
    /// was there and the host itself did not answer: the pinned hub closed
    /// without a word, something else answers in its place, or the relay
    /// says its computer is offline. This device's own network, a relay that
    /// is busy or slow, and a connection lost midway say nothing of the host.
    pub(super) fn of(error: &HubClientError) -> Self {
        match error {
            HubClientError::Silent
            | HubClientError::NotThisHub(_)
            | HubClientError::Relay(RelayUnavailable::Offline) => Self::Silent,
            HubClientError::Refused(_) => Self::Answered,
            _ => Self::Nothing,
        }
    }
}

static HOMES: OnceLock<Mutex<HashMap<PathBuf, Arc<Home>>>> = OnceLock::new();

fn home_of(directory: &Path) -> Arc<Home> {
    let mut all = HOMES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    Arc::clone(all.entry(directory.to_path_buf()).or_default())
}

/// As if the app had quit: the next client reads everything from the
/// records.
#[cfg(test)]
pub(super) fn quit(organizations: &Organizations) {
    if let Some(all) = HOMES.get() {
        all.lock().unwrap().remove(organizations.directory());
    }
}

/// This device's side of every organization it belongs to.
pub struct DeviceClient {
    pub(super) organizations: Organizations,
    calls: Box<dyn Calls>,
    pub(super) home: Arc<Home>,
    /// What asks the person in a native dialog where the system can't.
    /// Unset, nobody can confirm there, and nothing that needs it is done.
    pub(super) native: super::presence::Native,
}

impl DeviceClient {
    /// A client that always reaches its hosts.
    #[cfg(test)]
    pub fn new(organizations: Organizations) -> Self {
        Self::with_calls(organizations, Box::new(Hub))
    }

    /// The client of an app whose person turns team chat on and off.
    pub(super) fn switched(organizations: Organizations, switch: Switch) -> Self {
        Self::with_calls(organizations, Box::new(Switched::new(Hub, switch)))
    }

    pub(super) fn with_calls(organizations: Organizations, calls: Box<dyn Calls>) -> Self {
        let home = home_of(organizations.directory());
        Self {
            organizations,
            calls,
            home,
            native: Arc::new(|_| false),
        }
    }

    /// The client, asking through `native` where the system can't ask.
    pub(super) fn with_native(mut self, native: super::presence::Native) -> Self {
        self.native = native;
        self
    }

    /// Asks the host one question. `requires` names the features it relies
    /// on. The answer is read as `A`.
    pub fn query<A: DeserializeOwned>(
        &self,
        kept: &Kept,
        requires: &[&str],
        query: &Query,
    ) -> Result<Answered<A>, Failed> {
        let frame = written(
            &ToHost::Query {
                requires: names(requires),
                document: query,
            },
            MAX_TEAM_REQUEST_BYTES,
        )?;
        self.call(
            kept,
            |calls, host, sign| calls.query(host, sign, &frame),
            |answer| match answer {
                FromHost::Answer { document } => Some(document),
                _ => None,
            },
        )
    }

    /// Makes one change. The device attests to it before the call opens.
    /// A change whose call ended without a reply may have happened: send it
    /// again only with the same `client_id` and the same command.
    pub fn command(
        &self,
        kept: &Kept,
        requires: &[&str],
        command: &Command,
        client_id: &ClientId,
    ) -> Result<Answered<Reply>, Failed> {
        let attested = self.attest(kept, requires, command, client_id)?;
        self.send_attested(kept, &attested)
    }

    /// Frames and attests `command` as this device's, without the person's
    /// approval: to be sent, and sent again as it is.
    pub(super) fn attest(
        &self,
        kept: &Kept,
        requires: &[&str],
        command: &Command,
        client_id: &ClientId,
    ) -> Result<Attested, Failed> {
        let keys = self.organizations.keys(kept).map_err(ClientError::from)?;
        Ok(sender(kept.joined(), &keys).attest(requires, command, client_id, None)?)
    }

    /// Asks this person to approve one change at the system's prompt, and
    /// signs it. The app's own log decides first whether it may be made.
    ///
    /// `state` comes only from [`DeviceClient::with_sealed_state`], and the
    /// join an admission is about only from the sealed record of contract D0,
    /// 4.7: the app's windows never supply either, since another program can
    /// drive them. Until that record exists nothing asks for an admission.
    ///
    /// Blocks while they are asked, so never call it on the main thread.
    pub(crate) fn approve(
        &self,
        kept: &Kept,
        state: SealedState<'_>,
        management: Management,
        requires: &[&str],
        client_id: &ClientId,
    ) -> Result<Attested, ClientError> {
        let joined = kept.joined();
        let keys = self.organizations.keys(kept)?;
        let workspace = Workspace {
            state,
            host: host_fingerprint(&joined.host.fingerprint)?,
            root_key: &joined.root_key,
            principal: &joined.principal,
            sender: sender(joined, &keys),
        };
        workspace.sign(management, requires, client_id, &*self.native)
    }

    /// Runs `then` with this organization's workspace as this app's records
    /// have it, `state` its sealed state: what signs a restore's changes
    /// (`sign_again.rs`), as [`Self::approve`] signs one change.
    pub(super) fn with_workspace<T>(
        &self,
        kept: &Kept,
        state: SealedState<'_>,
        then: impl FnOnce(&Workspace<'_>) -> T,
    ) -> Result<T, ClientError> {
        let joined = kept.joined();
        let keys = self.organizations.keys(kept)?;
        let workspace = Workspace {
            state,
            host: host_fingerprint(&joined.host.fingerprint)?,
            root_key: &joined.root_key,
            principal: &joined.principal,
            sender: sender(joined, &keys),
        };
        Ok(then(&workspace))
    }

    /// Sends a change this device attested. When the call ends without a
    /// reply it may have happened: sent again, it is the same change, and
    /// nobody is asked about it a second time.
    pub fn send_attested(
        &self,
        kept: &Kept,
        attested: &Attested,
    ) -> Result<Answered<Reply>, Failed> {
        let attestation = written(
            &ToHost::<Value>::Attestation(attested.attestation.clone()),
            MAX_TEAM_SMALL_BYTES,
        )?;
        self.call(
            kept,
            |calls, host, sign| {
                let client_id = attested.client_id.as_str();
                calls.command(host, client_id, sign, &attested.frame, &attestation)
            },
            |reply| match reply {
                FromHost::Reply { document } => Some(document),
                _ => None,
            },
        )
    }

    fn call<T: DeserializeOwned>(
        &self,
        kept: &Kept,
        run: impl FnOnce(&dyn Calls, &TeamHost, Signer<'_>) -> Called,
        last: fn(FromHost<T, Value>) -> Option<T>,
    ) -> Result<Answered<T>, Failed> {
        let (frame, key_use) = self.session(kept, run)?;
        let document = serde_json::from_slice(&frame)
            .ok()
            .and_then(last)
            .ok_or(Failed {
                error: ClientError::Frame,
                key_use: Some(key_use),
            })?;
        Ok(Answered { document, key_use })
    }

    /// Opens one session with a hello of this device's, counted and saved
    /// before it goes out, and reads the host's count. Gives what ended the
    /// exchange, and what the count said about the key.
    pub(super) fn session<E>(
        &self,
        kept: &Kept,
        run: impl FnOnce(&dyn Calls, &TeamHost, Signer<'_>) -> Called<E>,
    ) -> Result<(E, Use), Failed> {
        let joined = kept.joined();
        let keys = self.organizations.keys(kept).map_err(ClientError::from)?;
        let host = team_host(joined)?;
        let fingerprint = host_fingerprint(&joined.host.fingerprint)?;

        let mut sent = None;
        let mut stopped = None;
        let sign: Signer<'_> = Box::new(|exported| {
            let session = Session {
                organization: joined.organization.clone(),
                host: fingerprint,
                exported: *exported,
            };
            let opener = Opener::Device(joined.device.clone());
            let Ok(credential) = Credential::sign(opener, &session, &keys, &joined.device_key)
            else {
                stopped = Some(ClientError::NotSigned);
                return Err(ClientError::NotSigned.to_string());
            };
            // Counted and saved last, when nothing else can keep the hello
            // from going out.
            match self.send(kept) {
                Ok(hello) => {
                    sent = Some(hello);
                    Ok(credential.to_string())
                }
                Err(error) => {
                    let text = error.to_string();
                    stopped = Some(error.into());
                    Err(text)
                }
            }
        });
        let called = run(self.calls.as_ref(), &host, sign);

        if let Some(error) = stopped {
            return Err(error.into());
        }
        // Without a signed hello nothing went out, and there is nothing to
        // count.
        let Some(hello) = sent else {
            // Nothing went out: the host could not be reached to ask.
            if let Err(error) = &called.ended {
                self.heard(kept, Heard::of(error));
            }
            let error = called
                .ended
                .map_or_else(ClientError::Hub, |_| ClientError::Frame);
            return Err(error.into());
        };
        let Some(count) = called.opened.as_deref().and_then(open_count) else {
            // The host wrote something of its own, or did not.
            let heard = called
                .ended
                .as_ref()
                .map_or_else(Heard::of, |_| Heard::Answered);
            self.heard(kept, heard);
            self.counts().entry(kept).uses.unanswered(hello);
            let error = called.ended.map_or_else(ended_by, |_| ClientError::Frame);
            return Err(error.into());
        };
        let key_use = self.opened(kept, hello, count);
        self.heard(kept, Heard::Answered);
        let ended = called.ended.map_err(|error| Failed {
            error: ended_by(error),
            key_use: Some(key_use),
        })?;
        Ok((ended, key_use))
    }

    /// What this call said of the host. The first silence after an answer
    /// is kept in the record with when it began, and an answer drops it:
    /// written only when that changes, or when the kept start is still to
    /// come (the clock was ahead) and so begins now. It only says since when
    /// the host has not answered; it decides nothing by itself.
    pub(super) fn heard(&self, kept: &Kept, heard: Heard) {
        if heard == Heard::Nothing || kept.is_joining() {
            return;
        }
        let mut all = lock(&self.home.silence);
        let known = match all.get(kept.id()) {
            Some(known) => *known,
            // Read from the record once a run: every write after keeps both.
            None => match self.organizations.current(kept) {
                Ok(current) => Silence {
                    since_ms: current.joined().progress.silent_since,
                    latest_ms: None,
                },
                // A record gone meanwhile, or one that can't be read: nothing
                // is written of it.
                Err(_) => return,
            },
        };
        let now = now_ms();
        let next = match heard {
            Heard::Silent => Silence {
                since_ms: known.since_ms.filter(|since| *since <= now).or(Some(now)),
                latest_ms: Some(now),
            },
            Heard::Answered | Heard::Nothing => Silence::default(),
        };
        if next.since_ms != known.since_ms
            && self
                .organizations
                .update_progress(kept, |progress| progress.silent_since = next.since_ms)
                .is_err()
        {
            all.remove(kept.id());
            return;
        }
        all.insert(kept.id().to_owned(), next);
    }

    /// Whether the host of `kept` has been silent: since when, as the record
    /// keeps it, and when it was last silent in this run.
    pub(super) fn silence(&self, kept: &Kept) -> Silence {
        if let Some(known) = lock(&self.home.silence).get(kept.id()) {
            return *known;
        }
        Silence {
            since_ms: self
                .organizations
                .current(kept)
                .ok()
                .and_then(|current| current.joined().progress.silent_since),
            latest_ms: None,
        }
    }

    /// Asks the host for its hello once, only to hear now whether it
    /// answers, within `TRY_HOST` once it took the hello. What the call says
    /// of the host is kept as any call's is.
    pub(super) fn try_host(&self, kept: &Kept) {
        let Ok(frame) = written(
            &ToHost::Query {
                requires: names(&[]),
                document: &Query::Hello,
            },
            MAX_TEAM_REQUEST_BYTES,
        ) else {
            return;
        };
        let _ = self.session(kept, |calls, host, sign| {
            let mut host = host.clone();
            host.clocks.call = TRY_HOST;
            calls.query(&host, sign, &frame)
        });
    }

    /// A hello is about to go out: counted, and saved before it does. One
    /// that was sent and forgotten would look like someone else's.
    ///
    /// Only this is saved. How a hello ended is kept in memory, and the next
    /// hello's save takes it along. Until then the record counts the hello
    /// as one that went unanswered, which can explain a use of the key but
    /// never make the app's own use look like someone else's.
    fn send(&self, kept: &Kept) -> Result<SentHello, RecordError> {
        let mut counts = self.counts();
        let mut before = None;
        let mut hello = None;
        let saved = self.organizations.update_progress(kept, |progress| {
            let count = counts
                .0
                .entry(kept.id().to_owned())
                .or_insert_with(|| Count::of(progress));
            before = Some(*count);
            hello = Some(count.uses.send());
            count.save(progress);
        });
        match (saved, hello) {
            (Ok(_), Some(hello)) => Ok(hello),
            (Ok(_), None) => unreachable!("the change runs before the write"),
            // Not saved, so it never goes out: the count is as it was. One
            // kept as unanswered would explain a use somewhere else.
            (Err(error), _) => {
                if let Some(before) = before {
                    counts.0.insert(kept.id().to_owned(), before);
                }
                Err(error)
            }
        }
    }

    /// The host said its count for `hello`. A use somewhere else is kept in
    /// the record before the caller learns of it, so that neither another
    /// save nor the app stopping loses it. If that write fails, the next
    /// hello's save takes it along.
    fn opened(&self, kept: &Kept, hello: SentHello, count: u64) -> Use {
        let mut counts = self.counts();
        let entry = counts.entry(kept);
        let found = entry.uses.opened(hello, count);
        if found == Use::Elsewhere {
            entry.noticed += 1;
            let count = *entry;
            let _ = self
                .organizations
                .update_progress(kept, |progress| count.save(progress));
        }
        found
    }

    /// The person was told of the uses somewhere else up to `through`, the
    /// `noticed` count they were shown. One noticed since stays untold.
    pub fn told(&self, kept: &Kept, through: u64) -> Result<(), RecordError> {
        let counts = self.counts();
        let count = counts.0.get(kept.id()).copied();
        self.organizations
            .update_progress(kept, |progress| {
                // What this run knows goes along, so that a finding whose own
                // write failed is not found again after a restart.
                if let Some(count) = count {
                    count.save(progress);
                }
                progress.told = progress.told.max(through.min(progress.noticed));
            })
            .map(drop)
    }

    fn counts(&self) -> Ledger<'_> {
        Ledger(
            self.home
                .counts
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}

struct Ledger<'a>(MutexGuard<'a, Counts>);

impl Ledger<'_> {
    /// The count of a hello this app sent. It was counted when it was sent,
    /// so its record has an entry.
    fn entry(&mut self, kept: &Kept) -> &mut Count {
        self.0
            .entry(kept.id().to_owned())
            .or_insert_with(|| Count::of(&kept.joined().progress))
    }
}

/// Why a call whose hello went out ended without its last frame.
pub(super) fn ended_by(error: HubClientError) -> ClientError {
    match error {
        HubClientError::Refused(frame) => refusal(&frame),
        // Past the hello, a frame out of place or over its bound is the
        // host's doing, and asking again will not change it.
        HubClientError::Protocol(_) => ClientError::Frame,
        error => ClientError::Hub(error),
    }
}

/// This device in the organization a record is about.
fn sender<'a>(joined: &'a Joined, keys: &'a OrganizationKeys) -> Sender<'a> {
    Sender {
        organization: &joined.organization,
        device: &joined.device,
        keys,
    }
}

pub(super) fn names(requires: &[&str]) -> Vec<String> {
    requires.iter().map(|name| (*name).to_owned()).collect()
}

/// A frame as sent, refused here when the host would refuse its size.
pub(super) fn written(frame: &impl serde::Serialize, bound: usize) -> Result<Vec<u8>, ClientError> {
    let written = serde_json::to_vec(frame).map_err(|_| ClientError::Frame)?;
    if written.len() > bound {
        return Err(ClientError::TooLarge);
    }
    Ok(written)
}

/// The use count in the host's `open` frame. A device's session always has
/// one.
fn open_count(frame: &[u8]) -> Option<u64> {
    match serde_json::from_slice::<FromHost<Value, Value>>(frame).ok()? {
        FromHost::Open { uses } => uses,
        _ => None,
    }
}

/// A refusal, when the frame is one: a document that names its reason in
/// `refused`. Anything else is the host breaking the contract, which says
/// nothing about this device and ends nothing.
fn refusal(frame: &[u8]) -> ClientError {
    match serde_json::from_slice::<FromHost<Value, Value>>(frame) {
        Ok(FromHost::Refused { document })
            if document.get("refused").is_some_and(Value::is_string) =>
        {
            ClientError::Refused(document)
        }
        _ => ClientError::Frame,
    }
}

/// Where the record says its organization's host is.
fn team_host(joined: &Joined) -> Result<TeamHost, ClientError> {
    team_host_at(&joined.host, &joined.organization)
}

/// Where an organization's host is, as a record or a link says.
pub(super) fn team_host_at(host: &Host, organization: &OrgId) -> Result<TeamHost, ClientError> {
    Ok(TeamHost {
        address: HubAddress {
            relay_endpoint: host.relay_endpoint.clone(),
            server_id: host.server_id.clone(),
            pin: HubPin::new(host.fingerprint.as_str()).map_err(|_| ClientError::Host)?,
        },
        organization_id: organization.as_str().to_owned(),
        clocks: TeamClocks::default(),
    })
}

/// The pin as signed bytes carry it: the certificate's SHA-256 itself.
pub(super) fn host_fingerprint(pin: &str) -> Result<HostFingerprint, ClientError> {
    pin.strip_prefix(dure_hub_protocol::fingerprint::PREFIX)
        .and_then(|digest| {
            base64::engine::general_purpose::STANDARD_NO_PAD
                .decode(digest)
                .ok()
        })
        .and_then(|digest| <[u8; 32]>::try_from(digest).ok())
        .map(HostFingerprint::new)
        .ok_or(ClientError::Host)
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
