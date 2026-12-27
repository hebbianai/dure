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
    let step = json!({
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
        fs::write(transcript(&mentioned), content).unwrap();
        let now = crate::now_ms().unwrap();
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

    fs::write(&path, recorded(&first[0].handoff)).unwrap();
    flush_session_wakes(state, now + 700, &sessions, &mut Default::default()).await;
    let all = mentioned.wakes.requests();
    assert_eq!(all.len(), 5);
    assert_eq!(all[3].handoff, first[1].handoff);
    assert_eq!(all[4].handoff, first[2].handoff);
}
