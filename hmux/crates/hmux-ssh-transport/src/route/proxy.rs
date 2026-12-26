//! A route's proxy, started on one end of a socket pair.
//!
//! The proxy's standard input and output are the child end of a Unix socket
//! pair, as OpenSSH gives its own `ProxyCommand` a pipe. It is a socket rather
//! than two pipes because the SSH client reads and writes one stream. The proxy runs in its own process group, so whatever it starts (the
//! hops of a jump chain, a helper of a command) ends with it.
//!
//! The commands are the ones OpenSSH builds, so they are tested without a
//! process: which `%` tokens a route may use here, and the `ssh -W` of every
//! `ProxyJump` hop in `chain`.

use super::chain;
use super::hop_log::{self, HopLog, Stopped};
use super::process::{self, POLL_INTERVAL};
use super::resolve::{JumpHost, Proxy, Questions};
use super::{OpenSsh, ProxyRoute, route_error};
use crate::error::SshTransportError;
use crate::session::SshEndpoint;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};
use tempfile::TempDir;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// How much of a proxy's standard error is kept: the end, where `ssh` says
/// why it gave up.
const STDERR_TAIL_BYTES: usize = 8 * 1024;
/// How long a failure waits for a proxy that is exiting to finish saying why.
const EXIT_GRACE: Duration = Duration::from_secs(1);
/// The system's OpenSSH configuration, which `-F` keeps OpenSSH from reading.
const SYSTEM_CONFIG: &str = "/etc/ssh/ssh_config";

/// The `-F` profile that `ssh -G` and every hop of a jump chain read.
///
/// OpenSSH keeps the first value it obtains for an option, so these rules
/// come ahead of the user's configuration and hold on every hop: a key must
/// already be known, nothing prompts, no hop learns new keys into known_hosts
/// (`UpdateHostKeys`), and no hop starts a shared master that outlives it.
/// A hop only carries the next connection (`ssh -W`), so nothing it forwards
/// or runs locally is wanted: no agent, no X11, no port or tunnel forwarding
/// and no local command, whatever the configuration says for that host.
/// Everything else is the user's own. `-F` skips the system file, so it is
/// included next, where OpenSSH would otherwise read it.
///
/// Last come keepalives. They stand in only for OpenSSH's default of none, so
/// a `ServerAlive*` the user's or the system's configuration sets for a hop
/// still wins. A hop whose server stops answering then ends about a minute
/// after it last did, once three keepalives 15 s apart went unanswered, and
/// its log says so. A `ProxyCommand` reads no profile.
///
/// It is kept in a folder only its owner reads, with what each hop of a chain
/// adds to it and logs (`chain`): accounts and addresses among them. The folder
/// goes with the route, and [`RouteFolders`] says how to find one whose process
/// ended first.
#[derive(Debug)]
pub(super) struct Profile {
    folder: TempDir,
    config: PathBuf,
    text: String,
}

impl Profile {
    pub(super) fn write(openssh: &OpenSsh) -> Result<Self, String> {
        let text = profile_text(&openssh.user_config, Path::new(SYSTEM_CONFIG))?;
        let folder = tempfile::Builder::new()
            .prefix(FOLDER_PREFIX)
            .permissions(Permissions::from_mode(0o700))
            .tempdir()
            .map_err(unwritten)?;
        let config = folder.path().join(CONFIG_NAME);
        write_private(&config, &text)?;
        Ok(Self {
            folder,
            config,
            text,
        })
    }

    pub(super) fn config(&self) -> &Path {
        &self.config
    }

    pub(super) fn arguments(&self) -> Vec<&OsStr> {
        vec![OsStr::new("-F"), self.config.as_os_str()]
    }

    /// Where the route keeps its file `name`.
    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    /// The profile of a hop reached through `proxy_command`, kept as `name`,
    /// with the hop's own `options` ahead of it. OpenSSH takes no descriptor
    /// from its own jump command either.
    pub(super) fn through(
        &self,
        name: &str,
        proxy_command: &str,
        options: &[String],
    ) -> Result<PathBuf, String> {
        let path = self.path(name);
        let mut text = format!("ProxyCommand {proxy_command}\nProxyUseFdpass no\n");
        for option in options {
            text.push_str(option);
            text.push('\n');
        }
        text.push_str(&self.text);
        write_private(&path, &text)?;
        Ok(path)
    }
}

const FOLDER_PREFIX: &str = "hmux-ssh-route-";
const CONFIG_NAME: &str = "config";

/// The folders this computer's routes are kept in while they run, for a
/// program to remove those that a process which ended first left.
pub struct RouteFolders {
    /// Where they are made.
    pub parent: PathBuf,
    /// What their names start with, before the random end.
    pub prefix: &'static str,
    /// Every file name one can hold.
    pub files: Vec<String>,
    /// How long after its last change one is needed. `ssh` reads what is in it
    /// before it logs in, and the logs are read only until the server answers,
    /// so none is needed a day later, also where its route still runs.
    pub needed_for: Duration,
}

impl RouteFolders {
    #[must_use]
    pub fn of_this_account() -> Self {
        Self {
            parent: tempfile::env::temp_dir(),
            prefix: FOLDER_PREFIX,
            files: std::iter::once(CONFIG_NAME.to_string())
                .chain(chain::file_names())
                .collect(),
            needed_for: Duration::from_secs(24 * 60 * 60),
        }
    }
}

fn unwritten(error: io::Error) -> String {
    format!("could not write the route profile: {error}")
}

fn write_private(path: &Path, text: &str) -> Result<(), String> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .map_err(unwritten)
}

fn profile_text(user_config: &Path, system_config: &Path) -> Result<String, String> {
    let user_config = include(user_config)
        .ok_or("the user's SSH configuration path cannot be written to a profile")?;
    let system_config = include(system_config)
        .ok_or("the system's SSH configuration path cannot be written to a profile")?;
    Ok(format!(
        "# Written by Dure to follow an SSH config alias's route.\n\
         # Every jump host's key must already be known, nothing may prompt,\n\
         # and no hop writes known_hosts or leaves a shared connection.\n\
         StrictHostKeyChecking yes\n\
         BatchMode yes\n\
         UpdateHostKeys no\n\
         ControlMaster no\n\
         # A hop only carries the next connection: it forwards nothing and\n\
         # runs no local command.\n\
         ForwardAgent no\n\
         ForwardX11 no\n\
         ClearAllForwardings yes\n\
         Tunnel no\n\
         PermitLocalCommand no\n\
         {user_config}\n\
         {system_config}\n\
         # Unless a configuration above says otherwise, a hop whose server\n\
         # stops answering ends about a minute after it last did.\n\
         ServerAliveInterval 15\n\
         ServerAliveCountMax 3\n"
    ))
}

/// The `Include` line for `path`, unless a quoted path cannot hold it.
fn include(path: &Path) -> Option<String> {
    path.to_str()
        .filter(|path| !path.chars().any(|c| c == '"' || c.is_control()))
        .map(|path| format!("Include \"{path}\""))
}

/// A route's proxy, built from what `ssh -G` resolved but not yet started.
#[derive(Debug)]
pub(super) struct PendingProxy {
    alias: String,
    endpoint: SshEndpoint,
    route: ProxyRoute,
    way: Way,
    program: PathBuf,
    profile: Profile,
}

/// What is started.
#[derive(Debug)]
enum Way {
    /// The `ssh` of every jump host on the way, first to last.
    Jump(Vec<JumpHost>),
    /// The person's command, with its tokens expanded.
    Command(String),
}

impl PendingProxy {
    pub(super) fn new(
        proxy: Proxy,
        alias: &str,
        endpoint: &SshEndpoint,
        user: &str,
        questions: Questions<'_>,
    ) -> Result<Self, String> {
        let tokens = Tokens {
            endpoint,
            user,
            alias,
        };
        let route = proxy.route();
        let way = match proxy {
            Proxy::Jump(hops) => Way::Jump(chain::every_hop(expand(&hops, &tokens)?, &questions)?),
            Proxy::Command(template) => Way::Command(expand(&template, &tokens)?),
        };
        Ok(Self {
            alias: alias.to_string(),
            endpoint: endpoint.clone(),
            route,
            way,
            program: questions.openssh.program.clone(),
            profile: questions.profile,
        })
    }

    pub(super) fn jump_hosts(&self) -> &[JumpHost] {
        match &self.way {
            Way::Jump(hops) => hops,
            Way::Command(_) => &[],
        }
    }

    /// Unix starts every route.
    pub(super) fn refusal(&self) -> Option<SshTransportError> {
        None
    }

    pub(super) fn start(self) -> Result<ProxyStream, SshTransportError> {
        let refused = |detail: String| {
            route_error(&self.alias, format!("could not start the proxy: {detail}"))
        };
        let (command, logs) = match &self.way {
            Way::Jump(hops) => chain::command(&self.program, &self.profile, hops, &self.endpoint)
                .map_err(refused)?,
            Way::Command(text) => (in_shell(text), Vec::new()),
        };
        spawn(command, self.route.to_string(), self.profile, logs)
            .map_err(|error| refused(error.to_string()))
    }
}

/// Values for the tokens `ProxyJump` and `ProxyCommand` accept.
pub(super) struct Tokens<'a> {
    pub(super) endpoint: &'a SshEndpoint,
    pub(super) user: &'a str,
    pub(super) alias: &'a str,
}

/// Expands `%%`, `%h`, `%p`, `%r` and `%n`, the tokens ssh_config(5) allows
/// in a route; any other token is refused, as OpenSSH refuses it.
pub(super) fn expand(template: &str, tokens: &Tokens<'_>) -> Result<String, String> {
    let mut expanded = String::with_capacity(template.len());
    let mut characters = template.chars();
    while let Some(character) = characters.next() {
        if character != '%' {
            expanded.push(character);
            continue;
        }
        match characters.next() {
            Some('%') => expanded.push('%'),
            Some('h') => expanded.push_str(&tokens.endpoint.host),
            Some('p') => expanded.push_str(&tokens.endpoint.port.to_string()),
            Some('r') => expanded.push_str(tokens.user),
            Some('n') => expanded.push_str(tokens.alias),
            Some(other) => return Err(format!("the route uses the unknown token %{other}")),
            None => return Err("the route ends in a lone %".into()),
        }
    }
    Ok(expanded)
}

/// `text` as OpenSSH runs a `ProxyCommand`: `exec` under the user's shell.
fn in_shell(text: &str) -> Command {
    let shell = std::env::var_os("SHELL")
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(|| OsString::from("/bin/sh"));
    let mut command = Command::new(shell);
    command.arg("-c").arg(format!("exec {text}"));
    command
}

/// The SSH client's end of a route: a socket whose peer is the proxy.
/// Dropping it, with every [`RouteProcess`] taken from it, ends the proxy.
pub struct ProxyStream {
    socket: UnixStream,
    process: RouteProcess,
}

impl ProxyStream {
    /// A handle that can explain a failure on this stream after the stream
    /// itself has been handed to an SSH client.
    #[must_use]
    pub fn process(&self) -> RouteProcess {
        self.process.clone()
    }

    /// The socket to the proxy, and the process to keep running while it
    /// is used.
    pub(super) fn into_parts(self) -> (UnixStream, RouteProcess) {
        (self.socket, self.process)
    }

    pub(crate) fn into_async(self) -> io::Result<AsyncProxyStream> {
        self.socket.set_nonblocking(true)?;
        Ok(AsyncProxyStream {
            socket: tokio::net::UnixStream::from_std(self.socket)?,
            _process: self.process,
        })
    }
}

/// The running proxy behind a [`ProxyStream`].
#[derive(Clone)]
pub struct RouteProcess(Arc<Running>);

struct Running {
    proxy: Arc<Slot>,
    stderr: Arc<Mutex<Vec<u8>>>,
    stderr_reader: JoinHandle<()>,
    description: String,
    /// Where each jump host's `ssh` logs, first to last; none for a
    /// `ProxyCommand`.
    hops: Vec<HopLog>,
    started: SystemTime,
}

/// A started proxy, until it is ended.
struct Slot(Mutex<Option<Proxied>>);

struct Proxied {
    child: Child,
    /// Every hop reads it, and logs beside it.
    profile: Profile,
}

impl Slot {
    fn lock(&self) -> MutexGuard<'_, Option<Proxied>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the proxy with everything it started, and takes its profile away.
    /// Returns once both are done, also where another thread is doing it.
    fn end(&self) {
        let mut slot = self.lock();
        if let Some(Proxied { child, profile }) = slot.take() {
            process::end_soon(child);
            drop(profile);
        }
    }
}

impl RouteProcess {
    /// The process group the proxy and everything it starts run in, which
    /// [`process::end_soon`] ends whole.
    #[cfg(test)]
    pub(super) fn process_group(&self) -> Option<i32> {
        let proxy = self.0.proxy.lock();
        i32::try_from(proxy.as_ref()?.child.id()).ok()
    }

    /// Why nothing came from the server at `target` over this route, which is
    /// still `waiting` for it, or ended: the jump host it did not get past, or
    /// what stopped it at the server. The hops' logs go with the proxy, so
    /// this is asked while it is kept.
    pub(crate) fn never_reached(&self, target: String, waiting: bool) -> SshTransportError {
        let stopped = self.stopped(waiting);
        match (stopped.why(), stopped) {
            (_, Stopped::JumpHost(jump_host)) => SshTransportError::JumpHostFailed(jump_host),
            (_, Stopped::Unclear) => SshTransportError::RouteUnclear { target },
            (Some(detail), _) => SshTransportError::Connect { target, detail },
            (None, _) => match (nothing_came(target, waiting), self.last_words()) {
                // A `ProxyCommand` may be waiting for the person, and say so.
                (SshTransportError::Connect { target, detail }, Some(said))
                    if self.0.hops.is_empty() =>
                {
                    let detail = self.with_reason(detail, Some(said));
                    SshTransportError::Connect { target, detail }
                }
                (error, _) => error,
            },
        }
    }

    /// Whether the route goes through jump hosts, whose logs say where it
    /// stopped. What a `ProxyCommand` reaches, nothing says.
    pub(crate) fn has_jump_hosts(&self) -> bool {
        !self.0.hops.is_empty()
    }

    /// [`Self::never_reached`] of a route that ended, once it has.
    pub(crate) fn ended(&self, target: String) -> SshTransportError {
        self.never_reached(target, !self.has_ended())
    }

    /// Whether the proxy is gone, given a moment to go.
    fn has_ended(&self) -> bool {
        let deadline = Instant::now() + EXIT_GRACE;
        while !self.0.stderr_reader.is_finished() && Instant::now() < deadline {
            thread::sleep(POLL_INTERVAL);
        }
        self.0.stderr_reader.is_finished()
    }

    /// Where the route stopped. One without jump hosts has none to stop at.
    fn stopped(&self, waiting: bool) -> Stopped {
        hop_log::stopped(&self.0.hops, waiting.then_some(self.0.started))
    }

    /// `failure`, with the jump host the route did not get past, or what a
    /// `ProxyCommand` wrote to its standard error. Why a route ended is only
    /// ever there: the SSH client over it can only see that its stream closed.
    pub fn explain(&self, failure: impl fmt::Display) -> String {
        let ended = self.has_ended();
        let why = if self.has_jump_hosts() {
            self.stopped(!ended).why()
        } else {
            self.last_words()
        };
        self.with_reason(failure, why)
    }

    fn with_reason(&self, failure: impl fmt::Display, why: Option<String>) -> String {
        match why {
            Some(why) => format!("{failure} ({}: {why})", self.0.description),
            None => failure.to_string(),
        }
    }

    /// The last three lines the proxy wrote to its standard error.
    fn last_words(&self) -> Option<String> {
        let stderr = self.0.stderr.lock().unwrap_or_else(PoisonError::into_inner);
        let said = String::from_utf8_lossy(&stderr);
        let lines: Vec<&str> = said
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        (!lines.is_empty()).then(|| lines[lines.len().saturating_sub(3)..].join(" "))
    }
}

/// The error of a route that brought nothing from the server at `target` by
/// the time it was `waiting` for, or ended first.
pub(super) fn nothing_came(target: String, waiting: bool) -> SshTransportError {
    let detail = if waiting {
        "the server did not answer in time"
    } else {
        "the route closed before the server answered"
    };
    SshTransportError::Connect {
        target,
        detail: detail.to_string(),
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.proxy.end();
    }
}

/// Every route this process runs, for [`end_routes`].
static ROUTES: Mutex<Routes> = Mutex::new(Routes {
    ended: false,
    running: Vec::new(),
});

struct Routes {
    ended: bool,
    running: Vec<Weak<Slot>>,
}

fn routes() -> MutexGuard<'static, Routes> {
    ROUTES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ends every route this process runs, and refuses any it would still start:
/// for a command that is about to go. A connection kept for its next user
/// keeps its route with it, and a process that goes drops neither, so a proxy
/// would be left to notice by itself, and its profile would stay behind.
pub fn end_routes() {
    let mut routes = routes();
    routes.ended = true;
    for proxy in routes.running.drain(..).filter_map(|proxy| proxy.upgrade()) {
        proxy.end();
    }
}

fn spawn(
    mut command: Command,
    description: String,
    profile: Profile,
    hops: Vec<HopLog>,
) -> io::Result<ProxyStream> {
    // Held until the proxy is listed, so that none starts unseen.
    let mut routes = routes();
    if routes.ended {
        return Err(io::Error::other("this command is ending"));
    }
    let (socket, theirs) = UnixStream::pair()?;
    process::isolate(&mut command)
        .stdin(Stdio::from(OwnedFd::from(theirs.try_clone()?)))
        .stdout(Stdio::from(OwnedFd::from(theirs)))
        .stderr(Stdio::piped());
    let started = SystemTime::now();
    let mut child = command.spawn()?;
    // The command holds the proxy's end of the pair; it must close here, or
    // the stream would never see the proxy go away.
    drop(command);
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let Some(stderr_reader) = child
        .stderr
        .take()
        .and_then(|pipe| process::read_in_background(pipe, &stderr, STDERR_TAIL_BYTES))
    else {
        process::end(&mut child);
        return Err(io::Error::other(
            "the proxy's standard error could not be read",
        ));
    };
    let proxy = Arc::new(Slot(Mutex::new(Some(Proxied { child, profile }))));
    routes.running.retain(|proxy| proxy.strong_count() > 0);
    routes.running.push(Arc::downgrade(&proxy));
    Ok(ProxyStream {
        socket,
        process: RouteProcess(Arc::new(Running {
            proxy,
            stderr,
            stderr_reader,
            description,
            hops,
            started,
        })),
    })
}

/// A proxy running `script` under `/bin/sh`, for tests of what uses one.
#[cfg(test)]
pub(super) fn started(script: &str) -> ProxyStream {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]);
    let profile = Profile::write(&OpenSsh::new("ssh", "/nonexistent/config")).unwrap();
    spawn(command, "ProxyCommand".into(), profile, Vec::new()).unwrap()
}

/// A [`ProxyStream`] registered with the Tokio reactor, for russh.
pub(crate) struct AsyncProxyStream {
    socket: tokio::net::UnixStream,
    _process: RouteProcess,
}

impl AsyncRead for AsyncProxyStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_read(context, buffer)
    }
}

impl AsyncWrite for AsyncProxyStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.socket).poll_write(context, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn endpoint() -> SshEndpoint {
        SshEndpoint {
            host: "10.0.0.5".into(),
            port: 2222,
        }
    }

    /// Whether every process holding the proxy's end of the pair is gone by
    /// `deadline`, read as end-of-stream on a copy of the SSH client's end.
    /// The copy's read timeout is set while the peer is alive: macOS refuses
    /// socket options once the peer has closed.
    fn peers_gone_by(watch: &UnixStream, deadline: Instant) -> bool {
        loop {
            match (&*watch).read(&mut [0_u8; 1]) {
                Ok(0) => return true,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) && Instant::now() < deadline => {}
                _ => return false,
            }
        }
    }

    #[test]
    fn the_profile_puts_the_trust_rules_ahead_of_the_users_configuration() {
        let system = Path::new(SYSTEM_CONFIG);
        let text = profile_text(Path::new("/home/dev one/.ssh/config"), system).unwrap();
        let lines: Vec<&str> = text.lines().filter(|line| !line.starts_with('#')).collect();
        assert_eq!(
            lines,
            [
                "StrictHostKeyChecking yes",
                "BatchMode yes",
                "UpdateHostKeys no",
                "ControlMaster no",
                "ForwardAgent no",
                "ForwardX11 no",
                "ClearAllForwardings yes",
                "Tunnel no",
                "PermitLocalCommand no",
                "Include \"/home/dev one/.ssh/config\"",
                "Include \"/etc/ssh/ssh_config\"",
                "ServerAliveInterval 15",
                "ServerAliveCountMax 3",
            ]
        );
        assert!(profile_text(Path::new("/home/\"quoted\"/.ssh/config"), system).is_err());
    }

    /// The `ServerAliveInterval` and `ServerAliveCountMax` real OpenSSH gives
    /// a hop to `host` under the `-F` file `config`, with `home` as HOME, or
    /// nothing where no `ssh` is on PATH. `-F` keeps the user's own
    /// `~/.ssh/config` and the system's file unread.
    fn keepalives(config: &Path, home: &Path, host: &str) -> Option<[String; 2]> {
        let output = Command::new("ssh")
            .arg("-F")
            .arg(config)
            .args(["-G", "--", host])
            .env("HOME", home)
            .output();
        let output = match output {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            output => output.unwrap(),
        };
        assert!(output.status.success(), "{output:?}");
        let resolved = String::from_utf8(output.stdout).unwrap();
        Some(
            ["serveraliveinterval ", "serveralivecountmax "].map(|option| {
                resolved
                    .lines()
                    .find_map(|line| line.strip_prefix(option))
                    .unwrap_or_else(|| panic!("no {option}in {resolved}"))
                    .to_string()
            }),
        )
    }

    /// Real OpenSSH reads the profile over a user and a system configuration
    /// in a scratch folder. Unix only, as this module is: elsewhere Dure starts
    /// no hop and writes no profile (`route/unsupported.rs`).
    #[test]
    fn a_hop_gets_the_keepalive_defaults_unless_a_configuration_sets_its_own() {
        let directory = tempfile::tempdir().unwrap();
        let scratch = |name: &str, text: &str| {
            let path = directory.path().join(name);
            std::fs::write(&path, text).unwrap();
            // OpenSSH refuses an included file others may write to.
            std::fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
            path
        };
        // Both end inside another host's block, as a configuration may.
        let user = scratch(
            "config",
            "Host own\n ServerAliveInterval 7\n ServerAliveCountMax 1\n\
             Host count-only\n ServerAliveCountMax 9\n\
             Host elsewhere\n User nobody\n",
        );
        let system = scratch(
            "ssh_config",
            "Host own\n ServerAliveInterval 41\n\
             Host by-system\n ServerAliveInterval 40\n\
             Host elsewhere\n User nobody\n",
        );
        let profile = scratch("profile", &profile_text(&user, &system).unwrap());
        let ask = |host| keepalives(&profile, directory.path(), host);
        let Some(unset) = ask("plain") else {
            eprintln!("skipped: no `ssh` on PATH to read the route profile with");
            return;
        };
        assert_eq!(unset, ["15", "3"]);
        // The user's configuration comes first, then the system's.
        assert_eq!(ask("own").unwrap(), ["7", "1"]);
        assert_eq!(ask("count-only").unwrap(), ["15", "9"]);
        assert_eq!(ask("by-system").unwrap(), ["40", "3"]);
    }

    #[test]
    fn expands_the_tokens_a_route_accepts() {
        let endpoint = endpoint();
        let tokens = Tokens {
            endpoint: &endpoint,
            user: "dev",
            alias: "db",
        };
        assert_eq!(
            expand("%r@jump-%n %h:%p 100%%", &tokens).unwrap(),
            "dev@jump-db 10.0.0.5:2222 100%"
        );
        assert!(expand("%C", &tokens).unwrap_err().contains("%C"));
        assert!(expand("trailing %", &tokens).is_err());
    }

    #[test]
    fn the_stream_is_the_proxys_standard_input_and_output() {
        let mut stream = started("printf 'SSH-2.0-banner\\n'; exec cat");
        let mut banner = [0_u8; 15];
        stream.socket.read_exact(&mut banner).unwrap();
        assert_eq!(&banner, b"SSH-2.0-banner\n");
        stream.socket.write_all(b"echoed").unwrap();
        let mut echoed = [0_u8; 6];
        stream.socket.read_exact(&mut echoed).unwrap();
        assert_eq!(&echoed, b"echoed");
    }

    #[test]
    fn ending_the_stream_ends_the_proxy_and_what_it_started() {
        // The background sleep holds the proxy's end of the pair too, so the
        // stream only ends if the whole group does.
        let stream = started("sleep 60 & exec sleep 60");
        let watch = stream.socket.try_clone().unwrap();
        watch
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let process = stream.process();
        drop(stream);
        assert!(
            !peers_gone_by(&watch, Instant::now() + Duration::from_millis(200)),
            "a handle still holds the proxy"
        );
        drop(process);
        assert!(peers_gone_by(
            &watch,
            Instant::now() + Duration::from_secs(5)
        ));
    }

    #[test]
    fn a_failure_is_explained_by_what_the_proxy_said() {
        let stream = started(
            "echo 'early noise' >&2; echo >&2; echo 'Connecting to bastion' >&2; \
             echo 'No ED25519 host key is known for bastion.' >&2; \
             echo 'Host key verification failed.' >&2; exit 255",
        );
        let explained = stream.process().explain("handshake: connection closed");
        assert_eq!(
            explained,
            "handshake: connection closed (ProxyCommand: Connecting to bastion \
             No ED25519 host key is known for bastion. Host key verification failed.)"
        );
        let quiet = started("exit 1");
        assert_eq!(quiet.process().explain("closed"), "closed");
    }
}
