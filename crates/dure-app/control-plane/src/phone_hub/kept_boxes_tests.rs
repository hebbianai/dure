use super::*;
use serde_json::{Value, json};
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
        self.directory().join(FILE)
    }

    /// The next host of this home, which hears that the hub is on.
    fn on(&self) -> KeptBoxes {
        let boxes = KeptBoxes::new(&self.directory());
        boxes.follow(Switch::On).unwrap();
        boxes
    }

    fn text(&self) -> String {
        fs::read_to_string(self.file()).unwrap()
    }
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
    home.on().publish(told.clone());
    assert_eq!(fs::metadata(home.file()).unwrap().mode() & 0o777, 0o600);
    assert_eq!(home.on().boxes(), told);
}

/// A server that moved or went is never reached by what was told before:
/// memory and file change with the sidebar that says so.
#[test]
fn each_sidebar_replaces_every_server() {
    let home = Home::new();
    let boxes = home.on();
    boxes.publish(vec![
        key("gate", "old.example"),
        key("gone", "gone.example"),
    ]);
    boxes.flush();

    boxes.publish(vec![key("gate", "new.example")]);
    assert_eq!(boxes.boxes(), [key("gate", "new.example")]);
    boxes.flush();
    let text = home.text();
    assert!(text.contains("new.example"), "{text}");
    assert!(!text.contains("old.example"), "{text}");
    assert!(!text.contains("gone"), "{text}");

    boxes.publish(Vec::new());
    assert!(boxes.boxes().is_empty());
    boxes.flush();
    assert!(!home.file().exists(), "no server is left to keep");
}

/// The screen publishes on every live change; the file is written when a
/// server changed.
#[test]
fn a_sidebar_with_the_same_servers_writes_nothing() {
    let home = Home::new();
    home.on().publish(vec![key("gate", "gate.example")]);
    let written = fs::metadata(home.file()).unwrap().ino();
    let boxes = home.on();
    boxes.publish(vec![key("gate", "gate.example")]);
    boxes.flush();
    assert_eq!(fs::metadata(home.file()).unwrap().ino(), written);
    boxes.publish(vec![key("gate", "moved.example")]);
    boxes.flush();
    assert_ne!(fs::metadata(home.file()).unwrap().ino(), written);
}

/// Off, nothing is kept: the file goes, with what a crash left of one being
/// written, and a sidebar the attached screen still publishes keeps nothing.
#[test]
fn nothing_is_kept_while_the_hub_is_off() {
    let home = Home::new();
    let boxes = home.on();
    boxes.publish(vec![key("gate", "gate.example")]);
    boxes.flush();
    let torn = home.directory().join("box-access.tmp-1-2");
    fs::write(&torn, "gate.example").unwrap();
    let other = home.directory().join("screen-layout.json");
    fs::write(&other, "{}").unwrap();

    boxes.follow(Switch::Off).unwrap();
    assert!(boxes.boxes().is_empty());
    assert!(!home.file().exists());
    assert!(!torn.exists());
    assert!(other.exists(), "only its own files");

    boxes.publish(vec![key("gate", "gate.example")]);
    boxes.flush();
    assert!(boxes.boxes().is_empty());
    assert!(!home.file().exists());

    boxes.follow(Switch::On).unwrap();
    assert!(boxes.boxes().is_empty(), "on again, until it is told");
    boxes.publish(vec![key("gate", "gate.example")]);
    boxes.flush();
    assert_eq!(home.on().boxes(), [key("gate", "gate.example")]);
}

/// A host that finds the hub off deletes what the last one left there.
#[test]
fn a_host_that_begins_with_the_hub_off_deletes_the_file() {
    let home = Home::new();
    home.on().publish(vec![key("gate", "gate.example")]);
    KeptBoxes::new(&home.directory())
        .follow(Switch::Off)
        .unwrap();
    assert!(!home.file().exists());
}

/// Off says when the file could not be deleted. Memory is clear all the same,
/// and the next time it is said tries again.
#[test]
fn off_fails_while_the_file_stays() {
    let home = Home::new();
    let boxes = home.on();
    boxes.publish(vec![key("gate", "gate.example")]);
    boxes.flush();
    fs::remove_file(home.file()).unwrap();
    fs::create_dir(home.file()).unwrap();

    assert!(boxes.follow(Switch::Off).is_err());
    assert!(boxes.boxes().is_empty());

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
    let elsewhere = tempfile::tempdir().unwrap();
    let target = elsewhere.path().join("target");
    let file_with = |path: &Path, text: &str, mode: u32| {
        fs::write(path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let replaced = |what: &str, put: &dyn Fn(&Path)| {
        let home = Home::new();
        put(&home.file());
        let boxes = home.on();
        assert!(boxes.boxes().is_empty(), "{what}");

        boxes.publish(vec![key("gate", "next.example")]);
        boxes.flush();
        let file = fs::symlink_metadata(home.file()).unwrap();
        assert!(file.is_file(), "{what}");
        assert_eq!(file.mode() & 0o777, 0o600, "{what}");
        assert_eq!(home.on().boxes(), [key("gate", "next.example")], "{what}");
    };
    replaced("read by others", &|file| file_with(file, &good, 0o644));
    replaced("a later version", &|file| file_with(file, &later, 0o600));
    replaced("torn", &|file| file_with(file, &good[..20], 0o600));
    replaced("a link", &|file| {
        file_with(&target, &good, 0o600);
        symlink(&target, file).unwrap();
    });
    assert_eq!(fs::read_to_string(&target).unwrap(), good);
}

/// While the home can't be read nothing is held or taken, and the file waits
/// for the home to be read again.
#[test]
fn a_home_that_cannot_be_read_keeps_the_file() {
    let home = Home::new();
    let boxes = home.on();
    boxes.publish(vec![key("gate", "gate.example")]);
    boxes.flush();

    boxes.follow(Switch::Unknown).unwrap();
    assert!(boxes.boxes().is_empty());
    assert!(home.text().contains("gate.example"));

    boxes.follow(Switch::On).unwrap();
    assert_eq!(boxes.boxes(), [key("gate", "gate.example")]);
}

/// A home that is a link is another hub's. Its file is not deleted from here.
#[test]
fn another_hubs_file_is_not_deleted_through_a_link() {
    let home = Home::new();
    home.on().publish(vec![key("gate", "gate.example")]);
    let link = home.root.path().join("linked");
    symlink(home.directory(), &link).unwrap();
    KeptBoxes::new(&link).follow(Switch::Off).unwrap();
    assert!(home.file().exists());
}

/// What is said of a file that can't be read carries nothing it holds.
#[test]
fn an_error_says_nothing_the_file_holds() {
    let home = Home::new();
    fs::write(
        home.file(),
        r#"{"box_access_version":"gate.example","boxes":"/keys/gate"}"#,
    )
    .unwrap();
    fs::set_permissions(home.file(), fs::Permissions::from_mode(0o600)).unwrap();
    let said = format!("{0} {0:?}", read(&home.file()).unwrap_err());
    assert!(!said.contains("gate"), "{said}");
}

/// Publishing waits for nobody: the screen link calls it under its own lock,
/// and a slow disk would hold every phone's question.
#[test]
fn publishing_does_not_wait_on_the_disk() {
    let home = Home::new();
    let boxes = home.on();
    let disk = boxes.record.disk();
    let (told, hears) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            boxes.publish(vec![key("gate", "gate.example")]);
            told.send(()).unwrap();
        });
        let heard = hears.recv_timeout(std::time::Duration::from_secs(10));
        drop(disk);
        heard.expect("it waited for the disk");
    });
    assert_eq!(boxes.boxes(), [key("gate", "gate.example")]);
    boxes.flush();
    assert!(home.text().contains("gate.example"));
}

/// What waits to be written when it is turned off is never written.
#[test]
fn a_late_write_brings_nothing_back() {
    let home = Home::new();
    let boxes = home.on();
    let disk = boxes.record.disk();
    boxes.publish(vec![key("gate", "gate.example")]);
    std::thread::scope(|scope| {
        let off = scope.spawn(|| boxes.follow(Switch::Off));
        // Both the writer and the switch wait for the disk now, or will.
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(disk);
        off.join().unwrap().unwrap();
    });
    boxes.flush();
    assert!(boxes.boxes().is_empty());
    assert!(!home.file().exists());
}

/// What was told last before the host stops is what the next one reads.
#[test]
fn closing_writes_what_is_pending() {
    let home = Home::new();
    let boxes = home.on();
    for round in 0..50 {
        boxes.publish(vec![key("gate", &format!("round-{round}.example"))]);
    }
    boxes.close();
    assert_eq!(home.on().boxes(), [key("gate", "round-49.example")]);
    boxes.publish(vec![key("gate", "late.example")]);
    assert!(!home.text().contains("late"), "{}", home.text());
}

/// Run `run` while neither the file nor its folder can be written, so the file
/// can't be deleted and not even emptied.
fn held<T>(home: &Home, run: impl FnOnce() -> T) -> T {
    let mode = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
    mode(&home.file(), 0o400).unwrap();
    mode(&home.directory(), 0o500).unwrap();
    let done = run();
    mode(&home.directory(), 0o700).unwrap();
    done
}

/// A file that had to go and could not be deleted is never read, also once a
/// phone may use it again. It is deleted first, as soon as that can be done.
#[test]
fn a_file_that_had_to_go_is_never_read_again() {
    let home = Home::new();
    let boxes = home.on();
    boxes.publish(vec![key("gate", "gate.example")]);
    boxes.flush();
    held(&home, || {
        assert!(boxes.follow(Switch::Off).is_err());
        boxes.follow(Switch::On).unwrap();
        assert!(boxes.boxes().is_empty(), "it was read");
        boxes.follow(Switch::On).unwrap();
        assert!(boxes.boxes().is_empty(), "it was read the next time");
    });
    assert!(home.text().contains("gate.example"), "it stayed until now");
    boxes.follow(Switch::On).unwrap();
    assert!(boxes.boxes().is_empty());
    assert!(!home.file().exists());

    boxes.publish(vec![key("gate", "next.example")]);
    boxes.flush();
    assert_eq!(home.on().boxes(), [key("gate", "next.example")]);
}

/// The next host does not know that a file had to go. So one that can't be
/// deleted is emptied, and that host finds nothing in it.
#[test]
fn a_file_that_cannot_be_deleted_is_emptied() {
    let home = Home::new();
    let boxes = home.on();
    boxes.publish(vec![key("gate", "gate.example")]);
    boxes.flush();
    let mode = |mode| {
        fs::set_permissions(home.directory(), fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o500);
    let off = boxes.follow(Switch::Off);
    mode(0o700);
    assert!(off.is_err(), "it says what stayed");
    assert_eq!(home.text(), "");
    assert!(home.on().boxes().is_empty());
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
    assert_eq!(boxes.boxes(), [key("gate", "gate.example")]);
    boxes.publish(vec![key("gate", "gate.example")]);
    boxes.flush();
    assert!(!home.text().contains("later"), "{}", home.text());
}

/// What a crash left of a file being written goes when the next host begins.
#[test]
fn a_crashs_leftover_goes_at_the_next_start() {
    let home = Home::new();
    home.on().publish(vec![key("gate", "gate.example")]);
    let torn = home.directory().join("box-access.tmp-1-2");
    fs::write(&torn, "old.example").unwrap();
    assert_eq!(home.on().boxes(), [key("gate", "gate.example")]);
    assert!(!torn.exists());
}

/// Starting over leaves no home with the file in it, whatever is in its place:
/// a file, or a folder that keeps even its owner out.
#[test]
fn a_home_is_left_whatever_became_of_it() {
    let home = Home::new();
    let boxes = home.on();
    boxes.publish(vec![key("gate", "gate.example")]);
    boxes.flush();
    fs::set_permissions(home.directory(), fs::Permissions::from_mode(0o000)).unwrap();
    boxes.leave_home().unwrap();
    assert!(!home.file().exists());

    fs::remove_dir(home.directory()).unwrap();
    fs::write(home.directory(), "").unwrap();
    KeptBoxes::new(&home.directory()).leave_home().unwrap();
    assert!(home.directory().is_file());
}
