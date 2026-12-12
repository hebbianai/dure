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
/// computer took nothing out, and the tool and its input are each one line
/// that is shown as it is and fits. A request without an input is never
/// whole: the computer may not know how to say what it asks.
pub(crate) fn request_line(request: &SessionApprovalRequest) -> Option<(String, bool)> {
    let tool = first_line(&request.tool_name)?;
    let Some(input) = request.summary.as_deref().and_then(first_line) else {
        return Some((tool, false));
    };
    let line = clip(&format!("{tool}: {input}"));
    let asked = request.summary.as_deref().unwrap_or_default();
    let whole = request.exact && line == format!("{}: {asked}", request.tool_name);
    Some((line, whole))
}

/// A character an alert can show. Controls, the invisible characters that
/// reorder or hide text and the letters drawn as blanks are dropped, so an
/// alert cannot show a request other than the one its Allow once answers.
fn shown(character: char) -> bool {
    !character.is_control()
        && !matches!(
            character,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{E0000}'..='\u{E007F}'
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

    /// The letters that draw as blanks, and the format characters beyond the
    /// bidirectional ones, are not shown either.
    #[test]
    fn letters_drawn_as_blanks_and_other_format_characters_are_not_shown() {
        for hidden in [
            '\u{00AD}',
            '\u{061C}',
            '\u{3164}',
            '\u{FFA0}',
            '\u{2800}',
            '\u{206A}',
            '\u{E0041}',
        ] {
            assert_eq!(
                first_line(&format!("ls{hidden} -la")).as_deref(),
                Some("ls -la"),
                "{hidden:?}"
            );
        }
        assert_eq!(
            first_line("한글 파일.txt").as_deref(),
            Some("한글 파일.txt")
        );
    }

    fn request(tool: &str, summary: Option<&str>) -> SessionApprovalRequest {
        SessionApprovalRequest {
            tool_name: tool.into(),
            summary: summary.map(str::to_string),
            choices: vec!["approve".into(), "deny".into()],
            exact: true,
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
        // A computer that took something out, or predates saying that it did not.
        let altered = SessionApprovalRequest {
            exact: false,
            ..request("Bash", Some("ls"))
        };
        assert_eq!(request_line(&altered), Some(("Bash: ls".into(), false)));
    }
}
