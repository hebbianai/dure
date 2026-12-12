//! The one line an alert says a text in, and whether that line is the whole of
//! an approval's request. The notification service extension writes alerts
//! with it (`alert_content.rs`), and an Allow once pressed on one is checked
//! against it (`push.rs`).

use crate::HubProbeSession;
use dure_hub_protocol::{catalog::SessionApprovalRequest, push::PushApproval};

/// Longer details are cut here. It is the home card's bound for an answer's
/// first line (`finalResponses.ts`); an alert shows a few lines anyway.
const MAX_DETAIL_CHARS: usize = 280;

/// The whole request `approval` names, as the one line an alert says it in.
/// None when one line cannot hold all of it, or Allow once on the alert would
/// not answer it.
pub(crate) fn whole_request(row: &HubProbeSession, approval: &PushApproval) -> Option<String> {
    let pending = row.presentation.as_ref()?.approval.as_ref()?;
    let offered = row.approval_answer
        && approval.attention_id.as_str() == pending.attention_id
        && approval.terminal_epoch.as_str() == row.session.terminal_epoch
        && pending
            .request
            .choices
            .iter()
            .any(|choice| choice == "approve");
    let (line, whole) = request_line(&pending.request)?;
    (offered && whole).then_some(line)
}

/// The line an alert says `request` in, and whether that is all of it: the
/// computer says its text is the whole request, and the tool and its input are
/// each one line that is shown as it is and fits.
///
/// Two kinds of character are shown and still keep a line from being whole: a
/// variation selector, which nobody sees, and `%`. Apple documents that a
/// notification's text loses printf escapes before it is shown, so `date +%s`
/// may not read as it was written.
pub(crate) fn request_line(request: &SessionApprovalRequest) -> Option<(String, bool)> {
    let tool = first_line(&request.tool_name)?;
    let Some(input) = request.summary.as_deref().and_then(first_line) else {
        return Some((tool, false));
    };
    let line = clip(&format!("{tool}: {input}"));
    let asked = request.summary.as_deref().unwrap_or_default();
    let whole = request.whole
        && line == format!("{}: {asked}", request.tool_name)
        && !line.contains(|character| character == '%' || selects_a_look(character));
    Some((line, whole))
}

/// A variation selector: invisible, and kept in an alert's text because the
/// look of an emoji or a kanji depends on it.
fn selects_a_look(character: char) -> bool {
    matches!(
        character,
        '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}'
    )
}

/// A character an alert can show. Controls, the invisible characters that
/// reorder or hide text (Unicode's default ignorable ones, but for the
/// variation selectors) and the letters drawn as blanks are dropped, so an
/// alert cannot show a request other than the one its Allow once answers.
fn shown(character: char) -> bool {
    !character.is_control()
        && !matches!(
            character,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{115F}'..='\u{1160}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF0}'..='\u{FFFB}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E00FF}'
                | '\u{E01F0}'..='\u{E0FFF}'
        )
}

/// The first line with text in it, its whitespace collapsed, cut to
/// [`MAX_DETAIL_CHARS`].
pub(crate) fn first_line(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let words: Vec<String> = line
            .split_whitespace()
            .map(|word| word.chars().filter(|&character| shown(character)).collect())
            .filter(|word: &String| !word.is_empty())
            .collect();
        (!words.is_empty()).then(|| clip(&words.join(" ")))
    })
}

fn clip(text: &str) -> String {
    if text.chars().count() <= MAX_DETAIL_CHARS {
        return text.to_string();
    }
    let kept: String = text.chars().take(MAX_DETAIL_CHARS - 1).collect();
    format!("{}…", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_text_is_one_bounded_line_without_controls_or_reordering_characters() {
        assert_eq!(
            first_line("\n  \n\trm -rf\u{202E}gpj.exe\u{200B} build  \nnext").as_deref(),
            Some("rm -rfgpj.exe build")
        );
        assert_eq!(first_line(" \n\u{200B}\n"), None);
        let long = first_line(&"word ".repeat(100)).unwrap();
        assert_eq!(long.chars().count(), MAX_DETAIL_CHARS);
        assert!(long.ends_with('…'));
    }

    /// Unicode's default ignorable code points, which draw as nothing, and the
    /// empty Braille cell.
    const UNSEEN: [(u32, u32); 18] = [
        (0x00AD, 0x00AD),
        (0x034F, 0x034F),
        (0x061C, 0x061C),
        (0x115F, 0x1160),
        (0x17B4, 0x17B5),
        (0x180B, 0x180F),
        (0x200B, 0x200F),
        (0x202A, 0x202E),
        (0x2060, 0x206F),
        (0x2800, 0x2800),
        (0x3164, 0x3164),
        (0xFE00, 0xFE0F),
        (0xFEFF, 0xFEFF),
        (0xFFA0, 0xFFA0),
        (0xFFF0, 0xFFF8),
        (0x1BCA0, 0x1BCA3),
        (0x1D173, 0x1D17A),
        (0xE0000, 0xE0FFF),
    ];

    #[test]
    fn no_request_with_a_character_nobody_sees_is_whole() {
        let unseen = UNSEEN
            .into_iter()
            .flat_map(|(first, last)| first..=last)
            .filter_map(char::from_u32);
        for character in unseen {
            let (line, whole) =
                request_line(&request("Bash", Some(&format!("ls{character} -la")))).unwrap();
            assert!(!whole, "{character:?}");
            assert_eq!(
                line == "Bash: ls -la",
                !selects_a_look(character),
                "{character:?}"
            );
        }
        assert_eq!(
            first_line("한글 파일.txt").as_deref(),
            Some("한글 파일.txt")
        );
        for emoji_or_kanji in ["❤\u{FE0F}", "葛\u{E0100}城市"] {
            assert_eq!(first_line(emoji_or_kanji).as_deref(), Some(emoji_or_kanji));
        }
    }

    fn request(tool: &str, summary: Option<&str>) -> SessionApprovalRequest {
        SessionApprovalRequest {
            tool_name: tool.into(),
            summary: summary.map(str::to_string),
            choices: vec!["approve".into(), "deny".into()],
            whole: true,
        }
    }

    #[test]
    fn a_line_is_the_whole_request_only_when_nothing_of_it_is_missing() {
        let fits = "x".repeat(MAX_DETAIL_CHARS - "Bash: ".len());
        for summary in ["npm test", "npm run 빌드", &fits] {
            assert_eq!(
                request_line(&request("Bash", Some(summary))),
                Some((format!("Bash: {summary}"), true))
            );
        }
        let over = format!("{fits}x");
        for summary in [
            "npm test\n  -- --watch=false",
            "npm test\n",
            "\nnpm test",
            "npm  test",
            "npm\ttest",
            "npm test ",
            "npm\u{00A0}test",
            "npm\u{2028}test",
            "npm\u{200B} test",
            "npm test\u{202E}",
            "npm\u{3164}test",
            "date +%s",
            &over,
        ] {
            let (_, whole) = request_line(&request("Bash", Some(summary))).unwrap();
            assert!(!whole, "{summary:?}");
        }
        // An input the computer did not say, or said only with blanks.
        for summary in [None, Some(""), Some(" \n")] {
            assert_eq!(
                request_line(&request("Bash", summary)),
                Some(("Bash".into(), false))
            );
        }
        // A tool whose own name is not shown as it is.
        assert!(
            !request_line(&request("Ba\u{200B}sh", Some("ls")))
                .unwrap()
                .1
        );
        // A computer that does not say its text is the whole request.
        let partial = SessionApprovalRequest {
            whole: false,
            ..request("Bash", Some("ls"))
        };
        assert_eq!(request_line(&partial), Some(("Bash: ls".into(), false)));
    }
}
