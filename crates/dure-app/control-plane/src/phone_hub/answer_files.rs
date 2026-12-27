//! The files a final response names in its block (#4479), read by this backend
//! and kept with the answer, as `dure notify --file` sends one.
//!
//! `dure notify` reads a file as the agent, inside the agent's sandbox. This
//! backend has none, and any program of this account can ask it for a file a
//! message carries. So a path in a response opens only what the agent's own
//! work leaves for its person:
//! - only for an agent whose program runs on this computer;
//! - in the working folder this backend recorded, unless that holds the
//!   person's home folder, or in this account's own temporary folders; never in
//!   Dure's home, and never through a part whose name starts with a dot;
//! - a plain file of this account with one name, through no link;
//! - once, as the answer first comes in: after a restart the file at the path
//!   may be another one.
//!
//! The place is judged before the disk is touched, so a refusal outside it
//! never says whether a file is there. What was not sent, and why, stands in
//! the answer.

use std::cell::Cell;
use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, UNIX_EPOCH};

use dure_private_files::{Entry, FileId, open_owned_file_judged};
use dure_team::file::{MAX_FILE_BYTES, check_named};
use dure_team::id::{AttachmentId, ClientId};
use tokio::sync::Semaphore;

use super::notices::Sender;
use crate::ServiceState;
use crate::team::{Decided, Opened, Turn};

/// How long an answer waits for its files, all of them together.
const READS_WITHIN: Duration = Duration::from_secs(10);
/// How much later than the turn's end a file may say it was written: some
/// disks keep the time in steps of two seconds.
const WRITTEN_WITHIN_MS: i64 = 2_000;
/// One answer's files are read at a time, so the disk stays free for others.
static READS: Semaphore = Semaphore::const_new(1);

/// When this backend started. An answer from before it was in already, or its
/// files may have changed since.
pub(crate) fn started_at_ms() -> i64 {
    static STARTED: OnceLock<i64> = OnceLock::new();
    *STARTED.get_or_init(|| crate::now_ms().unwrap_or(i64::MAX))
}

/// What became of the files a response names.
#[derive(Default)]
pub(super) struct Sent {
    pub(super) attachments: Vec<AttachmentId>,
    /// One line for each file that was not sent.
    pub(super) not_sent: Vec<String>,
}

/// Why a file was not sent, as the person reads it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NotSent {
    AnotherComputer,
    Late,
    Outside,
    Hidden,
    Missing,
    NotPlain,
    Changed,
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
            Self::Hidden => "a part of its path starts with a dot",
            Self::Missing => "there is no such file",
            Self::NotPlain => "it is not a plain file of this account, or a link leads to it",
            Self::Changed => "it changed after the answer",
            Self::Empty => "it is empty",
            Self::TooLarge => "it is over 32 MiB",
            Self::Slow => "reading it took too long",
            Self::Failed => "it could not be read",
        }
    }
}

/// Reads the files `named` in the response of `turn`, which ended at
/// `finished_at_ms`, and keeps each for its message to carry.
pub(super) async fn send(
    state: &ServiceState,
    opened: &Opened,
    turn: &Turn,
    sender: Option<&Sender>,
    finished_at_ms: Option<i64>,
    named: &[&str],
) -> Sent {
    let mut sent = Sent::default();
    if named.is_empty() {
        return sent;
    }
    let until = Instant::now() + READS_WITHIN;
    let may = may_read(state, sender, finished_at_ms).await;
    let reading = tokio::time::timeout_at(until.into(), READS.acquire()).await;
    for (nth, path) in named.iter().enumerate() {
        let kept = match (&may, &reading) {
            (Err(why), _) => Err(*why),
            (Ok(_), Err(_) | Ok(Err(_))) => Err(NotSent::Slow),
            (Ok((places, finished)), Ok(Ok(_))) => {
                keep(opened, turn, places, path, (nth, *finished, until)).await
            }
        };
        match kept {
            Ok(attachment) => sent.attachments.push(attachment),
            Err(why) => {
                sent.not_sent
                    .push(format!("File not sent: {} ({}).", shown(path), why.why()));
            }
        }
    }
    sent
}

/// The places the agent's files may be in, and when its turn ended.
async fn may_read(
    state: &ServiceState,
    sender: Option<&Sender>,
    finished_at_ms: Option<i64>,
) -> Result<(Places, i64), NotSent> {
    let sender = sender.ok_or(NotSent::Failed)?;
    let in_cloud = state.store.agent_runs_in_cloud(&sender.agent_id).await;
    let in_cloud = in_cloud.map_err(|_| NotSent::Failed)?;
    let finished = first_read_here(in_cloud, finished_at_ms, started_at_ms())?;
    let working = match &sender.workspace_id {
        Some(id) => state.store.workspace(id).await.ok().flatten(),
        None => None,
    };
    let working = working.map(|workspace| PathBuf::from(workspace.root_path));
    let dure_home = state.home.clone();
    tokio::task::spawn_blocking(move || {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
        let home = home.filter(|home| !home.is_empty()).map(PathBuf::from);
        let mut temporary = vec![std::env::temp_dir()];
        if cfg!(unix) {
            temporary.push(PathBuf::from("/tmp"));
        }
        Places::of(working, temporary, home.as_deref(), &dure_home)
    })
    .await
    .ok()
    .flatten()
    .map(|places| (places, finished))
    .ok_or(NotSent::Failed)
}

/// When a turn ended whose files are on this computer and not read before.
fn first_read_here(
    in_cloud: bool,
    finished_at_ms: Option<i64>,
    started_at_ms: i64,
) -> Result<i64, NotSent> {
    // Its paths mean another computer's files, whatever folder is recorded
    // for its project here.
    if in_cloud {
        return Err(NotSent::AnotherComputer);
    }
    let finished = finished_at_ms.filter(|at| *at >= started_at_ms);
    finished.ok_or(NotSent::Late)
}

async fn keep(
    opened: &Opened,
    turn: &Turn,
    places: &Places,
    path: &str,
    (nth, finished_at_ms, until): (usize, i64, Instant),
) -> Result<AttachmentId, NotSent> {
    let found = places.find(path)?;
    let never = places.never.clone();
    let file = tokio::task::spawn_blocking(move || found.open(&never, finished_at_ms));
    // A disk that does not answer holds nothing up but its own thread.
    let file = tokio::time::timeout_at(until.into(), file)
        .await
        .map_err(|_| NotSent::Slow)?
        .map_err(|_| NotSent::Failed)??;
    let client_id = ClientId::new(format!("{}-file-{nth}", turn.client_id.as_str()))
        .map_err(|_| NotSent::Failed)?;
    let kept = opened
        .keep_file(turn, shown(path), client_id, file, until)
        .await
        .map_err(|_| NotSent::Failed)?;
    match kept {
        None => Err(NotSent::Slow),
        Some(Decided::Done(attachment)) => Ok(attachment),
        Some(_) => Err(NotSent::Failed),
    }
}

/// The file's own name, which is all the person is told of its path.
fn shown(path: &str) -> String {
    let name = Path::new(path).file_name().and_then(|name| name.to_str());
    name.unwrap_or("a file without a name").to_owned()
}

/// Where an agent's files for its person may be.
struct Places {
    places: Vec<Place>,
    /// Folders nothing is taken from, wherever they are: Dure's home and the
    /// person's.
    never: Vec<FileId>,
}

/// A folder files may be in, by its real path and the one it is known by:
/// on macOS `/tmp` is a link to `/private/tmp`.
struct Place {
    root: PathBuf,
    known_as: PathBuf,
    temporary: bool,
}

/// A path in one of the places, before the disk is asked about it.
#[derive(Debug, Eq, PartialEq)]
struct Found {
    root: PathBuf,
    relative: PathBuf,
    temporary: bool,
}

impl Places {
    fn of(
        working: Option<PathBuf>,
        temporary: Vec<PathBuf>,
        home: Option<&Path>,
        dure_home: &Path,
    ) -> Option<Self> {
        // Without knowing where these are, nothing says what is in them.
        let home = std::fs::canonicalize(home?).ok()?;
        let dure_home = std::fs::canonicalize(dure_home).ok()?;
        let never = [&home, &dure_home]
            .into_iter()
            .map(|folder| Some(Entry::at(folder).ok()?.id()))
            .collect::<Option<Vec<_>>>()?;
        let named = working.into_iter().map(|folder| (folder, false));
        let named = named.chain(temporary.into_iter().map(|folder| (folder, true)));
        let places = named
            .filter_map(|(known_as, temporary)| {
                let root = std::fs::canonicalize(&known_as).ok()?;
                // A working folder that holds the home folder is no work's.
                let all = !temporary && home.starts_with(&root);
                (!all && !root.starts_with(&dure_home)).then_some(Place {
                    root,
                    known_as,
                    temporary,
                })
            })
            .collect();
        Some(Self { places, never })
    }

    /// Which place `path` is in, by its words alone.
    fn find(&self, path: &str) -> Result<Found, NotSent> {
        let path = Path::new(path);
        let path = path.strip_prefix(".").unwrap_or(path);
        let below = |place: &Place| {
            if path.is_relative() {
                return (!place.temporary).then(|| path.to_path_buf());
            }
            let known = [&place.known_as, &place.root];
            let below = known.iter().find_map(|root| path.strip_prefix(root).ok());
            below.map(Path::to_path_buf)
        };
        let (place, relative) = self
            .places
            .iter()
            .filter_map(|place| Some((place, below(place)?)))
            .max_by_key(|(place, _)| place.root.components().count())
            .ok_or(NotSent::Outside)?;
        for part in relative.components() {
            match part {
                Component::Normal(name) if name.as_encoded_bytes().starts_with(b".") => {
                    return Err(NotSent::Hidden);
                }
                Component::Normal(_) => {}
                _ => return Err(NotSent::Outside),
            }
        }
        if relative.as_os_str().is_empty() {
            return Err(NotSent::NotPlain);
        }
        Ok(Found {
            root: place.root.clone(),
            relative,
            temporary: place.temporary,
        })
    }
}

impl Found {
    /// Opens it, as every folder on the way stands open.
    fn open(&self, never: &[FileId], finished_at_ms: i64) -> Result<File, NotSent> {
        let refused = || io::Error::from(io::ErrorKind::PermissionDenied);
        // A temporary folder others can put things in, such as the shared
        // `/tmp`, has one of this account's own first.
        let own = Cell::new(!self.temporary);
        let judge = |depth: usize, folder: &Entry| {
            if never.contains(&folder.id()) {
                return Err(refused());
            }
            if !own.get() {
                own.set(folder.is_this_accounts() && !folder.others_may_write());
                if depth > 0 && !own.get() {
                    return Err(refused());
                }
            }
            Ok(())
        };
        let file =
            open_owned_file_judged(&self.root, &self.relative, judge).map_err(
                |error| match error.kind() {
                    io::ErrorKind::NotFound => NotSent::Missing,
                    io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput => {
                        NotSent::NotPlain
                    }
                    _ => NotSent::Failed,
                },
            )?;
        let entry = Entry::of(&file).map_err(|_| NotSent::Failed)?;
        // A second name can be another file's, from where nothing is sent.
        if !own.get() || entry.links() != 1 {
            return Err(NotSent::NotPlain);
        }
        let written = entry.metadata().modified().ok();
        let written = written.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        let written = written.and_then(|at| i64::try_from(at.as_millis()).ok());
        if written.is_none_or(|at| at > finished_at_ms.saturating_add(WRITTEN_WITHIN_MS)) {
            return Err(NotSent::Changed);
        }
        match entry.metadata().len() {
            0 => Err(NotSent::Empty),
            bytes if bytes > MAX_FILE_BYTES => Err(NotSent::TooLarge),
            _ => Ok(file),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    /// A person's home, Dure's home in it, a project and a shared temporary
    /// folder.
    struct Computer {
        base: tempfile::TempDir,
        root: PathBuf,
    }

    impl Computer {
        fn new() -> Self {
            let base = tempfile::tempdir().unwrap();
            let root = fs::canonicalize(base.path()).unwrap();
            for folder in ["home/dure", "home/project/out", "shared/mine"] {
                fs::create_dir_all(root.join(folder)).unwrap();
            }
            mode(&root.join("shared"), 0o1777);
            mode(&root.join("shared/mine"), 0o700);
            Self { base, root }
        }

        fn path(&self, path: &str) -> PathBuf {
            self.root.join(path)
        }

        fn write(&self, path: &str) -> String {
            fs::write(self.path(path), "file").unwrap();
            self.path(path).to_str().unwrap().to_owned()
        }

        fn places(&self, working: &str) -> Places {
            Places::of(
                Some(self.path(working)),
                vec![self.path("shared")],
                Some(&self.path("home")),
                &self.path("home/dure"),
            )
            .unwrap()
        }

        fn open(&self, path: &str) -> Result<(), NotSent> {
            open(&self.places("home/project"), path)
        }
    }

    fn mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn open(places: &Places, path: &str) -> Result<(), NotSent> {
        places.find(path)?.open(&places.never, i64::MAX).map(|_| ())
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
        fs::write(computer.path("home/project/empty"), "").unwrap();
        assert_eq!(computer.open("empty"), Err(NotSent::Empty));
        let large = File::create(computer.path("home/project/large")).unwrap();
        large.set_len(MAX_FILE_BYTES + 1).unwrap();
        assert_eq!(computer.open("large"), Err(NotSent::TooLarge));
    }

    #[test]
    fn a_cloud_agent_and_an_old_answer_have_no_file_read() {
        assert_eq!(first_read_here(false, Some(20), 10), Ok(20));
        assert_eq!(
            first_read_here(true, Some(20), 10),
            Err(NotSent::AnotherComputer)
        );
        // It ended before this backend started, or nothing says when.
        assert_eq!(first_read_here(false, Some(9), 10), Err(NotSent::Late));
        assert_eq!(first_read_here(false, None, 10), Err(NotSent::Late));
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
            assert_eq!(
                computer.places("home/project").find(path),
                Err(NotSent::Outside),
                "{path}"
            );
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
    fn a_hidden_part_and_dures_home_are_never_sent() {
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
        // As the working folder, and inside it.
        computer.write("home/dure/store.db");
        let dure = computer.places("home/dure");
        assert_eq!(open(&dure, "store.db"), Err(NotSent::Outside));
        fs::create_dir_all(computer.path("home/project/state")).unwrap();
        let kept = computer.write("home/project/state/store.db");
        let inside = Places::of(
            Some(computer.path("home/project")),
            Vec::new(),
            Some(&computer.path("home")),
            &computer.path("home/project/state"),
        )
        .unwrap();
        for path in ["state/store.db", &kept] {
            assert_eq!(open(&inside, path), Err(NotSent::NotPlain));
        }
    }

    #[test]
    fn a_link_or_a_second_name_is_refused() {
        let computer = Computer::new();
        let secret = computer.write("home/notes.txt");
        symlink(&secret, computer.path("home/project/link.txt")).unwrap();
        symlink(computer.path("home"), computer.path("home/project/up")).unwrap();
        fs::hard_link(&secret, computer.path("home/project/second.txt")).unwrap();
        for path in ["link.txt", "up/notes.txt", "second.txt", "out"] {
            assert_eq!(computer.open(path), Err(NotSent::NotPlain), "{path}");
        }
    }

    #[test]
    fn a_shared_temporary_folder_needs_a_folder_nobody_else_writes_to() {
        let computer = Computer::new();
        let loose = computer.write("shared/chart.png");
        assert_eq!(computer.open(&loose), Err(NotSent::NotPlain));
        fs::create_dir_all(computer.path("shared/open/inner")).unwrap();
        let open_to_all = computer.write("shared/open/inner/chart.png");
        for (bits, expected) in [
            (0o777, Err(NotSent::NotPlain)),
            (0o770, Err(NotSent::NotPlain)),
            (0o755, Ok(())),
        ] {
            mode(&computer.path("shared/open"), bits);
            assert_eq!(computer.open(&open_to_all), expected, "{bits:o}");
        }
        // This account's own temporary folder, as `$TMPDIR` is on macOS.
        mode(&computer.path("shared"), 0o700);
        assert_eq!(computer.open(&loose), Ok(()));
    }

    #[test]
    fn both_names_of_a_folder_that_is_a_link_itself_are_taken() {
        let computer = Computer::new();
        let known_as = computer.path("tmp");
        symlink(computer.path("shared"), &known_as).unwrap();
        computer.write("shared/mine/chart.png");
        let places = Places::of(
            None,
            vec![known_as.clone()],
            Some(&computer.path("home")),
            &computer.path("home/dure"),
        )
        .unwrap();
        for root in [known_as, computer.path("shared")] {
            let path = root.join("mine/chart.png");
            assert_eq!(open(&places, path.to_str().unwrap()), Ok(()), "{path:?}");
        }
        assert_eq!(open(&places, "mine/chart.png"), Err(NotSent::Outside));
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
        assert!(found.open(&places.never, written).is_ok());
        assert_eq!(
            found.open(&places.never, written - 60_000).map(|_| ()),
            Err(NotSent::Changed)
        );
        drop(computer.base);
    }
}
