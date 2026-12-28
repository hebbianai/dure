//! A disposable Work store, a stand-in terminal and the conversation log
//! that survives a stop. A successful write alone appends nothing to it.
use super::*;
use crate::interaction_wake::{SessionWatchKey, flush_session_wakes};

const WORDS: [&str; 3] = ["first request", "second request", "third request"];

fn transcript(mentioned: &Mentioned) -> std::path::PathBuf {
    mentioned
        ._root
        .path()
        .join("accounts/antigravity-test/.gemini/antigravity-cli/brain")
        .join("coordinator-conversation/.system_generated/logs/transcript_full.jsonl")
}

async fn burst() -> (Mentioned, ResourceId) {
    let mentioned = mentioned_with_provider("antigravity").await;
    let conversation = direct(&mentioned).await;
    let turns = Turns::new(counted(1, true));
    let mut route = Route::default();
    let path = transcript(&mentioned);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "{\"type\":\"GENERIC\",\"status\":\"DONE\"}\n").unwrap();
    for (index, body) in WORDS.iter().enumerate() {
        post(
            &mentioned,
            &conversation,
            None,
            &format!("burst-{index}"),
            body,
        )
        .await;
        assert!(mentioned.pass(&mut route, &turns).await.moved);
    }
    let requests = mentioned.wakes.requests();
    assert_eq!(requests.len(), 3);
    for (request, body) in requests.iter().zip(WORDS) {
        assert!(request.handoff.contains(&format!("> {body}\n")));
    }
    (mentioned, conversation)
}

fn recorded(text: &str) -> String {
    recorded_at(text, crate::now_ms().unwrap())
}

fn recorded_at(text: &str, at: i64) -> String {
    let step = json!({
        "created_at":chrono::DateTime::from_timestamp_millis(at).unwrap().to_rfc3339(),
        "source": "USER_EXPLICIT",
        "type": "USER_INPUT",
        "status": "DONE",
        "content": format!("<USER_REQUEST>\n{text}\n</USER_REQUEST>"),
    });
    format!("{step}\n")
}

async fn waits(mentioned: &Mentioned, conversation: &ResourceId) -> Vec<bool> {
    messages(mentioned, conversation)
        .await
        .as_array()
        .unwrap()
        .iter()
        .map(|item| !item["notDelivered"][0]["limit"].is_null())
        .collect()
}

#[tokio::test]
async fn antigravity_work_burst_keeps_each_persons_words_in_order_until_recorded() {
    let (mentioned, conversation) = burst().await;
    assert_eq!(waits(&mentioned, &conversation).await, [true; 3]);
    let requests = mentioned.wakes.requests();
    let mut content = String::new();
    for (i, request) in requests.iter().enumerate() {
        content.push_str(&recorded(&request.handoff));
        fs::write(transcript(&mentioned), &content).unwrap();
        let mut expected = [true; 3];
        expected[..=i].fill(false);
        assert_eq!(waits(&mentioned, &conversation).await, expected);
    }
}

/// Whether the list says that the agent has all the person wrote.
async fn listed_as_received(mentioned: &Mentioned) -> bool {
    let recent = super::super::super::kept_notice_tests::recent(&mentioned.state).await;
    recent["items"][0]["messagesReceived"] == true
}

#[tokio::test]
async fn the_list_and_the_conversation_wait_for_a_written_message_until_it_is_recorded() {
    let (mentioned, conversation) = burst().await;
    let requests = mentioned.wakes.requests();
    assert_eq!(waits(&mentioned, &conversation).await, [true; 3]);
    assert!(!listed_as_received(&mentioned).await);

    let mut content = recorded(&requests[0].handoff) + &recorded(&requests[1].handoff);
    fs::write(transcript(&mentioned), &content).unwrap();
    assert_eq!(waits(&mentioned, &conversation).await, [false, false, true]);
    assert!(!listed_as_received(&mentioned).await);

    content.push_str(&recorded(&requests[2].handoff));
    fs::write(transcript(&mentioned), content).unwrap();
    assert_eq!(waits(&mentioned, &conversation).await, [false; 3]);
    assert!(listed_as_received(&mentioned).await);
}

#[tokio::test]
async fn a_stopped_agent_keeps_what_its_conversation_recorded() {
    for taken in [2, 3] {
        let (mentioned, conversation) = burst().await;
        let content: String = mentioned.wakes.requests()[..taken]
            .iter()
            .map(|request| recorded(&request.handoff))
            .collect();
        fs::write(transcript(&mentioned), content).unwrap();
        let agent = AgentIdV1::new(AGENT).unwrap();
        super::super::super::agent_stake_tests::stop_and_keep(&mentioned.state, &agent).await;
        assert_eq!(
            waits(&mentioned, &conversation).await,
            [false, false, taken == 2]
        );
        assert_eq!(listed_as_received(&mentioned).await, taken == 3);
    }
}

#[tokio::test]
async fn resume_gives_only_unrecorded_work_messages_again_in_their_original_order() {
    for taken in 0..=3 {
        let (mentioned, conversation) = burst().await;
        let first = mentioned.wakes.requests();
        let mut content = String::new();
        for request in &first[..taken] {
            content.push_str(&recorded(&request.handoff));
        }
        content.push_str("{\"type\":\"GENERIC\",\"status\":\"CANCELED\"}\n");
        let now = crate::now_ms().unwrap();
        content.push_str(&recorded_at("next input", now + 1_000));
        fs::write(transcript(&mentioned), content).unwrap();
        let state = &mentioned.state;
        let resumed =
            super::super::super::inbox_digest_tests::resume_inbox(state, &first[0].session, now)
                .await;
        let sessions = BTreeSet::from([SessionWatchKey::of_session(&resumed)]);
        for _ in 0..2 {
            flush_session_wakes(state, now + 600, &sessions, &mut Default::default()).await;
        }
        let all = mentioned.wakes.requests();
        assert_eq!(all.len(), 6 - taken);
        for (before, after) in first[taken..].iter().zip(&all[3..]) {
            assert_eq!(after.session, resumed);
            assert_eq!(after.handoff, before.handoff);
        }
        let mut expected = [true; 3];
        expected[..taken].fill(false);
        assert_eq!(waits(&mentioned, &conversation).await, expected);
    }
}

#[tokio::test]
async fn an_incomplete_record_holds_the_burst_until_the_first_message_can_be_checked() {
    let (mentioned, conversation) = burst().await;
    let first = mentioned.wakes.requests();
    let state = &mentioned.state;
    let path = transcript(&mentioned);
    let now = crate::now_ms().unwrap();
    fs::write(&path, "{\"type\":\"USER_INPUT\"").unwrap();
    let resumed =
        super::super::super::inbox_digest_tests::resume_inbox(state, &first[0].session, now).await;
    let sessions = BTreeSet::from([SessionWatchKey::of_session(&resumed)]);
    flush_session_wakes(state, now + 600, &sessions, &mut Default::default()).await;
    assert_eq!(mentioned.wakes.requests().len(), 3);
    assert_eq!(waits(&mentioned, &conversation).await, [true; 3]);

    fs::write(&path, recorded_at(&first[0].handoff, now + 1_000)).unwrap();
    flush_session_wakes(state, now + 700, &sessions, &mut Default::default()).await;
    let all = mentioned.wakes.requests();
    assert_eq!(all.len(), 5);
    assert_eq!(all[3].handoff, first[1].handoff);
    assert_eq!(all[4].handoff, first[2].handoff);
}

#[tokio::test]
async fn a_reply_settles_every_unread_message_even_when_the_log_only_names_a_digest() {
    use dure_provider_profile::transcript::inbox_wake::{DigestReads, InboxWake};
    let (mentioned, conversation) = burst().await;
    let first = mentioned.wakes.requests();
    let digest = InboxWake::digest(
        &InboxWake::read(&first[0].handoff).unwrap().reference,
        3,
        "2026-12-01",
        "the person",
        DigestReads::OldestFirst,
    );
    assert_eq!(InboxWake::read(&digest).unwrap().messages, 3);
    let mut step: Value = serde_json::from_str(&recorded(&digest)).unwrap();
    step["created_at"] = json!(
        chrono::DateTime::from_timestamp_millis(crate::now_ms().unwrap() + 5)
            .unwrap()
            .to_rfc3339()
    );
    fs::write(transcript(&mentioned), format!("{step}\n")).unwrap();
    assert_eq!(waits(&mentioned, &conversation).await, [false; 3]);
    post(
        &mentioned,
        &conversation,
        Some(AGENT),
        "said",
        "All three are done",
    )
    .await;
    let now = crate::now_ms().unwrap();
    let state = &mentioned.state;
    let resumed =
        super::super::super::inbox_digest_tests::resume_inbox(state, &first[0].session, now).await;
    let sessions = BTreeSet::from([SessionWatchKey::of_session(&resumed)]);
    flush_session_wakes(state, now + 600, &sessions, &mut Default::default()).await;
    assert_eq!(mentioned.wakes.requests().len(), 3);
    assert_eq!(waits(&mentioned, &conversation).await, [false; 4]);
}

#[tokio::test]
async fn two_minutes_after_rest_an_ambiguous_first_message_releases_the_next_two() {
    let (mentioned, conversation) = burst().await;
    let first = mentioned.wakes.requests();
    let state = &mentioned.state;
    let reference = first[1]
        .delivery_idempotency_key
        .strip_prefix("wake:")
        .unwrap();
    let second = state
        .store
        .orchestration_wake_messages(reference)
        .await
        .unwrap()[0]
        .recorded_at_ms;
    let timestamp = chrono::DateTime::from_timestamp_millis(second)
        .unwrap()
        .to_rfc3339();
    let tail = json!({"type":"GENERIC", "created_at":timestamp});
    let now = crate::now_ms().unwrap();
    let next = recorded_at("next input", now + 1_000);
    fs::write(transcript(&mentioned), format!("broken\n{tail}\n{next}")).unwrap();
    let resumed =
        super::super::super::inbox_digest_tests::resume_inbox(state, &first[0].session, now).await;
    let path = state
        .hmux_identity
        .discovery_root
        .join(format!("session-{}.json", resumed.session_id));
    let mut ready: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    ready["agentRuntimeState"] = json!({
        "terminal_epoch": resumed.terminal_epoch, "revision":"5",
        "observed_through_output_seq":"1", "turn_completed_count":"1",
        "source":"provider_event", "lifecycle":"running", "activity":"waiting",
        "attention":"none", "attention_id":null, "background_work":false
    });
    fs::write(path, serde_json::to_vec(&ready).unwrap()).unwrap();
    let sessions = BTreeSet::from([SessionWatchKey::of_session(&resumed)]);
    flush_session_wakes(state, now + 600, &sessions, &mut Default::default()).await;
    assert_eq!(mentioned.wakes.requests().len(), 3);
    let held = state
        .store
        .queued_orchestration_wakes(
            &[crate::interaction_wake::work::CHECK_AT_REST],
            i64::MAX,
            0,
            10,
        )
        .await
        .unwrap();
    assert_eq!(held.len(), 1);
    let deadline = held[0].delivery.wake.as_ref().unwrap().updated_at_ms + 120_000;
    flush_session_wakes(state, deadline - 1, &sessions, &mut Default::default()).await;
    assert_eq!(mentioned.wakes.requests().len(), 3);
    for _ in 0..2 {
        flush_session_wakes(state, deadline, &sessions, &mut Default::default()).await;
    }
    let all = mentioned.wakes.requests();
    assert_eq!(all.len(), 5);
    assert_eq!(all[3].handoff, first[1].handoff);
    assert_eq!(all[4].handoff, first[2].handoff);
    let page = messages(&mentioned, &conversation).await;
    assert_eq!(page[0]["notDelivered"][0]["limit"], "delivery.unconfirmed");
    // The list's row says so too, in place of a message that waits (#4301).
    let recent = super::super::super::kept_notice_tests::recent(&mentioned.state).await;
    let row = &recent["items"][0];
    assert_eq!(row["messagesUnconfirmed"], true, "{row}");
    assert!(row.get("messagesReceived").is_none(), "{row}");
}

#[tokio::test]
async fn a_reply_to_the_first_request_does_not_consume_a_second_held_by_a_draft() {
    let mentioned = mentioned_with_provider("antigravity").await;
    let conversation = direct(&mentioned).await;
    let turns = Turns::new(counted(1, true));
    let mut route = Route::default();
    post(&mentioned, &conversation, None, "one", WORDS[0]).await;
    assert!(mentioned.pass(&mut route, &turns).await.moved);
    let first = mentioned.wakes.requests();
    let log = transcript(&mentioned);
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let mut content = recorded(&first[0].handoff);
    fs::write(&log, &content).unwrap();
    mentioned
        .wakes
        .outcomes
        .lock()
        .unwrap()
        .push_front(DeliveryOutcome::Fail("hmux_input_draft_pending", false));
    post(&mentioned, &conversation, None, "two", WORDS[1]).await;
    assert!(mentioned.pass(&mut route, &turns).await.moved);
    post(
        &mentioned,
        &conversation,
        Some(AGENT),
        "said",
        "First is done",
    )
    .await;
    assert_eq!(waits(&mentioned, &conversation).await, [false, true, false]);
    let sessions = BTreeSet::from([SessionWatchKey::of_session(&first[0].session)]);
    let now = crate::now_ms().unwrap();
    for _ in 0..2 {
        flush_session_wakes(
            &mentioned.state,
            now + 600,
            &sessions,
            &mut Default::default(),
        )
        .await;
    }
    let requests = mentioned.wakes.requests();
    assert_eq!(requests.len(), 3);
    assert!(requests[1].handoff.contains(WORDS[1]));
    assert_eq!(requests[2].handoff, requests[1].handoff);
    assert_eq!(waits(&mentioned, &conversation).await, [false, true, false]);
    content.push_str(&recorded(&requests[2].handoff));
    fs::write(log, content).unwrap();
    assert_eq!(waits(&mentioned, &conversation).await, [false; 3]);
}

#[tokio::test]
async fn a_later_post_settles_only_ambiguous_inputs_on_resume() {
    for ambiguous in [false, true] {
        let (mentioned, conversation) = burst().await;
        let first = mentioned.wakes.requests();
        if ambiguous {
            fs::write(transcript(&mentioned), "incomplete").unwrap();
        } else {
            fs::write(
                transcript(&mentioned),
                recorded_at("next input", crate::now_ms().unwrap() + 60_000),
            )
            .unwrap();
        }
        post(
            &mentioned,
            &conversation,
            Some(AGENT),
            "said",
            "Previous task is done",
        )
        .await;
        let expected = [!ambiguous, !ambiguous, !ambiguous, false];
        assert_eq!(waits(&mentioned, &conversation).await, expected);
        let now = crate::now_ms().unwrap();
        let state = &mentioned.state;
        let resumed =
            super::super::super::inbox_digest_tests::resume_inbox(state, &first[0].session, now)
                .await;
        let sessions = BTreeSet::from([SessionWatchKey::of_session(&resumed)]);
        flush_session_wakes(state, now + 600, &sessions, &mut Default::default()).await;
        let all = mentioned.wakes.requests();
        assert_eq!(all.len(), if ambiguous { 3 } else { 6 });
        for (before, after) in first.iter().zip(&all[3..]) {
            assert_eq!(before.handoff, after.handoff);
            assert_eq!(after.session, resumed);
        }
        assert_eq!(waits(&mentioned, &conversation).await, expected);
    }
}

#[tokio::test]
async fn a_resumed_queue_is_visible_only_after_the_next_input() {
    use dure_provider_profile::transcript::inbox_wake::InboxWake;

    for fresh in [false, true] {
        let (mentioned, conversation) = burst().await;
        let first = mentioned.wakes.requests();
        let state = &mentioned.state;
        let now = crate::now_ms().unwrap();
        let resumed =
            super::super::super::inbox_digest_tests::resume_inbox(state, &first[0].session, now)
                .await;
        let sessions = BTreeSet::from([SessionWatchKey::of_session(&resumed)]);
        if fresh {
            post(&mentioned, &conversation, None, "next", "one more request").await;
            assert!(
                mentioned
                    .pass(&mut Route::default(), &Turns::new(counted(1, true)))
                    .await
                    .moved
            );
        }
        let provider = async {
            loop {
                if let Some(next) = mentioned.wakes.requests().get(3) {
                    if fresh {
                        assert!(next.handoff.contains("one more request"));
                    } else {
                        assert_eq!(next.handoff, InboxWake::RESUME);
                    }
                    // 28.1, 28.2 and 28.3 were queued. Only 300 ms after
                    // the next input (41.9) do the old timestamps appear.
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                    let mut rows = recorded_at(&first[0].handoff, now - 1_300);
                    let joined = format!("{}\n\n{}", first[1].handoff, first[2].handoff);
                    rows.push_str(&recorded_at(&joined, now - 1_200));
                    rows.push_str(&recorded_at(&next.handoff, now + 12_500));
                    fs::write(transcript(&mentioned), rows).unwrap();
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        };
        let flush = async {
            for _ in 0..2 {
                flush_session_wakes(state, now + 12_500, &sessions, &mut Default::default()).await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            tokio::join!(provider, flush);
        })
        .await
        .unwrap();
        assert_eq!(mentioned.wakes.requests().len(), 4);
        assert_eq!(
            waits(&mentioned, &conversation).await,
            vec![false; if fresh { 4 } else { 3 }]
        );
    }
}
