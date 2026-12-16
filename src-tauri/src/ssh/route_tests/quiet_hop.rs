//! A jump chain whose middle hop goes quiet, the way one does through a
//! laptop's sleep or a NAT that forgot the connection: nothing is closed, and
//! nothing gets through any more. libssh2 cannot tell that its keepalives go
//! unanswered, and its stream is a socket pair to the route's `ssh -W`, which
//! the OS puts no bound on. Only the hops' own keepalives can end the work
//! (#2020).

use super::{aliased, current_username, Lab};
use crate::ssh::{connect_from, exec_on_with_stdin_timeout};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Longer than a hop takes to give up on a server that stopped answering its
/// keepalives, so the command ends because the hop noticed, not here.
const QUIET_COMMAND_DEADLINE: Duration = Duration::from_secs(150);

/// A relay to the lab's server above TCP. Once quiet, a connection drops what
/// it reads and closes nothing, and the kernel keeps acknowledging, so only an
/// SSH keepalive can find out. A connection made after that gets through.
struct Link {
    port: u16,
    quiet_flags: Arc<Mutex<Vec<Arc<AtomicBool>>>>,
}

impl Link {
    fn to(server_port: u16) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let quiet_flags = Arc::new(Mutex::new(Vec::new()));
        let accepted = Arc::clone(&quiet_flags);
        thread::spawn(move || {
            for client in listener.incoming() {
                let Ok(client) = client else { return };
                let server = TcpStream::connect(("127.0.0.1", server_port)).unwrap();
                let quiet = Arc::new(AtomicBool::new(false));
                accepted.lock().unwrap().push(Arc::clone(&quiet));
                let back = (server.try_clone().unwrap(), client.try_clone().unwrap());
                let back_quiet = Arc::clone(&quiet);
                thread::spawn(move || carry(client, server, &quiet));
                thread::spawn(move || carry(back.0, back.1, &back_quiet));
            }
        });
        Self { port, quiet_flags }
    }

    /// Every connection made so far gets nothing through any more.
    fn go_quiet(&self) {
        for quiet in self.quiet_flags.lock().unwrap().iter() {
            quiet.store(true, Ordering::SeqCst);
        }
    }
}

/// Copies `from` to `to` until either ends, and drops what it reads once the
/// link went quiet.
fn carry(mut from: TcpStream, mut to: TcpStream, quiet: &AtomicBool) {
    let mut buffer = [0; 16 * 1024];
    loop {
        let read = match from.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        if !quiet.load(Ordering::SeqCst) && to.write_all(&buffer[..read]).is_err() {
            return;
        }
    }
    if !quiet.load(Ordering::SeqCst) {
        let _ = to.shutdown(Shutdown::Write);
    }
}

/// Whether `path` exists within 20 s; the command creates it once it runs.
fn appears(path: &std::path::Path) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !path.exists() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
    true
}

/// How long a command over `ProxyJump jump,middle,last` takes to fail once
/// the link into `middle` goes quiet, and the error it fails with. The lab's
/// server plays every hop and the endpoint. In the person's config `middle`
/// has `middle_options`, and `last` turns keepalives off: Dure's own `ssh -W`
/// goes to `last`, so only the hop OpenSSH starts for `middle`, which reads
/// the profile from the `-F` handed on to it, can notice. The machine's own
/// ssh_config must set no keepalives, as stock ones don't.
fn quiet_middle_hop(middle_options: &str) -> (Duration, String) {
    let lab = Lab::start();
    let link = Link::to(lab.port);
    let hop = |name: &str, port: u16, options: &str| {
        format!(
            "Host {name}\n HostName 127.0.0.1\n Port {port}\n User {user}\n \
             IdentityFile {d}/client_key\n IdentitiesOnly yes\n HostKeyAlias jump-trust\n \
             {options}\n",
            user = current_username(),
            d = lab.directory.path().display(),
        )
    };
    lab.configure(
        &[
            "Host quiet.lab\n ProxyJump jump,middle,last\n".to_string(),
            hop("middle", link.port, middle_options),
            hop("last", lab.port, "ServerAliveInterval 0"),
        ]
        .concat(),
    );
    lab.trust(&[("db-trust", "host_key")]);
    let opts = aliased(&lab, "quiet.lab");
    let session = connect_from(&opts, &lab.local()).unwrap();

    let started = lab.path("started");
    let (ran, ended, went_quiet) = thread::scope(|scope| {
        let quiet = scope.spawn(|| {
            appears(&started).then(|| {
                link.go_quiet();
                Instant::now()
            })
        });
        // It outlasts the window, and ends on its own after the test.
        let command = format!("touch '{}' && sleep 120", started.display());
        let ran = exec_on_with_stdin_timeout(&session, &command, None, QUIET_COMMAND_DEADLINE)
            .map(|output| output.code);
        (ran, Instant::now(), quiet.join().unwrap())
    });
    let went_quiet = went_quiet.unwrap_or_else(|| panic!("the command never started: {ran:?}"));
    let waited = ended.duration_since(went_quiet);
    eprintln!("middle hop {middle_options:?}: failed {waited:?} after going quiet: {ran:?}");
    // The next command connects again, through a link that gets through.
    assert_eq!(lab.run(&opts).unwrap(), "routed");
    (waited, ran.unwrap_err())
}

#[test]
#[ignore = "waits out two keepalive windows, about a minute and a half"]
fn a_quiet_middle_hop_ends_a_command_in_about_a_minute_unless_the_hop_sets_its_own_interval() {
    // Three keepalives 15 s apart go unanswered, and the fourth check ends
    // the hop.
    let (waited, error) = quiet_middle_hop("");
    assert_ne!(error, "ssh_exec_timeout");
    assert!(
        (Duration::from_secs(45)..Duration::from_secs(75)).contains(&waited),
        "waited {waited:?}"
    );
    // The person's own interval for that hop holds: 5 s, and the same three.
    let (waited, error) = quiet_middle_hop("ServerAliveInterval 5");
    assert_ne!(error, "ssh_exec_timeout");
    assert!(
        (Duration::from_secs(12)..Duration::from_secs(35)).contains(&waited),
        "waited {waited:?}"
    );
}
