//! The text a prompt with attached files is delivered as (#1749): the
//! person's words, a blank line, then one reference line per saved file, by
//! its absolute path. Agents read a picture by path, and every reader of a
//! conversation recognizes the trailing reference lines: the desktop shows
//! the pictures, the phone and the CLI list the files
//! (`splitPromptAttachments`).
//!
//! The format's authority is `buildPromptWithAttachments` and
//! `splitPromptAttachments` in `cli/lib/contracts/prompt-attachments.mjs`,
//! which the desktop composers and every reader use. This is its Rust copy:
//! the backend's phone hub writes a phone's pictures with it, and a reader
//! names a message's attached pictures with it. Both copies are held to
//! `crates/dure-app/testdata/prompt-attachments-v1.json`, so they cannot
//! drift.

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
                "{REFERENCE_START}{WRITTEN_KIND} {} before starting: {}",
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

/// A delivered prompt's own words and the paths its trailing reference
/// lines name, in order, as `splitPromptAttachments` reads them. Only the
/// trailing block of reference lines counts: a lookalike line inside the
/// words stays words, and a prompt without references comes back whole.
#[must_use]
pub fn split_prompt_attachments(text: &str) -> (String, Vec<&str>) {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut end = lines.len();
    let mut paths = Vec::new();
    while end > 0 {
        let Some(path) = reference_path(lines[end - 1]) else {
            break;
        };
        paths.push(path);
        end -= 1;
    }
    if paths.is_empty() {
        return (text.to_string(), paths);
    }
    paths.reverse();
    let body = lines[..end].join("\n");
    (
        body.trim_end_matches(is_script_whitespace).to_string(),
        paths,
    )
}

const REFERENCE_START: &str = "Read the attached ";
/// What a line calls its file. Every line is written with `image`; a reader
/// takes `file` too, the word for a file that is no picture, which the
/// authority writes only once every reader in use takes both (#3634).
const WRITTEN_KIND: &str = "image";
const READ_KINDS: [&str; 2] = [WRITTEN_KIND, "file"];

/// The path a reference line names: the authority's
/// `/^Read the attached (?:image|file) \d+ before starting: ((?:\/|[A-Za-z]:[\\/]|\\\\).+)$/`,
/// where `\d` is an ASCII digit and `.` any character but a line terminator.
fn reference_path(line: &str) -> Option<&str> {
    let rest = line.strip_prefix(REFERENCE_START)?;
    let rest = READ_KINDS
        .iter()
        .find_map(|kind| rest.strip_prefix(kind)?.strip_prefix(' '))?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let path = rest[digits..].strip_prefix(" before starting: ")?;
    let terminator = |character: char| matches!(character, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    (is_absolute_attachment_path(path) && !path.chars().any(terminator)).then_some(path)
}

fn is_absolute_attachment_path(path: &str) -> bool {
    if let Some(rest) = path.strip_prefix('/') {
        return !rest.is_empty();
    }
    if let Some(rest) = path.strip_prefix(r"\\") {
        return !rest.is_empty();
    }
    let bytes = path.as_bytes();
    bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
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
        splits: Vec<Split>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Case {
        case: String,
        text: String,
        paths: Vec<String>,
        prompt: String,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Split {
        case: String,
        prompt: String,
        body: String,
        paths: Vec<String>,
    }

    fn vectors() -> Vectors {
        serde_json::from_str(include_str!("../../testdata/prompt-attachments-v1.json"))
            .expect("the vectors read")
    }

    #[test]
    fn prompts_follow_the_shared_vectors_both_ways() {
        let vectors = vectors();
        assert_eq!(vectors.schema_version, 1);
        assert!(!vectors.cases.is_empty());
        for case in &vectors.cases {
            assert_eq!(
                prompt_with_attachments(&case.text, &case.paths),
                case.prompt,
                "{}",
                case.case
            );
            let (body, paths) = split_prompt_attachments(&case.prompt);
            assert_eq!(paths, case.paths, "{}", case.case);
            let words = if case.paths.is_empty() {
                case.prompt.as_str()
            } else {
                case.text.trim_matches(is_script_whitespace)
            };
            assert_eq!(body, words, "{}", case.case);
        }
    }

    #[test]
    fn splits_follow_the_shared_vectors() {
        let vectors = vectors();
        assert!(!vectors.splits.is_empty());
        for case in &vectors.splits {
            let (body, paths) = split_prompt_attachments(&case.prompt);
            assert_eq!(body, case.body, "{}", case.case);
            assert_eq!(paths, case.paths, "{}", case.case);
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
