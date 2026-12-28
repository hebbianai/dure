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
#[cfg(all(test, unix))]
use std::os::unix::fs::PermissionsExt;

const BUNDLED_PROBE_TIMEOUT: Duration = Duration::from_millis(50);
const PROVIDER_INTEGRATION_MAX_BYTES: u64 = 64 * 1024;
const APP_CHANNEL_ENV: &str = "DURE_APP_CHANNEL";
const STABLE_CHANNEL: &str = "stable";

mod backend_integration;
#[cfg(test)]
mod backend_integration_tests;
#[cfg(test)]
mod integration_requirement_tests;
mod launch;
#[cfg(test)]
mod launch_tests;

pub(crate) use backend_integration::{
    BackendIntegration, LeftOutProviders, publish_backend_integrations,
};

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

#[cfg(test)]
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

struct ChannelProviderRuntimeIntegrationSource {
    channel: Option<String>,
    control_dir: Option<PathBuf>,
    /// The providers this backend left out when it started.
    left_out: LeftOutProviders,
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
    fn at(channel: &str, control_dir: PathBuf) -> Self {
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

fn integration_unavailable() -> ExtensionFailureCodeV1 {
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

struct BundledAgentProvider {
    descriptor: ExtensionDescriptorV1,
    plans: BTreeMap<ProviderIdV1, AgentProviderPreflightPlanV1>,
    integrations: Arc<dyn ProviderRuntimeIntegrationSource>,
    structured_sessions: Arc<dyn StructuredSessionSource>,
}

impl BundledAgentProvider {
    fn new(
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

struct NativeAgentProviders {
    structured_sessions: Arc<dyn StructuredSessionSource>,
    descriptor: ExtensionDescriptorV1,
    integrations: Arc<dyn ProviderRuntimeIntegrationSource>,
}

impl NativeAgentProviders {
    fn new(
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

fn register_provider<T>(registry: &mut AgentProviderRegistry, implementation: T)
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

fn provider_registry(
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

fn integration_status(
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

#[cfg(test)]
#[derive(Clone)]
struct StaticProviderRuntimeIntegrationSource {
    integrations: BTreeMap<ProviderIdV1, ProviderRuntimeIntegrationV1>,
}

#[cfg(test)]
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

#[cfg(test)]
fn test_integration_source() -> Arc<dyn ProviderRuntimeIntegrationSource> {
    Arc::new(StaticProviderRuntimeIntegrationSource {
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
#[cfg(test)]
fn test_structured_sessions<'a>(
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

#[cfg(test)]
pub(crate) fn test_agent_provider_registry(executable: &str) -> AgentProviderRegistry {
    test_bundled_provider_registry("codex", executable, false)
}

#[cfg(test)]
pub(crate) fn test_structured_agent_provider_registry(provider: &str) -> AgentProviderRegistry {
    test_bundled_provider_registry(provider, provider, true)
}

#[cfg(test)]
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
) -> AgentProviderRegistry {
    let mut registry = AgentProviderRegistry::default();
    for (extension, provider, executable) in providers {
        register_provider(
            &mut registry,
            BundledAgentProvider::new(
                extension,
                "Dure test terminal provider",
                provider,
                executable,
                test_integration_source(),
                test_structured_sessions([]),
            ),
        );
    }
    registry
}

#[cfg(test)]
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_executable::write_fixture_executable;
    use dure_app::AgentExecutionProfileV1;
    fn write_fixture_file(path: &Path, contents: &[u8]) {
        let mut file = dure_private_files::create_private_file(path).unwrap();
        std::io::Write::write_all(&mut file, contents).unwrap();
    }

    fn write_fixture_document(
        path: &Path,
        channel: &str,
        codex_command: Vec<String>,
        claude_settings: String,
    ) {
        let document = ProviderRuntimeIntegrationsV1 {
            schema_version: dure_app::PROVIDER_RUNTIME_INTEGRATIONS_SCHEMA_VERSION_V1,
            channel: channel.into(),
            integrations: BTreeMap::from([
                (
                    ProviderIdV1::new("codex").unwrap(),
                    ProviderRuntimeIntegrationV1::NotificationCommand {
                        command: codex_command,
                    },
                ),
                (
                    ProviderIdV1::new("claude").unwrap(),
                    ProviderRuntimeIntegrationV1::SettingsFile {
                        path: claude_settings,
                    },
                ),
            ]),
        };
        write_fixture_file(path, &serde_json::to_vec(&document).unwrap());
    }

    #[test]
    fn every_reviewed_provider_resolves_through_one_registry() {
        let registry = test_local_agent_provider_registry();
        assert_eq!(registry.provider_count(), 24);
        for (provider, executable) in [
            ("claude", "claude"),
            ("codex", "codex"),
            ("kimi", "kimi"),
            ("gemini", "gemini"),
            ("cursor", "cursor-agent"),
            ("copilot", "copilot"),
            ("opencode", "opencode"),
            ("grok", "grok"),
            ("pi", "pi"),
            ("amp", "amp"),
        ] {
            let provider_id = ProviderIdV1::new(provider).unwrap();
            assert_eq!(
                registry
                    .preflight_plan(&provider_id)
                    .unwrap()
                    .unwrap()
                    .executable,
                executable
            );
        }
    }

    #[test]
    fn prompt_target_is_owned_by_the_registered_provider_adapter() {
        let registry = test_local_agent_provider_registry();
        let opencode = ProviderIdV1::new("opencode").unwrap();
        assert_eq!(
            registry.prompt_target(&opencode, None),
            Some(AgentProviderPromptTargetV1::LaunchArgument),
        );
        assert_eq!(
            registry.prompt_target(&opencode, Some("ses_exact_fixture")),
            Some(AgentProviderPromptTargetV1::ProviderEvent),
        );
        assert_eq!(
            registry.prompt_target(&ProviderIdV1::new("codex").unwrap(), None),
            Some(AgentProviderPromptTargetV1::LaunchArgument),
        );
        // Nothing on Windows would report that these take a prompt.
        for provider in ["qwen-code", "pi"] {
            assert_eq!(
                registry.prompt_target(&ProviderIdV1::new(provider).unwrap(), None),
                Some(if cfg!(windows) {
                    AgentProviderPromptTargetV1::LaunchArgument
                } else {
                    AgentProviderPromptTargetV1::ProviderEvent
                }),
                "{provider}"
            );
        }
        assert_eq!(
            registry.prompt_target(&ProviderIdV1::new("claude").unwrap(), None),
            Some(AgentProviderPromptTargetV1::ProviderEvent),
        );
        assert_eq!(
            registry.prompt_target(&ProviderIdV1::new("unknown").unwrap(), None),
            None,
        );
    }

    #[test]
    fn codex_structured_capability_is_advertised_only_by_its_registered_runtime() {
        let registry = test_codex_structured_agent_provider_registry();
        let codex = ProviderIdV1::new("codex").unwrap();
        assert!(
            registry
                .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                    provider_id: &codex,
                    execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                    permission_mode: &ProviderPermissionModeV1::Default,
                    model: None,
                    effort: None,
                    has_setup_command: false,
                    provider_conversation_ref: &Default::default(),
                })
                .unwrap()
                .is_some()
        );
        assert!(
            registry
                .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                    provider_id: &ProviderIdV1::new("claude").unwrap(),
                    execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                    permission_mode: &ProviderPermissionModeV1::Default,
                    model: None,
                    effort: None,
                    has_setup_command: false,
                    provider_conversation_ref: &Default::default(),
                })
                .unwrap()
                .is_none()
        );

        let model = AgentSpawnModelSelectionV1::parse("gpt-5.6-sol").unwrap();
        let effort = AgentSpawnEffortSelectionV1::parse("ultra").unwrap();
        assert!(
            registry
                .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                    provider_id: &codex,
                    execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                    permission_mode: &ProviderPermissionModeV1::SkipPermissions,
                    model: Some(&model),
                    effort: Some(&effort),
                    has_setup_command: false,
                    provider_conversation_ref: &Default::default(),
                })
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_provider_installed_while_the_backend_runs_gets_a_structured_plan() {
        struct Host(std::sync::atomic::AtomicBool);
        impl StructuredSessionSource for Host {
            fn supports_new_sessions(&self, _: &ProviderIdV1) -> bool {
                self.0.load(std::sync::atomic::Ordering::SeqCst)
            }
        }
        let host = Arc::new(Host(false.into()));
        let registry = provider_registry(
            test_integration_source(),
            Arc::clone(&host) as Arc<dyn StructuredSessionSource>,
        );
        // Codex and OpenCode come from the two kinds of bundled provider.
        let planned = || {
            ["codex", "opencode"].map(|provider| {
                registry
                    .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                        provider_id: &ProviderIdV1::new(provider).unwrap(),
                        execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                        permission_mode: &ProviderPermissionModeV1::Default,
                        model: None,
                        effort: None,
                        has_setup_command: false,
                        provider_conversation_ref: &Default::default(),
                    })
                    .unwrap()
                    .is_some()
            })
        };

        assert_eq!(planned(), [false, false]);
        host.0.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(planned(), [true, true]);
    }

    #[test]
    fn pi_structured_plan_refuses_permission_modes_without_a_provider_contract() {
        let provider = ProviderIdV1::new("pi").unwrap();
        let registry =
            provider_registry(test_integration_source(), test_structured_sessions(["pi"]));
        for permission in [
            ProviderPermissionModeV1::AutoEdit,
            ProviderPermissionModeV1::SkipPermissions,
        ] {
            let result =
                registry.structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                    provider_id: &provider,
                    execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                    permission_mode: &permission,
                    model: None,
                    effort: None,
                    has_setup_command: false,
                    provider_conversation_ref: &Default::default(),
                });
            assert!(
                result.is_err(),
                "Pi must not advertise an approval policy it does not implement: {permission:?}"
            );
        }
    }

    #[test]
    fn structured_plan_mode_is_admitted_only_where_the_adapter_declares_it() {
        let claude = ProviderIdV1::new("claude").unwrap();
        let codex = ProviderIdV1::new("codex").unwrap();
        let registry = provider_registry(
            test_integration_source(),
            test_structured_sessions(["claude", "codex"]),
        );
        let plan = |provider_id: &ProviderIdV1| {
            registry.structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                provider_id,
                execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                permission_mode: &ProviderPermissionModeV1::Plan,
                model: None,
                effort: None,
                has_setup_command: false,
                provider_conversation_ref: &Default::default(),
            })
        };
        assert!(plan(&claude).unwrap().is_some());
        assert_eq!(
            plan(&codex).unwrap_err().code.as_str(),
            "permission_mode_unsupported",
            "a Codex thread must never receive a plan posture it cannot honour"
        );
    }

    #[test]
    fn opencode_structured_plans_follow_registered_runtime_capability() {
        let provider = ProviderIdV1::new("opencode").unwrap();
        for available in [false, true] {
            let registry = provider_registry(
                test_integration_source(),
                test_structured_sessions(available.then_some("opencode")),
            );
            for setup in [false, true] {
                let plan =
                    registry
                        .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                            provider_id: &provider,
                            execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                            permission_mode: &ProviderPermissionModeV1::AutoEdit,
                            model: Some(
                                &AgentSpawnModelSelectionV1::parse("fixture/model").unwrap(),
                            ),
                            effort: Some(&AgentSpawnEffortSelectionV1::parse("high").unwrap()),
                            has_setup_command: setup,
                            provider_conversation_ref:
                                &dure_app::AgentProviderConversationPlanV1::resume("ses_exact")
                                    .unwrap(),
                        })
                        .unwrap();
                assert_eq!(plan.is_some(), available && !setup);
            }
        }
    }

    #[test]
    fn bundled_provider_adapters_own_the_permission_arguments() {
        let registry = test_local_agent_provider_registry();
        for (provider, argument) in [
            ("codex", "--dangerously-bypass-approvals-and-sandbox"),
            ("claude", "--dangerously-skip-permissions"),
        ] {
            let provider_id = ProviderIdV1::new(provider).unwrap();
            let default = registry
                .launch_plan(
                    &provider_id,
                    &ProviderPermissionModeV1::Default,
                    None,
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
            assert!(!default.arguments.contains(&argument.to_string()));
            let bypass = registry
                .launch_plan(
                    &provider_id,
                    &ProviderPermissionModeV1::SkipPermissions,
                    None,
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
            assert_eq!(
                bypass
                    .arguments
                    .iter()
                    .filter(|value| *value == argument)
                    .count(),
                1
            );
            assert_eq!(
                bypass
                    .arguments
                    .into_iter()
                    .filter(|value| value != argument)
                    .collect::<Vec<_>>(),
                default.arguments
            );
        }
    }

    #[test]
    fn bundled_provider_adapters_own_the_auto_edit_arguments() {
        let registry = test_local_agent_provider_registry();
        for (provider, expected, bypass) in [
            (
                "claude",
                &["--permission-mode", "acceptEdits"][..],
                "--dangerously-skip-permissions",
            ),
            (
                "codex",
                &[
                    "--sandbox",
                    "workspace-write",
                    "--ask-for-approval",
                    "on-request",
                ][..],
                "--dangerously-bypass-approvals-and-sandbox",
            ),
        ] {
            let provider_id = ProviderIdV1::new(provider).unwrap();
            let plan = registry
                .launch_plan(
                    &provider_id,
                    &ProviderPermissionModeV1::AutoEdit,
                    None,
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
            assert!(
                plan.arguments
                    .windows(expected.len())
                    .any(|window| window == expected),
                "{provider} arguments missing {expected:?}: {:?}",
                plan.arguments
            );
            assert!(
                !plan.arguments.iter().any(|argument| argument == bypass),
                "auto-edit must never bypass permissions or sandboxing"
            );
            let default = registry
                .launch_plan(
                    &provider_id,
                    &ProviderPermissionModeV1::Default,
                    None,
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
            let mut without_auto_edit = plan.arguments;
            let position = without_auto_edit
                .windows(expected.len())
                .position(|window| window == expected)
                .unwrap();
            without_auto_edit.drain(position..position + expected.len());
            assert_eq!(without_auto_edit, default.arguments);
        }
    }

    #[test]
    fn bundled_codex_launch_carries_the_semantic_lifecycle_adapter() {
        let registry = test_local_agent_provider_registry();
        let provider_id = ProviderIdV1::new("codex").unwrap();
        let plan = registry
            .launch_plan(
                &provider_id,
                &ProviderPermissionModeV1::Default,
                None,
                None,
                None,
            )
            .unwrap()
            .unwrap();

        assert!(
            plan.arguments
                .windows(2)
                .any(|pair| { pair == ["-c", "notify=[\"/fixture/managed-codex-notify.sh\"]"] })
        );
        assert!(!plan.arguments.iter().any(|value| value.contains("hook")));
        assert!(
            !plan
                .arguments
                .iter()
                .any(|argument| argument.starts_with("tui.alternate_screen="))
        );
    }

    #[test]
    fn bundled_claude_launch_preserves_the_completion_hook_contract() {
        let registry = test_local_agent_provider_registry();
        let provider_id = ProviderIdV1::new("claude").unwrap();
        let plan = registry
            .launch_plan(
                &provider_id,
                &ProviderPermissionModeV1::Default,
                None,
                None,
                None,
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            plan.arguments,
            vec!["--settings", "/fixture/managed-claude-settings.json"]
        );
    }

    fn bundled_argv_table() -> [(&'static str, Vec<String>); 2] {
        [
            (
                "codex",
                test_codex_provider_arguments(ProviderPermissionModeV1::Default),
            ),
            (
                "claude",
                vec![
                    "--settings".into(),
                    "/fixture/managed-claude-settings.json".into(),
                ],
            ),
        ]
    }

    #[test]
    fn model_selection_appends_the_model_flag_for_both_bundled_providers() {
        let registry = test_local_agent_provider_registry();
        let model = AgentSpawnModelSelectionV1::parse("opus").unwrap();
        for (provider, arguments) in bundled_argv_table() {
            let provider_id = ProviderIdV1::new(provider).unwrap();
            let plan = registry
                .launch_plan(
                    &provider_id,
                    &ProviderPermissionModeV1::Default,
                    Some(&model),
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
            let position = plan
                .arguments
                .iter()
                .position(|argument| argument == "--model")
                .unwrap();
            assert_eq!(plan.arguments[position + 1], "opus");
            assert_eq!(plan.arguments[..position], arguments[..]);

            let bypass = registry
                .launch_plan(
                    &provider_id,
                    &ProviderPermissionModeV1::SkipPermissions,
                    Some(&model),
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
            assert_eq!(
                bypass.arguments.last().map(String::as_str),
                Some("opus"),
                "the model selection must survive the permission argument"
            );
        }
    }

    #[test]
    fn absent_model_leaves_argv_unchanged() {
        let registry = test_local_agent_provider_registry();
        for (provider, arguments) in bundled_argv_table() {
            let plan = registry
                .launch_plan(
                    &ProviderIdV1::new(provider).unwrap(),
                    &ProviderPermissionModeV1::Default,
                    None,
                    None,
                    None,
                )
                .unwrap()
                .unwrap();
            assert_eq!(plan.arguments, arguments);
        }
    }

    #[test]
    fn structured_claude_admits_both_permissions_opaque_models_and_supported_effort() {
        let registry = test_local_agent_provider_registry();
        let provider_id = ProviderIdV1::new("claude").unwrap();
        let model = AgentSpawnModelSelectionV1::parse("future.model-v9").unwrap();

        for permission_mode in [
            ProviderPermissionModeV1::Default,
            ProviderPermissionModeV1::SkipPermissions,
        ] {
            for effort in ["low", "medium", "high", "xhigh", "max"] {
                let effort = AgentSpawnEffortSelectionV1::parse(effort).unwrap();
                let plan = registry
                    .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                        provider_id: &provider_id,
                        execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                        permission_mode: &permission_mode,
                        model: Some(&model),
                        effort: Some(&effort),
                        has_setup_command: false,
                        provider_conversation_ref: &Default::default(),
                    })
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    plan.interaction_profile,
                    AgentInteractionProfileV1::StructuredProtocol
                );
            }
        }
    }

    #[test]
    fn structured_claude_passes_unlisted_effort_tokens_to_the_runtime() {
        // Which efforts exist is the provider runtime's catalog to decide —
        // it downgrades unsupported levels itself — so a shape-valid token
        // the local list never heard of still gets a structured plan.
        let registry = test_local_agent_provider_registry();
        let plan = registry
            .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                provider_id: &ProviderIdV1::new("claude").unwrap(),
                execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                permission_mode: &ProviderPermissionModeV1::Default,
                model: None,
                effort: Some(&AgentSpawnEffortSelectionV1::parse("ultra").unwrap()),
                has_setup_command: false,
                provider_conversation_ref: &Default::default(),
            })
            .unwrap();

        assert!(plan.is_some());
    }

    #[test]
    fn native_only_setup_does_not_apply_structured_effort_constraints() {
        let registry = test_local_agent_provider_registry();
        let plan = registry
            .structured_session_plan(AgentProviderStructuredSessionRequestV1 {
                provider_id: &ProviderIdV1::new("claude").unwrap(),
                execution_profile: &AgentExecutionProfileV1::ProviderDefault,
                permission_mode: &ProviderPermissionModeV1::Default,
                model: None,
                effort: Some(&AgentSpawnEffortSelectionV1::parse("ultra").unwrap()),
                has_setup_command: true,
                provider_conversation_ref: &Default::default(),
            })
            .unwrap();

        assert!(plan.is_none());
    }

    #[test]
    fn effort_selection_maps_to_each_bundled_adapter_launch_argument() {
        let registry = test_local_agent_provider_registry();
        let model = AgentSpawnModelSelectionV1::parse("gpt-5.6-sol").unwrap();
        let effort = AgentSpawnEffortSelectionV1::parse("xhigh").unwrap();
        let plan = registry
            .launch_plan(
                &ProviderIdV1::new("codex").unwrap(),
                &ProviderPermissionModeV1::Default,
                Some(&model),
                Some(&effort),
                None,
            )
            .unwrap()
            .unwrap();
        let position = plan
            .arguments
            .iter()
            .position(|argument| argument == "model_reasoning_effort=xhigh")
            .unwrap();
        assert_eq!(plan.arguments[position - 1], "-c");
        assert!(plan.arguments.contains(&"gpt-5.6-sol".to_string()));

        // Effort alone must work too: Auto model keeps the provider default.
        let effort_only = registry
            .launch_plan(
                &ProviderIdV1::new("codex").unwrap(),
                &ProviderPermissionModeV1::Default,
                None,
                Some(&effort),
                None,
            )
            .unwrap()
            .unwrap();
        assert!(!effort_only.arguments.contains(&"--model".to_string()));
        assert!(
            effort_only
                .arguments
                .contains(&"model_reasoning_effort=xhigh".to_string())
        );

        // Claude spells the same selection as a dedicated flag.
        let claude = registry
            .launch_plan(
                &ProviderIdV1::new("claude").unwrap(),
                &ProviderPermissionModeV1::Default,
                None,
                Some(&effort),
                None,
            )
            .unwrap()
            .unwrap();
        let position = claude
            .arguments
            .iter()
            .position(|argument| argument == "--effort")
            .unwrap();
        assert_eq!(claude.arguments[position + 1], "xhigh");
    }

    #[test]
    fn bundled_adapters_resume_one_exact_provider_conversation() {
        let registry = test_local_agent_provider_registry();
        for (provider, expected_tail) in [
            ("codex", ["resume", "conversation-1"]),
            ("claude", ["--resume", "conversation-1"]),
        ] {
            let plan = registry
                .launch_plan(
                    &ProviderIdV1::new(provider).unwrap(),
                    &ProviderPermissionModeV1::Default,
                    None,
                    None,
                    Some("conversation-1"),
                )
                .unwrap()
                .unwrap();
            assert_eq!(
                &plan.arguments[plan.arguments.len() - expected_tail.len()..],
                expected_tail
            );
        }
    }

    #[test]
    fn channel_contract_drives_both_adapters_and_rejects_outside_references() {
        let fixture = tempfile::tempdir().unwrap();
        let channel = "dev-completion-fixture-a1b2c3d4";
        let control_dir = fixture.path().join("channels").join(channel);
        dure_private_files::create_private_folders(&control_dir).unwrap();

        let codex_notify = control_dir.join("managed-codex-notify.sh");
        let claude_settings = control_dir.join("managed-claude-settings.json");
        write_fixture_executable(&codex_notify, b"#!/bin/sh\nexit 0\n");
        write_fixture_file(&claude_settings, b"{}\n");
        let document_path = control_dir.join(PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1);
        write_fixture_document(
            &document_path,
            channel,
            vec![codex_notify.to_string_lossy().into_owned()],
            claude_settings.to_string_lossy().into_owned(),
        );

        let integrations: Arc<dyn ProviderRuntimeIntegrationSource> = Arc::new(
            ChannelProviderRuntimeIntegrationSource::at(channel, control_dir.clone()),
        );
        let fixture_executable = std::env::current_exe().unwrap();
        let mut registry = AgentProviderRegistry::default();
        for provider in ["codex", "claude"] {
            register_provider(
                &mut registry,
                BundledAgentProvider::new(
                    &format!("fixture.{provider}"),
                    "Fixture provider",
                    provider,
                    fixture_executable.to_str().unwrap(),
                    Arc::clone(&integrations),
                    test_structured_sessions([]),
                ),
            );
        }
        let codex = registry
            .launch_plan(
                &ProviderIdV1::new("codex").unwrap(),
                &ProviderPermissionModeV1::Default,
                None,
                None,
                None,
            )
            .unwrap()
            .unwrap();
        assert_eq!(codex.arguments[0], "-c");
        assert!(codex.arguments.windows(2).any(|arguments| {
            arguments[0] == "-c" && arguments[1].contains("managed-codex-notify.sh")
        }));
        assert!(
            !codex
                .arguments
                .iter()
                .any(|argument| argument.starts_with("tui.alternate_screen="))
        );
        let claude = registry
            .launch_plan(
                &ProviderIdV1::new("claude").unwrap(),
                &ProviderPermissionModeV1::Default,
                None,
                None,
                None,
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            &claude.arguments[claude.arguments.len() - 2..],
            ["--settings", claude_settings.to_str().unwrap()]
        );

        fs::remove_file(&document_path).unwrap();
        let outside_notify = fixture.path().join("outside-notify.sh");
        write_fixture_executable(&outside_notify, b"#!/bin/sh\nexit 0\n");
        write_fixture_document(
            &document_path,
            channel,
            vec![outside_notify.to_string_lossy().into_owned()],
            claude_settings.to_string_lossy().into_owned(),
        );
        let error = registry
            .launch_plan(
                &ProviderIdV1::new("codex").unwrap(),
                &ProviderPermissionModeV1::Default,
                None,
                None,
                None,
            )
            .unwrap_err();
        assert_eq!(
            error.code.as_str(),
            "provider_runtime_integration_unavailable"
        );
    }
}
