//! The desktop's one owner of watching provider transcripts: a conversation
//! view follows the transcript it shows while the agent writes it. The OS
//! reports each write to the transcript's file, and each one tells the view
//! that there is more to read; the view reads it through
//! `read_provider_conversation_transcript` from where its newest read ended.
//! Nothing is read or polled here.
//!
//! One thread owns one watcher for the whole app. Each followed file is
//! watched once, however many views follow it, and each view's follow is a
//! subscriber that belongs to its window: a window that reloads or closes
//! ends its follows. The file itself is watched, so a writer that keeps it
//! open (Codex) is reported write by write and its neighbours never are; a
//! file the provider replaces is watched again and reported as `replaced`,
//! and one that goes away is reported as `ended`. At capacity a new follow is
//! refused, never a live one ended.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, Receiver, Sender},
        OnceLock,
    },
};

use notify::{event::ModifyKind, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;

/// The most follows the desktop holds at once, across its windows.
const MAX_FOLLOWS: usize = 64;

/// What a follow tells its view.
#[derive(Serialize, Clone, Copy, Debug, Eq, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FollowMessage {
    /// The provider wrote to the transcript: read what it appended.
    Changed,
    /// The transcript is a new file now: read it whole.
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

impl FollowSink for tauri::ipc::Channel<FollowMessage> {
    fn deliver(&self, message: FollowMessage) -> bool {
        self.send(message).is_ok()
    }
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

struct Subscriber {
    window: String,
    sink: Box<dyn FollowSink>,
}

struct Followed {
    conversation: FollowedConversation,
    subscribers: BTreeMap<u64, Subscriber>,
}

enum Command {
    Follow {
        path: PathBuf,
        conversation: FollowedConversation,
        window: String,
        sink: Box<dyn FollowSink>,
        reply: Sender<Result<u64, FollowError>>,
    },
    Unfollow {
        window: String,
        id: u64,
    },
    CloseWindow {
        window: String,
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
            .spawn(move || Registry::new(events).run(receiver))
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

/// Starts following the file at `path` (canonical) for `window`. Returns
/// the follow's id for [`unfollow`].
pub fn follow(
    path: PathBuf,
    conversation: FollowedConversation,
    window: &str,
    sink: impl FollowSink,
) -> Result<u64, FollowError> {
    let (reply, answer) = mpsc::channel();
    registry()
        .send(Command::Follow {
            path,
            conversation,
            window: window.into(),
            sink: Box::new(sink),
            reply,
        })
        .map_err(|_| unavailable())?;
    answer.recv().map_err(|_| unavailable())?
}

/// Ends `window`'s follow `id`; one it does not hold, or that already
/// ended, is ignored.
pub fn unfollow(window: &str, id: u64) {
    let _ = registry().send(Command::Unfollow {
        window: window.into(),
        id,
    });
}

/// Ends every follow of a window that reloads or closes.
pub fn close_window(window: &str) {
    let _ = registry().send(Command::CloseWindow {
        window: window.into(),
    });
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

pub(crate) fn configure_window_lifecycle(
    builder: tauri::Builder<tauri::Wry>,
) -> tauri::Builder<tauri::Wry> {
    builder
        .plugin(
            tauri::plugin::Builder::<tauri::Wry>::new("dure-transcript-follows")
                .on_page_load(|webview, payload| {
                    if payload.event() == tauri::webview::PageLoadEvent::Started {
                        close_window(webview.label());
                    }
                })
                .build(),
        )
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                close_window(window.label());
            }
        })
}

/// What a reported event means for the file it names.
fn message_for(kind: &EventKind) -> Option<FollowMessage> {
    match kind {
        EventKind::Access(_) => None,
        EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)) => {
            Some(FollowMessage::Replaced)
        }
        _ => Some(FollowMessage::Changed),
    }
}

struct Registry {
    events: Sender<Command>,
    watcher: Option<RecommendedWatcher>,
    followed: HashMap<PathBuf, Followed>,
    paths: HashMap<u64, PathBuf>,
    next_id: u64,
}

impl Registry {
    fn new(events: Sender<Command>) -> Self {
        Self {
            events,
            watcher: None,
            followed: HashMap::new(),
            paths: HashMap::new(),
            next_id: 0,
        }
    }

    fn run(mut self, commands: Receiver<Command>) {
        for command in commands {
            match command {
                Command::Follow {
                    path,
                    conversation,
                    window,
                    sink,
                    reply,
                } => {
                    let _ = reply.send(self.follow(path, conversation, window, sink));
                }
                Command::Unfollow { window, id } => self.unfollow(&window, id),
                Command::CloseWindow { window } => self.close_window(&window),
                Command::PathOf {
                    conversation,
                    reply,
                } => {
                    let _ = reply.send(self.path_of(&conversation));
                }
                Command::Event(Ok(event)) => self.report(&event),
                // A watcher error says nothing about one file; views still
                // read when their refresh cursor moves.
                Command::Event(Err(_)) => {}
            }
        }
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
        window: String,
        sink: Box<dyn FollowSink>,
    ) -> Result<u64, FollowError> {
        if self.paths.len() >= MAX_FOLLOWS {
            return Err(FollowError::new(
                "transcript_follow_capacity",
                "the desktop already follows as many transcripts as it can",
            ));
        }
        if !self.followed.contains_key(&path) {
            self.watcher()?
                .watch(&path, RecursiveMode::NonRecursive)
                .map_err(|error| FollowError::new("transcript_follow_failed", error.to_string()))?;
            self.followed.insert(
                path.clone(),
                Followed {
                    conversation,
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
            .insert(id, Subscriber { window, sink });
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

    fn close_window(&mut self, window: &str) {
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
    }

    fn report(&mut self, event: &notify::Event) {
        let Some(kind) = message_for(&event.kind) else {
            return;
        };
        for path in &event.paths {
            if !self.followed.contains_key(path) {
                continue;
            }
            let mut message = kind;
            if message == FollowMessage::Replaced {
                // The name now holds another file, or none: watch the new
                // one, or end the follow.
                let rewatched = self.watcher.as_mut().is_some_and(|watcher| {
                    let _ = watcher.unwatch(path);
                    path.exists() && watcher.watch(path, RecursiveMode::NonRecursive).is_ok()
                });
                if !rewatched {
                    message = FollowMessage::Ended;
                }
            }
            self.deliver(path, message);
            if message == FollowMessage::Ended {
                self.stop_watching(path);
            }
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
#[path = "transcript_follow_tests.rs"]
mod tests;
