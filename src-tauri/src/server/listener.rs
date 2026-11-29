use std::fmt::Display;
use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::panic::{self, AssertUnwindSafe};
use std::time::Duration;

use tiny_http::{Method, Request, Response, Server};

/// Answered here and never passed on, so it reaches no route or token check.
const PROBE_PATH: &str = "/.listener/probe";
/// Bounds connecting and writing to the listener's own loopback address.
const PROBE_IO_TIMEOUT: Duration = Duration::from_secs(1);
/// Resource exhaustion may persist. Pace accept-thread recreation while the
/// retained listener keeps the same address reserved.
const RESUME_PACING: Duration = Duration::from_millis(250);

/// How the listener confirms that tiny_http's accept thread is still serving.
///
/// That thread can end without telling `recv()`: it panics when cloning an
/// accepted connection or starting a worker thread fails. The retained socket
/// stays bound, so connections queue unaccepted; on macOS, once the backlog is
/// full, each new connection is accepted by the kernel and reset.
#[derive(Clone, Copy)]
struct Supervision {
    /// After this long without a request, send one to the listener's own address.
    probe_after_idle: Duration,
    /// Restart the accept thread when no request arrives this long after a probe.
    probe_deadline: Duration,
}

impl Supervision {
    const DEFAULT: Self = Self {
        probe_after_idle: Duration::from_secs(20),
        probe_deadline: Duration::from_secs(10),
    };
}

/// What the listener last saw of its accept thread.
enum Liveness {
    /// A request arrived within the idle interval.
    Serving,
    /// The idle interval passed without a request, so a probe was sent. Its
    /// connection stays open until a request arrives.
    Probing(io::Result<TcpStream>),
}

pub(super) struct LocalApiListener {
    // Retain the bound socket when tiny_http stops its accept thread. Rebinding
    // could lose the published address to another process during recovery.
    listener: TcpListener,
    address: SocketAddr,
    server: Option<Server>,
    supervision: Supervision,
    liveness: Liveness,
}

impl LocalApiListener {
    pub(super) fn bind(port: u16) -> io::Result<Self> {
        Self::bind_supervised(port, Supervision::DEFAULT)
    }

    fn bind_supervised(port: u16, supervision: Supervision) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let address = listener.local_addr()?;
        let server = Some(Self::accept_server(&listener)?);
        Ok(Self {
            listener,
            address,
            server,
            supervision,
            liveness: Liveness::Serving,
        })
    }

    fn accept_server(listener: &TcpListener) -> io::Result<Server> {
        let listener = listener.try_clone()?;
        // tiny_http panics instead of returning an error when the OS refuses
        // its accept thread. Keep that from ending this request loop.
        panic::catch_unwind(AssertUnwindSafe(|| Server::from_listener(listener, None)))
            .map_err(|_| io::Error::other("could not start an accept thread"))?
            .map_err(io::Error::other)
    }

    fn probe(address: SocketAddr) -> io::Result<TcpStream> {
        let mut connection = TcpStream::connect_timeout(&address, PROBE_IO_TIMEOUT)?;
        connection.set_write_timeout(Some(PROBE_IO_TIMEOUT))?;
        write!(
            connection,
            "GET {PROBE_PATH} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
        )?;
        Ok(connection)
    }

    fn stop(&mut self, reason: impl Display) {
        eprintln!("Dure local API listener stopped: {reason}");
        // recv() cannot resume tiny_http's accept thread. Replace it without
        // changing socket ownership, the descriptor generation, or the request
        // broker. Dropping the server also ends an accept thread still running.
        self.server = None;
        self.liveness = Liveness::Serving;
    }
}

impl Iterator for LocalApiListener {
    type Item = Request;

    fn next(&mut self) -> Option<Request> {
        loop {
            let Some(server) = &self.server else {
                std::thread::sleep(RESUME_PACING);
                match Self::accept_server(&self.listener) {
                    Ok(server) => self.server = Some(server),
                    Err(error) => eprintln!("could not resume Dure local API listener: {error}"),
                }
                continue;
            };
            let wait = match self.liveness {
                Liveness::Serving => self.supervision.probe_after_idle,
                Liveness::Probing(_) => self.supervision.probe_deadline,
            };
            match server.recv_timeout(wait) {
                Ok(Some(request)) => {
                    self.liveness = Liveness::Serving;
                    if request.method() == &Method::Get && request.url() == PROBE_PATH {
                        let _ = request.respond(Response::empty(204));
                        continue;
                    }
                    return Some(request);
                }
                Ok(None) => match std::mem::replace(&mut self.liveness, Liveness::Serving) {
                    Liveness::Serving => {
                        self.liveness = Liveness::Probing(Self::probe(self.address))
                    }
                    Liveness::Probing(Ok(_)) => {
                        self.stop(format_args!("its own probe did not arrive within {wait:?}"))
                    }
                    Liveness::Probing(Err(error)) => {
                        self.stop(format_args!("could not probe its address: {error}"))
                    }
                },
                Err(error) => self.stop(error),
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;
    use std::time::Instant;

    const CHILD_ENV: &str = "DURE_TEST_LOCAL_API_SUBPROCESS";
    const TIMEOUT: Duration = Duration::from_secs(5);
    // Replaces a stalled accept thread well within TIMEOUT.
    const FAST: Supervision = Supervision {
        probe_after_idle: Duration::from_millis(100),
        probe_deadline: Duration::from_millis(500),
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
        loop {
            let line = receiver
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("fixture did not reach the expected listener state");
            if let Some(value) = line.strip_prefix(prefix) {
                return value.to_owned();
            }
        }
    }

    fn await_command(expected: &str) {
        let mut command = String::new();
        std::io::stdin().read_line(&mut command).unwrap();
        assert_eq!(command.trim(), expected);
    }

    /// Lowers the descriptor limit of this subprocess only.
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

    fn exhaust_descriptors() -> Vec<File> {
        let mut files = Vec::new();
        loop {
            match File::open("/dev/null") {
                Ok(file) => files.push(file),
                Err(error) => {
                    assert_eq!(error.raw_os_error(), Some(libc::EMFILE));
                    return files;
                }
            }
        }
    }

    fn serve(listener: LocalApiListener) {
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

    #[test]
    fn api_recovers_after_descriptor_exhaustion() {
        if in_subprocess() {
            limit_descriptors();
            let listener = LocalApiListener::bind(0).unwrap();
            let address = listener.address;
            serve(listener);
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
        let error = await_line(&child.errors, "Dure local API listener stopped: ");
        assert!(error.contains("Too many open files"), "{error}");
        child.send("release");
        await_line(&child.output, "RELEASED");

        let response = get_ping(address);
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.ends_with("available"), "{response}");
        child.finish();
    }

    /// accept() takes the last free descriptor, so tiny_http's accept thread
    /// panics while cloning the connection instead of reporting an error to
    /// recv(). Nothing accepts on the retained socket any more; on macOS the
    /// backlog then fills and every new connection is reset.
    #[test]
    fn api_recovers_when_the_accept_thread_dies_after_accepting() {
        if in_subprocess() {
            limit_descriptors();
            let listener = LocalApiListener::bind_supervised(0, FAST).unwrap();
            let address = listener.address;
            let mut files = exhaust_descriptors();
            drop(files.pop());
            println!("ONE_FREE {address}");
            await_command("release");
            drop(files);
            // Serve only now, so no probe takes the one free descriptor first.
            serve(listener);
            println!("RELEASED");
            await_command("done");
            return;
        }
        let mut child = Subprocess::start(
            "server::listener::tests::api_recovers_when_the_accept_thread_dies_after_accepting",
        );
        let address: SocketAddr = await_line(&child.output, "ONE_FREE ").parse().unwrap();
        let mut accepted = TcpStream::connect_timeout(&address, TIMEOUT).unwrap();
        accepted.set_read_timeout(Some(TIMEOUT)).unwrap();
        match accepted.read(&mut [0; 1]) {
            Ok(0) => {}
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
            outcome => panic!("the accepted connection must be closed unanswered: {outcome:?}"),
        }
        child.send("release");
        await_line(&child.output, "RELEASED");

        let response = get_ping(address);
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.ends_with("available"), "{response}");
        let report = await_line(&child.errors, "Dure local API listener stopped: ");
        assert!(report.contains("probe"), "{report}");
        child.finish();
    }

    #[test]
    fn an_idle_listener_answers_its_own_probes_without_restarting() {
        // Probes every 50 ms; only a delivery stall of seconds would restart it.
        let supervision = Supervision {
            probe_after_idle: Duration::from_millis(50),
            probe_deadline: TIMEOUT,
        };
        if in_subprocess() {
            let listener = LocalApiListener::bind_supervised(0, supervision).unwrap();
            println!("LISTENING {}", listener.address);
            serve(listener);
            await_command("done");
            return;
        }
        let child = Subprocess::start(
            "server::listener::tests::an_idle_listener_answers_its_own_probes_without_restarting",
        );
        let address: SocketAddr = await_line(&child.output, "LISTENING ").parse().unwrap();
        std::thread::sleep(supervision.probe_after_idle * 20);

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
}
