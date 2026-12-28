//! A process's one owner of watching provider transcripts: a view follows the
//! transcript it shows while the agent writes it. The OS reports each write
//! to the transcript's file, and each one tells the view that there is more
//! to read; the view reads it from where its newest read ended (on the
//! desktop, `read_provider_conversation_transcript`). Windows may defer a
//! notification until a writer closes. There the registry combines events
//! with one identity and length check per followed file every 500 ms.
//!
//! One thread owns one watcher for the whole process, made for the first follow
//! and dropped with the last. Each followed file is watched once, however
//! many views follow it, and each view's follow is a subscriber that belongs
//! to its window's page: a page that reloads, or a window that closes, ends
//! its follows, and a follow asked for by a page that has since reloaded is
//! refused. The file itself is watched, so a writer that keeps it open
//! (Codex) is reported write by write and its neighbours never are. Every
//! report checks the file's identity at the followed name, the same way on
//! every platform: another file there (one renamed over it) is watched
//! instead and reported as `replaced`, no file as `ended`. When the OS may
//! have dropped reports (a rescan, a watcher error), every follow is told
//! `replaced`. At capacity a new follow is refused, never a live one ended.
//!
//! A phone follows through the same registry ([`follow_for_phone`]), from
//! whichever process answers it: the phone hub, wherever it is hosted, and a
//! server's `hmux mobile-gateway` for a phone that reaches it over SSH. Its
//! follows belong to a page no window has, and each ends when the phone's
//! watch drops it. A window's page ends through [`end_page`], which the
//! desktop calls from its window lifecycle.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

use crate::{file_identity, reads_appended};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;

/// Backend observations share watches but never take a view's slot.
pub const COMPACTION_PAGE: &str = "#compaction";
const MAX_COMPACTION_FOLLOWS: usize = 128;

/// The most follows a process holds at once, across its windows and its
/// phones.
const MAX_FOLLOWS: usize = 64;

/// The page a phone's follows belong to. No window has this label (window
/// labels are made of alphanumerics, `-`, `/`, `:` and `_`), so it never
/// reloads or closes: each of its follows ends with the watch that holds it.
const PHONE_PAGE: &str = "#phone";

/// What a follow tells its view.
#[derive(Serialize, Clone, Copy, Debug, Eq, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FollowMessage {
    /// The provider wrote to the transcript: read what it appended.
    Changed,
    /// The transcript is another file now, or reports may have been lost:
    /// read it whole.
    Replaced,
    /// The transcript went away; nothing more is reported.
    Ended,
}

/// Why a follow did not start.
#[derive(Serialize, Clone, Debug, Eq, PartialEq)]
pub struct FollowError {
    pub code: &'static str,
    pub message: String,
}

impl FollowError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Where a follow's messages go: false once nobody receives them.
pub trait FollowSink: Send + 'static {
    fn deliver(&self, message: FollowMessage) -> bool;
}

impl FollowSink for Sender<FollowMessage> {
    fn deliver(&self, message: FollowMessage) -> bool {
        self.send(message).is_ok()
    }
}

/// The conversation a followed file holds.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct FollowedConversation {
    pub provider: String,
    pub conversation_id: String,
}

/// The page a follow is asked for from: its window and that window's page
/// generation (see [`page_generation`]).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FollowPage {
    pub window: String,
    pub generation: u64,
}

struct Subscriber {
    window: String,
    sink: Box<dyn FollowSink>,
}

struct Followed {
    conversation: FollowedConversation,
    /// The file at the followed name when it was last watched.
    identity: String,
    check: Option<WriteCheck>,
    subscribers: BTreeMap<u64, Subscriber>,
}

/// Windows reports a write only when the file is closed. Between its reports
/// the length says whether something was written. A report is passed on at once
/// and brings the length up to date, so one write is told once.
struct WriteCheck {
    length: u64,
    due: Instant,
}

const CHECK_INTERVAL: Duration = Duration::from_millis(500);

/// Read identity and length through the same handle. Keep neither the
/// handle nor a reader between observations, so the writer can replace it.
fn observe(path: &Path, check_writes: bool) -> std::io::Result<(String, Option<WriteCheck>)> {
    if !check_writes {
        return Ok((file_identity(path)?, None));
    }
    let file = same_file::Handle::from_path(path)?;
    let length = file.as_file().metadata()?.len();
    Ok((
        crate::handle_identity(&file),
        Some(WriteCheck {
            length,
            due: Instant::now() + CHECK_INTERVAL,
        }),
    ))
}

enum Command {
    Follow {
        path: PathBuf,
        conversation: FollowedConversation,
        page: FollowPage,
        sink: Box<dyn FollowSink>,
        reply: Sender<Result<u64, FollowError>>,
    },
    Unfollow {
        window: String,
        id: u64,
    },
    /// The window's page starts loading again (`reloaded`) or the window
    /// closed.
    EndPage {
        window: String,
        reloaded: bool,
    },
    PageGeneration {
        window: String,
        reply: Sender<u64>,
    },
    PathOf {
        conversation: FollowedConversation,
        reply: Sender<Option<PathBuf>>,
    },
    Event(notify::Result<notify::Event>),
}

fn registry() -> &'static Sender<Command> {
    static REGISTRY: OnceLock<Sender<Command>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let (sender, receiver) = mpsc::channel();
        let events = sender.clone();
        std::thread::Builder::new()
            .name("transcript-follows".into())
            .spawn(move || Registry::new(events, cfg!(windows)).run(receiver))
            .expect("spawn the transcript follow registry");
        sender
    })
}

fn unavailable() -> FollowError {
    FollowError::new(
        "transcript_follow_unavailable",
        "provider transcript follows are unavailable",
    )
}

/// The file a follow of `conversation` watches: its transcript, canonical,
/// wherever `find` finds the conversation's file now (each caller passes the
/// lookup over its own roots). A transcript only read whole (Pi's) is not
/// followed, and one its provider has not written yet is
/// `transcript_follow_not_found`.
pub fn transcript_path(
    conversation: &FollowedConversation,
    find: impl FnOnce(&str, &str) -> Result<PathBuf, String>,
) -> Result<PathBuf, FollowError> {
    if !reads_appended(&conversation.provider) {
        return Err(FollowError::new(
            "transcript_follow_unsupported",
            "this provider's transcript is only read whole",
        ));
    }
    find(&conversation.provider, &conversation.conversation_id)
        .and_then(|path| std::fs::canonicalize(path).map_err(|error| error.to_string()))
        .map_err(|message| FollowError::new("transcript_follow_not_found", message))
}

/// Starts following the file at `path` (canonical) for `page`. Returns the
/// follow's id for [`unfollow`].
pub fn follow(
    path: PathBuf,
    conversation: FollowedConversation,
    page: FollowPage,
    sink: impl FollowSink,
) -> Result<u64, FollowError> {
    let (reply, answer) = mpsc::channel();
    registry()
        .send(Command::Follow {
            path,
            conversation,
            page,
            sink: Box::new(sink),
            reply,
        })
        .map_err(|_| unavailable())?;
    answer.recv().map_err(|_| unavailable())?
}

/// One follow a phone's watch holds while the phone watches the transcript.
/// Dropping it ends the follow.
pub struct PhoneFollow {
    id: u64,
    path: PathBuf,
    messages: Receiver<FollowMessage>,
}

impl PhoneFollow {
    /// The file followed: what was appended to the transcript is read from
    /// here rather than looked for again.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The next message within `wait`.
    pub fn recv_timeout(&self, wait: Duration) -> Result<FollowMessage, RecvTimeoutError> {
        self.messages.recv_timeout(wait)
    }
}

impl Drop for PhoneFollow {
    fn drop(&mut self) {
        unfollow(PHONE_PAGE, self.id);
    }
}

/// A phone's follow is what its watch waits on: a write, or another file at
/// the name, is a change (the phone's next answer reads a file its cursor
/// does not name whole), and the follow ending ends the watch.
#[cfg(feature = "hub")]
impl dure_hub_protocol::watch::Changes for PhoneFollow {
    fn next(&self, wait: Duration) -> dure_hub_protocol::watch::Change {
        use dure_hub_protocol::watch::Change;
        match self.recv_timeout(wait) {
            Ok(FollowMessage::Changed | FollowMessage::Replaced) => Change::Changed,
            Ok(FollowMessage::Ended) | Err(RecvTimeoutError::Disconnected) => Change::Ended,
            Err(RecvTimeoutError::Timeout) => Change::Silent,
        }
    }

    fn ender(&self) -> dure_hub_protocol::watch::Ender {
        let id = self.id;
        Box::new(move || unfollow(PHONE_PAGE, id))
    }
}

/// Starts following the file at `path` (canonical, see [`transcript_path`])
/// for a phone, until the returned follow is dropped.
pub fn follow_for_phone(
    path: PathBuf,
    conversation: FollowedConversation,
) -> Result<PhoneFollow, FollowError> {
    let (sender, messages) = mpsc::channel();
    let page = FollowPage {
        window: PHONE_PAGE.into(),
        generation: 0,
    };
    let id = follow(path.clone(), conversation, page, sender)?;
    Ok(PhoneFollow { id, path, messages })
}

/// Ends `window`'s follow `id`; one it does not hold, or that already
/// ended, is ignored.
pub fn unfollow(window: &str, id: u64) {
    let _ = registry().send(Command::Unfollow {
        window: window.into(),
        id,
    });
}

/// Ends every follow of a window whose page starts loading again
/// (`reloaded`) or that closed.
pub fn end_page(window: &str, reloaded: bool) {
    let _ = registry().send(Command::EndPage {
        window: window.into(),
        reloaded,
    });
}

/// The generation of `window`'s page now: a follow asked for with another
/// came from a page that has since reloaded.
pub fn page_generation(window: &str) -> Result<u64, FollowError> {
    let (reply, answer) = mpsc::channel();
    registry()
        .send(Command::PageGeneration {
            window: window.into(),
            reply,
        })
        .map_err(|_| unavailable())?;
    answer.recv().map_err(|_| unavailable())
}

/// The file a follow of `conversation` watches, so a read of what was
/// appended to it does not look for it again.
pub fn followed_path(conversation: FollowedConversation) -> Option<PathBuf> {
    let (reply, answer) = mpsc::channel();
    registry()
        .send(Command::PathOf {
            conversation,
            reply,
        })
        .ok()?;
    answer.recv().ok().flatten()
}

struct Registry {
    events: Sender<Command>,
    check_writes: bool,
    watcher: Option<RecommendedWatcher>,
    followed: HashMap<PathBuf, Followed>,
    paths: HashMap<u64, PathBuf>,
    pages: HashMap<String, u64>,
    next_id: u64,
}

impl Registry {
    fn new(events: Sender<Command>, check_writes: bool) -> Self {
        Self {
            events,
            check_writes,
            watcher: None,
            followed: HashMap::new(),
            paths: HashMap::new(),
            pages: HashMap::new(),
            next_id: 0,
        }
    }

    // Check deadlines even when a busy command queue never times out.
    // With no follows, wait indefinitely for the next command.
    fn next_command(&mut self, commands: &Receiver<Command>) -> Option<Command> {
        while self.check_writes && !self.followed.is_empty() {
            let next = self.check_due(Instant::now());
            let Some(next) = next else { break };
            match commands.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(command) => return Some(command),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        commands.recv().ok()
    }

    fn check_due(&mut self, now: Instant) -> Option<Instant> {
        let due: Vec<_> = self
            .followed
            .iter()
            .filter_map(|(path, file)| {
                let check = file.check.as_ref()?;
                (check.due <= now).then(|| path.clone())
            })
            .collect();
        for path in due {
            self.refresh(&path, None);
        }
        self.followed
            .values()
            .filter_map(|file| Some(file.check.as_ref()?.due))
            .min()
    }

    fn run(mut self, commands: Receiver<Command>) {
        while let Some(command) = self.next_command(&commands) {
            match command {
                Command::Follow {
                    path,
                    conversation,
                    page,
                    sink,
                    reply,
                } => {
                    let _ = reply.send(self.follow(path, conversation, page, sink));
                }
                Command::Unfollow { window, id } => self.unfollow(&window, id),
                Command::EndPage { window, reloaded } => self.end_page(&window, reloaded),
                Command::PageGeneration { window, reply } => {
                    let _ = reply.send(self.page(&window));
                }
                Command::PathOf {
                    conversation,
                    reply,
                } => {
                    let _ = reply.send(self.path_of(&conversation));
                }
                Command::Event(event) => self.report(event),
            }
        }
    }

    fn page(&self, window: &str) -> u64 {
        self.pages.get(window).copied().unwrap_or(0)
    }

    fn watcher(&mut self) -> Result<&mut RecommendedWatcher, FollowError> {
        if self.watcher.is_none() {
            let events = self.events.clone();
            let watcher = notify::recommended_watcher(move |event| {
                let _ = events.send(Command::Event(event));
            })
            .map_err(|error| FollowError::new("transcript_follow_failed", error.to_string()))?;
            self.watcher = Some(watcher);
        }
        Ok(self.watcher.as_mut().expect("the watcher was just made"))
    }

    fn follow(
        &mut self,
        path: PathBuf,
        conversation: FollowedConversation,
        page: FollowPage,
        sink: Box<dyn FollowSink>,
    ) -> Result<u64, FollowError> {
        if page.generation != self.page(&page.window) {
            return Err(FollowError::new(
                "transcript_follow_stale_page",
                "the page that asked for this follow has reloaded",
            ));
        }
        let backend = self
            .followed
            .values()
            .flat_map(|file| file.subscribers.values())
            .filter(|s| s.window == COMPACTION_PAGE)
            .count();
        let full = if page.window == COMPACTION_PAGE {
            backend >= MAX_COMPACTION_FOLLOWS
        } else {
            self.paths.len() - backend >= MAX_FOLLOWS
        };
        if full {
            return Err(FollowError::new(
                "transcript_follow_capacity",
                "this process already follows as many transcripts as it can",
            ));
        }
        if !self.followed.contains_key(&path) {
            let (identity, check) = observe(&path, self.check_writes).map_err(|error| {
                FollowError::new("transcript_follow_not_found", error.to_string())
            })?;
            let watched = self
                .watcher()?
                .watch(&path, RecursiveMode::NonRecursive)
                .map_err(|error| FollowError::new("transcript_follow_failed", error.to_string()));
            if let Err(error) = watched {
                self.drop_idle_watcher();
                return Err(error);
            }
            self.followed.insert(
                path.clone(),
                Followed {
                    conversation,
                    identity,
                    check,
                    subscribers: BTreeMap::new(),
                },
            );
        }
        self.next_id += 1;
        let id = self.next_id;
        self.followed
            .get_mut(&path)
            .expect("the followed file was just added")
            .subscribers
            .insert(
                id,
                Subscriber {
                    window: page.window,
                    sink,
                },
            );
        self.paths.insert(id, path);
        Ok(id)
    }

    fn unfollow(&mut self, window: &str, id: u64) {
        let Some(path) = self.paths.get(&id).cloned() else {
            return;
        };
        let Some(followed) = self.followed.get_mut(&path) else {
            return;
        };
        if followed
            .subscribers
            .get(&id)
            .is_none_or(|subscriber| subscriber.window != window)
        {
            return;
        }
        followed.subscribers.remove(&id);
        self.paths.remove(&id);
        if followed.subscribers.is_empty() {
            self.stop_watching(&path);
        }
    }

    fn end_page(&mut self, window: &str, reloaded: bool) {
        if reloaded {
            *self.pages.entry(window.into()).or_default() += 1;
        } else {
            self.pages.remove(window);
        }
        let ids = self
            .followed
            .values()
            .flat_map(|followed| followed.subscribers.iter())
            .filter(|(_, subscriber)| subscriber.window == window)
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in ids {
            self.unfollow(window, id);
        }
    }

    fn path_of(&self, conversation: &FollowedConversation) -> Option<PathBuf> {
        self.followed
            .iter()
            .find(|(_, followed)| &followed.conversation == conversation)
            .map(|(path, _)| path.clone())
    }

    fn stop_watching(&mut self, path: &Path) {
        if let Some(followed) = self.followed.remove(path) {
            for id in followed.subscribers.keys() {
                self.paths.remove(id);
            }
        }
        if let Some(watcher) = self.watcher.as_mut() {
            let _ = watcher.unwatch(path);
        }
        self.drop_idle_watcher();
    }

    /// With nothing followed the watcher goes too: some backends wake on a
    /// timer for as long as one exists.
    fn drop_idle_watcher(&mut self) {
        if self.followed.is_empty() {
            self.watcher = None;
        }
    }

    fn report(&mut self, event: notify::Result<notify::Event>) {
        let (paths, lost) = match &event {
            Ok(event) if event.kind.is_access() => return,
            Ok(event) if !event.need_rescan() => (event.paths.clone(), false),
            // Reports may have been dropped: every follow reads whole.
            _ => (self.followed.keys().cloned().collect(), true),
        };
        let message = if lost {
            FollowMessage::Replaced
        } else {
            FollowMessage::Changed
        };
        for path in paths {
            self.refresh(&path, Some(message));
        }
    }

    fn refresh(&mut self, path: &Path, reported: Option<FollowMessage>) {
        let Some(followed) = self.followed.get_mut(path) else {
            return;
        };
        let message = match observe(path, self.check_writes) {
            Ok((identity, check)) => {
                let replaced = followed.identity != identity;
                let resized = matches!((&followed.check, &check),
                    (Some(old), Some(new)) if old.length != new.length);
                followed.identity = identity;
                followed.check = check;
                if replaced {
                    let rewatched = self.watcher.as_mut().is_some_and(|watcher| {
                        let _ = watcher.unwatch(path);
                        watcher.watch(path, RecursiveMode::NonRecursive).is_ok()
                    });
                    if rewatched {
                        FollowMessage::Replaced
                    } else {
                        FollowMessage::Ended
                    }
                } else if let Some(message) = reported {
                    message
                } else if resized {
                    FollowMessage::Changed
                } else {
                    return;
                }
            }
            // Something else holds the file for a moment, as a virus scanner
            // does after a write. The next check finds what was written.
            Err(error) if self.check_writes && error.kind() != std::io::ErrorKind::NotFound => {
                if let Some(check) = &mut followed.check {
                    check.due = Instant::now() + CHECK_INTERVAL;
                }
                return;
            }
            Err(_) => FollowMessage::Ended,
        };
        self.deliver(path, message);
        if message == FollowMessage::Ended {
            self.stop_watching(path);
        }
    }

    /// Tells each view following `path`; one nobody receives any more ends.
    fn deliver(&mut self, path: &Path, message: FollowMessage) {
        let Some(followed) = self.followed.get_mut(path) else {
            return;
        };
        let gone = followed
            .subscribers
            .iter()
            .filter(|(_, subscriber)| !subscriber.sink.deliver(message))
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in gone {
            followed.subscribers.remove(&id);
            self.paths.remove(&id);
        }
        if followed.subscribers.is_empty() {
            self.stop_watching(path);
        }
    }
}

#[cfg(test)]
#[path = "follow_tests.rs"]
mod tests;
