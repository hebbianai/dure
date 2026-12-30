use dure_app::{AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1, ProviderPermissionModeV1};

/// One semantic selection shared by managed runtimes and provider protocols.
/// Wire spellings and permission interpretation remain in each provider adapter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderTurnSettings {
    pub permission_mode: ProviderPermissionModeV1,
    pub model: Option<AgentSpawnModelSelectionV1>,
    pub effort: Option<AgentSpawnEffortSelectionV1>,
}

impl ProviderTurnSettings {
    pub fn new(
        permission_mode: ProviderPermissionModeV1,
        model: Option<AgentSpawnModelSelectionV1>,
        effort: Option<AgentSpawnEffortSelectionV1>,
    ) -> Self {
        Self {
            permission_mode,
            model,
            effort,
        }
    }

    pub fn bypasses_approvals(&self) -> bool {
        self.permission_mode == ProviderPermissionModeV1::SkipPermissions
    }
}
