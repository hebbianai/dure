//! Asks Hmux to stop one exact session until it knows how that stop ended.

use hmux_client::{
    ClientError, MANAGED_STOP_OUTCOME_UNKNOWN_CODE, ManagedSessionStopper, ManagedStopReceipt,
    ManagedStopRequest,
};
use tokio::task::JoinError;
use tokio::time::{Duration, Instant, sleep};

/// How long an unknown stop is asked again. One attempt waits for the Host's
/// receipt and for its exit, up to 8 s on a Host that answers late, so this
/// outlasts one and leaves room for another (#3702). Callers hold the Agent's
/// operation lock meanwhile: with that last attempt it stays under the 20 s
/// that a read of the same Agent waits.
pub(crate) const OUTCOME_TIMEOUT: Duration = Duration::from_secs(10);
const RETRY_INTERVAL: Duration = Duration::from_millis(25);

/// Repeats `request`, which Hmux reconciles by its stop ID, while its outcome
/// is unknown. The last answer is returned once the time is up.
pub(crate) async fn stop_until_known(
    stopper: ManagedSessionStopper,
    request: ManagedStopRequest,
) -> Result<Result<ManagedStopReceipt, ClientError>, JoinError> {
    stop_within(OUTCOME_TIMEOUT, stopper, request).await
}

/// [`stop_until_known`], given up after `timeout`. An attempt under way is
/// always waited for, however late its Host answers.
pub(crate) async fn stop_within(
    timeout: Duration,
    stopper: ManagedSessionStopper,
    request: ManagedStopRequest,
) -> Result<Result<ManagedStopReceipt, ClientError>, JoinError> {
    let deadline = Instant::now() + timeout;
    loop {
        let (stopper, request) = (stopper.clone(), request.clone());
        let answer = tokio::task::spawn_blocking(move || stopper.stop(request)).await?;
        match &answer {
            Err(error)
                if error.code() == MANAGED_STOP_OUTCOME_UNKNOWN_CODE
                    && Instant::now() < deadline =>
            {
                sleep(RETRY_INTERVAL).await;
            }
            _ => return Ok(answer),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture_executable::write_fixture_executable;
    use hmux_client::{
        MANAGED_STOP_BROKER_SUBCOMMAND, MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND,
        ManagedStopBrokerResponse, ManagedStopOutcome,
    };
    use std::path::Path;

    fn request() -> ManagedStopRequest {
        ManagedStopRequest::new("stop-1", "session-1", "workspace-1")
            .and_then(|request| {
                request.with_expected_fence("local-user", "runner-1", 1, "host-1", "terminal-1")
            })
            .unwrap()
    }

    fn write_answer(path: &Path, response: &ManagedStopBrokerResponse) {
        let payload = serde_json::to_vec(response).unwrap();
        let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
        frame.extend(payload);
        std::fs::write(path, frame).unwrap();
    }

    /// A broker whose stop runs `stop`, and which holds no earlier intent.
    fn stopper(root: &Path, stop: &str) -> ManagedSessionStopper {
        let runtime = root.join("hmux-runtime");
        write_answer(
            &root.join("reconcile"),
            &ManagedStopBrokerResponse::refused("hmux_managed_stop_intent_not_found", "none"),
        );
        write_answer(
            &root.join("stopped"),
            &ManagedStopBrokerResponse::Completed(Box::new(
                ManagedStopReceipt::from_request(
                    &request(),
                    ManagedStopOutcome::Stopped,
                    "stopped",
                )
                .unwrap(),
            )),
        );
        write_fixture_executable(
            &runtime,
            format!(
                "#!/bin/sh\ncd '{}' || exit 64\ncat >/dev/null\ncase \"$2\" in\n  \
                 {MANAGED_STOP_RECONCILE_BROKER_SUBCOMMAND}) exec cat reconcile ;;\n  \
                 {MANAGED_STOP_BROKER_SUBCOMMAND}) printf x >>calls; {stop} ;;\n  \
                 *) exit 64 ;;\nesac\n",
                root.display()
            ),
        );
        ManagedSessionStopper::new(runtime, root).with_discovery_root(root)
    }

    /// A Host that answers late uses up a whole attempt, 6 s here, before the
    /// stop is known (#3702).
    #[tokio::test]
    async fn a_stop_known_only_after_a_slow_attempt_is_not_given_up() {
        let root = tempfile::tempdir().unwrap();
        let stopper = stopper(
            root.path(),
            "[ -e late ] && exec cat stopped; : >late; sleep 6; exit 75",
        );

        let receipt = stop_until_known(stopper, request()).await.unwrap().unwrap();

        assert_eq!(receipt.outcome(), ManagedStopOutcome::Stopped);
        assert_eq!(std::fs::read(root.path().join("calls")).unwrap(), b"xx");
    }

    #[tokio::test]
    async fn a_stop_that_stays_unknown_says_so_once_its_time_is_up() {
        let root = tempfile::tempdir().unwrap();
        let stopper = stopper(root.path(), "exit 75");

        // On Windows the runtime's stand-in takes longer to start than this.
        let time = if cfg!(windows) { 10_000 } else { 200 };
        let error = stop_within(Duration::from_millis(time), stopper, request())
            .await
            .unwrap()
            .unwrap_err();

        assert_eq!(error.code(), MANAGED_STOP_OUTCOME_UNKNOWN_CODE);
        assert!(std::fs::read(root.path().join("calls")).unwrap().len() > 1);
    }

    #[tokio::test]
    async fn a_refused_stop_is_not_asked_again() {
        let root = tempfile::tempdir().unwrap();
        write_answer(
            &root.path().join("refused"),
            &ManagedStopBrokerResponse::refused("hmux_managed_stop_fence_mismatch", "retained"),
        );
        let stopper = stopper(root.path(), "exec cat refused");

        let error = stop_until_known(stopper, request())
            .await
            .unwrap()
            .unwrap_err();

        assert!(error.is_definitive_managed_stop_refusal());
        assert_eq!(std::fs::read(root.path().join("calls")).unwrap(), b"x");
    }
}
