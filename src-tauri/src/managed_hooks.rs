mod claude;
#[cfg(all(test, unix))]
mod gemini;
mod integrations;
#[cfg(all(test, unix))]
mod openclaude;
#[cfg(all(test, unix))]
mod opencode;
#[cfg(all(test, unix))]
mod pi;
#[cfg(all(test, unix))]
mod qwen;
pub(crate) use integrations::{publish_native_runtimes, publish_provider_runtime_integrations};
#[cfg(test)]
use integrations::provider_runtime_integrations_document;
#[cfg(unix)]
mod codex_native;

#[cfg(unix)]
pub(crate) use codex_native::publish_codex_runtime;

pub(crate) use claude::{claude_settings_available, publish_claude_settings};
use claude::{claude_settings_path, published_claude_settings, validate_published_claude_settings};
#[cfg(test)]
use claude::{
    claude_hook_script_path, claude_settings, PublishedClaudeSettings,
};
#[cfg(all(test, unix))]
use claude::publish_claude_settings_from;

#[cfg(all(test, unix))]
use claude::native_hook_shim;

/// Publishes the Claude settings as the app does at its start, with a hook
/// that does nothing.
#[cfg(all(test, unix))]
pub(crate) fn publish_claude_settings_for_test(control_dir: &Path) -> std::io::Result<()> {
    publish_claude_settings_from(control_dir, b"#!/bin/sh\nexit 0\n".to_vec())
}

#[cfg(test)]
use crate::managed_hook_rendering::MANAGED_PROVIDER_HOOK_SCRIPT;
use crate::shell_words;
#[cfg(test)]
use dure_app::{ProviderIdV1, ProviderRuntimeIntegrationV1};
use hmux_client::ProviderStateEnvironment;
#[cfg(test)]
use serde_json::json;
#[cfg(test)]
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[cfg(any(unix, test))]
use dure_app::CODEX_NOTIFY_SCRIPT_FILE_V1 as CODEX_NOTIFY_SCRIPT_FILE;
#[cfg(any(unix, test))]
const CODEX_USER_NOTIFY_WRAPPER_PREFIX: &str = "managed-codex-user-notify-";

/// Publication state for the owner-only Codex lifecycle channel handoff. A
/// spawn may use the script only while its bytes match this process's write.
#[derive(Clone)]
struct PublishedCodexNotify {
    script_path: PathBuf,
    script_contents: Vec<u8>,
    #[cfg(unix)]
    launcher: Option<codex_native::PublishedLauncher>,
}

fn published_codex_notify() -> &'static Mutex<Option<PublishedCodexNotify>> {
    static PUBLISHED: OnceLock<Mutex<Option<PublishedCodexNotify>>> = OnceLock::new();
    PUBLISHED.get_or_init(|| Mutex::new(None))
}

#[cfg(any(unix, test))]
fn codex_notify_script_path(control_dir: &Path) -> PathBuf {
    control_dir.join(CODEX_NOTIFY_SCRIPT_FILE)
}

/// Writes `path`, a file in `control_dir` that only this account may open, in
/// one step: the new file is made private and then takes the old one's place,
/// so an older file's wider access goes with it. A link in its place is refused
/// on Unix. `mode` is for Unix: a script is `0o700`.
pub(crate) fn write_owner_only_file(
    control_dir: &Path,
    path: &Path,
    contents: &[u8],
    #[cfg_attr(windows, allow(unused_variables))] mode: u32,
) -> std::io::Result<()> {
    let temporary_path = control_dir.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "managed-hook-file".to_string()),
        crate::server::gen_token()?
    ));
    let result = (|| {
        let mut file = dure_private_files::create_private_file(&temporary_path)?;
        file.write_all(contents)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            if path
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.file_type().is_symlink())
            {
                return Err(std::io::Error::other(
                    "refusing to replace a symlinked owner-only file",
                ));
            }
            file.set_permissions(std::fs::Permissions::from_mode(mode))?;
        }
        dure_private_files::replace_file(&temporary_path, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary_path);
    }
    result
}

#[cfg(unix)]
pub(crate) fn render_managed_provider_hook_script(
    runtime_executable: &Path,
) -> std::io::Result<Vec<u8>> {
    if !runtime_executable.is_absolute() {
        return Err(std::io::Error::other(
            "managed provider Hmux runtime path must be absolute",
        ));
    }
    let runtime_executable = runtime_executable.to_str().ok_or_else(|| {
        std::io::Error::other("managed provider Hmux runtime path must be valid UTF-8")
    })?;
    crate::managed_hook_rendering::render_managed_provider_hook_script(runtime_executable)
}

/// Publish the Codex lifecycle bridge into `control_dir` with the immutable
/// Hmux runtime selected by this app generation. The script reports directly
/// to the exact Host, so backend or app-server restarts are outside the state
/// path while existing provider processes pick up refreshed script bytes.
#[cfg(unix)]
pub(crate) fn publish_codex_notify(
    control_dir: &Path,
    runtime_executable: &Path,
) -> std::io::Result<()> {
    let script_path = codex_notify_script_path(control_dir);
    // This path enters TOML verbatim. Reject unsupported characters at
    // publication even though the app owns and normally fixes `control_dir`.
    let text = script_path.to_string_lossy();
    if text.contains('"') || text.contains('\\') || text.contains('\n') {
        return Err(std::io::Error::other(
            "managed codex notify path contains unsupported characters",
        ));
    }
    *published_codex_notify()
        .lock()
        .map_err(|_| std::io::Error::other("managed codex notify registry poisoned"))? = None;
    let script_contents = render_managed_provider_hook_script(runtime_executable)?;
    write_owner_only_file(control_dir, &script_path, &script_contents, 0o700)?;
    *published_codex_notify()
        .lock()
        .map_err(|_| std::io::Error::other("managed codex notify registry poisoned"))? =
        Some(PublishedCodexNotify {
            script_path,
            script_contents,
            #[cfg(unix)]
            launcher: None,
        });
    Ok(())
}

fn validate_published_file(
    path: &Path,
    expected: &[u8],
    label: &str,
    failure_prefix: &str,
) -> Result<(), String> {
    validate_owner_only_regular_file(path, label, failure_prefix)?;
    let actual = std::fs::read(path).map_err(|error| format!("{failure_prefix}: {error}"))?;
    if actual != expected {
        return Err(format!(
            "{failure_prefix}: {label} changed after publication"
        ));
    }
    Ok(())
}

fn validate_owner_only_regular_file(
    path: &Path,
    label: &str,
    failure_prefix: &str,
) -> Result<(), String> {
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| format!("{failure_prefix}: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!("{failure_prefix}: {label} must be a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.uid() != unsafe { libc::geteuid() }
            || metadata.permissions().mode() & 0o077 != 0
        {
            return Err(format!("{failure_prefix}: {label} is not owner-only"));
        }
    }
    #[cfg(windows)]
    dure_private_files::assert_owner_regular_file(path)
        .map_err(|error| format!("{failure_prefix}: {label} is not owner-only: {error}"))?;
    Ok(())
}

/// spawn 직전 검증을 통과한 notify 스크립트 경로 — 없으면(서버 미가동·검증
/// 실패) None. 호출자는 주입을 건너뛰어 추론-전용으로 무해하게 강등한다.
pub(crate) fn codex_notify_command() -> Option<String> {
    let published = published_codex_notify().lock().ok()?.clone()?;
    validate_published_file(
        &published.script_path,
        &published.script_contents,
        "codex notify script",
        "managed_codex_notify_unavailable",
    )
    .ok()?;
    Some(published.script_path.to_string_lossy().into_owned())
}

/// The Codex config root a provider-default launch in this process reads.
#[cfg(unix)]
fn effective_codex_config_root(
    provider_state_environment: &ProviderStateEnvironment,
) -> Result<PathBuf, String> {
    dure_app::effective_codex_config_root_v1(
        provider_state_environment
            .values()
            .get("CODEX_HOME")
            .map(String::as_str),
        provider_state_environment.removals().contains("CODEX_HOME"),
        std::env::var_os("CODEX_HOME").map(PathBuf::from),
        crate::app_home::person_home(),
    )
}

/// Whether a Codex that starts now reports what it does.
pub(crate) fn codex_reports() -> bool {
    #[cfg(unix)]
    return codex_notify_command().is_some();
    #[cfg(windows)]
    crate::app_channel::current()
        .is_ok_and(|channel| integrations::published_hook_path("codex", &channel).is_ok())
}

/// User-owned Codex notify argv stays out of the managed launch command and
/// Host discovery records. The content-addressed owner-only wrapper receives
/// the original Codex JSON after the managed reporter and executes the exact
/// user vector. Different credential overlays therefore never race on one
/// mutable wrapper path.
#[cfg(any(unix, test))]
fn publish_codex_user_notify_wrapper(
    control_dir: &Path,
    chain: &[String],
) -> Result<Option<PathBuf>, String> {
    if chain.is_empty() {
        return Ok(None);
    }
    let (digest, contents) = dure_app::codex_user_notify_wrapper_v1(chain);
    let path = control_dir.join(format!(
        "{CODEX_USER_NOTIFY_WRAPPER_PREFIX}{digest}.sh"
    ));
    write_owner_only_file(control_dir, &path, &contents, 0o700)
        .map_err(|error| format!("managed_codex_notify_wrapper_unavailable: {error}"))?;
    validate_published_file(
        &path,
        &contents,
        "codex user notify wrapper",
        "managed_codex_notify_wrapper_unavailable",
    )?;
    Ok(Some(path))
}

/// Codex names the terminal after its conversation.
fn codex_title_arguments() -> [String; 2] {
    let title = toml::Value::Array(vec![toml::Value::String("thread".to_string())]);
    ["-c".to_string(), format!("tui.terminal_title={title}")]
}

/// The Codex `command` with `arguments` before its own.
fn with_codex_arguments(command: &str, arguments: &[String]) -> Result<String, String> {
    let own = command
        .strip_prefix("codex")
        .filter(|own| own.is_empty() || own.starts_with(' '))
        .ok_or_else(|| {
            "managed_hook_command_unsupported: Codex command must use the reviewed executable"
                .to_string()
        })?;
    Ok(format!("codex {}{own}", shell_words::join(arguments)))
}

#[cfg(any(unix, test))]
fn inject_provider_settings_from(
    provider_id: &str,
    command: &str,
    control_dir: &Path,
    codex_user_notify: &[String],
    native_launcher: Option<&str>,
) -> Result<String, String> {
    match provider_id {
        "codex" => {
            let mut notify = Vec::new();
            if native_launcher.is_none() {
                notify.push(
                    codex_notify_script_path(control_dir).to_string_lossy().into_owned(),
                );
            }
            if let Some(wrapper) =
                publish_codex_user_notify_wrapper(control_dir, codex_user_notify)?
            {
                notify.push(wrapper.to_string_lossy().into_owned());
            }
            let override_value = toml::Value::Array(
                notify.into_iter().map(toml::Value::String).collect(),
            );
            let mut arguments = codex_title_arguments().to_vec();
            arguments.extend(["-c".to_string(), format!("notify={override_value}")]);
            let prefix = native_launcher
                .map(|path| format!("{} ", shell_words::quote(path)))
                .unwrap_or_default();
            Ok(format!("{prefix}{}", with_codex_arguments(command, &arguments)?))
        }
        _ => Ok(command.to_string()),
    }
}

/// The executable a terminal launch starts, for providers whose channel
/// integration is a launcher around it.
fn managed_hook_executable(provider_id: &str) -> Option<String> {
    dure_app::published_hook_providers_v1()
        .any(|published| published == provider_id)
        .then(|| crate::managed_provider_launch::executable(provider_id))
        .flatten()
}

/// The Claude command with the launch's one `--settings`: the published
/// managed settings, composed with the settings that depend on the
/// account and project, those of a conversation moved to another account and
/// those of the features the launch turns on.
fn claude_command(
    managed_settings: &Path,
    context: &ManagedExecContext<'_>,
    home: Option<&Path>,
    command: &str,
) -> Result<String, String> {
    let suffix = command
        .strip_prefix("claude")
        .filter(|suffix| suffix.is_empty() || suffix.starts_with(' '))
        .ok_or(
            "managed_hook_command_unsupported: Claude command must use the reviewed executable",
        )?;
    let settings = managed_settings.to_string_lossy().into_owned();
    let settings = {
        use dure_provider_adapter::{
            merge_native_provider_launch_settings, native_provider_launch_feature_settings,
            native_provider_moved_account_settings,
        };
        let claude =
            dure_app::ProviderIdV1::new("claude").expect("the Claude provider ID is valid");
        let mut launch = serde_json::Map::new();
        if context.moved.account {
            merge_native_provider_launch_settings(
                &mut launch,
                native_provider_moved_account_settings(&claude),
            );
        }
        merge_native_provider_launch_settings(
            &mut launch,
            native_provider_launch_feature_settings(&claude, context.launch_features),
        );
        if launch.is_empty() {
            settings
        } else {
            dure_provider_profile::claude_settings::compose_beside(&settings, |document| {
                merge_native_provider_launch_settings(document, launch);
            })?
        }
    };
    let settings = dure_provider_profile::claude_account_settings::prepare_arguments(
        home,
        context.provider_state_environment,
        context.cwd,
        &["--settings".into(), settings],
    )?
    .remove(1);
    let names_a_mode = shell_words::split(suffix).is_some_and(|arguments| {
        arguments.iter().any(|argument| {
            argument == "--dangerously-skip-permissions"
                || argument.split('=').next() == Some("--permission-mode")
        })
    });
    let mode = if context.moved.names_default_mode && !names_a_mode {
        format!(" {}", dure_provider_adapter::CLAUDE_DEFAULT_MODE.join(" "))
    } else {
        String::new()
    };
    Ok(format!(
        "claude --settings {}{mode}{suffix}",
        shell_words::quote(&settings)
    ))
}

/// Whether this launch runs on a Dure account of a provider that the launcher
/// alone moves onto it (`dure_app::provider_account_invocation_v1`).
fn selects_account(provider_id: &str, context: &ManagedExecContext<'_>) -> bool {
    dure_app::provider_account_invocation_v1(provider_id).is_some_and(|invocation| {
        invocation
            .selected_account(context.provider_state_environment.values())
            .is_some()
    })
}

pub(crate) fn inject_provider_settings(
    provider_id: &str,
    command: &str,
    context: &ManagedExecContext<'_>,
) -> Result<String, String> {
    #[cfg(unix)]
    if let Some(executable) = managed_hook_executable(provider_id).filter(|executable| {
        command == executable.as_str() || command.starts_with(&format!("{executable} "))
    }) {
        let wrapped = crate::app_channel::current()
            .map_err(|error| format!("managed_provider_integration_unavailable: {error}"))
            .and_then(|channel| {
                integrations::inject_command_wrapper(provider_id, command, &channel)
            });
        // An account of such a provider reaches it only through the
        // launcher; the person's own login starts as before.
        if dure_app::managed_hook_integration_required_v1(provider_id)
            || selects_account(provider_id, context)
        {
            return wrapped;
        }
        return Ok(wrapped.unwrap_or_else(|error| {
            let missing = if dure_app::managed_hook_reports_activity_v1(provider_id) {
                "activity reporting"
            } else {
                "the resume check"
            };
            eprintln!("starting {executable} without {missing}: {error}");
            command.to_string()
        }));
    }
    // Only the launcher moves a launch onto a Dure account of this
    // provider; any other command would run on the person's own login.
    if selects_account(provider_id, context) {
        return Err(format!(
            "provider_account_launcher_required: a {provider_id} account starts only as the provider's own command through Dure's launcher"
        ));
    }
    #[cfg(unix)]
    {
        let prefix = dure_provider_adapter::managed_environment::unix_approval_prefix(provider_id);
        if !prefix.is_empty() {
            return Ok(format!("{} {command}", shell_words::join(prefix)));
        }
    }
    if provider_id != "claude" && provider_id != "codex" {
        return Ok(command.to_string());
    }
    let channel = crate::app_channel::current()
        .map_err(|error| format!("managed_hook_settings_unavailable: {error}"))?;
    if provider_id == "claude" {
        let path = claude_settings_path(&channel.control_dir);
        let published = published_claude_settings()
            .lock()
            .map_err(|_| {
                "managed_hook_settings_unavailable: settings registry poisoned".to_string()
            })?
            .clone()
            .ok_or_else(|| {
                "managed_hook_settings_unavailable: settings were not published by this app process"
                    .to_string()
            })?;
        validate_published_claude_settings(&path, &published)?;
        return claude_command(&path, context, dirs::home_dir().as_deref(), command);
    }
    // Codex runs a person's own `notify` itself there, and Dure's driver gets
    // what it needs from the published file (`managed_launch`).
    #[cfg(windows)]
    return with_codex_arguments(command, &codex_title_arguments());
    #[cfg(unix)]
    {
        let expected = codex_notify_script_path(&channel.control_dir);
        let published = codex_notify_command().ok_or_else(|| {
            "managed_codex_notify_unavailable: notify files were not published by this app process"
                .to_string()
        })?;
        if Path::new(&published) != expected {
            return Err(
                "managed_codex_notify_unavailable: notify script belongs to another app channel"
                    .to_string(),
            );
        }
        let codex_user_notify = dure_app::codex_notify_chain_v1(&effective_codex_config_root(
            context.provider_state_environment,
        )?)?;
        let native_launcher = codex_native::launcher_path()?.ok_or_else(|| {
            "managed_codex_launcher_unavailable: native launcher was not published".to_string()
        })?;
        inject_provider_settings_from(
            provider_id,
            command,
            &channel.control_dir,
            &codex_user_notify,
            Some(&native_launcher),
        )
    }
}

#[cfg(unix)]
fn inject_app_channel_from(command: &str, channel: &str) -> String {
    let prefix = shell_words::join(
        dure_provider_adapter::managed_environment::unix_managed_environment_prefix(channel),
    );
    format!("{prefix} {command}")
}

#[cfg(unix)]
fn inject_dure_command_path_from(
    command: &str,
    directory: &Path,
    path_supplement: Option<&str>,
) -> Result<String, String> {
    let directory = directory
        .to_str()
        .ok_or_else(|| "managed Dure CLI command directory is not UTF-8".to_string())?;
    // Interactive-only entries follow the login PATH so they never shadow a
    // command the login shell already resolves.
    let supplement = path_supplement
        .map(|entries| format!(":{}", shell_words::quote(entries)))
        .unwrap_or_default();
    Ok(format!(
        "PATH={}:{}{supplement} {command}",
        shell_words::quote(directory),
        crate::login_shell::USER_COMMAND_PATH,
    ))
}

/// A complete shell command whose environment assignments precede `exec`.
/// Consumers pass it to the shell unchanged so they cannot reorder the launch.
#[cfg(unix)]
#[derive(Clone)]
#[must_use]
pub(crate) struct PreparedManagedExec(String);

/// The whole argument list of a launch, which no shell reads on Windows.
#[cfg(windows)]
#[derive(Clone)]
#[must_use]
pub(crate) struct PreparedManagedExec(Vec<String>);

#[cfg(windows)]
impl PreparedManagedExec {
    pub(crate) fn into_command_template(self, _shell: &Path) -> Vec<String> {
        self.0
    }
}

/// `command` is what this module wrote: words for a shell, of which the first
/// is the provider's program. `launcher` starts it with the channel's
/// environment.
#[cfg(windows)]
fn render_managed_exec_from(
    command: &str,
    channel: &str,
    dure_command_directory: &Path,
    launcher: &Path,
    hook: Option<&str>,
    program: impl FnOnce(&str) -> Option<PathBuf>,
) -> Result<PreparedManagedExec, String> {
    use dure_provider_adapter::managed_environment::WindowsLaunch;
    let text = |path: &Path| {
        path.to_str()
            .map(str::to_string)
            .ok_or_else(|| "managed launch path is not Unicode".to_string())
    };
    let mut words = shell_words::split(command)
        .filter(|words| !words.is_empty())
        .ok_or("managed_launch_command_unsupported: Dure starts only a program with its arguments on Windows")?;
    let named = words.remove(0);
    let program = if Path::new(&named).is_absolute() {
        named
    } else {
        text(&program(&named).ok_or_else(|| {
            format!("managed_provider_executable_unavailable: {named} was not found")
        })?)?
    };
    let commands = text(dure_command_directory)?;
    let launch = WindowsLaunch {
        channel,
        command_directory: Some(&commands),
        hook,
        setup: None,
        program: &program,
        arguments: &words,
    };
    Ok(PreparedManagedExec(launch.to_command(&text(launcher)?)))
}

#[cfg(unix)]
impl PreparedManagedExec {
    pub(crate) fn into_command_template(self, shell: &Path) -> Vec<String> {
        vec![
            shell.to_string_lossy().into_owned(),
            "-lc".to_string(),
            self.0,
        ]
    }
}

#[cfg(unix)]
fn render_managed_exec_from(
    command: &str,
    channel: &str,
    dure_command_directory: &Path,
    path_supplement: Option<&str>,
) -> Result<PreparedManagedExec, String> {
    let command = inject_app_channel_from(command, channel);
    let command = format!("exec {command}");
    inject_dure_command_path_from(&command, dure_command_directory, path_supplement)
        .map(PreparedManagedExec)
}

/// PATH entries only the user's interactive shell adds, when the provider
/// cannot otherwise be found by the login shell that starts it. Resolve once per
/// launch and pass the same value to every command and recipe it renders.
pub(crate) fn managed_launch_path_supplement(provider_id: &str, cwd: &Path) -> Option<String> {
    let executable = crate::managed_provider_launch::executable(provider_id)?;
    crate::provider_preflight::launch_path_supplement(&executable, cwd)
}

/// What a managed launch's command depends on besides the provider.
#[derive(Clone, Copy)]
pub(crate) struct ManagedExecContext<'a> {
    pub(crate) provider_state_environment: &'a ProviderStateEnvironment,
    pub(crate) cwd: &'a Path,
    /// [`managed_launch_path_supplement`] of this launch. None on Windows, where
    /// no shell adds to the account's PATH.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) path_supplement: Option<&'a str>,
    /// What Dure did to the resumed conversation before
    /// ([`crate::conversation_account`]).
    pub(crate) moved: crate::conversation_account::Moved,
    /// The provider features the launch turns on ([`crate::launch_features`]).
    pub(crate) launch_features: &'a crate::launch_features::LaunchFeatures,
}

/// Pin commands launched inside a managed provider to this exact app channel.
/// The Hmux runtime intentionally exposes only terminal-display overrides, so
/// adapter-owned routing state travels in the reviewed launch command instead
/// of widening the provider-neutral environment contract.
pub(crate) fn prepare_managed_exec(
    provider_id: &str,
    command: &str,
    context: &ManagedExecContext<'_>,
) -> Result<PreparedManagedExec, String> {
    prepare_managed_exec_with_prefix(provider_id, command, context, &[])
}

pub(crate) fn prepare_managed_exec_with_prefix(
    provider_id: &str,
    command: &str,
    context: &ManagedExecContext<'_>,
    prefix: &[&str],
) -> Result<PreparedManagedExec, String> {
    let mut command = inject_provider_settings(provider_id, command, context)?;
    if !prefix.is_empty() {
        command = format!("{} {command}", shell_words::join(prefix.iter().copied()));
    }
    let channel = crate::app_channel::current()
        .map_err(|error| format!("resolve Dure app channel for managed provider failed: {error}"))?;
    let home = dirs::home_dir()
        .ok_or_else(|| "resolve home for managed Dure CLI failed".to_string())?;
    let dure = crate::dure_cli_install::resolve_channel_dure_command(&channel.name, &home)?
        .ok_or_else(|| {
            format!(
                "managed Dure CLI is unavailable for app channel `{}`",
                channel.name
            )
        })?;
    #[cfg(unix)]
    return render_managed_exec_from(
        &command,
        &channel.name,
        &dure.directory,
        context.path_supplement,
    );
    #[cfg(windows)]
    let hook = launch_hook(provider_id, &command, &channel)?;
    #[cfg(windows)]
    render_managed_exec_from(
        &command,
        &channel.name,
        &dure.directory,
        &crate::dure_cli_install::installed_companion(&channel.name, &home)?,
        hook.as_deref(),
        |name| crate::provider_preflight::launch_program(name, context.cwd),
    )
}

/// The published step for a launch of `command`. One that only reports may be
/// missing; a provider that can't run without its step doesn't start.
#[cfg(windows)]
fn launch_hook(
    provider_id: &str,
    command: &str,
    channel: &crate::app_channel::AppChannel,
) -> Result<Option<String>, String> {
    let Some(step) = dure_app::managed_hook_step_v1(provider_id) else {
        return Ok(None);
    };
    let own = managed_hook_executable(provider_id)
        .is_some_and(|name| command == name || command.starts_with(&format!("{name} ")));
    let published = if own {
        integrations::published_hook_path(provider_id, channel)
    } else {
        Err(format!(
            "managed_hook_command_unsupported: {provider_id} starts only with its own command"
        ))
    };
    match published {
        Ok(path) => Ok(Some(path)),
        Err(error) if step.is_required() => Err(error),
        Err(error) => {
            eprintln!("starting {provider_id} without activity reporting: {error}");
            Ok(None)
        }
    }
}

#[cfg(all(test, windows))]
pub(crate) mod windows_tests {
    use super::*;

    /// A folder that every account may read, with an older `name` in it that
    /// took that over. Everyone goes by the number that is the same in every
    /// language.
    pub(crate) fn folder_open_to_all(name: &str) -> (tempfile::TempDir, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let granted = std::process::Command::new("icacls")
            .arg(folder.path())
            .args(["/grant", "*S-1-1-0:(OI)(CI)R"])
            .output()
            .unwrap();
        assert!(granted.status.success(), "{granted:?}");
        let path = folder.path().join(name);
        std::fs::write(&path, "older").unwrap();
        assert!(!opens_for_this_account_only(&path));
        (folder, path)
    }

    pub(crate) fn opens_for_this_account_only(path: &Path) -> bool {
        dure_private_files::Entry::at(path).unwrap().owner_only()
    }

    #[test]
    fn an_owner_only_file_opens_for_this_account_only_also_where_a_wider_one_lay() {
        let (folder, path) = folder_open_to_all("settings.json");
        write_owner_only_file(folder.path(), &path, b"newer", 0o600).unwrap();
        assert!(opens_for_this_account_only(&path));
        assert_eq!(std::fs::read(&path).unwrap(), b"newer");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn codex_starts_only_with_its_published_driver_and_the_others_without_a_step_too() {
        let folder = tempfile::tempdir().unwrap();
        let control = folder.path().join("control");
        dure_private_files::create_private_directory(&control).unwrap();
        let channel = crate::app_channel::AppChannel {
            name: "qa-codex".into(),
            app_root: folder.path().into(),
            control_dir: control.clone(),
        };
        let start = |provider: &str, command: &str| launch_hook(provider, command, &channel);
        let refused = |provider: &str, command: &str| {
            let error = start(provider, command).unwrap_err();
            assert!(error.starts_with("managed_"), "{error}");
        };
        // Nothing is published.
        refused("codex", "codex resume x");
        assert_eq!(start("qwen-code", "qwen"), Ok(None));
        assert_eq!(start("claude", "claude"), Ok(None));

        let publish = |integration| {
            let codex = ProviderIdV1::new("codex").unwrap();
            let native = BTreeMap::from([(codex, integration)]);
            integrations::publish_provider_runtime_integrations("qa-codex", &control, native)
                .unwrap();
        };
        // Another version's entry, which this one has no step for.
        publish(ProviderRuntimeIntegrationV1::NotificationCommand {
            command: vec![control.join("notify.exe").to_str().unwrap().into()],
        });
        refused("codex", "codex");

        let runtime = folder.path().join("hmux-runtime.exe");
        publish(integrations::publish_managed_hook(&control, &runtime, "codex").unwrap());
        let driver = control.join("managed-codex-driver.json");
        assert_eq!(
            start("codex", "codex resume x"),
            Ok(Some(driver.to_str().unwrap().into()))
        );
        refused("codex", "another codex");

        // The file fails its check.
        let opened = std::process::Command::new("icacls")
            .arg(&driver)
            .args(["/grant", "*S-1-1-0:(M)"])
            .output()
            .unwrap();
        assert!(opened.status.success(), "{opened:?}");
        refused("codex", "codex");
        std::fs::remove_file(&driver).unwrap();
        refused("codex", "codex");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::fixture_executable::write_fixture_executable;

    #[test]
    fn settings_use_a_token_free_channel_handoff_command() {
        let settings = claude_settings(Path::new("/tmp/dure/managed-claude-hook-v1.py"));
        assert_eq!(
            settings["hooks"]["SessionStart"][0]["hooks"][0]["type"],
            "command"
        );
        assert_eq!(
            settings["hooks"]["SessionStart"][0]["hooks"][0]["command"],
            "/tmp/dure/managed-claude-hook-v1.py"
        );
        assert_eq!(
            settings["hooks"]["SessionStart"][0]["hooks"][0]["args"],
            json!(["claude", "--managed-direct", "--terminal-events"])
        );
        let serialized = serde_json::to_string(&settings).unwrap();
        assert!(!serialized.contains("Bearer"));
        assert!(!serialized.contains("127.0.0.1"));
        assert!(settings.get("permissions").is_none());
        assert!(settings.get("env").is_none());
    }

    #[test]
    #[cfg(unix)]
    fn managed_hook_launchers_wrap_the_executable_their_terminal_launch_starts() {
        for (provider, executable) in [
            ("pi", "pi"),
            ("gemini", "gemini"),
            ("qwen-code", "qwen"),
            ("antigravity", "agy"),
            ("openclaude", "openclaude"),
            ("opencode", "opencode"),
            ("kilocode", "kilo"),
        ] {
            assert_eq!(
                managed_hook_executable(provider).as_deref(),
                Some(executable),
                "{provider}"
            );
        }
        assert_eq!(managed_hook_executable("kimi"), None);
    }

    #[test]
    fn an_antigravity_account_never_starts_without_the_launcher() {
        let account = ProviderStateEnvironment::from_mutations(
            BTreeMap::from([(
                "DURE_ANTIGRAVITY_CONFIG_DIR".to_string(),
                crate::test_environment::absolute("/home/a/.dure/accounts/antigravity-work"),
            )]),
            std::collections::BTreeSet::new(),
        )
        .unwrap();
        let person = ProviderStateEnvironment::default();
        let no_features = crate::launch_features::LaunchFeatures::new();
        let context = |environment| ManagedExecContext {
            provider_state_environment: environment,
            cwd: Path::new("/"),
            path_supplement: None,
            moved: Default::default(),
            launch_features: &no_features,
        };
        // A command that is not the provider's own never reaches the launcher.
        let refused =
            inject_provider_settings("antigravity", "/opt/agy/bin/agy --model x", &context(&account))
                .unwrap_err();
        assert!(
            refused.starts_with("provider_account_launcher_required: "),
            "{refused}"
        );
        assert_eq!(
            inject_provider_settings("antigravity", "/opt/agy/bin/agy --model x", &context(&person))
                .unwrap(),
            "/opt/agy/bin/agy --model x"
        );
    }

    #[test]
    fn non_claude_commands_are_unchanged() {
        assert_eq!(
            inject_provider_settings_from("kimi", "kimi", Path::new("/unused"), &[], None).unwrap(),
            "kimi"
        );
    }

    #[test]
    fn system_default_codex_launch_injects_the_managed_completion_reporter() {
        let fixture = std::env::temp_dir().join(format!(
            "dure-codex-launch-isolation-{}",
            crate::server::gen_token().unwrap()
        ));
        let home = fixture.join("home");
        let dure_home = fixture.join("dure-home");
        let discovery_root = fixture.join("hmux-discovery");
        let control = dure_home.join("channels/dev-completion-red-a1b2c3d4");
        for directory in [&home, &control, &discovery_root] {
            std::fs::create_dir_all(directory).unwrap();
        }

        let command = inject_provider_settings_from(
            "codex",
            "codex resume 0199aaaa-bbbb-7ac2-97b7-617afd8e0d27",
            &control,
            &[],
            None,
        )
        .unwrap();

        assert!(
            command.contains("managed-codex-notify.sh"),
            "system-default managed Codex launch had no semantic completion producer: {command}"
        );
        assert!(command.contains("notify="), "Codex notify override missing: {command}");
        assert!(!command.contains("hook"), "unexpected launch argument: {command}");
        assert!(
            command.contains("tui.terminal_title") && command.contains("thread"),
            "managed Codex launch did not request the thread terminal title: {command}"
        );
        assert!(
            !command.contains("tui.alternate_screen="),
            "managed Codex launch unexpectedly overrode its inline-screen policy: {command}"
        );
        assert!(home.starts_with(&fixture));
        assert!(dure_home.starts_with(&fixture));
        assert!(discovery_root.starts_with(&fixture));
        std::fs::remove_dir_all(fixture).unwrap();
    }

    #[test]
    fn provider_runtime_contract_projects_both_thin_adapters_without_tokens() {
        let document = provider_runtime_integrations_document(
            "dev-completion-contract-a1b2c3d4",
            Some(PathBuf::from("/fixture/managed-claude-settings.json")),
            Some(ProviderRuntimeIntegrationV1::NotificationCommand {
                command: vec![
                    "/fixture/managed-codex-notify.sh".into(),
                    "/fixture/managed-codex-user-notify.sh".into(),
                ],
            }),
            BTreeMap::new(),
        )
        .unwrap();

        assert!(matches!(
            document
                .integration(&ProviderIdV1::new("claude").unwrap())
                .unwrap(),
            ProviderRuntimeIntegrationV1::SettingsFile { .. }
        ));
        assert!(matches!(
            document
                .integration(&ProviderIdV1::new("codex").unwrap())
                .unwrap(),
            ProviderRuntimeIntegrationV1::NotificationCommand { .. }
        ));
        let serialized = serde_json::to_string(&document).unwrap();
        assert!(!serialized.contains("Bearer"));
        assert!(!serialized.contains("report-secret"));
    }

    #[cfg(unix)]
    #[test]
    fn codex_launch_keeps_user_notify_argv_private_and_chains_the_original_json() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = std::env::temp_dir().join(format!(
            "dure-codex-user-notify-isolation-{}",
            crate::server::gen_token().unwrap()
        ));
        let control = fixture.join("dure-home/channels/dev-completion-green-b2c3d4e5");
        std::fs::create_dir_all(&control).unwrap();
        let marker = fixture.join("user-notify-received");
        let user_script = fixture.join("user-notify.sh");
        write_fixture_executable(
            &user_script,
            format!(
                "#!/bin/sh\nprintf '%s\\n%s' \"$1\" \"$2\" > '{}'\n",
                marker.display()
            ),
        );
        let private_argument = "private-user-notify-argument";
        let chain = vec![
            user_script.to_string_lossy().into_owned(),
            private_argument.to_string(),
        ];

        let command = inject_provider_settings_from("codex", "codex", &control, &chain, None).unwrap();
        assert!(command.contains(CODEX_NOTIFY_SCRIPT_FILE));
        assert!(command.contains(CODEX_USER_NOTIFY_WRAPPER_PREFIX));
        assert!(
            !command.contains(private_argument),
            "user notify argv leaked into the launch command: {command}"
        );

        let wrapper = std::fs::read_dir(&control)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(CODEX_USER_NOTIFY_WRAPPER_PREFIX))
            })
            .expect("content-addressed user notify wrapper");
        assert_eq!(
            std::fs::symlink_metadata(&wrapper)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );

        let payload = r#"{"type":"agent-turn-complete","turn-id":"0199cccc-dddd-7b80"}"#;
        crate::fixture_executable::rewrite_fixture_executable(&wrapper);
        let status = std::process::Command::new(&wrapper)
            .arg(payload)
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(
            std::fs::read_to_string(marker).unwrap(),
            format!("{private_argument}\n{payload}")
        );

        std::fs::remove_dir_all(fixture).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn managed_exec_pins_the_channel_launcher_after_shell_startup() {
        let command = render_managed_exec_from(
            "codex --resume conversation-1",
            "dev-feature-a1b2c3d4",
            Path::new("/verified channel/bin"),
            None,
        )
        .unwrap()
        .into_command_template(Path::new("/bin/sh"));
        assert_eq!(
            command[2],
            format!("PATH='/verified channel/bin':{} exec {}", crate::login_shell::USER_COMMAND_PATH, inject_app_channel_from("codex --resume conversation-1", "dev-feature-a1b2c3d4"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn standalone_provider_is_found_and_resumed_with_a_gui_path() {
        use std::os::unix::fs::symlink;
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().join("home ' $(literal)");
        let bin = home.join(".local/bin");
        let release = home.join(".codex/packages/standalone/releases/fixture/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&release).unwrap();
        let provider = release.join("codex");
        write_fixture_executable(&provider, "#!/bin/sh\nif [ \"$1\" = --version ]; then printf 'codex-cli fixture\\n'; else printf '%s\\n' \"$@\" \"$CODEX_HOME\" \"$DURE_APP_CHANNEL\"; fi\n");
        symlink(&provider, bin.join("codex")).unwrap();
        // A real login startup file can replace the inherited GUI PATH.
        std::fs::write(home.join(".zprofile"), "export PATH=/usr/bin:/bin\n").unwrap();
        let shell = if cfg!(target_os = "macos") {
            "/bin/zsh"
        } else {
            "/bin/sh"
        };
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "managed_hooks::tests::standalone_provider_child_probe",
                "--nocapture",
            ])
            .env_clear()
            .env("HOME", &home)
            .env("ZDOTDIR", &home)
            .env("DURE_HOME", home.join(".dure"))
            .env("HMUX_DISCOVERY_ROOT", fixture.path().join("discovery"))
            .env("PATH", "/usr/bin:/bin")
            .env("SHELL", shell)
            .env("DURE_PROVIDER_PATH_FIXTURE", &home)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(unix)]
    #[test]
    fn standalone_provider_child_probe() {
        let Some(home) = std::env::var_os("DURE_PROVIDER_PATH_FIXTURE") else {
            return;
        };
        let home = PathBuf::from(home);
        let result =
            crate::provider_preflight::run("codex", "codex", &home, Default::default(), true)
                .unwrap();
        let result = serde_json::to_value(result).unwrap();
        assert_eq!(result["ready"], true, "{result}");
        assert_eq!(result["version"], "codex-cli fixture");
        let command = render_managed_exec_from(
            "codex resume conversation-fixture",
            "dev-fixture",
            &home.join("channel/bin"),
            None,
        )
        .unwrap()
        .into_command_template(&crate::login_shell::resolve_login_shell());
        let output = std::process::Command::new(&command[0])
            .args(&command[1..])
            .env("CODEX_HOME", home.join("account"))
            .current_dir(&home)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!(
                "resume\nconversation-fixture\n{}\ndev-fixture\n",
                home.join("account").display()
            )
        );
        std::fs::remove_file(home.join(".local/bin/codex")).unwrap();
        let missing =
            crate::provider_preflight::run("codex", "codex", &home, Default::default(), false)
                .unwrap();
        assert_eq!(
            serde_json::to_value(missing).unwrap()["status"],
            "not_found"
        );
    }

    #[cfg(unix)]
    #[test]
    fn managed_exec_runs_after_shell_environment_assignments() {
        let command = render_managed_exec_from(
            "/usr/bin/printf managed-launch-ready",
            "dev-feature-a1b2c3d4",
            Path::new("/verified channel/bin"),
            None,
        )
        .unwrap()
        .into_command_template(Path::new("/bin/sh"));
        let output = std::process::Command::new(&command[0])
            .args(&command[1..])
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, b"managed-launch-ready");
    }

    #[cfg(unix)]
    #[test]
    fn managed_exec_appends_interactive_only_path_after_the_login_path() {
        let command = render_managed_exec_from(
            "codex --resume conversation-1",
            "dev-feature-a1b2c3d4",
            Path::new("/verified channel/bin"),
            Some("/Users/me/.nvm/versions/node/v22.0.0/bin:/opt/it's"),
        )
        .unwrap()
        .into_command_template(Path::new("/bin/sh"));
        assert_eq!(
            command[2],
            format!(
                "PATH='/verified channel/bin':{}:'/Users/me/.nvm/versions/node/v22.0.0/bin:/opt/it'\"'\"'s' exec {}",
                crate::login_shell::USER_COMMAND_PATH,
                inject_app_channel_from("codex --resume conversation-1", "dev-feature-a1b2c3d4")
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn managed_exec_runs_a_provider_found_only_on_the_interactive_path() {
        let fixture = tempfile::tempdir().unwrap();
        let tools = fixture.path().join("nvm bin");
        std::fs::create_dir(&tools).unwrap();
        let provider = tools.join("fixture-provider");
        write_fixture_executable(&provider, "#!/bin/sh\nprintf interactive-provider-ran\n");
        let command = render_managed_exec_from(
            "fixture-provider",
            "dev-feature-a1b2c3d4",
            Path::new("/verified channel/bin"),
            Some(tools.to_str().unwrap()),
        )
        .unwrap()
        .into_command_template(Path::new("/bin/sh"));

        let output = std::process::Command::new(&command[0])
            .args(&command[1..])
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, b"interactive-provider-ran");
    }

    #[cfg(unix)]
    #[test]
    fn published_owner_only_settings_leave_other_channels_untouched_and_inject_claude() {
        use std::os::unix::fs::PermissionsExt;

        let app_root = std::env::temp_dir().join(format!(
            "hebbian-managed-hooks-{}",
            crate::server::gen_token().unwrap()
        ));
        let channels = app_root.join("channels");
        let directory = channels.join("dev-current-a1b2c3d4");
        let previous = channels.join("dev-previous-a1b2c3d4");
        let unsafe_channel = channels.join("dev-unsafe-a1b2c3d4");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::create_dir(&previous).unwrap();
        std::fs::create_dir(&unsafe_channel).unwrap();
        for path in [&channels, &directory, &previous, &unsafe_channel] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let previous_settings = claude_settings_path(&previous);
        std::fs::write(&previous_settings, b"{\"legacy\":true}\n").unwrap();
        std::fs::set_permissions(&previous_settings, std::fs::Permissions::from_mode(0o600))
            .unwrap();
        let unsafe_settings = claude_settings_path(&unsafe_channel);
        let unsafe_contents = b"{\"notOwnerOnly\":true}\n";
        std::fs::write(&unsafe_settings, unsafe_contents).unwrap();
        std::fs::set_permissions(
            &unsafe_settings,
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        let script_contents = native_hook_shim(
            Path::new("/fixture/bin/dure-control-plane"),
            Path::new("/fixture/bin/hmux-runtime"),
        )
        .unwrap();
        publish_claude_settings_from(&directory, script_contents).unwrap();

        let path = claude_settings_path(&directory);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let script_path = claude_hook_script_path(&directory);
        assert_eq!(
            std::fs::metadata(&script_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::read(&previous_settings).unwrap(),
            b"{\"legacy\":true}\n"
        );
        assert!(!claude_hook_script_path(&previous).exists());
        assert_eq!(std::fs::read(&unsafe_settings).unwrap(), unsafe_contents);
        assert!(!claude_settings_path(&app_root).exists());
        // A provider-default account that stores no mode keeps the managed settings.
        let home = app_root.join("home");
        let cwd = app_root.join("project");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir(&cwd).unwrap();
        let provider_default = ProviderStateEnvironment::from_mutations(
            BTreeMap::new(),
            std::collections::BTreeSet::from(["CLAUDE_CONFIG_DIR".into()]),
        )
        .unwrap();
        let no_features = crate::launch_features::LaunchFeatures::new();
        let code_mode = crate::launch_features::LaunchFeatures::from([
            dure_app::ProviderLaunchFeatureIdV1::new("experimental_code_mode").unwrap(),
        ]);
        let launch_with = |moved, launch_features, command| {
            claude_command(
                &path,
                &ManagedExecContext {
                    provider_state_environment: &provider_default,
                    cwd: &cwd,
                    path_supplement: None,
                    moved,
                    launch_features,
                },
                Some(home.as_path()),
                command,
            )
        };
        let launch_as = |account, command| {
            let moved = crate::conversation_account::Moved { account, ..Default::default() };
            launch_with(moved, &no_features, command)
        };
        let launch = |command| launch_as(false, command);
        assert_eq!(
            launch("claude --resume conversation-1").unwrap(),
            format!(
                "claude --settings {} --resume conversation-1",
                shell_words::quote(&path.to_string_lossy())
            )
        );
        assert!(launch("claude-other").is_err());
        // One that stores a mode declares it in a composition beside them.
        std::fs::write(
            home.join(".claude/settings.json"),
            br#"{"permissions":{"defaultMode":"acceptEdits"}}"#,
        )
        .unwrap();
        let settings = |command: String| {
            command
                .strip_prefix("claude --settings '")
                .and_then(|rest| rest.strip_suffix("' --resume conversation-1"))
                .expect("one composed --settings before the resume arguments")
                .to_owned()
        };
        let composed = settings(launch("claude --resume conversation-1").unwrap());
        assert_eq!(
            Path::new(&composed).parent().unwrap(),
            directory
                .canonicalize()
                .unwrap()
                .join("claude-launch-settings")
        );
        let composed: serde_json::Value =
            serde_json::from_slice(&std::fs::read(composed).unwrap()).unwrap();
        assert_eq!(composed["permissions"]["defaultMode"], "acceptEdits");
        assert_eq!(
            composed["hooks"],
            claude_settings(&claude_hook_script_path(&directory))["hooks"]
        );
        // A conversation Dure moved to another account keeps all of that and
        // answers Claude's question about who continues it.
        let moved = settings(launch_as(true, "claude --resume conversation-1").unwrap());
        let mut moved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(moved).unwrap()).unwrap();
        let env = moved.as_object_mut().unwrap().remove("env");
        assert_eq!(env, Some(json!({ "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG": "1" })));
        assert_eq!(moved, composed);
        // Code Mode turned on in Settings joins the same document, beside a
        // move or without one.
        let environment = |account| {
            let moved = crate::conversation_account::Moved { account, ..Default::default() };
            let featured = settings(
                launch_with(moved, &code_mode, "claude --resume conversation-1").unwrap(),
            );
            let mut featured: serde_json::Value =
                serde_json::from_slice(&std::fs::read(featured).unwrap()).unwrap();
            let env = featured.as_object_mut().unwrap().remove("env");
            assert_eq!(featured, composed);
            env
        };
        assert_eq!(
            environment(false),
            Some(json!({ "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE": "1" }))
        );
        assert_eq!(
            environment(true),
            Some(json!({
                "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG": "1",
                "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE": "1",
            }))
        );

        // An Agent Dure put on Claude by itself is told its Default mode, unless
        // the command names a mode its person picked (#2857).
        let by_itself = crate::conversation_account::Moved {
            names_default_mode: true,
            ..Default::default()
        };
        for (command, told) in [
            ("claude --resume conversation-1", " --permission-mode default --resume conversation-1"),
            (
                "claude --dangerously-skip-permissions --resume conversation-1",
                " --dangerously-skip-permissions --resume conversation-1",
            ),
            (
                "claude --permission-mode plan --resume conversation-1",
                " --permission-mode plan --resume conversation-1",
            ),
        ] {
            let launched = launch_with(by_itself, &no_features, command).unwrap();
            assert!(launched.ends_with(&format!("'{told}")), "{launched}");
        }

        std::fs::remove_dir_all(app_root).unwrap();
    }

    #[test]
    fn claude_settings_register_every_lease_bearing_lifecycle_hook() {
        let settings = claude_settings(Path::new("/managed/hook.py"));
        for event in [
            "SessionStart",
            "UserPromptSubmit",
            "PreToolUse",
            "Stop",
            "StopFailure",
            "Notification",
        ] {
            assert!(
                settings["hooks"][event][0]["hooks"][0]["command"].is_string(),
                "{event} hook missing"
            );
        }
    }

    #[test]
    fn changed_settings_or_script_fail_the_publication_generation_check() {
        let directory = std::env::temp_dir().join(format!(
            "hebbian-managed-hooks-stale-{}",
            crate::server::gen_token().unwrap()
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = claude_settings_path(&directory);
        let expected = b"{\"hooks\": {\"SessionStart\": []}}\n".to_vec();
        std::fs::write(&path, &expected).unwrap();
        let script_path = claude_hook_script_path(&directory);
        std::fs::write(&script_path, MANAGED_PROVIDER_HOOK_SCRIPT).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let published = PublishedClaudeSettings {
            path: path.clone(),
            contents: expected,
            script: Some((script_path.clone(), MANAGED_PROVIDER_HOOK_SCRIPT.to_vec())),
        };
        validate_published_claude_settings(&path, &published).unwrap();

        std::fs::write(&path, b"{\"hooks\": {}}\n").unwrap();
        assert!(validate_published_claude_settings(&path, &published)
            .unwrap_err()
            .contains("changed after publication"));

        std::fs::write(&path, &published.contents).unwrap();
        std::fs::write(&script_path, b"#!/usr/bin/env python3\n").unwrap();
        assert!(validate_published_claude_settings(&path, &published)
            .unwrap_err()
            .contains("Claude channel handoff script changed after publication"));

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn codex_lifecycle_script_is_token_free_and_supports_native_boundaries() {
        let script = std::str::from_utf8(MANAGED_PROVIDER_HOOK_SCRIPT).unwrap();
        assert!(script.contains("internal-hmux-managed-agent-state-report"));
        assert!(script.contains("hmux-managed-agent-state-report-v1"));
        assert!(script.contains("agent-turn-complete"));
        assert!(script.contains("SessionStart"));
        assert!(script.contains("UserPromptSubmit"));
        assert!(script.contains("run_codex_user_notify"));
        assert!(!script.contains("/hooks/codex"));
        assert!(!script.contains("report-secret"));
    }

    #[cfg(unix)]
    #[test]
    fn tampered_codex_notify_files_fail_publication_validation() {
        let directory = std::env::temp_dir().join(format!(
            "hebbian-codex-notify-tamper-{}",
            crate::server::gen_token().unwrap()
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("script.sh");
        write_owner_only_file(&directory, &path, b"#!/bin/sh\nexit 0\n", 0o700).unwrap();
        validate_published_file(
            &path,
            b"#!/bin/sh\nexit 0\n",
            "script",
            "managed_codex_notify_unavailable",
        )
        .unwrap();
        std::fs::write(&path, b"#!/bin/sh\nexit 1\n").unwrap();
        assert!(validate_published_file(
            &path,
            b"#!/bin/sh\nexit 0\n",
            "script",
            "managed_codex_notify_unavailable",
        )
        .unwrap_err()
        .contains("changed after publication"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// The only test mutating the global publication registry covers publish,
    /// validation, and tamper rejection serially. The QA smoke covers both
    /// native Codex lifecycle boundaries through the direct Hmux handoff.
    #[cfg(unix)]
    #[test]
    fn published_codex_lifecycle_script_is_owner_only_and_tamper_evident() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!(
            "hebbian-codex-notify-{}",
            crate::server::gen_token().unwrap()
        ));
        std::fs::create_dir(&directory).unwrap();
        let runtime = Path::new("/fixture/immutable/hmux-runtime");
        let rendered = render_managed_provider_hook_script(runtime).unwrap();
        publish_codex_notify(&directory, runtime).unwrap();
        let script = codex_notify_command().expect("published notify must verify");
        assert_eq!(script, codex_notify_script_path(&directory).to_string_lossy());
        assert_eq!(
            std::fs::metadata(&script).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(std::fs::read(&script).unwrap(), rendered);
        assert!(
            std::str::from_utf8(&rendered)
                .unwrap()
                .contains("/fixture/immutable/hmux-runtime")
        );

        // A post-publication mutation must make spawn injection fail closed.
        std::fs::write(codex_notify_script_path(&directory), "#!/bin/sh\nexit 0\n").unwrap();
        assert!(codex_notify_command().is_none());

        // Clear ambient publication state before another test can observe it.
        *published_codex_notify().lock().unwrap() = None;
        std::fs::remove_dir_all(directory).unwrap();
    }
}
