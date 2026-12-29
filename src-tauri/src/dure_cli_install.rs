pub(crate) mod backend_actions;
mod commands;
pub(crate) mod previous_backend;

pub(crate) use commands::resolve_channel_dure_payload;
pub(crate) use commands::resolve_control_plane_companion;
#[cfg(any(windows, all(target_os = "linux", not(test))))]
pub(crate) use commands::installed_companion;
pub(crate) use dure_provider_adapter::cli_channel::DureChannelCommand;

use hebbian_bounded_process::CommandSpec;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_INSTALL_METADATA_BYTES: u64 = 64 * 1024;
const MAX_INSTALL_OUTPUT_BYTES: usize = 64 * 1024;
const INSTALL_TIMEOUT: Duration = Duration::from_secs(30);
const BACKEND_RECONCILE_TIMEOUT: Duration = Duration::from_secs(30);
/// The longest one attempt to start this computer's backend may take: it
/// installs the CLI ([`prepare_startup_channel`]), then activates the backend
/// ([`reconcile_backend_from_current_channel`]).
pub(crate) const STARTUP_ATTEMPT_ALLOWED: Duration =
    INSTALL_TIMEOUT.saturating_add(BACKEND_RECONCILE_TIMEOUT);
/// Long enough to check and delete dozens of releases on a slow disk.
const RELEASE_CLEANUP_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const MAX_LOGGED_FAILURE_CHARS: usize = 512;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DureCliIdentity {
    version: String,
    digest: String,
    install_root: String,
    executable_path: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DureCliInstallState {
    Current,
    Outdated,
    Missing,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DureCliInstallStatus {
    state: DureCliInstallState,
    installed: Option<DureCliIdentity>,
    available: DureCliIdentity,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallMetadata {
    schema_version: u32,
    build_id: String,
    source_digest: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DureCliInstallScope {
    ChannelPinned,
    StableGlobal,
}

impl DureCliInstallScope {
    fn for_channel(channel: &str) -> Self {
        if channel == "stable" {
            Self::StableGlobal
        } else {
            Self::ChannelPinned
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DureCliInstallFailureReceipt {
    schema_version: u32,
    error: CliFailure,
}

/// The `error` of a CLI failure receipt.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CliFailure {
    code: String,
    message: String,
}

/// What `dure backend activate|reconcile --json` writes to stderr when it fails.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BackendReconcileFailureReceipt {
    schema_version: u32,
    api_version: String,
    kind: String,
    error: CliFailure,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BackendReconcileReceipt {
    schema_version: u32,
    api_version: String,
    kind: String,
    status: String,
    profile: BackendReconcileProfile,
    authority: BackendReconcileAuthority,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BackendReconcileProfile {
    id: String,
    source: String,
    transport_kind: String,
    #[serde(default)]
    managed_authority: Option<crate::dure_backend_transport::BackendProfile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BackendReconcileAuthority {
    backend_id: String,
    generation: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ReconciledBackendAuthority {
    pub(crate) managed_authority: Option<crate::dure_backend_transport::BackendProfile>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BackendReconcileError {
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

#[tauri::command(async)]
pub(crate) async fn dure_cli_install_status() -> Result<DureCliInstallStatus, String> {
    tauri::async_runtime::spawn_blocking(install_status_from_current_channel)
        .await
        .map_err(|error| format!("Dure CLI status task failed: {error}"))?
}

#[tauri::command(async)]
pub(crate) async fn install_dure_cli(app: tauri::AppHandle) -> Result<(), String> {
    let resource_dir = crate::app_resources::resource_dir(&app)
        .map_err(|error| format!("resolve Dure CLI bundle resources failed: {error}"))?;
    tauri::async_runtime::spawn_blocking(move || {
        let instance = crate::app_instance::current()?;
        let channel = &instance.channel().name;
        let home = dirs::home_dir()
            .ok_or_else(|| "resolve home for Dure CLI install failed".to_string())?;
        install_for_channel(channel, &home, &resource_dir)
    })
    .await
    .map_err(|error| format!("Dure CLI install task failed: {error}"))?
}

pub(crate) fn prepare_startup_channel(channel: &str, resource_dir: &Path) -> Result<(), String> {
    if channel != "stable" {
        return Ok(());
    }
    let home =
        dirs::home_dir().ok_or_else(|| "resolve home for Dure CLI bootstrap failed".to_string())?;
    install_for_channel(channel, &home, resource_dir)
}

fn install_for_channel(channel: &str, home: &Path, resource_dir: &Path) -> Result<(), String> {
    // Manual retries use the same verified bundle as startup, even when the
    // installed CLI is missing or predates the current metadata schema.
    let Some(bundle) = commands::startup_bundle(channel, resource_dir) else {
        return install_channel_cli(channel, home);
    };
    let node = bundle
        .join("bin")
        .join(format!("node{}", std::env::consts::EXE_SUFFIX));
    validate_executable_file(&node, "bundled Dure Node runtime")?;
    let mut command = CommandSpec::new(node);
    command.arg(bundle.join("bin/lib/dure-cli-bootstrap.mjs"));
    command.arg(home).arg(channel);
    let output = hebbian_bounded_process::run(&command, INSTALL_TIMEOUT, MAX_INSTALL_OUTPUT_BYTES)
        .map_err(|error| format!("run bundled Dure CLI bootstrap failed: {}", error.stage()))?;
    if output.exceeded_limit {
        return Err("Dure CLI bootstrap output exceeded its limit".to_string());
    }
    if !output.status.success() {
        return Err(format!("Dure CLI bootstrap exited with {}", output.status));
    }
    read_cli_identity(&required_channel_cli(channel, home)?)?;
    Ok(())
}

fn install_channel_cli(channel: &str, home: &Path) -> Result<(), String> {
    let cli = required_channel_cli(channel, home)?;
    read_cli_identity(&cli)?;
    if DureCliInstallScope::for_channel(channel) == DureCliInstallScope::ChannelPinned {
        return Ok(());
    }
    let mut command = CommandSpec::new(cli);
    command.args(["install", "--global", "--json"]);
    let output = hebbian_bounded_process::run(
        &command,
        INSTALL_TIMEOUT,
        MAX_INSTALL_OUTPUT_BYTES,
    )
    .map_err(|error| format!("run Dure CLI installer failed: {}", error.stage()))?;
    if output.exceeded_limit {
        return Err("Dure CLI installer output exceeded its limit".to_string());
    }
    if output.status.success() {
        return Ok(());
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Err(if let Some(message) = install_failure_message(&output.stdout) {
        format!("Dure CLI install failed: {message}")
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("Dure CLI installer exited with {}", output.status)
    })
}

pub(crate) fn reconcile_backend_from_current_channel(
    channel: &str,
    profile_id: Option<&str>,
) -> Result<ReconciledBackendAuthority, BackendReconcileError> {
    let command = current_channel_reconcile(channel, profile_id)?;
    run_backend_reconcile(&command, profile_id)
}

/// Activates this app's backend once more, now that the app is open. On macOS
/// that replaces one whose app process is gone (#4060) or whose process runs at
/// a lowered priority (#4860); on Linux it replaces only one running at a
/// lowered priority. Any other backend stays.
pub(crate) fn replace_backend_of_a_gone_app(
    channel: &str,
) -> Result<ReconciledBackendAuthority, BackendReconcileError> {
    let mut command = current_channel_reconcile(channel, None)?;
    command.env("DURE_APP_IS_OPEN", "1");
    run_backend_reconcile(&command, None)
}

fn current_channel_reconcile(
    channel: &str,
    profile_id: Option<&str>,
) -> Result<CommandSpec, BackendReconcileError> {
    let fail = |code, message| BackendReconcileError { code, message };
    let home = dirs::home_dir().ok_or_else(|| {
        fail(
            "backend_reconcile_home_unavailable",
            "resolve home for Dure backend reconciliation failed".into(),
        )
    })?;
    let cli = required_channel_cli(channel, &home)
        .map_err(|message| fail("backend_reconcile_cli_unavailable", message))?;
    let (app_root, _) = crate::app_home::app_root_resolution()
        .map_err(|message| fail("backend_reconcile_home_unavailable", message))?;
    backend_reconcile_command(&cli, channel, &app_root, profile_id)
}

/// Runs a command from `backend_reconcile_command` and reads its receipt.
fn run_backend_reconcile(
    command: &CommandSpec,
    profile_id: Option<&str>,
) -> Result<ReconciledBackendAuthority, BackendReconcileError> {
    let fail = |code, message| BackendReconcileError { code, message };
    let output =
        hebbian_bounded_process::run(command, BACKEND_RECONCILE_TIMEOUT, MAX_INSTALL_OUTPUT_BYTES)
            .map_err(|error| {
                fail(
                    "backend_reconcile_process_failed",
                    format!("run Dure backend reconciliation failed: {}", error.stage()),
                )
            })?;
    if output.exceeded_limit {
        return Err(fail(
            "backend_reconcile_output_limit",
            "Dure backend reconciliation output exceeded its limit".into(),
        ));
    }
    if !output.status.success() {
        return Err(fail(
            "backend_reconcile_failed",
            backend_reconcile_failure(output.status, &output.stderr),
        ));
    }
    let receipt: BackendReconcileReceipt = serde_json::from_slice(&output.stdout)
        .map_err(|error| {
            fail(
                "backend_reconcile_receipt_invalid",
                format!("parse Dure backend reconciliation receipt failed: {error}"),
            )
        })?;
    validate_backend_reconcile_receipt(&receipt)
        .map_err(|message| fail("backend_reconcile_receipt_invalid", message))?;
    if profile_id.is_some_and(|expected| {
        receipt.profile.id != expected || receipt.profile.managed_authority.is_none()
    }) {
        return Err(fail(
            "backend_reconcile_not_managed",
            "Dure backend reconciliation did not select the managed local authority".into(),
        ));
    }
    Ok(ReconciledBackendAuthority {
        managed_authority: receipt.profile.managed_authority,
    })
}

/// Why a reconciliation failed, for the log: its exit status, then the code and
/// message of the CLI's error receipt when it wrote one (#1976).
fn backend_reconcile_failure(status: std::process::ExitStatus, stderr: &[u8]) -> String {
    let exited = format!("Dure backend reconciliation exited with {status}");
    let Ok(receipt) = serde_json::from_slice::<BackendReconcileFailureReceipt>(stderr) else {
        return exited;
    };
    let message: String = receipt
        .error
        .message
        .replace(char::is_control, " ")
        .chars()
        .take(MAX_LOGGED_FAILURE_CHARS)
        .collect();
    if receipt.schema_version != 1
        || receipt.api_version != "dure.backend-reconcile/v1"
        || receipt.kind != "dure.backend.reconcile_error"
        || !valid_token(&receipt.error.code)
        || message.trim().is_empty()
    {
        return exited;
    }
    format!("{exited}: {}: {}", receipt.error.code, message.trim())
}

/// The CLI reads its profile catalog from `DURE_ORCHESTRATION_HOME` before
/// `DURE_HOME`, and the app reads only `DURE_HOME`, else `~/.dure`. A CLI the
/// app runs for one of its profiles gets the app's own root and an empty
/// `DURE_ORCHESTRATION_HOME`, which the CLI reads as unset. So it acts on the
/// catalog the app shows, whatever the app's own environment holds (#1751).
fn use_app_catalog(command: &mut CommandSpec, app_root: &Path) {
    command
        .env("DURE_HOME", app_root)
        .env("DURE_ORCHESTRATION_HOME", "");
}

fn backend_reconcile_command(
    cli: &Path,
    channel: &str,
    app_root: &Path,
    profile_id: Option<&str>,
) -> Result<CommandSpec, BackendReconcileError> {
    let mut command = CommandSpec::new(cli);
    // Startup activates the verified channel bundle. Recovery follows the
    // current compatible owner instead of replacing it with this app's bundle.
    let operation = if profile_id.is_none() {
        "activate"
    } else {
        "reconcile"
    };
    command.args(["backend", operation]);
    if let Some(profile_id) = profile_id {
        if !valid_token(profile_id) {
            return Err(BackendReconcileError {
                code: "backend_reconcile_profile_invalid",
                message: "the managed backend profile identity is invalid".into(),
            });
        }
        command.args(["--backend", profile_id]);
    }
    command
        .arg("--json")
        .capture_stderr(true)
        .leaves_a_service(true);
    command
        .env(crate::app_channel::APP_CHANNEL_ENV, channel)
        // On a Mac a backend goes with the app process that started it
        // (cli/lib/local-backend-app-start.mjs).
        .env("DURE_APP_PROCESS_ID", std::process::id().to_string());
    use_app_catalog(&mut command, app_root);
    Ok(command)
}

fn validate_backend_reconcile_receipt(receipt: &BackendReconcileReceipt) -> Result<(), String> {
    let managed = receipt
        .profile
        .managed_authority
        .as_ref()
        .is_some_and(|profile| {
            profile.matches_reconcile_receipt(
                &receipt.profile.id,
                &receipt.profile.transport_kind,
                &receipt.authority.backend_id,
                &receipt.authority.generation,
            )
        });
    let status_matches_authority = (receipt.status == "ready" && managed)
        || (receipt.status == "external" && receipt.profile.managed_authority.is_none());
    if receipt.schema_version != 1
        || receipt.api_version != "dure.backend-reconcile/v1"
        || receipt.kind != "dure.backend.reconcile"
        || !status_matches_authority
        || !valid_token(&receipt.profile.id)
        || !matches!(receipt.profile.source.as_str(), "cli" | "environment" | "default")
        || !valid_token(&receipt.profile.transport_kind)
        || !valid_token(&receipt.authority.backend_id)
        || !valid_token(&receipt.authority.generation)
    {
        return Err("Dure backend reconciliation receipt is invalid".to_string());
    }
    Ok(())
}

/// Removes the releases earlier updates left and nothing on this computer uses
/// any more, and returns what the installed CLI says about it. The CLI alone
/// decides (`cli/lib/installed-releases.mjs`).
pub(crate) fn remove_unused_releases(channel: &str) -> Result<String, String> {
    let home = dirs::home_dir()
        .ok_or_else(|| "resolve home for the Dure release cleanup failed".to_string())?;
    let (app_root, _) = crate::app_home::app_root_resolution()?;
    let command =
        release_cleanup_command(&required_channel_cli(channel, &home)?, channel, &app_root);
    let output =
        hebbian_bounded_process::run(&command, RELEASE_CLEANUP_TIMEOUT, MAX_INSTALL_OUTPUT_BYTES)
            .map_err(|error| format!("run the Dure release cleanup failed: {}", error.stage()))?;
    // Exit 1 says in words what it left, and 2 on stderr why it could not look.
    let said = if output.stdout.is_empty() {
        &output.stderr
    } else {
        &output.stdout
    };
    Ok(String::from_utf8_lossy(said).trim().to_string())
}

fn release_cleanup_command(cli: &Path, channel: &str, app_root: &Path) -> CommandSpec {
    let mut command = CommandSpec::new(cli);
    command
        .args(["backend", "releases", "prune", "--yes"])
        .capture_stderr(true)
        .background_priority(true);
    command.env(crate::app_channel::APP_CHANNEL_ENV, channel);
    use_app_catalog(&mut command, app_root);
    command
}

fn install_status_from_current_channel() -> Result<DureCliInstallStatus, String> {
    let home =
        dirs::home_dir().ok_or_else(|| "resolve home for Dure CLI status failed".to_string())?;
    let channel = crate::app_channel::current_name()
        .map_err(|error| format!("resolve Dure app channel failed: {error}"))?;
    install_status_for_channel(&channel, &home)
}

fn install_status_for_channel(channel: &str, home: &Path) -> Result<DureCliInstallStatus, String> {
    let available = read_cli_identity(&required_channel_cli(channel, home)?)?;
    let installed = match DureCliInstallScope::for_channel(channel) {
        DureCliInstallScope::ChannelPinned => Some(available.clone()),
        DureCliInstallScope::StableGlobal => resolve_channel_dure_payload("stable", home)?
            .map(|path| read_cli_identity(&path))
            .transpose()?,
    };
    let state = installation_state(&available, installed.as_ref());
    Ok(DureCliInstallStatus {
        state,
        installed,
        available,
    })
}

fn required_channel_cli(channel: &str, home: &Path) -> Result<PathBuf, String> {
    resolve_channel_dure_payload(channel, home)?
        .ok_or_else(|| format!("Dure CLI payload is unavailable for app channel `{channel}`"))
}

fn install_failure_message(stdout: &[u8]) -> Option<String> {
    let receipt: DureCliInstallFailureReceipt = serde_json::from_slice(stdout).ok()?;
    if receipt.schema_version != 1
        || receipt.error.code != "dure_cli_install_failed"
        || receipt.error.message.trim().is_empty()
    {
        return None;
    }
    Some(receipt.error.message.trim().to_string())
}

fn channel_install_root(channel: &str, home: &Path) -> PathBuf {
    let root = home.join(".local").join("share").join("hebbian-ide-cli");
    if channel == "stable" {
        root
    } else {
        root.join("channels").join(channel)
    }
}

/// The folder that holds the channel's `dure` on Windows.
#[cfg(windows)]
pub(crate) fn command_folder(channel: &str, home: &Path) -> PathBuf {
    channel_install_root(channel, home).join("bin")
}

fn canonicalize_optional(path: &Path, label: &str) -> Result<Option<PathBuf>, String> {
    match dunce::canonicalize(path) {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("resolve {label} failed: {error}")),
    }
}

/// The app channel's `dure` command, served by its verified launcher
/// (`dure_provider_adapter::cli_channel`, which the control plane also uses).
pub(crate) fn resolve_channel_dure_command(
    channel: &str,
    home: &Path,
) -> Result<Option<DureChannelCommand>, String> {
    dure_provider_adapter::cli_channel::channel_dure_command(&channel_install_root(channel, home))
}

pub(crate) fn validate_executable_file(path: &Path, label: &str) -> Result<(), String> {
    let metadata = fs::metadata(path).map_err(|error| format!("inspect {label} failed: {error}"))?;
    if !metadata.is_file() {
        return Err(format!("{label} is not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(format!("{label} is not executable"));
        }
    }
    Ok(())
}

fn installation_state(
    available: &DureCliIdentity,
    installed: Option<&DureCliIdentity>,
) -> DureCliInstallState {
    match installed {
        None => DureCliInstallState::Missing,
        Some(installed) if installed.digest == available.digest => DureCliInstallState::Current,
        Some(_) => DureCliInstallState::Outdated,
    }
}

fn read_cli_identity(command: &Path) -> Result<DureCliIdentity, String> {
    let install_root = command
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| "Dure CLI command has no immutable install root".to_string())?;
    let metadata_path = install_root.join("install.json");
    let mut bytes = Vec::new();
    fs::File::open(&metadata_path)
        .map_err(|error| format!("read Dure CLI install metadata failed: {error}"))?
        .take(MAX_INSTALL_METADATA_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("read Dure CLI install metadata failed: {error}"))?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_INSTALL_METADATA_BYTES {
        return Err("Dure CLI install metadata size is invalid".to_string());
    }
    let metadata: InstallMetadata = serde_json::from_slice(&bytes)
        .map_err(|error| format!("parse Dure CLI install metadata failed: {error}"))?;
    let root_name = install_root.file_name().and_then(|value| value.to_str());
    if metadata.schema_version != 3
        || root_name != Some(metadata.build_id.as_str())
        || !valid_token(&metadata.build_id)
        || !valid_digest(&metadata.source_digest)
    {
        return Err("Dure CLI install metadata is invalid".to_string());
    }
    Ok(DureCliIdentity {
        version: metadata.build_id,
        digest: metadata.source_digest,
        install_root: install_root
            .to_str()
            .ok_or_else(|| "Dure CLI install root is not UTF-8".to_string())?
            .to_string(),
        executable_path: command
            .to_str()
            .ok_or_else(|| "Dure CLI command path is not UTF-8".to_string())?
            .to_string(),
    })
}

fn valid_token(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && value.len() <= 128
        && bytes
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-'))
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::fixture_executable::write_fixture_executable;

    /// The catalog variables `command` sets, in order.
    pub(super) fn app_catalog_environment(command: &CommandSpec) -> Vec<(&str, &str)> {
        command
            .environment()
            .iter()
            .filter_map(|(key, value)| Some((key.to_str()?, value.to_str()?)))
            .filter(|(key, _)| matches!(*key, "DURE_HOME" | "DURE_ORCHESTRATION_HOME"))
            .collect()
    }

    #[test]
    fn the_release_cleanup_reads_the_home_the_app_uses() {
        let command =
            release_cleanup_command(Path::new("/cli/dure"), "stable", Path::new("/app/home"));
        assert_eq!(
            command.arguments(),
            ["backend", "releases", "prune", "--yes"]
        );
        assert_eq!(
            app_catalog_environment(&command),
            [("DURE_HOME", "/app/home"), ("DURE_ORCHESTRATION_HOME", "")]
        );
    }

    #[test]
    fn backend_reconcile_reads_the_catalog_the_app_shows() {
        for profile_id in [None, Some("local")] {
            let command = backend_reconcile_command(
                Path::new("/bin/dure"),
                "stable",
                Path::new("/app/.dure"),
                profile_id,
            )
            .unwrap();

            assert_eq!(
                app_catalog_environment(&command),
                [("DURE_HOME", "/app/.dure"), ("DURE_ORCHESTRATION_HOME", "")],
                "{profile_id:?}"
            );
            let app = std::process::id().to_string();
            assert!(
                command
                    .environment()
                    .iter()
                    .any(|(key, value)| key == "DURE_APP_PROCESS_ID" && value == app.as_str()),
                "{profile_id:?}"
            );
        }
    }

    fn identity(version: &str, digest: &str) -> DureCliIdentity {
        DureCliIdentity {
            version: version.to_string(),
            digest: digest.to_string(),
            install_root: format!("/immutable/{version}"),
            executable_path: format!("/immutable/{version}/bin/dure"),
        }
    }

    fn backend_reconcile_receipt(
        status: &str,
        transport_kind: &str,
    ) -> BackendReconcileReceipt {
        BackendReconcileReceipt {
            schema_version: 1,
            api_version: "dure.backend-reconcile/v1".to_string(),
            kind: "dure.backend.reconcile".to_string(),
            status: status.to_string(),
            profile: BackendReconcileProfile {
                id: "local".to_string(),
                source: "default".to_string(),
                transport_kind: transport_kind.to_string(),
                managed_authority: (status == "ready" && transport_kind == "local")
                    .then(|| serde_json::from_str(r#"{"id":"local","default":true,"transport":{"kind":"local","endpoint":{"kind":"unix_socket","path":"/tmp/dure.sock"}},"auth":{"kind":"peer"},"trust":{"kind":"local_peer"},"expected":{"backendId":"dure-local","generation":"local-v1-11111111111111111111111111111111","protocol":{"minimum":{"major":1,"minor":0},"maximum":{"major":1,"minor":0}},"capabilities":[]},"deadlineMs":10000}"#).unwrap()),
            },
            authority: BackendReconcileAuthority {
                backend_id: "dure-local".to_string(),
                generation: "local-v1-11111111111111111111111111111111".to_string(),
            },
        }
    }

    #[cfg(unix)]
    fn install_test_payload(
        home: &Path,
        channel: &str,
        version: &str,
        digest: &str,
    ) -> DureCliIdentity {
        use std::os::unix::fs::symlink;

        let root = channel_install_root(channel, home);
        let version_root = root.join("versions").join(version);
        let bin = version_root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let cli = bin.join("dure");
        write_fixture_executable(&cli, "#!/bin/sh\nexit 0\n");
        fs::write(
            version_root.join("install.json"),
            format!(
                "{{\"schemaVersion\":3,\"buildId\":\"{version}\",\"sourceDigest\":\"{digest}\"}}"
            ),
        )
        .unwrap();
        symlink(format!("versions/{version}"), root.join("current")).unwrap();
        read_cli_identity(&cli.canonicalize().unwrap()).unwrap()
    }

    #[test]
    fn compares_the_installed_cli_with_the_channel_pinned_digest() {
        let available = identity("available", &"a".repeat(64));
        let current = identity("same-bytes", &"a".repeat(64));
        let outdated = identity("old", &"b".repeat(64));

        assert_eq!(
            installation_state(&available, Some(&current)),
            DureCliInstallState::Current
        );
        assert_eq!(
            installation_state(&available, Some(&outdated)),
            DureCliInstallState::Outdated
        );
        assert_eq!(
            installation_state(&available, None),
            DureCliInstallState::Missing
        );
    }

    #[cfg(unix)]
    #[test]
    fn development_status_uses_the_channel_pinned_install() {
        let home = tempfile::tempdir().unwrap();
        install_test_payload(
            home.path(),
            "stable",
            "0.1.4+stable",
            &"b".repeat(64),
        );
        let channel = "dev-status-a1b2c3d4";
        let expected = install_test_payload(
            home.path(),
            channel,
            "0.1.4+channel",
            &"a".repeat(64),
        );

        let status = install_status_for_channel(channel, home.path()).unwrap();

        assert_eq!(status.state, DureCliInstallState::Current);
        assert_eq!(status.installed, Some(expected.clone()));
        assert_eq!(status.available, expected);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn packaged_retry_bootstraps_before_reading_the_legacy_install() {
        let home = tempfile::tempdir().unwrap();
        let resources = tempfile::tempdir().unwrap();
        let installed = install_test_payload(home.path(), "stable", "0.1.4+old", &"a".repeat(64));
        let metadata_path = Path::new(&installed.install_root).join("install.json");
        let current_metadata = fs::read_to_string(&metadata_path).unwrap();
        fs::write(
            &metadata_path,
            current_metadata.replace("\"schemaVersion\":3", "\"schemaVersion\":2"),
        ).unwrap();
        assert!(read_cli_identity(Path::new(&installed.executable_path)).is_err());
        let bin = resources.path().join("resources/dure-cli/current/bin");
        fs::create_dir_all(&bin).unwrap();
        let node = bin.join("node");
        write_fixture_executable(&node, concat!(
            "#!/bin/sh\n",
            "[ \"$3\" = stable ] || exit 91\n",
            "sed 's/\"schemaVersion\":2/\"schemaVersion\":3/' \"$2/.local/share/hebbian-ide-cli/current/install.json\" > \"$2/repaired.json\"\n",
            "mv \"$2/repaired.json\" \"$2/.local/share/hebbian-ide-cli/current/install.json\"\n",
        ));

        install_for_channel("stable", home.path(), resources.path()).unwrap();
        assert_eq!(
            read_cli_identity(Path::new(&installed.executable_path)).unwrap(),
            installed,
        );
    }

    #[test]
    fn only_stable_owns_global_cli_promotion() {
        assert_eq!(
            DureCliInstallScope::for_channel("stable"),
            DureCliInstallScope::StableGlobal
        );
        assert_eq!(
            DureCliInstallScope::for_channel("dev-status-a1b2c3d4"),
            DureCliInstallScope::ChannelPinned
        );
    }

    #[test]
    fn reads_a_bounded_structured_installer_failure() {
        let receipt = br#"{"schemaVersion":1,"error":{"code":"dure_cli_install_failed","message":"immutable install refused"}}"#;
        assert_eq!(
            install_failure_message(receipt).as_deref(),
            Some("immutable install refused")
        );
        assert_eq!(
            install_failure_message(
                br#"{"schemaVersion":1,"error":{"code":"other","message":"wrong authority"}}"#
            ),
            None
        );
    }

    #[cfg(unix)]
    const RECONCILE_EXITED: &str = "Dure backend reconciliation exited with exit status: 2";

    #[cfg(unix)]
    fn reconcile_error_receipt(code: &str, message: &str) -> String {
        serde_json::json!({
            "schemaVersion": 1,
            "apiVersion": "dure.backend-reconcile/v1",
            "kind": "dure.backend.reconcile_error",
            "error": { "code": code, "message": message },
        })
        .to_string()
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_reconcile_logs_the_error_the_cli_wrote() {
        let root = tempfile::tempdir().unwrap();
        let cli = root.path().join("dure");
        let receipt = reconcile_error_receipt(
            "recovering",
            "the local backend is switching to a verified generation; retry this operation",
        );
        write_fixture_executable(
            &cli,
            format!("#!/bin/sh\nprintf '%s\\n' '{receipt}' >&2\nexit 2\n"),
        );
        let command = backend_reconcile_command(&cli, "stable", root.path(), None).unwrap();

        let error = run_backend_reconcile(&command, None).unwrap_err();

        assert_eq!(error.code, "backend_reconcile_failed");
        assert_eq!(
            error.message,
            format!(
                "{RECONCILE_EXITED}: recovering: the local backend is switching to a verified \
                 generation; retry this operation"
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_reconcile_without_a_valid_receipt_logs_only_its_exit() {
        use std::os::unix::process::ExitStatusExt;

        let status = std::process::ExitStatus::from_raw(2 << 8);
        for stderr in [
            String::new(),
            "node: internal error\n".to_string(),
            reconcile_error_receipt("not a token", "refused"),
            reconcile_error_receipt("recovering", " \n "),
        ] {
            assert_eq!(
                backend_reconcile_failure(status, stderr.as_bytes()),
                RECONCILE_EXITED,
                "{stderr}"
            );
        }
        assert_eq!(
            backend_reconcile_failure(
                status,
                reconcile_error_receipt("recovering", "one\ntwo").as_bytes()
            ),
            format!("{RECONCILE_EXITED}: recovering: one two")
        );
    }

    #[test]
    fn reads_only_an_exact_immutable_install_identity() {
        let root = tempfile::tempdir().unwrap();
        let version = "0.1.4+abc";
        let install_root = root.path().join("versions").join(version);
        let bin = install_root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let command = bin.join("dure.mjs");
        fs::write(&command, "#!/usr/bin/env node\n").unwrap();
        fs::write(
            install_root.join("install.json"),
            format!(
                "{{\"schemaVersion\":3,\"buildId\":\"{version}\",\"sourceDigest\":\"{}\"}}",
                "a".repeat(64)
            ),
        )
        .unwrap();

        assert_eq!(read_cli_identity(&command).unwrap().version, version);
        fs::write(
            install_root.join("install.json"),
            format!(
                "{{\"schemaVersion\":3,\"buildId\":\"other\",\"sourceDigest\":\"{}\"}}",
                "a".repeat(64)
            ),
        )
        .unwrap();
        assert!(read_cli_identity(&command).is_err());
    }

    #[test]
    fn reads_install_metadata_with_full_advertised_capability_list() {
        let root = tempfile::tempdir().unwrap();
        let version = "0.3.96+abc1234567890def";
        let install_root = root.path().join("versions").join(version);
        let bin = install_root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let command = bin.join("dure.mjs");
        fs::write(&command, "#!/usr/bin/env node\n").unwrap();
        let limit = dure_app_protocol::MAX_ADVERTISED_BACKEND_CAPABILITIES_V1;
        let capabilities: Vec<String> = (0..limit)
            .map(|index| {
                format!("agent_runtime.capability_limit_check.long_feature_name_{index:0>4}.v1")
            })
            .collect();
        let payload = serde_json::to_string_pretty(&serde_json::json!({
            "schemaVersion": 3,
            "buildId": version,
            "packageVersion": "0.3.96",
            "sourceDigest": "a".repeat(64),
            "command": command.to_string_lossy(),
            "controlPlaneCommand": install_root.join("bin/dure-control-plane").to_string_lossy(),
            "compatibilityCommands": [],
            "bundle": {
                "schemaVersion": 2,
                "artifactDigest": "b".repeat(64),
                "controlPlane": {
                    "apiVersion": "dure.control_plane/v1",
                    "kind": "dure.control_plane.identity",
                    "capabilities": capabilities,
                },
            },
        }))
        .unwrap();
        assert!(
            payload.len() > 16 * 1024,
            "fixture must exceed the legacy 16 KiB limit so future limit raises are caught"
        );
        fs::write(install_root.join("install.json"), format!("{payload}\n")).unwrap();

        assert_eq!(read_cli_identity(&command).unwrap().version, version);
    }

    #[cfg(unix)]
    #[test]
    fn resolves_only_an_immutable_channel_payload() {
        use std::os::unix::fs::symlink;

        let home = tempfile::tempdir().unwrap();
        let channel = "dev-test-a1b2c3d4";
        let root = channel_install_root(channel, home.path());
        let version = root.join("versions/0.1.4+test/bin");
        fs::create_dir_all(&version).unwrap();
        let cli = version.join("dure");
        write_fixture_executable(&cli, "#!/bin/sh\nexit 0\n");
        symlink("versions/0.1.4+test", root.join("current")).unwrap();

        assert_eq!(
            resolve_channel_dure_payload(channel, home.path()).unwrap(),
            Some(cli.canonicalize().unwrap())
        );

        fs::remove_file(root.join("current")).unwrap();
        let outside = home.path().join("outside-version/bin");
        fs::create_dir_all(&outside).unwrap();
        let outside_cli = outside.join("dure");
        write_fixture_executable(&outside_cli, "#!/bin/sh\nexit 0\n");
        symlink(outside.parent().unwrap(), root.join("current")).unwrap();
        assert!(resolve_channel_dure_payload(channel, home.path())
            .unwrap_err()
            .contains("escaped"));
    }

    #[test]
    fn missing_channel_payload_is_optional() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(
            resolve_channel_dure_payload("dev-test-a1b2c3d4", home.path()).unwrap(),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolves_only_the_verified_channel_launcher_for_pane_commands() {
        use std::os::unix::fs::symlink;

        let home = tempfile::tempdir().unwrap();
        let channel = "dev-launcher-a1b2c3d4";
        let root = channel_install_root(channel, home.path());
        let launcher = root.join("launcher/dure.mjs");
        let commands = root.join("bin");
        fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        fs::create_dir_all(&commands).unwrap();
        write_fixture_executable(&launcher, "#!/bin/sh\nexit 0\n");
        symlink("../launcher/dure.mjs", commands.join("dure")).unwrap();

        let resolved = resolve_channel_dure_command(channel, home.path())
            .unwrap()
            .unwrap();
        assert_eq!(resolved.directory, commands.canonicalize().unwrap());
        assert_eq!(resolved.executable, launcher.canonicalize().unwrap());

        fs::remove_file(commands.join("dure")).unwrap();
        let bypass = root.join("versions/old/bin/dure.mjs");
        fs::create_dir_all(bypass.parent().unwrap()).unwrap();
        write_fixture_executable(&bypass, "#!/bin/sh\nexit 0\n");
        symlink("../versions/old/bin/dure.mjs", commands.join("dure")).unwrap();
        assert!(resolve_channel_dure_command(channel, home.path())
            .unwrap_err()
            .contains("bypassed"));
    }

    #[test]
    fn reconciliation_receipt_cannot_claim_an_external_transport_is_locally_ready() {
        assert!(validate_backend_reconcile_receipt(&backend_reconcile_receipt(
            "ready", "local"
        ))
        .is_ok());
        assert!(validate_backend_reconcile_receipt(&backend_reconcile_receipt(
            "external", "ssh"
        ))
        .is_ok());
        assert!(validate_backend_reconcile_receipt(&backend_reconcile_receipt(
            "ready", "ssh"
        ))
        .is_err());
    }
}
