//! Text the person pasted into Claude Code's prompt, which Claude Code records
//! inside its own envelope: `<pasted_content id="49de">`, the text, then
//! `</pasted_content id="49de">`, each tag on its own line. A prompt Dure
//! writes to a native agent arrives as such a paste, so without this the
//! person's message would read with Claude Code's tags around it, and the
//! file references a composer appends would not end the message.

const OPEN: &str = "<pasted_content id=\"";

/// `text` with every pasted block's envelope taken off and its text left in
/// place. Claude Code also writes blank lines around an envelope, which go
/// with it: a message with a paste starts and ends where the person's text
/// does. A tag whose id has no matching close, or text that only mentions
/// the tag, stays as written.
pub(crate) fn claude_pasted_text(text: String) -> String {
    if !text.contains(OPEN) {
        return text;
    }
    let mut unwrapped = false;
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(start) = rest.find(OPEN) {
        let Some((body, after)) = pasted_block(&rest[start..]) else {
            // Not an envelope: keep the tag's first character and go on.
            out.push_str(&rest[..start + 1]);
            rest = &rest[start + 1..];
            continue;
        };
        out.push_str(&rest[..start]);
        out.push_str(body);
        rest = after;
        unwrapped = true;
    }
    out.push_str(rest);
    if unwrapped {
        out.trim().to_string()
    } else {
        out
    }
}

/// The pasted text and what follows the block, for a `text` that
/// starts with an opening tag closed later by the tag of the same id. The
/// line break after the opening tag and the one before the closing tag are
/// the envelope's, not the person's.
fn pasted_block(text: &str) -> Option<(&str, &str)> {
    let after_open = text.strip_prefix(OPEN)?;
    let id_end = after_open.find('"')?;
    let id = &after_open[..id_end];
    if id.is_empty()
        || !id
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return None;
    }
    let body_start = after_open[id_end..].strip_prefix("\">")?;
    let close = format!("</pasted_content id=\"{id}\">");
    let body_end = body_start.find(&close)?;
    let body = &body_start[..body_end];
    let body = body.strip_prefix('\n').unwrap_or(body);
    let body = body.strip_suffix('\n').unwrap_or(body);
    Some((body, &body_start[body_end + close.len()..]))
}

#[cfg(test)]
mod tests {
    use super::claude_pasted_text;

    #[test]
    fn a_pasted_prompt_reads_as_it_was_sent() {
        let sent =
            "This is what CI shows.\n\nRead the attached image 1 before starting: /tmp/0-shot.png";
        assert_eq!(
            claude_pasted_text(format!(
                "<pasted_content id=\"49de\">\n{sent}\n</pasted_content id=\"49de\">"
            )),
            sent
        );
    }

    #[test]
    fn the_blank_lines_claude_code_writes_around_a_paste_go_with_it() {
        // As Claude Code 2.1 recorded a prompt the Host wrote.
        assert_eq!(
            claude_pasted_text(
                "\n\n<pasted_content id=\"ea9c\">\nline one\nline two\n</pasted_content id=\"ea9c\">\n"
                    .to_string()
            ),
            "line one\nline two"
        );
    }

    #[test]
    fn typed_text_around_a_paste_stays_where_it_was() {
        assert_eq!(
            claude_pasted_text(
                "look at this:\n<pasted_content id=\"a1\">\nline one\nline two\n</pasted_content id=\"a1\">\nthanks"
                    .to_string()
            ),
            "look at this:\nline one\nline two\nthanks"
        );
        assert_eq!(
            claude_pasted_text(
                "<pasted_content id=\"a1\">\none\n</pasted_content id=\"a1\"> and <pasted_content id=\"b2\">\ntwo\n</pasted_content id=\"b2\">"
                    .to_string()
            ),
            "one and two"
        );
    }

    #[test]
    fn text_that_only_mentions_the_tag_stays_as_written() {
        for text in [
            "plain text",
            "<pasted_content id=\"a1\">\nnever closed",
            "<pasted_content id=\"a1\">\nclosed by another\n</pasted_content id=\"b2\">",
            "<pasted_content id=\"\">\nno id\n</pasted_content id=\"\">",
            "the tag is <pasted_content id=\"a1\"> in prose",
        ] {
            assert_eq!(claude_pasted_text(text.to_string()), text);
        }
    }
}
