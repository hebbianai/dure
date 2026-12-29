mod supervision;

use std::any::Any;
use std::fmt::Display;
use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::panic::{self, AssertUnwindSafe};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use tiny_http::{Request, Response, Server};

pub(super) use supervision::ListenerHealth;
use supervision::{probe_reached_a_stopped_listener, ListenerFailure, Supervision};

/// Probes go to this path followed by a nonce. The listener answers them
/// itself, so they reach no route or token check.
const PROBE_PATH: &str = "/.listener/probe/";
/// Bounds connecting and writing to the listener's own loopback address.
const PROBE_IO_TIMEOUT: Duration = Duration::from_secs(1);

/// What the listener knows about its current accept thread.
///
/// tiny_http's accept thread can end without telling `recv()`: it panics when
/// starting a worker thread fails. (Since tiny_http 0.12.2 a connection that
/// cannot be cloned fails on its worker and closes alone.) Requests on connections
/// it accepted earlier keep arriving, so only a connection accepted now proves
/// it still runs. The retained socket stays bound, so new connections queue
/// unaccepted; on macOS, once the backlog is full, each new connection is
/// accepted by the kernel and reset.
enum Liveness {
    /// The next probe is due at this instant.
    Scheduled { probe_at: Instant },
    /// A probe went out and must come through before `deadline`. Only a
    /// request carrying `nonce` counts. Its connection stays open until then.
    Probing {
        deadline: Instant,
        nonce: String,
        _connection: TcpStream,
    },
}

impl Liveness {
    fn scheduled(supervision: &Supervision) -> Self {
        Self::Scheduled {
            probe_at: Instant::now() + supervision.probe_interval,
        }
    }

    fn next_check(&self) -> Instant {
        match self {
            Self::Scheduled { probe_at } => *probe_at,
            Self::Probing { deadline, .. } => *deadline,
        }
    }
}

pub(super) struct LocalApiListener {
    // Retain the bound socket when tiny_http stops its accept thread. Rebinding
    // could lose the published address to another process during recovery.
    listener: TcpListener,
    /// A duplicate of `listener`, held only so that closing it frees a
    /// descriptor when the listener needs one and none is left: for its own
    /// probe, and to publish that it gave up.
    spare: Option<TcpListener>,
    address: SocketAddr,
    server: Option<Server>,
    supervision: Supervision,
    liveness: Liveness,
    health: ListenerHealth,
    /// How long to wait before the next resume while `server` is `None`.
    resume_after: Duration,
}

impl LocalApiListener {
    pub(super) fn bind(port: u16) -> io::Result<Self> {
        Self::bind_supervised(port, Supervision::DEFAULT)
    }

    fn bind_supervised(port: u16, supervision: Supervision) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let address = listener.local_addr()?;
        let spare = Some(listener.try_clone()?);
        let server = Some(Self::accept_server(&listener)?);
        Ok(Self {
            listener,
            spare,
            address,
            server,
            liveness: Liveness::scheduled(&supervision),
            supervision,
            health: ListenerHealth::new(),
            resume_after: Duration::ZERO,
        })
    }

    pub(super) fn health(&self) -> &ListenerHealth {
        &self.health
    }

    /// Once the listener has given up: runs `publish` until it succeeds,
    /// freeing the spare descriptor just before each attempt, because giving up
    /// usually follows running out of descriptors. Waits 1 s, doubling to 60 s,
    /// between attempts and reports only the first error.
    pub(super) fn publish_failure(
        &mut self,
        mut publish: impl FnMut(&ListenerHealth) -> io::Result<()>,
    ) {
        let mut attempts = 0;
        loop {
            self.spare = None;
            let Err(error) = publish(&self.health) else {
                return;
            };
            attempts += 1;
            if attempts == 1 {
                eprintln!(
                    "could not publish that the Dure local API listener gave up; retrying: {error}"
                );
            }
            self.restore_spare();
            std::thread::sleep(self.supervision.publish_backoff.after(attempts));
        }
    }

    fn restore_spare(&mut self) {
        if self.spare.is_none() {
            self.spare = self.listener.try_clone().ok();
        }
    }

    fn accept_server(listener: &TcpListener) -> io::Result<Server> {
        let listener = listener.try_clone()?;
        // tiny_http panics instead of returning an error when the OS refuses
        // its accept thread. Keep that from ending this request loop.
        panic::catch_unwind(AssertUnwindSafe(|| Server::from_listener(listener, None)))
            .map_err(|payload| {
                io::Error::other(format!(
                    "could not start an accept thread: {}",
                    panic_message(payload.as_ref())
                ))
            })?
            .map_err(io::Error::other)
    }

    /// Connects to the listener's own address and sends a probe carrying a
    /// fresh nonce.
    fn probe(address: SocketAddr) -> io::Result<(String, TcpStream)> {
        let nonce = crate::random_token::gen_token()?;
        let mut connection = TcpStream::connect_timeout(&address, PROBE_IO_TIMEOUT)?;
        connection.set_write_timeout(Some(PROBE_IO_TIMEOUT))?;
        write!(
            connection,
            "GET {PROBE_PATH}{nonce} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
        )?;
        Ok((nonce, connection))
    }

    /// Probes once more with the spare descriptor freed when the first probe
    /// could not get a socket of its own.
    fn probe_with_spare(&mut self) -> io::Result<(String, TcpStream)> {
        let probed = Self::probe(self.address);
        let out_of_sockets =
            matches!(&probed, Err(error) if !probe_reached_a_stopped_listener(error));
        if !out_of_sockets || self.spare.is_none() {
            return probed;
        }
        self.spare = None;
        let probed = Self::probe(self.address);
        self.restore_spare();
        probed
    }

    /// Runs when the next check is due: sends a probe, or stops the accept
    /// thread whose probe is overdue. Returns `false` once the listener has
    /// given up.
    fn check_liveness(&mut self) -> bool {
        if let Liveness::Probing { .. } = self.liveness {
            let deadline = self.supervision.probe_deadline;
            return self.stop(format_args!(
                "accept thread stopped; its own probe did not arrive within {deadline:?}"
            ));
        }
        self.restore_spare();
        match self.probe_with_spare() {
            Ok((nonce, connection)) => {
                self.health.record_probe_sent();
                self.liveness = Liveness::Probing {
                    deadline: Instant::now() + self.supervision.probe_deadline,
                    nonce,
                    _connection: connection,
                };
                true
            }
            Err(error) if probe_reached_a_stopped_listener(&error) => {
                self.stop(format_args!("its own probe could not connect: {error}"))
            }
            // Not even the spare descriptor gave the probe a socket. That says
            // nothing about the accept thread; try again later.
            Err(error) => {
                if self.health.record_probe_skipped() {
                    let (open_descriptors, threads) = process_resources();
                    eprintln!(
                        "Dure local API listener could not probe itself: {}",
                        ListenerFailure::now(error, open_descriptors, threads)
                    );
                }
                self.liveness = Liveness::scheduled(&self.supervision);
                true
            }
        }
    }

    /// Counts a probe that came through on the current accept thread. Probes
    /// with any other nonce are answered too, but prove nothing: an old
    /// keep-alive connection could carry them.
    fn answer_probe(&mut self, request: Request) {
        let current = matches!(&self.liveness, Liveness::Probing { nonce, .. }
            if request.url().strip_prefix(PROBE_PATH) == Some(nonce.as_str()));
        let _ = request.respond(Response::empty(204));
        if current {
            self.health.record_probe_delivered();
            self.liveness = Liveness::scheduled(&self.supervision);
            self.restore_spare();
        }
    }

    /// Retires the current server and records the stop. Returns `false` once
    /// the listener has given up.
    fn stop(&mut self, reason: impl Display) -> bool {
        // recv() cannot resume tiny_http's accept thread. Replace it without
        // changing socket ownership, the descriptor generation, or the request
        // broker.
        if let Some(server) = self.server.take() {
            retire(server);
        }
        // Close an outstanding probe now: it may hold the one free descriptor
        // that counting resources and the resume need.
        self.liveness = Liveness::scheduled(&self.supervision);
        self.fail("Dure local API listener stopped", reason)
    }

    fn resume(&mut self) -> bool {
        std::thread::sleep(self.resume_after);
        match Self::accept_server(&self.listener) {
            Ok(server) => {
                self.server = Some(server);
                self.liveness = Liveness::scheduled(&self.supervision);
                self.restore_spare();
                self.health.record_restart();
                eprintln!(
                    "Dure local API listener resumed accepting (restart {})",
                    self.health.restarts()
                );
                true
            }
            Err(error) => self.fail("could not resume Dure local API listener", error),
        }
    }

    /// Reports a failure with the process's descriptor and thread counts, and
    /// schedules the next resume. Returns `false` once the budget is spent.
    fn fail(&mut self, event: &str, reason: impl Display) -> bool {
        let (open_descriptors, threads) = process_resources();
        let failure = ListenerFailure::now(reason, open_descriptors, threads);
        eprintln!("{event}: {failure}");
        match self.health.record_failure(&self.supervision, failure) {
            Some(wait) => {
                self.resume_after = wait;
                true
            }
            None => {
                eprintln!(
                    "Dure local API listener gave up after {} consecutive failures",
                    self.health.consecutive_failures()
                );
                false
            }
        }
    }
}

impl Iterator for LocalApiListener {
    type Item = Request;

    /// Returns `None` only once the listener has given up.
    fn next(&mut self) -> Option<Request> {
        loop {
            let serving = match &self.server {
                None => self.resume(),
                // Checked when due, even while requests keep arriving.
                Some(_) if Instant::now() >= self.liveness.next_check() => self.check_liveness(),
                Some(server) => {
                    let wait = self
                        .liveness
                        .next_check()
                        .saturating_duration_since(Instant::now());
                    match server.recv_timeout(wait) {
                        Ok(Some(request)) if request.url().starts_with(PROBE_PATH) => {
                            self.answer_probe(request);
                            true
                        }
                        Ok(Some(request)) => return Some(request),
                        Ok(None) => true,
                        Err(error) => self.stop(error),
                    }
                }
            };
            if !serving {
                return None;
            }
        }
    }
}

/// Drops a replaced server away from the request thread. Its `Drop` connects
/// to its own address to wake the accept thread, and with a full backlog that
/// connect can block for minutes. Without a thread to drop it on, the server
/// is leaked instead.
fn retire(server: Server) {
    let (handoff, retiring) = mpsc::channel::<Server>();
    let spawned = std::thread::Builder::new()
        .name("dure-local-api-retire".into())
        .spawn(move || drop(retiring.recv()));
    match spawned {
        Ok(_) => {
            if let Err(mpsc::SendError(server)) = handoff.send(server) {
                std::mem::forget(server);
            }
        }
        Err(_) => std::mem::forget(server),
    }
}

fn panic_message(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unknown panic")
}

/// Open descriptors and threads of this process, for a failure report.
#[cfg(unix)]
fn process_resources() -> (Option<u32>, Option<u32>) {
    let resources = hebbian_process_sampler::process_resources(std::process::id());
    (resources.open_descriptors, resources.threads)
}

/// The app reads no counts elsewhere.
#[cfg(not(unix))]
fn process_resources() -> (Option<u32>, Option<u32>) {
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::supervision::Backoff;
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;
    use std::time::Instant;

    const CHILD_ENV: &str = "DURE_TEST_LOCAL_API_SUBPROCESS";
    const TIMEOUT: Duration = Duration::from_secs(5);
    // Replaces a stalled accept thread well within TIMEOUT.
    #[cfg(unix)]
    const FAST: Supervision = Supervision {
        probe_interval: Duration::from_millis(100),
        probe_deadline: Duration::from_millis(500),
        ..Supervision::DEFAULT
    };

    /// This test binary, rerun for one test in a disposable subprocess whose
    /// descriptor limit can be lowered without touching the test runner.
    struct Subprocess {
        child: Child,
        output: mpsc::Receiver<String>,
        errors: mpsc::Receiver<String>,
    }

    impl Subprocess {
        fn start(test: &str) -> Self {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test, "--nocapture"])
                .env(CHILD_ENV, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let output = lines(child.stdout.take().unwrap());
            let errors = lines(child.stderr.take().unwrap());
            Self {
                child,
                output,
                errors,
            }
        }

        fn send(&mut self, command: &str) {
            writeln!(self.child.stdin.as_mut().unwrap(), "{command}").unwrap();
        }

        /// Ends the subprocess and returns the output and error lines that no
        /// await consumed.
        fn finish(mut self) -> (Vec<String>, Vec<String>) {
            self.send("done");
            assert!(self.child.wait().unwrap().success());
            (self.output.iter().collect(), self.errors.iter().collect())
        }
    }

    impl Drop for Subprocess {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn in_subprocess() -> bool {
        std::env::var_os(CHILD_ENV).is_some()
    }

    fn lines(reader: impl Read + Send + 'static) -> mpsc::Receiver<String> {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                if sender.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        receiver
    }

    fn await_line(receiver: &mpsc::Receiver<String>, prefix: &str) -> String {
        let deadline = Instant::now() + TIMEOUT;
        let mut skipped = Vec::new();
        loop {
            let Ok(line) =
                receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            else {
                panic!("fixture never printed {prefix:?}; it printed {skipped:#?}");
            };
            if let Some(value) = line.strip_prefix(prefix) {
                return value.to_owned();
            }
            skipped.push(line);
        }
    }

    fn await_command(expected: &str) {
        let mut command = String::new();
        std::io::stdin().read_line(&mut command).unwrap();
        assert_eq!(command.trim(), expected);
    }

    /// Lowers the descriptor limit of this subprocess only.
    #[cfg(unix)]
    fn limit_descriptors() {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        assert_eq!(
            unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) },
            0
        );
        limit.rlim_cur = limit.rlim_cur.min(128);
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) }, 0);
    }

    /// Takes every free descriptor. Threads that are still starting, or a
    /// connection that is still closing, can hold one for a moment, so keep
    /// taking until none comes back.
    #[cfg(unix)]
    fn exhaust_descriptors() -> Vec<std::fs::File> {
        let mut files = Vec::new();
        loop {
            let taken = files.len();
            loop {
                match std::fs::File::open("/dev/null") {
                    Ok(file) => files.push(file),
                    Err(error) => {
                        assert_eq!(error.raw_os_error(), Some(libc::EMFILE));
                        break;
                    }
                }
            }
            if files.len() == taken {
                return files;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Returns once tiny_http's accept thread has accepted and closed one
    /// connection, so it is waiting in accept() again.
    #[cfg(unix)]
    fn await_accept_thread(address: SocketAddr) {
        let mut connection = TcpStream::connect_timeout(&address, TIMEOUT).unwrap();
        connection.shutdown(std::net::Shutdown::Write).unwrap();
        connection.set_read_timeout(Some(TIMEOUT)).unwrap();
        assert_eq!(connection.read(&mut [0; 1]).unwrap(), 0);
    }

    /// Leaves free only the descriptor that accept() takes, so cloning the
    /// accepted connection fails. Linux reserves that descriptor for a thread
    /// waiting in accept() before any connection arrives; elsewhere one must be
    /// freed.
    #[cfg(unix)]
    fn leave_one_descriptor_for_accept(files: &mut Vec<std::fs::File>) {
        if cfg!(not(target_os = "linux")) {
            drop(files.pop());
        }
    }

    /// Answers every request on a background thread, printing each path.
    fn serve_in_background(listener: LocalApiListener) {
        std::thread::spawn(move || {
            for request in listener {
                println!("REQUEST {}", request.url());
                request
                    .respond(tiny_http::Response::from_string("available"))
                    .ok();
            }
        });
    }

    fn get_ping(address: SocketAddr) -> String {
        let mut client = TcpStream::connect_timeout(&address, TIMEOUT)
            .expect("the published API address must still accept connections");
        client.set_read_timeout(Some(TIMEOUT)).unwrap();
        client.set_write_timeout(Some(TIMEOUT)).unwrap();
        client
            .write_all(b"GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut response = String::new();
        client
            .read_to_string(&mut response)
            .expect("the API must answer once descriptors are available again");
        response
    }

    #[cfg(unix)]
    fn assert_counts_reported(report: &str) {
        assert!(report.contains("(open descriptors: "), "{report}");
        assert!(report.contains(", threads: "), "{report}");
        // proc_pidinfo needs no descriptor, so macOS counts even when exhausted.
        #[cfg(target_os = "macos")]
        assert!(!report.contains("unknown"), "{report}");
    }

    /// accept() fails with EMFILE and tiny_http reports it to recv(). Linux
    /// takes a waiting accept()'s descriptor before any connection arrives, so
    /// there accept() succeeds and the connection fails on its worker instead.
    #[cfg(all(unix, not(target_os = "linux")))]
    #[test]
    fn api_recovers_after_descriptor_exhaustion() {
        if in_subprocess() {
            limit_descriptors();
            // No probe runs within the test, so only accept() meets EMFILE.
            let listener = LocalApiListener::bind(0).unwrap();
            let address = listener.address;
            serve_in_background(listener);
            let files = exhaust_descriptors();
            println!("EXHAUSTED {address}");
            await_command("release");
            drop(files);
            println!("RELEASED");
            await_command("done");
            return;
        }
        let mut child =
            Subprocess::start("server::listener::tests::api_recovers_after_descriptor_exhaustion");
        let address: SocketAddr = await_line(&child.output, "EXHAUSTED ").parse().unwrap();
        // A real connection makes accept() encounter EMFILE in the child.
        let _ = TcpStream::connect_timeout(&address, TIMEOUT);
        let report = await_line(&child.errors, "Dure local API listener stopped: ");
        assert!(report.contains("Too many open files"), "{report}");
        assert_counts_reported(&report);
        child.send("release");
        await_line(&child.output, "RELEASED");

        let response = get_ping(address);
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.ends_with("available"), "{response}");
        await_line(&child.errors, "Dure local API listener resumed accepting");
        child.finish();
    }

    /// accept() takes the last free descriptor, so cloning the connection
    /// fails on its tiny_http worker and that connection closes unanswered.
    /// While descriptors stay exhausted the listener must find that it no
    /// longer serves, and resume once they return. Which check finds it first
    /// is timing: the probe goes unanswered, the kernel drops the probe's
    /// connection, or accept() reports EMFILE to recv(). Probes that go
    /// unanswered are tested on their own below.
    #[cfg(unix)]
    #[test]
    fn api_recovers_when_an_accepted_connection_takes_the_last_descriptor() {
        if in_subprocess() {
            limit_descriptors();
            let listener = LocalApiListener::bind_supervised(0, FAST).unwrap();
            let address = listener.address;
            await_accept_thread(address);
            let mut files = exhaust_descriptors();
            leave_one_descriptor_for_accept(&mut files);
            println!("ONE_FREE {address}");
            await_command("exhaust");
            // Take what the closed connection released, then serve: its
            // probes now have no descriptor but the spare.
            files.extend(exhaust_descriptors());
            serve_in_background(listener);
            println!("SERVING");
            await_command("release");
            drop(files);
            println!("RELEASED");
            await_command("done");
            return;
        }
        let mut child = Subprocess::start(
            "server::listener::tests::api_recovers_when_an_accepted_connection_takes_the_last_descriptor",
        );
        let address: SocketAddr = await_line(&child.output, "ONE_FREE ").parse().unwrap();
        let mut accepted = TcpStream::connect_timeout(&address, TIMEOUT).unwrap();
        accepted.set_read_timeout(Some(TIMEOUT)).unwrap();
        match accepted.read(&mut [0; 1]) {
            Ok(0) => {}
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
            outcome => panic!("the accepted connection must be closed unanswered: {outcome:?}"),
        }
        child.send("exhaust");
        await_line(&child.output, "SERVING");
        // Found while descriptors are still exhausted.
        let report = await_line(&child.errors, "Dure local API listener stopped: ");
        let reasons = [
            "its own probe did not arrive",
            "its own probe could not connect",
            "Too many open files",
        ];
        assert!(
            reasons.iter().any(|reason| report.contains(reason)),
            "{report}"
        );
        assert_counts_reported(&report);
        child.send("release");
        await_line(&child.output, "RELEASED");

        let response = get_ping(address);
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.ends_with("available"), "{response}");
        await_line(&child.errors, "Dure local API listener resumed accepting");
        child.finish();
    }

    /// Giving up usually follows running out of descriptors, and writing the
    /// mark needs one: the spare is freed for it.
    #[cfg(unix)]
    #[test]
    fn the_give_up_mark_lands_while_descriptors_are_exhausted() {
        if in_subprocess() {
            let mark = std::env::temp_dir()
                .join(format!("dure-local-api-mark-{}.json", std::process::id()));
            limit_descriptors();
            let mut listener = LocalApiListener::bind(0).unwrap();
            let files = exhaust_descriptors();
            listener.publish_failure(|health| {
                let file = std::fs::File::create(&mark)?;
                serde_json::to_writer(file, health).map_err(io::Error::from)
            });
            drop(files);
            println!("PUBLISHED {}", std::fs::read_to_string(&mark).unwrap());
            std::fs::remove_file(&mark).unwrap();
            await_command("done");
            return;
        }
        let child = Subprocess::start(
            "server::listener::tests::the_give_up_mark_lands_while_descriptors_are_exhausted",
        );
        let published: serde_json::Value =
            serde_json::from_str(&await_line(&child.output, "PUBLISHED ")).unwrap();
        assert_eq!(published["state"], "serving");
        let (_, errors) = child.finish();
        assert!(
            !errors
                .iter()
                .any(|line| line.starts_with("could not publish")),
            "the first attempt must succeed: {errors:?}"
        );
    }

    /// Each restored accept thread stops again before serving a probe: the
    /// wait between restarts doubles, and the listener stops retrying once the
    /// budget is spent.
    #[test]
    fn a_listener_that_keeps_stopping_gives_up_and_reports_why() {
        let mut listener = LocalApiListener::bind_supervised(
            0,
            Supervision {
                probe_interval: Duration::from_millis(20),
                probe_deadline: Duration::from_millis(100),
                resume_backoff: Backoff {
                    initial: Duration::from_millis(10),
                    max: Duration::from_millis(40),
                },
                failure_budget: 3,
                ..Supervision::DEFAULT
            },
        )
        .unwrap();
        // A probe target that accepts but never delivers stands in for an
        // accept thread that stops each time.
        let sink = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.address = sink.local_addr().unwrap();

        assert!(listener.next().is_none());
        let health = serde_json::to_value(listener.health()).unwrap();
        assert_eq!(health["state"], "failed");
        assert_eq!(health["consecutiveFailures"], 3);
        assert_eq!(health["restarts"], 2);
        let failure = &health["lastFailure"];
        let reason = failure["reason"].as_str().unwrap();
        assert!(reason.contains("its own probe did not arrive"), "{health}");
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        assert!(
            failure["openDescriptors"].is_u64() && failure["threads"].is_u64(),
            "{health}"
        );
    }

    #[test]
    fn an_idle_listener_answers_its_own_probes_without_restarting() {
        // Probes every 50 ms; only a delivery stall of seconds would restart it.
        let supervision = Supervision {
            probe_interval: Duration::from_millis(50),
            probe_deadline: TIMEOUT,
            ..Supervision::DEFAULT
        };
        if in_subprocess() {
            let listener = LocalApiListener::bind_supervised(0, supervision).unwrap();
            println!("LISTENING {}", listener.address);
            serve_in_background(listener);
            await_command("done");
            return;
        }
        let child = Subprocess::start(
            "server::listener::tests::an_idle_listener_answers_its_own_probes_without_restarting",
        );
        let address: SocketAddr = await_line(&child.output, "LISTENING ").parse().unwrap();
        std::thread::sleep(supervision.probe_interval * 20);

        let response = get_ping(address);
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        let (output, errors) = child.finish();
        let requests: Vec<_> = output
            .iter()
            .filter_map(|line| line.strip_prefix("REQUEST "))
            .collect();
        assert_eq!(
            requests,
            ["/ping"],
            "probes must not reach the request loop"
        );
        assert!(
            !errors
                .iter()
                .any(|line| line.starts_with("Dure local API listener stopped: ")),
            "a serving listener must not be restarted: {errors:?}"
        );
    }

    /// Requests on a connection the accept thread took earlier keep arriving
    /// after it stops; they must not stand in for the probe.
    #[test]
    fn keep_alive_requests_do_not_stand_in_for_the_probe() {
        const MAX_REQUESTS: usize = 200;
        let mut listener = LocalApiListener::bind_supervised(
            0,
            Supervision {
                probe_interval: Duration::from_millis(50),
                probe_deadline: Duration::from_millis(300),
                failure_budget: 1,
                ..Supervision::DEFAULT
            },
        )
        .unwrap();
        let address = listener.address;
        // A probe target that accepts but never delivers stands in for a
        // stopped accept thread.
        let sink = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.address = sink.local_addr().unwrap();
        let asking = std::thread::spawn(move || {
            let mut client = TcpStream::connect_timeout(&address, TIMEOUT).unwrap();
            client
                .set_read_timeout(Some(Duration::from_millis(500)))
                .unwrap();
            let mut answered = 0;
            while answered < MAX_REQUESTS {
                if client
                    .write_all(b"GET /keep-alive HTTP/1.1\r\nHost: localhost\r\n\r\n")
                    .is_err()
                    || !matches!(client.read(&mut [0; 512]), Ok(read) if read > 0)
                {
                    break;
                }
                answered += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            answered
        });

        for request in listener.by_ref() {
            request.respond(Response::empty(200)).unwrap();
        }
        let answered = asking.join().unwrap();
        assert!(
            (1..MAX_REQUESTS).contains(&answered),
            "the stall must be found while keep-alive requests still arrive: {answered}"
        );
        let health = serde_json::to_value(listener.health()).unwrap();
        assert_eq!(health["state"], "failed");
        let reason = health["lastFailure"]["reason"].as_str().unwrap();
        assert!(reason.contains("its own probe did not arrive"), "{health}");
    }
}
