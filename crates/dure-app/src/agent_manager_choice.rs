//! Where a person put an Agent among the agents that manage others: under
//! another Agent, at the top level, or back under the parent its Run
//! recorded. Each Agent has one manager link, and a choice overrides the
//! parent its Run recorded until a person puts it back. It is written by the
//! Work view's Move under and `dure runs parent`, also while the app is
//! closed. The link carries no authority: who may act on an Agent still
//! comes from ownership and grants.

use serde::{Deserialize, Serialize};

use crate::{AgentIdV1, DomainStoreErrorV1};

pub const AGENT_MANAGER_CHOICE_SCHEMA_VERSION_V1: u16 = 1;

/// Under the Agent `agentId`, at the top level, or under the parent the
/// Agent's Run recorded. On the wire it is exactly `{ "agentId": ID }`,
/// `{ "topLevel": true }` or `{ "runParent": true }`, the shape every client
/// records. `RunParent` is kept as a record, not as no record, so a client
/// that held a choice before backends kept them can tell a choice put back
/// from one never made.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "AgentManagerChoiceWire", into = "AgentManagerChoiceWire")]
pub enum AgentManagerChoiceV1 {
    Agent(AgentIdV1),
    TopLevel,
    RunParent,
}

impl AgentManagerChoiceV1 {
    /// The manager Agent this choice names itself.
    pub fn manager(&self) -> Option<&AgentIdV1> {
        match self {
            Self::Agent(manager) => Some(manager),
            Self::TopLevel | Self::RunParent => None,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AgentManagerChoiceWire {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent_id: Option<AgentIdV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    top_level: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run_parent: Option<bool>,
}

impl TryFrom<AgentManagerChoiceWire> for AgentManagerChoiceV1 {
    type Error = &'static str;

    fn try_from(wire: AgentManagerChoiceWire) -> Result<Self, Self::Error> {
        match (wire.agent_id, wire.top_level, wire.run_parent) {
            (Some(manager), None, None) => Ok(Self::Agent(manager)),
            (None, Some(true), None) => Ok(Self::TopLevel),
            (None, None, Some(true)) => Ok(Self::RunParent),
            _ => Err("a manager choice names one Agent, the top level or the Run parent"),
        }
    }
}

impl From<AgentManagerChoiceV1> for AgentManagerChoiceWire {
    fn from(choice: AgentManagerChoiceV1) -> Self {
        let empty = Self {
            agent_id: None,
            top_level: None,
            run_parent: None,
        };
        match choice {
            AgentManagerChoiceV1::Agent(manager) => Self {
                agent_id: Some(manager),
                ..empty
            },
            AgentManagerChoiceV1::TopLevel => Self {
                top_level: Some(true),
                ..empty
            },
            AgentManagerChoiceV1::RunParent => Self {
                run_parent: Some(true),
                ..empty
            },
        }
    }
}

/// An Agent's recorded choice. An Agent without one is managed by the
/// parent its Run recorded, if any.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentManagerChoiceRecordV1 {
    pub schema_version: u16,
    pub agent_id: AgentIdV1,
    pub manager_choice: AgentManagerChoiceV1,
    pub updated_at_ms: i64,
}

impl AgentManagerChoiceRecordV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        let invalid = |field, reason: &str| {
            Err(DomainStoreErrorV1::InvalidRecord {
                field,
                reason: reason.into(),
            })
        };
        if self.schema_version != AGENT_MANAGER_CHOICE_SCHEMA_VERSION_V1 {
            return invalid("schemaVersion", "must be 1");
        }
        if self.updated_at_ms < 0 {
            return invalid("updatedAtMs", "must be nonnegative");
        }
        if self.manager_choice.manager() == Some(&self.agent_id) {
            return invalid("managerChoice", "an Agent never manages itself");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_choice_is_exactly_an_agent_the_top_level_or_the_run_parent_on_the_wire() {
        let agent = AgentManagerChoiceV1::Agent(AgentIdV1::new("agent-lead").unwrap());
        assert_eq!(
            serde_json::to_value(&agent).unwrap(),
            json!({ "agentId": "agent-lead" })
        );
        assert_eq!(
            serde_json::to_value(AgentManagerChoiceV1::TopLevel).unwrap(),
            json!({ "topLevel": true })
        );
        assert_eq!(
            serde_json::to_value(AgentManagerChoiceV1::RunParent).unwrap(),
            json!({ "runParent": true })
        );
        for (wire, choice) in [
            (json!({ "agentId": "agent-lead" }), agent),
            (json!({ "topLevel": true }), AgentManagerChoiceV1::TopLevel),
            (
                json!({ "runParent": true }),
                AgentManagerChoiceV1::RunParent,
            ),
        ] {
            assert_eq!(
                serde_json::from_value::<AgentManagerChoiceV1>(wire).unwrap(),
                choice
            );
        }
        for wire in [
            json!({}),
            json!({ "topLevel": false }),
            json!({ "runParent": false }),
            json!({ "agentId": "agent-lead", "topLevel": true }),
            json!({ "topLevel": true, "runParent": true }),
            json!({ "agentId": "agent-lead", "extra": 1 }),
            json!({ "agentId": "" }),
            json!("agent-lead"),
        ] {
            assert!(
                serde_json::from_value::<AgentManagerChoiceV1>(wire.clone()).is_err(),
                "{wire}"
            );
        }
    }

    #[test]
    fn a_record_is_strict_and_never_names_its_own_agent() {
        let record = json!({
            "schemaVersion": 1,
            "agentId": "agent-worker",
            "managerChoice": { "agentId": "agent-lead" },
            "updatedAtMs": 5,
        });
        let parsed: AgentManagerChoiceRecordV1 = serde_json::from_value(record.clone()).unwrap();
        assert!(parsed.validate().is_ok());
        assert_eq!(serde_json::to_value(&parsed).unwrap(), record);
        let mut unknown = record.clone();
        unknown["extra"] = json!(true);
        assert!(serde_json::from_value::<AgentManagerChoiceRecordV1>(unknown).is_err());
        let invalid = |field: &str, value| {
            let mut changed = record.clone();
            changed[field] = value;
            serde_json::from_value::<AgentManagerChoiceRecordV1>(changed)
                .unwrap()
                .validate()
                .is_err()
        };
        assert!(invalid("schemaVersion", json!(2)));
        assert!(invalid("updatedAtMs", json!(-1)));
        assert!(invalid(
            "managerChoice",
            json!({ "agentId": "agent-worker" })
        ));
    }
}
