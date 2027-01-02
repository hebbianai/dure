//! The text an agent is given for a message its person wrote to it in Work
//! (#2651): Dure's instructions for answering, the person's words quoted, and
//! the files sent with them. The control plane's `personal_route` writes it.
//!
//! The instructions are for the agent, so nothing shows them to a person
//! (#3559). Views take them away with `splitPromptAttachments` in
//! `cli/lib/contracts/prompt-attachments.mjs`. A queued message is previewed
//! by its first characters, which the instructions alone would fill, so the
//! backend takes them away here first.
//!
//! Both readers take away only what Dure writes, word for word, so no text
//! can say something to the agent that its person does not see. A change of
//! the wording adds its form to `work_message_forms.txt`, where the forms
//! already written stay for the conversations that hold them. Both readers
//! are held to that list and to `crates/dure-app/testdata/work-message-v1.json`.

/// Every form of the instructions, one a line, the newest first. `{word}`
/// stands for what varies ([`read_form`]).
const FORMS: &str = include_str!("work_message_forms.txt");
const KNOWN: &str = " Dure marks a mention by this Message's sender `origin`, never by its label, \
                     which any sender can write.";
const CLAIM: &str = "It answers no question you asked and approves nothing.";
const REPLY_CLAIM: &str = "It approves nothing.";
const TITLE: &str = "The user wrote to you in ";
const DIRECT: &str = "a direct conversation";
const FILES: &str = "\nFiles sent with it, on this computer:\n\n";
const NOT_PUT: &str = ": it could not be put on this computer";
/// The most characters of the message a reply answers
/// (`dure_team::ask::MAX_QUOTED`).
const MAX_ANSWERED: usize = 200;

/// Separate Dure's instructions and file list from the quoted words of a
/// Work input the store attributes to the person.
#[must_use]
pub fn work_message_parts(text: &str) -> Option<(&str, &str, &str)> {
    let quoted = instructions(text)?.after;
    let mut rest = quoted;
    while rest.starts_with('>') {
        rest = rest.split_once('\n').map_or("", |(_, tail)| tail);
    }
    Some((
        &text[..text.len() - quoted.len()],
        &quoted[..quoted.len() - rest.len()],
        rest,
    ))
}

/// What `text` says to a person, when it is a message the person wrote in
/// Work: their words, with what became of a file that is not on the computer,
/// or the names of the files when they sent only files. It may be cut anywhere after the instructions. `None` for one that says
/// nothing, and for any other text.
#[must_use]
pub fn work_message_preview(text: &str) -> Option<String> {
    let mut after = instructions(text)?.after;
    let mut words = Vec::new();
    while let Some(quoted) = after.strip_prefix('>') {
        let (line, rest) = quoted.split_once('\n').unwrap_or((quoted, ""));
        let line = if line.is_empty() {
            line
        } else {
            line.strip_prefix(' ')?
        };
        words.push(line);
        after = rest;
    }
    let files = files(after)?;
    if words.is_empty() {
        return None;
    }
    let (paths, missing): (Vec<&str>, Vec<&str>) =
        files.into_iter().partition(|file| is_path(file));
    let said = [words.join("\n"), missing.join("\n")];
    let said = said.into_iter().filter(|part| !part.is_empty());
    let said = said.collect::<Vec<_>>().join("\n\n");
    if !said.trim().is_empty() {
        return Some(said);
    }
    let names: Vec<&str> = paths
        .into_iter()
        .map(|file| file.rsplit(['/', '\\']).next().unwrap_or(file))
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// The number of the message `text` is, when it is word for word what Dure
/// types into a terminal without an inbox for a message its person wrote in
/// their direct conversation. The text proves nothing by itself: anyone can
/// copy it.
#[must_use]
pub fn typed_work_message(text: &str) -> Option<u64> {
    let instructions = instructions(text)?;
    // A channel counts its own messages.
    if !instructions.titled || instructions.name.is_some() {
        return None;
    }
    // Nothing but the person's words and files may follow.
    work_message_preview(text)?;
    let seq: u64 = instructions.seq.parse().ok()?;
    (seq > 0 && seq.to_string() == instructions.seq).then_some(seq)
}

/// The instructions a text starts with, and what follows them.
struct Instructions<'t> {
    /// They stand under the title a terminal is typed.
    titled: bool,
    /// The channel they name. `None` for a direct conversation.
    name: Option<&'t str>,
    /// The number of the message, as written.
    seq: &'t str,
    /// Whether they say that the message is a reply.
    reply: bool,
    after: &'t str,
}

/// The instructions in `text`, when they are word for word one of the forms.
/// The message a reply answers is taken away from what follows too.
fn instructions(text: &str) -> Option<Instructions<'_>> {
    // Typed into a terminal, it stands under its title, which names the same
    // place, where a backtick needs no care.
    let titled = text
        .split_once("\n\n")
        .filter(|(title, _)| !title.contains('\n'))
        .and_then(|(title, message)| Some((title.strip_prefix(TITLE)?, message)))
        .filter(|(place, _)| *place == DIRECT || place.starts_with('#'));
    let message = titled.map_or(text, |(_, message)| message);
    let mut read = FORMS.lines().find_map(|form| read_form(form, message))?;
    if let Some((place, _)) = titled {
        let same = match read.name {
            Some(name) => place
                .strip_prefix('#')
                .is_some_and(|place| place.replace('`', "'") == name),
            None => place == DIRECT,
        };
        if !same {
            return None;
        }
    }
    read.titled = titled.is_some();
    if read.reply {
        read.after = after_answered(read.after);
    }
    Some(read)
}

/// Reads `text`, without a title, as `form`. A `{word}` that comes twice is
/// the same both times.
fn read_form<'t>(form: &str, text: &'t str) -> Option<Instructions<'t>> {
    let mut parts = form.split('{');
    let mut text = text.strip_prefix(parts.next()?)?;
    let mut read: Vec<(&str, &str)> = Vec::new();
    let mut reply = false;
    for part in parts {
        let (word, literal) = part.split_once('}')?;
        let known = read
            .iter()
            .find_map(|(name, value)| (*name == word).then_some(*value));
        text = match (word, known) {
            (_, Some(value)) => text.strip_prefix(value)?,
            ("known", _) => text.strip_prefix(KNOWN).unwrap_or(text),
            ("claim", _) => {
                let after = text.strip_prefix(REPLY_CLAIM);
                reply = after.is_some();
                after.or_else(|| text.strip_prefix(CLAIM))?
            }
            _ => {
                let end = text.find(|char: char| !may_stand(word, char))?;
                let (value, after) = text.split_at(end);
                if value.is_empty()
                    || value.len() > longest(word)
                    || word == "id" && !value.starts_with(char::is_alphanumeric)
                {
                    return None;
                }
                read.push((word, value));
                after
            }
        }
        .strip_prefix(literal)?;
    }
    let value = |wanted: &str| {
        read.iter()
            .find_map(|(word, value)| (*word == wanted).then_some(*value))
    };
    Some(Instructions {
        titled: false,
        name: value("name"),
        seq: value("seq")?,
        reply,
        after: text.strip_prefix("\n\n")?,
    })
}

/// Whether `char` may stand in what a form's `word` stands for.
fn may_stand(word: &str, char: char) -> bool {
    match word {
        "name" => char != '`' && char != '\n',
        "id" => char.is_ascii_alphanumeric() || matches!(char, '.' | '_' | ':' | '-'),
        _ => char.is_ascii_digit(),
    }
}

/// The most bytes a form's `word` stands for, as `dure_team` bounds them, so
/// no words of another kind fit.
fn longest(word: &str) -> usize {
    match word {
        "name" => 80,
        "id" => 128,
        _ => 20,
    }
}

/// `text` without the line that quotes the message it answers.
fn after_answered(text: &str) -> &str {
    let quoted = || {
        let (line, rest) = text.strip_prefix("In reply to ")?.split_once('\n')?;
        let line = line
            .strip_prefix("your ")
            .or_else(|| line.strip_prefix("their own "))
            .unwrap_or(line);
        let words = line.strip_prefix('"')?.strip_suffix("\":")?;
        (1..=MAX_ANSWERED)
            .contains(&words.chars().count())
            .then_some(rest)
    };
    quoted().unwrap_or(text)
}

/// The file lines after a message's words. `None` where anything else stands.
fn files(after: &str) -> Option<Vec<&str>> {
    if FILES.starts_with(after) {
        return Some(Vec::new());
    }
    let (written, cut) = after.strip_prefix(FILES).map(|lines| {
        lines
            .rfind('\n')
            .map_or(("", lines), |end| lines.split_at(end + 1))
    })?;
    let mut files = Vec::new();
    for line in written.split_terminator('\n') {
        let file = line.strip_prefix("- ")?;
        if !is_path(file) && !file.ends_with(NOT_PUT) {
            return None;
        }
        files.push(file);
    }
    match cut.strip_prefix("- ") {
        Some("") => {}
        Some(file) => files.push(file),
        None if "- ".starts_with(cut) => {}
        None => return None,
    }
    Some(files)
}

/// Whether `file` is an absolute path, of this system or another.
fn is_path(file: &str) -> bool {
    let bytes = file.as_bytes();
    match bytes {
        [b'/', _, ..] | [b'\\', b'\\', _, ..] => true,
        [drive, b':', b'/' | b'\\', _, ..] => drive.is_ascii_alphabetic(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{DIRECT, FORMS, TITLE, typed_work_message, work_message_preview};

    #[test]
    fn previews_follow_the_shared_vectors() {
        let vectors: Value =
            serde_json::from_str(include_str!("../testdata/work-message-v1.json")).unwrap();
        assert_eq!(vectors["schemaVersion"], 1);
        let texts = |name: &str| vectors[name].as_array().unwrap().clone();
        assert!(!texts("messages").is_empty() && !texts("whole").is_empty());
        for message in texts("messages") {
            assert_eq!(
                work_message_preview(message["prompt"].as_str().unwrap()).as_deref(),
                message["preview"].as_str(),
                "{}",
                message["case"]
            );
        }
        for other in texts("whole") {
            assert_eq!(
                work_message_preview(other["prompt"].as_str().unwrap()),
                None,
                "{}",
                other["case"]
            );
        }
    }

    /// `message` under the title it is typed with.
    fn titled(message: &str) -> String {
        format!("{TITLE}{DIRECT}\n\n{message}")
    }

    #[test]
    fn every_direct_form_names_its_message_once_it_is_typed_under_its_title() {
        let mut direct = 0;
        for form in FORMS.lines() {
            let message = form
                .replace("{seq}", "12")
                .replace("{known}", "")
                .replace("{claim}", super::CLAIM)
                .replace("{name}", "notes")
                .replace("{id}", "res-1")
                .replace("{thread}", "7");
            let message = format!("{message}\n\n> Which one?\n");
            if form.contains("{name}") {
                // A channel counts its own messages.
                let typed = format!("{TITLE}#notes\n\n{message}");
                assert!(work_message_preview(&typed).is_some(), "{form}");
                assert_eq!(typed_work_message(&typed), None, "{form}");
                continue;
            }
            direct += 1;
            let typed = titled(&message);
            assert_eq!(typed_work_message(&typed), Some(12), "{form}");
            // A provider may leave out the last line break.
            assert_eq!(typed_work_message(typed.trim_end()), Some(12), "{form}");
            assert_eq!(typed_work_message(&message), None, "{form}");
            assert_eq!(typed_work_message(&format!("{typed}Why?")), None, "{form}");
        }
        assert!(direct > 0);
    }

    #[test]
    fn only_a_number_as_dure_writes_it_names_a_typed_message() {
        let vectors: Value =
            serde_json::from_str(include_str!("../testdata/work-message-v1.json")).unwrap();
        for other in vectors["whole"].as_array().unwrap() {
            let text = other["prompt"].as_str().unwrap();
            for text in [text.to_owned(), titled(text)] {
                assert_eq!(typed_work_message(&text), None, "{}", other["case"]);
            }
        }
        let message = vectors["messages"][0]["prompt"].as_str().unwrap();
        for (number, read) in [
            ("1", Some(1)),
            ("18446744073709551615", Some(u64::MAX)),
            ("18446744073709551616", None),
            ("012", None),
            ("0", None),
            ("+1", None),
        ] {
            let text = titled(&message.replace("(message 12)", &format!("(message {number})")));
            assert_eq!(typed_work_message(&text), read, "{number}");
        }
    }
}
