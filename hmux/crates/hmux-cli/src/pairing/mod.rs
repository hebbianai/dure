//! `hmux pair` — the laptop half of phone pairing.
//!
//! # What this is for
//!
//! Agents die when the laptop closes. The point of pairing is that the laptop
//! is in the path exactly once — while the owner is standing at the desk with
//! the phone — and never again:
//!
//! ```text
//! [once, at the desk]   phone --QR--> laptop
//!                       laptop appends the phone's PUBLIC key to
//!                       authorized_keys on each selected server,
//!                       forced-command and restricted, then hands
//!                       the phone the inventory
//! [forever after]       phone --ssh--> server A    (laptop: off)
//!                       phone --ssh--> server B
//! ```
//!
//! Nothing here installs a relay, a broker, or a rendezvous service. If a
//! design leaves the laptop on the steady-state path it is the wrong design;
//! the only artefact this leaves behind is a line in each server's
//! `authorized_keys` and a local record of which device it belongs to.
//!
//! The project owner authorised this explicitly, by name, after being shown
//! what it means: the laptop may append the paired phone's public key to
//! `authorized_keys` on the SSH hosts the desktop app has configured, as a
//! forced command. That is the mechanism that makes "the laptop can be closed"
//! possible at all.
//!
//! The desktop names the hosts the person left ticked, by inventory ID. A
//! caller that omits the selection pairs with every configured SSH host.
//!
//! # The three secrets, kept apart
//!
//! 1. **The phone's public key.** Distributed. Its private half never leaves
//!    the phone; a request carrying private key material is refused outright
//!    ([`entry::refuse_private_key_material`]).
//! 2. **The Host's `capability_token`.** Never appears in this module, and must
//!    never reach the phone. It is read locally by `hmux mobile-gateway` on the
//!    session-owning box and never crosses a network — which is precisely why
//!    the forced command runs a first-class client there rather than a pump.
//! 3. **The pairing token.** Single-use, short-lived, carried in the QR, and
//!    never transmitted: possession is proven by HMAC ([`token`]).
//!
//! # Order of operations, and why
//!
//! Private-key refusal → parse → token proof → *persist the revocation record*
//! → install. The token is proven before anything is installed anywhere, and
//! the record of what is about to be written is durable before the first
//! destructive edit, so a crash mid-fleet leaves every possibly-touched server
//! nameable by `hmux pair revoke` rather than holding an unrevocable key.

mod access;
pub(crate) mod authorized_keys;
mod connection;
pub(crate) mod devices;
pub(crate) mod entry;
pub(crate) mod host_key;
pub(crate) mod installer;
pub(crate) mod inventory;
// The no-network variant. Its own module because it shares the installer and
// the registry with `start` but none of its listener.
pub(crate) mod offline;
pub(crate) mod qr;
pub(crate) mod system_ssh;
pub(crate) mod token;

use crate::CliError;
use base64::Engine as _;
use clap::Subcommand;
use devices::{DeviceRegistry, DeviceRegistryLease, PairedDevice, PairedHostRecord};
use entry::PhonePublicKey;
use hmux_client::online_pairing::{
    HostAnswer, MAX_REQUEST_BYTES, MIN_NONCE_BYTES, PAIRING_DEADLINE_ELAPSED,
    PAIRING_EXCHANGE_BUDGET, PAIRING_PROTOCOL_VERSION, PairedAnswer, PairingRequest,
    PairingResponse, RequestTranscript, ResponseTranscriptV1, ResponseTranscriptV2,
    pairing_time_remaining,
};
use installer::{ApplyRequest, AuthorizedKeyInstaller, SshExecInstaller};
use inventory::{HostTarget, InventoryHost, SshInvocation};
use std::error::Error;
use std::io::Read as _;
use std::net::{IpAddr, SocketAddr, TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use token::{PairingSession, PairingToken, RedeemRefusal};

const REMOVAL_WAIT: Duration = Duration::from_secs(5);

pub(crate) type CommandResult = Result<(), Box<dyn Error>>;

#[derive(Debug, Subcommand)]
pub(crate) enum PairCommand {
    /// Show a pairing QR and accept one proven request.
    Start(PairStartArgs),

    /// Record one Ed25519 public key from stdin without installing it.
    Record(PairRecordArgs),

    /// List paired devices and where their keys were installed.
    List(PairListArgs),

    /// Show direct SSH access for paired phones from the local registry.
    Access(access::ListArgs),

    /// Add or remove a paired phone's key on one SSH server.
    SetAccess(access::ChangeArgs),

    /// Pair with no network between the phone and this laptop.
    ///
    /// `start` needs one round trip: the phone dials this laptop to prove a
    /// token. That works on one wifi and nowhere else. This generates the key
    /// pair here, installs the public half itself, and seals the private half
    /// into the QR under a short code printed beside it.
    Offline(offline::PairOfflineArgs),

    /// Remove one paired device's key from every host it reached.
    Revoke(PairRevokeArgs),

    /// Apply one pairing entry to this account's authorized_keys.
    ///
    /// The far side of the laptop's ssh hop, and hidden because it is not an
    /// operator-facing command: the laptop pipes it a request over ssh so the
    /// append rules have one implementation instead of a Rust one and a shell
    /// one. Runs as the invoking account and refuses anything that is not a
    /// restricted forced-command entry.
    #[command(name = "apply-authorized-key", hide = true)]
    ApplyAuthorizedKey,

    /// Remove one pairing entry from this account's authorized_keys.
    #[command(name = "remove-authorized-key", hide = true)]
    RemoveAuthorizedKey,
}

/// Pairing distributes keys and never reads a session manifest, so it runs on
/// a machine that has never run a session — including the freshly provisioned
/// server that receives `apply-authorized-key` over ssh.
pub(crate) fn execute(command: PairCommand, json: bool) -> CommandResult {
    match command {
        PairCommand::Start(args) => start(args, json),
        PairCommand::Record(args) => record(args),
        PairCommand::Offline(args) => offline::run(args, json),
        PairCommand::List(args) => list(&args, json),
        PairCommand::Access(args) => access::list(args),
        PairCommand::SetAccess(args) => access::change(args),
        PairCommand::Revoke(args) => revoke(args, json),
        PairCommand::ApplyAuthorizedKey => apply_authorized_key_stdio(false),
        PairCommand::RemoveAuthorizedKey => apply_authorized_key_stdio(true),
    }
}

/// How long an unattended listening socket may block a connected phone.
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(5);
/// How often the accept loop wakes to re-check the expiry.
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(50);
/// A local sshd should offer its host key well before this expires.
const HOST_KEY_OBSERVATION_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, clap::Args)]
pub(crate) struct PairStartArgs {
    /// LAN address to advertise. Defaults to this machine's routable address.
    #[arg(long, value_name = "ADDRESS")]
    pub(crate) address: Option<String>,

    /// Port to listen on. 0 asks the OS for a free one.
    #[arg(long, default_value_t = 0)]
    pub(crate) port: u16,

    /// How long the QR stays valid.
    #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u64).range(15..=600))]
    pub(crate) ttl_seconds: u64,

    /// Expected SSH host key; supplies legacy QR metadata with --remote-only.
    #[arg(long, value_name = "PATH")]
    pub(crate) host_key: Option<PathBuf>,

    /// The port this laptop's own sshd listens on.
    ///
    /// Reported to the phone as this laptop's coordinates. A wrong value here
    /// is a server the phone believes it can reach and cannot, which is the
    /// same class of lie as omitting a failed host.
    #[arg(long, default_value_t = 22)]
    pub(crate) laptop_ssh_port: u16,

    #[command(flatten)]
    rights: PairingRights,

    /// File this pairing under an identity the caller already minted.
    ///
    /// A hand-run `hmux pair` answers to nobody and mints a fresh uuid. The
    /// desktop app does not: the same click that shows the QR also registers
    /// the phone with this laptop's hub, and that registration has an id of its
    /// own. With two ids for one act of pairing, removing the device in the app
    /// drops the hub token and leaves the forced-command key installed on every
    /// server — permanently, because nothing left on the laptop names it. One
    /// id for one phone is what makes a single Remove revoke both.
    #[arg(long, value_name = "ID")]
    pub(crate) device_id: Option<String>,

    /// The hmux to invoke on each remote server.
    #[arg(long, value_name = "COMMAND", default_value = installer::DEFAULT_REMOTE_HMUX)]
    pub(crate) remote_hmux: String,

    #[command(flatten)]
    pub(crate) inventory: inventory::PairingInventory,

    /// Pair only configured remote hosts; the caller provides local access separately.
    #[arg(long)]
    pub(crate) remote_only: bool,

    /// Also print the QR payload as text.
    ///
    /// Off by default: the payload carries the pairing token, and a token in
    /// stdout is a token in a scrollback buffer, a pipe, and whatever log
    /// captured it. On screen inside a QR it is gone when the terminal clears.
    #[arg(long)]
    pub(crate) print_payload: bool,
}

#[derive(Debug, clap::Args)]
pub(crate) struct PairRecordArgs {
    #[arg(long, value_name = "ID")]
    device_id: String,

    #[arg(long, value_name = "NAME", default_value = "phone")]
    device_name: String,

    /// Move a different invitation key to this unused ID for later revocation.
    #[arg(long, value_name = "ID")]
    set_aside: Option<String>,

    #[command(flatten)]
    rights: PairingRights,
}

#[derive(Debug, clap::Args)]
struct PairingRights {
    /// Forced command written into every authorized_keys entry.
    #[arg(long, value_name = "COMMAND", default_value = entry::DEFAULT_FORCED_COMMAND)]
    forced_command: String,

    /// Let the paired phone type, not only watch — and start sessions.
    ///
    /// Carries `--allow-create` with it (owner, 2026-09-04): a phone that may
    /// type is a phone that drives that box, and one that may type but not
    /// start still cannot begin anything while the laptop sleeps. The narrow
    /// middle is still reachable through `--forced-command`.
    ///
    /// Off by default, and that default is the interesting part. Observer
    /// authority is recoverable from the desk: whatever the phone does, the
    /// owner still owns the keyboard. Controller authority is a *lease*, and
    /// the Host grants exactly one with no way to take it back — so a phone
    /// holding it is a terminal the owner cannot type into until the phone
    /// gives it up. `mobile-gateway` bounds that by releasing the lease after
    /// the relayed client goes silent, which turns "until the phone gives it
    /// up" into a known number of minutes rather than a promise about iOS.
    ///
    /// Refuses to combine with `--forced-command`: the writable line is one
    /// exact string that `hmux-client` owns, and hand-writing a near-miss is
    /// the drift `gateway_invocation` exists to prevent.
    ///
    /// What enforces this ceiling is sshd, not us: the pinned line wins because
    /// sshd discards whatever the client asked to run. On a host that serves
    /// the session itself and never reads `authorized_keys` — Tailscale SSH is
    /// the case this repository has already hit — the client's own string runs
    /// and this flag decides nothing. Narrowing there is an sshd-side job.
    #[arg(long, conflicts_with = "forced_command")]
    writable: bool,

    /// Let the paired phone **start** a session on each server, not only reach
    /// the ones already running.
    ///
    /// Implied by `--writable`, which is the flag to reach for: a phone that
    /// may type is a phone that drives that box, and one that may type but not
    /// start cannot begin anything while the laptop sleeps. On its own this
    /// flag gives a phone that can start a session it may only watch, which is
    /// rarely what anybody wants.
    ///
    /// Off by default for the same reason `--writable` is: starting a process
    /// is a larger authority than reaching one, and a lost phone would carry it
    /// to every server this pairing touched. On is the answer for somebody who
    /// wants to begin work from the phone while the laptop is asleep — the
    /// laptop being awake is an availability property, not a security one.
    ///
    /// One flag for the whole pairing: this run writes the line on every
    /// selected server, so the choice is made once rather than per box. It is
    /// still revocable in one action with `hmux pair revoke`.
    ///
    /// Refuses to combine with `--forced-command` for the same reason
    /// `--writable` does — the line is one exact string `hmux-client` owns.
    #[arg(long, conflicts_with = "forced_command")]
    allow_create: bool,
}

impl PairingRights {
    fn command(&self) -> String {
        pairing_forced_command(self.writable, self.allow_create, &self.forced_command)
    }
}

/// `hmux pair list`.
#[derive(Debug, clap::Args)]
pub(crate) struct PairListArgs {
    /// Leave out the check of each server's recorded key against known_hosts,
    /// which asks OpenSSH about every server.
    #[arg(long)]
    pub(crate) no_key_check: bool,
}

#[derive(Debug, clap::Args)]
pub(crate) struct PairRevokeArgs {
    /// Device id, unique id prefix, or exact device name.
    pub(crate) device: String,

    /// Remove the record even if some hosts could not be reached.
    ///
    /// Off by default: dropping the record while a server still holds the key
    /// turns a recoverable failure into a key nobody can find again.
    #[arg(long)]
    pub(crate) forget_unreachable: bool,

    /// The desktop app's current host inventory.
    ///
    /// Revocation still uses the recorded endpoint and host-key pin. When the
    /// same host row still names that exact endpoint, its current credential
    /// replaces a stale recorded key path.
    #[arg(long, value_name = "PATH")]
    pub(crate) inventory: Option<PathBuf>,

    /// The hmux to invoke on each remote server.
    #[arg(long, value_name = "COMMAND", default_value = installer::DEFAULT_REMOTE_HMUX)]
    pub(crate) remote_hmux: String,
}

fn record(args: PairRecordArgs) -> CommandResult {
    parse_assigned_device_id(&args.device_id)?;
    if let Some(id) = &args.set_aside {
        parse_assigned_device_id(id)
            .map_err(|_| CliError("--set-aside must be a valid device ID".into()))?;
    }
    if args.device_name.len() > MAX_REQUEST_BYTES {
        return Err(CliError("Device name exceeds the pairing request limit".into()).into());
    }
    entry::refuse_private_key_material(args.device_name.as_bytes())
        .map_err(|error| CliError(error.detail().into()))?;

    // One byte beyond the 80-byte key and optional LF detects extra input.
    let mut input = String::new();
    std::io::stdin().take(82).read_to_string(&mut input)?;
    let key =
        PhonePublicKey::parse_record(&input).map_err(|error| CliError(error.detail().into()))?;
    let mut registry = DeviceRegistry::acquire(DeviceRegistry::default_path()?, None)?;
    let device = PairedDevice::new(
        args.device_id,
        args.device_name,
        &key,
        &args.rights.command(),
        SystemTime::now(),
        &[],
    )
    .map_err(|error| CliError(error.detail().into()))?;
    let (outcome, moved) = registry.record(device, args.set_aside)?;
    cli_println!(
        "{}",
        serde_json::json!({"schemaVersion": 1, "outcome": outcome, "setAside": moved})
    )?;
    Ok(())
}

/// Runs a pairing window: render the QR, accept one proven request, stop.
pub(crate) fn start(args: PairStartArgs, json: bool) -> CommandResult {
    // A phone comes to a Windows computer through the relay. Opening a port
    // there would also ask the person about the firewall (#1954).
    if cfg!(windows) {
        return Err(CliError(
            "pairing over this computer's network isn't available on Windows".into(),
        )
        .into());
    }
    let home = dirs::home_dir().ok_or_else(|| {
        CliError("pairing could not resolve this account's home directory".into())
    })?;
    let (_, configured) = args.inventory.load()?;
    let registry_path = DeviceRegistry::default_path()?;
    let assigned_device_id = match args.device_id.as_deref() {
        Some(raw) => {
            let id = parse_assigned_device_id(raw)?;
            // Refused before the QR is drawn, not after the phone arrives: two
            // devices filed under one id make `hmux pair revoke` ambiguous, and
            // by the time the second pairing completes its key is already on
            // every server. The caller can pick another id while nothing has
            // been installed.
            if DeviceRegistry::load(registry_path.clone())?
                .devices()
                .iter()
                .any(|device| device.device_id == id)
            {
                return Err(CliError(format!(
                    "a device is already paired under {id}; revoke it first or pair under \
                     another id"
                ))
                .into());
            }
            Some(id.to_string())
        }
        None => None,
    };

    let listener =
        TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], args.port))).map_err(|error| {
            CliError(format!(
                "pairing could not listen on port {}: {error}",
                args.port
            ))
        })?;
    let port = listener
        .local_addr()
        .map_err(|error| CliError(format!("pairing could not read its own port: {error}")))?
        .port();
    let address = match args.address {
        Some(address) => address,
        None => lan_address().ok_or_else(|| {
            CliError(
                "pairing could not determine this machine's LAN address; pass --address with the \
                 address the phone should reach"
                    .into(),
            )
        })?,
    };
    let fingerprint = if args.remote_only {
        host_key::remote_only_qr_metadata(args.host_key.as_deref()).map_err(CliError)?
    } else {
        host_key::observe_sshd(
            &address,
            args.laptop_ssh_port,
            args.host_key.as_deref(),
            HOST_KEY_OBSERVATION_TIMEOUT,
        )
        .map_err(CliError)?
    };

    let mut hosts = configured;
    if !args.remote_only {
        hosts.insert(
            0,
            inventory::this_laptop(&address, args.laptop_ssh_port, local_user()),
        );
    }

    let now = SystemTime::now();
    let mut session = PairingSession::new(
        PairingToken::generate(),
        now,
        Duration::from_secs(args.ttl_seconds),
    );
    let payload = qr::PairingPayload {
        address: address.clone(),
        port,
        token: session.token().encoded(),
        host_key_algorithm: fingerprint.algorithm.clone(),
        host_key_fingerprint_compact: fingerprint.compact.clone(),
        expires_at_unix_ms: unix_millis(session.expires_at()),
    }
    .encode();

    cli_println!("{}", qr::render(&payload).map_err(CliError)?)?;
    cli_println!(
        "Scan this QR with your phone — valid once, for {} seconds.\n\
         Address: {address}:{port}\n\
         Host key: {} {}\n\
         Servers: {}",
        args.ttl_seconds,
        fingerprint.algorithm,
        fingerprint.display,
        hosts.len()
    )?;
    if args.print_payload {
        cli_println!("payload: {payload}")?;
    }
    crate::output::flush()?;

    let this_laptop_pin = (!args.remote_only).then_some(fingerprint.display);
    let installer = SshExecInstaller::new(home, args.remote_hmux, this_laptop_pin);

    let forced_command = args.rights.command();
    let terms = PairingTerms {
        forced_command: &forced_command,
        device_id: assigned_device_id.as_deref(),
    };

    match serve(
        &listener,
        &mut session,
        &hosts,
        terms,
        &installer,
        &registry_path,
    )? {
        Some(answer) => {
            report_answer(&answer, json)?;
            Ok(())
        }
        None => Err(CliError(
            "pairing window closed with no device paired — the QR expired or was refused too many \
             times; run `hmux pair start` again"
                .into(),
        )
        .into()),
    }
}

/// What one pairing writes, and whose name it writes it under.
///
/// The two travel together because they end up in the same string: the forced
/// command is what sshd runs, and the device id is the comment that says whose
/// key it is. Passing them as one value keeps the accept path from growing a
/// parameter per policy question.
#[derive(Clone, Copy)]
pub(crate) struct PairingTerms<'a> {
    pub(crate) forced_command: &'a str,
    /// An identity minted elsewhere, already parsed by
    /// [`parse_assigned_device_id`]. `None` mints a fresh uuid — the hand-run
    /// case, where nothing else in the system needs to name this pairing.
    pub(crate) device_id: Option<&'a str>,
}

/// Accepts connections until one redeems the token, then returns.
///
/// A refused request does not close the window: a stranger who sends one junk
/// packet must not be able to deny the owner the QR they are looking at. A
/// *successful* one closes it immediately — that is the single-use property,
/// and it is observable from outside as the port ceasing to accept.
fn serve<I: AuthorizedKeyInstaller>(
    listener: &TcpListener,
    session: &mut PairingSession,
    hosts: &[InventoryHost],
    terms: PairingTerms<'_>,
    installer: &I,
    registry_path: &Path,
) -> Result<Option<PairedAnswer>, CliError> {
    listener
        .set_nonblocking(true)
        .map_err(|error| CliError(format!("pairing could not configure its socket: {error}")))?;
    loop {
        let now = SystemTime::now();
        if now >= session.expires_at() || session.is_spent() {
            return Ok(None);
        }
        match listener.accept() {
            Ok((stream, peer)) => {
                match connection::handle_connection(
                    stream,
                    session,
                    hosts,
                    terms,
                    installer,
                    registry_path,
                    &(Instant::now() + PAIRING_EXCHANGE_BUDGET),
                ) {
                    Ok(Some(answer)) => return Ok(Some(answer)),
                    Ok(None) => {}
                    Err(error) => {
                        // Named on stderr rather than swallowed: the owner is
                        // watching this screen, and "someone on the network
                        // tried and was refused" is information they want.
                        eprintln!("hmux pair: refused a request from {peer}: {error}");
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(ACCEPT_POLL_INTERVAL);
            }
            Err(error) => {
                return Err(CliError(format!(
                    "pairing could not accept a connection: {error}"
                )));
            }
        }
    }
}

/// The whole decision, isolated from sockets so it can be driven directly.
#[cfg(test)]
pub(crate) fn handle_request<I: AuthorizedKeyInstaller>(
    session: &mut PairingSession,
    hosts: &[InventoryHost],
    terms: PairingTerms<'_>,
    installer: &I,
    registry: &mut DeviceRegistryLease,
    raw: &[u8],
    now: SystemTime,
) -> PairingResponse {
    let deadline = Instant::now() + PAIRING_EXCHANGE_BUDGET;
    match verify_request(session, raw, now, &deadline) {
        Ok(verified) => {
            complete_after_lease(session, hosts, terms, installer, registry, verified, now)
        }
        Err(response) => response,
    }
}

/// The exchange shares one absolute deadline across the lease and every host.
/// Read it again at each guard, including after recording the endpoint identity.
pub(crate) trait PairingDeadline {
    fn instant(&self) -> Instant;

    fn remaining(&self) -> Result<Duration, &'static str> {
        pairing_time_remaining(self.instant())
    }
}

impl PairingDeadline for Instant {
    fn instant(&self) -> Instant {
        *self
    }
}

struct VerifiedPairingRequest<'a> {
    device_name: String,
    nonce: Vec<u8>,
    key: PhonePublicKey,
    accepted_at: SystemTime,
    deadline: &'a dyn PairingDeadline,
}

fn verify_request<'a>(
    session: &mut PairingSession,
    raw: &[u8],
    now: SystemTime,
    deadline: &'a dyn PairingDeadline,
) -> Result<VerifiedPairingRequest<'a>, PairingResponse> {
    // First, before any parsing: a private key must not reach a parser, a log
    // line, or the device registry, no matter which field it arrived in.
    if let Err(refusal) = entry::refuse_private_key_material(raw) {
        return Err(PairingResponse::refused(refusal.reason(), refusal.detail()));
    }
    let request: PairingRequest = match serde_json::from_slice(raw) {
        Ok(request) => request,
        Err(error) => {
            return Err(PairingResponse::refused(
                "malformed_request",
                format!("could not parse the pairing request: {error}"),
            ));
        }
    };
    if request.version != PAIRING_PROTOCOL_VERSION {
        return Err(PairingResponse::refused(
            "unsupported_protocol_version",
            format!("this hmux speaks pairing version {PAIRING_PROTOCOL_VERSION}"),
        ));
    }
    let nonce = match base64::engine::general_purpose::STANDARD.decode(&request.nonce) {
        Ok(nonce) if nonce.len() >= MIN_NONCE_BYTES => nonce,
        Ok(_) => {
            return Err(PairingResponse::refused(
                "malformed_request",
                format!("the nonce must be at least {MIN_NONCE_BYTES} bytes"),
            ));
        }
        Err(error) => {
            return Err(PairingResponse::refused(
                "malformed_request",
                format!("the nonce was not base64: {error}"),
            ));
        }
    };
    let proof = match base64::engine::general_purpose::STANDARD.decode(&request.proof) {
        Ok(proof) => proof,
        Err(error) => {
            return Err(PairingResponse::refused(
                "malformed_request",
                format!("the proof was not base64: {error}"),
            ));
        }
    };
    let key = match PhonePublicKey::parse(&request.public_key) {
        Ok(key) => key,
        Err(refusal) => {
            return Err(PairingResponse::refused(refusal.reason(), refusal.detail()));
        }
    };

    // Nothing above this line touched a server. Nothing below it happens
    // without a proof of the token.
    let transcript = RequestTranscript::new(
        request.version,
        &request.device_name,
        &request.public_key,
        &nonce,
    );
    if let Err(refusal) = session.redeem(&transcript, &proof, now) {
        return Err(PairingResponse::refused(
            refusal.reason(),
            redeem_detail(&refusal),
        ));
    }

    Ok(VerifiedPairingRequest {
        device_name: request.device_name,
        nonce,
        key,
        accepted_at: now,
        deadline,
    })
}

fn complete_after_lease<I: AuthorizedKeyInstaller>(
    session: &PairingSession,
    hosts: &[InventoryHost],
    terms: PairingTerms<'_>,
    installer: &I,
    registry: &mut DeviceRegistryLease,
    verified: VerifiedPairingRequest<'_>,
    now: SystemTime,
) -> PairingResponse {
    if now >= session.expires_at() {
        return PairingResponse::refused(
            "pairing_token_expired",
            "this pairing QR expired while waiting to begin; show a new one",
        );
    }
    if verified.deadline.remaining().is_err() {
        return PairingResponse::refused(
            PAIRING_DEADLINE_ELAPSED,
            "the pairing exchange expired before installation; nothing was installed",
        );
    }
    complete_pairing(session, hosts, terms, installer, registry, verified)
}

fn complete_pairing<I: AuthorizedKeyInstaller>(
    session: &PairingSession,
    hosts: &[InventoryHost],
    terms: PairingTerms<'_>,
    installer: &I,
    registry: &mut DeviceRegistryLease,
    verified: VerifiedPairingRequest<'_>,
) -> PairingResponse {
    let VerifiedPairingRequest {
        device_name,
        nonce,
        key,
        accepted_at,
        deadline,
    } = verified;

    // The caller's id when there is one: the desktop app has already minted an
    // identity for this phone and must be able to revoke this key by it.
    let device_id = terms
        .device_id
        .map_or_else(|| uuid::Uuid::new_v4().to_string(), str::to_string);
    // Under the lease, because this is the check that has to be true. `persist`
    // replaces a record with the same id, so a collision would drop the exact
    // `authorized_keys` line of the key already installed on the fleet — the
    // unrevocable key this whole ordering exists to prevent. `start` refuses an
    // assigned id it can already see, but that read happens before the QR and
    // another pairing can file the id while the phone is still walking over.
    if terms.device_id.is_some()
        && registry
            .devices()
            .iter()
            .any(|existing| existing.device_id == device_id)
    {
        return PairingResponse::refused(
            "pairing_identity_taken",
            "a device is already paired under this id; pairing over it would forget the key \
             already installed",
        );
    }
    let mut device = match PairedDevice::new(
        device_id.clone(),
        device_name,
        &key,
        terms.forced_command,
        accepted_at,
        hosts,
    ) {
        Ok(built) => built,
        Err(refusal) => {
            return PairingResponse::refused(refusal.reason(), refusal.detail());
        }
    };

    // The revocation record is durable *before* the first destructive edit.
    // If this process dies partway through the fleet, every server that might
    // now hold the key is already named, so `hmux pair revoke` can reach it.
    // Installing first and recording second would produce exactly the
    // unrevocable key this feature exists to avoid.
    if let Err(error) = registry.persist(&device) {
        return registry_unwritable_response(&error);
    }

    let mut answers = Vec::with_capacity(hosts.len());
    for (index, host) in hosts.iter().enumerate() {
        let outcome = install_host(
            registry,
            &mut device,
            index,
            host,
            installer,
            Some(deadline),
        );
        let (installed, failure) = match outcome {
            HostInstallResult::Installed => (
                true,
                device.hosts[index]
                    .failure
                    .as_ref()
                    .map(|_| "unmanaged".to_string()),
            ),
            HostInstallResult::Failed(error) => (false, Some(error)),
        };
        // The phone pins only a server its key was installed on. The record
        // keeps the pin checked before the key was written, for revoking.
        let fingerprint = installed
            .then(|| device.hosts[index].host_key_fingerprint.clone())
            .flatten();
        answers.push(HostAnswer {
            id: host.id.clone(),
            name: host.name.clone(),
            host: host.host.clone(),
            port: host.port,
            user: host.user.clone(),
            installed,
            failure,
            host_key_fingerprint: fingerprint,
        });
    }

    if deadline.remaining().is_err() {
        return PairingResponse::refused(
            PAIRING_DEADLINE_ELAPSED,
            format!(
                "pairing timed out; partial installations remain recorded under {device_id}; \
                 inspect them with `hmux pair list` or remove them with `hmux pair revoke {device_id}`"
            ),
        );
    }
    let response_transcript_v1 = ResponseTranscriptV1::new(&nonce, &device_id, &answers);
    let response_transcript_v2 =
        ResponseTranscriptV2::new(PAIRING_PROTOCOL_VERSION, &nonce, &device_id, &answers);
    let answer = PairedAnswer {
        version: PAIRING_PROTOCOL_VERSION,
        device_id,
        proof: base64::engine::general_purpose::STANDARD
            .encode(session.token().response_proof_v1(&response_transcript_v1)),
        proof_v2: Some(
            base64::engine::general_purpose::STANDARD
                .encode(session.token().response_proof_v2(&response_transcript_v2)),
        ),
        hosts: answers,
    };
    PairingResponse::Paired(answer)
}

fn registry_unwritable_response(error: &CliError) -> PairingResponse {
    PairingResponse::refused(
        "revocation_record_unwritable",
        format!(
            "nothing was installed: pairing refuses to distribute a key it could not record for \
             revocation ({})",
            error.0
        ),
    )
}

enum HostInstallResult {
    Installed,
    Failed(String),
}

fn install_host<I: AuthorizedKeyInstaller>(
    registry: &mut DeviceRegistryLease,
    device: &mut PairedDevice,
    host_index: usize,
    host: &InventoryHost,
    installer: &I,
    deadline: Option<&dyn PairingDeadline>,
) -> HostInstallResult {
    let entry = &device.authorized_keys_entry;
    let request = ApplyRequest::pairing(entry, registry.recorded_options(entry));
    let mut record_identity = |fingerprint: &str| {
        device.hosts[host_index].host_key_fingerprint = Some(fingerprint.to_owned());
        registry.persist(device).map_err(|error| {
            format!(
                "refusing to mutate {} because its observed SSH identity could not be recorded: {}",
                host.name, error.0
            )
        })?;
        if let Some(deadline) = deadline {
            deadline.remaining().map_err(str::to_owned)?;
        }
        Ok(())
    };
    let installation = deadline
        .map(PairingDeadline::remaining)
        .transpose()
        .map_err(str::to_owned)
        .and_then(|_| {
            installer.install(
                host,
                &request,
                deadline.map(PairingDeadline::instant),
                &mut record_identity,
            )
        });
    let record = &mut device.hosts[host_index];
    record.installed = installation.is_ok();
    let result = match installation {
        Ok(kind) => {
            record.failure =
                (kind == installer::Installation::Unmanaged).then(|| devices::UNMANAGED.to_owned());
            HostInstallResult::Installed
        }
        Err(error) => {
            record.failure = Some(error.clone());
            HostInstallResult::Failed(error)
        }
    };
    if let Err(error) = registry.persist(device) {
        // The pre-mutation record already contains the endpoint pin and exact
        // key line, so revoke stays possible when this outcome projection lags.
        eprintln!(
            "hmux pair: WARNING — {} finished but its outcome record could not be updated: {}",
            host.name, error.0
        );
    }
    result
}

fn redeem_detail(refusal: &RedeemRefusal) -> &'static str {
    match refusal {
        RedeemRefusal::AlreadyUsed => "this pairing QR was already used; show a new one",
        RedeemRefusal::Expired => "this pairing QR expired; show a new one",
        RedeemRefusal::TooManyAttempts => "too many rejected attempts; show a new QR",
        RedeemRefusal::BadProof => "the request did not prove it holds the pairing token",
    }
}

const NOT_ATTEMPTED: &str = "pairing was interrupted before this host was attempted";

fn pending_record(host: &InventoryHost) -> PairedHostRecord {
    let ssh_config_alias = match &host.target {
        HostTarget::Remote(SshInvocation::ConfigAlias(alias)) => Some(alias.clone()),
        HostTarget::ThisLaptop | HostTarget::Remote(SshInvocation::Explicit) => None,
    };
    PairedHostRecord {
        id: host.id.clone(),
        name: host.name.clone(),
        host: host.host.clone(),
        port: host.port,
        user: host.user.clone(),
        auth: host.auth.clone(),
        key_path: host.key_path.clone(),
        ssh_config_alias,
        host_key_fingerprint: None,
        this_laptop: matches!(&host.target, HostTarget::ThisLaptop),
        installed: false,
        failure: Some(NOT_ATTEMPTED.into()),
    }
}

fn report_answer(answer: &PairedAnswer, json: bool) -> CommandResult {
    if json {
        let encoded =
            serde_json::to_string_pretty(answer).map_err(|error| CliError(error.to_string()))?;
        cli_println!("{encoded}")?;
        return Ok(());
    }
    cli_println!("Paired: {}", answer.device_id)?;
    for host in &answer.hosts {
        match &host.failure {
            None => cli_println!(
                "  Installed  {} ({}@{}:{})",
                host.name,
                host.user,
                host.host,
                host.port
            )?,
            Some(failure) if host.installed && failure == "unmanaged" => cli_println!(
                "  Unmanaged  {} ({}@{}:{}) — a separate entry uses this phone's key",
                host.name,
                host.user,
                host.host,
                host.port
            )?,
            Some(failure) => cli_println!(
                "  FAILED     {} ({}@{}:{}) — {failure}",
                host.name,
                host.user,
                host.host,
                host.port
            )?,
        }
    }
    let failed = answer.hosts.iter().filter(|host| !host.installed).count();
    if failed > 0 {
        cli_println!(
            "{failed} server(s) did not receive the key. Check the names above and pair again once they are reachable."
        )?;
    }
    Ok(())
}

/// Lists paired devices and where their keys were installed, and says where
/// a server's recorded key is not one known_hosts holds for it now.
pub(crate) fn list(args: &PairListArgs, json: bool) -> CommandResult {
    let registry = DeviceRegistry::load(DeviceRegistry::default_path()?)?;
    // Listing reads no file of this account's own through the installer.
    let installer = SshExecInstaller::new(
        dirs::home_dir().unwrap_or_default(),
        installer::DEFAULT_REMOTE_HMUX.into(),
        None,
    );
    // Why a server's recorded key cannot be checked now, for each one that
    // may hold the device's key.
    let unchecked = |device: &PairedDevice, host: &PairedHostRecord| {
        (!args.no_key_check && !host.this_laptop && device.may_hold_key(host))
            .then(|| {
                installer
                    .recorded_key(
                        &revocation_host(host, None),
                        host.host_key_fingerprint.as_deref(),
                    )
                    .err()
                    .map(|unchecked| unchecked.reason)
            })
            .flatten()
    };
    if json {
        let mut devices = serde_json::to_value(registry.devices())
            .map_err(|error| CliError(error.to_string()))?;
        for (device, value) in registry
            .devices()
            .iter()
            .zip(devices.as_array_mut().into_iter().flatten())
        {
            for (host, value) in device
                .hosts
                .iter()
                .zip(value["hosts"].as_array_mut().into_iter().flatten())
            {
                // A prewritten invitation row is not a failed installation.
                // An Off association has neither a failure nor an installation.
                let pending = host.failure.as_deref() == Some(NOT_ATTEMPTED);
                value["pending"] = pending.into();
                value["failed"] = (!host.installed && !pending && host.failure.is_some()).into();
                value["key_unchecked"] =
                    unchecked(device, host).map_or(serde_json::Value::Null, Into::into);
            }
        }
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "schemaVersion": 1,
                "registry": registry.path().display().to_string(),
                "devices": devices,
            }))
            .map_err(|error| CliError(error.to_string()))?
        )?;
        return Ok(());
    }
    if registry.devices().is_empty() {
        cli_println!("No paired devices ({})", registry.path().display())?;
        return Ok(());
    }
    for device in registry.devices() {
        cli_println!(
            "{}  {}  {}",
            device.device_id,
            device.device_name,
            device.fingerprint
        )?;
        for host in &device.hosts {
            if host.failure.is_none() && !device.may_hold_key(host) {
                continue;
            }
            cli_println!(
                "    {}  {}@{}:{}{}",
                if host.installed {
                    "installed"
                } else {
                    "FAILED   "
                },
                host.user,
                host.host,
                host.port,
                host.failure
                    .as_ref()
                    .map(|failure| format!(" — {failure}"))
                    .unwrap_or_default()
            )?;
            if let Some(reason) = unchecked(device, host) {
                cli_println!(
                    "               {reason}. `hmux pair revoke` says how to remove this key by hand"
                )?;
            }
        }
    }
    Ok(())
}

/// Removes one device's key from every host it was installed on.
pub(crate) fn revoke(args: PairRevokeArgs, json: bool) -> CommandResult {
    let home = dirs::home_dir().ok_or_else(|| {
        CliError("revocation could not resolve this account's home directory".into())
    })?;
    let mut registry = match DeviceRegistry::acquire(
        DeviceRegistry::default_path()?,
        Some(&(Instant::now() + REMOVAL_WAIT)),
    ) {
        Ok(registry) => registry,
        Err(error) if json && error.0 == PAIRING_DEADLINE_ELAPSED => {
            cli_println!(
                "{}",
                serde_json::json!({
                    "schemaVersion": 1,
                    "deviceId": args.device,
                    "registryBusy": true,
                    "hosts": [],
                })
            )?;
            return Err(error.into());
        }
        Err(error) => return Err(error.into()),
    };
    let device = registry.find(&args.device)?.clone();
    let installer = SshExecInstaller::new(home, args.remote_hmux, None);
    let current_hosts = args
        .inventory
        .as_deref()
        .map(inventory::load_configured_hosts)
        .transpose()?;

    let request = ApplyRequest::pairing(
        &device.authorized_keys_entry,
        registry.recorded_options(&device.authorized_keys_entry),
    );
    let mut results = Vec::new();
    let mut unreachable = 0usize;
    for record in &device.hosts {
        // The pin is recorded before anything is sent, so a server that
        // failed without one was never sent the key.
        if !record.this_laptop && !device.may_hold_key(record) {
            results.push((record, false, Ok(None)));
            continue;
        }
        let host = revocation_host(record, current_hosts.as_deref());
        let replacement = registry
            .surviving_pairing(&device, &host, record.host_key_fingerprint.as_deref())
            .map(|other| ApplyRequest {
                version: installer::ACCESS_VERSION,
                entry: other.authorized_keys_entry.clone(),
                replace_only: true,
                recorded_options: registry.recorded_options(&other.authorized_keys_entry),
            });
        // Every recorded host is attempted, including ones whose install
        // failed: "the install failed" and "the install succeeded and the
        // report was lost" are indistinguishable from here, and the cost of a
        // removal that finds nothing is one wasted ssh.
        let shared_pin = device
            .key()
            .filter(|_| replacement.is_some() && !record.this_laptop)
            .and_then(|key| registry.phone_host(key, &host, &[]))
            .filter(|found| found.exact && found.record.installed)
            .and_then(|found| found.record.host_key_fingerprint.clone());
        let pin = shared_pin
            .as_deref()
            .or(record.host_key_fingerprint.as_deref());
        match installer.revoke(&host, &request, pin, replacement.as_ref()) {
            Ok(receipt) => {
                // Only the v2 receipt confirms replacement. The v1 fallback
                // removed the old server's separate per-pairing line.
                let shared = replacement.is_some() && receipt.version == installer::ACCESS_VERSION;
                if shared && let (Some(key), Some(pin)) = (device.key(), shared_pin) {
                    registry.keep_shared_pin(key, &host, &pin)?;
                }
                results.push((record, shared, Ok(Some(receipt))));
            }
            Err(error) => {
                unreachable += 1;
                results.push((record, false, Err(error)));
            }
        }
    }

    if json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "schemaVersion": 1,
                "deviceId": device.device_id,
                "hosts": results.iter().map(|(record, shared, outcome)| serde_json::json!({
                    "id": record.id,
                    "name": record.name,
                    "host": record.host,
                    "port": record.port,
                    "user": record.user,
                    "removed": !shared && outcome.as_ref().ok().and_then(|v| v.as_ref()).is_some_and(|r| r.installed),
                    "skipped": matches!(outcome, Ok(None)),
                    "connections": outcome.as_ref().ok().and_then(|v| v.as_ref()).and_then(|r| r.connections),
                    "connectionWarning": outcome.as_ref().ok().and_then(|v| v.as_ref()).and_then(|r| r.warning()),
                    "failure": outcome.as_ref().err(),
                })).collect::<Vec<_>>(),
            }))
            .map_err(|error| CliError(error.to_string()))?
        )?;
    } else {
        cli_println!("Revoking {} ({})", device.device_name, device.device_id)?;
        for (record, shared, outcome) in &results {
            match outcome {
                Ok(receipt) => {
                    let action = if *shared {
                        "Shared "
                    } else if receipt.as_ref().is_some_and(|r| r.installed) {
                        "Removed"
                    } else {
                        "Absent "
                    };
                    cli_println!(
                        "  {action}  {}@{}:{}",
                        record.user,
                        record.host,
                        record.port
                    )?;
                    if let Some(receipt) = receipt {
                        cli_println!(
                            "           {}",
                            receipt.warning().unwrap_or(
                                "All earlier phone gateways using the current Hmux have ended."
                            )
                        )?;
                    }
                }
                Err(error) => cli_println!(
                    "  FAILED   {}@{}:{} — {error}",
                    record.user,
                    record.host,
                    record.port
                )?,
            }
        }
    }

    if unreachable == 0 || args.forget_unreachable {
        registry.forget(&device.device_id)?;
        if unreachable > 0 {
            eprintln!(
                "hmux pair: the key may still be present on {unreachable} server(s). The record was dropped at your request."
            );
        }
        return Ok(());
    }
    // A partial revoke must not keep claiming a shared key after its
    // other pairing retires. Retry only the endpoints that failed.
    let mut retry = device.clone();
    retry.hosts = results
        .into_iter()
        .filter(|(_, _, result)| result.is_err())
        .map(|(host, _, _)| host.clone())
        .collect();
    registry.persist(&retry)?;
    Err(CliError(format!(
        "Could not remove the key from {unreachable} server(s). The record is kept so you can retry. Pass --forget-unreachable to drop it anyway."
    ))
    .into())
}

/// Rebuilds the recorded destructive target, refreshing only its credential.
///
/// Host id alone is not enough: a row can be edited or reused. Coordinates and
/// route must still match byte-for-byte before a current key path is trusted;
/// the recorded host-key pin remains the final remote-identity fence.
fn revocation_host(
    record: &PairedHostRecord,
    current_hosts: Option<&[InventoryHost]>,
) -> InventoryHost {
    let target = if record.this_laptop {
        HostTarget::ThisLaptop
    } else {
        HostTarget::Remote(
            record
                .ssh_config_alias
                .clone()
                .map_or(SshInvocation::Explicit, SshInvocation::ConfigAlias),
        )
    };
    // ponytail: O(paired hosts × inventory) is fine for a human-sized fleet;
    // index current hosts by identity if fleet-sized inventories become real.
    let current = current_hosts.and_then(|hosts| {
        hosts
            .iter()
            .find(|host| same_revocation_endpoint(record, host))
    });
    InventoryHost {
        id: record.id.clone(),
        name: record.name.clone(),
        host: record.host.clone(),
        port: record.port,
        user: record.user.clone(),
        auth: current
            .map(|host| host.auth.clone())
            .unwrap_or_else(|| record.auth.clone()),
        key_path: current
            .map(|host| host.key_path.clone())
            .unwrap_or_else(|| record.key_path.clone()),
        // Revoking is fenced by the recorded pin, not by where the alias leads.
        known_hosts_name: None,
        target,
    }
}

fn same_revocation_endpoint(record: &PairedHostRecord, current: &InventoryHost) -> bool {
    current.id == record.id
        && current.host == record.host
        && current.port == record.port
        && current.user == record.user
        && record.same_route(current)
}

/// `hmux pair apply-authorized-key` — the far side of the ssh hop.
///
/// Deliberately the *same* code the laptop runs on itself, so the trailing
/// newline rule, the atomic replace and the mode preservation have one
/// implementation and one set of tests rather than a Rust one and a shell one.
pub(crate) fn apply_authorized_key_stdio(remove: bool) -> CommandResult {
    let home = dirs::home_dir()
        .ok_or_else(|| CliError("no home directory to install an authorized key into".into()))?;
    let mut raw = String::new();
    std::io::stdin()
        .read_to_string(&mut raw)
        .map_err(|error| CliError(format!("could not read the request: {error}")))?;
    entry::refuse_private_key_material(raw.as_bytes())
        .map_err(|refusal| CliError(refusal.detail().into()))?;
    let request: ApplyRequest = serde_json::from_str(raw.trim())
        .map_err(|error| CliError(format!("could not parse the request: {error}")))?;
    if !matches!(
        request.version,
        installer::APPLY_PROTOCOL_VERSION | installer::ACCESS_VERSION
    ) {
        return Err(CliError(format!(
            "this hmux speaks pairing apply versions {} and {}",
            installer::APPLY_PROTOCOL_VERSION,
            installer::ACCESS_VERSION
        ))
        .into());
    }
    let version = request.version;
    let (mut receipt, legacy_host_key_fingerprint) = if remove {
        (
            installer::revoke_locally(&home, &request).map_err(CliError)?,
            None,
        )
    } else {
        // Keep the v1 field readable by deployed controllers. Current code
        // authorizes only the key observed by its own OpenSSH process.
        let published_pin = host_key::discover_published()
            .ok()
            .map(|fingerprint| fingerprint.display);
        (
            installer::apply_locally(&home, &request).map_err(CliError)?,
            published_pin,
        )
    };
    if version == installer::APPLY_PROTOCOL_VERSION {
        if remove && receipt.unmanaged == Some(true) {
            return Err(CliError(devices::UNMANAGED.into()).into());
        }
        if receipt.unmanaged != Some(true) {
            receipt.unmanaged = None;
        }
    }
    receipt.version = version;
    cli_println!(
        "{}",
        installer::serialize_wire_receipt(&receipt, legacy_host_key_fingerprint.as_deref())
            .map_err(|error| CliError(error.to_string()))?
    )?;
    Ok(())
}

/// This machine's routable address, without sending a packet.
///
/// `UdpSocket::connect` on a datagram socket only consults the routing table
/// and binds a source address; nothing leaves the machine. The destination is
/// TEST-NET-1, which is reserved for documentation and must never be routed, so
/// even a misreading of this code cannot turn it into a call home.
fn lan_address() -> Option<String> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(address) if !address.is_loopback() && !address.is_unspecified() => {
            Some(address.to_string())
        }
        _ => None,
    }
}

fn local_user() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| "unknown".into())
}

fn unix_millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

/// The one line this pairing will write.
///
/// A hand-written `--forced-command` is taken verbatim; it is the escape hatch
/// for an operator who wants a shape these two flags do not spell. Otherwise
/// the line is composed by the module that owns the spelling.
///
/// **`--writable` carries creation with it** (owner, 2026-09-04). A phone that
/// may type is a phone that drives that box, and one that may type but not
/// start cannot begin anything while the laptop sleeps — which was the whole
/// reason the widening exists. The narrow middle (type, never start) stays
/// reachable through `--forced-command`.
#[must_use]
fn pairing_forced_command(writable: bool, allow_create: bool, explicit: &str) -> String {
    if writable || allow_create {
        hmux_client::gateway_invocation::pairing_invocation(writable, true)
    } else {
        explicit.to_string()
    }
}

/// An identity a caller may hand this pairing, parsed once at the boundary.
///
/// The id is not only a registry key: it is written into the `authorized_keys`
/// comment on every server this pairing reaches. A value carrying a newline
/// would append a second line to a file whose every line is an authorization,
/// and one carrying a space would rename the field it lands in. So the
/// characters are narrowed here, once, and the rest of the module handles a
/// value whose invalid states no longer exist.
fn parse_assigned_device_id(raw: &str) -> Result<&str, CliError> {
    const LIMIT: usize = 128;
    let ok = !raw.is_empty()
        && raw.len() <= LIMIT
        && raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':'));
    if ok {
        return Ok(raw);
    }
    Err(CliError(format!(
        "--device-id must be 1..={LIMIT} characters of [A-Za-z0-9._:-]; it is written into the \
         authorized_keys comment on every server this pairing reaches"
    )))
}

#[cfg(test)]
mod tests;
