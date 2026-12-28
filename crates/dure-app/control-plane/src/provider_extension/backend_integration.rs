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
    path::{Path, PathBuf},
};

use dure_app::{
    CodexNotifyConfigErrorV1, MANAGED_HOOK_PROVIDERS_V1, PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1,
    PROVIDER_RUNTIME_INTEGRATIONS_SCHEMA_VERSION_V1, ProviderIdV1, ProviderRuntimeIntegrationV1,
    ProviderRuntimeIntegrationsV1, codex_native_launcher_v1, codex_notify_chain_v1,
    codex_user_notify_wrapper_v1, effective_codex_config_root_v1, managed_hook_integration_v1,
};

#[cfg(unix)]
use dure_app::{claude_managed_hook_settings_v1, claude_native_hook_shim_v1};

use super::{
    ChannelProviderRuntimeIntegrationSource, ProviderRuntimeIntegrationRequirement,
    require_owner_directory,
};
use crate::{
    ControlPlaneError,
    backend_log::event::{SystemCode, SystemRefusal},
    private_record,
};

const CLAUDE_SETTINGS_FILE: &str = "managed-claude-backend-settings.json";
#[cfg(unix)]
const CLAUDE_HOOK_FILE: &str = "managed-claude-backend-hook.sh";
const CODEX_LAUNCHER_FILE: &str = "managed-codex-backend-launch.sh";
const CODEX_USER_NOTIFY_PREFIX: &str = "managed-codex-backend-user-notify-";
/// Where the backend writes the integrations whose hooks are scripts. They
/// import their siblings by the app's file names, so the backend's set has a
/// directory of its own, where an app's files never are. On the stable
/// channel the channel's directory is the Dure home, so the name must not be
/// one of the home's own (`backend/` holds the backend's state).
const HOOKS_DIRECTORY: &str = "managed-backend-hooks";

/// Each provider this backend's start left out because of a file.
pub(crate) type LeftOutProviders = BTreeMap<ProviderIdV1, FileFault>;

/// The file that kept an integration from being written, and what is wrong
/// with it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FileFault {
    pub(super) file: FaultyFile,
    pub(super) problem: FileProblem,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum FaultyFile {
    /// The person's own Codex config.
    CodexConfig,
    /// One of the backend's, by its path in the channel's directory.
    Own(String),
}

impl FaultyFile {
    pub(super) fn shown(&self, home_relative: impl FnOnce(&str) -> String) -> String {
        match self {
            // A provider-default Codex never reads an inherited `CODEX_HOME`.
            Self::CodexConfig => "~/.codex/config.toml".into(),
            Self::Own(name) => home_relative(name),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FileProblem {
    Unreadable,
    Unwritable,
    Invalid,
    /// It is not a directory only this user can open.
    Unsafe,
}

impl FileProblem {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Unreadable => "unreadable",
            Self::Unwritable => "unwritable",
            Self::Invalid => "invalid",
            Self::Unsafe => "unsafe",
        }
    }
}

/// An integration that was not written: because of which file, when it was
/// one, and the system's code for it.
#[derive(Debug, Default)]
pub(crate) struct NotWritten {
    fault: Option<FileFault>,
    errno: Option<SystemCode>,
}

impl NotWritten {
    fn because(file: FaultyFile, problem: FileProblem, errno: Option<SystemCode>) -> Self {
        Self {
            fault: Some(FileFault { file, problem }),
            errno,
        }
    }

    fn unwritable(name: &str, error: &impl SystemRefusal) -> Self {
        Self::because(
            FaultyFile::Own(name.into()),
            FileProblem::Unwritable,
            error.system_code(),
        )
    }
}

impl SystemRefusal for NotWritten {
    fn system_code(&self) -> Option<SystemCode> {
        self.errno
    }
}

impl From<ControlPlaneError> for NotWritten {
    fn from(error: ControlPlaneError) -> Self {
        Self {
            fault: None,
            errno: error.system_code(),
        }
    }
}

/// Whether `document` is a backend's. Only a backend lists its own Claude
/// settings file; an app's document never does. The file name decides, so a
/// home reached by another path, or moved, is still the backend's own.
pub(super) fn is_backends(document: &ProviderRuntimeIntegrationsV1) -> bool {
    let claude = ProviderIdV1::new("claude").expect("static provider ID is valid");
    matches!(document.integration(&claude), Some(ProviderRuntimeIntegrationV1::SettingsFile { path })
        if Path::new(path).file_name() == Some(OsStr::new(CLAUDE_SETTINGS_FILE)))
}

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
/// `left_out` receives each provider a file kept from being published.
pub(crate) fn publish_backend_integrations(
    app_root: &Path,
    control_plane: &Path,
    hmux_runtime: &Path,
    left_out: &mut LeftOutProviders,
) -> Result<BackendIntegration, NotWritten> {
    publish_at(
        &ChannelProviderRuntimeIntegrationSource::new(app_root),
        control_plane,
        hmux_runtime,
        codex_config_root(),
        left_out,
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
        std::env::var_os(crate::person_home::VARIABLE).map(PathBuf::from),
    )
}

pub(super) fn publish_at(
    source: &ChannelProviderRuntimeIntegrationSource,
    control_plane: &Path,
    hmux_runtime: &Path,
    codex_config_root: Result<PathBuf, String>,
    left_out: &mut LeftOutProviders,
) -> Result<BackendIntegration, NotWritten> {
    let published = publish_document(
        source,
        control_plane,
        hmux_runtime,
        codex_config_root,
        left_out,
    );
    // Without Claude's files or the document, no provider is published.
    if let Err(NotWritten {
        fault: Some(fault), ..
    }) = &published
    {
        for provider in ["claude", "codex"]
            .into_iter()
            .chain(MANAGED_HOOK_PROVIDERS_V1)
        {
            left_out.insert(
                ProviderIdV1::new(provider).expect("static provider ID is valid"),
                fault.clone(),
            );
        }
    }
    published
}

fn publish_document(
    source: &ChannelProviderRuntimeIntegrationSource,
    control_plane: &Path,
    hmux_runtime: &Path,
    codex_config_root: Result<PathBuf, String>,
    left_out: &mut LeftOutProviders,
) -> Result<BackendIntegration, NotWritten> {
    use BackendIntegration::{AppPublished, Published, Unavailable};
    use ProviderRuntimeIntegrationRequirement as Requirement;
    let (Some(channel), Some(control_dir)) = (&source.channel, &source.control_dir) else {
        return Ok(Unavailable(Requirement::Channel));
    };
    let published = match source.load() {
        Ok(document) if is_backends(&document) => Some(document),
        Ok(_) => {
            if control_dir
                .join(CLAUDE_SETTINGS_FILE)
                .try_exists()
                .map_err(ControlPlaneError::from)?
            {
                write_files(
                    control_dir,
                    control_plane,
                    hmux_runtime,
                    codex_config_root,
                    left_out,
                )?;
            }
            return Ok(AppPublished);
        }
        Err(Requirement::DocumentMissing) => None,
        Err(requirement) => return Ok(Unavailable(requirement)),
    };
    if published.is_none() {
        // A channel no app ran for has no directory yet.
        dure_private_files::create_private_folders(control_dir).map_err(|error| {
            NotWritten::unwritable(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1, &error)
        })?;
        if require_owner_directory(control_dir).is_err() {
            return Ok(Unavailable(Requirement::Directory));
        }
    }
    let document = ProviderRuntimeIntegrationsV1 {
        schema_version: PROVIDER_RUNTIME_INTEGRATIONS_SCHEMA_VERSION_V1,
        channel: channel.clone(),
        integrations: write_files(
            control_dir,
            control_plane,
            hmux_runtime,
            codex_config_root,
            left_out,
        )?,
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
    if published.is_some() {
        // The backend's own document, from an earlier start or another path,
        // unless an app published its own while the files above were written.
        if source.load().is_ok_and(|current| !is_backends(&current)) {
            return Ok(AppPublished);
        }
        replace(
            control_dir,
            PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1,
            &contents,
            0o600,
        )?;
        return Ok(Published);
    }
    // An app that published in the meantime keeps its document.
    let created = private_record::create_bytes(
        &control_dir.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1),
        &contents,
    )
    .map_err(|error| NotWritten::unwritable(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1, &error))?;
    Ok(if created { Published } else { AppPublished })
}

/// Write the backend's own file `name`, a path in `control_dir`.
fn replace(control_dir: &Path, name: &str, contents: &[u8], mode: u32) -> Result<(), NotWritten> {
    private_record::replace_bytes(&control_dir.join(name), contents, mode)
        .map_err(|error| NotWritten::unwritable(name, &error))
}

/// Write the backend's own files, all naming this backend's executables, and
/// return the integration each provider has in them.
fn write_files(
    control_dir: &Path,
    control_plane: &Path,
    hmux_runtime: &Path,
    codex_config_root: Result<PathBuf, String>,
    left_out: &mut LeftOutProviders,
) -> Result<BTreeMap<ProviderIdV1, ProviderRuntimeIntegrationV1>, NotWritten> {
    let settings = control_dir.join(CLAUDE_SETTINGS_FILE);
    #[cfg(unix)]
    let document = {
        let hook = control_dir.join(CLAUDE_HOOK_FILE);
        let shim = claude_native_hook_shim_v1(control_plane, hmux_runtime)
            .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
        replace(control_dir, CLAUDE_HOOK_FILE, &shim, 0o700)?;
        claude_managed_hook_settings_v1(&utf8(&hook)?)
    };
    #[cfg(windows)]
    let document = dure_app::claude_program_hook_settings_v1(control_plane, hmux_runtime)
        .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
    let mut contents = serde_json::to_vec_pretty(&document)
        .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
    contents.push(b'\n');
    replace(control_dir, CLAUDE_SETTINGS_FILE, &contents, 0o600)?;
    let mut integrations = BTreeMap::from([(
        ProviderIdV1::new("claude").expect("static provider ID is valid"),
        ProviderRuntimeIntegrationV1::SettingsFile {
            path: utf8(&settings)?,
        },
    )]);
    // The launchers of the others are scripts, which Windows doesn't run.
    if cfg!(windows) {
        return Ok(integrations);
    }
    // Codex's config is the person's own; one the backend cannot read leaves
    // Codex out, and Claude's integration still stands.
    match publish_codex(control_dir, control_plane, hmux_runtime, codex_config_root) {
        Ok(path) => {
            integrations.insert(
                ProviderIdV1::new("codex").expect("static provider ID is valid"),
                ProviderRuntimeIntegrationV1::CommandWrapper { path },
            );
        }
        Err(why) => leave_out("codex", why, left_out),
    }
    publish_hooks(control_dir, hmux_runtime, &mut integrations, left_out);
    Ok(integrations)
}

/// Record why `provider` is left out: its code in the backend's log, and the
/// file for the launches it refuses.
fn leave_out(provider: &str, why: NotWritten, left_out: &mut LeftOutProviders) {
    use crate::backend_log::event::{LeftOut, provider_left_out};
    crate::backend_log::record_once_open(provider_left_out(LeftOut::named(provider), why.errno));
    if let Some(fault) = why.fault {
        left_out.insert(
            ProviderIdV1::new(provider).expect("static provider ID is valid"),
            fault,
        );
    }
}

/// Write Codex's launcher, and the wrapper of the person's own `notify`
/// chain when there is one, and return the launcher's path.
fn publish_codex(
    control_dir: &Path,
    control_plane: &Path,
    hmux_runtime: &Path,
    config_root: Result<PathBuf, String>,
) -> Result<String, NotWritten> {
    let config_root = config_root.map_err(|_| NotWritten::default())?;
    let chain = codex_notify_chain_v1(&config_root).map_err(|error| {
        let (problem, errno) = match error {
            CodexNotifyConfigErrorV1::Unreadable(_, error) => {
                (FileProblem::Unreadable, error.system_code())
            }
            CodexNotifyConfigErrorV1::Invalid(_) => (FileProblem::Invalid, None),
        };
        NotWritten::because(FaultyFile::CodexConfig, problem, errno)
    })?;
    let notify = if chain.is_empty() {
        None
    } else {
        let (digest, contents) = codex_user_notify_wrapper_v1(&chain);
        let name = format!("{CODEX_USER_NOTIFY_PREFIX}{digest}.sh");
        replace(control_dir, &name, &contents, 0o700)?;
        Some(control_dir.join(name))
    };
    let contents = codex_native_launcher_v1(control_plane, hmux_runtime, notify.as_deref())
        .map_err(|_| NotWritten::default())?;
    replace(control_dir, CODEX_LAUNCHER_FILE, &contents, 0o700)?;
    Ok(utf8(&control_dir.join(CODEX_LAUNCHER_FILE))?)
}

/// Write the integrations of the providers whose hooks are scripts into the
/// backend's hooks directory, and list each one written. One that cannot be
/// written is left out; the others still stand.
fn publish_hooks(
    control_dir: &Path,
    hmux_runtime: &Path,
    integrations: &mut BTreeMap<ProviderIdV1, ProviderRuntimeIntegrationV1>,
    left_out: &mut LeftOutProviders,
) {
    use crate::backend_log::event::{LeftOut, provider_left_out};
    let directory = control_dir.join(HOOKS_DIRECTORY);
    let created = match dure_private_files::create_private_directory(&directory) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
            Err(NotWritten::unwritable(HOOKS_DIRECTORY, &error))
        }
        // It must be a directory only this user can open.
        _ => require_owner_directory(&directory).map_err(|_| {
            NotWritten::because(
                FaultyFile::Own(HOOKS_DIRECTORY.into()),
                FileProblem::Unsafe,
                None,
            )
        }),
    };
    if let Err(NotWritten { fault, errno }) = created {
        crate::backend_log::record_once_open(provider_left_out(LeftOut::Scripts, errno));
        for provider in MANAGED_HOOK_PROVIDERS_V1 {
            left_out.extend(fault.clone().map(|fault| {
                let provider = ProviderIdV1::new(provider).expect("static provider ID is valid");
                (provider, fault)
            }));
        }
        return;
    }
    for provider in MANAGED_HOOK_PROVIDERS_V1 {
        let written = managed_hook_integration_v1(provider, &directory, hmux_runtime)
            .ok()
            .flatten()
            .ok_or_else(NotWritten::default)
            .and_then(|rendered| {
                for file in &rendered.files {
                    let name = format!("{HOOKS_DIRECTORY}/{}", file.name);
                    replace(control_dir, &name, &file.contents, file.mode)?;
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
            Err(why) => leave_out(provider, why, left_out),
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
        std::fs::write(control_dir.join(HOOKS_DIRECTORY), b"not-a-directory").unwrap();
        let mut integrations = BTreeMap::new();
        publish_hooks(
            control_dir,
            Path::new("/nonexistent/hmux"),
            &mut integrations,
            &mut LeftOutProviders::new(),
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
