use super::{
    clip,
    message_title::{claude_message, last_message_title_from_windows, spoken},
    user_text,
};
use dure_provider_profile::transcript::{visit_metadata_lines, ConversationTurnRole};
use serde_json::Value;
use std::path::Path;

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
            let (custom, name) = names(&value, id);
            if custom.is_some() {
                return custom;
            }
            generated = generated.or(name);
        }
    }
    generated
}

fn names(value: &Value, id: &str) -> (Option<String>, Option<String>) {
    if !matches!(
        value.get("type").and_then(Value::as_str),
        Some("custom-title" | "ai-title" | "summary")
    ) || value
        .get("sessionId")
        .is_some_and(|session| session.as_str() != Some(id))
    {
        return (None, None);
    }
    let title = |field| {
        let text = value.get(field)?.as_str()?;
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        (!text.is_empty()).then(|| clip(&text))
    };
    (title("customTitle"), title("aiTitle"))
}

/// A conversation's name, or without one the last message someone wrote.
pub(super) fn title(content: &str, id: &str) -> Option<String> {
    named_title(content, None, id)
        .or_else(|| last_message_title_from_windows(Some(content), None, claude_message))
}

/// The title of a conversation, and the first meaningful user UUID as the
/// identity of the segments one conversation was copied into.
pub(super) fn title_and_identity(path: &Path) -> (String, Option<String>) {
    let id = path.file_stem().and_then(|value| value.to_str());
    let (mut custom, mut generated, mut prompt, mut identity) = (None, None, None, None);
    // Unlike the recent list, the picker honors a rename anywhere in the
    // file. Fold in file order, retaining only each kind's winning record.
    let mut valid = true;
    let read = visit_metadata_lines(path, 0, |line, _| {
        let Some(line) = line else {
            valid = false;
            return false;
        };
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return true;
        };
        if identity.is_none()
            && value.get("type").and_then(Value::as_str) == Some("user")
            && user_text(&value).is_some_and(|text| {
                let text = text.trim();
                !text.is_empty() && !text.starts_with('<') && !text.starts_with("Caveat:")
            })
        {
            identity = value.get("uuid").and_then(Value::as_str).map(str::to_owned);
        }
        if let Some(id) = id {
            let (rename, name) = names(&value, id);
            custom = rename.or(custom.take());
            generated = name.or(generated.take());
            if custom.is_none()
                && generated.is_none()
                && matches!(
                    value.get("type").and_then(Value::as_str),
                    Some("user" | "attachment")
                )
            {
                if let Some((ConversationTurnRole::User, text)) =
                    claude_message(&value).and_then(spoken)
                {
                    let title = clip(&text);
                    if !title.is_empty() {
                        prompt = Some(title);
                    }
                }
            }
        }
        true
    });
    if read.is_err() || !valid {
        return (UNTITLED.into(), None);
    }
    (
        custom
            .or(generated)
            .or(prompt)
            .unwrap_or_else(|| UNTITLED.into()),
        identity,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn full_history_preserves_middle_renames_identity_and_final_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("one.jsonl");
        let large = "x".repeat(2 * 1024 * 1024);
        let first = r#"{"type":"user","uuid":"first","message":{"content":"First"}}"#;
        let last = r#"{"type":"user","uuid":"last","message":{"content":"Last"}}"#;
        let noise = format!(r#"{{"type":"assistant","padding":"{large}"}}"#);
        let rename = r#"{"type":"custom-title","customTitle":"My name"}"#;
        for (middle, expected) in [(rename, "My name"), ("{}", "Last")] {
            let body = format!("{first}\n{noise}\n{middle}\n{noise}\n{last}");
            fs::write(&path, &body).unwrap();
            assert_eq!(title(&body, "one").as_deref(), Some(expected));
            assert_eq!(
                title_and_identity(&path),
                (expected.into(), Some("first".into()))
            );
        }
        fs::write(&path, format!("{first}\n{{\"type\":")).unwrap();
        assert_eq!(title_and_identity(&path).0, "First");
        fs::write(&path, [first.as_bytes(), b"\n\xff"].concat()).unwrap();
        assert_eq!(title_and_identity(&path), (UNTITLED.into(), None));
    }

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
