//! Commands and uploads on a Host, over the SSH connection its terminals share
//! (`hmux_ssh_transport`), and how this app makes that connection.

use super::accepted::Said;
use super::known_hosts;
use super::route::{saved_alias, saved_host, ConfigError, Local};
use super::{ExecResult, SshOptions};
use crate::{secrets, shell_words};
use hmux_client::transport::FrameReader as _;
pub(crate) use hmux_ssh_transport::ExecBudget;
use hmux_ssh_transport::{
    execute_bounded_with_input_over_ssh, GatewayLogin, HostKeyPolicy, SshAuthentication,
    SshEndpoint, SshExecConfig, SshExecDialer, SshFrameReader, SshFrameWriter, SshRoute,
    SshTransportError, REMOTE_COMMAND,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{self, BufReader, Read};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Linux takes no longer argument than 128 KiB, and the login shell gets the
/// command as one. Larger scripts travel via stdin.
const MAX_EXEC_COMMAND_BYTES: usize = 64 * 1024;
const MAX_EXEC_STDIN_BYTES: usize = 8_470_528;

/// Every command whose caller names no other budget.
pub(crate) const DEFAULT_BUDGET: ExecBudget = ExecBudget {
    timeout: Duration::from_secs(20),
    output_limit: 8 * 1024 * 1024,
};

/// How often a quiet connection of this app is asked whether it is still
/// there: a laptop slept, or a network went away without closing anything.
/// What runs over it ends about a minute after the server last answered.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

/// A budget a frontend request may ask for by name; the values stay here.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ExecBudgetName {
    /// A diff review read on the Host, as large and as long as one on this
    /// computer.
    GitRead,
}

impl ExecBudgetName {
    pub(crate) fn budget(self) -> ExecBudget {
        match self {
            Self::GitRead => ExecBudget {
                timeout: crate::review_budget::REVIEW_READ_TIMEOUT,
                output_limit: crate::review_budget::REVIEW_READ_OUTPUT_LIMIT,
            },
        }
    }
}

/// How this app connects to the Host of `opts`, whose key must be one of
/// `pins`, with the OpenSSH client `local` trusts and follows. Its terminals
/// and its commands both do, and so share one connection.
///
/// It is the person's own connection, or a phone's where `opts` say so: then
/// the person's SSH agent signs nothing.
pub(crate) fn config(
    opts: &SshOptions,
    pins: &[String],
    local: &Local,
) -> Result<SshExecConfig, ConfigError> {
    let alias = opts.ssh_config_alias.as_deref();
    let saved = saved_alias(&opts.known_hosts_name, &opts.route_digest);
    let route = SshRoute::for_config_alias(alias, saved, &local.openssh)
        .map_err(|error| ConfigError::Route(format!("remote_hmux_target_invalid: {error}")))?;
    let authentication = authentication(opts)?;
    let endpoint = endpoint(opts);
    let known_types = known_hosts::types_of(pins, || {
        // Only to learn the types: a Host with none keeps the usual order.
        let saved = saved_host(&endpoint, &opts.user, route.saved(), opts.auth.as_deref());
        let _ = local.host_fingerprints(saved, alias);
    });
    let host_key = HostKeyPolicy::pinned(pins.iter().cloned())
        .of_types(known_types)
        .enrolled_with(local.openssh.clone());
    let login = if opts.for_phone {
        GatewayLogin::Phone
    } else {
        GatewayLogin::Person
    };
    let mut config =
        SshExecConfig::new(endpoint, opts.user.clone(), authentication, host_key).opened_for(login);
    config.route = route;
    config.keepalive_interval = KEEPALIVE_INTERVAL;
    Ok(config)
}

fn endpoint(opts: &SshOptions) -> SshEndpoint {
    SshEndpoint {
        host: opts.host.clone(),
        port: opts.port.unwrap_or(22),
    }
}

fn authentication(opts: &SshOptions) -> Result<SshAuthentication, ConfigError> {
    let named = opts.key_path.as_deref().map(str::trim);
    let named = named.filter(|path| !path.is_empty());
    match opts.auth.as_deref().unwrap_or("auto") {
        "password" => {
            if let Some(password) = &opts.password {
                return Ok(SshAuthentication::Password(password.clone()));
            }
            let unavailable = |reason: &str| {
                ConfigError::Password(format!("remote_hmux_password_unavailable: {reason}"))
            };
            let secret_id = opts
                .secret_id
                .as_deref()
                .ok_or_else(|| unavailable("no credential reference is configured"))?;
            let password = secrets::get_ssh_secret(secret_id)
                .map_err(|error| unavailable(&error))?
                .ok_or_else(|| unavailable("the stored SSH password is missing"))?;
            Ok(SshAuthentication::Password(password))
        }
        "key" => Ok(SshAuthentication::PrivateKey {
            openssh_pem: read_key_file(named.ok_or_else(|| {
                ConfigError::KeyFile(
                    "remote_hmux_key_unavailable: no private key path is configured".into(),
                )
            })?)?,
            passphrase: None,
        }),
        "auto" => {
            let named = named.map(read_key_file).transpose()?;
            Ok(automatic_login(named, &default_private_keys()))
        }
        _ => Err(ConfigError::Invalid(
            "remote_hmux_auth_invalid: unsupported SSH authentication mode".into(),
        )),
    }
}

/// The person's agent, the key `named`, then those of `usual` that are there.
fn automatic_login(named: Option<String>, usual: &[PathBuf]) -> SshAuthentication {
    let usual = usual
        .iter()
        .filter_map(|path| fs::read_to_string(path).ok());
    SshAuthentication::Automatic {
        agent: true,
        keys: named.into_iter().chain(usual).collect(),
    }
}

fn read_key_file(path: &str) -> Result<String, ConfigError> {
    fs::read_to_string(expand_path(path)).map_err(|error| {
        ConfigError::KeyFile(format!(
            "remote_hmux_key_unavailable: could not read private key: {error}"
        ))
    })
}

pub(super) fn default_private_keys() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    ["id_ed25519", "id_rsa", "id_ecdsa"]
        .into_iter()
        .map(|name| home.join(".ssh").join(name))
        .collect()
}

/// A key path as a person writes it, with `~` and `$HOME` for their home.
pub(super) fn expand_path(path: &str) -> PathBuf {
    let trimmed = path.trim();
    let Some(home) = dirs::home_dir() else {
        return PathBuf::from(trimmed);
    };
    if trimmed == "~" {
        return home;
    }
    trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("$HOME/"))
        .map_or_else(|| PathBuf::from(trimmed), |rest| home.join(rest))
}

/// The keys the Host of `opts` must show: those the request carries, or, when
/// it carries none, those OpenSSH trusts for it. Dure's record then says that
/// it trusted them.
fn trusted_pins(opts: &SshOptions, local: &Local) -> Result<Vec<String>, String> {
    let endpoint = endpoint(opts);
    let reached = saved_alias(&opts.known_hosts_name, &opts.route_digest);
    let saved = saved_host(&endpoint, &opts.user, reached, opts.auth.as_deref());
    let located = local.locate(saved, opts.ssh_config_alias.as_deref())?;
    let pins = match &located.same_machine {
        // Also for pins from a lookup the alias has moved since.
        Some(keys) => keys.clone(),
        None if opts.host_key_fingerprints.is_empty() => local.pins(&located)?,
        None => opts.host_key_fingerprints.clone(),
    };
    // Pins carried in the request were trusted when they were read, and a
    // Dure line the person's own files stand in for goes now too.
    local.remember(&located.known_host.entry, Said::Trusted(&pins));
    local.retire_superseded(&located.known_host);
    Ok(pins)
}

/// What the keys of a Host are found by.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Asked {
    host: String,
    port: u16,
    user: String,
    auth: Option<String>,
    given: Vec<String>,
    /// Two private networks can each have a box at the same address.
    ssh_config_alias: Option<String>,
    known_hosts_name: Option<String>,
    route_digest: Option<String>,
}

impl Asked {
    fn of(opts: &SshOptions) -> Self {
        let SshEndpoint { host, port } = endpoint(opts);
        Self {
            host,
            port,
            user: opts.user.clone(),
            auth: opts.auth.clone(),
            given: opts.host_key_fingerprints.clone(),
            ssh_config_alias: opts.ssh_config_alias.clone(),
            known_hosts_name: opts.known_hosts_name.clone(),
            route_digest: opts.route_digest.clone(),
        }
    }
}

/// How long the keys found for a Host are taken again: longer than any poller
/// waits, since finding them can start `ssh -G`. A failure asks anew, as the
/// person may have accepted another key meanwhile.
const PINS_KEPT: Duration = Duration::from_secs(90);

type FoundPins = HashMap<Asked, (Instant, Vec<String>)>;
static PINS: LazyLock<Mutex<FoundPins>> = LazyLock::new(Mutex::default);

fn pins() -> MutexGuard<'static, FoundPins> {
    PINS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How this app connects to the Host of `opts`, once it is known by which keys.
fn config_for(opts: &SshOptions) -> Result<SshExecConfig, String> {
    let local = Local::of_user();
    let key = Asked::of(opts);
    let found = {
        let mut pins = pins();
        pins.retain(|_, (found, _)| found.elapsed() < PINS_KEPT);
        pins.get(&key).map(|(_, pins)| pins.clone())
    };
    let trusted = match found {
        Some(found) => found,
        None => {
            let trusted = trusted_pins(opts, &local)?;
            pins().insert(key, (Instant::now(), trusted.clone()));
            trusted
        }
    };
    config(opts, &trusted, &local).map_err(Into::into)
}

fn connected<T>(
    opts: &SshOptions,
    work: impl FnOnce(SshExecConfig) -> Result<T, String>,
) -> Result<T, String> {
    let result = config_for(opts).and_then(work);
    if result.is_err() {
        pins().remove(&Asked::of(opts));
    }
    result
}

fn run(
    opts: &SshOptions,
    cmd: &str,
    input: &[u8],
    budget: ExecBudget,
) -> Result<ExecResult, String> {
    connected(opts, |config| run_with(config, cmd, input, budget))
}

/// What a server starts for a conversation.
pub(crate) enum Runs<'a> {
    /// A command line. Only `remote_github` starts one, which the Windows
    /// build leaves out.
    #[cfg_attr(windows, allow(dead_code))]
    Command(&'a str),
    Subsystem(&'a str),
}

/// The input and output of something on a Host that answers for as long as it
/// is asked, on the shared connection. It ends when this is dropped.
pub(crate) struct Conversation {
    pub(crate) reader: BufReader<Listening>,
    pub(crate) writer: SshFrameWriter,
}

/// Waits for each next word no longer than `silence`.
pub(crate) struct Listening {
    reader: SshFrameReader,
    silence: Duration,
}

impl Read for Listening {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let ready = self.reader.wait_readable(Some(self.silence));
        ready.map_err(io::Error::other)?;
        self.reader.read(buffer)
    }
}

pub(crate) fn converse(
    opts: &SshOptions,
    runs: Runs<'_>,
    silence: Duration,
) -> Result<Conversation, String> {
    connected(opts, |config| converse_with(config, runs, silence))
}

pub(super) fn converse_with(
    mut config: SshExecConfig,
    runs: Runs<'_>,
    silence: Duration,
) -> Result<Conversation, String> {
    config.subsystem = matches!(runs, Runs::Subsystem(_));
    let (Runs::Command(name) | Runs::Subsystem(name)) = runs;
    config.command = name.to_string();
    config.write_admission_timeout = Some(silence);
    let halves = SshExecDialer::open_halves(config).map_err(|error| worded(&error))?;
    Ok(Conversation {
        reader: BufReader::new(Listening {
            reader: halves.reader,
            silence,
        }),
        writer: halves.writer,
    })
}

pub(super) fn run_with(
    mut config: SshExecConfig,
    cmd: &str,
    input: &[u8],
    budget: ExecBudget,
) -> Result<ExecResult, String> {
    config.command = cmd.to_string();
    let output =
        execute_bounded_with_input_over_ssh(config, input, budget).map_err(|e| worded(&e))?;
    Ok(ExecResult {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        code: output.exit_status.cast_signed(),
    })
}

/// [`config_for`] with the client `local` instead of the person's own.
#[cfg(all(test, unix))]
pub(super) fn config_from(opts: &SshOptions, local: &Local) -> Result<SshExecConfig, String> {
    config(opts, &trusted_pins(opts, local)?, local).map_err(Into::into)
}

/// One command with that client.
#[cfg(all(test, unix))]
pub(super) fn exec_from(
    opts: &SshOptions,
    local: &Local,
    cmd: &str,
    budget: ExecBudget,
) -> Result<ExecResult, String> {
    run_with(config_from(opts, local)?, cmd, &[], budget)
}

/// A failure, telling callers by its code when the command was sent: it may
/// then have run.
pub(crate) fn worded(error: &SshTransportError) -> String {
    match error {
        // Without the command: it can carry a file's contents.
        SshTransportError::Exec { detail, .. } => {
            format!("the host refused to run the command: {detail}")
        }
        SshTransportError::Timeout { phase, .. } if *phase == REMOTE_COMMAND => {
            "ssh_exec_timeout".to_string()
        }
        SshTransportError::OutputLimit { .. } => "ssh_exec_output_limit".to_string(),
        SshTransportError::CommandLost { detail } => format!("ssh_exec_connection_lost: {detail}"),
        _ => error.to_string(),
    }
}

fn validate_exec_payload<'a>(cmd: &str, stdin: Option<&'a str>) -> Result<&'a [u8], String> {
    if cmd.len() > MAX_EXEC_COMMAND_BYTES {
        return Err("ssh_exec_command_too_large".to_string());
    }
    let stdin = stdin.unwrap_or_default().as_bytes();
    if stdin.len() > MAX_EXEC_STDIN_BYTES {
        return Err("ssh_exec_stdin_too_large".to_string());
    }
    Ok(stdin)
}

/// Run a single command (project browsing, remote git status, worktree
/// creation).
pub fn exec_once(opts: &SshOptions, cmd: &str) -> Result<ExecResult, String> {
    exec_once_within(opts, cmd, None, DEFAULT_BUDGET)
}

/// One command within `budget`, with `stdin` to read.
pub(crate) fn exec_once_within(
    opts: &SshOptions,
    cmd: &str,
    stdin: Option<&str>,
    budget: ExecBudget,
) -> Result<ExecResult, String> {
    let stdin = validate_exec_payload(cmd, stdin)?;
    run(opts, cmd, stdin, budget)
}

/// One command that reads `data`, with the time a slow link (3 kB each second)
/// takes to carry it; one that is gone ends it by its keepalives.
pub(crate) fn exec_with_input(
    opts: &SshOptions,
    cmd: &str,
    data: &[u8],
) -> Result<ExecResult, String> {
    run(opts, cmd, data, budget_for(data))
}

pub(super) fn budget_for(data: &[u8]) -> ExecBudget {
    ExecBudget {
        timeout: Duration::from_secs(60 + data.len() as u64 / 3_000),
        ..DEFAULT_BUDGET
    }
}

/// How an upload is checked on the server before it gets its name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UploadCheck {
    Size,
    /// For what is run there: its SHA-256 too.
    Sha256,
}

/// Writes `data` to `path` on the server, whole or not at all. It is a path of
/// Dure's own making, in a folder it made there before.
pub(crate) fn upload(
    opts: &SshOptions,
    path: &str,
    data: &[u8],
    check: UploadCheck,
) -> Result<(), String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let command = upload_command(path, &format!("{:x}", now.as_nanos()), data, check);
    let result = exec_with_input(opts, &command, data)?;
    if result.code == 0 {
        return Ok(());
    }
    Err(format!(
        "upload exited {}: {}",
        result.code,
        result.stderr.trim()
    ))
}

/// Under `sh` explicitly: the account's login shell may not be POSIX. The file
/// gets the mode the account gives new files, and never lets others write.
fn upload_command(path: &str, unique: &str, data: &[u8], check: UploadCheck) -> String {
    // Not made from the file's own name, which may be as long as a name can be.
    let folder = path.rfind('/').map_or("", |end| &path[..=end]);
    let checksum = match check {
        UploadCheck::Size => String::new(),
        UploadCheck::Sha256 => format!(
            r#"
sum=$(if command -v sha256sum >/dev/null 2>&1; then sha256sum; else shasum -a 256; fi < "$part")
[ "${{sum%% *}}" = {:x} ] || {{ echo 'the uploaded file does not match' >&2; exit 74; }}"#,
            Sha256::digest(data)
        ),
    };
    let script = format!(
        r#"set -euC
part={part}
trap 'rm -f "$part"' EXIT
cat > "$part"
[ "$(wc -c < "$part")" -eq {size} ] || {{ echo 'the upload is incomplete' >&2; exit 74; }}{checksum}
chmod go-w "$part"
mv -f "$part" {path}"#,
        part = shell_words::quote(&format!("{folder}.dure-upload-{unique}")),
        size = data.len(),
        path = shell_words::quote(path),
    );
    format!("sh -c {}", shell_words::quote(&script))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::path::Path;

    /// A frontend names a budget; it never sends one. The review read gets
    /// exactly the local reader's pair, and an unknown name is refused rather
    /// than read as the default.
    #[test]
    fn a_named_exec_budget_is_the_review_reads_own() {
        let named: ExecBudgetName = serde_json::from_value(serde_json::json!("git_read")).unwrap();
        assert_eq!(
            named.budget(),
            ExecBudget {
                timeout: crate::review_budget::REVIEW_READ_TIMEOUT,
                output_limit: crate::review_budget::REVIEW_READ_OUTPUT_LIMIT,
            }
        );
        assert!(named.budget().output_limit > DEFAULT_BUDGET.output_limit);
        assert!(serde_json::from_value::<ExecBudgetName>(serde_json::json!("unbounded")).is_err());
    }

    #[test]
    fn exec_payload_refuses_oversize_values_before_connection() {
        let at_limit = "x".repeat(MAX_EXEC_COMMAND_BYTES);
        let command = "x".repeat(MAX_EXEC_COMMAND_BYTES + 1);
        let stdin = "x".repeat(MAX_EXEC_STDIN_BYTES + 1);

        assert_eq!(validate_exec_payload(&at_limit, None), Ok(&[][..]));
        assert_eq!(
            validate_exec_payload(&command, None).unwrap_err(),
            "ssh_exec_command_too_large"
        );
        assert_eq!(
            validate_exec_payload("sh -s", Some(&stdin)).unwrap_err(),
            "ssh_exec_stdin_too_large"
        );
    }

    /// The codes the app reads (`src/lib/scm/history/git.ts`): each says that
    /// the command may have run.
    #[test]
    fn a_command_that_was_sent_fails_with_a_code() {
        let after = Duration::from_secs(1);
        for (error, text) in [
            (
                SshTransportError::Timeout {
                    phase: REMOTE_COMMAND,
                    after,
                },
                "ssh_exec_timeout",
            ),
            (
                SshTransportError::OutputLimit { maximum_bytes: 1 },
                "ssh_exec_output_limit",
            ),
            (
                SshTransportError::CommandLost {
                    detail: "cut".into(),
                },
                "ssh_exec_connection_lost: cut",
            ),
        ] {
            assert_eq!(worded(&error), text);
        }
        let refused = SshTransportError::Exec {
            command: "printf secret".into(),
            detail: "no".into(),
        };
        assert_eq!(worded(&refused), "the host refused to run the command: no");
        let connecting = SshTransportError::Timeout {
            phase: hmux_ssh_transport::SSH_HANDSHAKE,
            after,
        };
        assert!(!worded(&connecting).contains("ssh_exec_"));
    }

    #[test]
    fn an_automatic_login_takes_the_agent_the_named_key_and_the_usual_ones_there() {
        let folder = tempfile::tempdir().unwrap();
        let usual = ["id_ed25519", "id_rsa"].map(|name| folder.path().join(name));
        fs::write(&usual[1], "usual key").unwrap();
        match automatic_login(Some("named key".into()), &usual) {
            SshAuthentication::Automatic { agent, keys } => {
                assert!(agent);
                assert_eq!(keys, ["named key", "usual key"]);
            }
            other => panic!("{other:?}"),
        }
    }

    /// What the hub does on a Host for a phone is no work of the person's agent.
    /// Also where two machines share an address behind their own jump hosts.
    #[test]
    fn the_keys_found_are_kept_for_the_machine_they_were_found_for() {
        let asked = |alias: &str, name: &str| {
            let opts = serde_json::json!({
                "host": "10.0.0.5", "user": "ops",
                "sshConfigAlias": alias, "knownHostsName": name,
            });
            Asked::of(&serde_json::from_value(opts).unwrap())
        };
        assert_eq!(asked("db", "site-a"), asked("db", "site-a"));
        assert_ne!(asked("db", "site-a"), asked("db", "site-b"));
        assert_ne!(asked("db", "site-a"), asked("web", "site-a"));
    }

    #[cfg(unix)]
    #[test]
    fn nothing_done_for_a_phone_signs_with_the_agent() {
        let target = crate::ssh::target::SshTargetRequest {
            host_id: "host-1".into(),
            host: "127.0.0.1".into(),
            port: 22,
            user: "dev".into(),
            auth: "auto".into(),
            secret_id: None,
            key_path: None,
            host_key_fingerprints: vec![format!("SHA256:{}", "A".repeat(43))],
            ssh_config_alias: None,
            known_hosts_name: None,
            route_digest: None,
        };
        let person = target.checkout_options().unwrap();
        let phone = target.phone_options().unwrap();
        for (opts, signs) in [(person, true), (phone, false)] {
            match authentication_of(&opts) {
                SshAuthentication::Automatic { agent, .. } => assert_eq!(agent, signs),
                other => panic!("{other:?}"),
            }
        }
    }

    #[cfg(unix)]
    fn authentication_of(opts: &SshOptions) -> SshAuthentication {
        let local = Local::with(hmux_ssh_transport::OpenSsh::new("ssh", "/nowhere"), None);
        config(opts, &["SHA256:pin".into()], &local)
            .unwrap()
            .authentication
    }

    #[cfg(unix)]
    fn uploaded(
        path: &Path,
        sent: &[u8],
        meant: &[u8],
        check: UploadCheck,
    ) -> std::process::Output {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut shell = Command::new("sh")
            .args([
                "-c",
                &upload_command(path.to_str().unwrap(), "1", meant, check),
            ])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        shell.stdin.take().unwrap().write_all(sent).unwrap();
        shell.wait_with_output().unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn an_upload_replaces_a_file_only_when_all_of_it_arrived() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        // As long as a name can be.
        let name = format!("{:x<255}", "it's $(here); a file");
        let path = folder.path().join(name);
        for check in [UploadCheck::Size, UploadCheck::Sha256] {
            fs::write(&path, "before").unwrap();
            let cut = uploaded(&path, b"wh", b"whole", check);
            assert_eq!(cut.status.code(), Some(74));
            assert_eq!(fs::read(&path).unwrap(), b"before");
            let whole = uploaded(&path, b"whole", b"whole", check);
            assert!(whole.status.success(), "{whole:?}");
            assert_eq!(fs::read(&path).unwrap(), b"whole");
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o022, 0);
        }
        let changed = uploaded(&path, b"while", b"whole", UploadCheck::Sha256);
        assert_eq!(changed.status.code(), Some(74));
        assert_eq!(fs::read(&path).unwrap(), b"whole");
        assert_eq!(
            fs::read_dir(folder.path()).unwrap().count(),
            1,
            "no part is left"
        );
    }
}
