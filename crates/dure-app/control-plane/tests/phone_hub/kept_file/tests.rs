//! The kept file over the server details, which it was made for.

use super::*;
use crate::backend_log;
use crate::phone_hub::kept_boxes::KeptBoxes;
use dure_phone_hub::box_access::BoxAccess;
use serde_json::{Value, json};
#[cfg(unix)]
use std::os::unix::fs::symlink;

/// A home with the hub's folder, and what keeps its servers.
struct Home {
    root: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        crate::ensure_owner_subdirectory(root.path(), "phone-hub").unwrap();
        Self { root }
    }

    fn directory(&self) -> PathBuf {
        self.root.path().join("phone-hub")
    }

    fn file(&self) -> PathBuf {
        self.directory().join(<Vec<BoxAccess>>::FILE)
    }

    /// The next host of this home, which hears that the hub is on.
    fn on(&self) -> KeptBoxes {
        let boxes = KeptBoxes::new(&self.directory(), unheard());
        boxes.follow(Switch::On).unwrap();
        boxes
    }

    fn text(&self) -> String {
        fs::read_to_string(self.file()).unwrap()
    }
}

/// For tests that look at what is kept itself.
fn unheard() -> Heard<Vec<BoxAccess>> {
    Box::new(|_| {})
}

fn key(id: &str, host: &str) -> BoxAccess {
    of(json!({
        "id": id, "auth": "key", "host": host, "port": 22, "user": "dev",
        "key_path": "/keys/gate", "ssh_config_alias": null, "known_hosts_name": null,
        "route_digest": null,
    }))
}

fn of(access: Value) -> BoxAccess {
    serde_json::from_value(access).unwrap()
}

/// The next host reads what the screen told, from a file only its owner can.
#[test]
fn the_next_host_reads_how_servers_are_reached() {
    let home = Home::new();
    let told = vec![
        key("gate", "gate.example"),
        of(json!({ "id": "vault", "auth": "password" })),
    ];
    home.on().tell(told.clone());
    #[cfg(unix)]
    assert_eq!(fs::metadata(home.file()).unwrap().mode() & 0o777, 0o600);
    #[cfg(windows)]
    dure_private_files::assert_owner_regular_file(&home.file()).unwrap();
    assert_eq!(home.on().value(), told);
}

/// A server that moved or went is never reached by what was told before:
/// memory and file change with the sidebar that says so.
#[test]
fn each_sidebar_replaces_every_server() {
    let home = Home::new();
    let boxes = home.on();
    boxes.tell(vec![
        key("gate", "old.example"),
        key("gone", "gone.example"),
    ]);
    boxes.flush();

    boxes.tell(vec![key("gate", "new.example")]);
    assert_eq!(boxes.value(), [key("gate", "new.example")]);
    boxes.flush();
    let text = home.text();
    assert!(text.contains("new.example"), "{text}");
    assert!(!text.contains("old.example"), "{text}");
    assert!(!text.contains("gone"), "{text}");

    boxes.tell(Vec::new());
    assert!(boxes.value().is_empty());
    boxes.flush();
    assert!(!home.file().exists(), "no server is left to keep");
}

/// The screen publishes on every live change; the file is written when a
/// server changed.
#[test]
fn a_sidebar_with_the_same_servers_writes_nothing() {
    let home = Home::new();
    home.on().tell(vec![key("gate", "gate.example")]);
    let identity = || dure_private_files::Entry::at(&home.file()).unwrap().id();
    let written = identity();
    let boxes = home.on();
    boxes.tell(vec![key("gate", "gate.example")]);
    boxes.flush();
    assert_eq!(identity(), written);
    boxes.tell(vec![key("gate", "moved.example")]);
    boxes.flush();
    assert_ne!(identity(), written);
}

/// Off, nothing is kept: the file goes, with what a crash left of one being
/// written, and a sidebar the attached screen still publishes keeps nothing.
#[test]
fn nothing_is_kept_while_the_hub_is_off() {
    let home = Home::new();
    let boxes = home.on();
    boxes.tell(vec![key("gate", "gate.example")]);
    boxes.flush();
    let torn = home.directory().join("box-access.tmp-1-2");
    fs::write(&torn, "gate.example").unwrap();
    let other = home.directory().join("screen-layout.json");
    fs::write(&other, "{}").unwrap();

    boxes.follow(Switch::Off).unwrap();
    assert!(boxes.value().is_empty());
    assert!(!home.file().exists());
    assert!(!torn.exists());
    assert!(other.exists(), "only its own files");

    boxes.tell(vec![key("gate", "gate.example")]);
    boxes.flush();
    assert!(boxes.value().is_empty());
    assert!(!home.file().exists());

    boxes.follow(Switch::On).unwrap();
    assert!(boxes.value().is_empty(), "on again, until it is told");
    boxes.tell(vec![key("gate", "gate.example")]);
    boxes.flush();
    assert_eq!(home.on().value(), [key("gate", "gate.example")]);
}

/// A host that finds the hub off deletes what the last one left there.
#[test]
fn a_host_that_begins_with_the_hub_off_deletes_the_file() {
    let home = Home::new();
    home.on().tell(vec![key("gate", "gate.example")]);
    KeptBoxes::new(&home.directory(), unheard())
        .follow(Switch::Off)
        .unwrap();
    assert!(!home.file().exists());
}

/// What failed for this file since the log was last looked at.
fn steps_in_the_log() -> Vec<String> {
    let recorded = backend_log::take_recorded();
    let routes = recorded
        .iter()
        .filter(|event| event.field("file") == Some(&"server_routes".into()));
    routes
        .filter_map(|event| event.field("step")?.as_str().map(str::to_string))
        .collect()
}

/// Off says when the file could not be deleted. Memory is clear all the same,
/// and the next time it is said tries again.
#[test]
fn off_fails_while_the_file_stays() {
    let home = Home::new();
    let boxes = home.on();
    boxes.tell(vec![key("gate", "gate.example")]);
    boxes.flush();
    fs::remove_file(home.file()).unwrap();
    fs::create_dir(home.file()).unwrap();

    let _ = backend_log::take_recorded();
    assert!(boxes.follow(Switch::Off).is_err());
    assert_eq!(steps_in_the_log(), ["remove"]);
    assert!(boxes.value().is_empty());

    fs::remove_dir(home.file()).unwrap();
    boxes.follow(Switch::Off).unwrap();
}

/// A file this host must not go by is no servers, not a failure to host: one
/// others can read, one that is a link, one of a later version, one torn. What
/// the screen tells next replaces it, and never writes through a link.
#[test]
fn a_file_that_is_not_good_is_replaced() {
    let good = json!({
        "box_access_version": 1, "boxes": [key("gate", "gate.example")],
    })
    .to_string();
    let later = good.replace("\"box_access_version\":1", "\"box_access_version\":2");
    assert_ne!(good, later);
    let replaced = |what: &str, put: &dyn Fn(&Path)| {
        let home = Home::new();
        put(&home.file());
        let boxes = home.on();
        assert!(boxes.value().is_empty(), "{what}");

        boxes.tell(vec![key("gate", "next.example")]);
        boxes.flush();
        let file = fs::symlink_metadata(home.file()).unwrap();
        assert!(file.is_file(), "{what}");
        #[cfg(unix)]
        assert_eq!(file.mode() & 0o777, 0o600, "{what}");
        #[cfg(windows)]
        dure_private_files::assert_owner_regular_file(&home.file()).unwrap();
        assert_eq!(home.on().value(), [key("gate", "next.example")], "{what}");
    };
    replaced("read by others", &|file| {
        crate::fixture_files::write_private(file, &good);
        dure_backend_client::test_support::for_everyone(file);
    });
    replaced("a later version", &|file| {
        crate::fixture_files::write_private(file, &later)
    });
    replaced("torn", &|file| {
        crate::fixture_files::write_private(file, &good[..20])
    });
    #[cfg(unix)]
    {
        let elsewhere = tempfile::tempdir().unwrap();
        let target = elsewhere.path().join("target");
        replaced("a link", &|file| {
            crate::fixture_files::write_private(&target, &good);
            symlink(&target, file).unwrap();
        });
        assert_eq!(fs::read_to_string(&target).unwrap(), good);
    }
}

/// While the home can't be read nothing is held or taken, and the file waits
/// for the home to be read again.
#[test]
fn a_home_that_cannot_be_read_keeps_the_file() {
    let home = Home::new();
    let boxes = home.on();
    boxes.tell(vec![key("gate", "gate.example")]);
    boxes.flush();

    boxes.follow(Switch::Unknown).unwrap();
    assert!(boxes.value().is_empty());
    assert!(home.text().contains("gate.example"));

    boxes.follow(Switch::On).unwrap();
    assert_eq!(boxes.value(), [key("gate", "gate.example")]);
}

/// A home that is a link is another hub's. Its file is not deleted from here.
#[cfg(unix)]
#[test]
fn another_hubs_file_is_not_deleted_through_a_link() {
    let home = Home::new();
    home.on().tell(vec![key("gate", "gate.example")]);
    let link = home.root.path().join("linked");
    symlink(home.directory(), &link).unwrap();
    KeptBoxes::new(&link, unheard())
        .follow(Switch::Off)
        .unwrap();
    assert!(home.file().exists());
}

/// Nor is it read or written through one, also where the home becomes a link
/// while this hub is on.
#[cfg(unix)]
#[test]
fn another_hubs_file_is_not_changed_through_a_link() {
    let (mine, theirs) = (Home::new(), Home::new());
    theirs.on().tell(vec![key("gate", "theirs.example")]);
    let boxes = mine.on();
    fs::remove_dir(mine.directory()).unwrap();
    symlink(theirs.directory(), mine.directory()).unwrap();

    boxes.tell(vec![key("gate", "mine.example")]);
    boxes.flush();
    assert!(
        theirs.text().contains("theirs.example"),
        "{}",
        theirs.text()
    );
    drop(boxes);
    let next = KeptBoxes::new(&mine.directory(), unheard());
    let _ = backend_log::take_recorded();
    assert!(next.follow(Switch::On).is_err());
    assert_eq!(steps_in_the_log(), ["read"]);
    assert!(next.value().is_empty());
    let _ = next.leave_home();
    assert!(
        theirs.text().contains("theirs.example"),
        "{}",
        theirs.text()
    );
}

/// What is said of a file that can't be read carries nothing it holds.
#[test]
fn an_error_says_nothing_the_file_holds() {
    let home = Home::new();
    crate::fixture_files::write_private(
        &home.file(),
        r#"{"box_access_version":"gate.example","boxes":"/keys/gate"}"#,
    );
    let said = format!(
        "{0} {0:?}",
        read::<Vec<BoxAccess>>(&home.file()).unwrap_err()
    );
    assert!(!said.contains("gate"), "{said}");
}

/// Neither publishing nor the hub's own pace waits for the disk: the screen
/// link calls the one under its own lock, and a slow disk would hold every
/// phone's question. Memory follows at once all the same.
#[test]
fn nothing_but_the_writer_waits_on_the_disk() {
    let home = Home::new();
    let boxes = home.on();
    let disk = boxes.record.disk.lock().unwrap();
    let (told, hears) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            boxes.tell(vec![key("gate", "gate.example")]);
            let published = boxes.value();
            boxes.tend(Switch::Off);
            told.send((published, boxes.value())).unwrap();
        });
        let heard = hears.recv_timeout(std::time::Duration::from_secs(10));
        drop(disk);
        let (published, off) = heard.expect("it waited for the disk");
        assert_eq!(published, [key("gate", "gate.example")]);
        assert!(off.is_empty());
    });
}

/// What waits to be written when it is turned off is never written.
#[test]
fn a_late_write_brings_nothing_back() {
    let home = Home::new();
    let boxes = home.on();
    boxes.tell(vec![key("gate", "gate.example")]);
    boxes.flush();
    let disk = boxes.record.disk.lock().unwrap();
    boxes.tell(vec![key("gate", "late.example")]);
    boxes.tend(Switch::Off);
    boxes.tell(vec![key("gate", "later.example")]);
    drop(disk);
    boxes.flush();
    assert!(boxes.value().is_empty());
    assert!(!home.file().exists());
}

/// What was told last before the host stops is what the next one reads, and
/// nothing is written after that.
#[test]
fn closing_writes_what_is_pending() {
    let home = Home::new();
    let boxes = home.on();
    for round in 0..50 {
        boxes.tell(vec![key("gate", &format!("round-{round}.example"))]);
    }
    boxes.close();
    boxes.tell(vec![key("gate", "late.example")]);
    boxes.tend(Switch::Off);
    drop(boxes);
    assert_eq!(home.on().value(), [key("gate", "round-49.example")]);
}

/// A writer thread that could not start does nothing: closing does it all.
#[test]
fn closing_does_what_no_writer_did() {
    let home = Home::new();
    let mut boxes = home.on();
    // As if it never began: this one has ended.
    boxes.record.state().closed = true;
    boxes.record.state().awake = true;
    boxes.record.wake.notify_one();
    boxes
        .writer
        .get_mut()
        .unwrap()
        .take()
        .unwrap()
        .join()
        .unwrap();
    boxes.record.state().closed = false;

    boxes.tell(vec![key("gate", "gate.example")]);
    boxes.close();
    assert_eq!(home.on().value(), [key("gate", "gate.example")]);
}

/// Run `run` while neither the file nor its folder can be written, so the file
/// can't be deleted and not even emptied.
#[cfg(unix)]
fn held<T>(home: &Home, run: impl FnOnce() -> T) -> T {
    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
        }
    }
    let mode = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
    mode(&home.file(), 0o400).unwrap();
    mode(&home.directory(), 0o500).unwrap();
    let _restore = Restore(home.directory());
    run()
}

/// A file that had to go and could not be deleted is never read, also once a
/// phone may use it again. It is deleted first, as soon as that can be done.
#[cfg(unix)]
#[test]
fn a_file_that_had_to_go_is_never_read_again() {
    let home = Home::new();
    let boxes = home.on();
    boxes.tell(vec![key("gate", "gate.example")]);
    boxes.flush();
    held(&home, || {
        assert!(boxes.follow(Switch::Off).is_err());
        assert!(boxes.follow(Switch::On).is_err());
        assert!(boxes.value().is_empty(), "it was read");
        assert!(boxes.follow(Switch::On).is_err());
        assert!(boxes.value().is_empty(), "it was read the next time");
        // Check while the directory is still held read-only, before restoring
        // write permissions lets a waking writer thread delete the stale file.
        assert!(home.text().contains("gate.example"), "it stayed until now");
    });
    boxes.follow(Switch::On).unwrap();
    assert!(boxes.value().is_empty());
    assert!(!home.file().exists());

    boxes.tell(vec![key("gate", "next.example")]);
    boxes.flush();
    assert_eq!(home.on().value(), [key("gate", "next.example")]);
}

/// The next host does not know that a file had to go. So one that can't be
/// deleted is emptied, and that host finds nothing in it.
#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_deleted_is_emptied() {
    let home = Home::new();
    let boxes = home.on();
    boxes.tell(vec![key("gate", "gate.example")]);
    boxes.flush();
    let mode = |mode| {
        fs::set_permissions(home.directory(), fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o500);
    let off = boxes.follow(Switch::Off);
    // Hold the writer's disk lock across restoring directory permissions so a
    // waking writer thread cannot delete the emptied file before we inspect it.
    let disk = boxes.record.disk.lock().unwrap();
    mode(0o700);
    assert!(off.is_err(), "it says what stayed");
    assert_eq!(home.text(), "");
    assert!(home.on().value().is_empty());
    drop(disk);
}

/// A server a later version reaches in a way this one can't read leaves the
/// file once the sidebar without it is told, though this one knew no more.
#[test]
fn what_this_version_cannot_read_goes_with_the_next_sidebar() {
    let home = Home::new();
    let file = json!({
        "box_access_version": 1,
        "boxes": [
            key("gate", "gate.example"),
            { "id": "later", "auth": "certificate", "host": "later.example" },
        ],
    });
    private_record::write(&home.file(), &file).unwrap();
    let boxes = home.on();
    assert_eq!(boxes.value(), [key("gate", "gate.example")]);
    boxes.tell(vec![key("gate", "gate.example")]);
    boxes.flush();
    assert!(!home.text().contains("later"), "{}", home.text());
}

/// What a crash left of a file being written goes when the next host begins.
#[test]
fn a_crashs_leftover_goes_at_the_next_start() {
    let home = Home::new();
    home.on().tell(vec![key("gate", "gate.example")]);
    let torn = home.directory().join("box-access.tmp-1-2");
    fs::write(&torn, "old.example").unwrap();
    assert_eq!(home.on().value(), [key("gate", "gate.example")]);
    assert!(!torn.exists());
}

/// Starting over leaves no home with the file in it, whatever is in its place:
/// a file, or a folder that keeps even its owner out.
#[cfg(unix)]
#[test]
fn a_home_is_left_whatever_became_of_it() {
    let home = Home::new();
    let boxes = home.on();
    boxes.tell(vec![key("gate", "gate.example")]);
    boxes.flush();
    fs::set_permissions(home.directory(), fs::Permissions::from_mode(0o000)).unwrap();
    boxes.leave_home().unwrap();
    assert!(!home.file().exists());

    fs::remove_dir(home.directory()).unwrap();
    fs::write(home.directory(), "").unwrap();
    KeptBoxes::new(&home.directory(), unheard())
        .leave_home()
        .unwrap();
    assert!(home.directory().is_file());
}

/// A change the disk had not followed when the home broke is not undone by
/// what the file said before it.
#[test]
fn a_home_that_breaks_before_a_change_is_written_brings_nothing_back() {
    for restarts in [false, true] {
        let home = Home::new();
        let mut boxes = home.on();
        boxes.tell(vec![key("gate", "old.example")]);
        boxes.flush();
        let disk = boxes.record.disk.lock().unwrap();
        boxes.tell(vec![key("gate", "new.example")]);
        boxes.tend(Switch::Unknown);
        drop(disk);
        if restarts {
            boxes.close();
            boxes = home.on();
        } else {
            boxes.follow(Switch::On).unwrap();
        }
        assert!(boxes.value().is_empty(), "restarts: {restarts}");
    }
}

/// What could not be written is written as soon as it can be: at the hub's own
/// pace, and at the latest when this host stops.
#[cfg(unix)]
#[test]
fn a_failed_write_is_tried_again() {
    let mode = |home: &Home, mode| {
        fs::set_permissions(home.directory(), fs::Permissions::from_mode(mode)).unwrap();
    };
    for stops in [false, true] {
        let home = Home::new();
        let boxes = home.on();
        boxes.tell(vec![key("gate", "old.example")]);
        boxes.flush();
        mode(&home, 0o500);
        boxes.tell(vec![key("gate", "new.example")]);
        boxes.flush();
        assert!(!home.text().contains("old.example"), "{}", home.text());
        mode(&home, 0o700);
        if stops {
            drop(boxes);
        } else {
            boxes.tend(Switch::On);
            boxes.flush();
        }
        assert!(home.text().contains("new.example"), "{}", home.text());
    }
}

/// A file that had to go while nothing could be learned of the home is not
/// read once it can be.
#[cfg(unix)]
#[test]
fn a_home_out_of_reach_keeps_nothing_that_had_to_go() {
    let home = Home::new();
    let boxes = home.on();
    boxes.tell(vec![key("gate", "gate.example")]);
    boxes.flush();
    let mode = |mode| {
        fs::set_permissions(home.root.path(), fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o000);
    let off = boxes.follow(Switch::Off);
    boxes.tend(Switch::Unknown);
    mode(0o700);
    assert!(off.is_err());
    boxes.follow(Switch::On).unwrap();
    assert!(boxes.value().is_empty());
    assert!(!home.file().exists());
}

/// Whatever is said, in whatever order, and whether or not the disk follows:
/// memory holds what was told last since it is on, or nothing, and never
/// anything older. The walk is the same each time.
#[cfg(unix)]
#[test]
fn nothing_old_ever_comes_back() {
    let home = Home::new();
    let mode = |path: &Path, mode| {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    };
    let hold = |held: bool| {
        mode(&home.file(), if held { 0o400 } else { 0o600 });
        mode(&home.directory(), if held { 0o500 } else { 0o700 });
    };
    let mut boxes = home.on();
    let (mut on, mut held) = (true, false);
    // What may be held: the last told, until it is turned off.
    let mut last: Vec<BoxAccess> = Vec::new();
    let mut walk = 0x2485_u32;
    for step in 0..1_500_u32 {
        walk = walk.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let what = (walk >> 24) % 10;
        match what {
            0..=2 => {
                let told = vec![key("gate", &format!("step-{step}.example"))];
                if on {
                    last.clone_from(&told);
                }
                boxes.tell(told);
            }
            3 => {
                if on {
                    last.clear();
                }
                boxes.tell(Vec::new());
            }
            4 => {
                boxes.tend(Switch::Off);
                last.clear();
                on = false;
            }
            5 => {
                boxes.tend(Switch::Unknown);
                on = false;
            }
            6 | 7 => {
                boxes.tend(Switch::On);
                on = true;
            }
            8 => {
                held = !held;
                // Not while the writer is at it: it is the disk that fails.
                let _disk = boxes.record.disk.lock().unwrap();
                hold(held);
            }
            _ => {
                // The next host. One that can't change the file either way is
                // the known limit.
                hold(false);
                held = false;
                boxes.close();
                boxes = KeptBoxes::new(&home.directory(), unheard());
                on = false;
            }
        }
        if walk & 0x100 == 0 {
            boxes.flush();
        }
        let now = boxes.value();
        assert!(
            now.is_empty() || (on && now == last),
            "step {step} ({what}): {now:?} is not the last told"
        );
        if on && !held {
            boxes.flush();
            let (kept, _) = read::<Vec<BoxAccess>>(&home.file()).unwrap();
            assert_eq!(kept, boxes.value(), "step {step} ({what})");
        }
    }
}
