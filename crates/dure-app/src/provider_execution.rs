use serde::{Deserialize, Serialize};

/// Provider launch policy selected before the runtime effect is journaled.
///
/// The provider adapter interprets the policy while orchestration and runtime
/// adapters carry the exact normalized value without provider-specific flags.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderPermissionModeV1 {
    Default,
    /// Workspace edits proceed without per-edit approval while everything
    /// else keeps asking — Claude's acceptEdits, Codex's full-auto.
    AutoEdit,
    /// Read-only planning: the provider proposes a plan and asks before it
    /// leaves plan mode — Claude's `plan` permission mode.
    Plan,
    SkipPermissions,
}

impl ProviderPermissionModeV1 {
    /// The modes from the strictest to the widest: a plan only proposes,
    /// the default asks before edits and commands, auto-edit asks only
    /// before commands, and skipping asks for nothing.
    const STRICTEST_FIRST: [Self; 4] = [
        Self::Plan,
        Self::Default,
        Self::AutoEdit,
        Self::SkipPermissions,
    ];

    /// This mode, then each stricter one down to the strictest: what an
    /// Agent moving to another provider may run with, the first its new
    /// provider has, so its permissions never get wider (#2857).
    pub fn this_or_stricter(&self) -> impl Iterator<Item = Self> + use<> {
        let position = Self::STRICTEST_FIRST
            .iter()
            .position(|mode| mode == self)
            .unwrap_or_default();
        Self::STRICTEST_FIRST.into_iter().take(position + 1).rev()
    }

    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::AutoEdit => "auto_edit",
            Self::Plan => "plan",
            Self::SkipPermissions => "skip_permissions",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ProviderPermissionModeV1 as Mode;

    #[test]
    fn a_mode_never_offers_a_wider_one() {
        let order = |mode: Mode| mode.this_or_stricter().collect::<Vec<_>>();
        assert_eq!(order(Mode::Plan), [Mode::Plan]);
        assert_eq!(order(Mode::Default), [Mode::Default, Mode::Plan]);
        assert_eq!(
            order(Mode::AutoEdit),
            [Mode::AutoEdit, Mode::Default, Mode::Plan]
        );
        assert_eq!(
            order(Mode::SkipPermissions),
            [
                Mode::SkipPermissions,
                Mode::AutoEdit,
                Mode::Default,
                Mode::Plan
            ]
        );
    }
}
