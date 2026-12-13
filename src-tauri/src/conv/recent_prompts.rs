//! A conversation's recent prompts as the app receives them.
//!
//! The readers, here and on an SSH host, keep each prompt as the provider
//! recorded it. The app gets it as the shared transcript reader gives a
//! message: as it was sent, with a typed origin when Dure wrote it, and
//! without what the provider wrote itself.

use dure_provider_profile::transcript::ProviderTranscriptEntry;
use serde::Serializer;

pub(super) fn serialize<S: Serializer>(
    recorded: &[String],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(
        recorded
            .iter()
            .cloned()
            .filter_map(ProviderTranscriptEntry::typed_prompt),
    )
}

#[cfg(test)]
mod tests {
    use crate::conv::{presentation_metadata, remote_presentation_metadata::RemoteMetadata};
    use serde_json::json;

    /// `dure_provider_profile::transcript::inbox_wake` owns these words.
    const WAKE: &str = "Dure inbox message: 02cd4ff143f1\nRead and acknowledge it with the installed dure-orchestration tools.";

    /// A wake as the app reads it, from this computer or an SSH host.
    fn read_wake() -> serde_json::Value {
        json!({"role": "user", "text": WAKE,
            "origin": {"kind": "inbox_wake", "reference": "02cd4ff143f1", "messages": 1}})
    }

    #[test]
    fn a_local_conversations_prompts_read_as_sent_and_name_a_wake() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("thread.jsonl");
        let recorded = [
            "Fix the flaky test".to_owned(),
            format!("\n\n<pasted_content id=\"49de\">\n{WAKE}\n</pasted_content id=\"49de\">\n"),
        ]
        .map(|text| {
            json!({"type": "user", "timestamp": "2026-12-13T00:00:00Z",
                "message": {"content": text}})
            .to_string()
        });
        std::fs::write(&path, recorded.join("\n") + "\n").unwrap();
        let metadata = presentation_metadata::file_activity("claude", "thread", &path).unwrap();
        assert_eq!(
            serde_json::to_value(metadata).unwrap()["recentPrompts"],
            json!([{"role": "user", "text": "Fix the flaky test"}, read_wake()])
        );
    }

    /// What Claude Code records around `/compact`, and what it writes where
    /// the person interrupted a turn: only the command is theirs. A reader
    /// cuts a long output short, so its tag may not close.
    #[test]
    fn a_command_reads_as_typed_and_what_it_printed_is_no_prompt() {
        let observed: RemoteMetadata = serde_json::from_value(json!({"recentPrompts": [
            "Fix the flaky test",
            "[Request interrupted by user]",
            "<command-name>/compact</command-name>\n            <command-message>compact</command-message>\n            <command-args></command-args>",
            "<local-command-stdout>\u{1b}[2mCompacted\u{1b}[22m</local-command-stdout>",
            "<bash-stdout>commit 1\ncommit 2",
        ]}))
        .unwrap();
        assert_eq!(
            serde_json::to_value(observed).unwrap()["recentPrompts"],
            json!([{"role": "user", "text": "Fix the flaky test"}, {"role": "user", "text": "/compact"}])
        );
    }

    #[test]
    fn an_ssh_hosts_prompts_are_read_the_same_way() {
        let observed: RemoteMetadata =
            serde_json::from_value(json!({"recentPrompts": [WAKE]})).unwrap();
        assert_eq!(
            serde_json::to_value(observed).unwrap()["recentPrompts"],
            json!([read_wake()])
        );
    }
}
