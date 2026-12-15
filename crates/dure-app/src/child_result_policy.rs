//! How a parent hears about a child Run. The parent that started a Run is
//! told about each of the child's outcomes; a Run's policy narrows which of
//! them it is told about. The policy belongs to the Run, so it can change
//! while the child works, and a Run without one is reported in full.

use serde::{Deserialize, Serialize};

use crate::{DomainStoreErrorV1, OperationIdV1};

pub const CHILD_RESULT_POLICY_SCHEMA_VERSION_V1: u16 = 1;

/// Which of a child's outcomes its parent is told about.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildResultNotifyV1 {
    /// Every outcome: each finished turn, and everything `Attention` covers.
    #[default]
    All,
    /// Only what needs the parent: a request for input or approval, an
    /// error, an exit or a stop. Finished turns are not reported.
    Attention,
    /// Nothing.
    None,
}

impl ChildResultNotifyV1 {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Attention => "attention",
            Self::None => "none",
        }
    }
}

/// What a child did that its parent is told about. A Chat parent's notice
/// records it ([`crate::ChildResultNoticeV1`]), so a new outcome needs a
/// store schema that older backends don't open.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildOutcomeV1 {
    TurnCompleted,
    InputRequired,
    /// A dialog the child's program shows in its terminal, which its
    /// provider never asked about. It is answered in that terminal; prompts
    /// sent to the child wait until it closes.
    DialogOpen,
    /// Unsent text at the child's prompt has held the prompts sent to it
    /// long enough, or held enough of them. Only a person can send or clear
    /// it in that terminal; prompts sent to the child wait until then.
    HeldPrompts,
    ApprovalRequired,
    Error,
    Exited,
    /// A chat child's provider ended outside a stop. Its runtime stays, and
    /// a resume starts the provider again on the same conversation, so the
    /// Run goes on. Clients read it as `exited`, as they read a terminal
    /// whose provider exited.
    SessionEnded,
    Stopped,
}

impl ChildOutcomeV1 {
    pub fn ends_run(self) -> bool {
        matches!(self, Self::Exited | Self::Stopped)
    }

    /// Whether the parent has to act on it: everything but a finished turn.
    pub fn needs_attention(self) -> bool {
        self != Self::TurnCompleted
    }

    /// Whether it is a wait in the child's terminal that the Host raises
    /// after the turn before it ended. That turn is still the parent's
    /// answer, so the parent hears it first.
    pub fn follows_a_turn(self) -> bool {
        matches!(self, Self::DialogOpen | Self::HeldPrompts)
    }

    /// Whether a parent told under this policy hears about it.
    pub fn reported_under(self, notify: ChildResultNotifyV1) -> bool {
        match notify {
            ChildResultNotifyV1::All => true,
            ChildResultNotifyV1::Attention => self.needs_attention(),
            ChildResultNotifyV1::None => false,
        }
    }

    /// What became of the child, in a few words after its name.
    pub fn phrase(self) -> &'static str {
        match self {
            Self::TurnCompleted => "finished a turn",
            Self::InputRequired => "needs input",
            Self::DialogOpen => "has a dialog open",
            Self::HeldPrompts => "has unsent text holding messages",
            Self::ApprovalRequired => "needs approval",
            Self::Error => "stopped on an error",
            Self::Exited => "exited",
            Self::SessionEnded => "ended its session",
            Self::Stopped => "was stopped",
        }
    }

    /// The state clients read: an ended chat session reads as `exited`.
    pub fn code(self) -> &'static str {
        match self {
            Self::TurnCompleted => "turn_completed",
            Self::InputRequired => "input_required",
            Self::DialogOpen => "dialog_open",
            Self::HeldPrompts => "held_prompts",
            Self::ApprovalRequired => "approval_required",
            Self::Error => "error",
            Self::Exited | Self::SessionEnded => "exited",
            Self::Stopped => "stopped",
        }
    }
}

/// A Run's recorded policy. A Run with no record uses the default.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChildResultPolicyV1 {
    pub schema_version: u16,
    pub operation_id: OperationIdV1,
    pub notify: ChildResultNotifyV1,
    pub updated_at_ms: i64,
}

impl ChildResultPolicyV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != CHILD_RESULT_POLICY_SCHEMA_VERSION_V1 {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "schemaVersion",
                reason: "must be 1".into(),
            });
        }
        if self.updated_at_ms < 0 {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "updatedAtMs",
                reason: "must be nonnegative".into(),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_policy_names_its_mode_on_the_wire_and_defaults_to_every_outcome() {
        assert_eq!(ChildResultNotifyV1::default(), ChildResultNotifyV1::All);
        for (mode, wire) in [
            (ChildResultNotifyV1::All, "all"),
            (ChildResultNotifyV1::Attention, "attention"),
            (ChildResultNotifyV1::None, "none"),
        ] {
            assert_eq!(mode.as_str(), wire);
            assert_eq!(serde_json::to_value(mode).unwrap(), json!(wire));
            assert_eq!(
                serde_json::from_value::<ChildResultNotifyV1>(json!(wire)).unwrap(),
                mode
            );
        }
        assert!(serde_json::from_value::<ChildResultNotifyV1>(json!("final")).is_err());
    }

    #[test]
    fn a_policy_record_is_strict() {
        let record = json!({
            "schemaVersion": 1,
            "operationId": "operation-1",
            "notify": "attention",
            "updatedAtMs": 5,
        });
        let policy: ChildResultPolicyV1 = serde_json::from_value(record.clone()).unwrap();
        assert!(policy.validate().is_ok());
        assert_eq!(serde_json::to_value(&policy).unwrap(), record);
        let mut unknown = record.clone();
        unknown["extra"] = json!(true);
        assert!(serde_json::from_value::<ChildResultPolicyV1>(unknown).is_err());
        let invalid = |field: &str, value| {
            let mut changed = record.clone();
            changed[field] = value;
            serde_json::from_value::<ChildResultPolicyV1>(changed)
                .unwrap()
                .validate()
                .is_err()
        };
        assert!(invalid("schemaVersion", json!(2)));
        assert!(invalid("updatedAtMs", json!(-1)));
    }
}
