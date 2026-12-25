//! The text a prompt with attached files is delivered as (#1749): the
//! person's words, a blank line, then one reference line per saved file, by
//! its absolute path. A line calls its file what it is: an image where every
//! view shows it as one (`is_shown_picture`), a file otherwise, and the
//! pictures' lines come first. Agents read a file by path, and every reader
//! of a conversation recognizes the trailing reference lines: the desktop
//! shows the pictures, the phone and the CLI list the files
//! (`splitPromptAttachments`).
//!
//! The format's authority is `buildPromptWithAttachments` and
//! `splitPromptAttachments` in `cli/lib/contracts/prompt-attachments.mjs`,
//! which the desktop composers and every reader use. This is its Rust copy:
//! the backend writes the files of a start and a phone's pictures with it,
//! and a reader names a message's attached pictures with it. Both copies are
//! held to `crates/dure-app/testdata/prompt-attachments-v1.json`, so they
//! cannot drift.

/// The prompt that delivers `text` with the files saved at `paths`: the
/// pictures' lines first, then the other files', each kind in the order
/// given. A reader from before the line told the two apart (#3634) knows
/// only `image` and reads the lines from the last one up, so it takes all of
/// a message's lines or none, and never gives a picture another file's
/// place.
#[must_use]
pub fn prompt_with_attachments(text: &str, paths: &[impl AsRef<str>]) -> String {
    let body = text.trim_matches(is_script_whitespace);
    if paths.is_empty() {
        return body.to_string();
    }
    let of_kind = |picture: bool| {
        let kind = if picture { PICTURE } else { OTHER_FILE };
        paths
            .iter()
            .map(AsRef::as_ref)
            .filter(move |path| is_shown_picture(path) == picture)
            .map(move |path| (kind, path))
    };
    let references = of_kind(true)
        .chain(of_kind(false))
        .enumerate()
        .map(|(index, (kind, path))| {
            format!(
                "{REFERENCE_START}{kind} {} before starting: {path}",
                index + 1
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

/// The reference lines as they were written before a line told a picture
/// from another file (#3634): every file an image, in the order given.
/// Conversations from then hold them, where a file's line can stand between
/// two pictures', and a start planned then holds their digest.
#[must_use]
pub fn earlier_reference_lines(paths: &[impl AsRef<str>]) -> String {
    paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            format!(
                "{REFERENCE_START}{PICTURE} {} before starting: {}",
                index + 1,
                path.as_ref()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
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
/// What a reference line calls a picture every view shows, and any other
/// file.
const PICTURE: &str = "image";
const OTHER_FILE: &str = "file";

/// The extensions of the pictures a view can show.
const SHOWN_PICTURE_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

/// Whether the file at `path` is a picture every view shows, by the
/// extension of its name in any case: the authority's `isShownImageFile` of
/// its `attachmentFileName`. The name is read from the text alone, as a
/// reader on another system reads it: after the last `/` of a path that
/// starts with one, after the last `/` or `\` of any other.
pub(crate) fn is_shown_picture(path: &str) -> bool {
    let separators: &[char] = if path.starts_with('/') {
        &['/']
    } else {
        &['/', '\\']
    };
    let name = path.rfind(separators).map_or(path, |at| &path[at + 1..]);
    name.rfind('.').is_some_and(|dot| {
        dot > 0
            && SHOWN_PICTURE_EXTENSIONS
                .iter()
                .any(|shown| shown.eq_ignore_ascii_case(&name[dot + 1..]))
    })
}

/// The path a reference line names: the authority's
/// `/^Read the attached (?:image|file) \d+ before starting: ((?:\/|[A-Za-z]:[\\/]|\\\\).+)$/`,
/// where `\d` is an ASCII digit and `.` any character but a line terminator.
/// Either word reads: every file was written as an image before the line
/// told the two apart (#3634).
fn reference_path(line: &str) -> Option<&str> {
    let rest = line.strip_prefix(REFERENCE_START)?;
    let rest = [PICTURE, OTHER_FILE]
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
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Case {
        case: String,
        text: String,
        paths: Vec<String>,
        prompt: String,
        /// The paths in the order of their lines, where the writer moved a
        /// picture before another file.
        written: Option<Vec<String>>,
        earlier_reader: EarlierReader,
    }

    /// How many of a prompt's lines a reader from before #3910 takes.
    #[derive(Deserialize, PartialEq, Debug)]
    #[serde(rename_all = "lowercase")]
    enum EarlierReader {
        All,
        None,
    }

    /// The reader every phone and server ran before it took both words
    /// (#3910), as it was written then: one word, the lines from the last one
    /// up.
    fn earlier_reader(prompt: &str) -> Vec<&str> {
        let terminator = |character| matches!(character, '\r' | '\u{2028}' | '\u{2029}');
        let mut paths: Vec<&str> = prompt
            .rsplit('\n')
            .map_while(|line| {
                let rest = line.strip_prefix("Read the attached image ")?;
                let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                let path = rest[digits..].strip_prefix(" before starting: ")?;
                (digits > 0 && is_absolute_attachment_path(path) && !path.contains(terminator))
                    .then_some(path)
            })
            .collect();
        paths.reverse();
        paths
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
            let written = case.written.as_ref().unwrap_or(&case.paths);
            let (body, paths) = split_prompt_attachments(&case.prompt);
            assert_eq!(&paths, written, "{}", case.case);
            let words = if case.paths.is_empty() {
                case.prompt.as_str()
            } else {
                case.text.trim_matches(is_script_whitespace)
            };
            assert_eq!(body, words, "{}", case.case);
            // A reader that has not updated takes every line of a message
            // or none.
            let none = Vec::new();
            let taken = match case.earlier_reader {
                EarlierReader::All => written,
                EarlierReader::None => &none,
            };
            assert_eq!(&earlier_reader(&case.prompt), taken, "{}", case.case);
            // The earlier lines read whole, in the order given, by both.
            let earlier = earlier_reference_lines(&case.paths);
            assert_eq!(earlier_reader(&earlier), case.paths, "{}", case.case);
            assert_eq!(
                split_prompt_attachments(&earlier).1,
                case.paths,
                "{}",
                case.case
            );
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
