//! The hub's half of the screen link.
//!
//! The process that hosts the hub binds the socket and gives each accepted
//! connection to [`HubLink::serve`], on a thread of its own.
//!
//! # One screen at a time
//!
//! The control stream of the current screen is its presence. A newer screen of
//! the same channel replaces it, which is the app after a restart. When a
//! screen leaves, every question it was asked is answered at once, and what it
//! published is the host's to keep or drop ([`Published`]).
//!
//! # Nothing here waits on the screen
//!
//! Its control stream has a reader, which only hands on what arrives, and a
//! writer with a queue of its own. A screen that stops reading is let go after
//! [`CONTROL_WRITE_LIMIT`].

use super::link_stream::LinkStream;
use super::wire::{self, Detached, FromScreen, Greeting, HelloError, Refusal, Stream, ToScreen};
use super::{ScreenKind, UntilStream};
use crate::alerts::AlertRules;
use crate::box_access::BoxAccess;
use crate::host::ListedBox;
use crate::permission::{Asks, PhonePermission};
use crate::roundtrip::Deliver;
use crate::terminal_width::TerminalWidths;
use dure_hub_protocol::frame::{self, FrameError};
use dure_hub_protocol::launch_offer::HubLaunchOffer;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::marker::PhantomData;
use std::net::Shutdown;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// How long a connection may take to say what it is.
pub(super) const HELLO_LIMIT: Duration = Duration::from_secs(2);
/// How many may be about to say it.
pub(super) const MAX_UNNAMED: usize = 16;
/// How long the screen may take to dial a stream it was asked for.
const DIAL_LIMIT: Duration = Duration::from_secs(2);
/// Two for each of the relay's eight phone connections.
const MAX_REQUEST_STREAMS: usize = 16;
/// A screen that does not read a control message in this long is let go.
const CONTROL_WRITE_LIMIT: Duration = Duration::from_secs(5);
/// What the hub keeps of a question's time to pass the answer on.
const ANSWER_MARGIN: Duration = Duration::from_millis(250);

/// What the hub's host does with what the screen publishes. The link calls
/// these under its own lock, in the order screens come and go, so the host
/// never hears from a screen after it heard that the screen left. They store
/// and return, and never call back into the link: until one returns, the link
/// waits.
pub trait Published: Send + Sync {
    /// The sidebar, and how to reach its remote boxes without this screen.
    /// Both replace what was told before.
    fn layout(&self, layout: crate::layout::SidebarLayout, box_access: Vec<BoxAccess>);
    fn launch_offer(&self, offer: HubLaunchOffer);
    /// The person's alert rules. They stay when the screen leaves.
    fn alert_rules(&self, rules: AlertRules);
    /// Every server key that waits on the person. They go when the screen
    /// leaves, since only the app answers them.
    fn ssh_key_asks(&self, asks: Vec<dure_hub_protocol::ssh_key_ask::HubSshKeyAsk>);
    /// Every start that waits for the person to trust its folder. They go as
    /// the keys do.
    fn folder_questions(
        &self,
        questions: Vec<dure_hub_protocol::folder_question::HubFolderQuestion>,
    );
    /// The screen left. What it published no longer follows the desktop.
    fn screen_left(&self);
}

pub struct HubLink {
    /// The backend generation a screen must have read this socket's path from.
    generation: String,
    published: Arc<dyn Published>,
    widths: Arc<TerminalWidths>,
    write_limit: Duration,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The channel whose screen may attach. None: the hub has no home yet.
    owner: Option<String>,
    closed: bool,
    /// While above zero, questions are answered at once ([`HubLink::hold`]).
    held: usize,
    unnamed: usize,
    next_id: u64,
    current: Option<Arc<Screen>>,
}

impl State {
    fn name(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}-{}", self.next_id)
    }

    fn is_current(&self, screen: &Arc<Screen>) -> bool {
        self.current
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, screen))
    }
}

impl HubLink {
    #[must_use]
    pub fn new(
        generation: String,
        published: Arc<dyn Published>,
        widths: Arc<TerminalWidths>,
    ) -> Arc<Self> {
        Self::with_write_limit(generation, published, widths, CONTROL_WRITE_LIMIT)
    }

    pub(super) fn with_write_limit(
        generation: String,
        published: Arc<dyn Published>,
        widths: Arc<TerminalWidths>,
        write_limit: Duration,
    ) -> Arc<Self> {
        let link = Arc::new(Self {
            generation,
            published,
            widths: Arc::clone(&widths),
            write_limit,
            state: Mutex::default(),
        });
        let told = Arc::downgrade(&link);
        widths.set_publisher(Arc::new(move |_| {
            if let Some(screen) = told.upgrade().and_then(|link| link.current()) {
                screen.outbox.tell_widths();
            }
        }));
        link
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn current(&self) -> Option<Arc<Screen>> {
        self.state().current.clone()
    }

    #[must_use]
    pub fn attached(&self) -> bool {
        self.state().current.is_some()
    }

    /// Whose screen may attach. One that is attached for another channel goes.
    pub fn set_owner(&self, owner: Option<String>) {
        let gone = {
            let mut state = self.state();
            let gone =
                self.take_screen(&mut state, |screen| Some(&screen.channel) != owner.as_ref());
            state.owner = owner;
            gone
        };
        let_go(gone);
    }

    /// Answer every waiting question at once, and every new one, until the
    /// guard is dropped. The screen stays attached.
    ///
    /// Stopping the relay link waits for the threads that serve phones, and
    /// those may be waiting for the screen.
    #[must_use]
    pub fn hold(self: &Arc<Self>) -> Held {
        let current = {
            let mut state = self.state();
            state.held += 1;
            state.current.clone()
        };
        if let Some(screen) = current {
            screen.end_requests();
        }
        Held(Arc::clone(self))
    }

    /// Let the screen go and take no other. Every waiting question is answered
    /// at once.
    pub fn close(&self) {
        let gone = {
            let mut state = self.state();
            state.closed = true;
            self.take_screen(&mut state, |_| true)
        };
        let_go(gone);
    }

    /// Take the screen out of `current` when `goes` says so, and tell the host
    /// it left under the same lock: what it published never lands after that,
    /// and what a newer screen publishes never lands before it.
    fn take_screen(
        &self,
        state: &mut State,
        goes: impl FnOnce(&Arc<Screen>) -> bool,
    ) -> Option<Arc<Screen>> {
        let gone = state.current.take_if(|screen| goes(screen))?;
        self.published.screen_left();
        Some(gone)
    }

    /// Serve one accepted connection until it ends. The host has checked that
    /// the peer is this user.
    pub fn serve(self: &Arc<Self>, stream: LinkStream) {
        {
            let mut state = self.state();
            if state.unnamed >= MAX_UNNAMED {
                return;
            }
            state.unnamed += 1;
        }
        let mut greeted = UntilStream::new(stream, Instant::now() + HELLO_LIMIT);
        let hello = wire::read_hello(&mut greeted);
        self.state().unnamed -= 1;
        match hello {
            Ok(Stream::Control {
                channel,
                generation,
                serves,
            }) => match self.admit(&channel, &generation) {
                Ok(()) => self.serve_control(greeted, channel, serves),
                Err(code) => refuse(greeted, code),
            },
            Ok(Stream::Request {
                attach_id,
                stream_id,
            }) => {
                // A stream nobody asked for, or too late, is closed unanswered.
                if let Some(screen) = self.current().filter(|s| s.attach_id == attach_id)
                    && let Ok(stream) = greeted.into_unbounded()
                {
                    screen.dialed(&stream_id, stream);
                }
            }
            Err(HelloError::UnsupportedVersion(_)) => refuse(greeted, Refusal::VersionUnsupported),
            Err(HelloError::Frame(_)) => {}
        }
    }

    fn admit(&self, channel: &str, generation: &str) -> Result<(), Refusal> {
        let state = self.state();
        if state.closed {
            Err(Refusal::NotHosting)
        } else if generation != self.generation {
            Err(Refusal::GenerationMismatch)
        } else if state.owner.as_deref() != Some(channel) {
            Err(Refusal::NotOwner)
        } else {
            Ok(())
        }
    }

    fn serve_control(self: &Arc<Self>, greeted: UntilStream, channel: String, serves: Vec<String>) {
        let Ok(mut reader) = greeted.into_unbounded() else {
            return;
        };
        let (Ok(writer), Ok(control)) = (reader.try_clone(), reader.try_clone()) else {
            return;
        };
        let (screen, replaced) = {
            let mut state = self.state();
            // The owner or the hub may have gone since the hello was admitted.
            if state.closed || state.owner.as_ref() != Some(&channel) {
                let code = if state.closed {
                    Refusal::NotHosting
                } else {
                    Refusal::NotOwner
                };
                drop(state);
                refuse(UntilStream::new(writer, Instant::now() + HELLO_LIMIT), code);
                return;
            }
            let screen = Arc::new(Screen {
                attach_id: state.name("attach"),
                channel,
                serves: serves.into_iter().collect(),
                control,
                outbox: Outbox::default(),
                requests: Mutex::default(),
            });
            let replaced = state.current.replace(Arc::clone(&screen));
            (screen, replaced)
        };
        if let Some(replaced) = replaced {
            // The new screen publishes for itself: nothing to take back.
            replaced.detach(Some(Detached::Replaced));
        }
        screen.outbox.greet(Greeting::Welcome {
            screen_link_version: wire::VERSION,
            attach_id: screen.attach_id.clone(),
        });
        let writing = std::thread::Builder::new().spawn({
            let screen = Arc::clone(&screen);
            let link = Arc::clone(self);
            move || screen.write_control(writer, &link.widths, link.write_limit)
        });
        if writing.is_err() {
            // Nobody would greet it. The reader below ends at once.
            let _ = screen.control.shutdown(Shutdown::Both);
        }
        while let Ok(bytes) = frame::read_bytes(&mut reader, wire::MAX_CONTROL_BYTES) {
            // What this build cannot read is a later screen's, or broken. It
            // is left out; the stream itself is still in step.
            let Ok(message) = serde_json::from_slice::<FromScreen>(&bytes) else {
                continue;
            };
            // Checked and handed on under one lock: a screen let go meanwhile
            // has its last word refused, not kept after it left.
            let state = self.state();
            if !state.is_current(&screen) {
                break;
            }
            match message {
                FromScreen::Layout { layout, box_access } => {
                    self.published.layout(layout, box_access);
                }
                FromScreen::LaunchOffer { offer } => self.published.launch_offer(offer),
                FromScreen::AlertRules { rules } => self.published.alert_rules(rules),
                FromScreen::SshKeyAsks { asks } => self.published.ssh_key_asks(asks),
                FromScreen::FolderQuestions {
                    mut questions,
                    on_servers,
                } => {
                    questions.extend(on_servers);
                    self.published.folder_questions(questions);
                }
                FromScreen::RemoteRows { id, rows, account } => {
                    screen.listed(&id, rows.read_as(account));
                }
                FromScreen::Unknown => {}
            }
        }
        self.take_screen(&mut self.state(), |current| Arc::ptr_eq(current, &screen));
        screen.detach(None);
        if let Ok(writing) = writing {
            let _ = writing.join();
        }
    }

    /// The screen to ask now, and a name for the question.
    fn to_ask(&self, prefix: &str) -> Option<(Arc<Screen>, String)> {
        let mut state = self.state();
        if state.held > 0 {
            return None;
        }
        let screen = state.current.clone()?;
        Some((screen, state.name(prefix)))
    }

    /// Whether a question that is expected by now can still be asked. `hold`
    /// and a detach end everything that is expected; one that came before this
    /// question was did not end it.
    fn still_asks(&self, screen: &Arc<Screen>) -> bool {
        let state = self.state();
        state.held == 0 && state.is_current(screen)
    }

    /// Whether the screen attached now answers `serves`.
    pub(crate) fn serves(&self, serves: &str) -> bool {
        self.state()
            .current
            .as_ref()
            .is_some_and(|screen| screen.serves.contains(serves))
    }

    /// Ask the screen for a stream that answers `serves`, to be used until
    /// `until`. None when no screen will: the question was not handed over.
    ///
    /// A question that writes for a phone is not asked once its permission ended, and it
    /// is closed then, which is how the screen hears of it ([`UntilStream::permission`]).
    pub fn open(&self, serves: &str, until: Instant, asks: Asks<'_>) -> Option<RequestStream> {
        self.open_for(serves, &[], until, asks).ok()
    }

    /// Like [`Self::open`], checking `serves` and every `required` capability on
    /// the exact screen that opens the stream so a reconnect cannot slip an
    /// older screen past a prior `serves` check (#4837).
    fn open_for(
        &self,
        serves: &str,
        required: &[&str],
        until: Instant,
        asks: Asks<'_>,
    ) -> Result<RequestStream, Unanswered> {
        if !asks.may_go_on() {
            return Err(Unanswered::NotAsked);
        }
        let (screen, stream_id) = self.to_ask("stream").ok_or(Unanswered::NotAsked)?;
        if !screen.serves.contains(serves) {
            return Err(Unanswered::Unsupported);
        }
        if !required.iter().all(|cap| screen.serves.contains(*cap)) {
            return Err(Unanswered::MissingCapability);
        }
        let (dialed, dial) = sync_channel(1);
        if !screen.expect(&stream_id, dialed) {
            return Err(Unanswered::NotAsked);
        }
        // From here on the stream is given back, whatever happens.
        let mut asked = RequestStream {
            stream: None,
            permission: asks.permission(),
            stream_id: stream_id.clone(),
            screen: Arc::downgrade(&screen),
        };
        if !self.still_asks(&screen) {
            return Err(Unanswered::NotAsked);
        }
        screen.outbox.tell(ToScreen::Open {
            stream_id,
            serves: serves.to_string(),
        });
        let dial_until = until.min(Instant::now() + DIAL_LIMIT);
        let stream = dial
            .recv_timeout(dial_until.saturating_duration_since(Instant::now()))
            .map_err(|_| Unanswered::NotAsked)?;
        asked.stream = Some(UntilStream::new(stream, until));
        Ok(asked)
    }

    /// Ask the screen one question of the kind `serves`, and read its JSON
    /// answer by `until`. `question` is given the time the screen has. The
    /// stream comes back with the answer, for a kind that goes on after it.
    pub(super) fn ask<A: DeserializeOwned>(
        &self,
        serves: &str,
        until: Instant,
        asks: Asks<'_>,
        question: impl FnOnce(u64) -> Result<Vec<u8>, FrameError>,
        max_answer_bytes: usize,
    ) -> Result<(A, RequestStream), Unanswered> {
        self.ask_requiring(serves, &[], until, asks, question, max_answer_bytes)
    }

    /// Like [`Self::ask`], also requiring every capability in `required` on the
    /// exact screen that opens the stream.
    pub(super) fn ask_requiring<A: DeserializeOwned>(
        &self,
        serves: &str,
        required: &[&str],
        until: Instant,
        asks: Asks<'_>,
        question: impl FnOnce(u64) -> Result<Vec<u8>, FrameError>,
        max_answer_bytes: usize,
    ) -> Result<(A, RequestStream), Unanswered> {
        let mut stream = self.open_for(serves, required, until, asks)?;
        let framed = question(stream.answer_within_ms()).map_err(|_| Unanswered::NotAsked)?;
        stream
            .write_all(&framed)
            .map_err(|_| Unanswered::NotAsked)?;
        let answer = frame::read(&mut stream, max_answer_bytes).map_err(|_| Unanswered::Lost)?;
        Ok((answer, stream))
    }

    /// Ask the screen for the rows of the remote box `host_id`, by `until`.
    pub(super) fn remote_rows(
        &self,
        host_id: &str,
        until: Instant,
    ) -> Result<Result<ListedBox, String>, Unanswered> {
        let (screen, id) = self.to_ask("rows").ok_or(Unanswered::NotAsked)?;
        let (listed, rows) = sync_channel(1);
        if !screen.expect_rows(&id, listed) {
            return Err(Unanswered::NotAsked);
        }
        let answered = if self.still_asks(&screen) {
            let left = until.saturating_duration_since(Instant::now());
            screen.outbox.tell(ToScreen::RemoteRowsAsk {
                id: id.clone(),
                host_id: host_id.to_string(),
                within_ms: screens_share_ms(left),
            });
            rows.recv_timeout(left).map_err(|_| Unanswered::Lost)
        } else {
            Err(Unanswered::NotAsked)
        };
        screen.requests().rows.remove(&id);
        answered
    }
}

/// Why a question has no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unanswered {
    /// No screen took it, so nothing was done.
    NotAsked,
    /// The attached screen does not serve the base stream kind.
    Unsupported,
    /// The attached screen serves the base kind, but lacks a required capability.
    MissingCapability,
    /// The screen had it and left, or ran out of time. It may have acted.
    Lost,
}

/// What the screen gets of the time a question has left: less what the hub
/// needs to pass the answer on.
fn screens_share_ms(left: Duration) -> u64 {
    u64::try_from(left.saturating_sub(ANSWER_MARGIN).as_millis()).unwrap_or(u64::MAX)
}

/// Tell a screen the hub took out of `current` why it goes.
fn let_go(gone: Option<Arc<Screen>>) {
    if let Some(screen) = gone {
        screen.detach(Some(Detached::Closing));
    }
}

fn refuse(mut stream: UntilStream, code: Refusal) {
    if let Ok(framed) = frame::encode(&Greeting::Refused { code }, wire::MAX_REQUEST_BYTES) {
        let _ = stream.write_all(&framed);
    }
}

/// While it lives, the link answers every question itself ([`HubLink::hold`]).
pub struct Held(Arc<HubLink>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.state().held -= 1;
    }
}

/// One attached screen.
struct Screen {
    attach_id: String,
    channel: String,
    serves: HashSet<String>,
    /// To end the stream from outside its reader.
    control: LinkStream,
    outbox: Outbox,
    requests: Mutex<Requests>,
}

#[derive(Default)]
struct Requests {
    /// The screen left: no stream is expected any more.
    ended: bool,
    /// Asked for, not dialed yet.
    expected: HashMap<String, SyncSender<LinkStream>>,
    /// Dialed, and in use until the hub is done with it.
    open: HashMap<String, LinkStream>,
    /// Remote boxes asked for on the control stream, not listed yet.
    rows: HashMap<String, SyncSender<Result<ListedBox, String>>>,
}

impl Screen {
    fn requests(&self) -> MutexGuard<'_, Requests> {
        self.requests
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn expect(&self, stream_id: &str, dialed: SyncSender<LinkStream>) -> bool {
        let mut requests = self.requests();
        if requests.ended || requests.expected.len() + requests.open.len() >= MAX_REQUEST_STREAMS {
            return false;
        }
        requests.expected.insert(stream_id.to_string(), dialed);
        true
    }

    fn dialed(&self, stream_id: &str, stream: LinkStream) {
        let mut requests = self.requests();
        let (Some(dialed), Ok(handle)) = (requests.expected.remove(stream_id), stream.try_clone())
        else {
            return;
        };
        requests.open.insert(stream_id.to_string(), handle);
        if dialed.send(stream).is_err() {
            requests.open.remove(stream_id);
        }
    }

    fn expect_rows(&self, id: &str, listed: SyncSender<Result<ListedBox, String>>) -> bool {
        let mut requests = self.requests();
        if !requests.ended {
            requests.rows.insert(id.to_string(), listed);
        }
        !requests.ended
    }

    /// Rows nobody waits for any more are dropped.
    fn listed(&self, id: &str, rows: Result<ListedBox, String>) {
        if let Some(listed) = self.requests().rows.remove(id) {
            let _ = listed.try_send(rows);
        }
    }

    fn give_back(&self, stream_id: &str) {
        let mut requests = self.requests();
        requests.expected.remove(stream_id);
        if let Some(stream) = requests.open.remove(stream_id) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    /// End every request: the ones waiting for a dial or for rows, and the
    /// ones in use.
    fn end_requests(&self) {
        let mut requests = self.requests();
        requests.expected.clear();
        requests.rows.clear();
        for stream in requests.open.values() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    /// Let this screen go, saying why if there is something to say.
    fn detach(&self, reason: Option<Detached>) {
        self.requests().ended = true;
        self.end_requests();
        // A reason is the writer's to say, and it closes the stream after it.
        // That holds for one that waits already, too.
        let silent = reason.is_none();
        if self.outbox.finish(reason) && silent {
            let _ = self.control.shutdown(Shutdown::Both);
        }
    }

    /// Write what the hub tells this screen until it is let go, then close.
    fn write_control(&self, stream: LinkStream, widths: &TerminalWidths, limit: Duration) {
        let mut stream = UntilStream::new(stream, Instant::now());
        while let Some(next) = self.outbox.next() {
            let framed = match next {
                Next::Greeting(greeting) => frame::encode(&greeting, wire::MAX_CONTROL_BYTES),
                Next::Message(message) => frame::encode(&message, wire::MAX_CONTROL_BYTES),
                // Read now, so the newest is sent whatever happened meanwhile.
                Next::Widths => frame::encode(
                    &ToScreen::TerminalWidths {
                        snapshot: widths.snapshot(),
                    },
                    wire::MAX_CONTROL_BYTES,
                ),
            };
            stream.until = Instant::now() + limit;
            if framed.is_ok_and(|framed| stream.write_all(&framed).is_err()) {
                break;
            }
        }
        // Ends the reader too, which lets the screen go.
        let _ = self.control.shutdown(Shutdown::Both);
    }
}

/// What waits to be written to one screen. Widths never queue: one that waits
/// stands for all that follow.
#[derive(Default)]
struct Outbox {
    queue: Mutex<Queue>,
    filled: Condvar,
}

#[derive(Default)]
struct Queue {
    greeting: Option<Greeting>,
    messages: VecDeque<ToScreen>,
    widths: bool,
    finished: bool,
}

enum Next {
    Greeting(Greeting),
    Message(ToScreen),
    Widths,
}

impl Outbox {
    fn change(&self, change: impl FnOnce(&mut Queue)) {
        change(&mut self.queue.lock().unwrap_or_else(|error| error.into_inner()));
        self.filled.notify_one();
    }

    /// The greeting, and the widths the screen has to start from.
    fn greet(&self, greeting: Greeting) {
        self.change(|queue| {
            queue.greeting = Some(greeting);
            queue.widths = true;
        });
    }

    fn tell(&self, message: ToScreen) {
        self.change(|queue| {
            if !queue.finished {
                queue.messages.push_back(message);
            }
        });
    }

    fn tell_widths(&self) {
        self.change(|queue| queue.widths = true);
    }

    /// Nothing more is sent but the reason. False when that was settled before.
    fn finish(&self, reason: Option<Detached>) -> bool {
        let mut first = false;
        self.change(|queue| {
            if queue.finished {
                return;
            }
            first = true;
            queue.finished = true;
            queue.widths = false;
            queue.messages.clear();
            queue
                .messages
                .extend(reason.map(|reason| ToScreen::Detached { reason }));
        });
        first
    }

    /// The next thing to write, or `None` once there will be nothing more.
    fn next(&self) -> Option<Next> {
        let mut queue = self.queue.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            if let Some(greeting) = queue.greeting.take() {
                return Some(Next::Greeting(greeting));
            }
            if let Some(message) = queue.messages.pop_front() {
                return Some(Next::Message(message));
            }
            if queue.finished {
                return None;
            }
            if std::mem::take(&mut queue.widths) {
                return Some(Next::Widths);
            }
            queue = self
                .filled
                .wait(queue)
                .unwrap_or_else(|error| error.into_inner());
        }
    }
}

/// One stream the screen dialed for one question. Its reads and writes end by
/// the question's deadline, and dropping it ends it.
pub struct RequestStream {
    stream: Option<UntilStream>,
    permission: Option<PhonePermission>,
    stream_id: String,
    screen: Weak<Screen>,
}

impl RequestStream {
    /// What is left of the question's time, less what the hub needs to pass the
    /// answer on.
    #[must_use]
    pub fn answer_within_ms(&self) -> u64 {
        let left = self
            .stream
            .as_ref()
            .and_then(|stream| stream.left().ok())
            .unwrap_or_default();
        screens_share_ms(left)
    }

    /// The stream without the question's deadline, for what goes on after the
    /// answer. It ends when [`StaysOpen`] is dropped, and, as any request,
    /// when the screen leaves, the hub closes or the link is held.
    pub(super) fn stay_open(mut self) -> io::Result<(LinkStream, StaysOpen)> {
        let stream = self
            .stream
            .take()
            .ok_or(io::ErrorKind::NotConnected)?
            .into_unbounded()?;
        Ok((stream, StaysOpen { _request: self }))
    }

    fn stream(&mut self) -> io::Result<&mut UntilStream> {
        self.stream
            .as_mut()
            .ok_or_else(|| io::ErrorKind::NotConnected.into())
    }
}

/// Keeps a request's stream open ([`RequestStream::stay_open`]).
pub(super) struct StaysOpen {
    _request: RequestStream,
}

/// How often a question asks whether its permission still holds.
const PERMISSION_INTERVAL: Duration = Duration::from_millis(100);

fn waited(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

impl Read for RequestStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let Some(permission) = self.permission.clone() else {
            return self.stream()?.read(buffer);
        };
        // The answer may take the screen a while, in which the permission may end.
        loop {
            if !permission.holds() {
                let _ = self.stream()?.stream.shutdown(Shutdown::Both);
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            match self.stream()?.read_within(buffer, PERMISSION_INTERVAL) {
                Err(error) if waited(&error) && self.stream()?.left().is_ok() => {}
                read => return read,
            }
        }
    }
}

impl Write for RequestStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // It was asked before the screen dialed, which takes a moment. The screen acts
        // once it has the question whole.
        if let Some(permission) = &self.permission
            && !permission.holds()
        {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        self.stream()?.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream()?.flush()
    }
}

impl Drop for RequestStream {
    fn drop(&mut self) {
        if let Some(screen) = self.screen.upgrade() {
            screen.give_back(&self.stream_id);
        }
    }
}

/// Asks the screen one kind of round trip.
pub struct ScreenSink<T> {
    link: Arc<HubLink>,
    answers: PhantomData<fn() -> T>,
}

impl<T> ScreenSink<T> {
    #[must_use]
    pub fn new(link: Arc<HubLink>) -> Self {
        Self {
            link,
            answers: PhantomData,
        }
    }
}

impl<Q: Serialize, T: ScreenKind> Deliver<Q, T> for ScreenSink<T> {
    fn deliver(&self, request: Q, permission: &PhonePermission) -> T {
        let until = Instant::now() + T::DEADLINE;
        let Some(mut stream) = self.link.open(T::PREFIX, until, Asks::Writes(permission)) else {
            return T::undeliverable();
        };
        let question = wire::RoundTripRequest {
            answer_within_ms: stream.answer_within_ms(),
            request,
        };
        // The question is handed over once it is written whole. Before that
        // the screen did nothing; after it, it may have.
        let handed_over = frame::encode(&question, T::MAX_REQUEST_BYTES)
            .is_ok_and(|framed| stream.write_all(&framed).is_ok());
        if !handed_over {
            return T::undeliverable();
        }
        T::read_answer(&mut stream).unwrap_or_else(T::timed_out)
    }
}
