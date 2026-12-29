//! The one line an alert says a text in, and whether that line is the whole of
//! an approval's request. The notification service extension writes alerts
//! with it (`alert_content.rs`), and an Allow once pressed on one is checked
//! against it (`push.rs`).

use crate::{push::alerted_request, HubProbe, HubProbeSession};
use dure_hub_protocol::{
    agent_chat::{AgentChatPendingKind, AgentChatTimeline},
    allow::ALLOW_ONCE,
    catalog::SessionApprovalRequest,
    notice::is_unseen_character,
    push::{PushApproval, PushChatApproval},
};

/// Longer details are cut here. It is the home card's bound for an answer's
/// first line (`finalResponses.ts`); an alert shows a few lines anyway.
const MAX_DETAIL_CHARS: usize = 280;

/// The title of an alert about this agent: its name and project. None for an
/// agent with neither.
pub(crate) fn alert_title(probe: &HubProbe, row: &HubProbeSession) -> Option<String> {
    let name = row.session.session_name.as_deref().and_then(first_line);
    let project = row
        .presentation
        .as_ref()
        .and_then(|presentation| presentation.project_name.as_deref())
        .or_else(|| {
            let seat = probe
                .layout
                .as_ref()?
                .placements
                .get(&row.session.session_id)?;
            Some(seat.project.as_str())
        })
        .and_then(first_line);
    match (name, project) {
        (Some(name), Some(project)) if name != project => Some(format!("{name} · {project}")),
        (name, project) => name.or(project),
    }
}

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
    tool_request(
        Some(&request.tool_name),
        request.summary.as_deref(),
        request.whole,
    )
}

/// Only a named permission can take an answer from an alert. Look it up
/// the same way at display and at press, even with other requests pending.
pub(crate) fn chat_permission<'a>(
    page: &'a AgentChatTimeline,
    alerted: &PushChatApproval,
) -> Option<&'a AgentChatPendingKind> {
    if page.interaction_session_id.as_deref()? != alerted.interaction_session_id.as_str() {
        return None;
    }
    let pending = page
        .pending
        .iter()
        .find(|p| p.request_id == alerted.request_id.as_str())?;
    match &pending.kind {
        permission @ AgentChatPendingKind::Permission { .. } => Some(permission),
        _ => None,
    }
}

/// The Chat card's wording, only when it fits in full. A turn-wide
/// permission can be described, but never allowed by an Allow once button.
pub(crate) fn chat_line(permission: &AgentChatPendingKind) -> Option<String> {
    let AgentChatPendingKind::Permission {
        tool_name,
        display_name,
        summary,
        whole,
        allow_scope,
        ..
    } = permission
    else {
        return None;
    };
    if !matches!(allow_scope.as_deref(), None | Some(ALLOW_ONCE | "turn")) {
        return None;
    }
    let name = tool_name
        .iter()
        .chain(display_name)
        .map(|name| name.trim())
        .find(|name| !name.is_empty());
    let (line, whole) = tool_request(name, summary.as_deref(), *whole)?;
    whole.then_some(line)
}

pub(crate) fn allows_once(permission: &AgentChatPendingKind) -> bool {
    matches!(permission, AgentChatPendingKind::Permission {
        allow_scope, whole_with_files: false, files, more_files: 0, ..
    } if files.is_empty() && allow_scope.as_deref().unwrap_or(ALLOW_ONCE) == ALLOW_ONCE)
}

/// A Chat request can carry the command alone, without a tool name.
pub(crate) fn tool_request(
    name: Option<&str>,
    summary: Option<&str>,
    whole: bool,
) -> Option<(String, bool)> {
    let tool = match name {
        Some(name) => Some(first_line(name)?),
        None => None,
    };
    let asked = summary.unwrap_or_default();
    let Some(input) = first_line(asked) else {
        return tool.map(|tool| (tool, false));
    };
    let wording = |name: Option<&str>, text: &str| match name {
        Some(name) => format!("{name}: {text}"),
        None => text.to_owned(),
    };
    let line = clip(&wording(tool.as_deref(), &input));
    let whole = whole
        && line == wording(name, asked)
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

/// The first line with text in it, its whitespace collapsed, cut to
/// [`MAX_DETAIL_CHARS`]. It leaves out controls, and the characters a notice
/// may not hold either, which nobody sees or which reorder text
/// (`dure_hub_protocol::notice`); the variation selectors stay, since the look
/// of an emoji or a kanji depends on them. The unseen characters go before the
/// words are split, so the line and paragraph separators join their
/// neighbours as every other one does.
pub(crate) fn first_line(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let seen: String = line
            .chars()
            .filter(|&character| !is_unseen_character(character))
            .collect();
        let words: Vec<String> = seen
            .split_whitespace()
            .map(|word| {
                word.chars()
                    .filter(|character| !character.is_control())
                    .collect()
            })
            .filter(|word: &String| !word.is_empty())
            .collect();
        (!words.is_empty()).then(|| clip(&words.join(" ")))
    })
}

/// A notice's words as its alert shows them: each line cleaned as
/// [`first_line`] cleans one, the line feeds kept, a run of empty lines kept
/// to one, cut to [`MAX_DETAIL_CHARS`]. None when no line has text.
#[cfg(any(target_os = "ios", test))]
pub(crate) fn notice_body(text: &str) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut gap = false;
    for line in text.lines() {
        match first_line(line) {
            Some(line) => {
                if gap && !lines.is_empty() {
                    lines.push(String::new());
                }
                gap = false;
                lines.push(line);
            }
            None => gap = true,
        }
    }
    (!lines.is_empty()).then(|| clip(&lines.join("\n")))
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

    #[test]
    fn a_notice_keeps_its_lines_without_controls_or_unseen_characters() {
        assert_eq!(
            notice_body(
                "\n\nBuild done.\n\n\n  Tests:\t 12   passed\u{200B}\r\nnext \u{202E}step\n\n"
            )
            .as_deref(),
            Some("Build done.\n\nTests: 12 passed\nnext step")
        );
        assert_eq!(notice_body("one line").as_deref(), Some("one line"));
        assert_eq!(notice_body(" \n\u{200B}\n\t"), None);
        for character in unseen() {
            assert_eq!(
                notice_body(&format!("a{character}b\nc")).as_deref(),
                Some("ab\nc"),
                "U+{:04X}",
                u32::from(character)
            );
        }
        let long = notice_body(&"word\n".repeat(100)).unwrap();
        assert_eq!(long.chars().count(), MAX_DETAIL_CHARS);
        assert!(long.ends_with('…'));
    }

    /// The characters a notice may not hold, from the table the app, the CLI
    /// and the protocol's rules pass.
    fn unseen() -> impl Iterator<Item = char> {
        #[derive(serde::Deserialize)]
        struct Table {
            refused: Vec<(String, String)>,
        }
        let table: Table = serde_json::from_str(include_str!(
            "../../../crates/dure-hub-protocol/testdata/notice-text-v1.json"
        ))
        .unwrap();
        let code = |hex: &str| u32::from_str_radix(hex, 16).unwrap();
        table
            .refused
            .into_iter()
            .flat_map(move |(first, last)| code(&first)..=code(&last))
            .filter_map(char::from_u32)
    }

    #[test]
    fn a_line_leaves_out_the_characters_nobody_sees_and_is_then_not_whole() {
        for character in unseen() {
            assert_eq!(
                request_line(&request("Bash", Some(&format!("ls{character} -la")))),
                Some(("Bash: ls -la".into(), false)),
                "{character:?}"
            );
        }
        assert_eq!(
            first_line("npm\u{2028}test\u{2029}s").as_deref(),
            Some("npmtests")
        );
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
