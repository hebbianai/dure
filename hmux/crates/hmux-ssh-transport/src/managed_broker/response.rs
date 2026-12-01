use super::{RemoteManagedRehostError, RemoteManagedStopError};
use crate::catalog::exchange::ExchangeError;
use crate::{CatalogError, ChannelCompletion, SshTransportError};

fn before_answer<E>(
    error: CatalogError,
    unavailable: fn(String) -> E,
    unknown: fn(String) -> E,
) -> E {
    // Only a missing/non-executable command before any answer proves the
    // helper could not run. Other failures may follow an admitted operation.
    let project = if matches!(
        &error,
        CatalogError::CommandFailed(ChannelCompletion {
            exit_status: Some(126 | 127),
            ..
        })
    ) {
        unavailable
    } else {
        unknown
    };
    project(error.to_string())
}

/// Both brokers name an exchange's failures the same way: once the whole
/// request is written, anything short of a receipt leaves the outcome unknown
/// unless the runtime could not run at all.
macro_rules! broker_exchange_error {
    ($($error:ident),+) => {$(
        impl From<CatalogError> for $error {
            fn from(error: CatalogError) -> Self {
                before_answer(error, Self::RuntimeUpdateRequired, Self::OutcomeUnknown)
            }
        }

        impl ExchangeError for $error {
            fn ssh(error: SshTransportError) -> Self {
                Self::Ssh(error)
            }

            fn request(detail: String) -> Self {
                Self::Request(detail)
            }

            fn unknown_outcome(detail: String) -> Self {
                Self::OutcomeUnknown(detail)
            }
        }
    )+};
}

broker_exchange_error!(RemoteManagedRehostError, RemoteManagedStopError);

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(error: impl Fn() -> CatalogError) -> [&'static str; 2] {
        [
            RemoteManagedRehostError::from(error()).code(),
            RemoteManagedStopError::from(error()).code(),
        ]
    }

    #[test]
    fn every_broker_projects_an_unavailable_command_consistently() {
        for status in [126, 127] {
            assert_eq!(
                codes(|| CatalogError::CommandFailed(ChannelCompletion {
                    exit_status: Some(status),
                    signalled: false,
                    diagnostic: "fixture command unavailable".into(),
                })),
                ["hmux_remote_runtime_update_required"; 2]
            );
        }
    }

    #[test]
    fn incomplete_and_post_answer_failures_remain_unknown() {
        for status in [None, Some(1)] {
            assert!(
                codes(|| CatalogError::CommandFailed(ChannelCompletion {
                    exit_status: status,
                    signalled: false,
                    diagnostic: "fixture command failed".into(),
                }))
                .iter()
                .all(|code| code.ends_with("outcome_unknown"))
            );
        }
        assert!(
            codes(|| CatalogError::Response(
                "the remote command exited with status 127 after answering".into()
            ))
            .iter()
            .all(|code| code.ends_with("outcome_unknown"))
        );
    }
}
