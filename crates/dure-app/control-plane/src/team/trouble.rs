//! Why a team's or the personal workspace's store failed, as the backend's
//! log may say it: a code from the source and the system's number, never the
//! error's words, which can name a path or hold what is stored.

use dure_app::AgentIdV1;
use dure_team_sqlite::StoreError;

use super::host::TeamHostError;
use super::personal::PersonalError;
use crate::BackendDispatchError;
use crate::backend_log::event::{
    AgentId, Reason, SystemCode, SystemRefusal, TeamStep, WorkStep, team_store_failed,
    work_step_failed,
};
use crate::backend_log::record;

/// Records that a team's store failed at `step`.
pub(super) fn record_team_failed(step: TeamStep, error: &impl SystemRefusal) {
    record(team_store_failed(step, error.reason(), error.system_code()));
}

/// Records that `step` of the messages between the person and their agents
/// failed, for `agent` where it is about one.
pub(crate) fn record_work_failed(
    step: WorkStep,
    agent: Option<&AgentIdV1>,
    error: &impl SystemRefusal,
) {
    record(work_step_failed(
        step,
        agent.and_then(AgentId::of),
        error.reason(),
        error.system_code(),
    ));
}

/// Its code is a text from run time, so the log has none for it.
impl SystemRefusal for BackendDispatchError {
    fn system_code(&self) -> Option<SystemCode> {
        None
    }
}

impl SystemRefusal for StoreError {
    fn system_code(&self) -> Option<SystemCode> {
        match self {
            Self::Io(error) => error.system_code(),
            _ => None,
        }
    }

    fn reason(&self) -> Option<Reason> {
        Reason::of(self.code())
    }
}

impl SystemRefusal for TeamHostError {
    fn system_code(&self) -> Option<SystemCode> {
        match self {
            Self::Unopened(error) | Self::Store(error) => error.system_code(),
            Self::Storage(error) => error.system_code(),
            _ => None,
        }
    }

    fn reason(&self) -> Option<Reason> {
        match self {
            Self::Unknown => Reason::of("unknown"),
            Self::Unavailable(_) => Reason::of("unavailable"),
            Self::Unfounded => Reason::of("unfounded"),
            Self::NotThe(_) => Reason::of("other_command"),
            Self::Closed => Reason::of("not_hosted"),
            Self::NoRoute => Reason::of("no_route"),
            Self::TooMany => Reason::of("too_many"),
            Self::Unopened(error) | Self::Store(error) => error.reason(),
            Self::Storage(_) => Reason::of("storage"),
        }
    }
}

impl SystemRefusal for PersonalError {
    fn system_code(&self) -> Option<SystemCode> {
        match self {
            Self::Unopened(error) | Self::Store(error) => error.system_code(),
            Self::Storage(error) => error.system_code(),
            _ => None,
        }
    }

    fn reason(&self) -> Option<Reason> {
        match self {
            Self::Closed => Reason::of("not_hosted"),
            Self::Unavailable(_) => Reason::of("unavailable"),
            Self::Unopened(error) | Self::Store(error) => error.reason(),
            Self::Storage(_) => Reason::of("storage"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ControlPlaneError;

    /// What an error says can name a path or a person; its code and the
    /// system's number can't.
    #[test]
    fn a_failure_is_told_by_its_code_and_the_systems_number_alone() {
        let full = || std::io::Error::from_raw_os_error(libc::ENOSPC);
        let number = Some(SystemCode(libc::ENOSPC));
        let told = |error: &dyn Fn() -> PersonalError| (error().reason(), error().system_code());
        let secret = || "/home/jane/secret".to_string();

        assert_eq!(
            told(&|| PersonalError::Store(StoreError::Io(full()))),
            (Reason::of("io"), number)
        );
        assert_eq!(
            told(&|| PersonalError::Storage(ControlPlaneError::Io(full()))),
            (Reason::of("storage"), number)
        );
        assert_eq!(
            told(&|| PersonalError::Unavailable(secret())),
            (Reason::of("unavailable"), None)
        );
        assert_eq!(
            told(&|| PersonalError::Store(StoreError::Corrupt {
                what: "message",
                why: secret(),
            })),
            (Reason::of("corrupt"), None)
        );
        assert_eq!(
            TeamHostError::Unavailable(secret()).reason(),
            Reason::of("unavailable")
        );
        assert_eq!(
            TeamHostError::Store(StoreError::InUse).reason(),
            Reason::of("in_use")
        );
    }
}
