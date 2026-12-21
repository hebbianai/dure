//! An attach to a running provider that takes longer to answer than a
//! request usually may leaves the provider running and gets its answer on
//! the same connection (#2512). A deadline that passed doesn't say the
//! provider is gone: it may be in the middle of a turn, and that connection
//! has already taken the words of it that the driver kept.

use super::left_login_tests::{FailedLogin, Fixture, HANDSHAKE, fixture};
use super::*;

/// Longer than a request usually waits for its answer.
const PAST_A_REQUEST: Duration = Duration::from_secs(31);

/// A Codex Chat on a working login, its provider running a turn since an
/// earlier backend.
async fn busy_chat() -> Fixture {
    fixture(None::<FailedLogin>, "inProgress").await
}

/// Attaches while Codex holds its answer to `method` for `time`, and then
/// gives it when it `answers`. The clock moves only once Codex was asked, so
/// nothing else of the attach runs against it, and pre-request setup time
/// under load does not consume the post-advance completion budget.
async fn attach_held(
    fixture: &Fixture,
    method: &'static str,
    time: Duration,
    answers: bool,
) -> Result<AgentInteractionBindingV1, Error> {
    const PHASE_TIMEOUT: Duration = Duration::from_secs(60);

    fixture.held.send_replace(Some(method));
    let attach = fixture
        .manager
        .attach_existing_runtime(&fixture.selection, &fixture.binding);
    tokio::pin!(attach);

    let early = timeout(PHASE_TIMEOUT, async {
        tokio::select! {
            result = &mut attach => Some(result),
            () = fixture.wait_asked(method) => None,
        }
    })
    .await
    .expect("the attach asks Codex");
    if let Some(result) = early {
        panic!(
            "attach ended before asking {method}: {result:?}; hmux: {}; asked: {:?}",
            fixture.hmux_calls(),
            fixture.asked_methods(),
        );
    }

    tokio::time::pause();
    let during_advance = tokio::select! {
        result = &mut attach => Some(result),
        () = tokio::time::advance(time) => None,
    };
    tokio::time::resume();
    if answers {
        fixture.held.send_replace(None);
    }

    match during_advance {
        Some(result) => result,
        None => timeout(PHASE_TIMEOUT, attach)
            .await
            .expect("the attach ends"),
    }
}

/// Whether the Chat's runtime is attached and its connection open.
async fn connected(fixture: &Fixture) -> bool {
    let slot = fixture.manager.slot(&fixture.binding).await;
    let active = slot.lock().await;
    active
        .as_ref()
        .is_some_and(|runtime| runtime.bridge.is_connected())
}

/// Codex answers `method` late: the Chat goes on with the same runtime.
async fn assert_a_late_answer_is_taken(method: &'static str) {
    let fixture = busy_chat().await;

    let attached = attach_held(&fixture, method, PAST_A_REQUEST, true).await;

    assert!(!fixture.stopped(), "{attached:?}; {}", fixture.hmux_calls());
    let attached = attached.unwrap();
    assert!(attached.same_runtime_authority(&fixture.binding));
    assert!(connected(&fixture).await);
    assert_eq!(
        fixture.asked("initialize"),
        1,
        "one connection, which has the words the driver kept"
    );
}

#[tokio::test]
async fn a_running_provider_that_resumes_late_is_attached_and_runs_on() {
    assert_a_late_answer_is_taken("thread/resume").await;
}

#[tokio::test]
async fn a_running_provider_that_takes_the_connection_late_is_attached_and_runs_on() {
    assert_a_late_answer_is_taken(HANDSHAKE).await;
}

#[tokio::test]
async fn a_running_provider_that_lists_its_turns_late_is_attached_and_runs_on() {
    assert_a_late_answer_is_taken("thread/turns/list").await;
}

/// The models Codex offers are extra: an attach that never gets them keeps
/// its connection, and with it the provider.
#[tokio::test]
async fn a_provider_that_leaves_its_models_unanswered_stays_connected() {
    let fixture = busy_chat().await;

    let attached = attach_held(&fixture, "model/list", PAST_A_REQUEST, false)
        .await
        .unwrap();

    assert!(attached.same_runtime_authority(&fixture.binding));
    assert!(connected(&fixture).await, "{}", fixture.hmux_calls());
    assert!(!fixture.stopped(), "{}", fixture.hmux_calls());
}

/// A provider that never answers `method` doesn't keep its Chat from going on:
/// it is stopped and its runtime replaced.
async fn assert_no_answer_replaces(method: &'static str) {
    let fixture = busy_chat().await;

    let _ = attach_held(&fixture, method, Duration::from_secs(91), false).await;

    assert!(fixture.stopped(), "{}", fixture.hmux_calls());
    let replaced = fixture
        .manager
        .conversation_service
        .binding(&fixture.binding.interaction_session_id)
        .await
        .unwrap()
        .unwrap();
    assert!(!replaced.same_runtime_authority(&fixture.binding));
}

#[tokio::test]
async fn a_running_provider_that_never_answers_is_replaced() {
    assert_no_answer_replaces("thread/resume").await;
}

#[tokio::test]
async fn a_running_provider_that_never_takes_the_connection_is_replaced() {
    assert_no_answer_replaces(HANDSHAKE).await;
}

#[tokio::test]
async fn a_running_provider_that_never_lists_its_turns_is_replaced() {
    assert_no_answer_replaces("thread/turns/list").await;
}
