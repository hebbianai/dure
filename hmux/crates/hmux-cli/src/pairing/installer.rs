//! Getting one `authorized_keys` line onto every configured server.
//!
//! # One implementation of the dangerous part, not two
//!
//! The obvious shape — build a shell script and pipe it into `ssh` — would put
//! a *second* implementation of the append rules (trailing newline, atomic
//! rename, mode preservation) into `sh`, where none of this crate's tests can
//! reach it. The failure that guard exists to prevent would then be prevented
//! only on the laptop.
//!
//! So the remote side runs the same Rust: `hmux pair apply-authorized-key`
//! reads one JSON request on stdin and applies it locally, and the laptop
//! invokes it over `ssh`. `scripts/provision-hmux-remote.mjs` already exists to
//! put `hmux` on a server that has none, so "no hmux there" is a solvable
//! state — and when it is not yet solved, that server is *named as failed*
//! rather than dropped.
//!
//! # Authentication
//!
//! The app (`src-tauri/src/ssh/command.rs`) authenticates with a four-rung
//! ladder: none-auth (Tailscale SSH), ssh-agent, the default `~/.ssh/id_*`
//! keys, or an explicit key file. Its choice of keys and passwords cannot be
//! called from here: it lives in the Tauri app crate, in a different Cargo
//! workspace, behind `tauri` and the macOS Keychain.
//!
//! What is reused instead is the ladder itself, by delegating to the system
//! `ssh` binary, which implements the same rungs natively (`none`, agent,
//! `IdentityFile`, `~/.ssh/config`) and is already how
//! `scripts/provision-hmux-remote.mjs` reaches this same fleet. OpenSSH is the
//! sole authentication authority here. `BatchMode=yes` makes a
//! route that would require an interactive password fail without introducing a
//! second preflight interpretation of the desktop credential state.

use super::authorized_keys::{self, AppliedChange, AuthorizedKeysFile};
use super::inventory::{HostTarget, InventoryHost};
use super::system_ssh::{Asking, Candidates, Failure, KeyRoute, Refused, SystemSsh};
use crate::key_removal::Connections;
use hmux_ssh_transport::{
    HostKey, KnownHost, RejectedKey, host_key_type_rank, openssh_host_key_algorithms, trusted_keys,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Instant;

/// Where `scripts/provision-hmux-remote.mjs` installs hmux. Quoted so a home
/// directory with a space survives the remote shell.
pub(crate) const DEFAULT_REMOTE_HMUX: &str = "\"$HOME/.local/bin/hmux\"";

/// Request handed to `hmux pair apply-authorized-key` on stdin.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ApplyRequest {
    pub(crate) version: u32,
    #[serde(flatten)]
    pub(super) line: KeyLine,
    /// Exact restricted option fields for this key, including older custom commands.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) recorded_options: Vec<String>,
}

/// A replacement has no ordinary entry field. A runtime that doesn't know
/// this v2 operation must reject it before it can remove or append anything.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum KeyLine {
    Entry(String),
    ReplaceOnly(String),
}

impl ApplyRequest {
    pub(super) fn entry(&self) -> &str {
        match &self.line {
            KeyLine::Entry(line) | KeyLine::ReplaceOnly(line) => line,
        }
    }

    pub(super) fn replace_only(&self) -> bool {
        matches!(self.line, KeyLine::ReplaceOnly(_))
    }

    /// Validate before either local edit, including entries from a saved
    /// pairing. A comment containing the option names is never sufficient.
    fn validate(&self, remove: bool) -> Result<(), String> {
        let line = self.entry();
        if (self.replace_only() && (!remove || self.version != ACCESS_VERSION))
            || line.contains(['\n', '\r'])
            || !authorized_keys::is_restricted(line)
            || self.recorded_options.iter().any(|options| {
                options.contains(['\n', '\r']) || !authorized_keys::restricted_options(options)
            })
        {
            return Err("refusing an authorized_keys line that is not a single restricted forced-command entry".into());
        }
        Ok(())
    }

    pub(super) fn pairing(entry: &str, recorded_options: Vec<String>) -> Self {
        Self {
            version: APPLY_PROTOCOL_VERSION,
            line: KeyLine::Entry(entry.to_owned()),
            recorded_options,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Installation {
    Managed,
    Unmanaged,
}

/// What the remote (or local) applier reports back.
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct ApplyReceipt {
    pub(crate) version: u32,
    pub(crate) installed: bool,
    pub(crate) already_present: bool,
    pub(crate) authorized_keys_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) connections: Option<Connections>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) unmanaged: Option<bool>,
}

#[derive(Serialize)]
struct WireApplyReceipt<'a> {
    #[serde(flatten)]
    receipt: &'a ApplyReceipt,
    /// Kept only so older controllers can read a v1 receipt. Current endpoint
    /// identity comes from the authenticated OpenSSH process before mutation.
    host_key_fingerprint: Option<&'a str>,
}

pub(crate) const APPLY_PROTOCOL_VERSION: u32 = 1;
pub(super) const ACCESS_VERSION: u32 = 2;
pub(crate) const ACCESS_CAPABILITY: &str = "pairing_access_v1";

pub(super) enum RemoteError {
    IdentityChanged(String),
    Other(String),
}

impl From<String> for RemoteError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<RemoteError> for String {
    fn from(error: RemoteError) -> Self {
        match error {
            RemoteError::IdentityChanged(message) | RemoteError::Other(message) => message,
        }
    }
}

impl RemoteError {
    fn ssh(failure: &Failure, message: String) -> Self {
        if failure.refused.is_some() {
            Self::IdentityChanged(message)
        } else {
            Self::Other(message)
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Mutation<'a> {
    Add(Option<&'a str>),
    Remove(Option<&'a str>),
    ReleaseShared(Option<&'a str>, &'a ApplyRequest),
}

/// Applies an entry to this machine's `authorized_keys`.
///
/// Shared by the laptop's own row and by every remote invocation, which is the
/// whole point: the byte rules are implemented and tested exactly once.
pub(crate) fn apply_locally(
    home: &std::path::Path,
    request: &ApplyRequest,
) -> Result<ApplyReceipt, String> {
    request.validate(false)?;
    let file = AuthorizedKeysFile::in_home(home);
    let change = file
        .append(
            request.entry(),
            &request.recorded_options,
            request.version == APPLY_PROTOCOL_VERSION,
        )
        .map_err(|error| format!("could not update {}: {error}", file.path().display()))?;
    Ok(ApplyReceipt {
        version: APPLY_PROTOCOL_VERSION,
        installed: true,
        already_present: change != AppliedChange::Written,
        authorized_keys_path: file.path().display().to_string(),
        connections: None,
        unmanaged: Some(change == AppliedChange::Unmanaged),
    })
}

pub(crate) fn serialize_wire_receipt(
    receipt: &ApplyReceipt,
    legacy_host_key_fingerprint: Option<&str>,
) -> Result<String, serde_json::Error> {
    serde_json::to_string(&WireApplyReceipt {
        receipt,
        host_key_fingerprint: legacy_host_key_fingerprint,
    })
}

/// Removes an entry from this machine's `authorized_keys`.
pub(crate) fn revoke_locally(
    home: &std::path::Path,
    request: &ApplyRequest,
) -> Result<ApplyReceipt, String> {
    request.validate(true)?;
    let file = AuthorizedKeysFile::in_home(home);
    let deadline = Instant::now() + super::REMOVAL_WAIT;
    let (change, connections) = file
        .remove(
            request.entry(),
            &request.recorded_options,
            request.replace_only(),
            deadline,
            |changed| {
                (changed || !request.replace_only())
                    .then(|| crate::key_removal::raise(home, deadline))
            },
        )
        .map_err(|error| format!("could not update {}: {error}", file.path().display()))?;
    Ok(ApplyReceipt {
        version: request.version,
        installed: change == AppliedChange::Written,
        already_present: change == AppliedChange::AlreadyPresent,
        authorized_keys_path: file.path().display().to_string(),
        connections,
        unmanaged: Some(change == AppliedChange::Unmanaged),
    })
}

impl ApplyReceipt {
    pub(crate) fn warning(&self) -> Option<&'static str> {
        match self.connections {
            Some(Connections::Ended) => None,
            Some(Connections::Pending) => Some(
                "A phone gateway may still be open. Ask the server administrator to end the phone's SSH connection.",
            ),
            Some(Connections::Unchecked) => Some(
                "Hmux couldn't check the connection. Ask the server administrator to end the phone's SSH connection.",
            ),
            None => Some(
                "This older Hmux couldn't check the connection. It stays open until it disconnects. Ask the server administrator to end the phone's SSH connection. To update Hmux, reopen the latest Dure while the server is online or run pnpm hmux:provision --prebuilt-root <dir> <host>.",
            ),
        }
    }
}

/// Reaches one server and applies (or removes) the entry there.
pub(crate) trait AuthorizedKeyInstaller {
    /// Calls `before_mutation` with the exact endpoint pin while the mutation
    /// process is authenticated but still blocked on stdin.
    fn install(
        &self,
        host: &InventoryHost,
        request: &ApplyRequest,
        deadline: Option<Instant>,
        before_mutation: &mut dyn FnMut(&str) -> Result<(), String>,
    ) -> Result<Installation, String>;
}

/// The shipped installer: in-process for this laptop, `ssh` for everything else.
pub(crate) struct SshExecInstaller {
    home: PathBuf,
    ssh: SystemSsh,
    remote_hmux: String,
    /// The wire-observed pin authorized before this laptop is mutated.
    this_laptop_pin: Option<String>,
}

impl SshExecInstaller {
    pub(crate) fn new(home: PathBuf, remote_hmux: String, this_laptop_pin: Option<String>) -> Self {
        Self {
            home,
            ssh: SystemSsh::from_environment(10),
            remote_hmux,
            this_laptop_pin,
        }
    }
}

impl AuthorizedKeyInstaller for SshExecInstaller {
    fn install(
        &self,
        host: &InventoryHost,
        request: &ApplyRequest,
        deadline: Option<Instant>,
        before_mutation: &mut dyn FnMut(&str) -> Result<(), String>,
    ) -> Result<Installation, String> {
        let receipt = if matches!(&host.target, HostTarget::ThisLaptop) {
            let pin = self.this_laptop_pin.as_deref().ok_or_else(|| {
                "refusing to install this laptop without its observed SSH host-key pin".to_string()
            })?;
            before_mutation(pin)?;
            Some(apply_locally(&self.home, request)?)
        } else {
            self.remote(
                host,
                Mutation::Add(None),
                request,
                deadline,
                before_mutation,
            )?
        };
        let receipt = receipt.filter(|receipt| receipt.installed).ok_or_else(|| {
            format!(
                "{} did not confirm that the pairing key is installed",
                host.name
            )
        })?;
        Ok(if receipt.unmanaged == Some(true) {
            Installation::Unmanaged
        } else {
            Installation::Managed
        })
    }
}

impl SshExecInstaller {
    pub(crate) fn revoke(
        &self,
        host: &InventoryHost,
        request: &ApplyRequest,
        expected_host_key_fingerprint: Option<&str>,
        replacement: Option<&ApplyRequest>,
    ) -> Result<ApplyReceipt, String> {
        let receipt = if matches!(&host.target, HostTarget::ThisLaptop) {
            revoke_locally(&self.home, replacement.unwrap_or(request))?
        } else {
            let mutation = match replacement {
                Some(restore) => Mutation::ReleaseShared(expected_host_key_fingerprint, restore),
                None => Mutation::Remove(expected_host_key_fingerprint),
            };
            self.remote(host, mutation, request, None, &mut |_| Ok(()))?
                .ok_or_else(|| "The server did not confirm the key change".to_string())?
        };
        if receipt.unmanaged == Some(true) {
            return Err(super::devices::UNMANAGED.into());
        }
        Ok(receipt)
    }

    /// A switch requires both an explicit capability and a versioned
    /// mutation. None means an unsupported switch.
    /// Older servers keep separate lines, so they still need their original
    /// exact-line revoke when a pairing is retired.
    pub(super) fn remote(
        &self,
        host: &InventoryHost,
        mutation: Mutation<'_>,
        request: &ApplyRequest,
        deadline: Option<Instant>,
        before_mutation: &mut dyn FnMut(&str) -> Result<(), String>,
    ) -> Result<Option<ApplyReceipt>, RemoteError> {
        let marker = request
            .entry()
            .split_whitespace()
            .last()
            .unwrap_or(request.entry());
        let (verb, route, keys, asking) = match mutation {
            Mutation::Add(pin) => {
                let verb = "apply-authorized-key";
                let route = self.ssh.require_saved_destination(
                    host,
                    &[&self.remote_hmux, "pair", verb],
                    deadline,
                )?;
                let mut keys = keys_to_ask_for(&route.known_host)?;
                if let Some(expected) = pin {
                    keys.retain(|key| key.fingerprint == expected);
                    if keys.is_empty() {
                        return Err(RemoteError::IdentityChanged(
                            "The recorded host key is no longer trusted".into(),
                        ));
                    }
                }
                (verb, route, keys, Asking::AsThePhone)
            }
            Mutation::Remove(pin) | Mutation::ReleaseShared(pin, _) => {
                let (route, key) = self.recorded_key(host, pin).map_err(|unchecked| {
                    let message = unchecked.refusal(marker);
                    match unchecked.remedy {
                        Remedy::TrustTheRecordedKey => RemoteError::IdentityChanged(message),
                        _ => RemoteError::Other(message),
                    }
                })?;
                (
                    "remove-authorized-key",
                    route,
                    vec![key],
                    Asking::ForTheKeyTried,
                )
            }
        };
        let candidates = Candidates {
            route: &route,
            keys: &keys,
            asking,
        };
        let request = if request.version == ACCESS_VERSION
            || matches!(mutation, Mutation::ReleaseShared(..))
        {
            let capabilities = self
                .ssh
                .run_authenticated(
                    host,
                    &[&self.remote_hmux, "capabilities"],
                    "",
                    deadline,
                    candidates,
                    |_| Ok(()),
                )
                .map_err(|failure| RemoteError::ssh(&failure, failure.message.clone()))?;
            let supports_access = capabilities.lines().any(|line| line == ACCESS_CAPABILITY);
            match (mutation, supports_access) {
                (Mutation::ReleaseShared(_, restore), true) => restore,
                (Mutation::ReleaseShared(..), false) => request,
                (_, false) => return Ok(None),
                (_, true) => request,
            }
        } else {
            request
        };
        let input = serde_json::to_string(request)
            .map_err(|error| format!("could not encode the pairing request: {error}"))?;
        let stdout = self
            .ssh
            .run_authenticated(
                host,
                &[&self.remote_hmux, "pair", verb],
                &format!("{input}\n"),
                deadline,
                candidates,
                |pin| before_mutation(pin.as_str()),
            )
            .map_err(|failure| {
                RemoteError::ssh(
                    &failure,
                    match mutation {
                        Mutation::Add(_) => install_refusal(&failure, &route.known_host),
                        _ if failure.refused.is_none() => failure.message.clone(),
                        _ => format!(
                            "{}. Nothing was removed there. If that server no longer has the key \
                 recorded for it ({}), remove the line ending `{marker}` from its \
                 authorized_keys by hand",
                            failure.message.trim_end_matches('.'),
                            keys[0].fingerprint
                        ),
                    },
                )
            })?;
        let receipt = parse_receipt(&stdout, host, request.version)?;
        if request.version == ACCESS_VERSION {
            let confirmed = match mutation {
                Mutation::Add(_) => {
                    receipt.installed
                        && receipt.connections.is_none()
                        && receipt.unmanaged.is_some()
                }
                Mutation::ReleaseShared(..) => {
                    receipt.unmanaged == Some(false)
                        && receipt.installed != receipt.already_present
                        && receipt.connections.is_some() == receipt.installed
                }
                Mutation::Remove(_) => {
                    receipt.connections.is_some()
                        && match receipt.unmanaged {
                            Some(true) => true,
                            Some(false) => receipt.installed != receipt.already_present,
                            None => false,
                        }
                }
            };
            if !confirmed {
                return Err(RemoteError::Other(
                    "The server did not confirm the key change".into(),
                ));
            }
        }
        Ok(Some(receipt))
    }
}

impl SshExecInstaller {
    /// The key recorded for `host`'s server as known_hosts holds it now,
    /// under the name OpenSSH looks the server up by for pairing's command,
    /// and how to reach that server. Otherwise, why it can't be checked.
    pub(crate) fn recorded_key(
        &self,
        host: &InventoryHost,
        pin: Option<&str>,
    ) -> Result<(KeyRoute, HostKey), Unchecked> {
        let remote_arguments = [self.remote_hmux.as_str(), "pair", "remove-authorized-key"];
        let route = self
            .ssh
            .key_route(host, &remote_arguments, None)
            .map_err(Unchecked::by_hand)?;
        let name = &route.known_host.entry;
        let pin = pin.ok_or_else(|| {
            Unchecked::by_hand(format!("no host key was recorded for {}", host.name))
        })?;
        let trusted = trusted_keys(&route.known_host).map_err(|untrusted| Unchecked {
            reason: untrusted.reason(name, &route.known_host),
            remedy: Remedy::TrustAsAdvised,
        })?;
        let key = trusted
            .into_iter()
            .find(|key| key.fingerprint == pin)
            .ok_or_else(|| Unchecked {
                reason: format!(
                    "the key recorded for {} ({pin}) is not among the keys known_hosts holds for \
                     {name}",
                    host.name
                ),
                remedy: Remedy::TrustTheRecordedKey,
            })?;
        Ok((route, key))
    }
}

/// Why a server's recorded key can't be checked, and what lets the person
/// remove the key from it.
#[derive(Debug)]
pub(crate) struct Unchecked {
    pub(crate) reason: String,
    remedy: Remedy,
}

#[derive(Debug)]
enum Remedy {
    /// Only removing the line by hand.
    ByHand,
    /// Trusting the server's key as the reason says, then revoking again.
    TrustAsAdvised,
    /// Trusting the recorded key, where the server still has it.
    TrustTheRecordedKey,
}

impl Unchecked {
    fn by_hand(reason: String) -> Self {
        Self {
            reason,
            remedy: Remedy::ByHand,
        }
    }

    /// The refusal to revoke from that server, for the key whose
    /// `authorized_keys` line ends with `marker`.
    fn refusal(&self, marker: &str) -> String {
        let by_hand = format!("remove the line ending `{marker}` from its authorized_keys by hand");
        let remedy = match self.remedy {
            Remedy::ByHand => format!("If that server holds this device's key, {by_hand}"),
            Remedy::TrustAsAdvised => {
                format!("Or, if that server holds this device's key, {by_hand}")
            }
            Remedy::TrustTheRecordedKey => format!(
                "If that server still has the key recorded for it, trust that key and revoke \
                 again; otherwise {by_hand}"
            ),
        };
        format!("{}. Nothing was removed there. {remedy}", self.reason)
    }
}

/// Why a server was not paired, with what lets it pair where `ssh` refused
/// the key it showed: asked as the phone asks, the server showed none of the
/// keys tried.
fn install_refusal(failure: &Failure, known_host: &KnownHost) -> String {
    match failure.refused {
        None => failure.message.clone(),
        Some(Refused::NoKeyType) => format!(
            "{} has no host key of a type the phone checks ({}). Nothing was installed",
            known_host.entry,
            openssh_host_key_algorithms()
        ),
        Some(Refused::OtherKey) => {
            let asked = openssh_host_key_algorithms();
            let asked = asked.split(',').collect::<Vec<_>>();
            let rejected = RejectedKey::of(known_host, &failure.shown, &asked);
            format!("{} Nothing was installed", rejected.sentence())
        }
    }
}

/// The keys known_hosts holds for the server pairing reaches, of the types
/// the phone checks, in the order it asks for them. The pin is the one the
/// server proves it holds when asked as the phone asks.
fn keys_to_ask_for(known_host: &KnownHost) -> Result<Vec<HostKey>, String> {
    let mut keys = trusted_keys(known_host).map_err(|untrusted| {
        format!(
            "{}. Nothing was installed",
            untrusted.reason(&known_host.entry, known_host)
        )
    })?;
    keys.retain(|key| host_key_type_rank(&key.key_type).is_some());
    keys.sort_by_key(|key| host_key_type_rank(&key.key_type));
    if keys.is_empty() {
        return Err(format!(
            "none of the keys known_hosts holds for {} is of a type the phone can check. Nothing \
             was installed",
            known_host.entry
        ));
    }
    Ok(keys)
}

/// Reads the receipt out of the remote's stdout.
///
/// The last non-empty line, not the whole stream: a login shell that prints a
/// banner before the forced program runs is common, and treating that banner as
/// a parse failure would report a *successful* install as a failed one.
fn parse_receipt(stdout: &str, host: &InventoryHost, version: u32) -> Result<ApplyReceipt, String> {
    let line = stdout
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .ok_or_else(|| {
            format!(
                "{} answered nothing; is hmux installed there? \
                 (scripts/provision-hmux-remote.mjs installs it)",
                host.host
            )
        })?;
    let receipt: ApplyReceipt = serde_json::from_str(line.trim()).map_err(|error| {
        format!(
            "{} did not answer with an install receipt ({error}): {}",
            host.host,
            first_line(line)
        )
    })?;
    if receipt.version != version {
        return Err(format!(
            "{} runs an hmux that speaks pairing apply version {} rather than {version}",
            host.host, receipt.version
        ));
    }
    Ok(receipt)
}

fn first_line(text: &str) -> String {
    let trimmed = text.trim();
    let line = trimmed.lines().next().unwrap_or("").trim();
    if line.len() > 200 {
        format!("{}…", &line[..200])
    } else {
        line.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pairing::host_key;
    use crate::pairing::inventory::SshInvocation;

    fn remote(auth: &str) -> InventoryHost {
        InventoryHost {
            id: "a".into(),
            name: "build box".into(),
            host: "10.0.0.4".into(),
            port: 22,
            user: "kattpish".into(),
            auth: auth.into(),
            key_path: None,
            known_hosts_name: None,
            target: HostTarget::Remote(SshInvocation::Explicit),
        }
    }

    #[test]
    fn a_login_banner_before_the_receipt_does_not_read_as_a_failed_install() {
        let stdout = "Welcome to build box\nLast login: yesterday\n\
             {\"version\":1,\"installed\":true,\"already_present\":false,\
             \"authorized_keys_path\":\"/home/k/.ssh/authorized_keys\",\
             \"host_key_fingerprint\":null}\n";
        let receipt = parse_receipt(stdout, &remote("auto"), APPLY_PROTOCOL_VERSION).unwrap();
        assert!(receipt.installed);
    }

    #[test]
    fn the_wire_receipt_keeps_the_v1_pin_field_for_deployed_controllers() {
        let receipt = ApplyReceipt {
            version: APPLY_PROTOCOL_VERSION,
            installed: true,
            already_present: false,
            authorized_keys_path: "/home/k/.ssh/authorized_keys".into(),
            connections: None,
            unmanaged: None,
        };
        let encoded = serialize_wire_receipt(&receipt, Some("SHA256:legacy")).unwrap();
        let wire: serde_json::Value = serde_json::from_str(&encoded).unwrap();

        assert_eq!(wire["host_key_fingerprint"], "SHA256:legacy");
    }

    #[test]
    fn a_server_with_no_hmux_says_so_instead_of_reporting_a_parse_error() {
        let error = parse_receipt("", &remote("auto"), APPLY_PROTOCOL_VERSION).unwrap_err();
        assert!(error.contains("provision-hmux-remote"), "{error}");
    }

    #[test]
    fn a_receipt_from_a_mismatched_protocol_version_is_refused() {
        let stdout = r#"{"version":9,"installed":true,"already_present":false,"authorized_keys_path":"x","host_key_fingerprint":null}"#;
        let error = parse_receipt(stdout, &remote("auto"), APPLY_PROTOCOL_VERSION).unwrap_err();
        assert!(error.contains("version 9"), "{error}");
    }

    /// A key-file change after rendering the QR must not replace the identity
    /// approved by the pre-mutation callback.
    #[test]
    fn the_installer_authorizes_the_pin_approved_before_the_key_file_changes() {
        let home = tempfile::tempdir().unwrap();
        let explicit = home.path().join("explicit_host_key.pub");
        std::fs::write(&explicit, "ssh-ed25519 AQID approved\n").unwrap();
        let approved = host_key::from_public_key_file(&explicit).unwrap().display;
        let installer = SshExecInstaller::new(
            home.path().to_path_buf(),
            "unused".into(),
            Some(approved.clone()),
        );
        std::fs::write(&explicit, "ssh-ed25519 BAUG changed\n").unwrap();
        let host = InventoryHost {
            id: "local".into(),
            name: "this laptop".into(),
            host: "127.0.0.1".into(),
            port: 22,
            user: "developer".into(),
            auth: "auto".into(),
            key_path: None,
            known_hosts_name: None,
            target: HostTarget::ThisLaptop,
        };

        let mut observed = None;
        let installed = installer
            .install(
                &host,
                &ApplyRequest::pairing(
                    "command=\"x\",restrict ssh-ed25519 AAAA hmux-pairing:d1",
                    vec![],
                ),
                None,
                &mut |pin| {
                    observed = Some(pin.to_owned());
                    Ok(())
                },
            )
            .unwrap();

        assert_eq!(installed, Installation::Managed);
        assert_eq!(observed.as_deref(), Some(approved.as_str()));
    }

    #[test]
    fn this_laptop_is_not_mutated_without_an_observed_pin() {
        let home = tempfile::tempdir().unwrap();
        let installer = SshExecInstaller::new(home.path().to_path_buf(), "unused".into(), None);
        let host = InventoryHost {
            id: "local".into(),
            name: "this laptop".into(),
            host: "127.0.0.1".into(),
            port: 22,
            user: "developer".into(),
            auth: "auto".into(),
            key_path: None,
            known_hosts_name: None,
            target: HostTarget::ThisLaptop,
        };

        let error = installer
            .install(
                &host,
                &ApplyRequest::pairing(
                    "command=\"x\",restrict ssh-ed25519 AAAA hmux-pairing:d1",
                    vec![],
                ),
                None,
                &mut |_| Ok(()),
            )
            .unwrap_err();

        assert!(error.contains("observed SSH host-key pin"), "{error}");
        assert!(!home.path().join(".ssh/authorized_keys").exists());
    }

    #[test]
    fn applying_locally_is_idempotent_and_reports_which_it_was() {
        let home = tempfile::tempdir().unwrap();
        let entry = "command=\"x\",restrict ssh-ed25519 AAAA hmux-pairing:d1";
        let request = ApplyRequest::pairing(entry, vec![]);
        let first = apply_locally(home.path(), &request).unwrap();
        assert!(!first.already_present);
        let second = apply_locally(home.path(), &request).unwrap();
        assert!(second.already_present);
        assert!(revoke_locally(home.path(), &request).unwrap().installed);
        assert!(
            !revoke_locally(home.path(), &request).unwrap().installed,
            "a second revoke removed nothing and must say so"
        );
    }
}
