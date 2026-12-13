//! A conversation's recent prompts as the app receives them.
//!
//! The readers, here and on an SSH host, keep each prompt as the provider
//! recorded it. The app gets it as the shared transcript reader gives a
//! message: as it was sent, a command as it was typed, with a typed origin
//! when Dure wrote it (`ProviderTranscriptEntry::asked`).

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
            .filter_map(ProviderTranscriptEntry::asked),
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

    /// Claude Code appends a command after its caveat. A read of only what
    /// was appended sees the command alone, and reads the caveat again.
    #[test]
    fn a_command_below_its_caveat_is_no_prompt_however_the_file_grew() {
        use std::io::Write;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("grown.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        let mut last_prompt_after = |record: serde_json::Value| {
            let mut record = record;
            record["type"] = json!("user");
            record["timestamp"] = json!("2026-12-13T00:00:00Z");
            writeln!(file, "{record}").unwrap();
            let metadata = presentation_metadata::file_activity("claude", "grown", &path).unwrap();
            let prompts = serde_json::to_value(metadata).unwrap()["recentPrompts"].clone();
            prompts.as_array().unwrap().last().map(|prompt| prompt["text"].clone())
        };
        let command = |name: &str, args: &str| {
            json!({"message": {"content": format!("<command-name>{name}</command-name>\n<command-args>{args}</command-args>")}})
        };
        let menu = Some(json!("Fix the menu"));
        assert_eq!(last_prompt_after(json!({"message": {"content": "Fix the menu"}})), menu);
        assert_eq!(
            last_prompt_after(json!({"isMeta": true, "message": {"content":
                "<local-command-caveat>Not a request.</local-command-caveat>"}})),
            menu
        );
        assert_eq!(last_prompt_after(command("/compact", "")), menu);
        assert_eq!(
            last_prompt_after(json!({"message": {"content":
                "<local-command-stdout>\u{1b}[2mCompacted\u{1b}[22m</local-command-stdout>"}})),
            menu
        );
        assert_eq!(
            last_prompt_after(command("/plan", "Add touch support")),
            Some(json!("/plan Add touch support"))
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
