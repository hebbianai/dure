//! Run each scenario in its own copy of the test binary. Neither the bus
//! address nor the process-wide notification and keyring stores are shared.

use super::*;
use crate::keystore::{Item, Keystore, KeystoreError};
use crate::secrets::{get_ssh_secret, set_ssh_secret};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

fn installed(program: &str) -> bool {
    if !std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .any(|dir| dir.join(program).is_file())
    {
        eprintln!("Skipping private session test without {program}");
        return false;
    }
    true
}

fn isolated(test: impl FnOnce(&Path)) {
    if !installed("dbus-daemon") {
        return;
    }
    const ROOT: &str = "DURE_TEST_SESSION_BUS_HOME";
    let address = |home: &Path| format!("unix:path={}/bus", home.display());
    if let Some(home) = std::env::var_os(ROOT) {
        let home = Path::new(&home);
        assert_eq!(
            std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap(),
            address(home)
        );
        assert_eq!(std::env::var_os("HOME").unwrap(), home);
        test(home);
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let home = root.path().canonicalize().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.env_clear();
    for name in ["PATH", "LD_LIBRARY_PATH"] {
        if let Some(value) = std::env::var_os(name) {
            child.env(name, value);
        }
    }
    let output = child
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            "--nocapture",
        ])
        .env(ROOT, &home)
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &home)
        .env("DURE_HOME", home.join(".dure"))
        .env("HMUX_DISCOVERY_ROOT", home.join("discovery"))
        .env("DBUS_SESSION_BUS_ADDRESS", address(&home))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}"
    );
}

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        self.0.wait().unwrap();
    }
}

fn bus() -> Daemon {
    let mut bus = Daemon(
        Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1", "--address"])
            .arg(std::env::var_os("DBUS_SESSION_BUS_ADDRESS").unwrap())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut address = String::new();
    BufReader::new(bus.0.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    assert!(address.starts_with("unix:path="), "{address}");
    bus
}

// A connection attempt while idle would queue on the replacement socket.
fn assert_idle(home: &Path) {
    let socket = home.join("bus");
    std::fs::remove_file(&socket).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop(listener);
    std::fs::remove_file(socket).unwrap();
}

static CLOSED: AtomicUsize = AtomicUsize::new(0);

struct Notifications;

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Notifications {
    fn notify(&self) -> u32 {
        42
    }

    fn close_notification(&self, _id: u32) {
        CLOSED.fetch_add(1, Ordering::Relaxed);
    }
}

fn notifications() -> (Daemon, Connection) {
    let bus = bus();
    let server = zbus::blocking::connection::Builder::session()
        .unwrap()
        .serve_at(PATH, Notifications)
        .unwrap()
        .name(SERVER)
        .unwrap()
        .build()
        .unwrap();
    (bus, server)
}

#[test]
fn notifications_reconnect_after_an_outage() {
    isolated(|home| {
        let first = notifications();
        let send = || notify("title", "body", None).map(|reply| reply.id);
        assert_eq!(send(), Ok(42));
        let connection = connection().unwrap();
        drop(first);
        let error = send().unwrap_err();
        assert!(error.starts_with("notification server: "));
        let closed = connection
            .call_method(Some(SERVER), PATH, Some(INTERFACE), "Notify", &())
            .unwrap_err();
        assert!(broke(&closed), "{closed:?}");
        assert!(send().unwrap_err().starts_with("session bus: "));
        assert_idle(home);
        assert!(!home.join("bus").exists());
        let _second = notifications();
        assert_eq!(send(), Ok(42));
    });
}

#[test]
fn the_first_notification_after_a_restart_between_calls_is_delivered() {
    isolated(|home| {
        let first = notifications();
        dispatch("first", "body", None, None).unwrap();
        let old = notify("old", "body", None).unwrap();
        let stale = connection().unwrap();
        drop(first);
        assert_idle(home);
        let _second = notifications();
        dispatch("second", "body", None, None).unwrap();
        let current = notify("current", "body", None).unwrap();
        // The restarted bus hands out the same unique names again.
        assert_eq!((&old.server, old.id), (&current.server, current.id));
        forget(&stale);
        assert!(kept().is_some());
        withdraw(&[old]);
        assert_eq!(CLOSED.load(Ordering::Relaxed), 0);
        withdraw(&[current]);
        assert_eq!(CLOSED.load(Ordering::Relaxed), 1);
    });
}

fn keyring() -> (Daemon, Daemon) {
    let bus = bus();
    let mut service = Daemon(
        Command::new("gnome-keyring-daemon")
            .args(["--foreground", "--unlock", "--components=secrets"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    service.0.stdin.take().unwrap().write_all(b"test").unwrap();
    let connection = Connection::session().unwrap();
    let proxy = zbus::blocking::fdo::DBusProxy::new(&connection).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !proxy
        .name_has_owner("org.freedesktop.secrets".try_into().unwrap())
        .unwrap()
    {
        assert!(Instant::now() < deadline && service.0.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(10));
    }
    (service, bus)
}

#[test]
fn keystore_recovers_saved_secrets_after_a_bus_drop() {
    if !installed("gnome-keyring-daemon") {
        return;
    }
    isolated(|home| {
        let first = keyring();
        let store = Keystore::for_app_root(home).unwrap();
        let item = Item::Kept("saved");
        store.add(item, b"first").unwrap();
        assert_eq!(&*store.read(item).unwrap(), b"first");
        set_ssh_secret("host", "password").unwrap();
        assert_eq!(get_ssh_secret("host").unwrap().as_deref(), Some("password"));
        drop(first);
        assert_eq!(store.read(item).unwrap_err(), KeystoreError::Unavailable);
        assert_eq!(store.add(item, b"second"), Err(KeystoreError::Unavailable));
        assert_eq!(store.remove(item), Err(KeystoreError::Unavailable));
        let error = get_ssh_secret("host").unwrap_err();
        assert!(
            error.starts_with("read SSH password from system credential store: Platform failure:"),
            "{error}"
        );
        assert_idle(home);

        let _second = keyring();
        assert_eq!(&*store.read(item).unwrap(), b"first");
        assert_eq!(get_ssh_secret("host").unwrap().as_deref(), Some("password"));
        assert_eq!(store.add(item, b"second"), Err(KeystoreError::Exists));
        store.delete(item).unwrap();
        assert_eq!(store.read(item).unwrap_err(), KeystoreError::Missing);
        store.add(item, b"new").unwrap();
        assert_eq!(&*store.read(item).unwrap(), b"new");
        crate::secrets::delete_ssh_secret("host").unwrap();
        assert_eq!(get_ssh_secret("host").unwrap(), None);
        let escaped = Item::Kept(r#"a "quoted" name\with a backslash"#);
        store.add(escaped, b"escaped").unwrap();
        assert_eq!(&*store.read(escaped).unwrap(), b"escaped");
        store.delete(escaped).unwrap();
    });
}

#[test]
fn keystore_can_start_after_the_first_lookup_found_no_bus() {
    if !installed("gnome-keyring-daemon") {
        return;
    }
    isolated(|home| {
        let store = Keystore::for_app_root(home).unwrap();
        let item = Item::Kept("first");
        assert_eq!(store.read(item).unwrap_err(), KeystoreError::Unavailable);
        let _service = keyring();
        store.add(item, b"kept").unwrap();
        assert_eq!(&*store.read(item).unwrap(), b"kept");
    });
}

#[test]
fn a_stopped_reader_releases_the_cache_even_on_a_non_io_failure() {
    isolated(|_| {
        let server = notifications();
        let bus = connection().unwrap();
        let error = zbus::Error::InvalidReply;
        notification_failed(&bus, &error);
        assert!(kept().is_some());
        drop(server);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !stopped(&bus) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        notification_failed(&bus, &error);
        assert!(kept().is_none());
    });
}
