use crate::host_tools::{sha256_hex, HostTool, HostTools};
use crate::remote_path::RemotePosixPath;
use crate::ssh::host_location::{host_location_probe, remote_home_of, remote_runtime_of};
use hmux_client::gateway_invocation::runtime_invocation;
use serde::Deserialize;
use std::path::Path;

const MAX_INSTALLER_BYTES: u64 = 256 * 1024;
const MAX_MANIFEST_BYTES: u64 = 16 * 1024;

#[derive(Debug, Eq, PartialEq)]
enum InstallPlan {
    Current,
    Activate,
    Install,
}

/// 한 상자에 무슨 일이 있었나.
///
/// 셋을 하나로 접으면 "이미 최신이라 아무것도 안 했다" 가 실패와 구별되지
/// 않는다 — 화면은 잘 되어 있는 상자를 빨갛게 그리게 된다.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ProvisionOutcome {
    /// 이미 이 빌드를 돌리고 있었다.
    ///
    /// 빠른 경로로 왔다면 왕복 한 번만 썼다. 느린 경로로 왔다면 설치
    /// 스크립트는 올라갔지만 hmux 바이너리는 하나도 안 올렸다 — 그 둘을
    /// 갈라 말하지 않는 이유는, 화면이 물어보는 것이 "이 상자가 최신인가"
    /// 하나이기 때문이다.
    AlreadyCurrent,
    /// 바이트는 이미 있었고 `current` 만 옮겼다.
    Activated,
    /// 올려서 설치했다.
    Installed,
    /// This build is on the box and this app's sessions start from its own
    /// version folder, but `current` answers with another build: the
    /// installer keeps a newer release there instead of moving it back.
    KeptNewer,
}

/// What a full installer run did. The plan was read before the installer took
/// the box's install lock, so the build `current` answers with afterwards
/// decides: another build means the installer kept a newer release (or,
/// rarely, another computer moved `current` in the moment since).
fn settled_outcome(
    plan: InstallPlan,
    build_id: &str,
    current_build: Option<&str>,
) -> ProvisionOutcome {
    if current_build.is_some_and(|current| current != build_id) {
        return ProvisionOutcome::KeptNewer;
    }
    match plan {
        InstallPlan::Current => ProvisionOutcome::AlreadyCurrent,
        InstallPlan::Activate => ProvisionOutcome::Activated,
        InstallPlan::Install => ProvisionOutcome::Installed,
    }
}

/// 무슨 일이 있었는지와, 무엇으로 맞췄는지.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Provisioned {
    pub(crate) outcome: ProvisionOutcome,
    pub(crate) build_id: String,
    pub(crate) target_triple: String,
    #[serde(skip_serializing)]
    runtime: RemoteHmuxRuntimeLocation,
}

impl Provisioned {
    pub(crate) fn runtime(&self) -> &RemoteHmuxRuntimeLocation {
        &self.runtime
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RemoteHmuxRuntimeLocation {
    home: RemotePosixPath,
    executable: RemotePosixPath,
}

impl RemoteHmuxRuntimeLocation {
    fn versioned(home: RemotePosixPath, build_id: &str) -> Result<Self, String> {
        let executable = home
            .join_relative(&format!(
                ".local/share/hmux/versions/{build_id}/bin/hmux-runtime"
            ))
            .map_err(|error| format!("remote_hmux_provision_runtime_invalid: {error}"))?;
        Ok(Self { home, executable })
    }

    fn observed(home: RemotePosixPath, executable: RemotePosixPath) -> Self {
        Self { home, executable }
    }

    pub(crate) fn home(&self) -> &RemotePosixPath {
        &self.home
    }

    pub(crate) fn executable(&self) -> &RemotePosixPath {
        &self.executable
    }

    /// The `hmux` of the same build, installed beside the runtime.
    pub(crate) fn cli(&self) -> Result<RemotePosixPath, String> {
        self.executable
            .parent()
            .ok_or_else(|| "remote runtime has no folder".to_string())?
            .join_relative("hmux")
    }

    #[cfg(test)]
    pub(crate) fn fixture(home: &str, executable: &str) -> Self {
        Self {
            home: RemotePosixPath::from_absolute(home)
                .expect("remote home path fixture must be absolute"),
            executable: RemotePosixPath::from_absolute(executable)
                .expect("remote executable path fixture must be absolute"),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InstallManifest {
    schema_version: u16,
    build_id: String,
    package_version: String,
    profile: String,
    target_triple: String,
    protocol: InstallProtocol,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallProtocol {
    minimum: String,
    maximum: String,
}

/// The installer's digest of a whole tree, from the digests of its programs.
fn tree_digest(manifest: &[u8], cli: &str, runtime: &str) -> String {
    sha256_hex(
        format!(
            "{}  install.json\n{}  bin/hmux\n{}  bin/hmux-runtime\n",
            sha256_hex(manifest),
            cli,
            runtime
        )
        .as_bytes(),
    )
}

fn plan_install(
    build_id: &str,
    expected_digest: &str,
    current: Option<&str>,
    installed_digest: Option<&str>,
) -> Result<InstallPlan, String> {
    let Some(installed_digest) = installed_digest else {
        return Ok(InstallPlan::Install);
    };
    if installed_digest != expected_digest {
        return Err(format!(
            "remote_hmux_provision_build_id_conflict: {build_id} is installed with different bytes"
        ));
    }
    if current == Some(&format!("versions/{build_id}")) {
        Ok(InstallPlan::Current)
    } else {
        Ok(InstallPlan::Activate)
    }
}

fn read_bounded(path: &Path, max_bytes: u64, label: &str) -> Result<Vec<u8>, String> {
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("remote_hmux_provision_bundle_unavailable: {label}: {error}"))?;
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.len() == 0
        || metadata.len() > max_bytes
    {
        return Err(format!(
            "remote_hmux_provision_bundle_invalid: {label} is not a bounded regular file"
        ));
    }
    std::fs::read(path)
        .map_err(|error| format!("remote_hmux_provision_bundle_unavailable: {label}: {error}"))
}

fn safe_build_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().enumerate().all(|(index, byte)| {
            byte.is_ascii_alphanumeric() || (index > 0 && matches!(byte, b'.' | b'_' | b'+' | b'-'))
        })
}

/// The small part of the bundle: enough to know which build this app carries.
/// The unattended currency sweep asks this of every paired box; the answer is
/// almost always "already current", so the two programs are read, or
/// downloaded, only for a box that needs them.
struct BundledManifest {
    build_id: String,
    package_version: String,
    installer: Vec<u8>,
    manifest: Vec<u8>,
}

fn validated_manifest_identity(manifest: &[u8], triple: &str) -> Result<(String, String), String> {
    let parsed: InstallManifest = serde_json::from_slice(manifest)
        .map_err(|error| format!("remote_hmux_provision_bundle_invalid: manifest: {error}"))?;
    if parsed.schema_version != 1
        || !safe_build_id(&parsed.build_id)
        || parsed.package_version.is_empty()
        || parsed.profile != "release"
        || parsed.target_triple != triple
        || parsed.protocol.minimum != "1.0"
        || parsed.protocol.maximum != "1.0"
    {
        return Err("remote_hmux_provision_bundle_invalid: manifest contract mismatch".to_string());
    }
    Ok((parsed.build_id, parsed.package_version))
}

#[cfg(test)]
fn validated_build_id(manifest: &[u8], triple: &str) -> Result<String, String> {
    validated_manifest_identity(manifest, triple).map(|(build_id, _)| build_id)
}

fn load_manifest(resources: &Path, triple: &str) -> Result<BundledManifest, String> {
    let root = resources.join("hmux-remote").join(triple);
    if !root.is_dir() {
        return Err(format!(
            "remote_hmux_provision_bundle_unavailable: this Dure build does not carry a Hmux runtime for {triple}"
        ));
    }
    let installer = read_bounded(
        &resources.join("install-hmux.sh"),
        MAX_INSTALLER_BYTES,
        "installer",
    )?;
    let manifest = read_bounded(&root.join("install.json"), MAX_MANIFEST_BYTES, "manifest")?;
    let (build_id, package_version) = validated_manifest_identity(&manifest, triple)?;
    Ok(BundledManifest {
        build_id,
        package_version,
        installer,
        manifest,
    })
}

fn exec_checked(
    opts: &crate::ssh::SshOptions,
    command: &str,
    code: &str,
) -> Result<crate::ssh::ExecResult, String> {
    let result =
        crate::ssh::exec_once(opts, command).map_err(|error| format!("{code}: {error}"))?;
    if result.code == 0 {
        return Ok(result);
    }
    let detail = result.stderr.trim();
    Err(if detail.is_empty() {
        format!("{code}: remote command exited {}", result.code)
    } else {
        format!("{code}: {detail}")
    })
}

fn platform(opts: &crate::ssh::SshOptions) -> Result<&'static str, String> {
    match crate::remote_platform::detect_remote_triple(opts) {
        Ok(triple) => Ok(triple),
        Err(crate::remote_platform::RemotePlatformError::Probe(detail)) => {
            Err(format!("remote_hmux_provision_platform_failed: {detail}"))
        }
        Err(crate::remote_platform::RemotePlatformError::Unsupported { system, machine }) => {
            Err(format!(
                "remote_hmux_provision_unsupported_platform: no bundled Hmux for {system} {machine}"
            ))
        }
    }
}

struct PreparedStaging {
    path: String,
    home: RemotePosixPath,
}

fn prepare_staging(opts: &crate::ssh::SshOptions) -> Result<PreparedStaging, String> {
    let result = exec_checked(
        opts,
        "set -eu; umask 077; home=$(CDPATH= cd -- \"$HOME\" && pwd -P); hmux_staging=$(mktemp -d /tmp/dure-hmux-provision.XXXXXX); chmod 700 \"$hmux_staging\"; mkdir -m 700 \"$hmux_staging/tree\" \"$hmux_staging/tree/bin\"; printf 'home=%s\\nstaging=%s\\n' \"$home\" \"$hmux_staging\"",
        "remote_hmux_provision_stage_failed",
    )?;
    let staging = result
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix("staging="))
        .unwrap_or_default();
    let suffix = staging
        .strip_prefix("/tmp/dure-hmux-provision.")
        .unwrap_or_default();
    if suffix.len() != 6 || !suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(
            "remote_hmux_provision_stage_failed: remote staging path is invalid".to_string(),
        );
    }
    let home = result
        .stdout
        .split('\n')
        .find_map(remote_home_of)
        .ok_or_else(|| {
            "remote_hmux_provision_stage_failed: remote home is unavailable".to_string()
        })?;
    Ok(PreparedStaging {
        path: staging.to_string(),
        home,
    })
}

fn upload(opts: &crate::ssh::SshOptions, path: String, bytes: &[u8]) -> Result<(), String> {
    crate::ssh::upload(opts, &path, bytes, crate::ssh::UploadCheck::Sha256)
        .map_err(|error| format!("remote_hmux_provision_upload_failed: {error}"))
}

fn current_and_installed_digest(
    opts: &crate::ssh::SshOptions,
    staging: &str,
    build_id: &str,
) -> Result<(Option<String>, Option<String>), String> {
    let build = crate::shell_words::quote(build_id);
    let probe = exec_checked(
        opts,
        &format!(
            "set -eu; hmux_root=\"$HOME/.local/share/hmux\"; if [ -L \"$hmux_root/current\" ]; then printf 'current=%s\\n' \"$(readlink \"$hmux_root/current\")\"; fi; if [ -e \"$hmux_root/versions\"/{build} ] || [ -L \"$hmux_root/versions\"/{build} ]; then printf 'installed=1\\n'; fi"
        ),
        "remote_hmux_provision_probe_failed",
    )?;
    let current = probe
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix("current="))
        .map(str::to_string);
    if !probe.stdout.lines().any(|line| line == "installed=1") {
        return Ok((current, None));
    }
    let digest = exec_checked(
        opts,
        &format!(
            "HMUX_PREBUILT_DIR=\"$HOME/.local/share/hmux/versions\"/{build} sh {} --print-prebuilt-digest",
            crate::shell_words::quote(&format!("{staging}/install-hmux.sh"))
        ),
        "remote_hmux_provision_installed_build_unreadable",
    )?
    .stdout
    .trim()
    .to_string();
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err("remote_hmux_provision_installed_build_unreadable: invalid digest".to_string());
    }
    Ok((current, Some(digest)))
}

/// Why a setup stopped before it put its tree on the Host.
#[derive(Debug)]
enum Stopped {
    /// An app update replaced what the setup had begun with.
    Updated,
    Failed(String),
}

impl From<String> for Stopped {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

/// Runs a setup, and once more from the start when an app update got in
/// between: the second one finds the new version's files throughout.
fn from_one_version<T>(mut setup: impl FnMut() -> Result<T, Stopped>) -> Result<T, String> {
    let mut result = setup();
    if matches!(result, Err(Stopped::Updated)) {
        result = setup();
    }
    result.map_err(|stopped| match stopped {
        Stopped::Updated => "remote_hmux_provision_bundle_unavailable: Dure was updated again while it set up this host".into(),
        Stopped::Failed(error) => error,
    })
}

fn listed_digest(
    tools: &HostTools,
    triple: &str,
    bundle: &BundledManifest,
) -> Result<String, String> {
    Ok(tree_digest(
        &bundle.manifest,
        &tools.digest(triple, HostTool::Hmux)?,
        &tools.digest(triple, HostTool::HmuxRuntime)?,
    ))
}

/// The two programs, when they and the app's manifest are still the ones the
/// setup began with. The Host keeps a build under its ID for good.
fn read_programs(
    tools: &HostTools,
    triple: &str,
    bundle: &BundledManifest,
    digest: &str,
) -> Result<[Vec<u8>; 2], Stopped> {
    let cli = tools.read(triple, HostTool::Hmux)?;
    let runtime = tools.read(triple, HostTool::HmuxRuntime)?;
    let read = tree_digest(&bundle.manifest, &sha256_hex(&cli), &sha256_hex(&runtime));
    if read != digest || load_manifest(tools.resources(), triple)?.manifest != bundle.manifest {
        return Err(Stopped::Updated);
    }
    Ok([cli, runtime])
}

fn ensure_inner(
    opts: &crate::ssh::SshOptions,
    staging: &str,
    tools: &HostTools,
    triple: &str,
    bundle: &BundledManifest,
) -> Result<ProvisionOutcome, Stopped> {
    let digest = listed_digest(tools, triple, bundle)?;
    let installer_path = format!("{staging}/install-hmux.sh");
    upload(opts, installer_path.clone(), &bundle.installer)?;
    exec_checked(
        opts,
        &format!("chmod 700 {}", crate::shell_words::quote(&installer_path)),
        "remote_hmux_provision_stage_failed",
    )?;
    let (current, installed_digest) =
        current_and_installed_digest(opts, staging, &bundle.build_id)?;
    let plan = plan_install(
        &bundle.build_id,
        &digest,
        current.as_deref(),
        installed_digest.as_deref(),
    )?;
    match plan {
        InstallPlan::Current | InstallPlan::Activate => {
            exec_checked(
                opts,
                &format!(
                    "HMUX_EXPECTED_DIGEST={} HMUX_PREBUILT_DIR=\"$HOME/.local/share/hmux/versions\"/{} HMUX_INSTALL_LOCK_WAIT_SECONDS=15 sh {}",
                    crate::shell_words::quote(&digest),
                    crate::shell_words::quote(&bundle.build_id),
                    crate::shell_words::quote(&installer_path)
                ),
                "remote_hmux_provision_install_refused",
            )?;
        }
        InstallPlan::Install => {
            let [cli, runtime] = read_programs(tools, triple, bundle, &digest)?;
            let tree = format!("{staging}/tree");
            upload(opts, format!("{tree}/install.json"), &bundle.manifest)?;
            upload(opts, format!("{tree}/bin/hmux"), &cli)?;
            upload(opts, format!("{tree}/bin/hmux-runtime"), &runtime)?;
            exec_checked(
                opts,
                &format!(
                    "chmod 644 {manifest}; chmod 755 {cli} {runtime}; HMUX_EXPECTED_DIGEST={digest} HMUX_PREBUILT_DIR={tree} HMUX_INSTALL_LOCK_WAIT_SECONDS=15 sh {installer}",
                    manifest = crate::shell_words::quote(&format!("{tree}/install.json")),
                    cli = crate::shell_words::quote(&format!("{tree}/bin/hmux")),
                    runtime = crate::shell_words::quote(&format!("{tree}/bin/hmux-runtime")),
                    digest = crate::shell_words::quote(&digest),
                    tree = crate::shell_words::quote(&tree),
                    installer = crate::shell_words::quote(&installer_path),
                ),
                "remote_hmux_provision_install_refused",
            )?;
        }
    }
    // After every plan, a box that did nothing included: the commands must
    // really run, so "already current" names the build that answered rather
    // than where a link points, and that answer shows whether `current`
    // stayed on a newer release.
    let current = exec_checked(
        opts,
        &format!(
            "\"$HOME/.local/bin/hmux\" --version >/dev/null && {}",
            runtime_invocation("hmux-build-info")
        ),
        "remote_hmux_provision_command_unavailable",
    )?;
    let current_build = current.stdout.lines().find_map(build_id_of);
    Ok(settled_outcome(
        plan,
        &bundle.build_id,
        current_build.as_deref(),
    ))
}

/// Parses the leading `MAJOR.MINOR.PATCH` release from a version string,
/// matching `hmux_newer_release` in `scripts/install-hmux.sh`. Prerelease and
/// build suffixes belong to the same release.
fn parse_release(version: &str) -> Option<(u64, u64, u64)> {
    let core = match version.find(['-', '+']) {
        Some(index) => &version[..index],
        None => version,
    };
    if !core
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        return None;
    }
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// Whether `newer` is a strictly higher `MAJOR.MINOR.PATCH` release than
/// `older`. A version without a comparable release never compares as newer or
/// older.
fn newer_release(newer: &str, older: &str) -> bool {
    match (parse_release(newer), parse_release(older)) {
        (Some(newer), Some(older)) => newer > older,
        _ => false,
    }
}

fn currency_probe_script(build_id: &str) -> String {
    let quoted_build = crate::shell_words::quote(build_id);
    let quoted_manifest_build =
        crate::shell_words::quote(&format!("  \"buildId\": \"{build_id}\","));
    format!(
        r#"{probe}
if [ -L "$hmux_location_home/.local/bin/hmux" ]; then printf 'versioned=1\n'
elif [ -e "$hmux_location_home/.local/bin/hmux" ]; then printf 'versioned=0\n'; fi
if [ -x "$hmux_location_home/.local/bin/hmux" ] && "$hmux_location_home/.local/bin/hmux" --version >/dev/null 2>&1; then
  printf 'current_cli_ok=1\n'
fi
if [ -n "$hmux_location_runtime" ]; then "$hmux_location_runtime" --no-autostart hmux-build-info 2>/dev/null || true; fi
hmux_install_root="$hmux_location_home/.local/share/hmux"
if [ -L "$hmux_install_root/current" ]; then
  hmux_current_link=$(readlink "$hmux_install_root/current" 2>/dev/null || true)
  hmux_current_build=${{hmux_current_link#versions/}}
  case "$hmux_current_build" in
    ""|*/*) ;;
    *)
      if [ "$hmux_current_link" = "versions/$hmux_current_build" ] &&
         [ ! -L "$hmux_install_root/versions/$hmux_current_build" ] &&
         [ -d "$hmux_install_root/versions/$hmux_current_build" ] &&
         [ -f "$hmux_install_root/versions/$hmux_current_build/install.json" ]; then
        hmux_current_release=$(sed -n 's/^  "packageVersion": "\(.*\)",$/\1/p' "$hmux_install_root/versions/$hmux_current_build/install.json" | head -n 1)
        if [ -n "$hmux_current_release" ]; then printf 'current_release=%s\n' "$hmux_current_release"; fi
      fi
      ;;
  esac
fi
hmux_ours="$hmux_install_root/versions"/{quoted_build}
if [ ! -L "$hmux_ours" ] && [ -d "$hmux_ours" ] &&
   [ ! -L "$hmux_ours/bin" ] && [ -d "$hmux_ours/bin" ] &&
   [ ! -L "$hmux_ours/install.json" ] && [ -f "$hmux_ours/install.json" ] &&
   [ ! -L "$hmux_ours/bin/hmux" ] && [ -f "$hmux_ours/bin/hmux" ] && [ -x "$hmux_ours/bin/hmux" ] &&
   [ ! -L "$hmux_ours/bin/hmux-runtime" ] && [ -f "$hmux_ours/bin/hmux-runtime" ] && [ -x "$hmux_ours/bin/hmux-runtime" ] &&
   grep -Fqx {quoted_manifest_build} "$hmux_ours/install.json"; then
  hmux_ours_info=$("$hmux_ours/bin/hmux-runtime" --no-autostart hmux-build-info 2>/dev/null || true)
  if [ -n "$hmux_ours_info" ] && "$hmux_ours/bin/hmux" --version >/dev/null 2>&1; then
    if [ "$hmux_location_runtime" != "$hmux_ours/bin/hmux-runtime" ] &&
       printf '%s\n' "$hmux_ours_info" | grep -Fq '"productProfile":"structured-terminal-v1"'; then
      touch "$hmux_ours" 2>/dev/null || true
    fi
    printf 'ours_build_info=%s\n' "$hmux_ours_info"
  fi
fi"#,
        probe = host_location_probe(),
    )
}

fn parse_currency_probe(stdout: &str) -> CurrencyProbe {
    let mut probe = CurrencyProbe::default();
    for line in stdout.split('\n') {
        if let Some(info) = line.strip_prefix("ours_build_info=") {
            probe.installed_build = build_id_of(info);
            probe.installed_structured =
                info.contains("\"productProfile\":\"structured-terminal-v1\"");
            continue;
        }
        if let Some(release) = line.strip_prefix("current_release=") {
            let trimmed = release.trim();
            if !trimmed.is_empty() {
                probe.current_release = Some(trimmed.to_string());
            }
            continue;
        }
        match line.trim() {
            "versioned=1" => probe.versioned_command = Some(true),
            "versioned=0" => probe.versioned_command = Some(false),
            "current_cli_ok=1" => probe.current_cli_ok = true,
            _ => {}
        }
        if let Some(build) = build_id_of(line) {
            probe.executing_build = Some(build);
        }
        if let Some(home) = remote_home_of(line) {
            probe.home = Some(home);
        }
        if let Some(runtime) = remote_runtime_of(line) {
            probe.runtime = Some(runtime);
        }
    }
    probe
}

/// Installation currency needs the executed build ID, not merely its path.
/// Keep this optional fast path in one SSH command; uncertain observations
/// still defer to the existing full installer without becoming authority.
fn currency_probe(opts: &crate::ssh::SshOptions, build_id: &str) -> CurrencyProbe {
    let command = currency_probe_script(build_id);
    let Ok(result) = crate::ssh::exec_once(opts, &command) else {
        return CurrencyProbe::default();
    };
    if result.code != 0 {
        return CurrencyProbe::default();
    }
    parse_currency_probe(&result.stdout)
}

#[derive(Debug, Default, Eq, PartialEq)]
struct CurrencyProbe {
    /// The build id the box's runtime reports executing. `None` when it could
    /// not be read at all.
    executing_build: Option<String>,
    /// Whether `~/.local/bin/hmux` is a symlink into the versioned store.
    /// `Some(false)` means somebody put their own binary there by hand, and
    /// installing would displace it. `None` when there is nothing there.
    versioned_command: Option<bool>,
    /// Whether `~/.local/bin/hmux --version` exited 0.
    current_cli_ok: bool,
    /// `packageVersion` from the linked `current` build's manifest, when
    /// `current` points to `versions/<id>`.
    current_release: Option<String>,
    /// The `buildId` reported by `versions/<ours>/bin/hmux-runtime` when our
    /// own build is already present and runnable beside `current`.
    installed_build: Option<String>,
    /// Whether `versions/<ours>/bin/hmux-runtime` reports the structured
    /// product profile.
    installed_structured: bool,
    /// Canonical execution-side home used for content-addressed provider
    /// integrations without another SSH round trip.
    home: Option<RemotePosixPath>,
    /// Canonical path of the runtime that emitted `executing_build`.
    runtime: Option<RemotePosixPath>,
}

impl CurrencyProbe {
    /// The Host answered, and this build isn't there. A probe without an answer
    /// says nothing about it.
    fn lacks(&self, build_id: &str) -> bool {
        self.home.is_some()
            && self.installed_build.as_deref() != Some(build_id)
            && self.executing_build.as_deref() != Some(build_id)
    }
}

fn fast_path_provisioned(
    probe: CurrencyProbe,
    build_id: &str,
    package_version: &str,
    triple: &str,
) -> Result<Option<Provisioned>, String> {
    // Somebody's own binary sits where the versioned command goes. The
    // installer would move it aside (`preserve_pre_versioned_command`) and take
    // the name; that is a reasonable thing to do when a person asked, and not
    // a reasonable thing to do on a timer.
    if probe.versioned_command == Some(false) {
        return Err(
            "remote_hmux_provision_install_refused: this box has a hand-installed hmux at ~/.local/bin/hmux; installing would displace it"
                .to_string(),
        );
    }
    // Already running exactly this build. Answering here is the difference
    // between one round trip and eight-plus-an-upload, which is what lets this
    // run without a person watching.
    if probe.versioned_command == Some(true) && probe.executing_build.as_deref() == Some(build_id) {
        if let (Some(home), Some(runtime)) = (probe.home, probe.runtime) {
            return Ok(Some(Provisioned {
                outcome: ProvisionOutcome::AlreadyCurrent,
                runtime: RemoteHmuxRuntimeLocation::observed(home, runtime),
                build_id: build_id.to_string(),
                target_triple: triple.to_string(),
            }));
        }
        return Ok(None);
    }
    // An older computer's build is already intact beside a newer `current`:
    // the installer would keep `current` where it is, so confirm and skip it.
    if probe.versioned_command == Some(true)
        && probe.current_cli_ok
        && probe
            .executing_build
            .as_deref()
            .is_some_and(|current| current != build_id)
        && probe
            .current_release
            .as_deref()
            .is_some_and(|current| newer_release(current, package_version))
        && probe.installed_build.as_deref() == Some(build_id)
        && probe.installed_structured
    {
        if let Some(home) = probe.home {
            if let Ok(runtime) = RemoteHmuxRuntimeLocation::versioned(home, build_id) {
                return Ok(Some(Provisioned {
                    outcome: ProvisionOutcome::KeptNewer,
                    runtime,
                    build_id: build_id.to_string(),
                    target_triple: triple.to_string(),
                }));
            }
        }
    }
    Ok(None)
}

/// The `buildId` out of one `hmux-build-info` line.
///
/// Parsed by hand rather than with serde: the line is one flat object this
/// repository emits itself, and a probe that must never fail should not gain a
/// way to fail on an unexpected sibling field.
fn build_id_of(line: &str) -> Option<String> {
    let rest = line.split_once("\"buildId\":\"")?.1;
    let (build, _) = rest.split_once('"')?;
    (!build.is_empty()).then(|| build.to_string())
}

pub(crate) fn ensure<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    opts: &crate::ssh::SshOptions,
) -> Result<Provisioned, String> {
    ensure_with(&HostTools::of(app, opts)?, opts)
}

fn ensure_with(tools: &HostTools, opts: &crate::ssh::SshOptions) -> Result<Provisioned, String> {
    from_one_version(|| ensure_once(tools, opts))
}

fn ensure_once(tools: &HostTools, opts: &crate::ssh::SshOptions) -> Result<Provisioned, Stopped> {
    let triple = platform(opts)?;
    let bundle = load_manifest(tools.resources(), triple)?;
    let build_id = bundle.build_id.clone();

    let probe = currency_probe(opts, &build_id);
    let absent = probe.lacks(&build_id);
    if let Some(provisioned) =
        fast_path_provisioned(probe, &build_id, &bundle.package_version, triple)?
    {
        tools.provided();
        return Ok(provisioned);
    }
    if absent {
        // It may need a download, and nothing on the Host is touched before that.
        tools.read(triple, HostTool::Hmux)?;
    }

    let staging = prepare_staging(opts)?;
    let result = RemoteHmuxRuntimeLocation::versioned(staging.home, &build_id)
        .map_err(Stopped::from)
        .and_then(|runtime| {
            ensure_inner(opts, &staging.path, tools, triple, &bundle).map(|outcome| Provisioned {
                outcome,
                runtime,
                build_id,
                target_triple: triple.to_string(),
            })
        });
    let _ = crate::ssh::exec_once(
        opts,
        &format!("rm -rf -- {}", crate::shell_words::quote(&staging.path)),
    );
    result.inspect(|_| tools.provided())
}

// Creation cannot depend on the delayed fleet sweep. Probe the actual command
// before consulting bundled targets, so an existing runtime on another platform
// or installed by its owner remains usable without an automatic replacement.
const AVAILABILITY_PROBE: &str = r#"
if [ ! -e "$HOME/.local/bin/hmux" ] && [ ! -L "$HOME/.local/bin/hmux" ]; then
  printf 'missing\n'
elif [ -x "$HOME/.local/bin/hmux" ]; then
  "$HOME/.local/bin/hmux" --version >/dev/null && printf 'ready\n'
else
  printf 'remote Hmux command exists but is not executable\n' >&2
  exit 1
fi
"#;

pub(crate) fn ensure_available<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    opts: &crate::ssh::SshOptions,
) -> Result<(), String> {
    prepare_available_command(crate::ssh::exec_once(opts, AVAILABILITY_PROBE), || {
        ensure(app, opts).map(|_| ())
    })
}

fn prepare_available_command(
    probe: Result<crate::ssh::ExecResult, String>,
    install: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let probe = probe?;
    if probe.code != 0 {
        return Err(format!(
            "remote_hmux_provision_command_unavailable: {}",
            probe.stderr.trim()
        ));
    }
    match probe.stdout.trim() {
        "ready" => Ok(()),
        "missing" => install(),
        _ => Err("remote_hmux_provision_probe_failed: invalid command availability receipt".into()),
    }
}

#[cfg(all(test, target_os = "macos", target_arch = "aarch64"))]
mod macos_ssh_smoke;

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::fixture_executable::write_fixture_executable;

    #[cfg(unix)]
    fn availability_probe(home: &Path) -> Result<crate::ssh::ExecResult, String> {
        let output = std::process::Command::new("sh")
            .args(["-c", AVAILABILITY_PROBE])
            .env("HOME", home)
            .output()
            .map_err(|error| error.to_string())?;
        Ok(crate::ssh::ExecResult {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        })
    }

    #[cfg(unix)]
    fn install_test_command(home: &Path, contents: &str) {
        let bin = home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let command = bin.join("hmux");
        write_fixture_executable(command, contents);
    }

    #[cfg(unix)]
    #[test]
    fn absent_command_is_installed_before_creation_can_continue() {
        let home = tempfile::tempdir().unwrap();
        assert!(!home.path().join(".local").exists());
        prepare_available_command(availability_probe(home.path()), || {
            install_test_command(home.path(), "#!/bin/sh\nexit 0\n");
            Ok(())
        })
        .unwrap();
        assert_eq!(
            availability_probe(home.path()).unwrap().stdout.trim(),
            "ready"
        );
    }

    #[cfg(unix)]
    #[test]
    fn existing_command_is_used_without_loading_a_bundle_or_replacing_it() {
        let home = tempfile::tempdir().unwrap();
        install_test_command(home.path(), "#!/bin/sh\nexit 0\n");
        prepare_available_command(availability_probe(home.path()), || {
            panic!("a working runtime must not be reinstalled");
        })
        .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn installation_failure_prevents_creation_and_is_preserved() {
        let home = tempfile::tempdir().unwrap();
        let failure = "remote_hmux_provision_bundle_unavailable: missing target".to_string();
        assert_eq!(
            prepare_available_command(availability_probe(home.path()), || Err(failure.clone())),
            Err(failure)
        );
        assert!(!home.path().join(".local").exists());
    }

    #[cfg(unix)]
    #[test]
    fn broken_or_unreachable_commands_are_not_mistaken_for_an_uninstalled_host() {
        let home = tempfile::tempdir().unwrap();
        install_test_command(
            home.path(),
            "#!/bin/sh\nprintf 'broken runtime' >&2\nexit 127\n",
        );
        let error = prepare_available_command(availability_probe(home.path()), || {
            panic!("a failing existing command must not be overwritten");
        })
        .unwrap_err();
        assert!(error.contains("broken runtime"));
        assert_eq!(
            prepare_available_command(Err("SSH authentication failed".into()), || {
                panic!("an unreachable host must not be provisioned");
            }),
            Err("SSH authentication failed".into())
        );
    }

    /// The fast path reads one line of the box's own answer. Everything about
    /// automatic provisioning rests on this being right, so it is pinned here
    /// rather than only exercised through SSH.
    #[test]
    fn the_executing_build_is_read_out_of_one_build_info_line() {
        assert_eq!(
            build_id_of(
                r#"{"schemaVersion":1,"product":"hmux","binary":"hmux-runtime","buildId":"0.1.4+dev.abc.def"}"#
            )
            .as_deref(),
            Some("0.1.4+dev.abc.def")
        );
        // A sibling field this build has never seen must not make the probe
        // fail — it would send an already-current box down the slow path
        // forever.
        assert_eq!(
            build_id_of(r#"{"buildId":"0.1.4+x","somethingNew":true}"#).as_deref(),
            Some("0.1.4+x")
        );
        // Nothing to read is not an empty build id.
        assert_eq!(build_id_of(r#"{"buildId":""}"#), None);
        assert_eq!(build_id_of("versioned=1"), None);
        assert_eq!(build_id_of(""), None);
    }

    #[test]
    fn canonical_home_derives_the_versioned_runtime_path() {
        assert_eq!(
            remote_home_of("home=/home/developer")
                .as_ref()
                .map(RemotePosixPath::as_str),
            Some("/home/developer")
        );
        assert_eq!(remote_home_of("home=relative"), None);
        assert_eq!(
            remote_runtime_of(
                "runtime=/home/developer/.local/share/hmux/versions/build-1/bin/hmux-runtime",
            )
            .as_ref()
            .map(RemotePosixPath::as_str),
            Some("/home/developer/.local/share/hmux/versions/build-1/bin/hmux-runtime")
        );
        assert_eq!(remote_runtime_of("runtime=relative"), None);
        let provisioned = Provisioned {
            outcome: ProvisionOutcome::AlreadyCurrent,
            build_id: "build-1".into(),
            target_triple: "x86_64-unknown-linux-gnu".into(),
            runtime: RemoteHmuxRuntimeLocation::versioned(
                RemotePosixPath::from_absolute("/home/developer").unwrap(),
                "build-1",
            )
            .expect("runtime path must be valid"),
        };
        assert_eq!(
            provisioned.runtime().executable().as_str(),
            "/home/developer/.local/share/hmux/versions/build-1/bin/hmux-runtime"
        );
    }

    const APPLE_SILICON: &str = "aarch64-apple-darwin";

    fn apple_silicon_manifest(build_id: &str, target: &str) -> Vec<u8> {
        format!(
            "{{\n  \"schemaVersion\": 1,\n  \"buildId\": \"{build_id}\",\n  \"packageVersion\": \"0.1.0\",\n  \"profile\": \"release\",\n  \"targetTriple\": \"{target}\",\n  \"protocol\": {{ \"minimum\": \"1.0\", \"maximum\": \"1.0\" }}\n}}\n"
        )
        .into_bytes()
    }

    #[test]
    fn an_apple_silicon_tree_is_admitted_only_under_its_own_target() {
        let build = format!("0.1.0+abc.dure.{APPLE_SILICON}.release");
        assert_eq!(
            validated_build_id(
                &apple_silicon_manifest(&build, APPLE_SILICON),
                APPLE_SILICON
            )
            .unwrap(),
            build
        );
        // A Linux tree filed under the macOS slot must never reach a Mac.
        assert!(validated_build_id(
            &apple_silicon_manifest(&build, "aarch64-unknown-linux-musl"),
            APPLE_SILICON
        )
        .is_err());
    }

    #[test]
    fn a_build_without_the_target_says_so_instead_of_a_file_error() {
        let resources = tempfile::tempdir().unwrap();
        let error = load_manifest(resources.path(), APPLE_SILICON)
            .err()
            .unwrap();
        assert_eq!(
            error,
            "remote_hmux_provision_bundle_unavailable: this Dure build does not carry a Hmux runtime for aarch64-apple-darwin"
        );
    }

    #[test]
    fn computes_the_installer_tree_digest() {
        assert_eq!(
            tree_digest(
                b"manifest\n",
                &sha256_hex(b"cli\n"),
                &sha256_hex(b"runtime\n")
            ),
            "9b56d96ed0158467d20658afc027587629a0e5aced60c40554509ca89597da1c"
        );
    }

    #[test]
    fn a_setup_an_app_update_gets_into_starts_over_with_the_new_version() {
        use crate::host_tools::tests as host_tools;
        let _alone = host_tools::alone();
        let new: [(&str, &[u8]); 3] = [
            ("dure-git-checkout-helper", b"the updated helper"),
            ("hmux", b"the updated hmux"),
            ("hmux-runtime", b"the updated runtime"),
        ];
        // The update comes before the list is first read, then after it.
        for after_the_list in [false, true] {
            let (base, asked) = host_tools::release(vec![("200 OK", host_tools::archive(&new))]);
            let app = host_tools::app(base);
            let resources = app.tools.resources();
            let manifest = resources
                .join("hmux-remote")
                .join(host_tools::TRIPLE)
                .join("install.json");
            std::fs::write(resources.join("install-hmux.sh"), "exit 0\n").unwrap();
            let build = |id| apple_silicon_manifest(id, host_tools::TRIPLE);
            std::fs::write(&manifest, build("98.7.65+old")).unwrap();
            let update = || {
                app.list("98.7.66", &new);
                std::fs::write(&manifest, build("98.7.66+new")).unwrap();
            };
            let mut tries = 0;
            let (build_id, [cli, runtime]) = from_one_version(|| {
                tries += 1;
                let bundle = load_manifest(resources, host_tools::TRIPLE)?;
                if tries == 1 && !after_the_list {
                    update();
                }
                let digest = listed_digest(&app.tools, host_tools::TRIPLE, &bundle)?;
                if tries == 1 && after_the_list {
                    update();
                }
                let programs = read_programs(&app.tools, host_tools::TRIPLE, &bundle, &digest)?;
                Ok((bundle.build_id, programs))
            })
            .unwrap();
            assert_eq!(tries, 2);
            assert_eq!(build_id, "98.7.66+new");
            assert_eq!((&cli[..], &runtime[..]), (new[1].1, new[2].1));
            assert_eq!(asked.lock().unwrap().len(), 1);
        }
        let mut tries = 0;
        let again = from_one_version::<()>(|| {
            tries += 1;
            Err(Stopped::Updated)
        });
        assert!(again.unwrap_err().contains("updated again"));
        assert_eq!(tries, 2);
    }

    #[test]
    fn plans_no_upload_for_the_exact_current_build() {
        assert_eq!(
            plan_install(
                "build-1",
                "digest-1",
                Some("versions/build-1"),
                Some("digest-1")
            )
            .unwrap(),
            InstallPlan::Current
        );
        assert_eq!(
            plan_install("build-1", "digest-1", None, None).unwrap(),
            InstallPlan::Install
        );
        assert!(plan_install("build-1", "digest-1", None, Some("other")).is_err());
    }
    /// 이미 최신인 상자는 **아무것도 안 올린다**. 그 갈래가 설치와 같은 값으로
    /// 접히면 잘 되어 있는 상자가 화면에 실패처럼 뜨고, 사용자는 고칠 것이 없는
    /// 것을 고치려 든다.
    #[test]
    fn the_three_plans_stay_three_different_answers() {
        assert_ne!(
            ProvisionOutcome::AlreadyCurrent,
            ProvisionOutcome::Installed
        );
        assert_ne!(
            ProvisionOutcome::AlreadyCurrent,
            ProvisionOutcome::Activated
        );
        assert_ne!(ProvisionOutcome::Activated, ProvisionOutcome::Installed);
    }

    /// 화면이 갈래를 문자열로 받으므로, 그 세 이름이 이름이다.
    #[test]
    fn the_outcome_travels_under_the_name_the_screen_reads() {
        let names: Vec<String> = [
            ProvisionOutcome::AlreadyCurrent,
            ProvisionOutcome::Activated,
            ProvisionOutcome::Installed,
            ProvisionOutcome::KeptNewer,
        ]
        .into_iter()
        .map(|outcome| serde_json::to_string(&outcome).expect("serialize"))
        .collect();

        assert_eq!(
            names,
            vec![
                "\"alreadyCurrent\"",
                "\"activated\"",
                "\"installed\"",
                "\"keptNewer\""
            ]
        );
    }

    /// The installer leaves a newer release in `current`. The receipt says so
    /// whenever `current` answers with another build, whatever was planned,
    /// because another computer can update the box between plan and install.
    #[test]
    fn a_newer_current_is_reported_as_kept_after_any_plan() {
        for plan in [
            InstallPlan::Current,
            InstallPlan::Activate,
            InstallPlan::Install,
        ] {
            assert_eq!(
                settled_outcome(plan, "0.2.131+ours", Some("0.2.132+newer")),
                ProvisionOutcome::KeptNewer
            );
        }
        assert_eq!(
            settled_outcome(InstallPlan::Current, "0.2.131+ours", Some("0.2.131+ours")),
            ProvisionOutcome::AlreadyCurrent
        );
        assert_eq!(
            settled_outcome(InstallPlan::Activate, "0.2.131+ours", Some("0.2.131+ours")),
            ProvisionOutcome::Activated
        );
        assert_eq!(
            settled_outcome(InstallPlan::Install, "0.2.131+ours", Some("0.2.131+ours")),
            ProvisionOutcome::Installed
        );
        // A runtime that names no build keeps the planned answer.
        assert_eq!(
            settled_outcome(InstallPlan::Install, "0.2.131+ours", None),
            ProvisionOutcome::Installed
        );
    }

    #[test]
    fn newer_release_matches_the_installer_s_release_order() {
        assert!(newer_release("0.2.132", "0.2.131"));
        assert!(newer_release("0.2.10", "0.2.9"));
        assert!(newer_release("1.0.0+abc", "0.9.99"));
        assert!(!newer_release("0.2.131", "0.2.131"));
        assert!(!newer_release("0.2.131+b", "0.2.131+a"));
        assert!(!newer_release("0.2.131-rc.2", "0.2.131-rc.1"));
        assert!(!newer_release("0.2.130", "0.2.131"));
        assert!(!newer_release("not-a-release", "0.2.131"));
        assert!(!newer_release("0.2.132", "not-a-release"));
        assert!(!newer_release("+0.2.132", "0.2.131"));
    }

    #[cfg(unix)]
    fn write_fake_version_tree(
        home: &Path,
        build_id: &str,
        package_version: &str,
        reported_build_id: &str,
        structured: bool,
    ) {
        let version = home.join(".local/share/hmux/versions").join(build_id);
        let bin = version.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(
            version.join("install.json"),
            format!(
                "{{\n  \"schemaVersion\": 1,\n  \"buildId\": \"{build_id}\",\n  \"packageVersion\": \"{package_version}\",\n  \"profile\": \"release\",\n  \"targetTriple\": \"x86_64-unknown-linux-musl\",\n  \"protocol\": {{ \"minimum\": \"1.0\", \"maximum\": \"1.0\" }}\n}}\n"
            ),
        )
        .unwrap();
        let cli = bin.join("hmux");
        write_fixture_executable(&cli, format!("#!/bin/sh\necho 'hmux {build_id}'\n"));
        let profile = if structured {
            ",\"productProfile\":\"structured-terminal-v1\""
        } else {
            ""
        };
        let runtime = bin.join("hmux-runtime");
        write_fixture_executable(
            &runtime,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--no-autostart\" ] && [ \"$2\" = \"hmux-build-info\" ]; then\n  printf '%s\\n' '{{\"schemaVersion\":1,\"buildId\":\"{reported_build_id}\"{profile}}}'\n  exit 0\nfi\nexit 1\n"
            ),
        );
    }

    #[cfg(unix)]
    fn link_current_version(home: &Path, build_id: &str) {
        use std::os::unix::fs::symlink;
        let root = home.join(".local/share/hmux");
        let bin = home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let _ = std::fs::remove_file(root.join("current"));
        symlink(format!("versions/{build_id}"), root.join("current")).unwrap();
        for command in ["hmux", "hmux-runtime"] {
            let target = bin.join(command);
            let _ = std::fs::remove_file(&target);
            symlink(root.join("current/bin").join(command), target).unwrap();
        }
    }

    #[cfg(unix)]
    fn run_currency_probe_in_home(home: &Path, build_id: &str) -> CurrencyProbe {
        let output = std::process::Command::new("sh")
            .args(["-c", &currency_probe_script(build_id)])
            .env("HOME", home)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        parse_currency_probe(&String::from_utf8(output.stdout).unwrap())
    }

    #[cfg(unix)]
    #[test]
    fn fast_path_skips_installer_when_older_build_sits_intact_beside_newer_current() {
        let home = tempfile::tempdir().unwrap();
        let canonical_home = std::fs::canonicalize(home.path()).unwrap();
        write_fake_version_tree(home.path(), "0.2.131+ours", "0.2.131", "0.2.131+ours", true);
        write_fake_version_tree(
            home.path(),
            "0.2.132+newer",
            "0.2.132",
            "0.2.132+newer",
            true,
        );
        link_current_version(home.path(), "0.2.132+newer");

        let probe = run_currency_probe_in_home(home.path(), "0.2.131+ours");
        let provisioned = fast_path_provisioned(
            probe,
            "0.2.131+ours",
            "0.2.131",
            "x86_64-unknown-linux-musl",
        )
        .unwrap()
        .expect("intact older build beside newer current must take fast path");
        assert_eq!(provisioned.outcome, ProvisionOutcome::KeptNewer);
        assert_eq!(provisioned.build_id, "0.2.131+ours");
        assert_eq!(
            provisioned.runtime().executable().as_str(),
            format!(
                "{}/.local/share/hmux/versions/0.2.131+ours/bin/hmux-runtime",
                canonical_home.display()
            )
        );
    }

    #[test]
    fn only_a_host_that_answered_without_this_build_needs_the_programs_first() {
        let home = remote_home_of("home=/home/dev");
        let answered = |installed: Option<&str>| CurrencyProbe {
            home: home.clone(),
            installed_build: installed.map(str::to_string),
            ..CurrencyProbe::default()
        };
        assert!(answered(None).home.is_some());
        assert!(answered(None).lacks("ours"));
        assert!(answered(Some("older")).lacks("ours"));
        assert!(!answered(Some("ours")).lacks("ours"));
        assert!(!CurrencyProbe::default().lacks("ours"));
    }

    #[cfg(unix)]
    #[test]
    fn fast_path_falls_through_when_current_is_not_newer_or_build_is_not_intact() {
        let home = tempfile::tempdir().unwrap();
        write_fake_version_tree(home.path(), "0.2.131+ours", "0.2.131", "0.2.131+ours", true);
        write_fake_version_tree(home.path(), "0.2.131+peer", "0.2.131", "0.2.131+peer", true);
        link_current_version(home.path(), "0.2.131+peer");

        // Same release: installer must run to activate `current`.
        let same_release = run_currency_probe_in_home(home.path(), "0.2.131+ours");
        assert!(fast_path_provisioned(
            same_release,
            "0.2.131+ours",
            "0.2.131",
            "x86_64-unknown-linux-musl",
        )
        .unwrap()
        .is_none());

        // Newer current, but our version is missing a structured profile.
        write_fake_version_tree(
            home.path(),
            "0.2.132+newer",
            "0.2.132",
            "0.2.132+newer",
            true,
        );
        link_current_version(home.path(), "0.2.132+newer");
        write_fake_version_tree(
            home.path(),
            "0.2.130+broken",
            "0.2.130",
            "0.2.130+broken",
            false,
        );
        let non_structured = run_currency_probe_in_home(home.path(), "0.2.130+broken");
        assert!(fast_path_provisioned(
            non_structured,
            "0.2.130+broken",
            "0.2.130",
            "x86_64-unknown-linux-musl",
        )
        .unwrap()
        .is_none());

        // Newer current, our version missing altogether.
        let missing = run_currency_probe_in_home(home.path(), "0.2.129+absent");
        assert!(fast_path_provisioned(
            missing,
            "0.2.129+absent",
            "0.2.129",
            "x86_64-unknown-linux-musl",
        )
        .unwrap()
        .is_none());
    }
}
