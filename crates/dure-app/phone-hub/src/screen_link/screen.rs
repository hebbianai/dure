//! The screen's half of the link, in the desktop app.
//!
//! [`attach`] dials the hub and becomes its screen until either side ends it.
//! What the main window publishes goes out from a writer of its own, the
//! newest of each kind only, so publishing never waits for the hub. Each
//! question the hub asks is answered on a stream and a thread of its own.

use super::link_stream::LinkStream;
use super::wire::{self, Detached, FromScreen, Greeting, Refusal, Stream, ToScreen};
use super::{ScreenKind, UntilStream};
use crate::alerts::AlertRules;
use crate::box_access::BoxAccess;
use crate::folder_questions::by_place;
use crate::host::ListedBox;
use crate::layout::SidebarLayout;
use crate::permission::PhonePermission;
use crate::roundtrip::ROUND_TRIP_DEADLINE;
use crate::terminal_width::Snapshot;
use crate::trouble::{HubTrouble, report};
use dure_hub_protocol::folder_question::HubFolderQuestion;
use dure_hub_protocol::frame::{self, FrameError};
use dure_hub_protocol::launch_offer::HubLaunchOffer;
use dure_hub_protocol::ssh_key_ask::HubSshKeyAsk;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{self, Write as _};
use std::net::Shutdown;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long the hub may take to greet.
const GREETING_LIMIT: Duration = Duration::from_secs(5);

/// How the screen reaches the hub's socket. Its path can change while the hub
/// runs, so the app reads it again when a dial fails and dials once more.
pub trait Dial: Send + Sync + 'static {
    fn dial(&self) -> io::Result<LinkStream>;
}

/// A socket whose path may change while the hub runs: it lives under a short
/// alias the system may clear away. A dial that fails asks where it is now,
/// then dials once more.
pub struct Address<F> {
    path: Mutex<PathBuf>,
    again: F,
}

impl<F> Address<F> {
    /// `again` reads the path afresh, on the thread that dials.
    pub fn new(path: PathBuf, again: F) -> Self {
        Self {
            path: Mutex::new(path),
            again,
        }
    }
}

impl<F: Fn() -> Option<PathBuf> + Send + Sync + 'static> Dial for Address<F> {
    fn dial(&self) -> io::Result<LinkStream> {
        let known = self.path.lock().unwrap_or_else(|e| e.into_inner()).clone();
        LinkStream::connect(known).or_else(|error| {
            let now = (self.again)().ok_or(error)?;
            let stream = LinkStream::connect(&now)?;
            *self.path.lock().unwrap_or_else(|e| e.into_inner()) = now;
            Ok(stream)
        })
    }
}

/// What this screen answers, and what it is told.
pub trait Answers: Send + Sync + 'static {
    /// The kinds it answers, by their names on the wire.
    fn serves(&self) -> Vec<String>;

    /// Answer one question of the kind `serves` on a stream of its own, on a
    /// thread of its own. The stream closes when this returns and drops it.
    fn answer(&self, serves: &str, stream: LinkStream);

    /// The sessions of one remote box of this screen's layout, within
    /// `within`, with the account it read them as, or why they could not be
    /// read. On a thread of its own.
    fn remote_rows(&self, host_id: &str, within: Duration) -> Result<ListedBox, String>;

    /// The phones' terminal widths, now.
    fn terminal_widths(&self, snapshot: Snapshot);
}

/// Why this app did not become the hub's screen.
#[derive(Debug)]
pub enum AttachError {
    Refused(Refusal),
    /// No hub answered.
    Unreachable(String),
}

/// How an attachment ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// The hub said why.
    Detached(Detached),
    /// The stream closed: the hub is gone, or this app let go.
    Closed,
}

/// This app while it is the hub's screen. Dropping it lets go.
#[derive(Debug)]
pub struct Attachment {
    control: LinkStream,
    published: Arc<Published>,
}

/// Become the screen of the hub behind `dial`.
///
/// `ended` is called once, when the attachment has ended. A hub that has a
/// newer screen of this channel ends the older one, so it can come after
/// another attachment of the same app has begun.
pub fn attach(
    dial: Arc<dyn Dial>,
    channel: &str,
    generation: &str,
    answers: Arc<dyn Answers>,
    ended: impl FnOnce(Ended) + Send + 'static,
) -> Result<Attachment, AttachError> {
    let unreachable = |error: &dyn std::fmt::Display| AttachError::Unreachable(error.to_string());
    let stream = dial.dial().map_err(|error| unreachable(&error))?;
    let mut greeting = UntilStream::new(stream, Instant::now() + GREETING_LIMIT);
    let hello = wire::encode_hello(Stream::Control {
        channel: channel.to_string(),
        generation: generation.to_string(),
        serves: answers.serves(),
    })
    .map_err(|error| unreachable(&error))?;
    greeting
        .write_all(&hello)
        .map_err(|error| unreachable(&error))?;
    let attach_id = match frame::read(&mut greeting, wire::MAX_CONTROL_BYTES) {
        Ok(Greeting::Welcome { attach_id, .. }) => attach_id,
        Ok(Greeting::Refused { code }) => return Err(AttachError::Refused(code)),
        Err(error) => return Err(unreachable(&error)),
    };
    let reader = greeting
        .into_unbounded()
        .map_err(|error| unreachable(&error))?;
    let control = reader.try_clone().map_err(|error| unreachable(&error))?;
    let writer = reader.try_clone().map_err(|error| unreachable(&error))?;
    let published = Arc::new(Published::default());
    let attachment = Attachment {
        control,
        published: Arc::clone(&published),
    };
    // Dropping the attachment on the way out lets go of the hub again.
    std::thread::Builder::new()
        .spawn({
            let published = Arc::clone(&published);
            move || published.write(writer)
        })
        .map_err(|error| unreachable(&error))?;
    std::thread::Builder::new()
        .spawn(move || {
            let how = listen(reader, &dial, &attach_id, &answers, &published);
            published.close();
            ended(how);
        })
        .map_err(|error| unreachable(&error))?;
    Ok(attachment)
}

impl Attachment {
    /// Tell the hub the sidebar the main window published, each remote box by
    /// its id and name only: while this screen is attached the hub asks it to
    /// reach a box by its id ([`ScreenBoxes`](super::remote_boxes::ScreenBoxes)).
    /// Beside it goes what the hub may know to reach a box once the screen is
    /// gone ([`BoxAccess`]), which holds no secret and no name of one.
    pub fn publish_layout(&self, mut layout: SidebarLayout) {
        let box_access = BoxAccess::of_layout(&layout);
        for host in &mut layout.remote_hosts {
            host.ssh = None;
        }
        self.published
            .change(|waiting| waiting.layout = Some((layout, box_access)));
    }

    /// Tell the hub where a phone may start an agent.
    pub fn publish_launch_offer(&self, offer: HubLaunchOffer) {
        self.published.change(|waiting| waiting.offer = Some(offer));
    }

    /// Tell the hub the person's alert rules.
    pub fn publish_alert_rules(&self, rules: AlertRules) {
        self.published.change(|waiting| waiting.rules = Some(rules));
    }

    /// Tell the hub every server key that waits on the person.
    pub fn publish_ssh_key_asks(&self, asks: Vec<HubSshKeyAsk>) {
        self.published
            .change(|waiting| waiting.key_asks = Some(asks));
    }

    /// Tell the hub every start that waits for the person to trust its folder.
    pub fn publish_folder_questions(&self, questions: Vec<HubFolderQuestion>) {
        self.published
            .change(|waiting| waiting.folder_questions = Some(questions));
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        self.published.close();
        let _ = self.control.shutdown(Shutdown::Both);
    }
}

/// Follow the control stream until it ends.
fn listen(
    mut reader: LinkStream,
    dial: &Arc<dyn Dial>,
    attach_id: &str,
    answers: &Arc<dyn Answers>,
    published: &Arc<Published>,
) -> Ended {
    let mut how = Ended::Closed;
    while let Ok(bytes) = frame::read_bytes(&mut reader, wire::MAX_CONTROL_BYTES) {
        let Ok(message) = serde_json::from_slice::<ToScreen>(&bytes) else {
            continue;
        };
        match message {
            ToScreen::TerminalWidths { snapshot } => answers.terminal_widths(snapshot),
            ToScreen::Open { stream_id, serves } => {
                let (dial, answers) = (Arc::clone(dial), Arc::clone(answers));
                let hello = wire::encode_hello(Stream::Request {
                    attach_id: attach_id.to_string(),
                    stream_id,
                });
                // A question that gets no thread or no stream is answered by the
                // hub, once its wait for this dial is over.
                let _ = std::thread::Builder::new().spawn(move || {
                    if let (Ok(mut stream), Ok(hello)) = (dial.dial(), hello)
                        && stream.write_all(&hello).is_ok()
                    {
                        answers.answer(&serves, stream);
                    }
                });
            }
            ToScreen::Detached { reason } => {
                how = Ended::Detached(reason);
                break;
            }
            ToScreen::RemoteRowsAsk {
                id,
                host_id,
                within_ms,
            } => {
                let (answers, published) = (Arc::clone(answers), Arc::clone(published));
                // As above: without a thread the hub's wait ends by itself.
                let _ = std::thread::Builder::new().spawn(move || {
                    let listed = answers.remote_rows(&host_id, Duration::from_millis(within_ms));
                    published.change(|waiting| {
                        waiting.rows.push_back(FromScreen::listed(id, listed));
                    });
                });
            }
            ToScreen::Unknown => {}
        }
    }
    let _ = reader.shutdown(Shutdown::Both);
    how
}

/// What waits to be written to the hub: the newest of what was published, and
/// each box's rows.
#[derive(Debug, Default)]
struct Published {
    waiting: Mutex<Waiting>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct Waiting {
    layout: Option<(SidebarLayout, Vec<BoxAccess>)>,
    offer: Option<HubLaunchOffer>,
    rules: Option<AlertRules>,
    key_asks: Option<Vec<HubSshKeyAsk>>,
    folder_questions: Option<Vec<HubFolderQuestion>>,
    /// Answers a phone waits for, so they go first.
    rows: VecDeque<FromScreen>,
    closed: bool,
}

impl Published {
    fn change(&self, change: impl FnOnce(&mut Waiting)) {
        change(
            &mut self
                .waiting
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        );
        self.changed.notify_one();
    }

    fn close(&self) {
        self.change(|waiting| waiting.closed = true);
    }

    fn next(&self) -> Option<FromScreen> {
        let mut waiting = self
            .waiting
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            if waiting.closed {
                return None;
            }
            if let Some(rows) = waiting.rows.pop_front() {
                return Some(rows);
            }
            if let Some((layout, box_access)) = waiting.layout.take() {
                return Some(FromScreen::Layout { layout, box_access });
            }
            if let Some(offer) = waiting.offer.take() {
                return Some(FromScreen::LaunchOffer { offer });
            }
            if let Some(asks) = waiting.key_asks.take() {
                return Some(FromScreen::SshKeyAsks { asks });
            }
            if let Some(questions) = waiting.folder_questions.take() {
                let (questions, on_servers) = by_place(questions);
                return Some(FromScreen::FolderQuestions {
                    questions,
                    on_servers,
                });
            }
            if let Some(rules) = waiting.rules.take() {
                return Some(FromScreen::AlertRules { rules });
            }
            waiting = self
                .changed
                .wait(waiting)
                .unwrap_or_else(|error| error.into_inner());
        }
    }

    fn write(&self, mut stream: LinkStream) {
        while let Some(message) = self.next() {
            match encode(message) {
                Ok(framed) if stream.write_all(&framed).is_ok() => {}
                Ok(_) => break,
                // A layout past the limit is left out; the hub keeps the last.
                Err(error) => report(HubTrouble::FrameNotSent("change"), None, &error),
            }
        }
    }
}

/// A message as the hub reads it. A layout that is past the limit only with how
/// to reach its remote boxes goes without: the hub then reaches none by itself,
/// and has the sidebar as it is.
fn encode(message: FromScreen) -> Result<Vec<u8>, FrameError> {
    let whole = frame::encode(&message, wire::MAX_CONTROL_BYTES);
    match (whole, message) {
        (Err(_), FromScreen::Layout { layout, box_access }) if !box_access.is_empty() => {
            let box_access = Vec::new();
            frame::encode(
                &FromScreen::Layout { layout, box_access },
                wire::MAX_CONTROL_BYTES,
            )
        }
        (whole, _) => whole,
    }
}

/// The question on a stream the hub asked for, and the stream to answer it on.
/// None when none came in time.
pub(super) fn read_question<Q: DeserializeOwned>(stream: LinkStream) -> Option<(Q, UntilStream)> {
    let mut stream = UntilStream::new(stream, Instant::now() + ROUND_TRIP_DEADLINE);
    let question = frame::read(&mut stream, wire::MAX_REQUEST_BYTES).ok()?;
    Some((question, stream))
}

/// Refuse a [`wire::OLDER_SESSION_FILE`] question with `detail`: a hub that
/// predates saving pastes itself still asks the screen to save an older
/// phone's file, which no screen does now (#1779). The question is read off
/// without being kept, so the hub reads the answer and the phone hears why.
pub fn refuse_older_session_file(stream: LinkStream, detail: &str) {
    use dure_hub_protocol::session_file::{MAX_RESULT_BYTES, SessionFileResult};
    use std::io::Read as _;
    let mut stream = UntilStream::new(stream, Instant::now() + ROUND_TRIP_DEADLINE);
    let mut prefix = [0_u8; 4];
    if stream.read_exact(&mut prefix).is_err() {
        return;
    }
    let length = u64::from(u32::from_be_bytes(prefix));
    if length > wire::MAX_OLDER_SESSION_FILE_BYTES as u64 {
        return;
    }
    let read = io::copy(&mut (&mut stream).take(length), &mut io::sink());
    if read.ok() != Some(length) {
        return;
    }
    if let Ok(framed) = frame::encode(&SessionFileResult::refused(detail), MAX_RESULT_BYTES) {
        let _ = stream.write_all(&framed);
    }
}

/// Answer one round trip: read its question, ask for the answer within the time
/// the hub gives, and write it. The question is the JSON the main window gets.
pub fn answer_round_trip<T: ScreenKind>(
    stream: LinkStream,
    ask: impl FnOnce(Value, Duration, &PhonePermission) -> T,
) {
    let mut stream = UntilStream::new(stream, Instant::now() + ROUND_TRIP_DEADLINE);
    let Ok(question) =
        frame::read::<wire::RoundTripRequest<Value>, _>(&mut stream, T::MAX_REQUEST_BYTES)
    else {
        return;
    };
    let within = Duration::from_millis(question.answer_within_ms);
    let permission = stream.permission();
    if let Ok(framed) = ask(question.request, within, &permission).encode_answer() {
        let _ = stream.write_all(&framed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sidebar goes on whole without how its boxes are reached, where only
    /// that takes the message past the limit.
    #[test]
    fn a_sidebar_past_the_limit_goes_without_how_its_boxes_are_reached() {
        let told = |order: usize| {
            let layout = SidebarLayout {
                desktop_order: vec!["x".repeat(order)],
                ..SidebarLayout::default()
            };
            let vault = serde_json::json!({ "id": "vault", "auth": "password" });
            let box_access = vec![serde_json::from_value(vault).unwrap()];
            let framed = encode(FromScreen::Layout { layout, box_access }).ok()?;
            let mut framed = framed.as_slice();
            match frame::read(&mut framed, wire::MAX_CONTROL_BYTES).unwrap() {
                FromScreen::Layout { layout, box_access } => {
                    assert_eq!(layout.desktop_order[0].len(), order);
                    Some(box_access.len())
                }
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(told(10), Some(1));
        // Room for the sidebar alone, then not even for that.
        let alone = FromScreen::Layout {
            layout: SidebarLayout {
                desktop_order: vec![String::new()],
                ..SidebarLayout::default()
            },
            box_access: Vec::new(),
        };
        let room = wire::MAX_CONTROL_BYTES - serde_json::to_vec(&alone).unwrap().len();
        assert_eq!(told(room), Some(0));
        assert_eq!(told(room + 1), None);
    }
}
