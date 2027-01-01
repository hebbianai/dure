//! The execution host's saved choices. An absent list follows today's
//! catalog. An empty list allows nothing, even when suggestions exist.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1, ProviderIdV1};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkLevelV1 {
    Hard,
    Medium,
    Easy,
}

impl WorkLevelV1 {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hard => "hard",
            Self::Medium => "medium",
            Self::Easy => "easy",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkLevelsV1 {
    pub schema_version: u16,
    pub revision: u64,
    pub level_revisions: BTreeMap<String, u64>,
    pub levels: BTreeMap<String, Vec<WorkChoiceV1>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkChoiceV1 {
    pub provider_id: ProviderIdV1,
    pub model: AgentSpawnModelSelectionV1,
    pub effort: SavedWorkEffortV1,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// Preserve fields this build cannot interpret so editing another choice in
/// the same list never changes them. Only a launch needs a known mode.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "Value")]
pub struct SavedWorkEffortV1(Value);

impl TryFrom<Value> for SavedWorkEffortV1 {
    type Error = String;

    fn try_from(value: Value) -> Result<Self, String> {
        let token =
            |key: &str| AgentSpawnEffortSelectionV1::parse(value[key].as_str().unwrap_or_default());
        match token("kind")?.as_str() {
            "fixed" => {
                token("value")?;
            }
            "auto" => {
                token("low")?;
                token("high")?;
            }
            _ => {}
        }
        Ok(Self(value))
    }
}

impl SavedWorkEffortV1 {
    pub fn known(&self) -> Option<WorkEffortV1> {
        serde_json::from_value(self.0.clone()).ok()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkEffortV1 {
    Fixed {
        value: AgentSpawnEffortSelectionV1,
    },
    Auto {
        low: AgentSpawnEffortSelectionV1,
        high: AgentSpawnEffortSelectionV1,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkLevelEditV1 {
    pub schema_version: u16,
    pub expected_revision: u64,
    pub level: WorkLevelV1,
    pub change: WorkLevelChangeV1,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkLevelChangeV1 {
    Set { choices: Vec<WorkChoiceV1> },
    Reset {},
}

impl WorkLevelsV1 {
    pub fn empty() -> Self {
        Self {
            schema_version: 1,
            revision: 0,
            level_revisions: [WorkLevelV1::Hard, WorkLevelV1::Medium, WorkLevelV1::Easy]
                .map(|level| (level.as_str().to_owned(), 0))
                .into(),
            levels: BTreeMap::new(),
            extra: BTreeMap::new(),
        }
    }
}

impl WorkLevelEditV1 {
    pub fn validate(&self) -> Result<(), crate::DomainStoreErrorV1> {
        let invalid = |field, reason: &str| crate::DomainStoreErrorV1::InvalidRecord {
            field,
            reason: reason.into(),
        };
        if self.schema_version != 1 {
            return Err(invalid("schemaVersion", "unsupported work levels version"));
        }
        if let WorkLevelChangeV1::Set { choices } = &self.change {
            if choices.len() > 64 {
                return Err(invalid("choices", "at most 64 choices per level"));
            }
            // Include extensions in the bound so a saved list can always
            // be sent back intact in a later edit.
            for choice in choices {
                if !serde_json::to_vec(choice).is_ok_and(|bytes| bytes.len() <= 2048) {
                    return Err(invalid("choices", "a choice exceeds 2048 bytes"));
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkLevelWriteV1 {
    Saved(WorkLevelsV1),
    Conflict(WorkLevelsV1),
}

/// The optional, host-bound part of a new start or suggestion. The caller
/// can narrow a list but cannot supply it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkLevelRequestV1 {
    pub kind: WorkLevelV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<ProviderIdV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution_profile: Option<crate::AgentExecutionProfileV1>,
}

impl WorkLevelRequestV1 {
    pub fn valid(&self) -> bool {
        self.provider_id
            .as_ref()
            .is_none_or(|provider| provider.as_str() != "auto")
            && self.execution_profile.as_ref().is_none_or(|profile| {
                self.provider_id.is_some()
                    && profile.validate().is_ok()
                    && profile.unclaimed_reference_id().is_none()
            })
    }
}

/// Stored beside the concrete plan, never inside its strict wire format.
/// A replay compares the original inputs before consulting any newer lists.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkLevelStartV1 {
    pub request: WorkLevelRequestV1,
    pub explicit_effort: Option<AgentSpawnEffortSelectionV1>,
    pub level_revision: u64,
    pub effort_reason: String,
}

/// A preview revision protects admission. The queue drops it while waiting,
/// so a retry across direct and queued starts compares only caller choices.
pub fn same_work_level_start(
    recorded: Option<&WorkLevelStartV1>,
    requested: Option<&WorkLevelRequestV1>,
    effort: Option<&AgentSpawnEffortSelectionV1>,
) -> bool {
    match (recorded, requested) {
        (None, None) => true,
        (Some(saved), Some(level)) => {
            level.kind == saved.request.kind
                && level.provider_id == saved.request.provider_id
                && level.execution_profile == saved.request.execution_profile
                && effort == saved.explicit_effort.as_ref()
        }
        _ => false,
    }
}
