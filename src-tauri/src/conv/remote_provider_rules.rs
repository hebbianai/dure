//! The provider rules the presentation metadata's remote reader runs with.
//!
//! It reads a registered SSH host's transcripts with a Python script
//! (`remote_presentation_metadata`). What tells the person's message apart
//! from the context a provider writes itself is defined once, in
//! `dure-provider-transcript`, and written into the script when its command
//! is built, so the readers here and on the host follow the same list.

use dure_provider_profile::transcript::{
    context_injection_prefixes, CLAUDE_COMMAND_CAVEATS, CLAUDE_OUTPUT_TAGS, CLAUDE_WRITTEN_FLAGS,
    CLAUDE_WRITTEN_ORIGINS, CODEX_TEXT_PART_TYPES,
};

/// `script` with each rule's placeholder replaced by a Python tuple of its
/// strings: `__CODEX_TEXT_PARTS__`, `__CODEX_CONTEXT_PREFIXES__`,
/// `__CLAUDE_CONTEXT_PREFIXES__`, `__CLAUDE_WRITTEN_FLAGS__`,
/// `__CLAUDE_WRITTEN_ORIGINS__`, `__CLAUDE_COMMAND_CAVEATS__` and
/// `__CLAUDE_OUTPUT_TAGS__`.
pub(super) fn with_provider_rules(script: &str) -> String {
    let rules: [(&str, Vec<&str>); 7] = [
        ("__CODEX_TEXT_PARTS__", CODEX_TEXT_PART_TYPES.to_vec()),
        (
            "__CODEX_CONTEXT_PREFIXES__",
            context_injection_prefixes("codex").collect(),
        ),
        (
            "__CLAUDE_CONTEXT_PREFIXES__",
            context_injection_prefixes("claude").collect(),
        ),
        ("__CLAUDE_WRITTEN_FLAGS__", CLAUDE_WRITTEN_FLAGS.to_vec()),
        (
            "__CLAUDE_WRITTEN_ORIGINS__",
            CLAUDE_WRITTEN_ORIGINS.to_vec(),
        ),
        (
            "__CLAUDE_COMMAND_CAVEATS__",
            CLAUDE_COMMAND_CAVEATS.to_vec(),
        ),
        ("__CLAUDE_OUTPUT_TAGS__", CLAUDE_OUTPUT_TAGS.to_vec()),
    ];
    rules
        .iter()
        .fold(script.to_owned(), |script, (placeholder, values)| {
            script.replace(placeholder, &python_strings(values))
        })
}

/// A Python tuple literal of `values`. A JSON string is also a Python
/// string literal with the same value.
fn python_strings(values: &[&str]) -> String {
    let items = values
        .iter()
        .map(|value| format!("{},", serde_json::Value::from(*value)))
        .collect::<String>();
    format!("({items})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_become_one_python_tuple_literal() {
        assert_eq!(python_strings(&[]), "()");
        assert_eq!(python_strings(&["Caveat:"]), r#"("Caveat:",)"#);
        assert_eq!(
            python_strings(&["<a>", "quote \" and \\ slash", "줄\n"]),
            r#"("<a>","quote \" and \\ slash","줄\n",)"#
        );
    }

    #[test]
    fn the_remote_command_carries_the_rules_filled_in() {
        let command = super::super::remote_presentation_metadata::remote_read_command();
        assert!(!command.contains("__"), "an unfilled rule in {command}");
        assert!(command.contains(r#""<system-reminder>","#));
    }
}
