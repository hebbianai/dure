//! A jump host that goes quiet, the way one does through a laptop's sleep or
//! a NAT that forgot the connection: nothing is closed, and nothing gets
//! through any more. libssh2 cannot tell that its keepalives go unanswered,
//! and its stream is a socket pair to the route's `ssh -W`, which the OS puts
//! no bound on. Only that hop's own keepalives can end the work (#2020).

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

/// Waits until `path` exists, which the command creates once it runs.
fn await_file(path: &std::path::Path) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !path.exists() {
        assert!(Instant::now() < deadline, "the command never started");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "waits out the jump host's keepalive window, about a minute"]
fn a_jump_host_that_goes_quiet_ends_a_command_long_before_its_deadline() {
    let lab = Lab::start();
    let link = Link::to(lab.port);
    // The jump host is the lab's server, reached through the link; the
    // endpoint is the lab's server behind it, as for `*.lab`. Neither sets
    // keepalives, so the hop has only the route's own.
    lab.configure(&format!(
        "Host quiet.lab\n ProxyJump quiet-jump\n\
         Host quiet-jump\n HostName 127.0.0.1\n Port {link}\n User {user}\n \
         IdentityFile {d}/client_key\n IdentitiesOnly yes\n HostKeyAlias jump-trust\n",
        link = link.port,
        user = current_username(),
        d = lab.directory.path().display(),
    ));
    lab.trust(&[("db-trust", "host_key")]);
    let opts = aliased(&lab, "quiet.lab");
    let session = connect_from(&opts, &lab.local()).unwrap();

    let started = lab.path("started");
    let (ran, waited) = thread::scope(|scope| {
        let quiet = scope.spawn(|| {
            await_file(&started);
            link.go_quiet();
            Instant::now()
        });
        // It outlasts the window, and ends on its own after the test.
        let command = format!("touch '{}' && sleep 120", started.display());
        let ran = exec_on_with_stdin_timeout(&session, &command, None, QUIET_COMMAND_DEADLINE)
            .map(|output| output.code);
        (ran, quiet.join().unwrap().elapsed())
    });
    eprintln!("the quiet jump host ended the command after {waited:?}: {ran:?}");
    assert_ne!(ran.unwrap_err(), "ssh_exec_timeout");
    // The hop's fourth keepalive check finds three unanswered, 15 s apart.
    assert!(
        (Duration::from_secs(45)..Duration::from_secs(75)).contains(&waited),
        "waited {waited:?}"
    );
    // The next command connects again, through a link that gets through.
    assert_eq!(lab.run(&opts).unwrap(), "routed");
}
