//! The dialer: an SSH exec channel in, an `AttachedTransport` out.
//!
//! One SSH connection per target, many exec channels on it. Every attach,
//! catalog listing and lifecycle request used to open its own TCP connection
//! and run its own key exchange and authentication; a workspace with a few
//! remote panes paid that a dozen times over on startup, and paid it again for
//! every poller tick. A connection is now kept per (endpoint, route, user,
//! pinned keys, credential) for as long as something is using it, plus a short
//! idle grace, and each request opens a channel on it — which is what the SSH
//! protocol multiplexes for.

use crate::error::SshTransportError;
use crate::exec::{
    Claim, CommandRequest, ExecBudget, REMOTE_COMMAND, SshExecOutput, serve_command,
};
use crate::forward::{ForwardRequest, ForwardTarget, Spliced, splice};
use crate::halt::Halt;
use crate::pump;
use crate::session::{
    AuthenticatedSession, OpenExecError, SshExecConfig, connect_authenticated, open_exec,
};
use crate::shared::{PumpOwner, SessionLifetime, SessionShared};
use crate::transport::{SshFrameReader, SshFrameWriter, SshInterrupt};
use hmux_client::transport::AttachedTransport;
use std::collections::HashMap;
use std::io;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// How long a connection with no channels on it stays open for the next
/// request. Long enough to span the pollers that ask a box something every
/// few seconds; short enough that a box a person stopped using is let go.
const CONNECTION_IDLE_GRACE: Duration = Duration::from_secs(120);

/// How long a command waits for a place on the connections there are, before
/// one more is made for it. Most commands end sooner than a login takes.
const COMMAND_PATIENCE: Duration = Duration::from_secs(1);
/// How often it asks meanwhile.
const FULL_RETRY: Duration = Duration::from_millis(100);

/// The three halves of a live exec channel, before they are erased behind
/// `AttachedTransport`'s trait objects.
///
/// Exposed because `AttachedTransport`'s halves are deliberately unreachable
/// from outside `hmux-client` — that privacy is what stops a caller pairing a
/// colocation claim with a carrier it chose, so it is not something to widen
/// for convenience. Anything that needs raw frame access (this crate's own
/// end-to-end tests, a diagnostic that speaks to something which is not a Host)
/// takes the halves here instead, where no attestation is involved at all.
pub struct SshTransportHalves {
    pub reader: SshFrameReader,
    pub writer: SshFrameWriter,
    pub interrupt: Arc<SshInterrupt>,
}

/// Connects to a gateway over SSH and speaks Hmux frames to it.
pub struct SshExecDialer;

impl SshExecDialer {
    /// Opens a channel to the gateway (on a shared connection, connecting when
    /// there is none) and hands back a transport the client can attach over.
    ///
    /// The attestation is [`AttachedTransport::relayed`], and no colocation
    /// witness is reachable from here. Everything a Unix socket silently proves
    /// is absent: the address did not come from a manifest this process read
    /// under `path_security`, no kernel credential call happened, and the peer's
    /// pids belong to another kernel. That is enforced by construction rather
    /// than by this comment — `relayed` is the only constructor this crate can
    /// name, so attaching a witness is not something a mistake here could do.
    pub fn open(config: SshExecConfig) -> Result<AttachedTransport, SshTransportError> {
        let halves = Self::open_halves(config)?;
        Ok(AttachedTransport::relayed(
            Box::new(halves.reader),
            Box::new(halves.writer),
            halves.interrupt,
        ))
    }

    /// The same connect, without erasing the halves behind trait objects.
    ///
    /// The blocking traits and an async SSH library meet on a thread: one per
    /// connection, which owns the runtime, the session and every channel on
    /// it. Each channel's pump is a task there, and the halves handed back
    /// hold that task's lifetime rather than the thread's, so dropping them
    /// ends the channel and leaves the connection for whoever else is on it.
    pub fn open_halves(config: SshExecConfig) -> Result<SshTransportHalves, SshTransportError> {
        let deadline = Instant::now()
            .checked_add(config.connect_timeout)
            .ok_or_else(|| {
                SshTransportError::runtime(io::Error::other("the SSH connect timeout overflowed"))
            })?;
        Self::open_halves_before(config, deadline)
    }

    /// Bounds pool admission, authentication and channel opening by the same
    /// caller deadline. A shorter connect timeout still applies to this open.
    pub fn open_halves_before(
        config: SshExecConfig,
        deadline: Instant,
    ) -> Result<SshTransportHalves, SshTransportError> {
        Self::open_halves_with_connection_before(config, deadline).map(|(halves, _)| halves)
    }

    /// Like [`Self::open_halves_before`], also returning the exact shared SSH
    /// connection that owns the opened exec channel so per-connection state
    /// (such as negotiated listing version) stays scoped to that connection's
    /// lifetime.
    pub(crate) fn open_halves_with_connection_before(
        config: SshExecConfig,
        deadline: Instant,
    ) -> Result<(SshTransportHalves, Arc<SharedConnection>), SshTransportError> {
        let now = Instant::now();
        let budget = config
            .connect_timeout
            .min(deadline.saturating_duration_since(now));
        let deadline = OpenDeadline {
            at: now + budget,
            budget,
        };
        deadline.remaining("opening the SSH transport")?;
        let (shared, finished, connection) =
            on_shared_connection(&config, deadline, Duration::ZERO, |connection| {
                let shared = Arc::new(SessionShared::new(config.write_admission_timeout));
                let finished =
                    connection.submit(deadline, "opening the SSH exec channel", |report| {
                        ChannelKind::Exec(Box::new(ExecRequest {
                            config: config.clone(),
                            shared: Arc::clone(&shared),
                            report,
                        }))
                    })?;
                Ok((shared, finished, Arc::clone(connection)))
            })?;
        let session = SessionLifetime::owned_by(shared, PumpOwner::Task(finished));
        let halves = SshTransportHalves {
            reader: SshFrameReader::new(Arc::clone(&session)),
            writer: SshFrameWriter::new(Arc::clone(&session)),
            interrupt: Arc::new(SshInterrupt::new(Arc::clone(&session))),
        };
        Ok((halves, connection))
    }
}

/// Opens a `direct-tcpip` channel to `to` on the shared connection for
/// `config`, connecting when there is none, and splices `stream` to it on the
/// connection's thread. Returns once the Host's SSH server has accepted the
/// channel; the splice then lasts until either side closes, the connection
/// goes, or `stop` halts.
pub(crate) fn splice_over_shared_connection(
    config: &SshExecConfig,
    to: &ForwardTarget,
    stream: &std::net::TcpStream,
    stop: &Arc<Halt>,
) -> Result<(), SshTransportError> {
    let budget = config.connect_timeout;
    let deadline = OpenDeadline {
        at: Instant::now() + budget,
        budget,
    };
    on_shared_connection(config, deadline, Duration::ZERO, |connection| {
        // Each attempt owns a handle of its own on the same socket, so one
        // that a dead connection dropped leaves the next attempt the socket.
        let stream = stream
            .try_clone()
            .map_err(|error| OpenFailure::Refused(SshTransportError::runtime(error)))?;
        connection.submit(deadline, "opening the SSH forward channel", |report| {
            ChannelKind::Forward(ForwardRequest {
                to: to.clone(),
                stream,
                stop: Arc::clone(stop),
                report,
            })
        })
    })
}

/// Runs the command of `config` on a shared connection for it, connecting
/// when there is none. Its budget starts once there is one.
pub(crate) fn run_on_shared_connection(
    config: &SshExecConfig,
    input: &Arc<[u8]>,
    budget: ExecBudget,
) -> Result<SshExecOutput, SshTransportError> {
    let connecting = OpenDeadline {
        at: Instant::now() + config.connect_timeout,
        budget: config.connect_timeout,
    };
    on_shared_connection(config, connecting, COMMAND_PATIENCE, |connection| {
        let deadline = OpenDeadline {
            at: Instant::now() + budget.timeout,
            budget: budget.timeout,
        };
        let sending = Arc::new(Claim::default());
        let ran = connection.submit(deadline, REMOTE_COMMAND, |report| {
            ChannelKind::Command(Box::new(CommandRequest {
                config: config.clone(),
                input: Arc::clone(input),
                output_limit: budget.output_limit,
                sending: Arc::clone(&sending),
                report,
            }))
        });
        ran.map_err(|failure| match (failure, sending.take()) {
            (OpenFailure::Refused(SshTransportError::Timeout { .. }), true) => {
                OpenFailure::Refused(deadline.expired("opening the SSH exec channel"))
            }
            // The connection's thread ended without a word about it.
            (OpenFailure::ConnectionGone(error), false) => {
                OpenFailure::Refused(SshTransportError::CommandLost {
                    detail: error.to_string(),
                })
            }
            (failure, _) => failure,
        })
    })
}

/// Runs `open` on a shared connection for `config`. One found in the slot may
/// have died since it was last used, and then the next there is gets it, or a
/// fresh one. Where one said nothing, also until it ended, those as old as it
/// are not asked. Where the server takes no more channels on one, the next
/// there is gets it, and after `patience` a fresh one. A fresh connection's
/// failure is the answer, except that others may have filled it first, once.
fn on_shared_connection<T>(
    config: &SshExecConfig,
    deadline: OpenDeadline,
    patience: Duration,
    mut open: impl FnMut(&Arc<SharedConnection>) -> Result<T, OpenFailure>,
) -> Result<T, SshTransportError> {
    let slot = registry().slot(&ConnectionKey::of(config));
    let began = Instant::now();
    let patient_until = began + patience;
    let mut full: Vec<Arc<SharedConnection>> = Vec::new();
    let mut fresh_was_full = false;
    loop {
        if !full.is_empty() && Instant::now() < patient_until && !slot.has_other_than(&full) {
            thread::sleep(FULL_RETRY);
            full.clear();
        }
        let (connection, fresh) = match slot.connection(config, deadline, &full)? {
            Connected::Existing(connection) => (connection, false),
            Connected::Fresh(connection) => (connection, true),
        };
        let asked = Instant::now();
        match open(&connection) {
            Ok(opened) => return Ok(opened),
            Err(OpenFailure::Refused(error)) => return Err(error),
            Err(OpenFailure::Full(error)) => {
                if fresh && std::mem::replace(&mut fresh_was_full, true) {
                    return Err(error);
                }
                full.push(connection);
            }
            Err(OpenFailure::Silent(error)) => {
                if fresh {
                    return Err(error);
                }
                full.push(connection);
                full.extend(slot.made_before(began));
            }
            Err(OpenFailure::ConnectionGone(error)) => {
                slot.forget(&connection);
                if fresh {
                    return Err(error);
                }
                if asked.elapsed() >= COMMAND_PATIENCE {
                    full.extend(slot.made_before(began));
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct OpenDeadline {
    pub(crate) at: Instant,
    budget: Duration,
}

impl OpenDeadline {
    pub(crate) fn expired(self, phase: &'static str) -> SshTransportError {
        SshTransportError::Timeout {
            phase,
            after: self.budget,
        }
    }

    fn remaining(self, phase: &'static str) -> Result<Duration, SshTransportError> {
        self.at
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
            .ok_or_else(|| self.expired(phase))
    }
}

/// Everything that decides whether two configs may share a connection.
///
/// A connection is reused only for the same credential it authenticated
/// with: the same public key, or the same method where there is no key; for an
/// automatic login, the same keys and the same say about the agent. The
/// credential is held as its public identity, never its key material. The
/// command, timeouts and admission policy are per channel.
#[derive(Clone, Eq, Hash, PartialEq)]
struct ConnectionKey {
    endpoint: crate::session::SshEndpoint,
    /// Two private networks can each have a box at the same address.
    route: crate::route::SshRoute,
    user: String,
    host_key: crate::session::HostKeyPolicy,
    credential: crate::session::CredentialIdentity,
}

impl ConnectionKey {
    fn of(config: &SshExecConfig) -> Self {
        Self {
            endpoint: config.endpoint.clone(),
            route: config.route.clone(),
            user: config.user.clone(),
            host_key: config.host_key.clone(),
            credential: config.authentication.identity(),
        }
    }
}

/// The phase a [`SshTransportError::Timeout`] names when the caller's own
/// handshake with the box ran out of time. Every other phase (waiting behind
/// another caller's handshake, opening a channel on a pooled connection) ran
/// out before or after it, without this caller dialing the box.
pub const SSH_HANDSHAKE: &str = "the SSH handshake";

/// One handshake per target. Waiters share its result while keeping their own
/// deadlines; no slot lock is held across network I/O.
#[derive(Default)]
struct ConnectionSlot {
    state: Mutex<SlotState>,
    changed: Condvar,
}

#[derive(Default)]
struct SlotState {
    /// More than one only where the server took no more channels on the others.
    connections: Vec<Arc<SharedConnection>>,
    connecting: bool,
    /// Counts handshakes attempted here, so a caller that queued behind one
    /// can tell that the failure it finds is the one it waited for.
    attempts: u64,
    /// The last handshake the box itself failed. One that only ran out of its
    /// caller's time is not kept: a caller with more time has not heard from
    /// the box yet, and tries for itself. An agent's silence is kept, so that
    /// each waiter does not ask the person again.
    last_failure: Option<(u64, SshTransportError)>,
}

impl SlotState {
    /// The newest first: an older one may have gone silent.
    fn other_than(&self, full: &[Arc<SharedConnection>]) -> Option<Arc<SharedConnection>> {
        self.connections
            .iter()
            .rev()
            .find(|connection| {
                connection.is_live() && !full.iter().any(|one| Arc::ptr_eq(one, connection))
            })
            .cloned()
    }
}

enum Connected {
    Existing(Arc<SharedConnection>),
    Fresh(Arc<SharedConnection>),
}

impl ConnectionSlot {
    /// A live connection other than the `full` ones, made when there is none.
    fn connection(
        &self,
        config: &SshExecConfig,
        deadline: OpenDeadline,
        full: &[Arc<SharedConnection>],
    ) -> Result<Connected, SshTransportError> {
        let mut state = self.lock();
        let waited_for = state.connecting.then_some(state.attempts);
        while state.connecting {
            let remaining = deadline.remaining("waiting for the shared SSH connection")?;
            state = self
                .changed
                .wait_timeout(state, config.still_wanted.step(remaining))
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
            if state.connecting {
                // Not under the lock: whoever answers may take locks of its own.
                drop(state);
                config.still_wanted.or_refuse()?;
                state = self.lock();
            }
        }
        deadline.remaining("opening the SSH connection")?;
        state.connections.retain(|connection| connection.is_live());
        if let Some(connection) = state.other_than(full) {
            return Ok(Connected::Existing(connection));
        }
        if let Some((attempt, failure)) = &state.last_failure {
            if waited_for.is_some_and(|waiting| *attempt >= waiting) {
                // The handshake this caller queued behind just failed; the
                // box is not going to answer differently a moment later.
                return Err(failure.clone());
            }
        }
        state.attempts += 1;
        let attempt = state.attempts;
        state.connecting = true;
        drop(state);
        let ends = registry().ends.load(Ordering::SeqCst);
        let result = SharedConnection::connect(config, deadline);
        let mut state = self.lock();
        state.connecting = false;
        self.changed.notify_all();
        match result {
            // Every connection was ended while this one was made.
            Ok(_) if registry().ends.load(Ordering::SeqCst) != ends => {
                Err(SshTransportError::NotWanted)
            }
            Ok(connection) => {
                let connection = Arc::new(connection);
                state.connections.push(Arc::clone(&connection));
                state.last_failure = None;
                Ok(Connected::Fresh(connection))
            }
            Err(error) => {
                let says_of_the_box = !matches!(
                    error,
                    SshTransportError::Timeout { .. } | SshTransportError::NotWanted
                );
                state.last_failure = says_of_the_box.then(|| (attempt, error.clone()));
                Err(error)
            }
        }
    }

    fn forget(&self, connection: &Arc<SharedConnection>) {
        self.lock()
            .connections
            .retain(|current| !Arc::ptr_eq(current, connection));
    }

    fn made_before(&self, then: Instant) -> Vec<Arc<SharedConnection>> {
        let state = self.lock();
        let older = state.connections.iter().filter(|one| one.made < then);
        older.cloned().collect()
    }

    fn has_other_than(&self, full: &[Arc<SharedConnection>]) -> bool {
        self.lock().other_than(full).is_some()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SlotState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[derive(Default)]
struct ConnectionRegistry {
    slots: Mutex<HashMap<ConnectionKey, Arc<ConnectionSlot>>>,
    /// Counts [`end_connections`], so that a connection made meanwhile ends too.
    ends: AtomicU64,
}

impl ConnectionRegistry {
    fn slot(&self, key: &ConnectionKey) -> Arc<ConnectionSlot> {
        let mut slots = self
            .slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(slots.entry(key.clone()).or_default())
    }
}

/// Ends every shared connection this process holds now, with what runs over it, and
/// any that is being made. One that is asked for afterwards is made anew.
pub fn end_connections() {
    let registry = registry();
    registry.ends.fetch_add(1, Ordering::SeqCst);
    let slots: Vec<_> = registry
        .slots
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .values()
        .cloned()
        .collect();
    for slot in slots {
        // Its thread ends with the last sender of requests.
        let connections = std::mem::take(&mut slot.lock().connections);
        drop(connections);
    }
}

fn registry() -> &'static ConnectionRegistry {
    static REGISTRY: OnceLock<ConnectionRegistry> = OnceLock::new();
    REGISTRY.get_or_init(ConnectionRegistry::default)
}

pub(crate) enum OpenFailure {
    /// The connection is up but this channel was refused (the gateway is not
    /// installed, the exec request failed, the Host would not forward).
    /// Retrying elsewhere changes nothing.
    Refused(SshTransportError),
    /// The connection is up and opens no more channels now: another one may.
    Full(SshTransportError),
    /// The connection said nothing in time. What runs on it is left alone.
    Silent(SshTransportError),
    /// The connection itself is gone or unresponsive; a fresh one may succeed.
    ConnectionGone(SshTransportError),
}

impl OpenFailure {
    pub(crate) fn connection_gone(detail: &str) -> Self {
        Self::ConnectionGone(SshTransportError::runtime(io::Error::other(
            detail.to_string(),
        )))
    }
}

struct ChannelRequest {
    kind: ChannelKind,
    deadline: OpenDeadline,
}

/// What a channel request opens, each with where it reports.
enum ChannelKind {
    /// An exec channel whose pump carries Hmux frames. Boxed: its
    /// configuration is most of a request's size.
    Exec(Box<ExecRequest>),
    /// One command, run to its end on the connection's thread.
    Command(Box<CommandRequest>),
    /// A `direct-tcpip` channel spliced to a connection accepted on this
    /// computer.
    Forward(ForwardRequest),
}

struct ExecRequest {
    config: SshExecConfig,
    shared: Arc<SessionShared>,
    report: SyncSender<Result<Receiver<()>, OpenFailure>>,
}

impl ChannelKind {
    /// Answers a request the connection will not serve.
    fn refuse(self, failure: OpenFailure) {
        match self {
            Self::Exec(request) => {
                let _ = request.report.send(Err(failure));
            }
            Self::Command(request) => {
                let _ = request.report.send(Err(failure));
            }
            Self::Forward(request) => {
                let _ = request.report.send(Err(failure));
            }
        }
    }
}

/// A channel the connection serves, and how to stop it when the connection
/// goes.
enum Live {
    Exec(Arc<SessionShared>),
    Task(Arc<Halt>),
}

impl Live {
    fn interrupt(&self) {
        match self {
            Self::Exec(shared) => shared.interrupt(),
            Self::Task(halt) => halt.halt(),
        }
    }
}

/// One authenticated SSH connection and the thread that drives it.
pub(crate) struct SharedConnection {
    made: Instant,
    requests: UnboundedSender<ChannelRequest>,
    /// Newest facts-listing request version this SSH connection served, keyed
    /// by the exec command so distinct gateway binaries on one connection stay
    /// isolated. Drops automatically when this connection ends.
    listing_versions: Mutex<HashMap<String, u16>>,
}

impl SharedConnection {
    /// Connects and authenticates on a new thread, returning once that is
    /// known to have succeeded. The thread then serves channel requests until
    /// the connection dies or sits idle past the grace period.
    fn connect(config: &SshExecConfig, deadline: OpenDeadline) -> Result<Self, SshTransportError> {
        let remaining = deadline.remaining(SSH_HANDSHAKE)?;
        let (requests, inbox) = unbounded_channel();
        let (report, outcome) = sync_channel(1);
        let config = config.clone();
        thread::Builder::new()
            .name("hmux-ssh-transport".to_string())
            .spawn(move || run_connection(config, inbox, &report, deadline))
            .map_err(SshTransportError::runtime)?;
        match outcome.recv_timeout(remaining) {
            Ok(Ok(())) => Ok(Self {
                made: Instant::now(),
                requests,
                listing_versions: Mutex::new(HashMap::new()),
            }),
            Ok(Err(error)) => Err(error),
            Err(RecvTimeoutError::Timeout) => Err(deadline.expired(SSH_HANDSHAKE)),
            Err(RecvTimeoutError::Disconnected) => Err(SshTransportError::runtime(
                io::Error::other("the Hmux SSH transport thread stopped before reporting"),
            )),
        }
    }

    pub(crate) fn remembered_listing(&self, command: &str) -> Option<u16> {
        self.listing_versions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(command)
            .copied()
    }

    pub(crate) fn remember_listing(&self, command: &str, request_version: u16) {
        self.listing_versions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(command.to_string(), request_version);
    }

    pub(crate) fn clear_remembered_listing(&self, command: &str, refused_version: u16) {
        let mut versions = self
            .listing_versions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if versions.get(command).copied() == Some(refused_version) {
            versions.remove(command);
        }
    }

    /// Whether the driving thread is still taking requests. A thread that
    /// left (idle, or the connection died) dropped its inbox.
    fn is_live(&self) -> bool {
        !self.requests.is_closed()
    }

    /// Hands the connection's thread one channel to open and waits for its
    /// answer until `deadline`.
    fn submit<T>(
        &self,
        deadline: OpenDeadline,
        phase: &'static str,
        kind: impl FnOnce(SyncSender<Result<T, OpenFailure>>) -> ChannelKind,
    ) -> Result<T, OpenFailure> {
        let remaining = deadline.remaining(phase).map_err(OpenFailure::Refused)?;
        let (report, outcome) = sync_channel(1);
        self.requests
            .send(ChannelRequest {
                kind: kind(report),
                deadline,
            })
            .map_err(|_| {
                OpenFailure::connection_gone("the shared SSH connection has already closed")
            })?;
        outcome
            .recv_timeout(remaining)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => OpenFailure::Refused(deadline.expired(phase)),
                RecvTimeoutError::Disconnected => OpenFailure::connection_gone(
                    "the shared SSH connection closed before opening the channel",
                ),
            })?
    }
}

fn run_connection(
    config: SshExecConfig,
    inbox: UnboundedReceiver<ChannelRequest>,
    report: &SyncSender<Result<(), SshTransportError>>,
    deadline: OpenDeadline,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = report.send(Err(SshTransportError::runtime(error)));
            return;
        }
    };
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async move {
        let session = match tokio::time::timeout_at(
            deadline.at.into(),
            connect_authenticated(&config, deadline.at),
        )
        .await
        {
            Err(_) => {
                let _ = report.send(Err(deadline.expired(SSH_HANDSHAKE)));
                return;
            }
            Ok(Err(error)) => {
                let _ = report.send(Err(error));
                return;
            }
            Ok(Ok(session)) => session,
        };
        if report.send(Ok(())).is_err() {
            return;
        }
        // Whoever asked for it is done with it. Each channel asks for its own.
        drop(config);
        serve_channels(session, inbox).await;
        // Returning drops the session handle, and with it the connection.
    });
}

/// What a channel task tells the connection loop.
enum ChannelEvent {
    /// The channel (or its attempt to open) is over.
    Ended(u64),
    /// The task found the connection closed or unresponsive; stop taking
    /// requests for it.
    ConnectionGone,
}

/// Serves channel requests on one session until it is idle past the grace
/// period or the connection is gone. Each request is its own task, so one
/// slow channel open never holds the others; live channels on a dead
/// connection are woken so their pumps end and their readers are released.
async fn serve_channels(
    session: AuthenticatedSession,
    mut inbox: UnboundedReceiver<ChannelRequest>,
) {
    // Channel tasks share the handle on this thread's LocalSet; russh opens
    // channels through `&self`.
    let session = Rc::new(session);
    let (events, mut event_inbox) = unbounded_channel::<ChannelEvent>();
    let mut live: HashMap<u64, Live> = HashMap::new();
    let mut next_channel = 0u64;
    let mut accepting = true;
    loop {
        if accepting && session.is_closed() {
            accepting = false;
        }
        if !accepting {
            // Nothing new will be admitted: release anyone still queued, wake
            // the channels the box left behind, and leave once the last one
            // has ended. A closed inbox is how the slot learns this
            // connection is done.
            inbox.close();
            while let Ok(request) = inbox.try_recv() {
                request.kind.refuse(OpenFailure::connection_gone(
                    "the shared SSH connection is closed",
                ));
            }
            for channel in live.values() {
                channel.interrupt();
            }
            if live.is_empty() {
                break;
            }
        }
        tokio::select! {
            request = inbox.recv(), if accepting => {
                let Some(request) = request else {
                    // Nobody holds the connection any more ([`end_connections`]):
                    // what runs over it is woken below.
                    accepting = false;
                    continue;
                };
                if session.is_closed() {
                    request
                        .kind
                        .refuse(OpenFailure::connection_gone("the shared SSH connection is closed"));
                    accepting = false;
                } else {
                    let id = next_channel;
                    next_channel += 1;
                    let session = Rc::clone(&session);
                    let events = events.clone();
                    let deadline = request.deadline;
                    match request.kind {
                        ChannelKind::Exec(exec) => {
                            live.insert(id, Live::Exec(Arc::clone(&exec.shared)));
                            tokio::task::spawn_local(serve_channel(
                                id,
                                session,
                                *exec,
                                deadline,
                                events,
                            ));
                        }
                        ChannelKind::Command(command) => {
                            let halt = Arc::new(Halt::default());
                            live.insert(id, Live::Task(Arc::clone(&halt)));
                            tokio::task::spawn_local(async move {
                                if !serve_command(&session, *command, deadline, &halt).await {
                                    let _ = events.send(ChannelEvent::ConnectionGone);
                                }
                                let _ = events.send(ChannelEvent::Ended(id));
                            });
                        }
                        ChannelKind::Forward(forward) => {
                            let halt = Arc::new(Halt::default());
                            live.insert(id, Live::Task(Arc::clone(&halt)));
                            tokio::task::spawn_local(async move {
                                let spliced =
                                    splice(&session, forward, deadline, &halt).await;
                                if matches!(spliced, Spliced::ConnectionGone) {
                                    let _ = events.send(ChannelEvent::ConnectionGone);
                                }
                                let _ = events.send(ChannelEvent::Ended(id));
                            });
                        }
                    }
                }
            }
            Some(event) = event_inbox.recv() => match event {
                ChannelEvent::Ended(id) => {
                    live.remove(&id);
                }
                ChannelEvent::ConnectionGone => accepting = false,
            },
            () = tokio::time::sleep(CONNECTION_IDLE_GRACE), if accepting && live.is_empty() => {
                break;
            }
        }
    }
}

/// Opens one exec channel, reports to the caller, and pumps it to its end.
async fn serve_channel(
    id: u64,
    session: Rc<AuthenticatedSession>,
    request: ExecRequest,
    deadline: OpenDeadline,
    events: UnboundedSender<ChannelEvent>,
) {
    let opened =
        tokio::time::timeout_at(deadline.at.into(), open_exec(&session, &request.config)).await;
    let channel = match opened {
        Ok(Ok(channel)) => channel,
        Ok(Err(OpenExecError::Full(error))) => {
            let _ = request.report.send(Err(OpenFailure::Full(error)));
            let _ = events.send(ChannelEvent::Ended(id));
            return;
        }
        Ok(Err(OpenExecError::Exec(error))) if !session.is_closed() => {
            let _ = request.report.send(Err(OpenFailure::Refused(error)));
            let _ = events.send(ChannelEvent::Ended(id));
            return;
        }
        Ok(Err(OpenExecError::Exec(error) | OpenExecError::ChannelOpen(error))) => {
            let _ = request.report.send(Err(OpenFailure::ConnectionGone(error)));
            let _ = events.send(ChannelEvent::ConnectionGone);
            let _ = events.send(ChannelEvent::Ended(id));
            return;
        }
        Err(_) => {
            // A caller's remaining budget can be shorter than a healthy
            // channel open. Expiry cancels only this request, not other panes
            // already using the authenticated connection.
            let _ = request.report.send(Err(OpenFailure::Refused(
                deadline.expired("opening the SSH exec channel"),
            )));
            let _ = events.send(ChannelEvent::Ended(id));
            return;
        }
    };
    let mut alive = true;
    for event in channel.prelude {
        alive &= pump::apply_event(event, &request.shared);
    }
    let (finished, finished_observer) = sync_channel::<()>(0);
    if request.report.send(Ok(finished_observer)).is_ok() {
        if alive {
            pump::run(channel.reader, channel.writer, &request.shared).await;
        } else {
            request.shared.inbound.mark_ended();
            request
                .shared
                .outbound
                .mark_closed("the SSH channel is gone");
            let mut writer = channel.writer;
            crate::channel::ExecChannelWriter::close(&mut writer).await;
        }
    } else {
        // The caller gave up while the channel was opening; close it rather
        // than leave the gateway running for nobody.
        let mut writer = channel.writer;
        crate::channel::ExecChannelWriter::close(&mut writer).await;
    }
    drop(finished);
    let _ = events.send(ChannelEvent::Ended(id));
}
