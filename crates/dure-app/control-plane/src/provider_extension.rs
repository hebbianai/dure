use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use dure_app::{
    AgentInteractionProfileV1, AgentProviderContractV1, AgentProviderImplementation,
    AgentProviderLaunchPlanV1, AgentProviderPreflightPlanV1, AgentProviderPromptTargetV1,
    AgentProviderRegistry, AgentProviderStructuredSessionPlanV1,
    AgentProviderStructuredSessionRequestV1, AgentSpawnEffortSelectionV1,
    AgentSpawnModelSelectionV1, ApiVersionRangeV1, CapabilityDeclarationV1, CapabilityIdV1,
    EXTENSION_DESCRIPTOR_SCHEMA_VERSION, ExtensionContractV1, ExtensionDescriptorV1,
    ExtensionFailureCodeV1, ExtensionIdV1, ExtensionImplementation, ExtensionProbeContextV1,
    ExtensionProbeOutcomeV1, HostCompatibilityV1, PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1,
    ProviderIdV1, ProviderPermissionModeV1, ProviderRuntimeIntegrationV1,
    ProviderRuntimeIntegrationsV1, RegistrationOutcomeV1, is_app_channel_name_v1,
};
use dure_provider_adapter::{
    NativeProviderConversationReference, NativeProviderLaunch, apply_provider_runtime_integration,
    native_provider_launch_plan, native_provider_preflight_plan, reviewed_native_provider_ids,
};
#[cfg(test)]
use std::fs;

const BUNDLED_PROBE_TIMEOUT: Duration = Duration::from_millis(50);
const PROVIDER_INTEGRATION_MAX_BYTES: u64 = 64 * 1024;
const APP_CHANNEL_ENV: &str = "DURE_APP_CHANNEL";
pub(crate) const STABLE_CHANNEL: &str = "stable";

pub(crate) mod backend_integration;
pub(crate) mod launch;

pub(crate) use backend_integration::*;

pub(crate) trait ProviderRuntimeIntegrationSource: Send + Sync {
    fn app_channel(&self) -> Option<&str> {
        None
    }

    fn integration(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<ProviderRuntimeIntegrationV1, ExtensionFailureCodeV1>;

    /// The requirement a refused integration did not meet, when this source
    /// can name it. The refusal code itself stays
    /// `provider_runtime_integration_unavailable`.
    fn refusal(&self, _provider_id: &ProviderIdV1) -> Option<ProviderRuntimeIntegrationRefusal> {
        None
    }
}

/// Which providers can start a Chat on this host. A launch plan asks when it
/// is made, so a provider installed while the backend runs needs no restart.
pub(crate) trait StructuredSessionSource: Send + Sync {
    fn supports_new_sessions(&self, provider_id: &ProviderIdV1) -> bool;
}

#[cfg(any(test, feature = "test-support"))]
impl StructuredSessionSource for std::collections::BTreeSet<ProviderIdV1> {
    fn supports_new_sessions(&self, provider_id: &ProviderIdV1) -> bool {
        self.contains(provider_id)
    }
}

/// The managed-integration requirement a native launch did not meet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProviderRuntimeIntegrationRequirement {
    /// `DURE_APP_CHANNEL` does not name a valid channel.
    Channel,
    /// The channel directory is not an owner-only directory.
    Directory,
    /// Neither a Dure app nor the backend published the integration
    /// document for this channel.
    DocumentMissing,
    /// The document is not an owner-only regular file within the size limit.
    DocumentUnsafe,
    /// The document does not parse or validate.
    DocumentInvalid,
    /// The document was published for another channel.
    DocumentChannel,
    /// The document does not list this provider.
    Provider,
    /// A file the provider's entry references is missing, unsafe or outside
    /// the channel directory.
    Reference,
}

impl ProviderRuntimeIntegrationRequirement {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Channel => "integration_channel_invalid",
            Self::Directory => "integration_directory_unsafe",
            Self::DocumentMissing => "integration_document_missing",
            Self::DocumentUnsafe => "integration_document_unsafe",
            Self::DocumentInvalid => "integration_document_invalid",
            Self::DocumentChannel => "integration_channel_mismatch",
            Self::Provider => "integration_provider_unpublished",
            Self::Reference => "integration_reference_unavailable",
        }
    }
}

/// What a refused native launch can tell its caller about the managed
/// integration: the unmet requirement, the document's path relative to the
/// Dure home and, when this backend left the provider out, the file that made
/// it do so. Absolute host paths stay on the host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ProviderRuntimeIntegrationRefusal {
    pub(crate) requirement: ProviderRuntimeIntegrationRequirement,
    pub(crate) document: String,
    pub(crate) fault: Option<IntegrationFaultV1>,
}

/// The file that keeps a provider's integration unpublished, named from the
/// Dure home or as `~/.codex/config.toml`, and what is wrong with it.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct IntegrationFaultV1 {
    pub(crate) file: String,
    pub(crate) problem: &'static str,
}

pub(crate) struct ChannelProviderRuntimeIntegrationSource {
    channel: Option<String>,
    control_dir: Option<PathBuf>,
    /// The providers this backend left out when it started.
    pub(crate) left_out: LeftOutProviders,
}

pub(crate) fn app_channel() -> Option<String> {
    let configured = std::env::var_os(APP_CHANNEL_ENV);
    match configured {
        None => Some(STABLE_CHANNEL.into()),
        Some(value) => value
            .to_str()
            .filter(|value| is_app_channel_name_v1(value))
            .map(str::to_owned),
    }
}

impl ChannelProviderRuntimeIntegrationSource {
    fn new(app_root: &Path) -> Self {
        let channel = app_channel();
        let control_dir = channel.as_ref().map(|channel| {
            if channel == STABLE_CHANNEL {
                app_root.to_path_buf()
            } else {
                app_root.join("channels").join(channel)
            }
        });
        Self {
            channel,
            control_dir,
            left_out: LeftOutProviders::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn at(channel: &str, control_dir: PathBuf) -> Self {
        Self {
            channel: Some(channel.into()),
            control_dir: Some(control_dir),
            left_out: LeftOutProviders::new(),
        }
    }

    /// The path of `name` in the channel's directory, relative to the Dure
    /// home.
    fn home_relative(&self, name: &str) -> String {
        match self.channel.as_deref() {
            Some(channel) if channel != STABLE_CHANNEL => format!("channels/{channel}/{name}"),
            _ => name.into(),
        }
    }

    /// Why this backend's start left `provider_id` out, when that is why its
    /// launch is refused: not when an app's document is the one in force.
    fn fault(
        &self,
        provider_id: &ProviderIdV1,
        requirement: ProviderRuntimeIntegrationRequirement,
    ) -> Option<IntegrationFaultV1> {
        use ProviderRuntimeIntegrationRequirement as Requirement;
        let backends = match requirement {
            Requirement::DocumentMissing => true,
            Requirement::Provider | Requirement::Reference => self
                .load()
                .is_ok_and(|document| backend_integration::is_backends(&document)),
            _ => false,
        };
        let fault = self.left_out.get(provider_id).filter(|_| backends)?;
        Some(IntegrationFaultV1 {
            file: fault.file.shown(|name| self.home_relative(name)),
            problem: fault.problem.as_str(),
        })
    }

    pub(crate) fn document_path(&self) -> Option<PathBuf> {
        self.control_dir
            .as_ref()
            .map(|control_dir| control_dir.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1))
    }

    /// The provider's published integration, or the first requirement a
    /// native launch of it does not meet on this host.
    pub(crate) fn inspect(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<ProviderRuntimeIntegrationV1, ProviderRuntimeIntegrationRequirement> {
        let integration = self
            .load()?
            .integration(provider_id)
            .cloned()
            .ok_or(ProviderRuntimeIntegrationRequirement::Provider)?;
        self.validate_references(&integration)?;
        Ok(integration)
    }

    fn load(&self) -> Result<ProviderRuntimeIntegrationsV1, ProviderRuntimeIntegrationRequirement> {
        use ProviderRuntimeIntegrationRequirement as Requirement;
        let channel = self.channel.as_ref().ok_or(Requirement::Channel)?;
        let control_dir = self.control_dir.as_ref().ok_or(Requirement::Channel)?;
        require_owner_directory(control_dir).map_err(|failure| match failure {
            // A channel the app never ran for has no directory and no document.
            OwnerEntryFailure::Missing => Requirement::DocumentMissing,
            OwnerEntryFailure::Unsafe => Requirement::Directory,
        })?;
        let path = control_dir.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1);
        let entry = require_owner_file(&path, false).map_err(|failure| match failure {
            OwnerEntryFailure::Missing => Requirement::DocumentMissing,
            OwnerEntryFailure::Unsafe => Requirement::DocumentUnsafe,
        })?;
        if entry.metadata().len() > PROVIDER_INTEGRATION_MAX_BYTES {
            return Err(Requirement::DocumentUnsafe);
        }
        let read =
            crate::private_record::read_checked(&path, &entry, PROVIDER_INTEGRATION_MAX_BYTES);
        let source = read.map_err(|_| Requirement::DocumentUnsafe)?;
        let document: ProviderRuntimeIntegrationsV1 =
            serde_json::from_slice(&source).map_err(|_| Requirement::DocumentInvalid)?;
        document
            .validate()
            .map_err(|_| Requirement::DocumentInvalid)?;
        if document.channel != *channel {
            return Err(Requirement::DocumentChannel);
        }
        Ok(document)
    }

    fn validate_references(
        &self,
        integration: &ProviderRuntimeIntegrationV1,
    ) -> Result<(), ProviderRuntimeIntegrationRequirement> {
        let unavailable = ProviderRuntimeIntegrationRequirement::Reference;
        let control_dir = self.control_dir.as_ref().ok_or(unavailable)?;
        let canonical_control = dunce::canonicalize(control_dir).map_err(|_| unavailable)?;
        let paths: Vec<(&str, bool)> = match integration {
            ProviderRuntimeIntegrationV1::NotificationCommand { command } => {
                command.iter().map(|path| (path.as_str(), true)).collect()
            }
            ProviderRuntimeIntegrationV1::SettingsFile { path } => {
                vec![(path.as_str(), false)]
            }
            ProviderRuntimeIntegrationV1::CommandWrapper { path } => {
                vec![(path.as_str(), true)]
            }
        };
        for (path, executable) in paths {
            let path = Path::new(path);
            require_owner_file(path, executable).map_err(|_| unavailable)?;
            let canonical = dunce::canonicalize(path).map_err(|_| unavailable)?;
            if !canonical.starts_with(&canonical_control) {
                return Err(unavailable);
            }
        }
        Ok(())
    }
}

impl ProviderRuntimeIntegrationSource for ChannelProviderRuntimeIntegrationSource {
    fn app_channel(&self) -> Option<&str> {
        self.channel.as_deref()
    }

    fn integration(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<ProviderRuntimeIntegrationV1, ExtensionFailureCodeV1> {
        self.inspect(provider_id)
            .map_err(|_| integration_unavailable())
    }

    fn refusal(&self, provider_id: &ProviderIdV1) -> Option<ProviderRuntimeIntegrationRefusal> {
        let requirement = self.inspect(provider_id).err()?;
        Some(ProviderRuntimeIntegrationRefusal {
            requirement,
            document: self.home_relative(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1),
            fault: self.fault(provider_id, requirement),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OwnerEntryFailure {
    Missing,
    Unsafe,
}

fn owner_entry_metadata(path: &Path) -> Result<dure_private_files::Entry, OwnerEntryFailure> {
    dure_private_files::Entry::kept_at(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            OwnerEntryFailure::Missing
        } else {
            OwnerEntryFailure::Unsafe
        }
    })
}

fn require_owner_directory(path: &Path) -> Result<(), OwnerEntryFailure> {
    let entry = owner_entry_metadata(path)?;
    if entry.is_link() || !entry.metadata().is_dir() || !entry.owner_only() {
        return Err(OwnerEntryFailure::Unsafe);
    }
    Ok(())
}

fn require_owner_file(
    path: &Path,
    executable: bool,
) -> Result<dure_private_files::Entry, OwnerEntryFailure> {
    let entry = owner_entry_metadata(path)?;
    if !crate::private_record::private_file(&entry) {
        return Err(OwnerEntryFailure::Unsafe);
    }
    if executable {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if entry.metadata().permissions().mode() & 0o100 == 0 {
                return Err(OwnerEntryFailure::Unsafe);
            }
        }
        // A private shell script alone is no Windows executable.
        #[cfg(windows)]
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(OwnerEntryFailure::Unsafe);
        }
    }
    Ok(entry)
}

/// The refusal of a native launch on a host where nobody published the
/// provider's managed integration for this channel: a Dure app publishes
/// every provider's, and so does a backend where no app did.
pub(crate) const PROVIDER_RUNTIME_INTEGRATION_UNAVAILABLE: &str =
    "provider_runtime_integration_unavailable";

pub(crate) fn integration_unavailable() -> ExtensionFailureCodeV1 {
    ExtensionFailureCodeV1::new(PROVIDER_RUNTIME_INTEGRATION_UNAVAILABLE)
        .expect("static failure code is valid")
}

/// The plans every bundled provider answers for. Whether a Chat can start
/// now is the structured session plan's own answer.
fn agent_provider_capabilities() -> Vec<CapabilityIdV1> {
    [
        "agent.preflight-plan",
        "agent.launch-plan",
        "agent.prompt-delivery-plan",
        "agent.structured-session-plan",
    ]
    .map(|capability| CapabilityIdV1::new(capability).expect("static capability ID is valid"))
    .into()
}

pub(crate) struct BundledAgentProvider {
    descriptor: ExtensionDescriptorV1,
    plans: BTreeMap<ProviderIdV1, AgentProviderPreflightPlanV1>,
    integrations: Arc<dyn ProviderRuntimeIntegrationSource>,
    structured_sessions: Arc<dyn StructuredSessionSource>,
}

impl BundledAgentProvider {
    pub(crate) fn new(
        extension_id: &str,
        display_name: &str,
        provider_id: &str,
        executable: &str,
        integrations: Arc<dyn ProviderRuntimeIntegrationSource>,
        structured_sessions: Arc<dyn StructuredSessionSource>,
    ) -> Self {
        let provider_id = ProviderIdV1::new(provider_id).expect("static provider ID is valid");
        Self {
            descriptor: ExtensionDescriptorV1 {
                schema_version: EXTENSION_DESCRIPTOR_SCHEMA_VERSION,
                id: ExtensionIdV1::new(extension_id).expect("static extension ID is valid"),
                display_name: display_name.into(),
                api: ApiVersionRangeV1::current_and_previous(),
                capabilities: CapabilityDeclarationV1 {
                    provided: agent_provider_capabilities(),
                    required: Vec::new(),
                    optional: Vec::new(),
                },
                permissions: Vec::new(),
                extension: ExtensionContractV1::AgentProvider(AgentProviderContractV1 {
                    provider_ids: vec![provider_id.clone()],
                }),
            },
            plans: BTreeMap::from([(
                provider_id,
                AgentProviderPreflightPlanV1 {
                    executable: executable.into(),
                },
            )]),
            integrations,
            structured_sessions,
        }
    }
}

impl ExtensionImplementation for BundledAgentProvider {
    fn descriptor(&self) -> &ExtensionDescriptorV1 {
        &self.descriptor
    }

    fn probe(&self, _context: ExtensionProbeContextV1) -> ExtensionProbeOutcomeV1 {
        ExtensionProbeOutcomeV1::Available
    }
}

pub(crate) struct NativeAgentProviders {
    structured_sessions: Arc<dyn StructuredSessionSource>,
    pub(crate) descriptor: ExtensionDescriptorV1,
    integrations: Arc<dyn ProviderRuntimeIntegrationSource>,
}

impl NativeAgentProviders {
    pub(crate) fn new(
        structured_sessions: Arc<dyn StructuredSessionSource>,
        integrations: Arc<dyn ProviderRuntimeIntegrationSource>,
    ) -> Self {
        let provider_ids = reviewed_native_provider_ids()
            .filter(|provider_id| !matches!(*provider_id, "codex" | "claude"))
            .map(|provider_id| ProviderIdV1::new(provider_id).expect("static provider ID is valid"))
            .collect();
        Self {
            structured_sessions,
            integrations,
            descriptor: ExtensionDescriptorV1 {
                schema_version: EXTENSION_DESCRIPTOR_SCHEMA_VERSION,
                id: ExtensionIdV1::new("dure.bundled.native-providers")
                    .expect("static extension ID is valid"),
                display_name: "Dure bundled native providers".into(),
                api: ApiVersionRangeV1::current_and_previous(),
                capabilities: CapabilityDeclarationV1 {
                    provided: agent_provider_capabilities(),
                    required: Vec::new(),
                    optional: Vec::new(),
                },
                permissions: Vec::new(),
                extension: ExtensionContractV1::AgentProvider(AgentProviderContractV1 {
                    provider_ids,
                }),
            },
        }
    }
}

impl ExtensionImplementation for NativeAgentProviders {
    fn descriptor(&self) -> &ExtensionDescriptorV1 {
        &self.descriptor
    }

    fn probe(&self, _context: ExtensionProbeContextV1) -> ExtensionProbeOutcomeV1 {
        ExtensionProbeOutcomeV1::Available
    }
}

pub(crate) fn register_provider<T>(registry: &mut AgentProviderRegistry, implementation: T)
where
    T: AgentProviderImplementation + 'static,
{
    let extension_id = implementation.descriptor().id.clone();
    let outcome = registry.register(
        Arc::new(implementation),
        &HostCompatibilityV1::current(Vec::new(), Vec::new(), Vec::new()),
        BUNDLED_PROBE_TIMEOUT,
    );
    assert!(
        matches!(outcome, Ok(RegistrationOutcomeV1::Registered(_))),
        "bundled agent provider {extension_id:?} registration failed: {outcome:?}"
    );
}

pub(crate) fn provider_registry(
    integrations: Arc<dyn ProviderRuntimeIntegrationSource>,
    structured_sessions: Arc<dyn StructuredSessionSource>,
) -> AgentProviderRegistry {
    let mut registry = AgentProviderRegistry::default();
    register_provider(
        &mut registry,
        BundledAgentProvider::new(
            "dure.bundled.codex",
            "Dure bundled Codex provider",
            "codex",
            "codex",
            Arc::clone(&integrations),
            Arc::clone(&structured_sessions),
        ),
    );
    register_provider(
        &mut registry,
        BundledAgentProvider::new(
            "dure.bundled.claude",
            "Dure bundled Claude provider",
            "claude",
            "claude",
            Arc::clone(&integrations),
            Arc::clone(&structured_sessions),
        ),
    );
    register_provider(
        &mut registry,
        NativeAgentProviders::new(structured_sessions, integrations),
    );
    registry
}

pub(crate) fn local_agent_provider_registry(
    app_root: &Path,
    structured_sessions: Arc<dyn StructuredSessionSource>,
) -> AgentProviderRegistry {
    provider_registry(
        local_provider_runtime_integrations(app_root, LeftOutProviders::new()),
        structured_sessions,
    )
}

/// The managed integrations this host's native launches read, for naming a
/// refused requirement, and the file that made this backend's start leave a
/// provider out. Reads the same channel and document as the registry.
pub(crate) fn local_provider_runtime_integrations(
    app_root: &Path,
    left_out: LeftOutProviders,
) -> Arc<dyn ProviderRuntimeIntegrationSource> {
    Arc::new(ChannelProviderRuntimeIntegrationSource {
        left_out,
        ..ChannelProviderRuntimeIntegrationSource::new(app_root)
    })
}

/// `dure doctor`'s view of the managed integration document: the same checks
/// a native launch of each provider runs on this host.
pub fn provider_runtime_integration_status(
    app_root: &Path,
    provider_ids: &[String],
) -> serde_json::Value {
    integration_status(
        &ChannelProviderRuntimeIntegrationSource::new(app_root),
        provider_ids,
    )
}

pub(crate) fn integration_status(
    source: &ChannelProviderRuntimeIntegrationSource,
    provider_ids: &[String],
) -> serde_json::Value {
    let providers: Vec<_> = provider_ids
        .iter()
        .map(|provider_id| {
            let requirement = match ProviderIdV1::new(provider_id.clone()) {
                Ok(provider_id) => source.inspect(&provider_id).err(),
                Err(_) => Some(ProviderRuntimeIntegrationRequirement::Provider),
            };
            serde_json::json!({
                "providerId": provider_id,
                "status": if requirement.is_none() { "current" } else { "unavailable" },
                "requirement": requirement.map(ProviderRuntimeIntegrationRequirement::as_str),
            })
        })
        .collect();
    serde_json::json!({
        "schemaVersion": 1,
        "kind": "dure.provider_runtime_integration_status",
        "channel": source.channel,
        "document": source.document_path(),
        "providers": providers,
    })
}

#[cfg(test)]
pub(crate) fn test_provider_runtime_integrations(
    channel: &str,
    control_dir: PathBuf,
) -> Arc<dyn ProviderRuntimeIntegrationSource> {
    Arc::new(ChannelProviderRuntimeIntegrationSource::at(
        channel,
        control_dir,
    ))
}

/// The stable integrations of a backend that started in `home` with a Codex
/// config it can't use.
#[cfg(test)]
pub(crate) fn test_left_out_integrations(
    home: PathBuf,
    codex_home: PathBuf,
) -> Arc<dyn ProviderRuntimeIntegrationSource> {
    dure_private_files::create_private_directory(&home).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("config.toml"), "notify = \"one string\"\n").unwrap();
    let mut source = ChannelProviderRuntimeIntegrationSource::at(STABLE_CHANNEL, home);
    let mut left_out = LeftOutProviders::new();
    backend_integration::publish_at(
        &source,
        Path::new("/fixture/dure-control-plane"),
        Path::new("/fixture/hmux-runtime"),
        Ok(codex_home),
        &mut left_out,
    )
    .unwrap();
    source.left_out = left_out;
    Arc::new(source)
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Clone)]
pub(crate) struct StaticProviderRuntimeIntegrationSource {
    pub(crate) integrations: BTreeMap<ProviderIdV1, ProviderRuntimeIntegrationV1>,
}

#[cfg(any(test, feature = "test-support"))]
impl ProviderRuntimeIntegrationSource for StaticProviderRuntimeIntegrationSource {
    fn integration(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<ProviderRuntimeIntegrationV1, ExtensionFailureCodeV1> {
        self.integrations
            .get(provider_id)
            .cloned()
            .ok_or_else(integration_unavailable)
    }
}

/// What an app publishes for Codex: `elsewhere`, and on Windows its driver.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn test_codex_integration(
    elsewhere: ProviderRuntimeIntegrationV1,
) -> ProviderRuntimeIntegrationV1 {
    if !cfg!(windows) {
        return elsewhere;
    }
    ProviderRuntimeIntegrationV1::SettingsFile {
        path: r"C:\fixture\managed-codex-driver.json".into(),
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn test_integration_source() -> Arc<dyn ProviderRuntimeIntegrationSource> {
    Arc::new(StaticProviderRuntimeIntegrationSource {
        integrations: BTreeMap::from([
            (
                ProviderIdV1::new("codex").unwrap(),
                test_codex_integration(ProviderRuntimeIntegrationV1::NotificationCommand {
                    command: vec!["/fixture/managed-codex-notify.sh".into()],
                }),
            ),
            (
                ProviderIdV1::new("claude").unwrap(),
                ProviderRuntimeIntegrationV1::SettingsFile {
                    path: "/fixture/managed-claude-settings.json".into(),
                },
            ),
            (
                ProviderIdV1::new("pi").unwrap(),
                ProviderRuntimeIntegrationV1::CommandWrapper {
                    path: "/fixture/managed-pi-launch.sh".into(),
                },
            ),
            (
                ProviderIdV1::new("gemini").unwrap(),
                ProviderRuntimeIntegrationV1::CommandWrapper {
                    path: "/fixture/managed-gemini-launch.sh".into(),
                },
            ),
            (
                ProviderIdV1::new("qwen-code").unwrap(),
                ProviderRuntimeIntegrationV1::CommandWrapper {
                    path: "/fixture/managed-qwen-launch.sh".into(),
                },
            ),
            (
                ProviderIdV1::new("openclaude").unwrap(),
                ProviderRuntimeIntegrationV1::CommandWrapper {
                    path: "/fixture/managed-openclaude-launch.sh".into(),
                },
            ),
            // Only its launcher moves a launch onto a Dure account.
            (
                ProviderIdV1::new("antigravity").unwrap(),
                ProviderRuntimeIntegrationV1::CommandWrapper {
                    path: "/fixture/managed-antigravity-launch.sh".into(),
                },
            ),
        ]),
    })
}

/// A host whose Chat runtimes serve exactly `providers`.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn test_structured_sessions<'a>(
    providers: impl IntoIterator<Item = &'a str>,
) -> Arc<dyn StructuredSessionSource> {
    Arc::new(
        providers
            .into_iter()
            .map(|provider| ProviderIdV1::new(provider).unwrap())
            .collect::<std::collections::BTreeSet<_>>(),
    )
}

#[cfg(test)]
pub(crate) fn test_local_agent_provider_registry() -> AgentProviderRegistry {
    test_local_agent_provider_registry_with_chat(&["claude"])
}

/// The local providers, with new Chat sessions on `chat` alone.
#[cfg(test)]
pub(crate) fn test_local_agent_provider_registry_with_chat(chat: &[&str]) -> AgentProviderRegistry {
    provider_registry(
        test_integration_source(),
        test_structured_sessions(chat.iter().copied()),
    )
}

#[cfg(test)]
pub(crate) fn test_codex_provider_arguments(
    permission_mode: ProviderPermissionModeV1,
) -> Vec<String> {
    test_local_agent_provider_registry()
        .launch_plan(
            &ProviderIdV1::new("codex").unwrap(),
            &permission_mode,
            None,
            None,
            None,
        )
        .unwrap()
        .unwrap()
        .arguments
}

/// A host where no Dure app has published provider integrations, as on a
/// headless backend. Codex keeps its structured runtime.
#[cfg(test)]
pub(crate) fn test_unintegrated_provider_registry() -> AgentProviderRegistry {
    provider_registry(
        Arc::new(StaticProviderRuntimeIntegrationSource {
            integrations: BTreeMap::new(),
        }),
        test_structured_sessions(["codex"]),
    )
}

#[cfg(test)]
pub(crate) fn test_codex_structured_agent_provider_registry() -> AgentProviderRegistry {
    provider_registry(
        test_integration_source(),
        test_structured_sessions(["codex"]),
    )
}

/// An installed app binds its launch channel around the provider integration.
#[cfg(test)]
pub(crate) fn test_installed_provider_registry(
    provider: &str,
    executable: &str,
    integration: ProviderRuntimeIntegrationV1,
) -> AgentProviderRegistry {
    test_integrated_provider_registry(provider, executable, integration, Some(STABLE_CHANNEL))
}

/// One bundled provider with this integration, bound to `channel` if any.
#[cfg(test)]
pub(crate) fn test_integrated_provider_registry(
    provider: &str,
    executable: &str,
    integration: ProviderRuntimeIntegrationV1,
    channel: Option<&'static str>,
) -> AgentProviderRegistry {
    struct Installed(ProviderRuntimeIntegrationV1, Option<&'static str>);
    impl ProviderRuntimeIntegrationSource for Installed {
        fn app_channel(&self) -> Option<&str> {
            self.1
        }
        fn integration(
            &self,
            _: &ProviderIdV1,
        ) -> Result<ProviderRuntimeIntegrationV1, ExtensionFailureCodeV1> {
            Ok(self.0.clone())
        }
    }
    let mut registry = AgentProviderRegistry::default();
    register_provider(
        &mut registry,
        BundledAgentProvider::new(
            "dure.test.installed",
            "Dure installed test provider",
            provider,
            executable,
            Arc::new(Installed(integration, channel)),
            test_structured_sessions([]),
        ),
    );
    registry
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn test_agent_provider_registry(executable: &str) -> AgentProviderRegistry {
    test_bundled_provider_registry("codex", executable, false)
}

#[cfg(test)]
pub(crate) fn test_structured_agent_provider_registry(provider: &str) -> AgentProviderRegistry {
    test_bundled_provider_registry(provider, provider, true)
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn test_bundled_provider_registry(
    provider: &str,
    executable: &str,
    structured: bool,
) -> AgentProviderRegistry {
    test_provider_registry(provider, executable, structured, test_integration_source())
}

#[cfg(test)]
pub(crate) fn test_bundled_providers_registry(
    providers: &[&str],
    executable: &str,
) -> AgentProviderRegistry {
    let source = test_integration_source();
    let structured_sessions = test_structured_sessions([]);
    let mut registry = AgentProviderRegistry::default();
    for provider in providers {
        register_provider(
            &mut registry,
            BundledAgentProvider::new(
                &format!("dure.test.{provider}"),
                &format!("Dure test {provider} provider"),
                provider,
                executable,
                Arc::clone(&source),
                Arc::clone(&structured_sessions),
            ),
        );
    }
    registry
}

/// One whose sessions start through Dure's launcher, here `executable` itself.
#[cfg(test)]
pub(crate) fn test_launcher_provider_registry(
    provider: &str,
    executable: &str,
) -> AgentProviderRegistry {
    let launcher = ProviderRuntimeIntegrationV1::CommandWrapper {
        path: executable.into(),
    };
    let source = Arc::new(StaticProviderRuntimeIntegrationSource {
        integrations: BTreeMap::from([(ProviderIdV1::new(provider).unwrap(), launcher)]),
    });
    test_provider_registry(provider, executable, false, source)
}

/// Several bundled providers' terminals, each running its `executable`.
#[cfg(test)]
pub(crate) fn test_terminal_provider_registry(
    providers: &[(&'static str, &'static str, &str)],
    claude_settings: &Path,
) -> AgentProviderRegistry {
    let source = Arc::new(StaticProviderRuntimeIntegrationSource {
        integrations: BTreeMap::from([
            (
                ProviderIdV1::new("codex").unwrap(),
                ProviderRuntimeIntegrationV1::NotificationCommand {
                    command: vec!["/fixture/managed-codex-notify.sh".into()],
                },
            ),
            (
                ProviderIdV1::new("claude").unwrap(),
                ProviderRuntimeIntegrationV1::SettingsFile {
                    path: claude_settings.to_str().unwrap().into(),
                },
            ),
        ]),
    });
    let mut registry = AgentProviderRegistry::default();
    for (extension, provider, executable) in providers {
        register_provider(
            &mut registry,
            BundledAgentProvider::new(
                extension,
                "Dure test terminal provider",
                provider,
                executable,
                source.clone(),
                test_structured_sessions([]),
            ),
        );
    }
    registry
}

#[cfg(any(test, feature = "test-support"))]
fn test_provider_registry(
    provider: &str,
    executable: &str,
    structured: bool,
    source: Arc<dyn ProviderRuntimeIntegrationSource>,
) -> AgentProviderRegistry {
    let structured_sessions = test_structured_sessions(structured.then_some(provider));
    let mut registry = AgentProviderRegistry::default();
    register_provider(
        &mut registry,
        BundledAgentProvider::new(
            "dure.test.codex",
            "Dure test Codex provider",
            provider,
            executable,
            source,
            structured_sessions,
        ),
    );
    registry
}
