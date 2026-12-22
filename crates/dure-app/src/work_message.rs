//! The text an agent is given for a message its person wrote to it in Work
//! (#2651): Dure's instructions for answering, the person's words quoted, and
//! the files sent with them. The control plane's `personal_route` writes it.
//!
//! The instructions are for the agent, so nothing shows them to a person
//! (#3559). Views take them away with `splitPromptAttachments` in
//! `cli/lib/contracts/prompt-attachments.mjs`. A queued message is previewed
//! by its first characters, which the instructions alone would fill, so the
//! backend takes them away here first. Both readers are held to
//! `crates/dure-app/testdata/work-message-v1.json`.

const WRITER: &str = "The user wrote to you in ";
const PLACE: &str = " of the user's personal workspace (message ";
const CLAIM: &str = " approves nothing.";
const FILES: &str = "\nFiles sent with it, on this computer:\n\n";

/// What `text` says to a person, when it is a message the person wrote in
/// Work: their words, or the names of the files when they sent only files.
/// It may be cut anywhere after the instructions. `None` for one that says
/// nothing, and for any other text.
#[must_use]
pub fn work_message_preview(text: &str) -> Option<String> {
    let (first, rest) = text.split_once("\n\n")?;
    // Typed into a terminal, it stands under its title.
    let (instructions, message) = if rest.starts_with(WRITER) && !first.contains(PLACE) {
        rest.split_once("\n\n")?
    } else {
        (first, rest)
    };
    if !instructions.starts_with(WRITER)
        || !instructions.contains(PLACE)
        || !instructions.contains(CLAIM)
        || instructions.contains('\n')
    {
        return None;
    }
    let quote = if message.starts_with("In reply to ") {
        message.split_once('\n')?.1
    } else {
        message
    };
    let mut words = Vec::new();
    let mut after = quote;
    while let Some(line) = after.strip_prefix('>') {
        let (line, rest) = line.split_once('\n').unwrap_or((line, ""));
        words.push(line.strip_prefix(' ').unwrap_or(line));
        after = rest;
    }
    if words.is_empty() || !(after.starts_with(FILES) || FILES.starts_with(after)) {
        return None;
    }
    let words = words.join("\n");
    if !words.trim().is_empty() {
        return Some(words);
    }
    let files: Vec<&str> = after
        .lines()
        .filter_map(|line| line.strip_prefix("- "))
        .map(|file| file.rsplit(['/', '\\']).next().unwrap_or(file))
        .collect();
    (!files.is_empty()).then(|| files.join(", "))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::work_message_preview;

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
}
