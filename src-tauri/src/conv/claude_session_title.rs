use super::{clip, message_title::last_message_title_from_windows, user_text};
use dure_provider_profile::transcript::claude_turn;
use serde_json::Value;
use std::{fs, path::Path};

/// What a conversation with neither a name nor a message is called.
pub(super) const UNTITLED: &str = "(Untitled)";

/// Read provider-owned names from the existing bounded transcript windows.
/// User names outrank generated names even when only the prefix has the rename.
pub(super) fn named_title(prefix: &str, suffix: Option<&str>, id: &str) -> Option<String> {
    let mut generated = None;
    for content in [suffix, Some(prefix)].into_iter().flatten() {
        for value in content
            .lines()
            .rev()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        {
            if !matches!(
                value.get("type").and_then(Value::as_str),
                Some("custom-title" | "ai-title" | "summary")
            ) || value
                .get("sessionId")
                .is_some_and(|session| session.as_str() != Some(id))
            {
                continue;
            }
            let title = |field| {
                value.get(field).and_then(Value::as_str).and_then(|text| {
                    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    (!text.is_empty()).then(|| clip(&text))
                })
            };
            if let Some(custom) = title("customTitle") {
                return Some(custom);
            }
            if generated.is_none() {
                generated = title("aiTitle");
            }
        }
    }
    generated
}

/// A conversation's name, or without one the last message someone wrote.
pub(super) fn title(content: &str, id: &str) -> Option<String> {
    named_title(content, None, id)
        .or_else(|| last_message_title_from_windows(Some(content), None, claude_turn))
}

/// The title of a conversation, and the first meaningful user UUID as the
/// identity of the segments one conversation was copied into.
pub(super) fn title_and_identity(path: &Path) -> (String, Option<String>) {
    let content = fs::read_to_string(path).unwrap_or_default();
    let identity = content
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|value| {
            value.get("type").and_then(Value::as_str) == Some("user")
                && user_text(value).is_some_and(|text| {
                    let text = text.trim();
                    !text.is_empty() && !text.starts_with('<') && !text.starts_with("Caveat:")
                })
        })
        .find_map(|value| Some(value.get("uuid")?.as_str()?.to_owned()));
    let id = path.file_stem().and_then(|value| value.to_str());
    (
        id.and_then(|id| title(&content, id))
            .unwrap_or_else(|| UNTITLED.into()),
        identity,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_windows_preserve_custom_names_over_generated_names() {
        let prefix =
            r#"{"type":"custom-title","customTitle":"  My\n session  ","sessionId":"one"}"#;
        let suffix = r#"{"type":"ai-title","aiTitle":"Generated name","sessionId":"one"}
{"type":"custom-title","customTitle":"Other conversation","sessionId":"two"}
{"type":"custom-title","customTitle":"   ","sessionId":"one"}
{"type":"user","customTitle":"Prompt data","message":{"content":"Continue"}}
{"type":"custom-title","customTitle":"partial"#;
        assert_eq!(
            named_title(prefix, Some(suffix), "one").as_deref(),
            Some("My session")
        );
        assert_eq!(
            named_title("", Some(suffix), "one").as_deref(),
            Some("Generated name")
        );
    }

    #[test]
    fn metadata_without_a_name_leaves_the_prompt_fallback_available() {
        assert_eq!(
            named_title(r#"{"type":"summary","summary":"A summary"}"#, None, "one"),
            None
        );
        assert_eq!(
            named_title(
                r#"{"type":"summary","customTitle":"Named session"}"#,
                None,
                "one"
            )
            .as_deref(),
            Some("Named session")
        );
    }
}
