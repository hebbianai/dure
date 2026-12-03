//! Text the person pasted into Claude Code's prompt, which Claude Code records
//! inside its own envelope. Claude Code 2.1.332 writes
//! `<pasted_content id="49de">`, a newline, the text, a newline and
//! `</pasted_content id="49de">`, with an id of exactly four lowercase
//! hexadecimal characters; before an envelope that starts the message it
//! writes a blank line pair, and after one that ends it a newline. A prompt
//! Dure writes to a native agent arrives as such a paste, so without this the
//! person's message would read with Claude Code's tags around it, and the
//! file references a composer appends would not end the message. The shared
//! table `testdata/claude-pasted-content-v1.json` holds the rule; the
//! desktop's `claudePastedText` and Chat's seeded history follow it too.

const OPEN: &str = "<pasted_content id=\"";
const ID_LEN: usize = 4;

/// `text` with every envelope of that exact shape taken off, its text left
/// in place, and the newlines Claude Code writes around an envelope at the
/// start or end of the message gone with it. Anything else, including a tag
/// of another shape the person typed, stays as written.
pub(crate) fn claude_pasted_text(text: String) -> String {
    let blocks = pasted_blocks(&text);
    let (Some(first), Some(last)) = (blocks.first(), blocks.last()) else {
        return text;
    };
    let start = if first.start == 2 && text.starts_with("\n\n") {
        2
    } else {
        0
    };
    let end = if last.end + 1 == text.len() && text.ends_with('\n') {
        text.len() - 1
    } else {
        text.len()
    };
    let mut out = String::with_capacity(text.len());
    let mut at = start;
    for block in &blocks {
        out.push_str(&text[at..block.start]);
        out.push_str(&text[block.body.clone()]);
        at = block.end;
    }
    out.push_str(&text[at..end]);
    out
}

/// Where one envelope stands in a text, and where its pasted text does.
struct PastedBlock {
    start: usize,
    body: std::ops::Range<usize>,
    end: usize,
}

/// Every envelope of Claude Code's exact shape in `text`, in order.
fn pasted_blocks(text: &str) -> Vec<PastedBlock> {
    let mut blocks = Vec::new();
    let mut from = 0;
    while let Some(found) = text[from..].find(OPEN) {
        let start = from + found;
        match pasted_block(text, start) {
            Some(block) => {
                from = block.end;
                blocks.push(block);
            }
            None => from = start + OPEN.len(),
        }
    }
    blocks
}

/// The envelope starting at `start`: the opening tag with its id, a newline,
/// the pasted text, a newline and the closing tag of the same id.
fn pasted_block(text: &str, start: usize) -> Option<PastedBlock> {
    let after_open = &text[start + OPEN.len()..];
    let id = after_open.get(..ID_LEN)?;
    if !id
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return None;
    }
    if !after_open[ID_LEN..].starts_with("\">\n") {
        return None;
    }
    let body_start = start + OPEN.len() + ID_LEN + "\">\n".len();
    let close = format!("\n</pasted_content id=\"{id}\">");
    let body_end = body_start + text[body_start..].find(&close)?;
    Some(PastedBlock {
        start,
        body: body_start..body_end,
        end: body_end + close.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::claude_pasted_text;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Table {
        #[serde(rename = "schemaVersion")]
        schema_version: u32,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct Case {
        case: String,
        recorded: String,
        sent: String,
    }

    #[test]
    fn reads_the_shared_table() {
        let table: Table =
            serde_json::from_str(include_str!("../testdata/claude-pasted-content-v1.json"))
                .unwrap();
        assert_eq!(table.schema_version, 1);
        assert!(!table.cases.is_empty());
        for case in table.cases {
            assert_eq!(
                claude_pasted_text(case.recorded),
                case.sent,
                "{}",
                case.case
            );
        }
    }
}
