//! The files a final response names in its block (#4479), read by this backend
//! and kept with the answer, as `dure notify --file` sends one.
//!
//! `dure notify` reads a file as the agent, inside the agent's sandbox. This
//! backend has none, and any program of this account can ask it for a file a
//! message carries. So a path in a response opens only what the agent's own
//! work leaves for its person:
//! - only for an agent whose program runs on this computer;
//! - in the working folder this backend recorded, unless that holds the
//!   person's home folder, or in a temporary folder only this account can
//!   write to; never in Dure's home, and never through a part whose name
//!   starts with a dot;
//! - a plain file of this account with one name, through no link from `/` on,
//!   or from its drive or share on Windows: an agent can put one where its
//!   folder was;
//! - once, as the answer first comes in: later the file at the path may be
//!   another one.
//!
//! The place is judged before the disk is touched, so a refusal outside it
//! never says whether a file is there. What was not sent, and why, stands in
//! the answer.
//!
//! The one loop that carries every agent's messages never waits for a disk:
//! files are read beside it, and it is woken when they are.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dure_app::DomainStore as _;
use dure_private_files::{Entry, FileId, check_file_name, open_owned_file_judged};
use dure_team::file::{MAX_FILE_BYTES, MAX_FILE_NAME_BYTES, check_named};
use dure_team::id::{AttachmentId, ClientId};
use dure_team_sqlite::Staged;
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::time::{timeout, timeout_at};

use super::notices::Sender;
use crate::ServiceState;
use crate::agent_final_response::cut;
use crate::team::{Decided, EndedTurn, Opened};

/// How long an answer waits at once for its files. One that takes longer is
/// posted when they are read.
const AT_ONCE: Duration = Duration::from_millis(100);
/// How long one answer's files may take, all of them together, and how long
/// they may wait for other answers' before that.
const READS_WITHIN: Duration = Duration::from_secs(10);
/// How many answers' files are read at a time.
const MOST_READS: usize = 2;
/// How long after its turn an answer may still come in for the first time.
const FRESH_MS: i64 = 10 * 60 * 1000;
/// How long the files read for an answer are remembered, should posting it
/// fail: longer than [`FRESH_MS`], so none is read again.
const REMEMBERED: Duration = Duration::from_secs(60 * 60);
/// How much later than the turn's end a file may say it was written: some
/// disks keep the time in steps of two seconds.
const WRITTEN_WITHIN_MS: i64 = 2_000;

/// When this backend started. An answer from before it was in already, or its
/// files may have changed since.
pub(crate) fn started_at_ms() -> i64 {
    static STARTED: OnceLock<i64> = OnceLock::new();
    *STARTED.get_or_init(|| crate::now_ms().unwrap_or(i64::MAX))
}

/// What became of the files a response names.
#[derive(Debug, Default)]
pub(super) struct Sent {
    pub(super) attachments: Vec<AttachmentId>,
    /// What the attachments are called.
    pub(super) names: Vec<String>,
    /// One line for each file that was not sent.
    pub(super) not_sent: Vec<String>,
}

impl Sent {
    fn nothing(named: &[String], why: NotSent) -> Self {
        let mut sent = Self::default();
        for path in named {
            sent.add(path, Err(why));
        }
        sent
    }

    fn add(&mut self, path: &str, kept: Result<AttachmentId, NotSent>) {
        match kept {
            Ok(attachment) => {
                self.attachments.push(attachment);
                self.names.push(shown(path));
            }
            Err(why) => {
                self.not_sent
                    .push(format!("File not sent: {} ({}).", shown(path), why.why()));
            }
        }
    }
}

type Read = watch::Receiver<Option<Arc<Sent>>>;

/// The files being read for answers, and those read for one not posted yet,
/// by the ID the answer is kept under.
pub(crate) struct Reads {
    begun: Mutex<BTreeMap<String, (Instant, Read)>>,
    at_once: Arc<Semaphore>,
}

impl Default for Reads {
    fn default() -> Self {
        Self {
            begun: Mutex::default(),
            at_once: Arc::new(Semaphore::new(MOST_READS)),
        }
    }
}

/// Why a file was not sent, as the person reads it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NotSent {
    AnotherComputer,
    Late,
    Outside,
    Dures,
    Hidden,
    Shared,
    Missing,
    NotPlain,
    Changed,
    Named,
    Empty,
    TooLarge,
    Slow,
    Failed,
}

impl NotSent {
    fn why(self) -> &'static str {
        match self {
            Self::AnotherComputer => "it is on another computer",
            Self::Late => "the answer came in late, and the file may have changed since",
            Self::Outside => "it is outside the agent's folder and its temporary folders",
            Self::Dures => "it is in Dure's own folder",
            Self::Hidden => "a part of its path starts with a dot",
            Self::Shared => "others can write to the temporary folder it is in",
            Self::Missing => "there is no such file",
            Self::NotPlain => "it is not a plain file of this account, or a link leads to it",
            Self::Changed => "it changed after the answer",
            Self::Named => "its name can't be sent",
            Self::Empty => "it is empty",
            Self::TooLarge => "it is over 32 MiB",
            Self::Slow => "reading it took too long",
            Self::Failed => "it could not be read",
        }
    }
}

/// The files `named` in the response of `turn`, which ended at
/// `finished_at_ms`, kept for its message to carry. They are read once,
/// however often this is asked. None while that goes on: the route is woken
/// at its end. With `at_most`, the answer goes without what is not read by
/// then.
pub(super) async fn sent(
    state: &ServiceState,
    opened: &Opened,
    turn: &EndedTurn,
    sender: Option<&Sender>,
    finished_at_ms: Option<i64>,
    (named, at_most): (&[&str], Option<Duration>),
) -> Option<Arc<Sent>> {
    if named.is_empty() {
        return Some(Arc::default());
    }
    let reads = &state.phone_hub.answer_files;
    let id = turn.client_id.as_str();
    let mut read = match reads.begun(id) {
        Some(read) => read,
        None => {
            let may = may_read(state, sender, finished_at_ms).await;
            let wake = state.phone_hub.personal_route_wake().await.ok();
            let named = named.iter().map(|path| (*path).to_owned()).collect();
            let at_once = Arc::clone(&reads.at_once);
            let reading = read_and_keep(opened.clone(), turn.clone(), may, named, at_once);
            reads.begin(id, wake, reading)
        }
    };
    let sent = timeout(at_most.unwrap_or(AT_ONCE), read.wait_for(Option::is_some)).await;
    let why = match sent {
        Ok(Ok(sent)) => return sent.clone(),
        // Reading ended without a word.
        Ok(Err(_)) => NotSent::Failed,
        Err(_) => at_most.map(|_| NotSent::Slow)?,
    };
    let named: Vec<_> = named.iter().map(|path| (*path).to_owned()).collect();
    Some(Arc::new(Sent::nothing(&named, why)))
}

impl Reads {
    fn begun(&self, id: &str) -> Option<Read> {
        let begun = self.begun.lock().unwrap_or_else(PoisonError::into_inner);
        begun.get(id).map(|(_, read)| read.clone())
    }

    fn begin(
        &self,
        id: &str,
        wake: Option<Arc<tokio::sync::Notify>>,
        reading: impl Future<Output = Sent> + Send + 'static,
    ) -> Read {
        let mut begun = self.begun.lock().unwrap_or_else(PoisonError::into_inner);
        begun.retain(|_, (at, _)| at.elapsed() < REMEMBERED);
        let (_, read) = begun.entry(id.to_owned()).or_insert_with(|| {
            let (done, read) = watch::channel(None);
            tokio::spawn(async move {
                done.send_replace(Some(Arc::new(reading.await)));
                if let Some(wake) = wake {
                    wake.notify_one();
                }
            });
            (Instant::now(), read)
        });
        read.clone()
    }

    /// Lets no file be read until the answer to this is dropped.
    #[cfg(test)]
    pub(crate) async fn hold(&self) -> tokio::sync::OwnedSemaphorePermit {
        let all = u32::try_from(MOST_READS).unwrap();
        let at_once = Arc::clone(&self.at_once);
        at_once.acquire_many_owned(all).await.unwrap()
    }

    /// The answer under `id` is posted.
    pub(super) fn forget(&self, id: &str) {
        let mut begun = self.begun.lock().unwrap_or_else(PoisonError::into_inner);
        begun.remove(id);
    }
}

/// What a turn's files are judged by.
struct Allowed {
    working: Option<PathBuf>,
    dure_home: PathBuf,
    finished_at_ms: i64,
}

async fn may_read(
    state: &ServiceState,
    sender: Option<&Sender>,
    finished_at_ms: Option<i64>,
) -> Result<Allowed, NotSent> {
    let sender = sender.ok_or(NotSent::Failed)?;
    let in_cloud = state.store.agent_runs_in_cloud(&sender.agent_id).await;
    let in_cloud = in_cloud.map_err(|_| NotSent::Failed)?;
    let now = crate::now_ms().map_err(|_| NotSent::Failed)?;
    let finished_at_ms = first_read_here(in_cloud, finished_at_ms, started_at_ms(), now)?;
    let working = match &sender.workspace_id {
        Some(id) => state.store.workspace(id).await.ok().flatten(),
        None => None,
    };
    Ok(Allowed {
        working: working.map(|workspace| PathBuf::from(workspace.root_path)),
        dure_home: state.home.clone(),
        finished_at_ms,
    })
}

/// When a turn ended whose files are on this computer and not read before.
fn first_read_here(
    in_cloud: bool,
    finished_at_ms: Option<i64>,
    started_at_ms: i64,
    now_ms: i64,
) -> Result<i64, NotSent> {
    // Its paths mean another computer's files, whatever folder is recorded
    // for its project here.
    if in_cloud {
        return Err(NotSent::AnotherComputer);
    }
    finished_at_ms
        .filter(|at| *at >= started_at_ms && now_ms.saturating_sub(*at) <= FRESH_MS)
        .ok_or(NotSent::Late)
}

async fn read_and_keep(
    opened: Opened,
    turn: EndedTurn,
    may: Result<Allowed, NotSent>,
    named: Vec<String>,
    at_once: Arc<Semaphore>,
) -> Sent {
    let allowed = match may {
        Ok(allowed) => allowed,
        Err(why) => return Sent::nothing(&named, why),
    };
    let Ok(Ok(place)) = timeout(READS_WITHIN, at_once.acquire_owned()).await else {
        return Sent::nothing(&named, NotSent::Slow);
    };
    let until = Instant::now() + READS_WITHIN;
    let (done, mut read) = mpsc::unbounded_channel();
    tokio::task::spawn_blocking({
        let (opened, named) = (opened.clone(), named.clone());
        move || {
            // Until this ends, also where a disk does not answer in time.
            let _place = place;
            let places = Places::of(&allowed);
            for path in &named {
                if Instant::now() >= until {
                    return;
                }
                let staged = match &places {
                    Some(places) => stage(&opened, places, path, allowed.finished_at_ms, until),
                    None => Err(NotSent::Failed),
                };
                if done.send(staged).is_err() {
                    return;
                }
            }
        }
    });
    let mut sent = Sent::default();
    for (nth, path) in named.iter().enumerate() {
        let kept = match timeout_at(until.into(), read.recv()).await {
            Ok(Some(Ok(staged))) => keep(&opened, &turn, (nth, path), staged).await,
            Ok(Some(Err(why))) => Err(why),
            Ok(None) | Err(_) => {
                // What still comes is this file's, and not the next one's.
                read.close();
                while read.try_recv().is_ok() {}
                Err(NotSent::Slow)
            }
        };
        sent.add(path, kept);
    }
    sent
}

fn stage(
    opened: &Opened,
    places: &Places,
    path: &str,
    finished_at_ms: i64,
    until: Instant,
) -> Result<Staged, NotSent> {
    let (file, before) = places.find(path)?.open(places, finished_at_ms)?;
    let staged = opened.stage(&file, until).map_err(|_| NotSent::Failed)?;
    unchanged(&file, before)?;
    staged.ok_or(NotSent::Slow)
}

/// How long a file is, and when it was last written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Written {
    bytes: u64,
    at: SystemTime,
}

impl Written {
    fn of(entry: &Entry) -> Result<Self, NotSent> {
        let at = entry.metadata().modified().map_err(|_| NotSent::Failed)?;
        let bytes = entry.metadata().len();
        Ok(Self { bytes, at })
    }
}

/// Once `file` is read: a program that still wrote to it, as it can to a
/// picture that is being saved, leaves half of it in what was read.
fn unchanged(file: &File, before: Written) -> Result<(), NotSent> {
    let entry = Entry::of(file).map_err(|_| NotSent::Failed)?;
    if Written::of(&entry)? == before {
        Ok(())
    } else {
        Err(NotSent::Changed)
    }
}

async fn keep(
    opened: &Opened,
    turn: &EndedTurn,
    (nth, path): (usize, &str),
    staged: Staged,
) -> Result<AttachmentId, NotSent> {
    let client_id = ClientId::new(format!("{}-file-{nth}", turn.client_id.as_str()))
        .map_err(|_| NotSent::Failed)?;
    match opened.keep_file(turn, shown(path), client_id, staged).await {
        Ok(Decided::Done(attachment)) => Ok(attachment),
        _ => Err(NotSent::Failed),
    }
}

/// The file's own name, which is all the person is told of its path.
fn shown(path: &str) -> String {
    let name = Path::new(path).file_name().and_then(|name| name.to_str());
    let name = name.unwrap_or("a file without a name");
    cut(name, MAX_FILE_NAME_BYTES).0.to_owned()
}

/// Where an agent's files for its person may be.
struct Places {
    working: Option<PathBuf>,
    /// The folders for temporary files. Others can put things in some, such
    /// as the shared `/tmp`.
    temporary: Vec<PathBuf>,
    /// On Windows, what an agent may call these places, each with the name the
    /// disk keeps for it.
    called: Vec<(PathBuf, PathBuf)>,
    /// The person's home folder: no place, though one may be in it.
    home: FileId,
    /// Nothing in it is sent, wherever it is.
    dure_home: FileId,
}

/// A path in one of the places, before the disk is asked about it.
#[derive(Debug, Eq, PartialEq)]
struct Found {
    path: PathBuf,
    /// How deep its place is below `/`, its drive or its share.
    place: usize,
    /// The same of the temporary folder it is in.
    temporary: Option<usize>,
}

/// `path` by the name that goes through none of the links macOS keeps at `/`,
/// and on Windows without the prefix of a long path where it needs none.
fn real(path: &Path) -> PathBuf {
    let linked =
        cfg!(target_os = "macos") && (path.starts_with("/tmp") || path.starts_with("/var"));
    match path.strip_prefix("/") {
        Ok(below) if linked => Path::new("/private").join(below),
        _ => dunce::simplified(path).to_path_buf(),
    }
}

/// A path on a drive as Git Bash writes it on Windows: `/c/work` for `C:\work`.
fn of_git_bash(path: &Path) -> Option<PathBuf> {
    let mut parts = path.components();
    let (Component::RootDir, Component::Normal(drive)) = (parts.next()?, parts.next()?) else {
        return None;
    };
    let drive = drive.to_str()?;
    let is_drive = drive.len() == 1 && drive.starts_with(|name: char| name.is_ascii_alphabetic());
    is_drive.then(|| Path::new(&format!("{drive}:\\")).join(parts.as_path()))
}

/// `folder` by the names the disk keeps: where the account's name is long,
/// Windows gives `%TEMP%`, and with it a project in there, with a short one
/// (`PERSON~1`). Only short names may differ. Where a link leads to it, it stays
/// as it is, and the walk refuses the link.
fn in_full(folder: &Path) -> PathBuf {
    // Without a separator at its end, which could ask for what is behind a link.
    let folder: PathBuf = folder.components().collect();
    let kept = through_no_link(&folder).and_then(|seen| long_name(&folder, seen));
    kept.unwrap_or(folder)
}

/// Which folder is at `folder`, if no link leads to it.
fn through_no_link(folder: &Path) -> Option<FileId> {
    let plain = |folder: &Path| Entry::at(folder).ok().filter(|entry| !entry.is_link());
    let seen = plain(folder)?.id();
    folder
        .ancestors()
        .all(|folder| plain(folder).is_some())
        .then_some(seen)
}

/// The long name of `folder`, as long as it is still the one that was `seen`:
/// a link can have been put in its place since.
fn long_name(folder: &Path, seen: FileId) -> Option<PathBuf> {
    let kept = dunce::canonicalize(folder).ok()?;
    let is_short = |part: &OsStr| part.as_encoded_bytes().contains(&b'~');
    let mut parts = folder.components().zip(kept.components());
    let only_longer = folder.components().count() == kept.components().count()
        && parts.all(|(given, kept)| {
            is_short(given.as_os_str()) || same_name(given.as_os_str(), kept.as_os_str())
        });
    let found = Entry::at(&kept).ok()?;
    (only_longer && !found.is_link() && found.id() == seen).then_some(kept)
}

/// How many folders below `/`, its drive or its share it is.
fn depth(path: &Path) -> usize {
    let named = |part: &Component<'_>| matches!(part, Component::Normal(_));
    path.components().filter(named).count()
}

/// Whether two names are one, on Windows in any case.
fn same_name(one: &OsStr, other: &OsStr) -> bool {
    match (one.to_str(), other.to_str()) {
        (Some(one), Some(other)) if cfg!(windows) => one.to_lowercase() == other.to_lowercase(),
        _ => one == other,
    }
}

/// What of `path` is below `folder`, by its words alone.
fn below<'a>(path: &'a Path, folder: &Path) -> Option<&'a Path> {
    let mut parts = path.components();
    for part in folder.components() {
        if !same_name(parts.next()?.as_os_str(), part.as_os_str()) {
            return None;
        }
    }
    Some(parts.as_path())
}

impl Places {
    /// None where the home folders can't be read: then nothing says what is
    /// in them.
    fn of(allowed: &Allowed) -> Option<Self> {
        let home = crate::person_home::folder()?;
        let mut temporary = vec![std::env::temp_dir()];
        if cfg!(not(windows)) {
            temporary.push(PathBuf::from("/tmp"));
        }
        Self::among(
            allowed.working.as_deref(),
            &temporary,
            &home,
            &allowed.dure_home,
        )
    }

    fn among(
        working: Option<&Path>,
        temporary: &[PathBuf],
        home: &Path,
        dure_home: &Path,
    ) -> Option<Self> {
        let homes = [dunce::canonicalize(home).ok()?, real(home)];
        let mut called = Vec::new();
        let mut place = |folder: &Path| {
            let given = real(folder);
            if !cfg!(windows) {
                return given;
            }
            let kept = in_full(&given);
            called.push((given, kept.clone()));
            kept
        };
        // A working folder that holds the home folder is no work's.
        let working = working.map(&mut place).filter(|folder| {
            folder.is_absolute() && homes.iter().all(|home| below(home, folder).is_none())
        });
        let temporary: Vec<_> = temporary.iter().map(|folder| place(folder)).collect();
        if let Some(kept) = temporary.first().filter(|_| cfg!(windows)) {
            // In Git Bash `/tmp` is the person's temporary folder.
            called.push((PathBuf::from("/tmp"), kept.clone()));
        }
        Some(Self {
            working,
            temporary,
            called,
            home: Entry::behind(home).ok()?.id(),
            dure_home: Entry::behind(dure_home).ok()?.id(),
        })
    }

    /// Which place `path` is in, by its words alone.
    fn find(&self, path: &str) -> Result<Found, NotSent> {
        let path = real(Path::new(path));
        let path = of_git_bash(&path).filter(|_| cfg!(windows)).unwrap_or(path);
        let called = self.called.iter();
        let kept = called
            .filter_map(|(called, kept)| Some((depth(called), kept.join(below(&path, called)?))))
            .max_by_key(|(depth, _)| *depth);
        let path = kept.map_or(path, |(_, kept)| kept);
        let path = if path.is_absolute() {
            path
        } else {
            let working = self.working.as_ref().ok_or(NotSent::Outside)?;
            working.join(path)
        };
        let up = |part: Component<'_>| matches!(part, Component::ParentDir);
        if path.components().any(up) {
            return Err(NotSent::Outside);
        }
        let (place, below_it) = self
            .working
            .iter()
            .chain(&self.temporary)
            .filter_map(|place| Some((place, below(&path, place)?)))
            .max_by_key(|(place, _)| depth(place))
            .ok_or(NotSent::Outside)?;
        let hidden = |part: Component<'_>| part.as_os_str().as_encoded_bytes().starts_with(b".");
        if below_it.components().any(hidden) {
            return Err(NotSent::Hidden);
        }
        // Windows reads some names as another one or as a device. With those go a
        // few that no file of a person's may have either, such as one that starts
        // with a space.
        let taken_as_written = |part: Component<'_>| {
            let name = part.as_os_str().to_str();
            name.is_some_and(|name| check_file_name(name).is_ok())
        };
        if below_it.as_os_str().is_empty()
            || (cfg!(windows) && !below_it.components().all(taken_as_written))
        {
            return Err(NotSent::NotPlain);
        }
        let temporary = self.temporary.iter();
        let temporary = temporary.filter(|folder| below(&path, folder).is_some());
        Ok(Found {
            place: depth(place),
            temporary: temporary.map(|folder| depth(folder)).max(),
            path: place.join(below_it),
        })
    }
}

impl Found {
    /// Opens it, and judges every folder on the way as it stands open.
    fn open(&self, places: &Places, finished_at_ms: i64) -> Result<(File, Written), NotSent> {
        let why = Cell::new(None);
        let refuse = |not_sent| {
            why.set(Some(not_sent));
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        };
        // In a temporary folder others can put things in, one of this
        // account's own comes first.
        let own = Cell::new(self.temporary.is_none());
        let judge = |depth: usize, folder: &Entry| {
            if folder.id() == places.dure_home {
                return refuse(NotSent::Dures);
            }
            if depth >= self.place && folder.id() == places.home {
                return refuse(NotSent::Outside);
            }
            if !own.get() && self.temporary.is_some_and(|temporary| depth >= temporary) {
                own.set(folder.is_this_accounts() && !folder.others_may_write());
                if !own.get() && self.temporary != Some(depth) {
                    return refuse(NotSent::Shared);
                }
            }
            Ok(())
        };
        let named = |part: &Component<'_>| matches!(part, Component::Normal(_));
        let (below, root): (PathBuf, PathBuf) = self.path.components().partition(named);
        let file = open_owned_file_judged(&root, &below, judge);
        let file = file.map_err(|error| match (why.get(), error.kind()) {
            (Some(why), _) => why,
            (None, io::ErrorKind::NotFound) => NotSent::Missing,
            (None, io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput) => {
                NotSent::NotPlain
            }
            _ => NotSent::Failed,
        })?;
        if !own.get() {
            return Err(NotSent::Shared);
        }
        let entry = Entry::of(&file).map_err(|_| NotSent::Failed)?;
        // A second name can be that of a file from where nothing is sent.
        if entry.links() != 1 {
            return Err(NotSent::NotPlain);
        }
        let written = Written::of(&entry)?;
        let at = written.at.duration_since(UNIX_EPOCH).ok();
        let at = at.and_then(|at| i64::try_from(at.as_millis()).ok());
        if at.is_none_or(|at| at > finished_at_ms.saturating_add(WRITTEN_WITHIN_MS)) {
            return Err(NotSent::Changed);
        }
        let bytes = written.bytes;
        if bytes == 0 {
            return Err(NotSent::Empty);
        }
        if bytes > MAX_FILE_BYTES {
            return Err(NotSent::TooLarge);
        }
        let name = self.path.file_name().and_then(|name| name.to_str());
        if name.is_none_or(|name| check_named(name, bytes).is_err()) {
            return Err(NotSent::Named);
        }
        Ok((file, written))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_private_files::{create_private_directory, link_folder};
    use std::fs;

    /// A person's home, Dure's home in it, a project and a shared temporary
    /// folder.
    struct Computer {
        _base: tempfile::TempDir,
        root: PathBuf,
    }

    impl Computer {
        fn new() -> Self {
            let base = tempfile::tempdir().unwrap();
            let root = dunce::canonicalize(base.path()).unwrap();
            for folder in ["home/dure", "home/project/out", "shared"] {
                fs::create_dir_all(root.join(folder)).unwrap();
            }
            for_others(&root.join("shared"), true);
            create_private_directory(&root.join("shared/mine")).unwrap();
            Self { _base: base, root }
        }

        fn path(&self, path: &str) -> PathBuf {
            self.root.join(path)
        }

        fn write(&self, path: &str) -> String {
            fs::write(self.path(path), "file").unwrap();
            self.path(path).to_str().unwrap().to_owned()
        }

        fn places(&self, working: &str) -> Places {
            let working = self.path(working);
            let shared = [self.path("shared")];
            let (home, dure_home) = (self.path("home"), self.path("home/dure"));
            Places::among(Some(&working), &shared, &home, &dure_home).unwrap()
        }

        fn open(&self, path: &str) -> Result<(), NotSent> {
            open(&self.places("home/project"), path)
        }
    }

    #[cfg(unix)]
    fn mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// Lets every account put things in `folder`, or only this one.
    fn for_others(folder: &Path, open: bool) {
        #[cfg(unix)]
        mode(folder, if open { 0o1777 } else { 0o700 });
        #[cfg(windows)]
        {
            let change = if open {
                ["/grant", "*S-1-1-0:(OI)(CI)M"]
            } else {
                ["/remove:g", "*S-1-1-0"]
            };
            let mut icacls = std::process::Command::new("icacls");
            let done = icacls.arg(folder).args(change).output().unwrap();
            assert!(done.status.success(), "{done:?}");
        }
    }

    fn link_file(target: &str, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(target, link).unwrap();
    }

    fn open(places: &Places, path: &str) -> Result<(), NotSent> {
        places.find(path)?.open(places, i64::MAX).map(|_| ())
    }

    #[test]
    fn a_file_of_the_agents_work_is_sent_by_either_kind_of_path() {
        let computer = Computer::new();
        let whole = computer.write("home/project/out/chart.png");
        for path in ["out/chart.png", "./out/chart.png", &whole] {
            assert_eq!(computer.open(path), Ok(()), "{path}");
        }
        let temporary = computer.write("shared/mine/chart.png");
        assert_eq!(computer.open(&temporary), Ok(()));
        assert_eq!(computer.open("out/none.png"), Err(NotSent::Missing));
        assert_eq!(computer.open("out"), Err(NotSent::NotPlain));
        fs::write(computer.path("home/project/empty"), "").unwrap();
        assert_eq!(computer.open("empty"), Err(NotSent::Empty));
        #[cfg(unix)]
        {
            computer.write("home/project/a:b.png");
            assert_eq!(computer.open("a:b.png"), Err(NotSent::Named));
        }
        let large = File::create(computer.path("home/project/large")).unwrap();
        large.set_len(MAX_FILE_BYTES + 1).unwrap();
        assert_eq!(computer.open("large"), Err(NotSent::TooLarge));
    }

    #[test]
    fn a_cloud_agent_and_an_old_answer_have_no_file_read() {
        assert_eq!(first_read_here(false, Some(20), 10, 30), Ok(20));
        let cloud = first_read_here(true, Some(20), 10, 30);
        assert_eq!(cloud, Err(NotSent::AnotherComputer));
        // It ended before this backend started, long ago, or at no known time.
        for (finished, now) in [(Some(9), 30), (Some(20), 21 + FRESH_MS), (None, 30)] {
            let old = first_read_here(false, finished, 10, now);
            assert_eq!(old, Err(NotSent::Late), "{finished:?} {now}");
        }
    }

    #[test]
    fn a_place_outside_is_refused_alike_whether_a_file_is_there() {
        let computer = Computer::new();
        let there = computer.write("home/notes.txt");
        let none = computer.path("home/none.txt");
        for path in [
            there.as_str(),
            none.to_str().unwrap(),
            "../notes.txt",
            "out/../../notes.txt",
            "/etc/passwd",
        ] {
            let found = computer.places("home/project").find(path);
            assert_eq!(found, Err(NotSent::Outside), "{path}");
        }
    }

    #[test]
    fn a_home_folder_or_one_above_it_is_no_working_folder() {
        let computer = Computer::new();
        let notes = computer.write("home/notes.txt");
        let temporary = computer.write("shared/mine/chart.png");
        for working in ["home", ""] {
            let places = computer.places(working);
            assert_eq!(open(&places, "notes.txt"), Err(NotSent::Outside));
            assert_eq!(open(&places, &notes), Err(NotSent::Outside));
            assert_eq!(open(&places, &temporary), Ok(()));
        }
    }

    #[test]
    fn a_hidden_part_is_never_sent() {
        let computer = Computer::new();
        fs::create_dir_all(computer.path("home/project/.git")).unwrap();
        computer.write("home/project/.env");
        computer.write("home/project/.git/config");
        for path in [".env", ".git/config", "out/.env"] {
            assert_eq!(computer.open(path), Err(NotSent::Hidden), "{path}");
        }
        // An agent whose own folder is under a hidden one is fine.
        fs::create_dir_all(computer.path("home/project/.worktrees/chart")).unwrap();
        computer.write("home/project/.worktrees/chart/chart.png");
        let worktree = computer.places("home/project/.worktrees/chart");
        assert_eq!(open(&worktree, "chart.png"), Ok(()));
    }

    #[test]
    fn nothing_in_dures_home_is_sent_from_any_place() {
        let computer = Computer::new();
        fs::create_dir_all(computer.path("home/dure/agent")).unwrap();
        computer.write("home/dure/store.db");
        computer.write("home/dure/agent/store.db");
        for working in ["home/dure", "home/dure/agent"] {
            let places = computer.places(working);
            assert_eq!(open(&places, "store.db"), Err(NotSent::Dures), "{working}");
        }
        let mut around = computer.places("home/project");
        around.working = Some(computer.path("home"));
        around.home = Entry::at(&computer.path("shared")).unwrap().id();
        let below = open(&around, "dure/store.db");
        assert_eq!(below, Err(NotSent::Dures));
    }

    #[test]
    fn a_link_or_a_second_name_is_refused() {
        let computer = Computer::new();
        let secret = computer.write("home/notes.txt");
        link_file(&secret, &computer.path("home/project/link.txt"));
        link_folder(&computer.path("home"), &computer.path("home/project/up")).unwrap();
        fs::hard_link(&secret, computer.path("home/project/second.txt")).unwrap();
        for path in ["link.txt", "up/notes.txt", "second.txt"] {
            assert_eq!(computer.open(path), Err(NotSent::NotPlain), "{path}");
        }
    }

    #[test]
    fn a_link_put_where_the_working_folder_or_one_above_it_was_is_not_followed() {
        let computer = Computer::new();
        fs::create_dir_all(computer.path("home/keys/out")).unwrap();
        computer.write("home/keys/id");
        computer.write("home/keys/out/id");
        for (working, swapped) in [
            ("home/project", "home/project"),
            ("home/work/out", "home/work"),
        ] {
            fs::create_dir_all(computer.path(working)).unwrap();
            let places = computer.places(working);
            fs::rename(computer.path(swapped), computer.path("home/before")).unwrap();
            link_folder(&computer.path("home/keys"), &computer.path(swapped)).unwrap();
            assert_eq!(open(&places, "id"), Err(NotSent::NotPlain), "{working}");
            fs::remove_dir_all(computer.path("home/before")).unwrap();
        }
    }

    #[test]
    fn a_shared_temporary_folder_needs_a_folder_nobody_else_writes_to() {
        let computer = Computer::new();
        let loose = computer.write("shared/chart.png");
        assert_eq!(computer.open(&loose), Err(NotSent::Shared));
        create_private_directory(&computer.path("shared/open")).unwrap();
        create_private_directory(&computer.path("shared/open/inner")).unwrap();
        let inner = computer.write("shared/open/inner/chart.png");
        let folder = computer.path("shared/open");
        let check = |expected: Result<(), NotSent>, how: &str| {
            assert_eq!(computer.open(&inner), expected, "{how}");
            // The same for an agent that works there.
            let places = computer.places("shared/open/inner");
            assert_eq!(open(&places, "chart.png"), expected, "{how}");
        };
        for_others(&folder, true);
        check(Err(NotSent::Shared), "open");
        for_others(&folder, false);
        check(Ok(()), "closed");
        #[cfg(unix)]
        {
            mode(&folder, 0o770);
            check(Err(NotSent::Shared), "770");
            mode(&folder, 0o755);
            check(Ok(()), "755");
        }
        let places = computer.places("shared");
        assert_eq!(open(&places, "chart.png"), Err(NotSent::Shared));
        // This account's own temporary folder, as `$TMPDIR` is on macOS.
        for_others(&computer.path("shared"), false);
        assert_eq!(computer.open(&loose), Ok(()));
    }

    #[cfg(unix)]
    #[test]
    fn both_names_of_the_shared_temporary_folder_are_one() {
        let computer = Computer::new();
        let (home, dure_home) = (computer.path("home"), computer.path("home/dure"));
        let shared = [PathBuf::from("/tmp")];
        let places = Places::among(None, &shared, &home, &dure_home).unwrap();
        let on_macos = cfg!(target_os = "macos");
        let expected = if on_macos {
            "/private/tmp/a/b"
        } else {
            "/tmp/a/b"
        };
        assert_eq!(places.find("/tmp/a/b").unwrap().path, Path::new(expected));
        assert_eq!(places.find("/private/tmp/a/b").is_ok(), on_macos);
        assert_eq!(places.find("/tmp"), Err(NotSent::NotPlain));
    }

    #[test]
    fn a_file_written_after_the_turn_ended_is_not_the_one_it_named() {
        let computer = Computer::new();
        computer.write("home/project/chart.png");
        let written = fs::metadata(computer.path("home/project/chart.png")).unwrap();
        let written = written.modified().unwrap().duration_since(UNIX_EPOCH);
        let written = i64::try_from(written.unwrap().as_millis()).unwrap();
        let places = computer.places("home/project");
        let found = places.find("chart.png").unwrap();
        assert!(found.open(&places, written).is_ok());
        let before = found.open(&places, written - 60_000).map(|_| ());
        assert_eq!(before, Err(NotSent::Changed));
    }

    #[test]
    fn a_file_still_written_to_while_it_is_read_is_not_sent() {
        use std::io::Write as _;
        let computer = Computer::new();
        let path = computer.write("home/project/chart.png");
        let places = computer.places("home/project");
        let found = places.find("chart.png").unwrap();
        let (file, before) = found.open(&places, i64::MAX).unwrap();
        assert_eq!(unchanged(&file, before), Ok(()));
        // As long as before, but written again.
        let again = File::options().write(true).open(&path).unwrap();
        again
            .set_modified(before.at + Duration::from_millis(20))
            .unwrap();
        assert_eq!(unchanged(&file, before), Err(NotSent::Changed));
        again.set_modified(before.at).unwrap();
        assert_eq!(unchanged(&file, before), Ok(()));
        // The rest of it comes.
        let mut rest = File::options().append(true).open(&path).unwrap();
        rest.write_all(b", second half").unwrap();
        rest.set_modified(before.at).unwrap();
        assert_eq!(unchanged(&file, before), Err(NotSent::Changed));
    }

    /// The folders of the computer this runs on, as an answer's files find
    /// them.
    #[test]
    fn a_file_in_the_real_temporary_folders_is_found_by_every_name() {
        let computer = Computer::new();
        let (home, dure_home) = (computer.path("home"), computer.path("home/dure"));
        let mut temporary = vec![std::env::temp_dir()];
        if cfg!(unix) {
            temporary.push(PathBuf::from("/tmp"));
        }
        let places = Places::among(None, &temporary, &home, &dure_home).unwrap();
        for folder in &temporary {
            // Only this account can write to it, as `mktemp -d` makes one.
            let mine = tempfile::tempdir_in(folder).unwrap();
            // The folder's own name starts with a dot, which none may.
            let named = folder.join(format!("dure-answer-files-{}", std::process::id()));
            let named = named.with_extension(depth(folder).to_string());
            fs::rename(mine.keep(), &named).unwrap();
            fs::write(named.join("chart.png"), "file").unwrap();
            let in_full = dunce::canonicalize(&named).unwrap();
            let opened = [&named, &in_full]
                .map(|folder| open(&places, folder.join("chart.png").to_str().unwrap()));
            fs::remove_dir_all(&named).unwrap();
            assert_eq!(opened, [Ok(()), Ok(())], "{named:?} {in_full:?}");
        }
    }

    /// `path` as Git Bash writes it, in other letters, and with slashes.
    #[cfg(windows)]
    fn other_ways(path: &str) -> [String; 4] {
        let (drive, below) = path.split_once(":\\").unwrap();
        let below = below.replace('\\', "/");
        [
            format!("/{}/{below}", drive.to_lowercase()),
            format!("{drive}:/{below}"),
            path.to_uppercase(),
            // Behind this prefix Windows takes no `/`.
            format!(r"\\?\{}", path.replace('/', "\\")),
        ]
    }

    #[cfg(windows)]
    #[test]
    fn a_path_is_found_however_an_agent_on_windows_writes_it() {
        let computer = Computer::new();
        let whole = computer.write("home/project/out/chart.png");
        let notes = computer.write("home/notes.txt");
        for path in other_ways(&whole) {
            assert_eq!(computer.open(&path), Ok(()), "{path}");
        }
        assert_eq!(computer.open("OUT\\Chart.PNG"), Ok(()));
        for path in other_ways(&notes) {
            assert_eq!(computer.open(&path), Err(NotSent::Outside), "{path}");
        }
        // Git Bash's name for the temporary folder, and a short name of it.
        let shared = computer.path("shared");
        computer.write("shared/mine/chart.png");
        assert_eq!(computer.open("/tmp/mine/chart.png"), Ok(()));
        assert_eq!(
            computer.open("/tmp/../home/notes.txt"),
            Err(NotSent::Outside)
        );
        let long = computer.path("a long name for a folder");
        fs::rename(&shared, &long).unwrap();
        let Some(short) = short_name(&long) else {
            return; // this drive keeps none
        };
        let (home, dure_home) = (computer.path("home"), computer.path("home/dure"));
        let places = Places::among(None, std::slice::from_ref(&short), &home, &dure_home).unwrap();
        for folder in [&short, &long] {
            let chart = folder.join("mine").join("chart.png");
            assert_eq!(open(&places, chart.to_str().unwrap()), Ok(()), "{chart:?}");
        }
        // A project in there, which the agent's start names by the short name.
        computer.write("a long name for a folder/mine/out.txt");
        let (working, shared) = (short.join("mine"), std::slice::from_ref(&short));
        let places = Places::among(Some(&working), shared, &home, &dure_home).unwrap();
        for path in [
            "out.txt",
            working.join("out.txt").to_str().unwrap(),
            long.join("mine").join("out.txt").to_str().unwrap(),
        ] {
            assert_eq!(open(&places, path), Ok(()), "{path}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_short_name_does_not_send_what_is_hidden() {
        let computer = Computer::new();
        let git = computer.path("home/project/.git");
        fs::create_dir_all(&git).unwrap();
        computer.write("home/project/.git/config");
        let env = computer.write("home/project/.environment");
        for (hidden, below) in [(git.as_path(), "/config"), (Path::new(&env), "")] {
            let Some(short) = short_name(hidden) else {
                return; // this drive keeps none
            };
            let short = short.file_name().unwrap().to_str().unwrap();
            assert!(!short.starts_with('.'), "{short}");
            let short = format!("{short}{below}");
            assert_eq!(computer.open(&short), Err(NotSent::NotPlain), "{short}");
        }
    }

    /// The name of `path` in eight letters, if its drive keeps one.
    #[cfg(windows)]
    fn short_name(path: &Path) -> Option<PathBuf> {
        use std::os::windows::process::CommandExt as _;
        let mut cmd = std::process::Command::new("cmd");
        cmd.raw_arg(format!(
            r#"/d /c for %i in ("{}") do @echo %~si"#,
            path.display()
        ));
        let said = String::from_utf8(cmd.output().unwrap().stdout).unwrap();
        let short = PathBuf::from(said.trim());
        assert!(short.exists(), "{said}");
        (short.file_name() != path.file_name()).then_some(short)
    }

    #[cfg(windows)]
    #[test]
    fn a_name_windows_reads_as_another_is_not_sent() {
        let computer = Computer::new();
        let whole = computer.write("home/project/chart.png");
        fs::write(format!("{whole}:hidden"), "hidden").unwrap();
        for path in [
            "chart.png.",
            "chart.png ",
            "chart.png:hidden",
            "chart.png::$DATA",
            "NUL",
            "out\\COM1.txt",
        ] {
            // By its words alone, before the disk is asked.
            let found = computer.places("home/project").find(path);
            assert_eq!(found, Err(NotSent::NotPlain), "{path}");
        }
        for path in [
            "C:chart.png",
            "\\chart.png",
            r"\\.\NUL",
            r"\\?\GLOBALROOT\chart.png",
            r"\\server\share\chart.png",
        ] {
            assert_eq!(computer.open(path), Err(NotSent::Outside), "{path}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_link_to_the_temporary_folder_is_not_followed() {
        let computer = Computer::new();
        computer.write("home/project/chart.png");
        let link = computer.path("temporary");
        link_folder(&computer.path("home/project"), &link).unwrap();
        let (home, dure_home) = (computer.path("home"), computer.path("home/dure"));
        // As Windows gives `%TEMP%`, and without the separator at its end.
        for given in [link.join(""), link.clone()] {
            let places = Places::among(None, &[given], &home, &dure_home).unwrap();
            for path in [link.join("chart.png").to_str().unwrap(), "/tmp/chart.png"] {
                assert_eq!(open(&places, path), Err(NotSent::NotPlain), "{path}");
            }
            let behind = computer.path("home/project/chart.png");
            let behind = open(&places, behind.to_str().unwrap());
            assert_eq!(behind, Err(NotSent::Outside));
        }
    }

    #[test]
    fn a_folder_swapped_for_a_link_between_two_looks_is_not_followed() {
        let computer = Computer::new();
        // With a `~` its name may be a short one, of any folder beside it.
        let (folder, beside) = (computer.path("work~1"), computer.path("beside"));
        for folder in [&folder, &beside] {
            fs::create_dir(folder).unwrap();
        }
        let seen = through_no_link(&folder).unwrap();
        assert_eq!(long_name(&folder, seen), Some(folder.clone()));
        fs::remove_dir(&folder).unwrap();
        link_folder(&beside, &folder).unwrap();
        assert_eq!(long_name(&folder, seen), None);
        assert_eq!(through_no_link(&folder), None);
        assert_eq!(in_full(&folder.join("")), folder);
    }

    #[cfg(windows)]
    #[test]
    fn a_home_folder_by_another_name_is_no_working_folder() {
        let computer = Computer::new();
        computer.write("home/notes.txt");
        let (home, dure_home) = (computer.path("home"), computer.path("home/dure"));
        let refused = |other: &Path, home: &Path, dure_home: &Path| {
            let places = Places::among(Some(other), &[], home, dure_home).unwrap();
            // By its words alone, before the disk is asked.
            assert_eq!(places.find("notes.txt"), Err(NotSent::Outside), "{other:?}");
        };
        let other = PathBuf::from(home.to_str().unwrap().to_uppercase());
        refused(&other, &home, &dure_home);
        let long = computer.path("a person with a long name");
        fs::rename(&home, &long).unwrap();
        if let Some(short) = short_name(&long) {
            refused(&short, &long, &long.join("dure"));
        }
    }

    #[tokio::test]
    async fn an_answers_files_are_read_once_until_it_is_posted() {
        let reads = Reads::default();
        let times = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let read = |times: &Arc<std::sync::atomic::AtomicUsize>| {
            let times = Arc::clone(times);
            async move {
                times.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Sent::default()
            }
        };
        for _ in 0..2 {
            let mut result = reads.begin("answer", None, read(&times));
            result.wait_for(Option::is_some).await.unwrap();
        }
        assert!(reads.begun("answer").is_some());
        assert_eq!(times.load(std::sync::atomic::Ordering::SeqCst), 1);
        reads.forget("answer");
        assert!(reads.begun("answer").is_none());
    }
}
