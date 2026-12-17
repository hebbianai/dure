use super::super::{
    ConversationCursor, ConversationEntry, ConversationRole, HubConversationTranscriptResult,
    TranscriptOutcome, TranscriptParts,
};
use super::*;

fn cursor() -> ConversationCursor {
    ConversationCursor {
        terminal_epoch: "terminal-1".to_string(),
        conversation_id: "conversation-1".to_string(),
        turn_completed_count: 3,
        turn_open: true,
        runtime_revision: 17,
        transcript: None,
    }
}

fn entry(text: &str) -> ConversationEntry {
    ConversationEntry {
        role: ConversationRole::Agent,
        text: text.to_string(),
        truncated: false,
        images: Vec::new(),
        attachments: Vec::new(),
        summary: None,
        origin: None,
    }
}

fn call(after_entries: u32, id: &str, state: AgentChatToolState) -> ConversationTool {
    ConversationTool {
        after_entries,
        id: id.to_string(),
        name: "Bash".to_string(),
        state,
    }
}

fn parts(entries: &[&str], tools: Vec<ConversationTool>) -> TranscriptParts {
    TranscriptParts {
        provider: "claude".to_string(),
        conversation_id: "conversation-1".to_string(),
        entries: entries.iter().map(|text| entry(text)).collect(),
        tools,
        tool_results: Vec::new(),
        final_response: None,
        history_complete: true,
        cursor: cursor(),
    }
}

/// Where each call of an answer is: its id and how many entries come
/// before it.
fn places(answer: &HubConversationTranscriptResult) -> Vec<(&str, u32)> {
    answer
        .tools
        .iter()
        .map(|tool| (tool.id.as_str(), tool.after_entries))
        .collect()
}

#[test]
fn a_whole_answer_keeps_every_call_where_it_was_made() {
    let answer = HubConversationTranscriptResult::transcript(
        parts(
            &["fix it", "looking", "done"],
            vec![
                call(0, "before", AgentChatToolState::Completed),
                call(1, "first", AgentChatToolState::Completed),
                call(2, "second", AgentChatToolState::Failed),
                call(3, "last", AgentChatToolState::Running),
            ],
        ),
        None,
    );
    assert!(answer.history_complete);
    assert_eq!(
        places(&answer),
        [("before", 0), ("first", 1), ("second", 2), ("last", 3)]
    );
    assert_eq!(answer.tools[1].state, AgentChatToolState::Completed);
    assert_eq!(answer.tools[2].state, AgentChatToolState::Failed);
    assert_eq!(answer.tools[3].state, AgentChatToolState::Running);
}

/// A call belongs to the entry before it: the entries `limit` leaves out
/// take their calls with them, and the calls of the kept ones are placed
/// among them.
#[test]
fn a_limit_leaves_out_the_calls_of_the_entries_it_leaves_out() {
    let answer = HubConversationTranscriptResult::transcript(
        parts(
            &["one", "two", "three", "four"],
            vec![
                call(0, "before", AgentChatToolState::Completed),
                call(1, "after-one", AgentChatToolState::Completed),
                call(2, "after-two", AgentChatToolState::Completed),
                call(3, "after-three", AgentChatToolState::Completed),
                call(4, "after-four", AgentChatToolState::Running),
            ],
        ),
        Some(2),
    );
    assert!(!answer.history_complete);
    assert_eq!(answer.entries.len(), 2);
    assert_eq!(answer.entries[0].text, "three");
    assert_eq!(places(&answer), [("after-three", 1), ("after-four", 2)]);

    let none = HubConversationTranscriptResult::transcript(
        parts(
            &["one"],
            vec![call(1, "after-one", AgentChatToolState::Running)],
        ),
        Some(0),
    );
    assert!(none.entries.is_empty());
    assert!(none.tools.is_empty(), "zero asks for the cursor only");
}

#[test]
fn a_call_placed_past_the_entries_is_left_out() {
    let answer = HubConversationTranscriptResult::transcript(
        parts(
            &["one"],
            vec![
                call(1, "kept", AgentChatToolState::Completed),
                call(2, "past", AgentChatToolState::Completed),
            ],
        ),
        None,
    );
    assert_eq!(places(&answer), [("kept", 1)]);
}

/// Calls count toward the frame with the entry they follow, so a frame that
/// holds the newest entry but not the calls made after an older one leaves
/// that entry out with its calls.
#[test]
fn calls_count_toward_the_frame_with_the_entry_before_them() {
    let many: Vec<ConversationTool> = (0..40)
        .map(|index| {
            call(
                1,
                &format!("call-{index:02}"),
                AgentChatToolState::Completed,
            )
        })
        .collect();
    let whole = HubConversationTranscriptResult::transcript(
        parts(
            &["older", "newest"],
            [
                many.clone(),
                vec![call(2, "late", AgentChatToolState::Running)],
            ]
            .concat(),
        ),
        None,
    );
    let whole_bytes = serde_json::to_vec(&whole).unwrap().len();
    // Room for everything but half of the older entry's calls.
    let calls_bytes: usize = many.iter().map(|tool| serialized_len(tool) + 1).sum();
    let frame = whole_bytes + super::super::FRAME_SLACK_BYTES - calls_bytes / 2;
    let fitted = HubConversationTranscriptResult::transcript_within(
        parts(
            &["older", "newest"],
            [many, vec![call(2, "late", AgentChatToolState::Running)]].concat(),
        ),
        None,
        frame,
    );
    assert!(!fitted.history_complete);
    assert_eq!(fitted.entries.len(), 1);
    assert_eq!(fitted.entries[0].text, "newest");
    assert_eq!(places(&fitted), [("late", 1)]);
    assert!(serde_json::to_vec(&fitted).unwrap().len() <= frame);
}

#[test]
fn calls_before_the_first_entry_stay_only_while_they_fit() {
    let leading: Vec<ConversationTool> = (0..40)
        .map(|index| {
            call(
                0,
                &format!("call-{index:02}"),
                AgentChatToolState::Completed,
            )
        })
        .collect();
    let bytes = serde_json::to_vec(&HubConversationTranscriptResult::transcript(
        parts(&["newest"], Vec::new()),
        None,
    ))
    .unwrap()
    .len();
    let fitted = HubConversationTranscriptResult::transcript_within(
        parts(&["newest"], leading),
        None,
        bytes + super::super::FRAME_SLACK_BYTES + 64,
    );
    assert_eq!(fitted.entries.len(), 1);
    assert!(fitted.tools.is_empty());
    assert!(
        !fitted.history_complete,
        "the calls before it were left out"
    );
}

/// While the agent works, what it appends is often calls alone: an answer of
/// them is an appended answer, placed after the entries already shown.
#[test]
fn calls_appended_without_a_message_are_an_appended_answer() {
    let mut appended = parts(
        &[],
        vec![
            call(0, "next", AgentChatToolState::Running),
            call(0, "after", AgentChatToolState::Running),
        ],
    );
    appended.tool_results = vec![ConversationToolResult {
        id: "earlier".to_string(),
        state: AgentChatToolState::Failed,
    }];
    let answer = HubConversationTranscriptResult::appended(appended, Some(100))
        .expect("every appended call fits");
    assert_eq!(answer.outcome, TranscriptOutcome::Appended);
    assert!(answer.entries.is_empty());
    assert_eq!(places(&answer), [("next", 0), ("after", 0)]);
    assert_eq!(answer.tool_results.len(), 1);
    assert_eq!(answer.tool_results[0].state, AgentChatToolState::Failed);

    let crowded: Vec<ConversationTool> = (0..40)
        .map(|index| call(0, &format!("call-{index:02}"), AgentChatToolState::Running))
        .collect();
    assert_eq!(
        HubConversationTranscriptResult::appended_within(parts(&[], crowded), Some(100), 2048),
        None,
        "a call that does not fit leaves only a whole read to answer"
    );
}

/// The privacy ruling of #359: a call crosses by its name and state, never
/// its input or output; and an answer without calls is the bytes an older
/// phone read.
#[test]
fn a_call_crosses_by_name_and_state_only() {
    let answer = HubConversationTranscriptResult::transcript(
        parts(
            &["one"],
            vec![call(1, "call-1", AgentChatToolState::Completed)],
        ),
        None,
    );
    let json = serde_json::to_value(&answer).unwrap();
    let tool = json["tools"][0].as_object().unwrap();
    let mut keys: Vec<&str> = tool.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["after_entries", "id", "name", "state"]);
    assert_eq!(tool["state"], "completed");
    assert!(json.get("tool_results").is_none());

    let without = serde_json::to_value(HubConversationTranscriptResult::transcript(
        parts(&["one"], Vec::new()),
        None,
    ))
    .unwrap();
    assert!(without.get("tools").is_none());
}

#[test]
fn an_answer_reads_without_calls_and_past_calls_it_cannot_read() {
    let older = serde_json::json!({
        "hub_conversation_version": 1,
        "outcome": "transcript",
        "entries": [{"role": "agent", "text": "hi"}],
        "history_complete": true
    });
    let read: HubConversationTranscriptResult = serde_json::from_value(older).unwrap();
    assert!(read.tools.is_empty());

    let later = serde_json::json!({
        "hub_conversation_version": 1,
        "outcome": "transcript",
        "entries": [{"role": "agent", "text": "hi"}],
        "tools": [
            {"after_entries": 1, "id": "c", "name": "Bash", "state": "paused"},
            {"after_entries": null, "id": "d", "name": "Read", "state": "completed"},
            {"after_entries": 1, "id": "e", "state": "completed"},
            {"after_entries": 1, "id": "f", "name": "Edit", "state": "failed"}
        ],
        "tool_results": "not a list",
        "history_complete": true
    });
    let read: HubConversationTranscriptResult = serde_json::from_value(later).unwrap();
    assert_eq!(read.entries.len(), 1);
    // Each call reads on its own: one it cannot read leaves the others.
    assert_eq!(
        read.tools
            .iter()
            .map(|tool| (tool.id.as_str(), tool.state))
            .collect::<Vec<_>>(),
        [
            ("c", AgentChatToolState::Unknown),
            ("f", AgentChatToolState::Failed)
        ]
    );
    assert!(read.tool_results.is_empty());
}

#[test]
fn a_long_tool_name_is_cut() {
    let mut long = call(1, "call-1", AgentChatToolState::Completed);
    long.name = "é".repeat(MAX_AGENT_CHAT_LABEL_BYTES);
    let answer = HubConversationTranscriptResult::transcript(parts(&["one"], vec![long]), None);
    assert!(answer.tools[0].name.len() <= MAX_AGENT_CHAT_LABEL_BYTES);
}
