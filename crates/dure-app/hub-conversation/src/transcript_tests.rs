//! The transcript answer: reads by page, a reader that reads only whole, and
//! the frame each side fits its answer to.

use super::*;
use crate::test_support::{identity, idle_agent, reported, runtime};
use dure_hub_protocol::agent_chat::AgentChatToolState;
use dure_hub_protocol::conversation::{
    ConversationImage, ConversationOrigin, ConversationRole, InboxMessage, InboxWake,
    MAX_ENTRY_TEXT_BYTES, MAX_TRANSCRIPT_BYTES, TranscriptOutcome,
};
use dure_provider_transcript::hub::InboxWakes;
use dure_provider_transcript::{
    ConversationTurnRole, ProviderConversationTranscript, ProviderToolCall, ProviderToolResult,
    ProviderToolState, ProviderTranscriptAttachment, ProviderTranscriptEntry,
    TranscriptEntryOrigin, TranscriptImageReference,
};
use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, ProviderConversationIdentitySource,
};

/// The phone asks for the newest messages, or for what moved since `after`,
/// in one hub frame.
fn answer(
    observed: &ObservedAgent,
    after: Option<ConversationCursor>,
    read: impl FnMut(&str, &str, ActivityPage) -> Result<ProviderConversationActivity, String>,
) -> HubConversationTranscriptResult {
    transcript_answer(
        observed,
        None,
        after.as_ref(),
        MAX_TRANSCRIPT_BYTES,
        EntryReads::default(),
        read,
    )
}

/// One read of the transcript: its messages, and where it ended when it
/// read to the end.
fn page(
    entries: &[(ConversationTurnRole, &str)],
    newer: Option<u64>,
) -> ProviderConversationActivity {
    ProviderConversationActivity {
        transcript: ProviderConversationTranscript {
            schema_version: 1,
            provider: "claude".into(),
            conversation_id: "conversation-1".into(),
            history_complete: true,
            final_response: Some("All green.".into()),
            entries: entries
                .iter()
                .map(|(role, text)| ProviderTranscriptEntry::new(*role, (*text).into(), Vec::new()))
                .collect(),
        },
        tools: Vec::new(),
        older_cursor: None,
        newer_cursor: newer.map(|offset| NewerCursor {
            offset,
            file: "file-1".into(),
        }),
        size: None,
        results: Vec::new(),
    }
}

/// The newest read: the person's message with the image they pasted, and
/// the agent's answer.
fn transcript() -> ProviderConversationActivity {
    let mut read = page(
        &[
            (ConversationTurnRole::User, "[Image #2] Run the tests"),
            (ConversationTurnRole::Agent, "All green."),
        ],
        Some(100),
    );
    read.transcript.entries[0].attachments = vec![ProviderTranscriptAttachment::Image(
        TranscriptImageReference {
            record: 512,
            index: 0,
            media_type: "image/png".into(),
            byte_size: 40_960,
            width: Some(1_280),
            height: Some(720),
            paste_id: Some(2),
        },
    )];
    read
}

fn position(offset: u64) -> TranscriptPosition {
    TranscriptPosition {
        offset,
        file: "file-1".into(),
    }
}

#[test]
fn a_transcript_carries_the_conversation_and_a_cursor() {
    let result = answer(&idle_agent(), None, |provider, conversation, page| {
        assert_eq!((provider, conversation), ("claude", "conversation-1"));
        assert_eq!(page, ActivityPage::Newest);
        Ok(transcript())
    });
    assert_eq!(result.outcome, TranscriptOutcome::Transcript);
    assert_eq!(result.provider.as_deref(), Some("claude"));
    assert_eq!(result.conversation_id.as_deref(), Some("conversation-1"));
    assert_eq!(result.final_response.as_deref(), Some("All green."));
    assert!(result.history_complete);
    assert_eq!(
        result
            .entries
            .iter()
            .map(|entry| (entry.role, entry.text.as_str()))
            .collect::<Vec<_>>(),
        [
            (ConversationRole::User, "[Image #2] Run the tests"),
            (ConversationRole::Agent, "All green."),
        ]
    );
    // The person's image crosses as the reader referenced it, never as
    // bytes; the text keeps its token for a phone that draws no images.
    assert_eq!(
        result.entries[0].images,
        [ConversationImage {
            record: 512,
            index: 0,
            media_type: "image/png".into(),
            byte_size: 40_960,
            width: Some(1_280),
            height: Some(720),
            paste_id: Some(2),
        }]
    );
    assert!(result.entries[1].images.is_empty());
    assert_eq!(
        result.cursor,
        Some(ConversationCursor {
            terminal_epoch: "terminal-1".into(),
            conversation_id: "conversation-1".into(),
            turn_completed_count: 3,
            turn_open: false,
            runtime_revision: 12,
            transcript: Some(position(100)),
        })
    );
}

/// The cheap path: echoing the cursor back reads no provider file.
#[test]
fn an_echoed_cursor_answers_unchanged_without_reading_the_transcript() {
    let first = answer(&idle_agent(), None, |_, _, _| Ok(transcript()));
    let again = first.cursor.clone();
    let result = answer(&idle_agent(), again, |_, _, _| {
        panic!("an unchanged conversation must not be read")
    });
    assert_eq!(result.outcome, TranscriptOutcome::Unchanged);
    // The position comes back, so the next read continues from it.
    assert_eq!(result.cursor, first.cursor);
    assert!(result.entries.is_empty());
}

fn working_at(revision: &str) -> ObservedAgent {
    let mut working = runtime(
        "terminal-1",
        AgentRuntimeActivity::Working,
        AgentRuntimeAttention::None,
    );
    working.revision = revision.into();
    ObservedAgent::from_host("terminal-1", Some(&reported("terminal-1")), Some(&working))
}

/// The prompt the phone just wrote (or one typed in the terminal) starts a
/// turn; that re-reads once, so it shows before the turn completes.
#[test]
fn a_turn_starting_rereads_the_transcript_once() {
    let idle = answer(&idle_agent(), None, |_, _, _| Ok(transcript()));
    let started = answer(&working_at("13"), idle.cursor, |_, _, _| Ok(transcript()));
    assert_eq!(started.outcome, TranscriptOutcome::Transcript);
    assert_eq!(
        started.cursor.as_ref().map(|cursor| cursor.turn_open),
        Some(true)
    );
}

/// A working agent reports progress on every step. An older phone polls
/// with a cursor that carries no position, so progress alone must not
/// re-read the provider file.
#[test]
fn progress_while_a_turn_runs_does_not_reread_the_transcript() {
    let started = answer(&working_at("13"), None, |_, _, _| Ok(transcript()));
    let result = answer(
        &working_at("40"),
        started.cursor.map(|cursor| ConversationCursor {
            transcript: None,
            ..cursor
        }),
        |_, _, _| panic!("progress alone must not read the transcript"),
    );
    assert_eq!(result.outcome, TranscriptOutcome::Unchanged);
    // The answer still reports where the runtime is now.
    assert_eq!(
        result.cursor.map(|cursor| cursor.runtime_revision),
        Some(40)
    );
}

/// The same turns, from the phone's cursor: what a working agent wrote
/// since the phone's read.
fn read_on(
    page_read: impl FnMut(&str, &str, ActivityPage) -> Result<ProviderConversationActivity, String>,
) -> HubConversationTranscriptResult {
    let started = answer(&working_at("13"), None, |_, _, _| Ok(transcript()));
    assert_eq!(
        started
            .cursor
            .as_ref()
            .and_then(|cursor| cursor.transcript.clone()),
        Some(position(100))
    );
    answer(&working_at("20"), started.cursor, page_read)
}

/// While the agent works, the phone's position is read on from: only the
/// appended messages cross, with where that read ended.
#[test]
fn a_working_agents_transcript_is_read_on_from_the_phones_position() {
    let mut pages = Vec::new();
    let result = read_on(|_, _, asked| {
        pages.push(asked);
        Ok(page(
            &[(ConversationTurnRole::Agent, "Reading the build log")],
            Some(180),
        ))
    });
    assert_eq!(
        pages,
        [ActivityPage::After(NewerCursor {
            offset: 100,
            file: "file-1".into(),
        })]
    );
    assert_eq!(result.outcome, TranscriptOutcome::Appended);
    assert_eq!(
        result
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>(),
        ["Reading the build log"]
    );
    let cursor = result.cursor.expect("a cursor");
    assert_eq!(cursor.transcript, Some(position(180)));
    assert_eq!(cursor.runtime_revision, 20);
}

#[test]
fn a_working_read_keeps_its_position_through_a_split_record() {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path().to_owned();
    let read = |provider: &str, id: &str, page| {
        dure_provider_transcript::activity_page_from_file(&path, provider, id, page)
    };
    let working = working_at("13");
    writeln!(file, r#"{{"type":"user","message":{{"content":"Run"}}}}"#).unwrap();
    let first = answer(&working, None, read);
    let line = r#"{"type":"assistant","message":{"content":"Done"}}"#;
    let (head, tail) = line.split_at(line.len() / 2);
    for part in [head, tail] {
        file.write_all(part.as_bytes()).unwrap();
        let pending = answer(&working, first.cursor.clone(), read);
        assert_eq!(pending.outcome, TranscriptOutcome::Unchanged, "{pending:?}");
        assert_eq!(pending.cursor, first.cursor);
        assert!(pending.entries.is_empty());
    }
    // An initial read can meet the same write. At turn end the last message
    // must be visible even if the provider never wrote the line break.
    let newest = answer(&working, None, read);
    assert_eq!(newest.cursor, first.cursor);
    assert_eq!(newest.entries.len(), 1);
    let ended = answer(&idle_agent(), newest.cursor.clone(), read);
    assert_eq!(ended.outcome, TranscriptOutcome::Transcript);
    assert_eq!(ended.entries.len(), 2);
    assert_eq!(ended.entries[1].text, "Done");
    writeln!(file).unwrap();
    let appended = answer(&working, newest.cursor, read);
    assert_eq!(appended.outcome, TranscriptOutcome::Appended);
    assert_eq!(appended.entries.len(), 1);
    assert_eq!(appended.entries[0].text, "Done");
    assert_eq!(
        answer(&working, appended.cursor, read).outcome,
        TranscriptOutcome::Unchanged
    );
}

/// The provider compacts the conversation while the agent works: its summary
/// is appended as one entry the phone draws as a row. Its text is empty, so
/// an older phone draws nothing for it.
#[test]
fn a_conversation_summary_is_appended_as_its_row() {
    let mut compacted = page(&[(ConversationTurnRole::Agent, "Summary")], Some(180));
    compacted.transcript.entries[0].origin = Some(TranscriptEntryOrigin::ConversationSummary {
        recorded_at: None,
        trigger: None,
        command: None,
    });
    let result = read_on(|_, _, _| Ok(compacted.clone()));
    assert_eq!(result.outcome, TranscriptOutcome::Appended);
    assert_eq!(result.entries.len(), 1);
    assert_eq!(result.entries[0].text, "");
    assert_eq!(
        result.entries[0]
            .summary
            .as_ref()
            .map(|summary| summary.text.as_str()),
        Some("Summary")
    );
    assert_eq!(
        result.cursor.and_then(|cursor| cursor.transcript),
        Some(position(180))
    );
}

/// An inbox that names one message for any wake.
struct Inbox;

impl InboxWakes for Inbox {
    fn told(&self, _: &str, _: u64) -> Vec<InboxMessage> {
        vec![InboxMessage {
            interaction_id: "message.1".into(),
            agent_name: Some("lead".into()),
            title: "#1573 is merged".into(),
            ..InboxMessage::default()
        }]
    }
}

/// Dure's wake typed during the turn is appended with its origin, which
/// names the messages behind it where the side keeps an inbox, and only says
/// one arrived where it keeps none (a server's gateway). Its prompt stays the
/// text an older phone shows.
#[test]
fn an_inbox_wake_is_appended_with_what_the_sides_inbox_names() {
    let prompt = dure_provider_transcript::inbox_wake::InboxWake::for_message("02cd4ff143f1");
    let woken = page(&[(ConversationTurnRole::User, prompt.as_str())], Some(180));
    let started = answer(&working_at("13"), None, |_, _, _| Ok(transcript()));
    let appended = |reads: EntryReads<'_>| {
        transcript_answer(
            &working_at("20"),
            None,
            started.cursor.as_ref(),
            MAX_TRANSCRIPT_BYTES,
            reads,
            |_, _, _| Ok(woken.clone()),
        )
    };

    let named = appended(EntryReads {
        inbox: Some(&Inbox),
        ..EntryReads::default()
    });
    assert_eq!(named.outcome, TranscriptOutcome::Appended);
    assert_eq!(named.entries[0].text, prompt);
    let Some(ConversationOrigin::InboxWake(wake)) = &named.entries[0].origin else {
        panic!("a wake");
    };
    assert_eq!(wake.messages, 1);
    assert_eq!(wake.told[0].agent_name.as_deref(), Some("lead"));

    let unnamed = appended(EntryReads::default());
    assert_eq!(
        unnamed.entries[0].origin,
        Some(ConversationOrigin::InboxWake(InboxWake {
            messages: 1,
            told: Vec::new(),
        }))
    );
}

/// Only the entries an answer can keep ask the side's inbox about their
/// wakes, newest first: a page may hold thousands, of which the phone asks
/// for its newest, and the entries keep their order.
#[test]
fn only_the_newest_entries_ask_about_their_wakes() {
    struct Counted(std::sync::Mutex<Vec<String>>);
    impl InboxWakes for Counted {
        fn told(&self, reference: &str, _: u64) -> Vec<InboxMessage> {
            self.0.lock().expect("asked").push(reference.to_owned());
            Vec::new()
        }
    }
    let prompts: Vec<String> = ["aaaaaaaaaaaa", "bbbbbbbbbbbb", "cccccccccccc"]
        .iter()
        .map(|reference| dure_provider_transcript::inbox_wake::InboxWake::for_message(reference))
        .collect();
    let entries: Vec<_> = prompts
        .iter()
        .map(|prompt| (ConversationTurnRole::User, prompt.as_str()))
        .collect();
    let inbox = Counted(std::sync::Mutex::default());
    let result = transcript_answer(
        &idle_agent(),
        Some(2),
        None,
        MAX_TRANSCRIPT_BYTES,
        EntryReads {
            inbox: Some(&inbox),
            ..EntryReads::default()
        },
        |_, _, _| Ok(page(&entries, Some(300))),
    );
    assert_eq!(result.entries.len(), 2);
    // Newest first, so a slow inbox leaves the oldest unnamed.
    assert_eq!(
        *inbox.0.lock().expect("asked"),
        ["cccccccccccc", "bbbbbbbbbbbb"]
    );
    assert_eq!(result.entries[0].text, prompts[1]);
}

/// A message typed during the turn names its images as a whole read does:
/// their records are the transcript's own offsets, whichever read found
/// them.
#[test]
fn an_appended_message_carries_its_images() {
    let mut typed = transcript();
    typed.newer_cursor = Some(NewerCursor {
        offset: 180,
        file: "file-1".into(),
    });
    typed.transcript.entries.truncate(1);
    let result = read_on(|_, _, _| Ok(typed.clone()));
    assert_eq!(result.outcome, TranscriptOutcome::Appended);
    assert_eq!(result.entries[0].text, "[Image #2] Run the tests");
    assert_eq!(
        result.entries[0]
            .images
            .iter()
            .map(|image| (image.record, image.index, image.paste_id))
            .collect::<Vec<_>>(),
        [(512, 0, Some(2))]
    );
}

/// Records that hold neither a message nor a tool call (the provider's own
/// bookkeeping) are `unchanged`, at the new position.
#[test]
fn appended_records_without_a_message_are_unchanged_at_their_end() {
    let result = read_on(|_, _, _| Ok(page(&[], Some(150))));
    assert_eq!(result.outcome, TranscriptOutcome::Unchanged);
    assert_eq!(
        result.cursor.and_then(|cursor| cursor.transcript),
        Some(position(150))
    );
}

fn tool_call(after_entries: usize, call_id: &str, state: ProviderToolState) -> ProviderToolCall {
    ProviderToolCall {
        after_entries,
        call_id: call_id.into(),
        name: "Bash".into(),
        state,
        input: serde_json::json!({"command": "cargo test"}),
    }
}

/// A whole read carries the calls between its messages by name and state,
/// never their input (#2015).
#[test]
fn a_transcript_carries_the_tool_calls_between_its_messages() {
    let mut read = transcript();
    read.tools = vec![tool_call(1, "call-1", ProviderToolState::Completed)];
    let result = answer(&idle_agent(), None, |_, _, _| Ok(read.clone()));
    assert_eq!(result.tools.len(), 1);
    let tool = &result.tools[0];
    assert_eq!(
        (tool.after_entries, tool.id.as_str(), tool.name.as_str()),
        (1, "call-1", "Bash")
    );
    assert_eq!(tool.state, AgentChatToolState::Completed);
    assert!(
        !serde_json::to_string(&result)
            .unwrap()
            .contains("cargo test")
    );
}

/// While the agent works it often appends calls alone, or the results of
/// calls the phone already shows: each is an appended answer, so the phone
/// shows the call running and then how it ended.
#[test]
fn appended_calls_and_results_without_a_message_are_appended() {
    let mut calls = page(&[], Some(150));
    calls.tools = vec![tool_call(0, "call-2", ProviderToolState::Running)];
    calls.results = vec![ProviderToolResult {
        call_id: "call-1".into(),
        state: ProviderToolState::Failed,
    }];
    let result = read_on(|_, _, _| Ok(calls.clone()));
    assert_eq!(result.outcome, TranscriptOutcome::Appended);
    assert!(result.entries.is_empty());
    assert_eq!(
        result
            .tools
            .iter()
            .map(|tool| (tool.after_entries, tool.id.as_str(), tool.state))
            .collect::<Vec<_>>(),
        [(0, "call-2", AgentChatToolState::Running)]
    );
    assert_eq!(
        result
            .tool_results
            .iter()
            .map(|ended| (ended.id.as_str(), ended.state))
            .collect::<Vec<_>>(),
        [("call-1", AgentChatToolState::Failed)]
    );
    assert_eq!(
        result.cursor.and_then(|cursor| cursor.transcript),
        Some(position(150))
    );
}

/// Whatever the read after the position cannot answer is read whole:
/// another file or a cut one, more appended than one read reaches back
/// over, a read that names no end, more than one answer holds.
#[test]
fn an_appended_read_that_cannot_answer_reads_the_transcript_whole() {
    let cannot_reach_back = || {
        let mut appended = page(&[(ConversationTurnRole::Agent, "step")], Some(9_000));
        appended.older_cursor = Some(4_000);
        Ok(appended)
    };
    let no_end = || Ok(page(&[(ConversationTurnRole::Agent, "step")], None));
    let failed = || Err("provider transcript was replaced since the newer read".to_string());
    let cases: [&dyn Fn() -> Result<ProviderConversationActivity, String>; 3] =
        [&cannot_reach_back, &no_end, &failed];
    for appended in cases {
        let mut pages = Vec::new();
        let result = read_on(|_, _, asked| {
            let answer = if matches!(asked, ActivityPage::After(_)) {
                appended()
            } else {
                Ok(transcript())
            };
            pages.push(asked);
            answer
        });
        assert_eq!(pages.last(), Some(&ActivityPage::Live));
        assert_eq!(result.outcome, TranscriptOutcome::Transcript);
        assert_eq!(
            result.cursor.and_then(|cursor| cursor.transcript),
            Some(position(100))
        );
    }

    let started = answer(&working_at("13"), None, |_, _, _| Ok(transcript()));
    let more_than_asked = transcript_answer(
        &working_at("20"),
        Some(1),
        started.cursor.as_ref(),
        MAX_TRANSCRIPT_BYTES,
        EntryReads::default(),
        |_, _, asked| match asked {
            ActivityPage::After(_) => Ok(page(
                &[
                    (ConversationTurnRole::Agent, "first"),
                    (ConversationTurnRole::Agent, "second"),
                ],
                Some(300),
            )),
            ActivityPage::Live => Ok(transcript()),
            other => panic!("unexpected working read: {other:?}"),
        },
    );
    assert_eq!(more_than_asked.outcome, TranscriptOutcome::Transcript);
    assert_eq!(more_than_asked.entries.len(), 1);
}

#[test]
fn a_completed_turn_or_another_conversation_rereads_the_transcript() {
    let first = answer(&idle_agent(), None, |_, _, _| Ok(transcript()));
    let mut completed = runtime(
        "terminal-1",
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::None,
    );
    completed.turn_completed_count = "4".into();
    let next_turn = ObservedAgent::from_host(
        "terminal-1",
        Some(&reported("terminal-1")),
        Some(&completed),
    );
    let cleared = ObservedAgent::from_host(
        "terminal-1",
        Some(&identity(
            "terminal-1",
            "conversation-2",
            ProviderConversationIdentitySource::ProviderEvent,
        )),
        Some(&runtime(
            "terminal-1",
            AgentRuntimeActivity::Waiting,
            AgentRuntimeAttention::None,
        )),
    );
    for observed in [next_turn, cleared] {
        let again = first.cursor.clone();
        let result = answer(&observed, again, |_, _, _| Ok(transcript()));
        assert_eq!(result.outcome, TranscriptOutcome::Transcript);
    }
}

#[test]
fn without_runtime_state_the_cursor_never_vouches_for_unchanged() {
    let observed = ObservedAgent::from_host("terminal-1", Some(&reported("terminal-1")), None);
    let first = answer(&observed, None, |_, _, _| Ok(transcript()));
    let again = first.cursor;
    let result = answer(&observed, again, |_, _, _| Ok(transcript()));
    assert_eq!(result.outcome, TranscriptOutcome::Transcript);
}

/// An ended session is read from the conversation its host recorded: the
/// whole transcript every time, with its last answer, and a cursor that
/// names the ended generation and vouches for nothing.
#[test]
fn an_ended_session_reads_its_recorded_conversation_whole() {
    let observed = ObservedAgent::ended("terminal-1", "codex", "conversation-9".into());
    let first = answer(&observed, None, |provider, conversation, page| {
        assert_eq!((provider, conversation), ("codex", "conversation-9"));
        assert_eq!(page, ActivityPage::Newest);
        Ok(transcript())
    });
    assert_eq!(first.outcome, TranscriptOutcome::Transcript);
    assert_eq!(first.provider.as_deref(), Some("codex"));
    assert_eq!(first.conversation_id.as_deref(), Some("conversation-9"));
    assert_eq!(first.final_response.as_deref(), Some("All green."));
    assert_eq!(first.entries.len(), 2);
    let cursor = first.cursor.clone().unwrap();
    assert_eq!(cursor.terminal_epoch, "terminal-1");
    assert_eq!(
        (
            cursor.turn_completed_count,
            cursor.turn_open,
            cursor.runtime_revision
        ),
        (0, false, 0)
    );
    let again = answer(&observed, first.cursor, |_, _, page| {
        assert_eq!(page, ActivityPage::Newest);
        Ok(transcript())
    });
    assert_eq!(again.outcome, TranscriptOutcome::Transcript);
}

#[test]
fn an_agent_without_a_conversation_has_nothing_to_read() {
    let observed = ObservedAgent::from_host("terminal-1", None, None);
    let result = answer(&observed, None, |_, _, _| panic!("no conversation to read"));
    assert_eq!(result.code, Some(ConversationRefusal::ConversationUnknown));
}

#[test]
fn a_transcript_the_reader_cannot_open_is_a_typed_refusal() {
    let result = answer(&idle_agent(), None, |_, _, _| {
        Err("provider conversation was not found".into())
    });
    assert_eq!(result.outcome, TranscriptOutcome::Refused);
    assert_eq!(
        result.code,
        Some(ConversationRefusal::TranscriptUnavailable)
    );
    assert!(result.detail.unwrap().contains("not found"));
}

/// A reader that reads only whole: its pages name no position, so the
/// answers carry none, and the cursor the phone echoes back is answered
/// `unchanged` without a read while the turns are the same, idle or working.
#[test]
fn a_whole_reads_answers_name_no_position() {
    let whole = |expected| {
        move |_: &str, _: &str, page: ActivityPage| {
            assert_eq!(page, expected, "a whole read is only asked for the newest");
            Ok(ProviderConversationActivity::from(transcript().transcript))
        }
    };
    let first = transcript_answer(
        &idle_agent(),
        Some(50),
        None,
        MAX_TRANSCRIPT_BYTES,
        EntryReads::default(),
        whole(ActivityPage::Newest),
    );
    assert_eq!(first.outcome, TranscriptOutcome::Transcript);
    assert_eq!(first.entries.len(), 2);
    assert_eq!(
        first.cursor,
        Some(ConversationCursor {
            terminal_epoch: "terminal-1".into(),
            conversation_id: "conversation-1".into(),
            turn_completed_count: 3,
            turn_open: false,
            runtime_revision: 12,
            transcript: None,
        })
    );
    for (read, again, expected) in [
        (idle_agent(), idle_agent(), ActivityPage::Newest),
        (working_at("13"), working_at("40"), ActivityPage::Live),
    ] {
        let first = answer(&read, None, whole(expected));
        let unchanged = answer(&again, first.cursor.clone(), |_, _, _| {
            panic!("the same turns are not read again")
        });
        assert_eq!(unchanged.outcome, TranscriptOutcome::Unchanged);
        assert_eq!(unchanged.cursor.and_then(|cursor| cursor.transcript), None);
    }
}

/// Each side fits its answer to its own carrier: the newest messages that fit
/// `max_bytes`, and what was appended only when all of it does.
#[test]
fn the_answer_fits_the_frame_the_side_names() {
    let long = "x".repeat(MAX_ENTRY_TEXT_BYTES);
    let heavy = |newer: Option<u64>| {
        let texts: Vec<_> = (0..8)
            .map(|_| (ConversationTurnRole::Agent, long.as_str()))
            .collect();
        page(&texts, newer)
    };
    let small = 4 * MAX_ENTRY_TEXT_BYTES;

    let hub = answer(&idle_agent(), None, |_, _, _| Ok(heavy(Some(100))));
    assert_eq!(hub.entries.len(), 8);
    let fitted = transcript_answer(
        &idle_agent(),
        None,
        None,
        small,
        EntryReads::default(),
        |_, _, _| Ok(heavy(Some(100))),
    );
    assert!(!fitted.entries.is_empty() && fitted.entries.len() < 8);
    assert!(!fitted.history_complete);

    // What was appended fits the hub's frame but not the small one, so only
    // the small one reads the newest messages instead.
    let started = answer(&working_at("13"), None, |_, _, _| Ok(transcript()));
    let read_on = |max_bytes: usize| {
        let mut pages = Vec::new();
        let answer = transcript_answer(
            &working_at("20"),
            None,
            started.cursor.as_ref(),
            max_bytes,
            EntryReads::default(),
            |_, _, asked| {
                pages.push(asked.clone());
                Ok(match asked {
                    ActivityPage::After(_) => heavy(Some(900_000)),
                    ActivityPage::Live => transcript(),
                    other => panic!("unexpected working read: {other:?}"),
                })
            },
        );
        (answer.outcome, pages.last().cloned())
    };
    assert!(matches!(
        read_on(MAX_TRANSCRIPT_BYTES),
        (TranscriptOutcome::Appended, Some(ActivityPage::After(_)))
    ));
    assert_eq!(
        read_on(small),
        (TranscriptOutcome::Transcript, Some(ActivityPage::Live))
    );
}
