//! `hmux ssh-route-stdio`: an SSH config alias's route, as an OpenSSH
//! `ProxyCommand`.
//!
//! A Dure backend profile reaches its backend with OpenSSH under
//! `-F /dev/null`: only the profile's own pinned keys vouch for the server,
//! and nothing else comes from the person's SSH configuration. A profile whose
//! Host follows an SSH config alias still has to go where that alias goes,
//! through its `ProxyJump` or `ProxyCommand`. This command is that route: it
//! resolves and starts it through hmux-ssh-transport, exactly as the Host's
//! own connections do, and carries the connection's bytes between OpenSSH's
//! pipes and the route. OpenSSH then checks the endpoint's key against the
//! pinned keys and logs in, as it would over a direct connection.
//!
//! Each jump host is checked by OpenSSH against the person's own known_hosts,
//! under the route's strict profile: nothing prompts, no key is learned, and
//! no hop forwards anything or runs a local command. A hop whose key `ssh`
//! would refuse is named before any hop is started.
//!
//! The command never outlives its client. From its start it watches its
//! parent, the `ssh` that runs it, and the hang-up OpenSSH sends its
//! `ProxyCommand` on leaving; an interrupt or termination counts the same.
//! Once the route is carried, either ends it as its input ending would: the
//! route closes and the proxy's whole process group ends before the command
//! goes, and its temporary files with it. While the route is still being set
//! up no hop has started, and the command leaves within a second.
//!
//! A refusal is written to `--report` as one JSON object, `{schemaVersion,
//! code, message}`, so the caller can tell the person why without reading
//! OpenSSH's own output. The file is created here, never over an existing
//! file or through a link, owner-only, and its message is bounded.

use clap::Args;
use hmux_ssh_transport::{
    OpenSsh, SavedAlias, SavedHost, SshEndpoint, SshRoute, SshTransportError, Stopper,
};
use serde::Serialize;
use std::error::Error;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) const CAPABILITY: &str = "ssh_route_stdio_v1";

/// The code a refusal at an untrusted jump host is reported with. Every other
/// refusal carries hmux-ssh-transport's own code.
const JUMP_HOST_UNTRUSTED_CODE: &str = "hmux_ssh_jump_host_untrusted";
/// The longest message a report carries, cut at a character boundary.
const MAX_REPORT_MESSAGE_BYTES: usize = 2048;
const REPORT_SCHEMA_VERSION: u8 = 1;

#[derive(Args, Debug)]
pub(crate) struct SshRouteStdioArgs {
    /// The SSH config alias whose route the connection takes.
    #[arg(long)]
    pub(crate) alias: String,

    /// The address the Host was saved with.
    #[arg(long)]
    pub(crate) host: String,

    #[arg(long)]
    pub(crate) port: u16,

    /// The account the connection logs in as.
    #[arg(long)]
    pub(crate) user: String,

    /// Bounds resolving the route, checking its jump hosts and starting it.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..=45_000))]
    pub(crate) connect_timeout_ms: u64,

    /// Where a refusal is written: an absolute path to a file that does not
    /// exist yet.
    #[arg(long)]
    pub(crate) report: PathBuf,
}

/// Why the route was not carried, as the report tells it.
#[derive(Debug)]
struct Refusal {
    code: &'static str,
    message: String,
}

impl From<SshTransportError> for Refusal {
    fn from(error: SshTransportError) -> Self {
        Self {
            code: error.code(),
            message: error.to_string(),
        }
    }
}

pub(crate) fn execute(args: SshRouteStdioArgs) -> Result<(), Box<dyn Error>> {
    if !args.report.is_absolute() {
        return Err("ssh-route-stdio needs an absolute --report path".into());
    }
    let watch = ClientWatch::start();
    match carry(&args, &watch) {
        Ok(()) => Ok(()),
        Err(refusal) => {
            // The refusal still ends the command when its report can't be
            // written: OpenSSH then fails without a reason.
            let _ = write_report(&args.report, &refusal);
            Err(refusal.message.into())
        }
    }
}

/// Resolves the alias's route for the Host saved at `--host`/`--port` as
/// `--user`, checks its jump hosts, starts it and carries the connection,
/// unless `watch` sees the client go first.
fn carry(args: &SshRouteStdioArgs, watch: &ClientWatch) -> Result<(), Refusal> {
    let limit = Duration::from_millis(args.connect_timeout_ms);
    let deadline = Instant::now() + limit;
    let endpoint = SshEndpoint {
        host: args.host.clone(),
        port: args.port,
    };
    // A profile is checked with nothing saved about the machine its alias led
    // to: no known_hosts name and no route digest. Its pinned keys tell the
    // machine instead. They are the keys the app trusted for the Host when it
    // pinned them, and nothing adds a key to them afterwards, so OpenSSH
    // refuses any other machine before it logs in, whatever route the alias
    // takes now. A changed route can then only delay or refuse a connection.
    // Where the name holds a pool of machines' keys, every one of them was
    // pinned, and any of them is accepted, as it is for a profile that dials
    // that name directly. The route's own checks still hold: an alias the
    // configuration lost is refused, and so is another address for another
    // account.
    let saved = SavedHost {
        endpoint: &endpoint,
        user: &args.user,
        reached: SavedAlias::default(),
        sends_password: false,
    };
    if args.port == 0 {
        return Err(SshTransportError::Route {
            alias: args.alias.clone(),
            detail: "the saved port must not be 0".into(),
        }
        .into());
    }
    saved.require_words(&args.alias)?;
    let openssh = OpenSsh::of_user();
    let route = SshRoute::config_alias(&args.alias, SavedAlias::default(), openssh.clone())?;
    let mut destination = route.resolve(saved, limit)?;
    if let Some((jump_host, why)) = openssh.untrusted_jump_host(&destination, left(deadline))? {
        let name = format!("the jump host {}", jump_host.entry);
        return Err(Refusal {
            code: JUMP_HOST_UNTRUSTED_CODE,
            message: why.reason(&name, &jump_host),
        });
    }
    if watch.ended() {
        return Ok(());
    }
    let joint = destination.join(left(deadline))?;
    // A client that went meanwhile gets no route: dropping the joint ends it.
    if !watch.carrying(joint.stopper()?) {
        return Ok(());
    }
    joint
        .carry(std::io::stdin(), std::io::stdout())
        .map(drop)
        .map_err(Refusal::from)
}

/// What is left of the connect timeout, never nothing: a step that starts
/// late still gets a moment, and fails by its own clock.
fn left(deadline: Instant) -> Duration {
    deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(1))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report<'a> {
    schema_version: u8,
    code: &'a str,
    message: &'a str,
}

/// Writes `refusal` to `path`, which must not exist yet: created owner-only,
/// never through a link.
fn write_report(path: &Path, refusal: &Refusal) -> std::io::Result<()> {
    let report = Report {
        schema_version: REPORT_SCHEMA_VERSION,
        code: refusal.code,
        message: bounded(&refusal.message),
    };
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    file.write_all(&serde_json::to_vec(&report).map_err(std::io::Error::other)?)
}

fn bounded(message: &str) -> &str {
    if message.len() <= MAX_REPORT_MESSAGE_BYTES {
        return message;
    }
    let mut end = MAX_REPORT_MESSAGE_BYTES;
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    &message[..end]
}

/// How often the watch looks for its client.
const WATCH_INTERVAL: Duration = Duration::from_millis(50);
/// How long a route still being set up has, once its client went, to notice
/// before the command leaves without it. Setting up starts no hop, but a step
/// such as `ssh -G` may take until the connect timeout.
const SETUP_GRACE: Duration = Duration::from_secs(1);

/// Whether a hang-up, interrupt or termination arrived.
static SIGNALLED: AtomicBool = AtomicBool::new(false);

extern "C" fn note_signal(_signal: libc::c_int) {
    SIGNALLED.store(true, Ordering::SeqCst);
}

/// Where the route stands, for the watch.
enum Phase {
    SettingUp,
    /// Carried, with what ends it.
    Carrying(Stopper),
    /// Its client went.
    Ended,
}

/// The route's watch on its client: the `ssh` that runs it.
#[derive(Clone)]
struct ClientWatch(Arc<Mutex<Phase>>);

impl ClientWatch {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Phase::SettingUp)))
    }

    /// Watches from now: for the parent to change, which it does when `ssh`
    /// is gone however it ended, and for a hang-up, interrupt or termination.
    /// The handlers only note the signal; the watch acts on it.
    fn start() -> Self {
        for signal in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
            // SAFETY: the handler only stores to an atomic, which is
            // async-signal-safe. A process this command starts gets the
            // default action back when it runs its program.
            unsafe {
                libc::signal(signal, note_signal as *const () as libc::sighandler_t);
            }
        }
        // SAFETY: `getppid` has no preconditions.
        let parent = unsafe { libc::getppid() };
        let watch = Self::new();
        let watching = watch.clone();
        let started = thread::Builder::new()
            .name("hmux-ssh-route-client".to_string())
            .spawn(move || watching.watch(parent));
        if started.is_err() {
            // Without a watch the route still ends with its input.
            eprintln!("hmux: the route could not watch its client");
        }
        watch
    }

    fn watch(&self, parent: libc::pid_t) {
        // SAFETY: as above.
        while !SIGNALLED.load(Ordering::SeqCst) && unsafe { libc::getppid() } == parent {
            thread::sleep(WATCH_INTERVAL);
        }
        let setting_up = match std::mem::replace(&mut *self.phase(), Phase::Ended) {
            Phase::Carrying(stopper) => {
                stopper.stop();
                false
            }
            Phase::SettingUp => true,
            Phase::Ended => false,
        };
        if setting_up {
            thread::sleep(SETUP_GRACE);
            std::process::exit(1);
        }
    }

    fn phase(&self) -> std::sync::MutexGuard<'_, Phase> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the client went before the route was carried.
    fn ended(&self) -> bool {
        matches!(*self.phase(), Phase::Ended)
    }

    /// Hands the watch what ends the carried route. `false` where the client
    /// already went.
    fn carrying(&self, stopper: Stopper) -> bool {
        let mut phase = self.phase();
        if matches!(*phase, Phase::Ended) {
            return false;
        }
        *phase = Phase::Carrying(stopper);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    fn parsed(extra: &[&str]) -> Result<SshRouteStdioArgs, clap::Error> {
        let mut argv = vec![
            "hmux",
            "ssh-route-stdio",
            "--alias",
            "db",
            "--host",
            "10.0.0.5",
            "--port",
            "2222",
            "--user",
            "dev",
            "--connect-timeout-ms",
            "10000",
            "--report",
            "/tmp/report.json",
        ];
        argv.extend_from_slice(extra);
        let Command::SshRouteStdio(args) = Cli::try_parse_from(argv)?.command else {
            panic!("another command was parsed");
        };
        Ok(args)
    }

    fn refusal_of(change: impl FnOnce(&mut SshRouteStdioArgs)) -> Refusal {
        let mut args = parsed(&[]).unwrap();
        change(&mut args);
        carry(&args, &ClientWatch::new()).unwrap_err()
    }

    #[test]
    fn parses_the_route_and_the_saved_host() {
        let args = parsed(&[]).unwrap();
        assert_eq!(
            (
                args.alias.as_str(),
                args.host.as_str(),
                args.port,
                args.user.as_str()
            ),
            ("db", "10.0.0.5", 2222, "dev")
        );
        assert_eq!(args.connect_timeout_ms, 10_000);
        assert!(parsed(&["--connect-timeout-ms", "0"]).is_err());
    }

    /// Nothing is resolved or run for a word `ssh` would read as an option
    /// or a shell would act on: the callers check them too, but a route is
    /// never started from one.
    #[test]
    fn refuses_words_that_could_become_options_or_shell_text() {
        type Change = fn(&mut SshRouteStdioArgs);
        let refused: [(&str, Change); 7] = [
            ("alias option", |args| {
                args.alias = "-oProxyCommand=x".into()
            }),
            ("alias control", |args| args.alias = "db\nHost *".into()),
            ("alias shell", |args| args.alias = "db;id".into()),
            ("host option", |args| args.host = "-x".into()),
            ("host control", |args| args.host = "10.0.0.5\u{7}".into()),
            ("user option", |args| args.user = "-l".into()),
            ("user control", |args| args.user = "dev\u{0}".into()),
        ];
        for (name, change) in refused {
            let refusal = refusal_of(change);
            assert_eq!(refusal.code, "hmux_ssh_route_unavailable", "{name}");
        }
        assert_eq!(
            refusal_of(|args| args.port = 0).code,
            "hmux_ssh_route_unavailable"
        );
    }

    #[test]
    fn a_report_is_created_owner_only_and_never_over_a_file_or_a_link() {
        let directory = tempfile::tempdir().unwrap();
        let refusal = Refusal {
            code: "hmux_ssh_alias_lost",
            message: "é".repeat(MAX_REPORT_MESSAGE_BYTES),
        };
        let path = directory.path().join("report.json");
        write_report(&path, &refusal).unwrap();
        let written = std::fs::metadata(&path).unwrap();
        assert_eq!(written.permissions().mode() & 0o777, 0o600);
        let report: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(report["schemaVersion"], 1);
        assert_eq!(report["code"], "hmux_ssh_alias_lost");
        let message = report["message"].as_str().unwrap();
        assert!(message.len() <= MAX_REPORT_MESSAGE_BYTES);
        assert!(message.chars().all(|c| c == 'é'));
        // Never a second time, and never through a link.
        assert!(write_report(&path, &refusal).is_err());
        let target = directory.path().join("target");
        let link = directory.path().join("link.json");
        symlink(&target, &link).unwrap();
        assert!(write_report(&link, &refusal).is_err());
        assert!(!target.exists());
    }

    #[test]
    fn a_relative_report_path_is_refused_before_anything_runs() {
        let mut args = parsed(&[]).unwrap();
        args.report = PathBuf::from("report.json");
        assert!(execute(args).is_err());
    }
}
