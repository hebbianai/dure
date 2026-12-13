//! The one line an alert says a text in, and whether that line is the whole of
//! an approval's request. The notification service extension writes alerts
//! with it (`alert_content.rs`), and an Allow once pressed on one is checked
//! against it (`push.rs`).

use crate::{push::alerted_request, HubProbeSession};
use dure_hub_protocol::{catalog::SessionApprovalRequest, push::PushApproval};

/// Longer details are cut here. It is the home card's bound for an answer's
/// first line (`finalResponses.ts`); an alert shows a few lines anyway.
const MAX_DETAIL_CHARS: usize = 280;

/// The whole request of the approval `alerted`, as the one line an alert says
/// it in. None when one line cannot hold all of it, or it is not pending.
pub(crate) fn whole_request(row: &HubProbeSession, alerted: &PushApproval) -> Option<String> {
    let (line, whole) = request_line(alerted_request(row, alerted)?)?;
    whole.then_some(line)
}

/// The line an alert says `request` in, and whether that is all of it: the
/// computer says its text is the whole request, with no character that is not
/// drawn as written, and the tool and its input are each one line that fits.
///
/// Two kinds of character keep a line from being whole, since an alert may not
/// show it as it was written: a letter of a right-to-left script, around which
/// the system orders the line anew, and `%`. Apple documents that a
/// notification's text loses printf escapes, as in `date +%s`.
pub(crate) fn request_line(request: &SessionApprovalRequest) -> Option<(String, bool)> {
    let tool = first_line(&request.tool_name)?;
    let Some(input) = request.summary.as_deref().and_then(first_line) else {
        return Some((tool, false));
    };
    let line = clip(&format!("{tool}: {input}"));
    let asked = request.summary.as_deref().unwrap_or_default();
    let whole = request.whole
        && line == format!("{}: {asked}", request.tool_name)
        && !line.contains(|character| character == '%' || is_right_to_left(character));
    Some((line, whole))
}

/// The blocks Unicode sets apart for right-to-left scripts, such as Arabic and
/// Hebrew.
fn is_right_to_left(character: char) -> bool {
    matches!(
        character,
        '\u{0590}'..='\u{08FF}'
            | '\u{FB1D}'..='\u{FDFF}'
            | '\u{FE70}'..='\u{FEFE}'
            | '\u{10800}'..='\u{10FFF}'
            | '\u{1E800}'..='\u{1EFFF}'
    )
}

/// A character an alert can show. Controls, the invisible characters that
/// reorder or hide text (Unicode's default ignorable ones) and the letters
/// drawn as blanks are dropped. The variation selectors stay: the look of an
/// emoji or a kanji depends on them.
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

    /// Unicode's default ignorable code points, which draw as nothing, but for
    /// the variation selectors, and the empty Braille cell.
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
        (0xFEFF, 0xFEFF),
        (0xFFA0, 0xFFA0),
        (0xFFF0, 0xFFF8),
        (0x1BCA0, 0x1BCA3),
        (0x1D173, 0x1D17A),
        (0xE0000, 0xE00FF),
        (0xE01F0, 0xE0FFF),
    ];

    #[test]
    fn a_line_leaves_out_the_characters_nobody_sees_and_is_then_not_whole() {
        let unseen = UNSEEN
            .into_iter()
            .flat_map(|(first, last)| first..=last)
            .filter_map(char::from_u32);
        for character in unseen {
            assert_eq!(
                request_line(&request("Bash", Some(&format!("ls{character} -la")))),
                Some(("Bash: ls -la".into(), false)),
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
            dialog_name: Some("approve Bash: x".into()),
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
            "mv \u{05D0} \u{05D1}",
            "cat \u{0645}\u{0644}\u{0641}.txt",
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
