use super::*;
use crate::{
    ConversationTurnRole, ProviderConversationActivity, TranscriptEntryOrigin, activity_from_file,
    claude_turn, codex_turn,
};
use serde_json::json;
use std::io::Write;

const AT: &str = "2026-12-13T05:41:07.000Z";

/// A summary as Claude Code 2.1.346 records it, with its notes around it.
fn claude_summary() -> Value {
    json!({"type": "user", "isCompactSummary": true, "isVisibleInTranscriptOnly": true,
    "timestamp": AT, "message": {"role": "user", "content": concat!(
        "<artifact-content-authored-by-others/>\n",
        "This session is being continued from a previous conversation.\n\n",
        "<system-reminder>\n",
        "<tools-used-before-summary>Bash, Edit</tools-used-before-summary>\n",
        "</system-reminder>\n",
        "Summary:\n",
        "1. Primary Request:\n",
        "   Fix `<lane>` and <system-reminder> in the menu.\n",
        "<remote-control-device-report/>\n",
    )}})
}

fn read(provider: &str, records: &[Value]) -> ProviderConversationActivity {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    for record in records {
        writeln!(file, "{record}").unwrap();
    }
    activity_from_file(file.path(), provider, "test").unwrap()
}

fn summarized_at(at: Option<&str>) -> Option<TranscriptEntryOrigin> {
    Some(TranscriptEntryOrigin::ConversationSummary {
        recorded_at: at.map(str::to_owned),
    })
}

/// A compaction in the middle of a turn: the summary stands in its place as
/// no one's message, so the turn goes on around it.
#[test]
fn claudes_summary_is_an_entry_of_its_own_and_no_turn() {
    assert_eq!(claude_turn(&claude_summary()), None);
    let reply = |text: &str| {
        json!({"type": "assistant", "message": {"stop_reason": "end_turn",
            "content": [{"type": "text", "text": text}]}})
    };
    let read = read(
        "claude",
        &[
            json!({"type": "user", "message": {"content": "Fix the menu"}}),
            reply("Fixed"),
            json!({"type": "system", "subtype": "compact_boundary", "content": "Conversation compacted"}),
            claude_summary(),
        ],
    );
    let entries = &read.transcript.entries;
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[2].role, ConversationTurnRole::Agent);
    assert_eq!(entries[2].origin, summarized_at(Some(AT)));
    assert_eq!(
        entries[2].text,
        "This session is being continued from a previous conversation.\n\n\
         Summary:\n1. Primary Request:\n   Fix `<lane>` and <system-reminder> in the menu."
    );
    assert_eq!(
        read.transcript.final_response.as_deref(),
        Some("Fixed"),
        "a compaction takes nothing back from the turn before it"
    );
    assert_eq!(
        serde_json::to_value(&entries[2]).unwrap()["origin"],
        json!({"kind": "conversation_summary", "recordedAt": AT})
    );
}

/// The person's own message that quotes a summary is theirs: only the
/// record's mark says what Claude Code wrote.
#[test]
fn the_mark_says_what_is_a_summary_and_not_the_words() {
    let mut quoted = claude_summary();
    quoted["isCompactSummary"] = json!(false);
    let read = read("claude", &[quoted]);
    assert_eq!(read.transcript.entries[0].role, ConversationTurnRole::User);
    assert_eq!(read.transcript.entries[0].origin, None);
}

#[test]
fn codexs_compaction_reads_with_or_without_its_summary() {
    let compacted = |message: &str| {
        json!({"type": "compacted", "timestamp": AT, "payload": {"message": message,
            "replacement_history": [{"type": "message", "role": "user",
                "content": [{"type": "input_text", "text": "Fix the menu"}]}]}})
    };
    assert_eq!(codex_turn(&compacted("What was done")), None);
    let read = read("codex", &[compacted("What was done"), compacted("")]);
    let shown: Vec<_> = read
        .transcript
        .entries
        .iter()
        .map(|entry| (entry.text.as_str(), entry.origin.clone()))
        .collect();
    assert_eq!(
        shown,
        [
            ("What was done", summarized_at(Some(AT))),
            ("", summarized_at(Some(AT)))
        ]
    );
}

#[test]
fn only_claudes_own_notes_leave_the_text() {
    for (recorded, shown) in [
        (
            "<tools-used-before-summary>Bash</tools-used-before-summary>\nSummary",
            "Summary",
        ),
        (
            "<system-reminder>\nnever closed\nSummary",
            "<system-reminder>\nnever closed\nSummary",
        ),
        (
            "use <system-reminder>x</system-reminder> here",
            "use <system-reminder>x</system-reminder> here",
        ),
        ("<lane>\nSummary\n</lane>", "<lane>\nSummary\n</lane>"),
    ] {
        assert_eq!(without_claude_notes(recorded), shown);
    }
}
