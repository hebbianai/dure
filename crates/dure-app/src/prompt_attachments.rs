//! The text a prompt with attached files is delivered as (#1749): the
//! person's words, a blank line, then one reference line per saved file, by
//! its absolute path. Agents read a picture by path, and every reader of a
//! conversation recognizes the trailing reference lines: the desktop shows
//! the pictures, the phone and the CLI list the files
//! (`splitPromptAttachments`).
//!
//! The format's authority is `buildPromptWithAttachments` in
//! `cli/lib/contracts/prompt-attachments.mjs`, which the desktop composers
//! use. This is its Rust copy, for the backend's phone hub; both are held to
//! `testdata/prompt-attachments-v1.json`, so the two cannot drift.

/// The prompt that delivers `text` with the files saved at `paths`, in order.
#[must_use]
pub fn prompt_with_attachments(text: &str, paths: &[impl AsRef<str>]) -> String {
    let body = text.trim_matches(is_script_whitespace);
    if paths.is_empty() {
        return body.to_string();
    }
    let references = paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            format!(
                "Read the attached image {} before starting: {}",
                index + 1,
                path.as_ref()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    if body.is_empty() {
        references
    } else {
        format!("{body}\n\n{references}")
    }
}

/// What the authority's `String.prototype.trim` removes: Unicode white space
/// and line terminators, and the byte order mark, but not U+0085, which
/// Rust's `char::is_whitespace` counts.
fn is_script_whitespace(character: char) -> bool {
    (character.is_whitespace() && character != '\u{85}') || character == '\u{feff}'
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Vectors {
        schema_version: u32,
        #[allow(dead_code)]
        about: String,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Case {
        case: String,
        text: String,
        paths: Vec<String>,
        prompt: String,
    }

    #[test]
    fn prompts_follow_the_shared_vectors() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../testdata/prompt-attachments-v1.json"))
                .expect("the vectors read");
        assert_eq!(vectors.schema_version, 1);
        assert!(!vectors.cases.is_empty());
        for case in &vectors.cases {
            assert_eq!(
                prompt_with_attachments(&case.text, &case.paths),
                case.prompt,
                "{}",
                case.case
            );
        }
    }

    #[test]
    fn trims_as_the_authority_does() {
        assert!(is_script_whitespace('\u{feff}'));
        assert!(!is_script_whitespace('\u{85}'));
        assert!(is_script_whitespace('\u{3000}'));
        assert!(is_script_whitespace('\u{2028}'));
    }
}
