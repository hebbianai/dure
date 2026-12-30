#[path = "support/backend_log.rs"]
mod support;
use support::*;

#[path = "../../provider-runtime/src/backend_dispatch_error.rs"]
// Provider lookup only reports terminal or retryable failures.
#[allow(dead_code)]
mod backend_dispatch_error;
use backend_dispatch_error::{BackendDispatchError, BackendFailureDispositionV1};
use dure_agent_transcripts::person_home;
use file_access::may_run;

#[path = "../src/fixture_executable.rs"]
// These tests only write scripts.
#[allow(dead_code)]
mod fixture_executable;
#[path = "../../provider-runtime/src/provider_executable.rs"]
// Launch plans resolve a program but do not run the project move probes.
#[allow(dead_code)]
mod provider_executable;
use provider_executable::resolve_provider_executable;

#[path = "../../provider-runtime/src"]
mod source {
    // Other registry fixtures and entry points are used by the library.
    #[allow(dead_code)]
    pub(crate) mod provider_extension;
}

// Keep the library's test names for existing filters.
mod provider_extension {
    use crate::source::provider_extension::*;
    #[cfg(unix)]
    use dure_app::AgentProviderLaunchPlanV1;
    use dure_app::{
        AgentInteractionProfileV1, AgentProviderImplementation, AgentProviderPreflightPlanV1,
        AgentProviderPromptTargetV1, AgentProviderRegistry,
        AgentProviderStructuredSessionRequestV1, AgentSpawnEffortSelectionV1,
        AgentSpawnModelSelectionV1, ExtensionDescriptorV1, ExtensionFailureCodeV1,
        ExtensionImplementation, ExtensionProbeContextV1, ExtensionProbeOutcomeV1,
        PROVIDER_RUNTIME_INTEGRATIONS_FILE_V1, ProviderIdV1, ProviderPermissionModeV1,
        ProviderRuntimeIntegrationV1, ProviderRuntimeIntegrationsV1,
    };
    use dure_provider_adapter::reviewed_native_provider_ids;
    use std::collections::BTreeMap;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    mod backend_integration {
        mod tests;
    }
    mod backend_integration_tests;
    mod integration_requirement_tests;
    mod launch_tests;
    mod tests;
}
