use std::cell::Cell;
use std::future::Future;
use std::time::Duration;

use dure_backend_client::local_stream::{LocalStream, other_end_left};
use tokio::sync::OwnedSemaphorePermit;
use tokio::time::{sleep, timeout};

use crate::agent_operation_lock::{AgentWait, Holder};
use crate::backend_log::event::{AgentId, RequestStep};
use crate::{
    account_usage, agent_compaction, agent_conversation_api, agent_spawn_discard, agent_start,
    client_link, client_outbox, folder_questions, project_accounts, signed_folder_trust,
    storage_api,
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
    ResponseDeadlineExceeded(Option<Deadline>),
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
        // Measuring every checkout's build output or provider conversation
        // folders outlasts an ordinary request on a busy host, and only one
        // client at a time may ask for it.
        storage_api::INSPECT_OPERATION | storage_api::CONVERSATIONS_INSPECT_OPERATION => {
            RequestExecutionPolicy {
                response_deadline: workflow_deadline,
                action: ResponseDeadlineAction::CancelWithClient,
            }
        }
        // So may removing a batch of worktrees or a project's old conversations.
        "dispatch.stop.preview"
        | agent_conversation_api::INTERRUPT_TURN_OPERATION
        | storage_api::RECLAIM_OPERATION
        | storage_api::CONVERSATIONS_REMOVE_OPERATION => RequestExecutionPolicy {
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
        | crate::agent_start_queue::START_NOW_OPERATION
        | "agent_spawn.apply"
        | agent_spawn_discard::OPERATION
        | folder_questions::SETTLE
        | signed_folder_trust::GIVE
        | signed_folder_trust::GIVE_PROJECTS
        | signed_folder_trust::TAKE_BACK
        | project_accounts::KEEP_SET
        | project_accounts::SET
        | project_accounts::CLEAR
        | "agent_runtime.native_rehost.reconcile"
        | "agent_runtime.native_resume.publish"
        | "agent_runtime.project_move.apply.v1"
        | "agent_runtime.transition"
        | crate::pull_requests::review::READER
        | crate::pull_requests::review::REVIEW
        | crate::pull_requests::review::ANSWER
        | crate::pull_requests::review::PERSON_ANSWER
        | crate::agent_compaction::hand_off::OPERATION
        | "agent_runtime.hibernate"
        | "agent_runtime.wake"
        | "agent_runtime.stop"
        | "agent_runtime.remove"
        | agent_compaction::handover::OPERATION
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

#[derive(Debug)]
struct Pending {
    step: RequestStep,
    lock: Option<AgentWait>,
}

#[derive(Debug)]
pub(super) struct Deadline {
    pub(super) step: RequestStep,
    pub(super) agent: Option<AgentId>,
    pub(super) holder: Option<Holder>,
}

impl Pending {
    fn at_deadline(self) -> Deadline {
        Deadline {
            step: self.step,
            agent: self.lock.as_ref().and_then(|wait| AgentId::of(&wait.agent)),
            holder: self.lock.and_then(|wait| wait.holder()),
        }
    }
}

tokio::task_local! {
    static STEP: Cell<Option<Pending>>;
}

pub(super) async fn during_agent_lock<T>(wait: AgentWait, work: impl Future<Output = T>) -> T {
    track(
        Pending {
            step: RequestStep::AgentLock,
            lock: Some(wait),
        },
        work,
    )
    .await
}

pub(super) async fn during<T>(step: RequestStep, work: impl Future<Output = T>) -> T {
    track(Pending { step, lock: None }, work).await
}

/// Name one sequential read until it completes. Include any inner timeout
/// in `work`: dropping this future leaves the step for the request deadline.
async fn track<T>(step: Pending, work: impl Future<Output = T>) -> T {
    let previous = STEP.try_with(|current| current.replace(Some(step)));
    let result = work.await;
    if let Ok(previous) = previous {
        STEP.with(|current| current.set(previous));
    }
    result
}

/// The deadline covers the opening snapshot of a subscription just as it
/// covers a single response. Only the subsequent stream outlives the timer.
pub(super) async fn with_deadline<T>(
    limit: Duration,
    operation: impl Future<Output = T>,
) -> Result<T, Option<Deadline>> {
    STEP.scope(Cell::new(None), async {
        timeout(limit, operation)
            .await
            .map_err(|_| STEP.with(Cell::take).map(Pending::at_deadline))
    })
    .await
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
                result = with_deadline(policy.response_deadline, operation) => match result {
                    Ok(result) => RequestExecutionOutcome::Completed(result),
                    Err(deadline) => RequestExecutionOutcome::ResponseDeadlineExceeded(deadline),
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
                Err(_) => RequestExecutionOutcome::ResponseDeadlineExceeded(None),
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

    const REQUEST: Duration = Duration::from_secs(20);
    const WORKFLOW: Duration = Duration::from_secs(180);

    fn policy(operation: &str) -> RequestExecutionPolicy {
        policy_for(operation, REQUEST, WORKFLOW)
    }

    #[tokio::test(start_paused = true)]
    async fn a_queued_inspection_reports_the_holder_at_the_deadline() {
        use crate::agent_operation_lock::AgentOperationLocks;
        let locks = AgentOperationLocks::default();
        let agent = dure_app::AgentIdV1::new("private-name").unwrap();
        let first = locks.try_acquire(&agent).unwrap();
        let mut next = std::pin::pin!(locks.acquire_all(vec![agent.clone(), agent.clone()]));
        assert!(futures_util::poll!(&mut next).is_pending());
        let mut inspect = std::pin::pin!(with_deadline(REQUEST, locks.for_inspection(&agent)));
        assert!(futures_util::poll!(&mut inspect).is_pending());
        tokio::time::advance(Duration::from_secs(8)).await;
        drop(first);
        let second = next.await;
        let handed_off = tokio::time::Instant::now();
        let deadline = inspect.await.unwrap_err().unwrap();
        assert_eq!(deadline.step, RequestStep::AgentLock);
        assert!(deadline.agent.is_none());
        let holder = deadline.holder.unwrap();
        assert!(holder.site.file().ends_with("request_execution.rs"));
        assert_eq!(holder.since, handed_off);
        drop(second);
        assert!(!locks.in_use(&agent));
    }

    #[tokio::test(start_paused = true)]
    async fn concurrent_deadlines_keep_only_their_own_pending_step() {
        async fn expired(work: impl Future<Output = ()> + Send + 'static) -> Option<RequestStep> {
            let permit = Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap();
            let policy = policy("agent_runtime.projection.inspect");
            let outcome = execute(policy, permit, pending(), work).await;
            let RequestExecutionOutcome::ResponseDeadlineExceeded(step) = outcome else {
                panic!("expected a deadline");
            };
            step.map(|deadline| deadline.step)
        }

        let shared = during(RequestStep::SharedConversation, async {
            during(RequestStep::HmuxProbe, tokio::task::yield_now()).await;
            pending().await
        });
        let chat = during(
            RequestStep::SharedConversation,
            during(RequestStep::ChatSession, pending()),
        );
        let steps = tokio::join!(expired(shared), expired(chat), expired(pending()));
        assert_eq!(
            steps,
            (
                Some(RequestStep::SharedConversation),
                Some(RequestStep::ChatSession),
                None
            )
        );
    }

    /// A computer's outbox read may wait 25 s for a first entry, so it has an
    /// ordinary request's 20 s and those 25 s: 45 s, inside what the gateway
    /// relays.
    #[test]
    fn an_outbox_read_has_its_wait_beyond_an_ordinary_deadline() {
        let read = policy(client_outbox::READ);
        assert_eq!(read.response_deadline, Duration::from_secs(45));
        assert_eq!(read.action, ResponseDeadlineAction::CancelOperation);
        assert!(read.response_deadline <= longest_response_deadline(REQUEST, WORKFLOW));
        assert_eq!(policy(client_outbox::SEND).response_deadline, REQUEST);
    }

    /// A usage refresh may wait 60 s for its round, so it has an ordinary
    /// request's 20 s and those 60 s: its `unreachable` answer always comes
    /// before the request's deadline, inside what the gateway relays.
    #[test]
    fn a_usage_refresh_has_its_wait_beyond_an_ordinary_deadline() {
        let refresh = policy(account_usage::REFRESH_OPERATION);
        assert_eq!(refresh.response_deadline, Duration::from_secs(80));
        assert!(refresh.response_deadline > account_usage::REFRESH_DEADLINE);
        assert_eq!(refresh.action, ResponseDeadlineAction::CancelOperation);
        assert!(refresh.response_deadline <= longest_response_deadline(REQUEST, WORKFLOW));
    }

    #[test]
    fn choosing_a_place_answers_before_its_request_ends() {
        for operation in [agent_start::CHOOSE_PLACE, agent_start::CLOUD_OFFER] {
            let choose = policy(operation);
            assert!(choose.response_deadline > agent_start::CHOOSE_PLACE_CHECKS);
            assert!(choose.response_deadline <= longest_response_deadline(REQUEST, WORKFLOW));
        }
    }

    #[test]
    fn waiting_for_consent_has_the_prompts_wait_beyond_an_ordinary_deadline() {
        let wait = policy(client_link::CONSENT_WAIT);
        assert_eq!(wait.response_deadline, Duration::from_secs(140));
        assert_eq!(wait.action, ResponseDeadlineAction::CancelOperation);
        assert!(wait.response_deadline <= longest_response_deadline(REQUEST, WORKFLOW));
        for quick in [client_link::CONSENT_ASK, client_link::CONSENT_PUT] {
            assert_eq!(policy(quick).response_deadline, REQUEST);
        }
    }

    #[test]
    fn queued_mail_reads_can_wait_for_the_desktop_only_while_the_agent_is_listening() {
        for operation in ["apps.read", "apps.search"] {
            let read = policy(operation);
            assert_eq!(read.action, ResponseDeadlineAction::CancelWithClient);
            assert_eq!(read.response_deadline, WORKFLOW);
        }
    }

    #[test]
    fn the_longest_response_deadline_bounds_every_policy() {
        let longest = longest_response_deadline(REQUEST, WORKFLOW);
        assert_eq!(longest, WORKFLOW);
        for operation in [
            "backend.ping",
            "agent_spawn.preview",
            "agent_spawn.apply",
            "dispatch.stop.preview",
            agent_conversation_api::READ_OPERATION,
            agent_conversation_api::INTERRUPT_TURN_OPERATION,
        ] {
            assert!(
                policy(operation).response_deadline <= longest,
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
            assert_eq!(policy(operation).response_deadline, WORKFLOW);
        }
        assert_eq!(
            policy(agent_conversation_api::READ_OPERATION).response_deadline,
            REQUEST,
        );
    }

    #[test]
    fn dispatch_stop_separates_preview_from_journaled_apply() {
        let preview = policy("dispatch.stop.preview");
        assert_eq!(preview.response_deadline, WORKFLOW);
        assert_eq!(preview.action, ResponseDeadlineAction::CancelOperation);

        let apply = policy("dispatch.stop.apply");
        assert_eq!(apply.response_deadline, WORKFLOW);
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
            crate::pull_requests::review::READER,
            crate::pull_requests::review::REVIEW,
            crate::pull_requests::review::ANSWER,
            "agent_runtime.pr_review.person_answer.v1",
            "agent_runtime.hibernate",
            "agent_runtime.wake",
            "agent_runtime.stop",
            "agent_runtime.remove",
            agent_compaction::handover::OPERATION,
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
                policy(operation),
                RequestExecutionPolicy {
                    response_deadline: WORKFLOW,
                    action: ResponseDeadlineAction::FinishJournaledOperation,
                },
                "{operation}",
            );
        }
        assert_eq!(
            policy(agent_conversation_api::INTERRUPT_TURN_OPERATION).action,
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
            RequestExecutionOutcome::ResponseDeadlineExceeded(None),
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
