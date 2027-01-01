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

pub(crate) async fn check_message_episode(
    state: &ServiceState,
    id: &AgentIdV1,
    prior: Option<&str>,
) -> String {
    let slot = bound(state, id, false, false).await.unwrap();
    let mut track = slot.lock().await;
    let now = now_ms().unwrap();
    track.update(state, id, now, true).await;
    assert_eq!(track.messages.count(), 46);
    if let Some(key) = prior {
        assert_eq!(track.episode.key, key);
        assert!(track.episode.told_agent);
        assert!(!track.episode.needs_notice(now));
    } else {
        assert!(track.episode.needs_notice(now));
        track.episode.record(true, 1, Advice::Accepted);
    }
    track.episode.key.clone()
}

pub(crate) async fn draft_refusal(state: &ServiceState, id: &AgentIdV1) {
    let slot = state.compactions.existing(id).unwrap();
    let now = now_ms().unwrap() - 300_001;
    assert!(!report_current(state, id, &slot, now, false).await);
    assert!(slot.lock().await.episode.retry_after(now).is_some());
}

pub(crate) async fn chat_file(state: &ServiceState, id: &AgentIdV1, path: PathBuf, count: usize) {
    let slot = bound(state, id, false, false).await.unwrap();
    let mut track = slot.lock().await;
    assert!(track.chat.is_some());
    track.path = path;
    track.update(state, id, now_ms().unwrap(), true).await;
    assert_eq!(track.messages.count(), count);
}

pub(crate) async fn without_watch(state: &ServiceState, id: &AgentIdV1, path: PathBuf) {
    let slot = state.compactions.existing(id).unwrap();
    {
        let mut track = slot.lock().await;
        track.unfollow();
        track.path = path.clone();
    }
    state.compactions.terminal(&host_reading(state).await);
    let change = state
        .compactions
        .pending
        .agents
        .lock()
        .unwrap()
        .remove(id)
        .unwrap();
    worker::process(state, id.clone(), change, &tokio::sync::Semaphore::new(1)).await;
    let track = slot.lock().await;
    assert_eq!(track.path, path);
    assert_eq!(track.messages.count(), 46);
}

#[test]
fn terminal_load_a_short_tail_does_not_hide_a_quiet_chat_journal() {
    use std::io::{Seek, Write};
    let minute = 60_000;
    let now = (18 * 60 + 5) * minute;
    let at = 8 * 60 * minute;
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.as_file_mut().set_len(17 * 1024 * 1024).unwrap();
    file.seek(std::io::SeekFrom::End(0)).unwrap();
    writeln!(
        file,
        "\n{}",
        json!({"type":"assistant","timestamp":"1970-01-01T16:30:00Z"})
    )
    .unwrap();
    let mut reader = Reader::default();
    reader.read(file.path(), at - WINDOW).unwrap();
    assert_eq!(reader.limited_since(), Some((16 * 60 + 30) * minute));
    let journal: Vec<_> = (0..46)
        .map(|n| (17 * 60 + 50) * minute + n * 13_000)
        .collect();
    let inputs: Vec<_> = journal
        .iter()
        .map(|&at| messages::Arrival {
            at,
            terminal: false,
        })
        .collect();
    // Had the agent been in a terminal until 15:00, nobody could say that it
    // was quiet before the tail.
    for (terminal, needs) in [
        (None, true),
        (Some(at - WINDOW..9 * 60 * minute), true),
        (Some(at - WINDOW..15 * 60 * minute), false),
    ] {
        let mut episode = Episode::default();
        episode.update("chat", &reader.stops, &journal, now);
        let receipt = notice::Prior {
            at,
            agent: true,
            hand_off: false,
            started: at,
            number: 1,
            outcome: Advice::Accepted,
        };
        episode.restore(receipt, &reader, &inputs, terminal.as_slice(), now);
        assert_eq!(episode.needs_notice(now), needs);
    }
}

#[test]
fn terminal_load_distinguishes_a_byte_limit_from_three_observed_quiet_hours() {
    use std::io::{Seek, Write};
    let now = 10 * WINDOW;
    let stamp = |at| {
        chrono::DateTime::from_timestamp_millis(at)
            .unwrap()
            .to_rfc3339()
    };
    for provider in ["claude", "codex"] {
        for prompts in [true, false] {
            for quiet in [true, false] {
                let mut file = tempfile::NamedTempFile::new().unwrap();
                file.as_file_mut().set_len(17 * 1024 * 1024).unwrap();
                file.seek(std::io::SeekFrom::End(0)).unwrap();
                let first = now - 60_000;
                let edge = if quiet { first - WINDOW } else { first - 1 };
                writeln!(
                    file,
                    "\n{}",
                    json!({"type":"assistant","timestamp":stamp(edge)})
                )
                .unwrap();
                for i in 0..if prompts { 46 } else { 6 } {
                    let mut record = match (provider, prompts) {
                        ("claude", true) => json!({"type":"user","message":{"content":"Go"}}),
                        ("codex", true) => {
                            json!({"type":"event_msg","payload":{"type":"user_message","message":"Go"}})
                        }
                        ("claude", false) => json!({"type":"system","subtype":"compact_boundary"}),
                        _ => json!({"type":"compacted"}),
                    };
                    record["timestamp"] = json!(stamp(first + i));
                    writeln!(file, "{record}").unwrap();
                }
                let at = now - 3 * WINDOW;
                let mut reader = Reader::default();
                let read = reader.read(file.path(), at - WINDOW).unwrap();
                assert_eq!(read.bytes, 16 * 1024 * 1024);
                let mut messages = messages::Messages::default();
                let period = i64::MIN..i64::MAX;
                messages.terminal(&reader, std::slice::from_ref(&period), now, at - WINDOW);
                let times = messages.times();
                let mut episode = Episode::default();
                episode.update("work", &reader.stops, &times, now);
                assert!(episode.needs_notice(now));
                let receipt = notice::Prior {
                    at,
                    agent: true,
                    hand_off: false,
                    started: at,
                    number: 1,
                    outcome: Advice::Accepted,
                };
                episode.restore(receipt, &reader, &messages.replay(Vec::new()), &[], now);
                assert_eq!(
                    episode.needs_notice(now),
                    quiet,
                    "{provider} prompts={prompts} quiet={quiet}"
                );
            }
        }
    }
}

pub(crate) async fn running_again(state: &ServiceState, id: &AgentIdV1) {
    let mut reading = host_reading(state).await;
    reading.reported["turn_completed_count"] = json!("2");
    state.compactions.terminal(&reading);
    let change = state
        .compactions
        .pending
        .agents
        .lock()
        .unwrap()
        .remove(id)
        .unwrap();
    assert!(matches!(change, Change::Retry | Change::State));
    worker::process(state, id.clone(), change, &tokio::sync::Semaphore::new(1)).await;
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
