use std::future::Future;
use std::time::Duration;

use dure_backend_client::local_stream::{LocalStream, other_end_left};
use tokio::sync::OwnedSemaphorePermit;
use tokio::time::{sleep, timeout};

use crate::{
    account_usage, agent_conversation_api, agent_spawn_discard, agent_start, client_link,
    client_outbox, folder_questions, signed_folder_trust, storage_api,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ResponseDeadlineAction {
    CancelOperation,
    /// As `CancelOperation`, and also once the client that asked has closed its
    /// connection: for long reading whose answer nobody else takes. A remote
    /// client's connection is its gateway's, which stays until it is answered.
    CancelWithClient,
    FinishJournaledOperation,
}

/// How often a running operation that ends with its client looks for it.
const CLIENT_CHECK_INTERVAL: Duration = Duration::from_millis(500);

/// Waits until the client at the other end of `stream` has closed it. One that
/// only finished sending, as the gateway does after its request, is still there.
pub(super) async fn client_gone(stream: &LocalStream) {
    while !other_end_left(stream).await {
        sleep(CLIENT_CHECK_INTERVAL).await;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct RequestExecutionPolicy {
    response_deadline: Duration,
    action: ResponseDeadlineAction,
}

impl RequestExecutionPolicy {
    /// The same policy for a client that waits no longer than `limit`.
    pub(super) fn within(mut self, limit: Duration) -> Self {
        self.response_deadline = self.response_deadline.min(limit);
        self
    }
}

#[derive(Debug)]
pub(super) enum RequestExecutionOutcome<T> {
    Completed(T),
    ResponseDeadlineExceeded,
    /// Nobody is left to answer.
    ClientGone,
    WorkerFailed,
}

pub(super) fn policy_for(
    operation: &str,
    request_deadline: Duration,
    workflow_deadline: Duration,
) -> RequestExecutionPolicy {
    match operation {
        crate::agent_spawn_preview::suggest::OPERATION => RequestExecutionPolicy {
            response_deadline: request_deadline,
            action: ResponseDeadlineAction::CancelWithClient,
        },
        // Measuring every checkout's build output outlasts an ordinary request
        // on a busy host, and only one client at a time may ask for it.
        storage_api::INSPECT_OPERATION => RequestExecutionPolicy {
            response_deadline: workflow_deadline,
            action: ResponseDeadlineAction::CancelWithClient,
        },
        // So may removing a batch of worktrees.
        "dispatch.stop.preview"
        | agent_conversation_api::INTERRUPT_TURN_OPERATION
        | storage_api::RECLAIM_OPERATION => RequestExecutionPolicy {
            response_deadline: workflow_deadline,
            action: ResponseDeadlineAction::CancelOperation,
        },
        // A computer's outbox read may wait for a first entry before it
        // answers, and a consent's ask waits for the person at the system's
        // prompt, so each has that much longer than an ordinary request.
        client_link::CONSENT_WAIT => RequestExecutionPolicy {
            response_deadline: request_deadline.saturating_add(client_link::PROMPT_WAIT),
            action: ResponseDeadlineAction::CancelOperation,
        },
        client_outbox::READ => RequestExecutionPolicy {
            response_deadline: request_deadline.saturating_add(client_outbox::READ_WAIT),
            action: ResponseDeadlineAction::CancelOperation,
        },
        // A usage refresh waits for its round that long, and then answers
        // that the round has not ended.
        account_usage::REFRESH_OPERATION => RequestExecutionPolicy {
            response_deadline: request_deadline.saturating_add(account_usage::REFRESH_DEADLINE),
            action: ResponseDeadlineAction::CancelOperation,
        },
        // Where a start may run is asked of Git, GitHub and the provider, and
        // is answered as unknown after that long.
        agent_start::CHOOSE_PLACE | agent_start::CLOUD_OFFER => RequestExecutionPolicy {
            response_deadline: request_deadline.saturating_add(agent_start::CHOOSE_PLACE_CHECKS),
            action: ResponseDeadlineAction::CancelOperation,
        },
        "workflow.delegate_once"
        | "browser.resource"
        | "dispatch.stop.apply"
        | "agent_spawn.start"
        | "agent_spawn.apply"
        | agent_spawn_discard::OPERATION
        | folder_questions::SETTLE
        | signed_folder_trust::GIVE
        | signed_folder_trust::GIVE_PROJECTS
        | signed_folder_trust::TAKE_BACK
        | "agent_runtime.native_rehost.reconcile"
        | "agent_runtime.native_resume.publish"
        | "agent_runtime.project_move.apply.v1"
        | "agent_runtime.transition"
        | crate::agent_compaction::hand_off::OPERATION
        | "agent_runtime.hibernate"
        | "agent_runtime.wake"
        | "agent_runtime.stop"
        | "agent_runtime.remove"
        | agent_conversation_api::RECOVER_OPERATION
        | agent_conversation_api::START_TURN_OPERATION
        | agent_conversation_api::CONTINUE_TURN_OPERATION
        | agent_conversation_api::STEER_TURN_OPERATION
        | agent_conversation_api::ENQUEUE_TURN_OPERATION
        | agent_conversation_api::DELIVER_INPUT_OPERATION
        | agent_conversation_api::CANCEL_QUEUED_TURN_OPERATION
        | agent_conversation_api::ANSWER_PENDING_OPERATION => RequestExecutionPolicy {
            response_deadline: workflow_deadline,
            action: ResponseDeadlineAction::FinishJournaledOperation,
        },
        // The desktop serves one request at a time. Allow the bounded
        // queue to drain but skip requests whose clients have left.
        operation if crate::apps::operation(operation) => RequestExecutionPolicy {
            response_deadline: workflow_deadline,
            action: ResponseDeadlineAction::CancelWithClient,
        },
        _ => RequestExecutionPolicy {
            response_deadline: request_deadline,
            action: ResponseDeadlineAction::CancelOperation,
        },
    }
}

/// The longest response deadline `policy_for` can assign. A relay that
/// forwards requests without reading their operation must allow this long, or
/// it reports a failure for work the backend is still allowed to finish.
pub(super) fn longest_response_deadline(
    request_deadline: Duration,
    workflow_deadline: Duration,
) -> Duration {
    request_deadline.max(workflow_deadline)
}

/// Runs `operation` under `policy`. `client_gone` completes once the client that
/// asked has gone; a caller inside this process never goes.
pub(super) async fn execute<F, T>(
    policy: RequestExecutionPolicy,
    permit: OwnedSemaphorePermit,
    client_gone: impl Future<Output = ()>,
    operation: F,
) -> RequestExecutionOutcome<T>
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    match policy.action {
        ResponseDeadlineAction::CancelOperation | ResponseDeadlineAction::CancelWithClient => {
            let ends_with_client = policy.action == ResponseDeadlineAction::CancelWithClient;
            let outcome = tokio::select! {
                result = timeout(policy.response_deadline, operation) => match result {
                    Ok(result) => RequestExecutionOutcome::Completed(result),
                    Err(_) => RequestExecutionOutcome::ResponseDeadlineExceeded,
                },
                () = client_gone, if ends_with_client => RequestExecutionOutcome::ClientGone,
            };
            drop(permit);
            outcome
        }
        ResponseDeadlineAction::FinishJournaledOperation => {
            let worker = tokio::spawn(async move {
                let result = operation.await;
                drop(permit);
                result
            });
            match timeout(policy.response_deadline, worker).await {
                Ok(Ok(result)) => RequestExecutionOutcome::Completed(result),
                Ok(Err(_)) => RequestExecutionOutcome::WorkerFailed,
                Err(_) => RequestExecutionOutcome::ResponseDeadlineExceeded,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::pending;
    use std::sync::Arc;

    use tokio::io::AsyncWriteExt;
    use tokio::sync::{Semaphore, oneshot};

    use super::*;

    /// A computer's outbox read may wait 25 s for a first entry, so it has an
    /// ordinary request's 20 s and those 25 s: 45 s, inside what the gateway
    /// relays.
    #[test]
    fn an_outbox_read_has_its_wait_beyond_an_ordinary_deadline() {
        let request = Duration::from_secs(20);
        let workflow = Duration::from_secs(180);
        let read = policy_for(client_outbox::READ, request, workflow);
        assert_eq!(read.response_deadline, Duration::from_secs(45));
        assert_eq!(read.action, ResponseDeadlineAction::CancelOperation);
        assert!(read.response_deadline <= longest_response_deadline(request, workflow));
        assert_eq!(
            policy_for(client_outbox::SEND, request, workflow).response_deadline,
            request
        );
    }

    /// A usage refresh may wait 60 s for its round, so it has an ordinary
    /// request's 20 s and those 60 s: its `unreachable` answer always comes
    /// before the request's deadline, inside what the gateway relays.
    #[test]
    fn a_usage_refresh_has_its_wait_beyond_an_ordinary_deadline() {
        let request = Duration::from_secs(20);
        let workflow = Duration::from_secs(180);
        let refresh = policy_for(account_usage::REFRESH_OPERATION, request, workflow);
        assert_eq!(refresh.response_deadline, Duration::from_secs(80));
        assert!(refresh.response_deadline > account_usage::REFRESH_DEADLINE);
        assert_eq!(refresh.action, ResponseDeadlineAction::CancelOperation);
        assert!(refresh.response_deadline <= longest_response_deadline(request, workflow));
    }

    #[test]
    fn choosing_a_place_answers_before_its_request_ends() {
        let request = Duration::from_secs(20);
        let workflow = Duration::from_secs(180);
        for operation in [agent_start::CHOOSE_PLACE, agent_start::CLOUD_OFFER] {
            let choose = policy_for(operation, request, workflow);
            assert!(choose.response_deadline > agent_start::CHOOSE_PLACE_CHECKS);
            assert!(choose.response_deadline <= longest_response_deadline(request, workflow));
        }
    }

    #[test]
    fn waiting_for_consent_has_the_prompts_wait_beyond_an_ordinary_deadline() {
        let request = Duration::from_secs(20);
        let workflow = Duration::from_secs(180);
        let wait = policy_for(client_link::CONSENT_WAIT, request, workflow);
        assert_eq!(wait.response_deadline, Duration::from_secs(140));
        assert_eq!(wait.action, ResponseDeadlineAction::CancelOperation);
        assert!(wait.response_deadline <= longest_response_deadline(request, workflow));
        for quick in [client_link::CONSENT_ASK, client_link::CONSENT_PUT] {
            assert_eq!(
                policy_for(quick, request, workflow).response_deadline,
                request
            );
        }
    }

    #[test]
    fn queued_mail_reads_can_wait_for_the_desktop_only_while_the_agent_is_listening() {
        let request = Duration::from_secs(20);
        let workflow = Duration::from_secs(180);
        for operation in ["apps.read", "apps.search"] {
            let policy = policy_for(operation, request, workflow);
            assert_eq!(policy.action, ResponseDeadlineAction::CancelWithClient);
            assert_eq!(policy.response_deadline, workflow);
        }
    }

    #[test]
    fn the_longest_response_deadline_bounds_every_policy() {
        let longest = longest_response_deadline(Duration::from_secs(20), Duration::from_secs(180));
        assert_eq!(longest, Duration::from_secs(180));
        for operation in [
            "backend.ping",
            "agent_spawn.preview",
            "agent_spawn.apply",
            "dispatch.stop.preview",
            agent_conversation_api::READ_OPERATION,
            agent_conversation_api::INTERRUPT_TURN_OPERATION,
        ] {
            assert!(
                policy_for(operation, Duration::from_secs(20), Duration::from_secs(180))
                    .response_deadline
                    <= longest,
                "{operation}",
            );
        }
    }

    #[test]
    fn conversation_mutations_use_the_workflow_response_deadline() {
        for operation in [
            agent_conversation_api::RECOVER_OPERATION,
            agent_conversation_api::START_TURN_OPERATION,
            agent_conversation_api::CONTINUE_TURN_OPERATION,
            agent_conversation_api::STEER_TURN_OPERATION,
            agent_conversation_api::ENQUEUE_TURN_OPERATION,
            agent_conversation_api::DELIVER_INPUT_OPERATION,
            agent_conversation_api::CANCEL_QUEUED_TURN_OPERATION,
            agent_conversation_api::ANSWER_PENDING_OPERATION,
            agent_conversation_api::INTERRUPT_TURN_OPERATION,
        ] {
            assert_eq!(
                policy_for(operation, Duration::from_secs(20), Duration::from_secs(180))
                    .response_deadline,
                Duration::from_secs(180),
            );
        }
        assert_eq!(
            policy_for(
                agent_conversation_api::READ_OPERATION,
                Duration::from_secs(20),
                Duration::from_secs(180),
            )
            .response_deadline,
            Duration::from_secs(20),
        );
    }

    #[test]
    fn dispatch_stop_separates_preview_from_journaled_apply() {
        let preview = policy_for(
            "dispatch.stop.preview",
            Duration::from_secs(20),
            Duration::from_secs(180),
        );
        assert_eq!(preview.response_deadline, Duration::from_secs(180));
        assert_eq!(preview.action, ResponseDeadlineAction::CancelOperation);

        let apply = policy_for(
            "dispatch.stop.apply",
            Duration::from_secs(20),
            Duration::from_secs(180),
        );
        assert_eq!(apply.response_deadline, Duration::from_secs(180));
        assert_eq!(
            apply.action,
            ResponseDeadlineAction::FinishJournaledOperation,
        );
    }

    #[test]
    fn journaled_effect_operations_finish_after_the_response_deadline() {
        for operation in [
            "workflow.delegate_once",
            "browser.resource",
            "dispatch.stop.apply",
            "agent_spawn.apply",
            agent_spawn_discard::OPERATION,
            folder_questions::SETTLE,
            signed_folder_trust::GIVE,
            signed_folder_trust::GIVE_PROJECTS,
            signed_folder_trust::TAKE_BACK,
            "agent_runtime.native_rehost.reconcile",
            "agent_runtime.native_resume.publish",
            "agent_runtime.project_move.apply.v1",
            "agent_runtime.transition",
            "agent_runtime.hibernate",
            "agent_runtime.wake",
            "agent_runtime.stop",
            "agent_runtime.remove",
            agent_conversation_api::RECOVER_OPERATION,
            agent_conversation_api::START_TURN_OPERATION,
            agent_conversation_api::CONTINUE_TURN_OPERATION,
            agent_conversation_api::STEER_TURN_OPERATION,
            agent_conversation_api::ENQUEUE_TURN_OPERATION,
            agent_conversation_api::DELIVER_INPUT_OPERATION,
            agent_conversation_api::CANCEL_QUEUED_TURN_OPERATION,
            agent_conversation_api::ANSWER_PENDING_OPERATION,
        ] {
            assert_eq!(
                policy_for(operation, Duration::from_secs(20), Duration::from_secs(180)),
                RequestExecutionPolicy {
                    response_deadline: Duration::from_secs(180),
                    action: ResponseDeadlineAction::FinishJournaledOperation,
                },
                "{operation}",
            );
        }
        assert_eq!(
            policy_for(
                agent_conversation_api::INTERRUPT_TURN_OPERATION,
                Duration::from_secs(20),
                Duration::from_secs(180),
            )
            .action,
            ResponseDeadlineAction::CancelOperation,
        );
    }

    /// The gateway closes its sending half once it has passed the request on, and
    /// still relays the answer. Only a full close means nobody is left.
    #[tokio::test]
    async fn an_operation_that_ends_with_its_client_outlives_a_half_close() {
        let (mut client, server) = crate::fixture_stream::pair().await;
        let slots = Arc::new(Semaphore::new(1));
        let permit = Arc::clone(&slots).try_acquire_owned().unwrap();
        let (operation_tx, operation_rx) = oneshot::channel::<()>();
        let policy = policy_for(
            storage_api::INSPECT_OPERATION,
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let mut response = tokio::spawn(async move {
            execute(policy, permit, client_gone(&server), async move {
                let _ = operation_rx.await;
            })
            .await
        });
        client.shutdown().await.unwrap();
        assert!(
            timeout(CLIENT_CHECK_INTERVAL * 3, &mut response)
                .await
                .is_err(),
            "a client that still reads is waited for",
        );
        drop(client);
        assert!(matches!(
            response.await.unwrap(),
            RequestExecutionOutcome::ClientGone,
        ));
        assert!(operation_tx.is_closed(), "the operation was dropped");
        assert_eq!(slots.available_permits(), 1);
    }

    /// Other requests finish even for a client that sends one and leaves.
    #[tokio::test]
    async fn an_ordinary_operation_finishes_without_its_client() {
        let (client, server) = crate::fixture_stream::pair().await;
        drop(client);
        let permit = Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap();
        let policy = policy_for(
            "agent.list",
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        let outcome = execute(policy, permit, client_gone(&server), async {
            sleep(CLIENT_CHECK_INTERVAL * 2).await;
        })
        .await;
        assert!(matches!(outcome, RequestExecutionOutcome::Completed(())));
    }

    #[tokio::test]
    async fn finish_after_response_deadline_keeps_operation_and_capacity_alive() {
        let slots = Arc::new(Semaphore::new(1));
        let permit = Arc::clone(&slots).try_acquire_owned().unwrap();
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let (finished_tx, finished_rx) = oneshot::channel();
        let policy = policy_for(
            agent_conversation_api::CONTINUE_TURN_OPERATION,
            Duration::from_millis(10),
            Duration::from_millis(10),
        );

        let response = tokio::spawn(execute(policy, permit, pending(), async move {
            started_tx.send(()).unwrap();
            release_rx.await.unwrap();
            finished_tx.send(()).unwrap();
        }));
        started_rx.await.unwrap();

        assert!(matches!(
            response.await.unwrap(),
            RequestExecutionOutcome::ResponseDeadlineExceeded,
        ));
        assert_eq!(
            slots.available_permits(),
            0,
            "the admitted operation must retain capacity until it completes",
        );

        release_tx.send(()).unwrap();
        timeout(Duration::from_secs(1), finished_rx)
            .await
            .expect("detached operation did not finish")
            .unwrap();
        let returned = timeout(Duration::from_secs(1), slots.acquire())
            .await
            .expect("detached operation did not return capacity")
            .unwrap();
        drop(returned);
        assert_eq!(slots.available_permits(), 1);
    }

    #[tokio::test]
    async fn dropping_the_response_waiter_does_not_cancel_journaled_work() {
        let slots = Arc::new(Semaphore::new(1));
        let permit = Arc::clone(&slots).try_acquire_owned().unwrap();
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let (finished_tx, finished_rx) = oneshot::channel();
        let policy = RequestExecutionPolicy {
            response_deadline: Duration::from_secs(60),
            action: ResponseDeadlineAction::FinishJournaledOperation,
        };
        let response = tokio::spawn(execute(policy, permit, pending(), async move {
            started_tx.send(()).unwrap();
            release_rx.await.unwrap();
            finished_tx.send(()).unwrap();
        }));
        started_rx.await.unwrap();

        response.abort();
        assert!(response.await.unwrap_err().is_cancelled());
        assert_eq!(slots.available_permits(), 0);

        release_tx.send(()).unwrap();
        timeout(Duration::from_secs(1), finished_rx)
            .await
            .expect("operation was tied to the response waiter")
            .unwrap();
        let returned = timeout(Duration::from_secs(1), slots.acquire())
            .await
            .expect("detached operation did not return capacity")
            .unwrap();
        drop(returned);
    }
}
