use super::*;

pub(crate) async fn input_cursor(state: &ServiceState, id: &AgentIdV1) -> i64 {
    state
        .compactions
        .existing(id)
        .unwrap()
        .lock()
        .await
        .messages
        .cursor
}

pub(crate) async fn check_cold_permit(state: &ServiceState, id: AgentIdV1) {
    let permits = tokio::sync::Semaphore::new(8);
    let mut job = std::pin::pin!(worker::process(state, id.clone(), Change::Bind, &permits));
    let mut checked = false;
    std::future::poll_fn(|cx| {
        let poll = job.as_mut().poll(cx);
        if poll.is_pending()
            && state
                .compactions
                .existing(&id)
                .is_some_and(|s| s.try_lock().is_err())
        {
            assert_eq!(
                permits.available_permits(),
                7,
                "a cold read still holds its permit"
            );
            checked = true;
        }
        poll
    })
    .await;
    assert!(checked);
    assert_eq!(permits.available_permits(), 8);
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[test]
fn a_rebind_cannot_swallow_a_retry() {
    let pending = Pending::default();
    let id = AgentIdV1::new("helper").unwrap();
    for pair in [[Change::Bind, Change::Retry], [Change::Retry, Change::Bind]] {
        for mark in pair {
            pending.mark(&id, mark);
        }
        assert!(matches!(
            pending.agents.lock().unwrap().remove(&id),
            Some(Change::State)
        ));
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn only_a_running_unblocked_host_reading_retries_a_terminal() {
    let (_root, state) = crate::service_fixture::goal_runtime_fixture().await;
    let mut reading = host_reading(&state).await;
    let id = reading.agent_id.clone();
    let compactions = &state.compactions;
    let mut pass = |activity: &str, attention: &str| {
        reading.reported["activity"] = json!(activity);
        reading.reported["attention"] = json!(attention);
        reading.runtime = serde_json::from_value(reading.reported.clone()).unwrap();
        compactions.terminal(&reading);
        compactions.pending.agents.lock().unwrap().remove(&id)
    };
    pass("waiting", "none");
    compactions.pending.load.wait_for(&id, &id);
    assert!(pass("working", "input_required").is_none());
    assert!(pass("waiting", "none").is_none());
    assert!(matches!(pass("working", "none"), Some(Change::Retry)));
}

pub(crate) async fn check_no_terminal_pause(state: &ServiceState, id: &AgentIdV1) {
    let now = now_ms().unwrap();
    let slot = state.compactions.track(id);
    slot.lock()
        .await
        .episode
        .update("work", &[], &[now; 46], now);
    report_current(state, id, &slot, now, false).await;
    let track = slot.lock().await;
    assert!(track.delivery(id, now + 1, false).is_none());
    assert!(
        track.delivery(id, now + 1, true).is_some(),
        "a question is not a failed typing attempt"
    );
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[tokio::test]
async fn compaction_an_early_change_is_remembered_on_the_next_eligible_pass() {
    let (_root, state) = crate::service_fixture::goal_runtime_fixture().await;
    let reading = host_reading(&state).await;
    let id = reading.agent_id.clone();
    let service = &state.compactions;
    service.terminal(&reading);
    service.pending.agents.lock().unwrap().clear();
    let slot = service.track(&id);
    let now = now_ms().unwrap() - 300_001;
    {
        let mut track = slot.lock().await;
        track.episode.update("work", &[], &[now; 46], now);
        track.episode.retry = Some(TerminalRetry {
            agent: true,
            after: now + 300_000,
        });
    }
    service.pending.load.wait_for(&id, &id);
    assert!(!report_current(&state, &id, &slot, now + 1, true).await);
    assert!(service.pending.agents.lock().unwrap().is_empty());
    service.terminal(&reading);
    assert!(matches!(
        service.pending.agents.lock().unwrap().remove(&id),
        Some(Change::Retry)
    ));
    service.terminal(&reading);
    assert!(service.pending.agents.lock().unwrap().is_empty());
}

async fn host_reading(state: &ServiceState) -> crate::host_pass::HostReading {
    let id = AgentIdV1::new("coordinator-1").unwrap();
    use dure_app::DomainStore;
    let authority = state
        .store
        .agent_checkpoint_binding_authority(&id)
        .await
        .unwrap()
        .unwrap();
    let reported = json!({"terminal_epoch":authority.terminal_epoch,"revision":"1",
        "observed_through_output_seq":"1","lifecycle":"running","turn_completed_count":"1",
        "activity":"working","attention":"none"});
    crate::host_pass::HostReading {
        agent_id: id.clone(),
        authority,
        runtime: serde_json::from_value(reported.clone()).unwrap(),
        reported,
    }
}

pub(crate) fn waiting_for(state: &ServiceState, id: &AgentIdV1) -> Option<AgentIdV1> {
    state
        .compactions
        .pending
        .load
        .waiting
        .lock()
        .unwrap()
        .get(id)
        .map(|wait| wait.recipient.clone())
}
