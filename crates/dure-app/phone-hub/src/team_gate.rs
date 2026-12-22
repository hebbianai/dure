//! Serving the members of a team organization this computer hosts.
//!
//! Team traffic has a relay id of its own and so a link of its own
//! ([`start`]), with its own places and deadlines. Nothing on it reads the
//! paired phones, and the phones' link takes no team token: a flood on one
//! leaves the other alone.
//!
//! The hub does the carrying: TLS, the hello, the value both ends take from the
//! session, the order of the frames, their bounds and the clocks. It moves the
//! documents as bytes and holds no rule of a team organization. Who a hello
//! proves and what each frame is answered is the [`TeamGate`]'s, which the host
//! of the organizations implements. Whose places are whose is `places`'s.

use crate::identity::HubCertificate;
use crate::listener::{self, TlsConnection};
use crate::places::{self, Holder};
use crate::relay_dial::{self, LinkLimits, REGISTER_TIMEOUT, RelayLink, RelayRegistration};
use crate::server::{CONNECTION_TIMEOUT, ConnectionRegistration, PRE_AUTH_BUDGET};
use crate::trouble::{HubTrouble, report};
use dure_hub_protocol::frame;
use dure_hub_protocol::hello::{self, HubRequest};
use dure_hub_protocol::team::{
    HELLO_EXPORTER_LABEL, MAX_TEAM_PAGE_BYTES, MAX_TEAM_REQUEST_BYTES, MAX_TEAM_SMALL_BYTES,
    SessionValue, TEAM_CALL_DEADLINE, TEAM_PING_TIMEOUT,
};
use std::collections::BTreeSet;
use std::io::{ErrorKind, Read as _, Write as _};
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub use crate::places::TeamPlace;

/// Who decides for the organizations this computer hosts.
///
/// Every call comes on a thread of the hub's that serves one connection, never
/// on an async runtime's worker, so an implementation may block. The hub holds
/// none of its own locks meanwhile. [`RelayLink::join`] waits for a call in
/// progress, so it may not be called from one.
pub trait TeamGate: Send + Sync {
    /// Who this hello proves.
    fn admit(&self, hello: &TeamHello<'_>) -> Admission;

    /// How many organizations this host serves now. Each has a few places for its
    /// members that the others can't take, for up to eight of them.
    fn hosted(&self) -> usize;

    /// The `refused` frame that says this host is busy, and when to ask again.
    /// The hub sends it to an admitted caller whose places are all taken.
    fn busy(&self, retry_after: Duration) -> Vec<u8>;
}

/// What the gate makes of a hello.
pub enum Admission {
    Admitted(Box<dyn TeamCaller>),
    /// It proves nobody this host knows.
    ///
    /// The hub answers every one alike: no byte, and a close in order, the host's
    /// silence. So the reasons may not be told apart by how long this takes
    /// either, and hosting no organization is one of them.
    Unknown,
    /// The host could not tell, because something of its own failed: its store,
    /// its disk.
    ///
    /// The connection is cut without a word, and the app only tries again. After
    /// enough silence an app gives up a join or offers to remove the workspace,
    /// and a full disk is no reason for either. The organization is kept in
    /// [`TeamFaults`] for the owner to be told.
    ///
    /// Only for an organization this host has: the owner is told its id.
    NotJudged,
}

/// The organizations whose callers this host could not judge, because its own
/// store or disk failed, until one of their callers is admitted again. The host
/// shows them to the owner, who sees nothing of it otherwise: to a member it is a
/// connection that keeps getting lost.
///
/// An organization that is no longer hosted admits nobody and stays in here, so
/// the host shows only those it has.
#[derive(Default)]
pub struct TeamFaults(Mutex<BTreeSet<String>>);

impl TeamFaults {
    /// The ids, in order. Empty while every caller could be judged.
    #[must_use]
    pub fn organizations(&self) -> Vec<String> {
        self.held().iter().cloned().collect()
    }

    /// Keep what `admission` says about the store of `organization_id`.
    ///
    /// Only a member's device shows that it works again. Whoever holds a link is
    /// admitted too, with an invite that is used up or while the owner has yet to
    /// let them in, and so is a device that was removed. None of them may take the
    /// owner's alert away, nor may a hello that proves nobody. Only a change is
    /// logged, so that whoever keeps calling does not fill the log.
    fn note(&self, organization_id: &str, admission: &Admission) {
        // Asked without the lock: the gate may read these very faults to answer.
        let by_member = matches!(
            admission,
            Admission::Admitted(caller) if caller.place() == TeamPlace::Member
        );
        let mut faulty = self.held();
        match admission {
            Admission::Admitted(_) if by_member => {
                if faulty.remove(organization_id) {
                    report(HubTrouble::TeamStoreRecovered, None, &organization_id);
                }
            }
            Admission::Admitted(_) | Admission::Unknown => {}
            Admission::NotJudged => {
                // Whoever could not judge it reported why.
                if faulty.len() < MAX_FAULTS {
                    faulty.insert(organization_id.to_string());
                }
            }
        }
    }

    fn held(&self) -> MutexGuard<'_, BTreeSet<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Far more than a computer hosts. The ids come from the gate's organizations,
/// and this keeps a gate's mistake from growing the list with callers' texts.
const MAX_FAULTS: usize = 64;

/// A complete hello on the team link, over TLS 1.3.
pub struct TeamHello<'a> {
    pub organization_id: &'a str,
    pub kind: TeamKind,
    /// As the caller wrote it. Anything at all.
    pub token: &'a str,
    /// What a token has to be signed over, taken from this end of the session.
    pub session: &'a SessionValue,
}

/// What a connection is for. It serves that and nothing else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TeamKind {
    Query,
    Command,
    Join,
    /// The events of an organization as they happen, for as long as both ends stay.
    Watch,
}

/// A caller the gate admitted, for one connection. Each method gets the
/// client's frames as they were written and gives the frame to write back.
///
/// Every method judges the caller's standing as it is when it is called, and not as it
/// was when the hello was let in: a member may be removed in between.
pub trait TeamCaller: Send {
    /// The member's device, or the invite.
    fn id(&self) -> &str;
    /// Whose places this connection takes.
    fn place(&self) -> TeamPlace;
    /// The host's first frame. Asked for only once the caller has a place, so this
    /// is where the host counts an invite's hello: one that was told to come back
    /// uses none of the invite's ten.
    fn open(&mut self) -> Reply;
    /// [`TeamKind::Query`].
    fn query(&mut self, query: &[u8]) -> Reply;
    /// [`TeamKind::Command`], with the client id its hello named.
    fn command(&mut self, client_id: &str, command: &[u8], attestation: &[u8]) -> Reply;
    /// [`TeamKind::Join`], the first frame. Answered with the challenge.
    fn commit(&mut self, commit: &[u8]) -> Reply;
    /// [`TeamKind::Join`], the second.
    fn request(&mut self, request: &[u8]) -> Reply;
    /// [`TeamKind::Watch`]: the events from the cursor in this frame on, or the
    /// `refused` frame.
    fn watch(&mut self, watch: &[u8]) -> Result<Box<dyn TeamEvents>, Vec<u8>>;
}

/// What one watch is told.
pub trait TeamEvents: Send {
    /// The next `watched` frame, of at most [`MAX_WATCHED_BYTES`], or a `quiet` frame
    /// once `wait` has passed without one. A refusal ends the watch: the member was
    /// removed, with the proof. A freeze does not: a frozen organization is read-only,
    /// and its watch goes on (D0 9.3). A wait that is under way when the member is
    /// removed should end at once, and every later call gives the refusal again: the
    /// hub asks once more, without waiting, when it ends a watch itself.
    ///
    /// Never an event that was logged after the watcher's removal. So the member's
    /// standing is read in the same snapshot as the events.
    fn next(&mut self, wait: Duration) -> Reply;
}

/// The largest `watched` frame a host writes. A client reads larger ones, and has a
/// minute for each.
pub const MAX_WATCHED_BYTES: usize = 1024 * 1024;

const _: () = assert!(MAX_WATCHED_BYTES <= MAX_TEAM_PAGE_BYTES);

/// One frame of the host's, ready to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The frame that belongs here.
    Frame(Vec<u8>),
    /// A `refused` frame. The connection ends with it.
    Refused(Vec<u8>),
}

/// How long a connection may take. The contract's values outside tests.
#[derive(Clone, Copy)]
struct Clocks {
    /// The relay's introduction, once this hub has dialled.
    pairing: Duration,
    /// From that introduction to an admitted hello.
    hello: Duration,
    /// For the next bytes, at any point.
    wait: Duration,
    /// From the acknowledgement to the end of the call. A watch has this long to
    /// begin.
    call: Duration,
    /// How long a watch says nothing.
    quiet: Duration,
    /// How long a watch is kept whose client says nothing.
    ping: Duration,
}

const CLOCKS: Clocks = Clocks {
    pairing: REGISTER_TIMEOUT,
    hello: PRE_AUTH_BUDGET,
    wait: CONNECTION_TIMEOUT,
    call: TEAM_CALL_DEADLINE,
    quiet: Duration::from_secs(8),
    ping: TEAM_PING_TIMEOUT,
};

const _: () = assert!(CLOCKS.quiet.as_secs() < relay_dial::LAST_WORDS.as_secs());

const _: () = assert!(
    CLOCKS.quiet.as_secs() * 2 <= hello::CLIENT_READ_TIMEOUT.as_secs(),
    "a watch must survive a quiet frame that came late"
);

/// Register `server_id`, this hub's name for team traffic, with the relay, and
/// serve the members who come until `link` is stopped.
///
/// While team chat is on, the link runs for as long as the hub does and has such
/// a name, whether or not an organization is hosted. A host that has none gives a
/// gate that admits nobody and takes as long over it. Were the link stopped
/// instead, the relay would say "offline", and anyone with the name could tell a
/// computer that hosts nothing from one that does not know them. A person who
/// turns team chat off does stop it: members find the computer offline, as when
/// it sleeps (the lead's addendum to D0 3.4, #1286).
pub fn start(
    link: &Arc<RelayLink>,
    endpoint: String,
    server_id: String,
    certificate: Arc<HubCertificate>,
    tls: Arc<rustls::ServerConfig>,
    gate: Arc<dyn TeamGate>,
    faults: Arc<TeamFaults>,
) {
    let registration = RelayRegistration {
        endpoint,
        server_id,
        certificate,
    };
    start_with(link, registration, tls, gate, faults, CLOCKS);
}

fn start_with(
    link: &Arc<RelayLink>,
    registration: RelayRegistration,
    tls: Arc<rustls::ServerConfig>,
    gate: Arc<dyn TeamGate>,
    faults: Arc<TeamFaults>,
    clocks: Clocks,
) {
    let limits = LinkLimits::new(places::TEAM, clocks.hello, clocks.pairing);
    let serve = move |paired, connection: ConnectionRegistration| {
        serve(
            paired,
            &connection,
            Arc::clone(&tls),
            gate.as_ref(),
            &faults,
            clocks,
        );
    };
    relay_dial::start_link(link, registration, limits, Arc::new(serve));
}

fn serve(
    paired: TcpStream,
    connection: &ConnectionRegistration,
    tls: Arc<rustls::ServerConfig>,
    gate: &dyn TeamGate,
    faults: &TeamFaults,
    clocks: Clocks,
) {
    let _ = paired.set_read_timeout(Some(clocks.wait));
    let _ = paired.set_write_timeout(Some(clocks.wait));
    let Ok(mut tls) = listener::accept_tls(paired, tls) else {
        return;
    };
    // A hello that did not come, came in part or can't be read says nothing about
    // the caller. Those connections just end, as a lost one does: the close in
    // order is this host's word, and means a hello it judged.
    let Ok(hello) = hello::read_hello(&mut tls) else {
        return;
    };
    // A kind this link does not serve was not judged either. The phones pin the
    // same certificate, so a relay can bring a phone's dial here, and a phone
    // reads a close in order as "this computer removed me" and deletes its
    // pairing.
    let Some(call) = Call::asked_for(hello.request) else {
        return;
    };
    let admission = admit(gate, &tls, &call, &hello.token);
    faults.note(&call.organization_id, &admission);
    let mut caller = match admission {
        Admission::Admitted(caller) => caller,
        Admission::Unknown => return end_in_order(&mut tls),
        Admission::NotJudged => return,
    };
    // The deadline for proving oneself becomes the one for the whole call.
    let holder = Holder::team(caller.place(), &call.organization_id, caller.id());
    let placed = match call.kind {
        TeamKind::Watch => connection.prove_watch(holder, gate.hosted(), clocks.call),
        _ => connection.prove_team(holder, gate.hosted(), clocks.call),
    };
    let Ok(ack) = hello::encode_ack(caller.id(), "") else {
        return;
    };
    if tls.write_all(&ack).and_then(|()| tls.flush()).is_err() {
        return;
    }
    let done = if placed {
        exchange(&mut tls, caller.as_mut(), &call, connection, clocks)
    } else {
        let busy = Reply::Refused(gate.busy(retry_after()));
        write(&mut tls, busy, MAX_TEAM_REQUEST_BYTES).map(|_| ())
    };
    if done.is_some() {
        end_in_order(&mut tls);
    }
}

/// Two to six seconds. A place is free again after a call or two, and callers who
/// were turned away together should not come back together.
fn retry_after() -> Duration {
    let mut random = [0; 2];
    let spread = match getrandom::fill(&mut random) {
        Ok(()) => u64::from(u16::from_be_bytes(random)) % 4001,
        Err(_) => 2000,
    };
    Duration::from_millis(2000 + spread)
}

/// What a hello on this link may ask for.
struct Call {
    organization_id: String,
    kind: TeamKind,
    /// A command's, and empty for the rest.
    client_id: String,
}

impl Call {
    fn asked_for(request: HubRequest) -> Option<Self> {
        let (kind, organization_id, client_id) = match request {
            HubRequest::TeamQueryV1 { organization_id } => {
                (TeamKind::Query, organization_id, String::new())
            }
            HubRequest::TeamCommandV1 {
                organization_id,
                client_id,
            } => (TeamKind::Command, organization_id, client_id),
            HubRequest::TeamJoinV1 { organization_id } => {
                (TeamKind::Join, organization_id, String::new())
            }
            HubRequest::TeamWatchV1 { organization_id } => {
                (TeamKind::Watch, organization_id, String::new())
            }
            // A phone's kinds, whoever asks.
            _ => return None,
        };
        Some(Self {
            organization_id,
            kind,
            client_id,
        })
    }
}

fn admit(gate: &dyn TeamGate, tls: &TlsConnection, call: &Call, token: &str) -> Admission {
    // Below 1.3 the exported value does not bind the token to the session.
    if tls.conn.protocol_version() != Some(rustls::ProtocolVersion::TLSv1_3) {
        return Admission::Unknown;
    }
    let session =
        match tls
            .conn
            .export_keying_material(SessionValue::default(), HELLO_EXPORTER_LABEL, None)
        {
            Ok(session) => session,
            Err(error) => {
                report(HubTrouble::TeamCallNotJudged, None, &error);
                return Admission::NotJudged;
            }
        };
    gate.admit(&TeamHello {
        organization_id: &call.organization_id,
        kind: call.kind,
        token,
        session: &session,
    })
}

/// The frames of one call, in their order. `None` when the connection broke off
/// or a side broke a bound.
fn exchange(
    tls: &mut TlsConnection,
    caller: &mut dyn TeamCaller,
    call: &Call,
    connection: &ConnectionRegistration,
    clocks: Clocks,
) -> Option<()> {
    if !write(tls, caller.open(), MAX_TEAM_SMALL_BYTES)? {
        return Some(());
    }
    // A removed device reads the log up to its removal, by a query, and is refused
    // anything else. One whose gate opened it all the same gets no further.
    if caller.place() == TeamPlace::Removed && call.kind != TeamKind::Query {
        return None;
    }
    match call.kind {
        TeamKind::Query => {
            let query = read(tls, MAX_TEAM_REQUEST_BYTES, connection)?;
            write(tls, caller.query(&query), MAX_TEAM_PAGE_BYTES)?;
        }
        TeamKind::Command => {
            let command = read(tls, MAX_TEAM_REQUEST_BYTES, connection)?;
            let attestation = read(tls, MAX_TEAM_SMALL_BYTES, connection)?;
            let reply = caller.command(&call.client_id, &command, &attestation);
            write(tls, reply, MAX_TEAM_REQUEST_BYTES)?;
        }
        TeamKind::Join => {
            let commit = read(tls, MAX_TEAM_SMALL_BYTES, connection)?;
            if write(tls, caller.commit(&commit), MAX_TEAM_REQUEST_BYTES)? {
                let request = read(tls, MAX_TEAM_REQUEST_BYTES, connection)?;
                write(tls, caller.request(&request), MAX_TEAM_SMALL_BYTES)?;
            }
        }
        TeamKind::Watch => {
            let watch = read(tls, MAX_TEAM_SMALL_BYTES, connection)?;
            match caller.watch(&watch) {
                Ok(mut events) => stream(tls, events.as_mut(), connection, clocks)?,
                Err(refused) => {
                    write(tls, Reply::Refused(refused), MAX_TEAM_REQUEST_BYTES)?;
                }
            }
        }
    }
    Some(())
}

/// Write what the gate has for a watch until it refuses. The connection's deadline
/// ends one whose client says nothing any more, whatever this waits for.
fn stream(
    tls: &mut TlsConnection,
    events: &mut dyn TeamEvents,
    connection: &ConnectionRegistration,
    clocks: Clocks,
) -> Option<()> {
    connection.allow(clocks.ping);
    loop {
        let wait = if connection.is_ending() {
            Duration::ZERO
        } else {
            clocks.quiet
        };
        let mut told = events.next(wait);
        // Again after the wait and before anything is written: what came of the wait may
        // be from after the member's removal. All that is still to be said is why.
        if connection.is_ending() && matches!(told, Reply::Frame(_)) {
            told = events.next(Duration::ZERO);
            if matches!(told, Reply::Frame(_)) {
                return None;
            }
        }
        if !write(tls, told, MAX_WATCHED_BYTES)? {
            return Some(());
        }
        if heard(tls)? {
            connection.allow(clocks.ping);
        }
    }
}

/// Whether the client said something since the last time, without waiting for it.
/// All it has to say is `ping`, so what it says is not read. `None` once it has left.
fn heard(tls: &mut TlsConnection) -> Option<bool> {
    tls.sock.set_nonblocking(true).ok()?;
    let mut heard = Some(false);
    let mut said = [0; 1024];
    // Bounded, so that a client that never stops does not hold up its own events.
    for _ in 0..16 {
        match tls.read(&mut said) {
            Ok(0) => heard = None,
            Ok(_) => {
                heard = Some(true);
                continue;
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            Err(_) => heard = None,
        }
        break;
    }
    tls.sock.set_nonblocking(false).ok()?;
    heard
}

/// The client's next frame, unless its device was removed meanwhile. Nothing more of
/// such a device reaches the gate.
fn read(
    tls: &mut TlsConnection,
    limit: usize,
    connection: &ConnectionRegistration,
) -> Option<Vec<u8>> {
    let frame = frame::read_bytes(tls, limit).ok()?;
    (!connection.is_ending()).then_some(frame)
}

/// Write the host's frame, and say whether the call goes on after it.
fn write(tls: &mut TlsConnection, reply: Reply, limit: usize) -> Option<bool> {
    let (body, limit, goes_on) = match reply {
        Reply::Frame(body) => (body, limit, true),
        Reply::Refused(body) => (body, MAX_TEAM_REQUEST_BYTES, false),
    };
    let framed = match frame::encode_bytes(&body, limit) {
        Ok(framed) => framed,
        Err(error) => {
            report(HubTrouble::FrameNotSent("team"), None, &error);
            return None;
        }
    };
    tls.write_all(&framed).and_then(|()| tls.flush()).ok()?;
    Some(goes_on)
}

/// How long [`end_in_order`] drains unread bytes from a peer after flushing
/// `close_notify`, so a socket close with unread client bytes does not send a
/// TCP reset that overtakes a final refusal frame (such as `revoked`).
const CLOSE_DRAIN_TIMEOUT: Duration = Duration::from_secs(1);

/// Maximum bytes [`end_in_order`] drains before closing the socket, so a peer
/// that keeps streaming cannot pin the connection thread.
const MAX_CLOSE_DRAIN_BYTES: usize = MAX_TEAM_REQUEST_BYTES * 2;

/// Close the session with TLS's closing alert, which only this hub can send.
///
/// Before any frame it is the host's silence: a team hello that came whole and
/// proves nobody, or came below TLS 1.3. Nothing else may end that way before a
/// frame, because apps act on it.
///
/// Unread bytes from the peer are drained for a bounded time and byte count
/// before shutting down the write half and closing the socket. Draining before
/// `Shutdown::Write` keeps a relay pipe (`dure-relay`) open while the peer
/// finishes reading the refusal frame and `close_notify` and absorbs any
/// pipelined frames without a TCP reset discarding unread frames on Windows.
fn end_in_order(tls: &mut TlsConnection) {
    tls.conn.send_close_notify();
    // A caller who has left needs no answer.
    if tls.flush().is_ok() {
        drain_after_close_notify(&mut tls.sock, CLOSE_DRAIN_TIMEOUT, MAX_CLOSE_DRAIN_BYTES);
    }
    let _ = tls.sock.shutdown(Shutdown::Write);
}

fn drain_after_close_notify(socket: &mut TcpStream, timeout: Duration, max_bytes: usize) {
    let deadline = Instant::now() + timeout;
    let mut drained = 0;
    let mut sink = [0; 1024];
    while drained < max_bytes {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if left.is_zero() {
            break;
        }
        if socket.set_read_timeout(Some(left)).is_err() {
            break;
        }
        match socket.read(&mut sink) {
            Ok(0) => break,
            Ok(read) => drained = drained.saturating_add(read),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}

#[cfg(test)]
#[path = "team_gate_tests.rs"]
mod tests;
