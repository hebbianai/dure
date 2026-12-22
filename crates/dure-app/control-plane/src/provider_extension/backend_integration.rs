//! The managed terminal integrations on a host without a Dure app (#1804).
//! A Dure app publishes the managed integrations of every provider it runs; a
//! backend on a host where none did publishes the same providers' itself,
//! when it starts. An app's publication always wins: the backend writes only
//! its own files, and creates the integration document only where there is
//! none. Each start rewrites the backend's files, so after an update they
//! name the executables of the backend that runs now, and the backend's own
//! document, should the home have moved. An app's first start has a backend
//! before it publishes, so the backend's files can be there beside an app's
//! document: agents it started meanwhile run them, and they are kept current
//! too. Otherwise they would name, and so keep, that first release for good.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

use dure_app::{
    MANAGED_HOOK_PROVIDERS_V1, PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1,
    PROVIDER_RUNTIME_INTEGRATIONS_SCHEMA_VERSION_V1, ProviderIdV1, ProviderRuntimeIntegrationV1,
    ProviderRuntimeIntegrationsV1, claude_managed_hook_settings_v1, claude_native_hook_shim_v1,
    codex_native_launcher_v1, codex_notify_chain_v1, codex_user_notify_wrapper_v1,
    effective_codex_config_root_v1, managed_hook_integration_v1,
};

use super::{
    ChannelProviderRuntimeIntegrationSource, ProviderRuntimeIntegrationRequirement,
    require_owner_directory,
};
use crate::{ControlPlaneError, private_record};

const CLAUDE_SETTINGS_FILE: &str = "managed-claude-backend-settings.json";
const CLAUDE_HOOK_FILE: &str = "managed-claude-backend-hook.sh";
const CODEX_LAUNCHER_FILE: &str = "managed-codex-backend-launch.sh";
const CODEX_USER_NOTIFY_PREFIX: &str = "managed-codex-backend-user-notify-";
/// Where the backend writes the integrations whose hooks are scripts. They
/// import their siblings by the app's file names, so the backend's set has a
/// directory of its own, where an app's files never are. On the stable
/// channel the channel's directory is the Dure home, so the name must not be
/// one of the home's own (`backend/` holds the backend's state).
const HOOKS_DIRECTORY: &str = "managed-backend-hooks";

/// What a backend's start did about the managed terminal integrations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BackendIntegration {
    /// The integration document lists the backend's own Claude hook, and
    /// the launchers of the other providers the app publishes, all naming
    /// this backend's executables. A provider whose files could not be
    /// written, or Codex when its config could not be read, is left out.
    Published,
    /// A Dure app published the document; the backend left it as it is, and
    /// rewrote only files of its own that were there already.
    AppPublished,
    /// The document or its directory fails this check, so the backend left
    /// it alone; `dure doctor` names the same check.
    Unavailable(ProviderRuntimeIntegrationRequirement),
}

/// Publish the managed terminal integrations for this host's channel, as the
/// backend running `control_plane` and `hmux_runtime`, unless an app has.
pub(crate) fn publish_backend_integrations(
    app_root: &Path,
    control_plane: &Path,
    hmux_runtime: &Path,
) -> Result<BackendIntegration, ControlPlaneError> {
    publish_at(
        &ChannelProviderRuntimeIntegrationSource::new(app_root),
        control_plane,
        hmux_runtime,
        codex_config_root(),
    )
}

/// The Codex config a provider-default Codex launch from this backend reads,
/// whose `notify` chain the launcher keeps running.
fn codex_config_root() -> Result<PathBuf, String> {
    let environment = dure_provider_profile::provider_default_state_environment("codex")?;
    effective_codex_config_root_v1(
        environment.values().get("CODEX_HOME").map(String::as_str),
        environment.removals().contains("CODEX_HOME"),
        std::env::var_os("CODEX_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

pub(super) fn publish_at(
    source: &ChannelProviderRuntimeIntegrationSource,
    control_plane: &Path,
    hmux_runtime: &Path,
    codex_config_root: Result<PathBuf, String>,
) -> Result<BackendIntegration, ControlPlaneError> {
    use BackendIntegration::{AppPublished, Published, Unavailable};
    use ProviderRuntimeIntegrationRequirement as Requirement;
    let (Some(channel), Some(control_dir)) = (&source.channel, &source.control_dir) else {
        return Ok(Unavailable(Requirement::Channel));
    };
    let claude = ProviderIdV1::new("claude").expect("static provider ID is valid");
    // Only the backend lists its own Claude settings file; an app's document
    // never does. The file name decides, so a home reached by another path,
    // or moved, is still the backend's own.
    let ours = |integration: Option<&ProviderRuntimeIntegrationV1>| {
        matches!(integration, Some(ProviderRuntimeIntegrationV1::SettingsFile { path })
            if Path::new(path).file_name() == Some(OsStr::new(CLAUDE_SETTINGS_FILE)))
    };
    let published = match source.load() {
        Ok(document) if ours(document.integration(&claude)) => Some(document),
        Ok(_) => {
            if control_dir.join(CLAUDE_HOOK_FILE).try_exists()? {
                write_files(control_dir, control_plane, hmux_runtime, codex_config_root)?;
            }
            return Ok(AppPublished);
        }
        Err(Requirement::DocumentMissing) => None,
        Err(requirement) => return Ok(Unavailable(requirement)),
    };
    if published.is_none() {
        // A channel no app ran for has no directory yet.
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(control_dir)?;
        if require_owner_directory(control_dir).is_err() {
            return Ok(Unavailable(Requirement::Directory));
        }
    }
    let document = ProviderRuntimeIntegrationsV1 {
        schema_version: PROVIDER_RUNTIME_INTEGRATIONS_SCHEMA_VERSION_V1,
        channel: channel.clone(),
        integrations: write_files(control_dir, control_plane, hmux_runtime, codex_config_root)?,
    };
    if published.as_ref() == Some(&document) {
        return Ok(Published);
    }
    document
        .validate()
        .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
    let mut contents = serde_json::to_vec_pretty(&document)
        .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
    contents.push(b'\n');
    let path = control_dir.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1);
    if published.is_some() {
        // The backend's own document, from an earlier start or another path,
        // unless an app published its own while the files above were written.
        let claude = ProviderIdV1::new("claude").expect("static provider ID is valid");
        if source
            .load()
            .is_ok_and(|current| !ours(current.integration(&claude)))
        {
            return Ok(AppPublished);
        }
        private_record::replace_bytes(&path, &contents, 0o600)?;
        return Ok(Published);
    }
    // An app that published in the meantime keeps its document.
    let created = private_record::create_bytes(&path, &contents)?;
    Ok(if created { Published } else { AppPublished })
}

/// Write the backend's own files, all naming this backend's executables, and
/// return the integration each provider has in them.
fn write_files(
    control_dir: &Path,
    control_plane: &Path,
    hmux_runtime: &Path,
    codex_config_root: Result<PathBuf, String>,
) -> Result<BTreeMap<ProviderIdV1, ProviderRuntimeIntegrationV1>, ControlPlaneError> {
    let hook = control_dir.join(CLAUDE_HOOK_FILE);
    let settings = control_dir.join(CLAUDE_SETTINGS_FILE);
    let shim = claude_native_hook_shim_v1(control_plane, hmux_runtime)
        .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
    private_record::replace_bytes(&hook, &shim, 0o700)?;
    let mut contents = serde_json::to_vec_pretty(&claude_managed_hook_settings_v1(&utf8(&hook)?))
        .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
    contents.push(b'\n');
    private_record::replace_bytes(&settings, &contents, 0o600)?;
    let mut integrations = BTreeMap::from([(
        ProviderIdV1::new("claude").expect("static provider ID is valid"),
        ProviderRuntimeIntegrationV1::SettingsFile {
            path: utf8(&settings)?,
        },
    )]);
    // Codex's config is the person's own; one the backend cannot read leaves
    // Codex out, and Claude's integration still stands.
    match publish_codex(control_dir, control_plane, hmux_runtime, codex_config_root) {
        Ok(path) => {
            integrations.insert(
                ProviderIdV1::new("codex").expect("static provider ID is valid"),
                ProviderRuntimeIntegrationV1::CommandWrapper { path },
            );
        }
        Err(errno) => {
            crate::backend_log::record_once_open(crate::backend_log::event::provider_left_out(
                crate::backend_log::event::LeftOut::Codex,
                errno,
            ))
        }
    }
    publish_hooks(control_dir, hmux_runtime, &mut integrations);
    Ok(integrations)
}

/// Write Codex's launcher, and the wrapper of the person's own `notify`
/// chain when there is one, and return the launcher's path.
fn publish_codex(
    control_dir: &Path,
    control_plane: &Path,
    hmux_runtime: &Path,
    config_root: Result<PathBuf, String>,
) -> Result<String, Option<crate::backend_log::event::SystemCode>> {
    use crate::backend_log::event::SystemRefusal as _;
    let config_root = config_root.map_err(|_| None)?;
    let chain = codex_notify_chain_v1(&config_root).map_err(|_| None)?;
    let notify = if chain.is_empty() {
        None
    } else {
        let (digest, contents) = codex_user_notify_wrapper_v1(&chain);
        let path = control_dir.join(format!("{CODEX_USER_NOTIFY_PREFIX}{digest}.sh"));
        private_record::replace_bytes(&path, &contents, 0o700)
            .map_err(|error| error.system_code())?;
        Some(path)
    };
    let launcher = control_dir.join(CODEX_LAUNCHER_FILE);
    let contents = codex_native_launcher_v1(control_plane, hmux_runtime, notify.as_deref())
        .map_err(|_| None)?;
    private_record::replace_bytes(&launcher, &contents, 0o700)
        .map_err(|error| error.system_code())?;
    utf8(&launcher).map_err(|_| None)
}

/// Write the integrations of the providers whose hooks are scripts into the
/// backend's hooks directory, and list each one written. One that cannot be
/// written is left out; the others still stand.
fn publish_hooks(
    control_dir: &Path,
    hmux_runtime: &Path,
    integrations: &mut BTreeMap<ProviderIdV1, ProviderRuntimeIntegrationV1>,
) {
    use crate::backend_log::event::{LeftOut, SystemRefusal as _, provider_left_out};
    let directory = control_dir.join(HOOKS_DIRECTORY);
    let created = match fs::DirBuilder::new().mode(0o700).create(&directory) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => Err(error.system_code()),
        // It must be a directory only this user can open.
        _ => require_owner_directory(&directory).map_err(|_| None),
    };
    if let Err(errno) = created {
        crate::backend_log::record_once_open(provider_left_out(LeftOut::Scripts, errno));
        return;
    }
    for provider in MANAGED_HOOK_PROVIDERS_V1 {
        let written = managed_hook_integration_v1(provider, &directory, hmux_runtime)
            .ok()
            .flatten()
            .ok_or(None)
            .and_then(|rendered| {
                for file in &rendered.files {
                    private_record::replace_bytes(
                        &directory.join(file.name),
                        &file.contents,
                        file.mode,
                    )
                    .map_err(|error| error.system_code())?;
                }
                Ok(rendered.integration)
            });
        match written {
            Ok(integration) => {
                integrations.insert(
                    ProviderIdV1::new(provider).expect("static provider ID is valid"),
                    integration,
                );
            }
            Err(errno) => {
                crate::backend_log::record_once_open(provider_left_out(
                    LeftOut::named(provider),
                    errno,
                ));
            }
        }
    }
}

fn utf8(path: &Path) -> Result<String, ControlPlaneError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or(ControlPlaneError::Invalid(
            "the Dure home path must be UTF-8",
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_hooks_records_provider_left_out_when_hooks_dir_is_blocked() {
        let _ = crate::backend_log::take_recorded();
        let temp = tempfile::tempdir().unwrap();
        let control_dir = temp.path();
        // A regular file where the hooks directory belongs stops creation
        // without needing root or chmod tricks.
        fs::write(control_dir.join(HOOKS_DIRECTORY), b"not-a-directory").unwrap();
        let mut integrations = BTreeMap::new();
        publish_hooks(
            control_dir,
            Path::new("/nonexistent/hmux"),
            &mut integrations,
        );
        assert!(integrations.is_empty());
        let events = crate::backend_log::take_recorded();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].name(), "provider_left_out");
        assert_eq!(
            events[0].field("provider"),
            Some(&serde_json::json!("scripts"))
        );
    }
}
