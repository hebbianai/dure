//! The remote boxes a hub reaches itself over SSH, while no screen is attached
//! (#1246). With the app open, its screen reaches them
//! ([`ScreenBoxes`](crate::screen_link::remote_boxes::ScreenBoxes)).
//!
//! A box is reached only for a phone that asks, and only as the hub is told of
//! it at that moment ([`KnownBoxes`]): one that is gone, that moved, or that
//! nothing may be kept for any more is never dialed from an older answer.
//!
//! # Whom it trusts
//!
//! A Host's key is looked up as the app looks it up, through the one shared rule
//! ([`OpenSsh::locate_saved_machine`]), in the person's own files and in the
//! keys they accepted in Dure. A Host without such a key is refused, never
//! trusted on first use. Nothing here is asked of anybody, and nothing adds a
//! key.
//!
//! # What it never has
//!
//! A password: a box that signs in with one is out of reach here. Nor RSA: this
//! build's SSH has none, so a box known only by an RSA key, or signed in to with
//! one, is too. Each is told by its own [`Unreached`].

use crate::attach::other_host_not_opened;
use crate::box_access::{BoxAccess, BoxAddress, BoxLogin};
use crate::catalog::remote_entry_from;
use crate::host::{ListedBox, RemoteBoxes, RemoteGateway};
use crate::layout::RemoteHost;
use crate::permission::PhonePermission;
use crate::roundtrip::ROUND_TRIP_DEADLINE;
use crate::trouble::{HubTrouble, report};
use dure_hub_protocol::attach::Failure;
use hmux_client::transport::TransportInterrupt;
use hmux_ssh_transport::{
    AcceptedKeys, GatewayLogin, HostKeyPolicy, NotLocated, OpenSsh, SavedAlias, SavedHost,
    SshAuthentication, SshEndpoint, SshExecConfig, SshExecDialer, SshRoute, SshTransportError,
    SshTransportHalves, StillWanted, Untrusted, end_connections, host_key_algorithms_for,
    list_sessions_with_facts_over_ssh,
};
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

/// How long resolving a box's route, and reading the keys on the way, may take.
const LOOKUP_LIMIT: Duration = Duration::from_secs(10);

/// The key files a person has under `~/.ssh`, in the order the app tries them.
/// The first there is the one that counts.
const USUAL_KEYS: [&str; 3] = ["id_ed25519", "id_rsa", "id_ecdsa"];

/// How the hub's remote boxes are reached, as it knows now.
pub trait KnownBoxes: Send + Sync {
    /// None for a box nothing is known of, or nothing may be kept for.
    fn access(&self, box_id: &str) -> Option<BoxAccess>;
}

/// Why this hub does not reach a box itself. A phone is told it, so it names no
/// address, account, alias or path: how a box is reached is the hub's alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unreached {
    /// The app did not say how, or it may not be kept any more.
    NotTold,
    /// It signs in with a password, which only the app can read.
    Password,
    /// The only host key on file for it is an RSA one.
    RsaHostKey,
    /// It signs in with an RSA key.
    RsaLogin,
    /// No key file to sign in with could be read.
    NoKeyFile,
    /// The key file has a passphrase, which Dure can't use, open or closed.
    KeyLocked,
    /// This build's SSH can't read the key file, as an RSA key in some formats.
    /// The app's can.
    KeyUnusable,
    /// No host key is trusted for it, or for a jump host on the way.
    Untrusted,
    /// Every host key on file for it is revoked.
    Revoked,
    /// Its SSH configuration leads nowhere this hub follows.
    Route,
    /// A file that says where it is or which key it has can't be relied on:
    /// another account may write it, or it is a link or can't be opened.
    UnsafeFiles,
    /// It showed another host key than the trusted one. Nobody signed in.
    OtherHostKey,
    /// It refused the key the hub signs in with.
    LoginRefused,
    /// No connection could be made to it. That is also what macOS answers where
    /// the person has not let Dure use the local network.
    Unreachable,
    /// It did not answer as it should, with the transport's code.
    Failed(&'static str),
}

impl Unreached {
    // A platform without proxy support has no hops to check. An empty
    // list there cannot vouch for the jump host.
    fn refused_route(proxy: Option<&hmux_ssh_transport::ProxyRoute>) -> Self {
        match proxy {
            Some(hmux_ssh_transport::ProxyRoute::Jump(_)) => Self::Untrusted,
            _ => Self::Route,
        }
    }

    /// What became of a connection that failed with the transport's `code`.
    /// `accepted`: the box had shown a trusted key. The transport calls a
    /// handshake that breaks off after any key a rejected one. A phone learns that
    /// the way there failed, not that a jump host is on it.
    fn failed(code: &'static str, accepted: bool) -> Self {
        match code {
            "hmux_ssh_host_key_rejected" if !accepted => Self::OtherHostKey,
            "hmux_ssh_authentication_refused" => Self::LoginRefused,
            "hmux_ssh_key_unusable" => Self::KeyUnusable,
            "hmux_ssh_unreachable" | "hmux_ssh_jump_host_failed" | "hmux_ssh_route_unclear" => {
                Self::Unreachable
            }
            code => Self::Failed(code),
        }
    }

    /// Keep the transport's precise code in the hub's own log.
    fn code(self) -> &'static str {
        match self {
            Self::Failed(code) => code,
            _ => self.failure().code(),
        }
    }

    fn failure(self) -> Failure {
        match self {
            Unreached::NotTold => Failure::NotTold,
            Unreached::Password => Failure::Password,
            Unreached::RsaHostKey => Failure::RsaHostKey,
            Unreached::RsaLogin => Failure::RsaLogin,
            Unreached::NoKeyFile => Failure::NoKeyFile,
            Unreached::KeyLocked => Failure::KeyLocked,
            Unreached::KeyUnusable => Failure::KeyUnusable,
            Unreached::Untrusted => Failure::Untrusted,
            Unreached::Revoked => Failure::Revoked,
            Unreached::Route | Unreached::UnsafeFiles => Failure::Route,
            Unreached::OtherHostKey => Failure::OtherHostKey,
            Unreached::LoginRefused => Failure::LoginRefused,
            Unreached::Unreachable => Failure::Unreachable,
            Unreached::Failed(_) => Failure::OtherHost,
        }
    }
}

impl From<Unreached> for crate::host::GatewayError {
    fn from(why: Unreached) -> Self {
        Self {
            detail: why.to_string(),
            failure: match why {
                Unreached::Failed("hmux_ssh_not_wanted") => None,
                _ => Some(why.failure()),
            },
        }
    }
}

impl From<Untrusted> for Unreached {
    fn from(why: Untrusted) -> Self {
        match why {
            Untrusted::Revoked => Self::Revoked,
            _ => Self::Untrusted,
        }
    }
}

impl fmt::Display for Unreached {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotTold => "Open Dure on the computer to reach this server",
            Self::Password => {
                "This server signs in with a password. Open Dure on the computer to reach it"
            }
            Self::RsaHostKey => {
                "Only an RSA host key is on file for this server. Open Dure on the computer, or \
                 accept the server's Ed25519 host key there"
            }
            Self::RsaLogin => {
                "This server is signed in to with an RSA key. Open Dure on the computer, or sign \
                 in with an Ed25519 key"
            }
            Self::NoKeyFile => "The computer could not read the SSH key for this server",
            Self::Untrusted => {
                "The computer trusts no host key for this server yet. Open Dure there and accept it"
            }
            Self::Revoked => {
                "The host key of this server is revoked on the computer. Ask whoever runs the \
                 server for its new key"
            }
            Self::KeyLocked => "The SSH key for this server has a passphrase, which Dure can't use",
            Self::KeyUnusable => {
                "The computer can't use the SSH key for this server while Dure is closed. Open \
                 Dure there"
            }
            Self::Unreachable if cfg!(target_os = "macos") => {
                "The computer could not reach this server. It may be off or on another network, or \
                 Dure may not use the local network: see Privacy & Security on the Mac"
            }
            Self::Unreachable => {
                "The computer could not reach this server. It may be off or on another network"
            }
            Self::Route => "The computer's SSH config for this server could not be followed",
            Self::UnsafeFiles => {
                "Dure can't rely on the computer's SSH files for this server: another account there \
                 can change one of them, or it is a link or can't be opened"
            }
            Self::OtherHostKey => {
                "This server showed another host key than the one the computer trusts. Open Dure \
                 there to check it"
            }
            Self::LoginRefused => "This server refused the computer's SSH key",
            Self::Failed(code) => {
                return write!(
                    formatter,
                    "The computer could not reach this server ({code})"
                );
            }
        })
    }
}

/// The SSH files of the person this hub runs as.
#[derive(Clone)]
pub struct PersonsSsh {
    openssh: OpenSsh,
    accepted: AcceptedKeys,
    /// Where `~` leads, for a key path and for the [`USUAL_KEYS`].
    home: PathBuf,
    #[cfg(windows)]
    computers_config: PathBuf,
}

impl PersonsSsh {
    /// The files in the person's `home`, as the client `ssh` reads them, and the
    /// keys they accepted in the Dure of `dure_home`.
    #[must_use]
    pub fn of(ssh: impl Into<PathBuf>, home: PathBuf, dure_home: &Path) -> Self {
        let openssh = OpenSsh::new(ssh, config_path(&home));
        let accepted = AcceptedKeys::at(dure_home.join("ssh"));
        Self {
            openssh: openssh.with_accepted_keys(accepted.known_hosts()),
            accepted,
            home,
            #[cfg(windows)]
            computers_config: hmux_ssh_transport::computers_config(),
        }
    }

    /// How to open `address`, with the keys its endpoint must offer.
    fn config(&self, address: &BoxAddress, named: bool) -> Result<SshExecConfig, Unreached> {
        let endpoint = SshEndpoint {
            host: address.host.clone(),
            port: address.port,
        };
        let reached = SavedAlias {
            known_as: address.known_hosts_name.as_deref(),
            route_digest: address.route_digest.as_deref(),
        };
        let saved = SavedHost {
            endpoint: &endpoint,
            user: &address.user,
            reached,
            sends_password: false,
        };
        let alias = address.ssh_config_alias.as_deref();
        let openssh = self.openssh.clone();
        #[cfg(windows)]
        let (openssh, configs) = {
            let theirs = config_path(&self.home);
            let configs = TrustedFiles::of([&theirs, &self.computers_config])?;
            // What isn't there to be checked is not read either.
            let openssh = if configs.missing.contains(&self.computers_config) {
                openssh.without_the_computers_config()
            } else {
                openssh
            };
            (openssh, configs)
        };
        let located = openssh
            .locate_saved_machine(saved, alias, LOOKUP_LIMIT)
            .map_err(|failure| match failure {
                NotLocated::Route(_) => Unreached::Route,
                NotLocated::Untrusted { why, .. } => why.into(),
            })?;
        #[cfg(windows)]
        configs.still()?;
        #[cfg(windows)]
        let mut located = located;
        if located.destination.refusal().is_some() {
            return Err(Unreached::refused_route(located.destination.proxy()));
        }
        #[cfg(windows)]
        let theirs = {
            let host = &mut located.known_host;
            // Not held yet: Dure may replace its own file below.
            TrustedFiles::of(&host.accepted_in_dure)?;
            let lists = host.user_files.iter().chain(&host.global_files);
            let theirs = TrustedFiles::of(lists.chain(&host.revoked_keys))?;
            theirs.leave_out_missing(&mut host.user_files);
            theirs.leave_out_missing(&mut host.global_files);
            theirs
        };
        let jump_host = openssh
            .untrusted_jump_host(&located.destination, LOOKUP_LIMIT)
            .map_err(|_| Unreached::Route)?;
        if let Some(jump_host) = jump_host {
            return Err(jump_host.why.into());
        }
        // Where it can't be taken out, the person's own key still is the only
        // one that counts for this connection.
        if let Err(error) = self.accepted.retire_superseded(&located.known_host) {
            report(HubTrouble::KeptHostKey, error.raw_os_error(), &error);
        }
        #[cfg(windows)]
        let accepted = TrustedFiles::of(&located.known_host.accepted_in_dure)?;
        let keys = located.trusted_keys()?;
        #[cfg(windows)]
        for files in [theirs, accepted] {
            files.still()?;
        }
        if keys
            .iter()
            .all(|key| host_key_algorithms_for(&key.key_type).is_empty())
        {
            return Err(Unreached::RsaHostKey);
        }
        let host_key = HostKeyPolicy::pinned(keys.iter().map(|key| key.fingerprint.clone()))
            .of_types(keys.iter().map(|key| key.key_type.clone()));
        let authentication = self.key_file(address, named)?;
        let mut config =
            SshExecConfig::new(endpoint, address.user.clone(), authentication, host_key);
        config.route =
            SshRoute::for_config_alias(alias, reached, &openssh).map_err(|_| Unreached::Route)?;
        Ok(config)
    }

    /// The key `address` is signed in to with: the file it names, which it must
    /// where the Host was added with one (`named`), or the first usual one.
    fn key_file(&self, address: &BoxAddress, named: bool) -> Result<SshAuthentication, Unreached> {
        let path = match &address.key_path {
            Some(path) => self.expanded(path),
            None if named => return Err(Unreached::NoKeyFile),
            None => USUAL_KEYS
                .iter()
                .map(|name| self.home.join(".ssh").join(name))
                .find(|path| path.is_file())
                .ok_or(Unreached::NoKeyFile)?,
        };
        #[cfg(unix)]
        let pem = std::fs::read_to_string(&path);
        #[cfg(windows)]
        let pem = read_windows_key(&path);
        let openssh_pem = pem.map_err(|_| Unreached::NoKeyFile)?;
        let key = SshAuthentication::PrivateKey {
            openssh_pem,
            passphrase: None,
        };
        if key.needs_passphrase() {
            return Err(Unreached::KeyLocked);
        }
        match key.key_type() {
            None => Err(Unreached::KeyUnusable),
            Some(key_type) if host_key_algorithms_for(&key_type).is_empty() => {
                Err(Unreached::RsaLogin)
            }
            Some(_) => Ok(key),
        }
    }

    /// As the app reads a key path a person typed.
    fn expanded(&self, path: &str) -> PathBuf {
        let path = path.trim();
        let in_home = path
            .strip_prefix("~/")
            .or_else(|| path.strip_prefix("$HOME/"));
        match in_home {
            Some(rest) => self.home.join(rest),
            None => Path::new(path).to_path_buf(),
        }
    }
}

fn config_path(home: &Path) -> PathBuf {
    home.join(".ssh").join("config")
}

/// The private key is read through the checked handle. Never take ownership
/// of a person's SSH files, even when an administrator created them.
#[cfg(any(windows, test))]
fn read_windows_key(path: &Path) -> std::io::Result<String> {
    // OpenSSH's SSH_KEY_MAX_SIZE, before allocating space for the file.
    const MAX_KEY_BYTES: u64 = 1024 * 1024;
    let bytes = dure_private_files::read_owned_file(path, MAX_KEY_BYTES)?;
    String::from_utf8(bytes).map_err(|_| std::io::ErrorKind::InvalidData.into())
}

/// The files a lookup goes by, as they were checked.
#[cfg(any(windows, test))]
struct TrustedFiles {
    /// Open, so that nobody puts another file in their place meanwhile.
    held: Vec<std::fs::File>,
    missing: Vec<PathBuf>,
}

#[cfg(any(windows, test))]
impl TrustedFiles {
    fn of<'a>(paths: impl IntoIterator<Item = &'a PathBuf>) -> Result<Self, Unreached> {
        let (mut held, mut missing) = (Vec::new(), Vec::new());
        for path in paths {
            match trust_file(path)? {
                Some(file) => held.push(file),
                None => missing.push(path.clone()),
            }
        }
        Ok(Self { held, missing })
    }

    /// No key is taken from a list that wasn't there to be checked.
    fn leave_out_missing(&self, lists: &mut Vec<PathBuf>) {
        lists.retain(|list| !self.missing.contains(list));
    }

    /// Once the lookup is over: a file that came meanwhile has to be one to
    /// rely on too.
    fn still(self) -> Result<(), Unreached> {
        Self::of(&self.missing)?;
        drop(self.held);
        Ok(())
    }
}

/// Config and public keys may be readable, but nobody else may write them.
/// While it is open, nobody can move it or put another in its place; who may
/// write it, as the person's own `ssh`, still can.
#[cfg(any(windows, test))]
fn trust_file(path: &Path) -> Result<Option<std::fs::File>, Unreached> {
    use dure_private_files::{Entry, open_without_following};
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_WRITE: u32 = 2;
        options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    let file = match open_without_following(path, &mut options) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Unreached::UnsafeFiles),
    };
    let entry = Entry::of(&file).map_err(|_| Unreached::UnsafeFiles)?;
    if !entry.metadata().is_file()
        || !(entry.is_this_accounts() || entry.is_the_systems())
        || entry.others_may_write()
    {
        return Err(Unreached::UnsafeFiles);
    }
    Ok(Some(file))
}

/// The boxes this hub reaches itself.
pub struct OwnBoxes {
    known: Arc<dyn KnownBoxes>,
    ssh: PersonsSsh,
    reach: Arc<OwnReach>,
}

impl OwnBoxes {
    #[must_use]
    pub fn new(known: Arc<dyn KnownBoxes>, ssh: PersonsSsh, reach: Arc<OwnReach>) -> Self {
        Self { known, ssh, reach }
    }

    /// How to open `host`, for as long as `asked` says that somebody may have it.
    /// That is asked again right before the login, with whether the box still is
    /// where it was and the hub still reaches any.
    fn config(
        &self,
        host: &RemoteHost,
        asked: Option<&PhonePermission>,
    ) -> Result<SshExecConfig, Unreached> {
        let reaching = self.reach.goes_on();
        let access = self.known.access(&host.id).ok_or(Unreached::NotTold)?;
        let mut config = match &access.login {
            BoxLogin::Key(address) => self.ssh.config(address, true),
            BoxLogin::Auto(address) => self.ssh.config(address, false),
            BoxLogin::Password => Err(Unreached::Password),
        }?
        // Everything the hub opens here is for a phone, and says so: there, as
        // on this computer, the phone starts, ends and types into nothing by
        // request.
        .opened_for(GatewayLogin::Phone);
        let (known, id, asked) = (Arc::clone(&self.known), host.id.clone(), asked.cloned());
        let still = move || {
            asked.as_ref().is_none_or(PhonePermission::holds)
                && reaching()
                && known.access(&id).as_ref() == Some(&access)
        };
        // Looking it up takes a moment, in which the last phone may have left or
        // the box moved.
        if !still() {
            return Err(Unreached::NotTold);
        }
        config.still_wanted = StillWanted::new(still);
        Ok(config)
    }

    /// How to open `host`'s gateway for a phone, watching or, if `writable`,
    /// typing.
    fn gateway_config(
        &self,
        host: &RemoteHost,
        writable: bool,
        asked: &PhonePermission,
    ) -> Result<SshExecConfig, Unreached> {
        let config = self.config(host, Some(asked))?;
        Ok(if writable {
            config.with_controller_gateway()
        } else {
            config
        })
    }

    fn open(
        &self,
        host: &RemoteHost,
        writable: bool,
        asked: &PhonePermission,
    ) -> Result<RemoteGateway, Unreached> {
        // No longer than the phone waits for it.
        let until = Instant::now() + ROUND_TRIP_DEADLINE;
        let config = self.gateway_config(host, writable, asked)?;
        RemoteGateway::open_ssh(config, |config| {
            SshExecDialer::open_halves_before(config, until)
        })
    }
}

impl RemoteGateway {
    /// Both the desktop and the hub open one SSH channel. Only the desktop
    /// can try a password or automatic login. A failure to reach the server
    /// says nothing about those credentials.
    pub fn open_ssh(
        config: SshExecConfig,
        dial: impl FnOnce(SshExecConfig) -> Result<SshTransportHalves, SshTransportError>,
    ) -> Result<Self, Unreached> {
        let accepted = config.host_key.accepted().clone();
        let refused = match &config.authentication {
            SshAuthentication::Password(_) => Unreached::Password,
            SshAuthentication::Automatic { keys, .. } if keys.is_empty() => Unreached::NoKeyFile,
            _ => Unreached::LoginRefused,
        };
        let locked = config.authentication.needs_passphrase();
        let ssh = dial(config).map_err(|error| match error {
            SshTransportError::Authentication { .. } => refused,
            SshTransportError::PrivateKey { .. } if locked => Unreached::KeyLocked,
            _ => Unreached::failed(error.code(), accepted.fingerprint().is_some()),
        })?;
        Ok(Self {
            reader: Box::new(ssh.reader),
            writer: Box::new(ssh.writer),
            interrupt: ssh.interrupt,
        })
    }
}

impl RemoteBoxes for OwnBoxes {
    fn catalog(&self, host: &RemoteHost, within: Duration) -> Result<ListedBox, String> {
        let until = Instant::now() + within;
        let config = self.config(host, None).map_err(|why| why.to_string())?;
        let accepted = config.host_key.accepted().clone();
        let left = until.saturating_duration_since(Instant::now());
        let sessions = list_sessions_with_facts_over_ssh(config, left).map_err(|error| {
            Unreached::failed(error.code(), accepted.fingerprint().is_some()).to_string()
        })?;
        Ok(ListedBox::from(
            sessions
                .iter()
                .map(|session| remote_entry_from(session, &host.id, &host.name))
                .collect::<Vec<_>>(),
        ))
    }

    fn gateway(
        &self,
        host: &RemoteHost,
        writable: bool,
        asked: &PhonePermission,
    ) -> Result<RemoteGateway, crate::host::GatewayError> {
        self.open(host, writable, asked)
            .inspect_err(|why| {
                other_host_not_opened(asked, Some(why.code()), why);
            })
            .map_err(Into::into)
    }
}

/// What the hub has under way with its boxes by itself, to end at once.
///
/// Stopping the relay link waits for the threads that serve phones, and those may
/// be waiting for a box that is asleep, or for a terminal whose link died. A
/// backend that is replaced has seconds to let go.
#[derive(Default)]
pub struct OwnReach(Mutex<Reach>);

#[derive(Default)]
struct Reach {
    held: usize,
    closed: bool,
    /// Counts the times everything was ended.
    times: u64,
    /// Ends one wait or one open terminal each.
    ends: HashMap<u64, Box<dyn Fn() + Send>>,
    named: u64,
}

/// While it lives, nothing is reached ([`OwnReach::hold`]).
pub struct HeldReach(Arc<OwnReach>);

impl Drop for HeldReach {
    fn drop(&mut self) {
        self.0.state().held -= 1;
    }
}

/// One entry of [`Reach::ends`], there until this is dropped.
pub struct UnderWay {
    reach: Arc<OwnReach>,
    name: u64,
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        let end = self.reach.state().ends.remove(&self.name);
        drop(end);
    }
}

/// An open terminal's interrupt, which the hub may use too.
struct SharedInterrupt {
    gateway: Arc<dyn TransportInterrupt>,
    _under_way: UnderWay,
}

impl TransportInterrupt for SharedInterrupt {
    fn interrupt(&self) {
        self.gateway.interrupt();
    }
}

impl OwnReach {
    fn state(&self) -> MutexGuard<'_, Reach> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// End everything under way, and refuse anything new until the guard is
    /// dropped.
    #[must_use]
    pub fn hold(self: &Arc<Self>) -> HeldReach {
        self.state().held += 1;
        self.end_all();
        HeldReach(Arc::clone(self))
    }

    /// [`Self::hold`], for good.
    pub fn close(&self) {
        self.state().closed = true;
        self.end_all();
    }

    /// End everything under way now, as the last phone leaves: no login of the
    /// person's stays open on a server for nobody. What is asked for afterwards is
    /// reached again.
    pub fn leave(&self) {
        self.end_all();
    }

    fn end_all(&self) {
        // Not under the lock: what ends leaves the list itself.
        let ends = {
            let mut state = self.state();
            state.times += 1;
            std::mem::take(&mut state.ends)
        };
        for end in ends.values() {
            end();
        }
        end_connections();
    }

    /// Whether the hub still reaches what it begins to reach now: until everything
    /// is ended.
    fn goes_on(self: &Arc<Self>) -> impl Fn() -> bool + Send + Sync + 'static {
        let (reach, times) = (Arc::clone(self), self.state().times);
        move || {
            let state = reach.state();
            !state.closed && state.held == 0 && state.times == times
        }
    }

    /// `end` ends something that is under way until what this answers is
    /// dropped. None while nothing may be.
    pub fn begins(self: &Arc<Self>, end: impl Fn() + Send + 'static) -> Option<UnderWay> {
        let mut state = self.state();
        if state.closed || state.held > 0 {
            return None;
        }
        state.named += 1;
        let name = state.named;
        state.ends.insert(name, Box::new(end));
        Some(UnderWay {
            reach: Arc::clone(self),
            name,
        })
    }

    /// What `work` answers, or None once the hub stops first. It then goes on by
    /// itself, within its own limits, and its answer is dropped.
    pub(crate) fn wait_for<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        let (said, answer) = mpsc::channel();
        let stops = said.clone();
        let _under_way = self.begins(move || {
            let _ = stops.send(None);
        })?;
        std::thread::Builder::new()
            .name("hub-own-box".to_string())
            .spawn(move || {
                let _ = said.send(Some(work()));
            })
            .ok()?;
        answer.recv().ok().flatten()
    }

    /// `gateway`, which the hub ends when it stops. None where it stopped already.
    pub(crate) fn opened(self: &Arc<Self>, gateway: RemoteGateway) -> Option<RemoteGateway> {
        let ends = Arc::clone(&gateway.interrupt);
        let Some(under_way) = self.begins(move || ends.interrupt()) else {
            gateway.interrupt.interrupt();
            return None;
        };
        Some(RemoteGateway {
            reader: gateway.reader,
            writer: gateway.writer,
            interrupt: Arc::new(SharedInterrupt {
                gateway: gateway.interrupt,
                _under_way: under_way,
            }),
        })
    }
}

#[cfg(test)]
#[path = "own_boxes_tests.rs"]
mod tests;
