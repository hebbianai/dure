//! Why a runtime the account switch started has not taken its continuation.

use dure_app::AgentRecoveryStopV1;

use crate::hmux_session_inspection::HmuxSessionInspection;

/// What a runtime the account switch started does instead of taking the
/// continuation, from its Host's typed facts alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TargetWait {
    /// It is starting, or its Host cannot answer yet.
    Starting,
    /// It waits for a person to answer something in its terminal.
    Person,
    /// It runs a turn, so somebody already continued the conversation.
    Working,
    /// Its provider ended, as one that refuses to open the conversation does.
    Exited,
}

impl TargetWait {
    pub(super) fn of(inspection: Option<&HmuxSessionInspection>) -> Self {
        match inspection {
            Some(inspection) if inspection.is_exited_exact() => Self::Exited,
            Some(inspection) if inspection.awaits_person() => Self::Person,
            Some(inspection) if inspection.is_agent_working() => Self::Working,
            _ => Self::Starting,
        }
    }

    /// How the attempt stops, or `None` while it keeps the continuation.
    /// `expired` is a start that took longer than
    /// [`super::NATIVE_TARGET_READY_TIMEOUT_MS`]; a person's answer has no such bound.
    pub(super) fn ends(self, expired: bool) -> Option<AgentRecoveryStopV1> {
        let failed = |code: &str| AgentRecoveryStopV1::Failed { code: code.into() };
        match self {
            Self::Exited => Some(failed("agent_recovery_target_exited")),
            Self::Person => None,
            Self::Working => expired.then_some(AgentRecoveryStopV1::Superseded),
            Self::Starting => expired.then(|| failed("agent_recovery_target_not_ready")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_start_is_bounded_and_only_a_failure_is_recorded_as_one() {
        let failed = |code: &str| Some(AgentRecoveryStopV1::Failed { code: code.into() });
        for (wait, starting, expired) in [
            (
                TargetWait::Starting,
                None,
                failed("agent_recovery_target_not_ready"),
            ),
            // A person may answer long after the start's bound.
            (TargetWait::Person, None, None),
            // The conversation goes on; a prompt to continue it is too late.
            (
                TargetWait::Working,
                None,
                Some(AgentRecoveryStopV1::Superseded),
            ),
            (
                TargetWait::Exited,
                failed("agent_recovery_target_exited"),
                failed("agent_recovery_target_exited"),
            ),
        ] {
            assert_eq!(wait.ends(false), starting, "{wait:?}");
            assert_eq!(wait.ends(true), expired, "{wait:?}");
        }
        assert_eq!(TargetWait::of(None), TargetWait::Starting);
    }
}
