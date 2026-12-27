//! Made-up conversations in temporary homes only.

use std::os::unix::fs::PermissionsExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::{Child, Command, Stdio};

use super::*;
use crate::left_undone::take_reported;
use crate::{create_account_profile_directory, remove_account_profile_directory_at_app_root};

const AGY: &str = "antigravity";
const STATE: &str = ".gemini/antigravity-cli";
const FIRST: &str = "11111111-2222-4333-8444-555555555555";
const SECOND: &str = "66666666-7777-4888-9999-000000000000";
const PERSONS: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";

/// A home with the person's own conversation, and one account from before
/// accounts shared conversations, with two of its own.
struct Fixture {
    root: tempfile::TempDir,
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn conversation(state: &Path, id: &str, text: &str) {
    write(&state.join(format!("conversations/{id}.db")), text);
    write(&state.join(format!("brain/{id}/plan.md")), text);
    write(&state.join(format!("annotations/{id}.pbtxt")), text);
    write(&state.join(format!("presence/{id}.lock")), "");
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self {
            root: tempfile::tempdir().unwrap(),
        };
        conversation(&fixture.shared(), PERSONS, "the person's");
        for id in [FIRST, SECOND] {
            conversation(&fixture.state(), id, &format!("{id} on the account"));
        }
        write(
            &fixture.state().join("antigravity-oauth-token-unified"),
            "made-up login",
        );
        write(&fixture.state().join("conversation_summaries.db"), "index");
        fixture
    }

    fn home(&self) -> PathBuf {
        self.root.path().canonicalize().unwrap()
    }

    fn account(&self) -> PathBuf {
        self.home().join(".dure/accounts/antigravity-work")
    }

    fn state(&self) -> PathBuf {
        self.account().join(STATE)
    }

    fn shared(&self) -> PathBuf {
        self.home().join(STATE)
    }

    fn share(&self) -> Result<(), String> {
        share_conversations(AGY, &self.home(), &self.account())
    }

    fn check(&self, moving: Option<&str>) -> Result<(), String> {
        check_shareable(AGY, &self.home(), &[&self.account()], moving).map_err(String::from)
    }

    /// Stops the change at the `nth` time it reaches `step`, as a crash does:
    /// nothing after it runs, not even taking copies back.
    fn interrupt(&self, step: &'static str, nth: usize) {
        let account = Account::of(AGY, &self.home(), &self.account())
            .unwrap()
            .unwrap();
        let seen = std::cell::Cell::new(0);
        let stopped = catch_unwind(AssertUnwindSafe(|| {
            account.share(&|reached| {
                if reached == step {
                    seen.set(seen.get() + 1);
                    assert!(seen.get() != nth, "interrupted");
                }
            })
        }));
        assert!(stopped.is_err(), "{step} {nth} was never reached");
    }
}

fn read(path: PathBuf) -> String {
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn kept_in(provider: &str, home: &Path, account: &Path) -> Result<Option<PathBuf>, String> {
    own_conversations(provider, home, account).map(|own| own.map(|own| own.kept))
}

/// Everything below a folder by path, links not followed.
fn contents(folder: &Path) -> BTreeMap<PathBuf, String> {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(next) = folders.pop() {
        for entry in std::fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            let metadata = std::fs::symlink_metadata(&path).unwrap();
            let text = if metadata.is_dir() {
                folders.push(path.clone());
                "folder".into()
            } else if metadata.file_type().is_symlink() {
                format!("link {}", std::fs::read_link(&path).unwrap().display())
            } else {
                read(path.clone())
            };
            found.insert(path.strip_prefix(folder).unwrap().to_path_buf(), text);
        }
    }
    found
}

/// Another process that holds a conversation's lock, as a running agy does.
struct Holder(Child);

impl Holder {
    fn of(lock: &Path) -> Self {
        use std::io::BufRead;
        let mut child = Command::new("python3")
            .args([
                "-c",
                "import fcntl,sys,time\nf=open(sys.argv[1],'a')\nfcntl.flock(f,fcntl.LOCK_EX)\nprint('held',flush=True)\ntime.sleep(120)",
            ])
            .arg(lock)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line, "held\n");
        Self(child)
    }

    fn kill(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn an_account_shares_the_persons_conversations_and_keeps_its_own_folders() {
    let fixture = Fixture::new();
    let before = contents(&fixture.state());
    let kept = kept_in(AGY, &fixture.home(), &fixture.account()).unwrap();
    assert_eq!(kept, Some(fixture.state().join("before-sharing")));
    fixture.check(Some(FIRST)).unwrap();
    assert_eq!(
        contents(&fixture.state()),
        before,
        "a check changes nothing"
    );

    fixture.share().unwrap();

    for id in [PERSONS, FIRST, SECOND] {
        for file in [
            format!("conversations/{id}.db"),
            format!("brain/{id}/plan.md"),
            format!("annotations/{id}.pbtxt"),
        ] {
            // Through the account's link and in the shared folder: one file.
            assert_eq!(
                read(fixture.state().join(&file)),
                read(fixture.shared().join(&file))
            );
        }
    }
    // The old folders are whole, and are no second name for a shared file.
    let after = contents(&fixture.state());
    for (path, text) in &before {
        let top = path.iter().next().unwrap().to_str().unwrap();
        if ["presence", "brain", "annotations", "conversations"].contains(&top) {
            assert_eq!(
                after.get(&Path::new("before-sharing").join(path)),
                Some(text),
                "{path:?}"
            );
        } else {
            assert_eq!(
                after.get(path),
                Some(text),
                "{path:?} stays the account's own"
            );
        }
    }
    write(
        &fixture.state().join(format!("conversations/{FIRST}.db")),
        "a later turn",
    );
    assert_eq!(
        read(
            fixture
                .state()
                .join(format!("before-sharing/conversations/{FIRST}.db"))
        ),
        format!("{FIRST} on the account")
    );
    // The login and the index never reach the shared folder.
    let shared = contents(&fixture.shared());
    assert!(!shared.keys().any(|path| {
        let path = path.to_str().unwrap();
        path.contains("token") || path.contains("summaries") || path.contains(".dure-sharing")
    }));
    assert_eq!(kept_in(AGY, &fixture.home(), &fixture.account()), Ok(None));
    fixture.share().unwrap();
    assert_eq!(contents(&fixture.shared()).len(), shared.len());
}

#[test]
fn copies_keep_their_times_and_links() {
    let fixture = Fixture::new();
    let scratch = fixture.state().join(format!("brain/{FIRST}/scratch"));
    std::fs::create_dir_all(&scratch).unwrap();
    std::os::unix::fs::symlink("../plan.md", scratch.join("plan")).unwrap();
    let database = format!("conversations/{FIRST}.db");
    let old = SystemTimeOf(1_700_000_000).time();
    std::fs::File::options()
        .write(true)
        .open(fixture.state().join(&database))
        .unwrap()
        .set_modified(old)
        .unwrap();
    fixture.share().unwrap();
    let copy = fixture.shared().join(&database);
    assert_eq!(std::fs::metadata(copy).unwrap().modified().unwrap(), old);
    assert_eq!(
        std::fs::read_link(fixture.shared().join(format!("brain/{FIRST}/scratch/plan"))).unwrap(),
        Path::new("../plan.md")
    );
}

struct SystemTimeOf(u64);

impl SystemTimeOf {
    fn time(&self) -> std::time::SystemTime {
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(self.0)
    }
}

#[test]
fn going_back_loses_no_conversation_written_after_the_change() {
    const LATER: &str = "12345678-1234-4234-8234-123456789abc";
    let fixture = Fixture::new();
    let before = contents(&fixture.state());
    fixture.share().unwrap();
    // Work goes on through the account: an old conversation and a new one.
    write(
        &fixture.state().join(format!("conversations/{FIRST}.db")),
        "a later turn",
    );
    conversation(&fixture.state(), LATER, "new after the change");

    for name in ["presence", "brain", "annotations", "conversations"] {
        let place = fixture.state().join(name);
        std::fs::remove_file(&place).unwrap();
        std::fs::rename(fixture.state().join("before-sharing").join(name), &place).unwrap();
    }
    std::fs::remove_dir(fixture.state().join("before-sharing")).unwrap();

    assert_eq!(
        contents(&fixture.state()),
        before,
        "the account is as it was"
    );
    let shared = fixture.shared();
    assert_eq!(
        read(shared.join(format!("conversations/{FIRST}.db"))),
        "a later turn"
    );
    assert_eq!(
        read(shared.join(format!("conversations/{LATER}.db"))),
        "new after the change"
    );
    assert_eq!(
        read(shared.join(format!("brain/{LATER}/plan.md"))),
        "new after the change"
    );
}

#[test]
fn a_database_goes_with_the_files_beside_it_or_not_at_all() {
    let fixture = Fixture::new();
    for side in ["db-wal", "db-shm"] {
        write(
            &fixture
                .state()
                .join(format!("conversations/{FIRST}.{side}")),
            side,
        );
    }
    fixture.share().unwrap();
    for side in ["db-wal", "db-shm"] {
        assert_eq!(
            read(
                fixture
                    .shared()
                    .join(format!("conversations/{FIRST}.{side}"))
            ),
            side
        );
    }

    // The shared folder has the database with other content: neither it nor
    // the files beside it change.
    let fixture = Fixture::new();
    write(
        &fixture
            .state()
            .join(format!("conversations/{FIRST}.db-wal")),
        "wal",
    );
    write(
        &fixture.shared().join(format!("conversations/{FIRST}.db")),
        "someone else's",
    );
    let (account, shared) = (contents(&fixture.state()), contents(&fixture.shared()));
    for refused in [
        fixture.check(None),
        fixture.check(Some(FIRST)),
        fixture.share(),
    ] {
        let refused = refused.unwrap_err();
        assert!(
            refused.starts_with("account_conversations_conflict: "),
            "{refused}"
        );
    }
    assert_eq!(contents(&fixture.state()), account);
    let mut after = contents(&fixture.shared());
    after.retain(|path, _| shared.contains_key(path));
    assert_eq!(after, shared);
    assert!(
        !fixture
            .shared()
            .join(format!("conversations/{FIRST}.db-wal"))
            .exists()
    );
}

#[test]
fn a_file_that_is_no_conversation_never_refuses_the_change() {
    let fixture = Fixture::new();
    write(
        &fixture.state().join("conversations/.DS_Store"),
        "the account's",
    );
    write(
        &fixture.shared().join("conversations/.DS_Store"),
        "the person's",
    );
    fixture.share().unwrap();
    assert_eq!(
        read(fixture.shared().join("conversations/.DS_Store")),
        "the person's"
    );
    assert_eq!(
        read(
            fixture
                .state()
                .join("before-sharing/conversations/.DS_Store")
        ),
        "the account's"
    );
}

#[test]
fn an_open_conversation_refuses_the_change_until_its_process_is_gone() {
    let fixture = Fixture::new();
    let lock = fixture.state().join(format!("presence/{SECOND}.lock"));
    let mut holder = Holder::of(&lock);
    assert!(conversation_is_open(AGY, &fixture.account(), SECOND));
    assert!(!conversation_is_open(AGY, &fixture.account(), FIRST));
    let before = contents(&fixture.state());
    for refused in [fixture.check(Some(FIRST)), fixture.share()] {
        let refused = refused.unwrap_err();
        assert!(
            refused.starts_with("account_conversations_in_use: "),
            "{refused}"
        );
    }
    // Only the switch's own source may still have its conversation open, and
    // only until it stopped.
    fixture.check(Some(SECOND)).unwrap();
    assert!(fixture.share().is_err());
    assert_eq!(contents(&fixture.state()), before);

    // A killed provider leaves its file, which holds nothing back.
    holder.kill();
    assert!(lock.exists());
    assert!(!conversation_is_open(AGY, &fixture.account(), SECOND));
    fixture.share().unwrap();
    assert!(!conversation_is_open(AGY, &fixture.home(), SECOND));
}

#[test]
fn a_lock_that_cannot_be_tried_counts_as_held() {
    let fixture = Fixture::new();
    let lock = fixture.state().join(format!("presence/{FIRST}.lock"));
    std::fs::remove_file(&lock).unwrap();
    assert!(!conversation_is_open(AGY, &fixture.account(), FIRST));
    std::os::unix::fs::symlink("elsewhere", &lock).unwrap();
    assert!(conversation_is_open(AGY, &fixture.account(), FIRST));
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    assert!(conversation_is_open(AGY, &fixture.account(), FIRST));
}

#[test]
fn an_interrupted_change_stays_readable_and_the_next_launch_finishes_it() {
    for (step, nth) in [
        ("copied", 1),
        ("marked", 1),
        ("published", 1),
        ("published", 4),
        ("published", 6),
        ("linked", 1),
        ("linked", 2),
        ("linked", 3),
        ("linked", 4),
    ] {
        let fixture = Fixture::new();
        fixture.interrupt(step, nth);
        let readable = |when: &str| {
            for id in [FIRST, SECOND] {
                for file in [
                    format!("conversations/{id}.db"),
                    format!("brain/{id}/plan.md"),
                    format!("annotations/{id}.pbtxt"),
                ] {
                    assert_eq!(
                        read(fixture.state().join(&file)),
                        format!("{id} on the account"),
                        "{file} {when} {step} {nth}"
                    );
                }
            }
            assert_eq!(
                read(fixture.shared().join(format!("conversations/{PERSONS}.db"))),
                "the person's"
            );
        };
        readable("after");
        prepare_launch(AGY, &fixture.home(), &fixture.account());
        readable("finished after");
        let own = kept_in(AGY, &fixture.home(), &fixture.account()).unwrap();
        // Before the mark nothing had a name in the shared folder yet, and a
        // launch never begins a change by itself.
        assert_eq!(own.is_some(), step == "copied", "{step} {nth}");
        fixture.share().unwrap();
        readable("shared after");
        assert!(!fixture.state().join(MARKER).exists());
        assert!(
            !fixture
                .shared()
                .join(".dure-sharing-antigravity-work")
                .exists()
        );
        assert_eq!(
            read(
                fixture
                    .state()
                    .join(format!("before-sharing/conversations/{FIRST}.db"))
            ),
            format!("{FIRST} on the account")
        );
    }
}

#[test]
fn a_launch_never_starts_a_change() {
    let fixture = Fixture::new();
    let before = contents(&fixture.state());
    prepare_launch(AGY, &fixture.home(), &fixture.account());
    assert_eq!(contents(&fixture.state()), before);
}

#[test]
fn removing_an_account_leaves_what_is_behind_its_links() {
    let fixture = Fixture::new();
    fixture.share().unwrap();
    let shared = contents(&fixture.shared());
    assert_eq!(
        remove_account_profile_directory_at_app_root(
            AGY,
            &fixture.home().join(".dure"),
            "antigravity-work"
        ),
        Ok(true)
    );
    assert!(!fixture.account().exists());
    assert_eq!(contents(&fixture.shared()), shared);
}

#[test]
fn a_new_account_shares_from_the_start_and_an_old_one_is_left_alone() {
    let fixture = Fixture::new();
    let home = fixture.home();
    let new = create_account_profile_directory(AGY, home.to_str().unwrap(), "new").unwrap();
    assert_eq!(kept_in(AGY, &home, &new), Ok(None));
    assert!(!new.join(STATE).join("before-sharing").exists());
    assert_eq!(
        read(new.join(STATE).join(format!("conversations/{PERSONS}.db"))),
        "the person's"
    );
    // Signing in again to an account from before keeps it as it is.
    let before = contents(&fixture.state());
    create_account_profile_directory(AGY, home.to_str().unwrap(), "work").unwrap();
    assert_eq!(contents(&fixture.state()), before);
}

#[test]
fn a_folder_that_is_a_link_elsewhere_is_refused() {
    let fixture = Fixture::new();
    let conversations = fixture.state().join("conversations");
    std::fs::remove_dir_all(&conversations).unwrap();
    std::os::unix::fs::symlink(fixture.root.path(), &conversations).unwrap();
    for refused in [fixture.check(None), fixture.share()] {
        let refused = refused.unwrap_err();
        assert!(
            refused.starts_with("account_conversations_untrusted: "),
            "{refused}"
        );
    }
}

#[test]
fn refusals_name_no_path_and_fit_one_line() {
    let fixture = Fixture::new();
    write(
        &fixture.shared().join(format!("brain/{FIRST}/plan.md")),
        "other",
    );
    let refused = fixture.check(None).unwrap_err();
    for refusal in [refused, in_use()] {
        let (_, message) = refusal.split_once(": ").unwrap();
        assert!(
            message.len() <= 240 && !message.contains(['/', '~', '\n']),
            "{message}"
        );
    }
}

#[test]
fn other_providers_have_no_such_folders() {
    let fixture = Fixture::new();
    for provider in ["claude", "codex", "kimi", "gemini", ""] {
        assert_eq!(
            kept_in(provider, &fixture.home(), &fixture.account()),
            Ok(None)
        );
        share_conversations(provider, &fixture.home(), &fixture.account()).unwrap();
        assert!(!conversation_is_open(provider, &fixture.home(), PERSONS));
    }
    assert!(!fixture.state().join("before-sharing").exists());
}

/// `before-sharing` from an earlier change, for example after an undo that
/// copied the folder back: refused before anything is copied or stopped.
#[test]
fn an_earlier_kept_folder_refuses_the_change_before_it_begins() {
    let fixture = Fixture::new();
    write(
        &fixture.state().join("before-sharing/conversations/old.db"),
        "kept",
    );
    let (account, shared) = (contents(&fixture.state()), contents(&fixture.shared()));
    for refused in [fixture.check(Some(FIRST)), fixture.share()] {
        let refused = refused.unwrap_err();
        assert!(
            refused.starts_with("account_conversations_kept_exists: "),
            "{refused}"
        );
    }
    assert_eq!(contents(&fixture.state()), account);
    assert_eq!(contents(&fixture.shared()), shared);
}

#[test]
fn a_persons_folder_that_is_a_link_refuses_the_change_but_no_new_account() {
    let fixture = Fixture::new();
    let elsewhere = fixture.home().join("dotfiles");
    std::fs::rename(fixture.home().join(".gemini"), &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, fixture.home().join(".gemini")).unwrap();
    let before = contents(&fixture.state());
    assert!(fixture.check(Some(FIRST)).is_err());
    assert!(fixture.share().is_err());
    assert_eq!(contents(&fixture.state()), before);

    let home = fixture.home();
    let new = create_account_profile_directory(AGY, home.to_str().unwrap(), "new").unwrap();
    assert!(kept_in(AGY, &home, &new).unwrap().is_some());
}

#[test]
fn a_pipe_holds_nothing_to_keep_and_refuses_nothing() {
    let fixture = Fixture::new();
    for folder in ["brain".to_string(), format!("brain/{FIRST}")] {
        let pipe = fixture.state().join(folder).join("s");
        let pipe = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    }
    fixture.check(None).unwrap();
    fixture.share().unwrap();
    assert!(!fixture.shared().join("brain/s").exists());
    assert!(!fixture.shared().join(format!("brain/{FIRST}/s")).exists());
    assert!(
        fixture
            .shared()
            .join(format!("brain/{FIRST}/plan.md"))
            .exists()
    );
}

#[test]
fn a_file_that_cannot_be_read_refuses_the_change_and_leaves_no_copies() {
    if unsafe { libc::geteuid() } == 0 {
        return; // Root reads every file.
    }
    let fixture = Fixture::new();
    let closed = fixture.state().join(format!("brain/{SECOND}/plan.md"));
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
    let shared = contents(&fixture.shared());
    for refused in [fixture.check(None), fixture.share()] {
        assert!(
            refused
                .unwrap_err()
                .starts_with("account_conversations_io: ")
        );
    }
    let mut after = contents(&fixture.shared());
    after.retain(|path, _| path.starts_with(".dure-sharing-antigravity-work"));
    assert!(after.is_empty(), "{after:?}");
    assert!(
        shared
            .keys()
            .all(|path| fixture.shared().join(path).exists())
    );
}

#[test]
fn a_read_only_conversation_folder_is_shared_as_it_is() {
    let fixture = Fixture::new();
    let folder = fixture.state().join(format!("brain/{FIRST}"));
    let nested = folder.join("scratch/deep");
    write(&nested.join("a.txt"), "deep");
    for read_only in [&nested, &folder] {
        std::fs::set_permissions(read_only, std::fs::Permissions::from_mode(0o555)).unwrap();
    }
    // Also after a crash left copies of it behind.
    fixture.interrupt("copied", 1);
    fixture.share().unwrap();
    let shared = fixture.shared().join(format!("brain/{FIRST}"));
    assert_eq!(read(shared.join("scratch/deep/a.txt")), "deep");
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&shared), 0o555);
    for opened in [
        shared.clone(),
        shared.join("scratch/deep"),
        fixture
            .state()
            .join(format!("before-sharing/brain/{FIRST}")),
        fixture
            .state()
            .join(format!("before-sharing/brain/{FIRST}/scratch/deep")),
    ] {
        std::fs::set_permissions(opened, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn two_accounts_with_one_conversation_are_refused_before_either_changes() {
    let fixture = Fixture::new();
    let other = fixture.home().join(".dure/accounts/antigravity-home");
    conversation(&other.join(STATE), FIRST, "went on elsewhere");
    let accounts = [fixture.account(), other];
    let accounts: Vec<&Path> = accounts.iter().map(PathBuf::as_path).collect();
    for moving in [None, Some(FIRST), Some(SECOND)] {
        let refused = check_shareable(AGY, &fixture.home(), &accounts, moving).unwrap_err();
        assert_eq!(
            refused.fact,
            Some(RefusalFact::Conversation(FIRST.to_owned()))
        );
        let refused = refused.check;
        assert!(
            refused.starts_with("account_conversations_conflict: "),
            "{refused}"
        );
    }
}

/// A file beside a database the shared folder lacks belongs to neither.
#[test]
fn a_leftover_beside_a_missing_database_refuses_the_change() {
    let fixture = Fixture::new();
    write(
        &fixture
            .shared()
            .join(format!("conversations/{FIRST}.db-wal")),
        "left over",
    );
    for refused in [fixture.check(None), fixture.share()] {
        let refused = refused.unwrap_err();
        assert!(
            refused.starts_with("account_conversations_conflict: "),
            "{refused}"
        );
    }
}

/// Interrupted between the files of one database, then written to again by a
/// provider started by hand: the next attempt shares the newer files, and no
/// file of the older set stays beside them.
#[test]
fn half_a_published_database_never_meets_a_newer_one() {
    let fixture = Fixture::new();
    let side = fixture
        .state()
        .join(format!("conversations/{FIRST}.db-wal"));
    write(&side, "old wal");
    // Four entries of brain/ and annotations/, then the first side file.
    fixture.interrupt("published", 5);
    let shared = |name: &str| {
        fixture
            .shared()
            .join(format!("conversations/{FIRST}.{name}"))
    };
    assert!(shared("db-wal").exists() && !shared("db").exists());
    std::fs::remove_file(&side).unwrap();
    write(
        &fixture.state().join(format!("conversations/{FIRST}.db")),
        "newer",
    );
    prepare_launch(AGY, &fixture.home(), &fixture.account());
    assert_eq!(kept_in(AGY, &fixture.home(), &fixture.account()), Ok(None));
    assert_eq!(read(shared("db")), "newer");
    assert!(!shared("db-wal").exists());
}

/// Shares with `at` run once, when `step` is reached the `nth` time.
fn share_meeting(
    fixture: &Fixture,
    step: &'static str,
    nth: usize,
    at: impl Fn(),
) -> Result<(), String> {
    let seen = std::cell::Cell::new(0);
    Account::of(AGY, &fixture.home(), &fixture.account())
        .unwrap()
        .unwrap()
        .share(&|reached| {
            if reached == step {
                seen.set(seen.get() + 1);
                if seen.get() == nth {
                    at();
                }
            }
        })
}

/// A provider that opened its database before the folders changed places
/// writes to the one kept aside. The account goes back to its own folders
/// with that turn, instead of hiding it.
#[test]
fn a_turn_written_while_the_folders_change_places_is_not_lost() {
    let fixture = Fixture::new();
    let shared = contents(&fixture.shared());
    let kept = fixture
        .state()
        .join(format!("before-sharing/conversations/{FIRST}.db"));
    let refused = share_meeting(&fixture, "linked", 4, || write(&kept, "one more turn"));
    assert!(
        refused
            .unwrap_err()
            .starts_with("account_conversations_in_use: ")
    );
    assert_eq!(
        read(fixture.state().join(format!("conversations/{FIRST}.db"))),
        "one more turn"
    );
    assert!(!fixture.state().join("before-sharing").exists());
    assert!(!fixture.state().join(MARKER).exists());
    assert_eq!(contents(&fixture.shared()), shared);
    fixture.share().unwrap();
    assert_eq!(
        read(fixture.shared().join(format!("conversations/{FIRST}.db"))),
        "one more turn"
    );
}

/// The person's own provider went on in a conversation that just got its name
/// there, and then the change is refused: that turn stays where it is.
#[test]
fn taking_copies_back_leaves_a_conversation_somebody_went_on_in() {
    let fixture = Fixture::new();
    let name = format!("conversations/{FIRST}.db");
    let refused = share_meeting(&fixture, "published", 6, || {
        write(&fixture.shared().join(&name), "a turn of the person's");
        write(
            &fixture.state().join(format!("conversations/{SECOND}.db")),
            "and one here",
        );
    });
    assert!(refused.is_err());
    assert_eq!(read(fixture.shared().join(&name)), "a turn of the person's");
    assert!(
        !fixture
            .shared()
            .join(format!("conversations/{SECOND}.db"))
            .exists()
    );
    assert_eq!(
        read(fixture.state().join(&name)),
        format!("{FIRST} on the account")
    );
}

#[test]
fn a_launch_makes_the_shared_folders_again_where_they_are_gone() {
    let fixture = Fixture::new();
    fixture.share().unwrap();
    std::fs::rename(
        fixture.home().join(".gemini"),
        fixture.home().join("moved-away"),
    )
    .unwrap();
    let conversation = fixture.state().join(format!("conversations/{PERSONS}.db"));
    assert!(std::fs::write(&conversation, "x").is_err());
    prepare_launch(AGY, &fixture.home(), &fixture.account());
    std::fs::write(&conversation, "x").unwrap();
    assert!(fixture.shared().join("presence").is_dir());
}

/// What an account is left without is told by its own name.
#[test]
fn a_shared_folder_that_cannot_be_made_is_reported() {
    let fixture = Fixture::new();
    fixture.share().unwrap();
    let persons = fixture.home().join(".gemini");
    std::fs::rename(&persons, fixture.home().join("moved-away")).unwrap();
    std::fs::write(&persons, "no folder").unwrap();
    let _ = take_reported();
    prepare_launch(AGY, &fixture.home(), &fixture.account());
    assert_eq!(
        take_reported().first(),
        Some(&LeftUndone::ConversationFolder)
    );

    let new = fixture.account().with_file_name("antigravity-new");
    std::fs::create_dir(&new).unwrap();
    share_new_account(AGY, &fixture.home(), &new);
    assert_eq!(take_reported(), [LeftUndone::NewAccountConversations]);
}

#[test]
fn a_conversation_is_there_by_its_database() {
    let fixture = Fixture::new();
    assert!(has_conversation(AGY, &fixture.account(), FIRST));
    assert!(!has_conversation(AGY, &fixture.home(), FIRST));
    std::fs::remove_file(fixture.state().join(format!("conversations/{FIRST}.db"))).unwrap();
    assert!(!has_conversation(AGY, &fixture.account(), FIRST));
    fixture.share().unwrap();
    assert!(has_conversation(AGY, &fixture.account(), PERSONS));
}

/// Whether the account is on its own folders alone, as before any change.
fn is_back_on_its_own(fixture: &Fixture) -> bool {
    ["presence", "brain", "annotations", "conversations"]
        .iter()
        .all(|name| {
            std::fs::symlink_metadata(fixture.state().join(name)).is_ok_and(|entry| entry.is_dir())
        })
        && !fixture.state().join("before-sharing").exists()
        && !fixture.state().join(MARKER).exists()
}

/// The files of one conversation, with what each says, in `state`.
fn files_of(state: &Path, id: &str) -> Vec<(PathBuf, String)> {
    contents(state)
        .into_iter()
        .filter(|(path, text)| {
            let path = path.to_str().unwrap();
            path.contains(id) && text != "folder" && !path.starts_with("presence")
        })
        .collect()
}

/// SQLite writes a turn to the `-wal` and leaves the database as it was. The
/// person's own provider went on in a published copy and was killed, and then
/// the change is refused: without its database, that turn could not be read.
#[test]
fn a_turn_in_a_new_side_file_keeps_its_whole_conversation_shared() {
    let fixture = Fixture::new();
    let wal = format!("conversations/{FIRST}.db-wal");
    let refused = share_meeting(&fixture, "published", 6, || {
        write(&fixture.shared().join(&wal), "a turn of the person's");
        write(
            &fixture.state().join(format!("conversations/{SECOND}.db")),
            "and one here",
        );
    });
    assert!(refused.is_err());
    let copied = format!("{FIRST} on the account");
    assert_eq!(
        files_of(&fixture.shared(), FIRST),
        [
            (format!("annotations/{FIRST}.pbtxt"), copied.clone()),
            (format!("brain/{FIRST}/plan.md"), copied.clone()),
            (format!("conversations/{FIRST}.db"), copied),
            (wal, "a turn of the person's".into()),
        ]
        .map(|(path, text)| (PathBuf::from(path), text))
    );
    assert_eq!(files_of(&fixture.shared(), SECOND), []);
    assert!(is_back_on_its_own(&fixture));
}

/// The same for a turn that only left something in the artifacts.
#[test]
fn a_changed_artifact_folder_keeps_its_database_shared() {
    let fixture = Fixture::new();
    let refused = share_meeting(&fixture, "published", 6, || {
        write(
            &fixture.shared().join(format!("brain/{FIRST}/new.md")),
            "written by the person's",
        );
        write(
            &fixture.state().join(format!("conversations/{SECOND}.db")),
            "and one here",
        );
    });
    assert!(refused.is_err());
    assert_eq!(files_of(&fixture.shared(), FIRST).len(), 4);
    assert_eq!(files_of(&fixture.shared(), SECOND), []);
    assert!(is_back_on_its_own(&fixture));
}

/// Interrupted between two links, and somebody went on in a published copy
/// before the next launch, so the change can't be finished. Half linked, the
/// agent would write its database in one place and its artifacts in another.
#[test]
fn an_interrupted_change_that_cannot_be_finished_goes_back() {
    for links in 1..=3 {
        let fixture = Fixture::new();
        let before = contents(&fixture.state());
        fixture.interrupt("linked", links);
        let continued = fixture.shared().join(format!("conversations/{FIRST}.db"));
        write(&continued, "a turn of the person's");
        for launch in 1..=2 {
            prepare_launch(AGY, &fixture.home(), &fixture.account());
            assert!(
                is_back_on_its_own(&fixture),
                "{links} links, launch {launch}"
            );
            assert_eq!(contents(&fixture.state()), before, "{links} {launch}");
            assert_eq!(read(continued.clone()), "a turn of the person's");
            assert_eq!(files_of(&fixture.shared(), FIRST).len(), 3);
            assert_eq!(files_of(&fixture.shared(), SECOND), []);
        }
    }
}

/// The copies are made after the agent stopped, so room for them is asked
/// for before that, of both accounts together.
#[test]
fn a_disk_without_room_for_the_copies_refuses_before_anything_stops() {
    let fixture = Fixture::new();
    let other = fixture.home().join(".dure/accounts/antigravity-home");
    conversation(&other.join(STATE), PERSONS, "the person's");
    let database = fixture.state().join(format!("conversations/{SECOND}.db"));
    let file = std::fs::File::create(database).unwrap();
    file.set_len(3_000_000_000).unwrap();
    let account = fixture.account();
    let before = contents_but(&fixture.state(), SECOND);
    let check = |free, clones| {
        check_shareable_on(
            AGY,
            &fixture.home(),
            &[&account, &other],
            Some(FIRST),
            &|_| Ok(Disk { free, clones }),
        )
    };
    let refused = check(3_200_000_000, false).unwrap_err();
    // What a client shows in its own words: the room it checked for.
    assert!(
        matches!(
            refused.fact,
            Some(RefusalFact::Room { needed, free: 3_200_000_000 })
                if (3_400_000_000..3_401_000_000).contains(&needed)
        ),
        "{refused:?}"
    );
    assert_eq!(
        refused.check,
        "account_conversations_no_space: sharing copies 3.0 GB of conversations, and this disk \
         has 3.2 GB free; make room for 3.4 GB and try again. Nothing was changed"
    );
    check(3_500_000_000, false).unwrap();
    check(1_000, true).unwrap();
    // The real disk answers, and the check leaves nothing behind.
    let disk = Disk::of(&fixture.state()).unwrap();
    assert!(disk.free > 0);
    assert_eq!(contents_but(&fixture.state(), SECOND), before);
}

/// Every entry of a home, folders too, but for the locks Dure keeps for all
/// its changes of account folders.
fn entries_below(home: &Path) -> Vec<PathBuf> {
    contents_but(home, ".overlay-locks")
}

/// A disk with room when it was asked can fill up while the copies are made.
/// The change goes back whole: no copy, no half of one, no link, no mark.
#[test]
fn a_disk_that_fills_up_halfway_leaves_nothing_behind() {
    for full_at in 1..=6 {
        let fixture = Fixture::new();
        let before = entries_below(&fixture.home());
        let texts = contents(&fixture.state());
        let copied = std::cell::Cell::new(0);
        let account = Account::of(AGY, &fixture.home(), &fixture.account())
            .unwrap()
            .unwrap();
        let refused = account.share_with(
            &|own, copy| {
                copied.set(copied.get() + 1);
                if copied.get() < full_at {
                    return copy_entry(own, copy);
                }
                // What a full disk leaves of a file, and of a folder.
                let begun = if own.is_dir() {
                    std::fs::create_dir(copy)?;
                    copy.join("plan.md")
                } else {
                    copy.to_path_buf()
                };
                std::fs::write(begun, "ha")?;
                Err(ErrorKind::StorageFull.into())
            },
            &|_| {},
        );
        assert_eq!(copied.get(), full_at);
        assert_eq!(
            refused.unwrap_err(),
            "account_conversations_no_space: the disk ran out of room, so no conversation was \
             shared; make room and try again"
        );
        assert_eq!(entries_below(&fixture.home()), before, "copy {full_at}");
        assert_eq!(contents(&fixture.state()), texts, "copy {full_at}");
        // With room again it works as if it had never been tried.
        fixture.share().unwrap();
    }
}

/// The same on a disk that is really full. Needs a small one, without clones:
/// `DURE_TEST_SMALL_DISK`, or a container's `/dev/shm`.
#[test]
#[ignore = "needs a small disk of its own"]
fn a_small_disk_that_is_full_leaves_nothing_behind() {
    let disk = std::env::var_os("DURE_TEST_SMALL_DISK")
        .map_or_else(|| PathBuf::from("/dev/shm"), PathBuf::from);
    let fixture = Fixture {
        root: tempfile::tempdir_in(&disk).unwrap(),
    };
    for (id, part) in [(FIRST, 4), (SECOND, 3)] {
        conversation(&fixture.state(), id, "begun");
        let free = fs2::available_space(&disk).unwrap();
        assert!(free < 512_000_000, "{} has {free} free", disk.display());
        let bytes = vec![7; usize::try_from(free * part / 10).unwrap()];
        std::fs::write(
            fixture.state().join(format!("conversations/{id}.db")),
            bytes,
        )
        .unwrap();
    }
    let entries = entries_below(&fixture.home());
    let refused = fixture.share().unwrap_err();
    assert!(refused.starts_with("account_conversations_no_space: the disk ran out"));
    assert_eq!(entries_below(&fixture.home()), entries);
    assert!(fixture.state().join("conversations").is_dir());
    assert!(!fixture.state().join(KEPT_FOLDER).exists());
}

fn contents_but(folder: &Path, id: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(next) = folders.pop() {
        for entry in std::fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path.clone());
            }
            if !path.to_str().unwrap().contains(id) {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// An account with nothing of its own copies nothing, so a full disk is no
/// reason to refuse it.
#[test]
fn a_full_disk_refuses_only_copies() {
    let full = Disk {
        free: 0,
        clones: false,
    };
    require_space(0, &full).unwrap();
    let refused = require_space(1, &full).unwrap_err().check;
    let (_, message) = refused.split_once(": ").unwrap();
    assert!(
        message.len() <= 240 && !message.contains(['/', '~', '\n']),
        "{message}"
    );
}

/// Only a loose file may stay in the kept folder alone, and it is counted.
/// What the system drops into folders is not.
#[test]
fn loose_files_that_stay_behind_are_counted_without_the_systems_own() {
    let fixture = Fixture::new();
    let own = || own_conversations(AGY, &fixture.home(), &fixture.account()).unwrap();
    assert_eq!(own().unwrap().stays_behind, 0);
    for (name, shared) in [
        ("brain/notes.txt", "other"),
        ("conversations/index.json", "other"),
        ("brain/same.txt", "mine"),
        ("brain/.DS_Store", "other"),
        ("conversations/._index.json", "other"),
    ] {
        write(&fixture.state().join(name), "mine");
        write(&fixture.shared().join(name), shared);
    }
    write(&fixture.state().join("brain/only-mine.txt"), "mine");
    assert_eq!(own().unwrap().stays_behind, 2);
    fixture.share().unwrap();
    assert_eq!(own(), None);
    let kept = fixture.state().join("before-sharing");
    assert_eq!(read(kept.join("brain/notes.txt")), "mine");
    assert_eq!(read(fixture.shared().join("brain/notes.txt")), "other");
    assert_eq!(read(fixture.shared().join("brain/only-mine.txt")), "mine");
}

/// agy also nests conversations in folders whose names are no plain ID, and
/// may name a database otherwise one day. Those never stay behind.
#[test]
fn a_folder_or_database_with_other_content_refuses_whatever_its_name() {
    for name in ["brain/v1/realm/actor/plan.md", "conversations/team-1.db"] {
        let fixture = Fixture::new();
        write(&fixture.state().join(name), "mine");
        write(&fixture.shared().join(name), "other");
        let before = contents(&fixture.state());
        for refused in [
            fixture.check(None),
            fixture.check(Some(FIRST)),
            fixture.share(),
        ] {
            let refused = refused.unwrap_err();
            assert!(
                refused.starts_with("account_conversations_conflict: "),
                "{name}: {refused}"
            );
        }
        assert_eq!(contents(&fixture.state()), before);
    }
}

/// Interrupted between two links, and then the agent went on before anything
/// finished the change: its database in its own folder, its artifacts through
/// the link in the shared one. The next change that goes through, a launch's
/// or a switch's, brings the halves together, also of a new conversation.
#[test]
fn a_conversation_in_two_halves_comes_together_again() {
    const LATER: &str = "12345678-1234-4234-8234-123456789abc";
    for by_launch in [true, false] {
        let fixture = Fixture::new();
        // `presence` and `brain` are linked, the other two are not.
        fixture.interrupt("linked", 2);
        for (id, database) in [(FIRST, "with a later turn"), (LATER, "a new one")] {
            write(
                &fixture.state().join(format!("conversations/{id}.db")),
                database,
            );
            write(
                &fixture.state().join(format!("brain/{id}/later.md")),
                "written later",
            );
        }
        assert_eq!(
            read(fixture.shared().join(format!("brain/{FIRST}/later.md"))),
            "written later"
        );
        if by_launch {
            prepare_launch(AGY, &fixture.home(), &fixture.account());
        } else {
            fixture.check(None).unwrap();
            fixture.share().unwrap();
        }
        assert_eq!(
            own_conversations(AGY, &fixture.home(), &fixture.account()),
            Ok(None)
        );
        for folder in [fixture.shared(), fixture.state()] {
            for (id, database) in [(FIRST, "with a later turn"), (LATER, "a new one")] {
                assert_eq!(
                    read(folder.join(format!("conversations/{id}.db"))),
                    database
                );
                assert_eq!(
                    read(folder.join(format!("brain/{id}/later.md"))),
                    "written later"
                );
            }
            assert_eq!(
                read(folder.join(format!("brain/{FIRST}/plan.md"))),
                format!("{FIRST} on the account")
            );
            assert!(folder.join(format!("conversations/{SECOND}.db")).exists());
        }
    }
}

/// The same, but somebody else went on in the published copy as well: two
/// later versions, of which neither may be dropped.
#[test]
fn two_later_versions_of_one_conversation_are_never_merged() {
    let fixture = Fixture::new();
    fixture.interrupt("linked", 2);
    let name = format!("conversations/{FIRST}.db");
    write(&fixture.state().join(&name), "the agent's later turn");
    write(&fixture.shared().join(&name), "the person's later turn");
    assert!(
        fixture
            .check(None)
            .unwrap_err()
            .starts_with("account_conversations_conflict: ")
    );
    prepare_launch(AGY, &fixture.home(), &fixture.account());
    assert!(is_back_on_its_own(&fixture));
    assert_eq!(read(fixture.state().join(&name)), "the agent's later turn");
    assert_eq!(
        read(fixture.shared().join(&name)),
        "the person's later turn"
    );
}

#[path = "conversation_projects_tests.rs"]
mod projects;
