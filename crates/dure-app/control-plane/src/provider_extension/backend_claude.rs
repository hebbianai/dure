//! Claude's managed terminal integration on a host without a Dure app
//! (#1804). A Dure app publishes the managed integrations of every provider
//! it runs; a backend on a host where none did publishes Claude's itself,
//! when it starts. An app's publication always wins: the backend writes only
//! its own files, and creates the integration document only where there is
//! none. Each start rewrites the backend's hook, so after an update it names
//! the executables of the backend that runs now, and the backend's own
//! document, should the home have moved.

use std::{collections::BTreeMap, ffi::OsStr, fs, os::unix::fs::DirBuilderExt, path::Path};

use dure_app::{
    PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1, PROVIDER_RUNTIME_INTEGRATIONS_SCHEMA_VERSION_V1,
    ProviderIdV1, ProviderRuntimeIntegrationV1, ProviderRuntimeIntegrationsV1,
    claude_managed_hook_settings_v1, claude_native_hook_shim_v1,
};

use super::{
    ChannelProviderRuntimeIntegrationSource, ProviderRuntimeIntegrationRequirement,
    require_owner_directory,
};
use crate::{ControlPlaneError, private_record};

const SETTINGS_FILE: &str = "managed-claude-backend-settings.json";
const HOOK_FILE: &str = "managed-claude-backend-hook.sh";

/// What a backend's start did about Claude's terminal integration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BackendClaudeIntegration {
    /// The integration document lists the backend's own Claude hook, which
    /// names this backend's executables.
    Published,
    /// A Dure app published the document; the backend left it as it is.
    AppPublished,
    /// The document or its directory fails this check, so the backend left
    /// it alone; `dure doctor` names the same check.
    Unavailable(ProviderRuntimeIntegrationRequirement),
}

/// Publish Claude's managed integration for this host's channel, as the
/// backend running `control_plane` and `hmux_runtime`, unless an app has.
pub(crate) fn publish_backend_claude_integration(
    app_root: &Path,
    control_plane: &Path,
    hmux_runtime: &Path,
) -> Result<BackendClaudeIntegration, ControlPlaneError> {
    publish_at(
        &ChannelProviderRuntimeIntegrationSource::new(app_root),
        control_plane,
        hmux_runtime,
    )
}

pub(super) fn publish_at(
    source: &ChannelProviderRuntimeIntegrationSource,
    control_plane: &Path,
    hmux_runtime: &Path,
) -> Result<BackendClaudeIntegration, ControlPlaneError> {
    use BackendClaudeIntegration::{AppPublished, Published, Unavailable};
    use ProviderRuntimeIntegrationRequirement as Requirement;
    let (Some(channel), Some(control_dir)) = (&source.channel, &source.control_dir) else {
        return Ok(Unavailable(Requirement::Channel));
    };
    let utf8 = |path: &Path| {
        path.to_str()
            .map(str::to_owned)
            .ok_or(ControlPlaneError::Invalid(
                "the Dure home path must be UTF-8",
            ))
    };
    let hook = control_dir.join(HOOK_FILE);
    let settings = control_dir.join(SETTINGS_FILE);
    let claude = ProviderIdV1::new("claude").expect("static provider ID is valid");
    let own = ProviderRuntimeIntegrationV1::SettingsFile {
        path: utf8(&settings)?,
    };
    // Only the backend lists its own settings file; an app's document never
    // does. The file name decides, so a home reached by another path, or
    // moved, is still the backend's own.
    let ours = |integration: Option<&ProviderRuntimeIntegrationV1>| {
        matches!(integration, Some(ProviderRuntimeIntegrationV1::SettingsFile { path })
            if Path::new(path).file_name() == Some(OsStr::new(SETTINGS_FILE)))
    };
    let published = match source.load() {
        Ok(document) if ours(document.integration(&claude)) => Some(document),
        Ok(_) => return Ok(AppPublished),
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
    let shim = claude_native_hook_shim_v1(control_plane, hmux_runtime)
        .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
    private_record::replace_bytes(&hook, &shim, 0o700)?;
    let mut contents = serde_json::to_vec_pretty(&claude_managed_hook_settings_v1(&utf8(&hook)?))
        .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
    contents.push(b'\n');
    private_record::replace_bytes(&settings, &contents, 0o600)?;
    let document = ProviderRuntimeIntegrationsV1 {
        schema_version: PROVIDER_RUNTIME_INTEGRATIONS_SCHEMA_VERSION_V1,
        channel: channel.clone(),
        integrations: BTreeMap::from([(claude, own)]),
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
        // The backend's own document, naming its settings at another path.
        private_record::replace_bytes(&path, &contents, 0o600)?;
        return Ok(Published);
    }
    // An app that published in the meantime keeps its document.
    let created = private_record::create_bytes(&path, &contents)?;
    Ok(if created { Published } else { AppPublished })
}
