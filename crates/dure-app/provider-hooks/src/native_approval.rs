//! A native provider's permission prompt: what it asks, as its hook reports
//! it, and the keys its terminal UI takes for each answer.
//!
//! A chat or phone surface shows the prompt and answers it by sending these
//! keys through the Host's attention response, which writes them only while
//! that exact approval is pending and no one has typed into the terminal
//! since it was raised. Every Claude spelling lives here, so the hook path,
//! the desktop answer and the paired-phone answer cannot drift apart. The
//! script hook (`managed-claude-hook.py`) keeps a copy of the summary fields
//! only to slim an oversized event without losing what its prompt asks.

use std::path::{Component, Path};

use hmux_session_protocol::{
    AgentApprovalChoice, AgentApprovalDialog, AgentApprovalDialogAlways,
    AgentApprovalDialogDrawing, AgentApprovalRequest, AgentQuestionRequest,
    is_program_status_format_char,
};
use serde_json::{Map, Value};

use crate::native_question::{CLAUDE_QUESTION_TOOL, claude_question_request};

/// What one Claude `PermissionRequest` hook event asks.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClaudePermissionPrompt {
    /// `AskUserQuestion`: the person answers a question, not an approval,
    /// with what it asks when a card can say all of it.
    Question(Option<AgentQuestionRequest>),
    /// An approval, with its content when it is a plain approve/deny prompt.
    Approval(Option<NativeApprovalPrompt>),
    /// `ExitPlanMode`, the plan review: Claude asks it with options of its own,
    /// and the request names only the dialog it is asked in, where a person
    /// answers it.
    Plan(AgentApprovalRequest),
}

/// A plain approve/deny prompt a chat can show and answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NativeApprovalPrompt {
    pub tool_name: String,
    /// The tool input a person needs to judge the request, bounded.
    pub summary: String,
    /// Whether the summary is the tool's whole input, as Claude gave it, and
    /// is drawn as it is written (`is_drawn_as_written`).
    pub whole: bool,
    /// The dialog Claude asks this with, when it is known how it is drawn.
    pub dialog: Option<AgentApprovalDialog>,
}

/// The tool whose permission prompt is the plan review, and the name Claude
/// Code 2.1.346 gives its dialog in plan mode.
const CLAUDE_PLAN_TOOL: &str = "ExitPlanMode";
const CLAUDE_PLAN_DIALOG_NAME: &str = "approve plan";

/// The input field that says what each tool acts on. Other tools show their
/// whole input.
const CLAUDE_SUMMARY_FIELDS: &[(&str, &str)] = &[
    ("Bash", "command"),
    ("Edit", "file_path"),
    ("MultiEdit", "file_path"),
    ("Write", "file_path"),
    ("Read", "file_path"),
    ("NotebookEdit", "notebook_path"),
    ("WebFetch", "url"),
    ("WebSearch", "query"),
    ("Glob", "pattern"),
    ("Grep", "pattern"),
];

/// The tools whose summarized field can say the whole input, with the fields
/// beside it that a person allows nothing more by: what Claude calls the
/// command, how long it may take and whether Claude waits for it, neither of
/// which its own dialog says, and which part of a file is read. The others
/// always ask more than their field, such as what a `Write` writes, and a hook
/// that predates `tool_input_slimmed` drops that from a large event.
const CLAUDE_INPUT_ASIDES: &[(&str, &[&str])] = &[
    ("Bash", &["description", "run_in_background", "timeout"]),
    ("Read", &["limit", "offset"]),
    ("WebSearch", &[]),
    ("Glob", &[]),
    ("Grep", &[]),
];

/// The field of a Bash input that asks to run outside the sandbox.
pub const CLAUDE_UNSANDBOXED_FIELD: &str = "dangerouslyDisableSandbox";

/// The dialog Claude Code asks for `event`'s tool call with, where `text` is
/// the tool's summary field. The wording is 2.1.346's, checked against the real
/// program by `scripts/qa/claude-approval-dialogs.py`.
///
/// It takes an answer only for a tool whose dialog says all a card does, where
/// it shows `text` as it is (`is_drawn_as_written`), and not to run outside the
/// sandbox, which a card does not say. Any other dialog has a name only, so a
/// surface can show its request, and is None where that is not known either.
fn claude_dialog(
    event: &Map<String, Value>,
    tool_name: &str,
    text: &str,
) -> Option<AgentApprovalDialog> {
    let input = |field: &str| event.get("tool_input").and_then(|input| input.get(field));
    let is_unsandboxed =
        input(CLAUDE_UNSANDBOXED_FIELD).is_some_and(|asks| *asks != Value::Bool(false));
    let says_which = input("url").or(input("command")).and_then(Value::as_str);
    let dialog = AgentApprovalDialog {
        name: claude_dialog_name(tool_name, text, says_which)?
            .replace(is_program_status_format_char, ""),
        drawing: (is_drawn_as_written(text) && !is_unsandboxed)
            .then(|| claude_dialog_drawing(event, tool_name, text))
            .flatten()
            .filter(AgentApprovalDialogDrawing::is_valid)
            .map(Box::new),
        terminal_only: false,
    };
    dialog.is_valid().then_some(dialog)
}

/// The name Claude gives that dialog (OSC 7501 `msg`), on one line. An MCP
/// tool's has the address or command in its input, if any (`says_which`).
/// Claude names the dialog of a long input only `permission prompt`, so a name
/// it never uses is harmless. The Host drops the invisible characters of one.
fn claude_dialog_name(tool_name: &str, text: &str, says_which: Option<&str>) -> Option<String> {
    let tool = match tool_name {
        "Bash" => "Bash",
        "Edit" => "Update",
        "Read" => "Read",
        "WebFetch" => "Fetch",
        "Write" => "Write",
        "NotebookEdit" => return Some("approve Edit Notebook".into()),
        "WebSearch" => return Some("approve Web Search".into()),
        _ => {
            let (server, tool) = tool_name.strip_prefix("mcp__")?.split_once("__")?;
            let which = says_which.map(|which| format!(": {}", one_line(which)));
            return Some(format!(
                "approve {server} - {tool} (MCP){}",
                which.unwrap_or_default()
            ));
        }
    };
    Some(format!("approve {tool}: {}", one_line(text)))
}

/// `text` as Claude names a dialog by it: on one line, with single blanks.
pub(crate) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How Claude draws that dialog. The change to a file, and what to read a page
/// for, stand under what `text` asks, and are not compared.
fn claude_dialog_drawing(
    event: &Map<String, Value>,
    tool_name: &str,
    text: &str,
) -> Option<AgentApprovalDialogDrawing> {
    let said = |field: &str| event.get(field).and_then(Value::as_str);
    let file = || Path::new(text).file_name()?.to_str();
    let proceed = || vec!["Do you want to proceed?".to_string()];
    let (titles, questions) = match tool_name {
        "Bash" => (&["Bash command"][..], proceed()),
        _ if text.contains('\n') => return None,
        "Read" => (&["Read file"][..], proceed()),
        "WebFetch" => (
            &["Fetch"][..],
            vec!["Do you want to allow Claude to fetch this content?".into()],
        ),
        "Edit" => (
            &["Edit file"][..],
            vec![format!("Do you want to make this edit to {}?", file()?)],
        ),
        "Write" => (
            &["Create file", "Overwrite file"][..],
            vec![
                format!("Do you want to create {}?", file()?),
                format!("Do you want to overwrite {}?", file()?),
            ],
        ),
        _ => return None,
    };
    let about_a_file = matches!(tool_name, "Edit" | "Write");
    // A subagent's dialog says whose it is.
    let whose = match (said("agent_id"), said("agent_type")) {
        (None, _) => String::new(),
        (Some(_), agent) => format!(" · from the {} agent", agent?),
    };
    Some(AgentApprovalDialogDrawing {
        titles: titles
            .iter()
            .map(|title| format!("{title}{whose}"))
            .collect(),
        subjects: [
            about_a_file.then(|| text.to_string()),
            said("cwd")
                .filter(|_| about_a_file)
                .and_then(|cwd| relative(text, cwd)),
        ]
        .into_iter()
        .flatten()
        .collect(),
        lines: match tool_name {
            "Bash" => text.split('\n').map(Into::into).collect(),
            "Read" => vec![format!("Read({text})")],
            "WebFetch" => vec![format!("url: {text}")],
            _ => vec![],
        },
        more_lines: about_a_file || tool_name == "WebFetch",
        questions,
        first_option: "1. Yes".into(),
        hint: "esc to cancel".into(),
        keys: [CLAUDE_APPROVE, CLAUDE_DENY]
            .into_iter()
            .flatten()
            .map(|(key, _)| (*key).into())
            .collect(),
        always: (tool_name == "Bash").then(claude_bash_always),
    })
}

/// Whether the dialog, and a card or an alert, show all of `text` as it is:
/// Claude draws a tab as blanks and some invisible characters by their code, its
/// name leaves a secret out as `[REDACTED]`, nobody sees blanks at the end of a
/// line, and around right-to-left letters a line is shown in another order.
#[must_use]
pub fn is_drawn_as_written(text: &str) -> bool {
    !text.trim().is_empty()
        && !text.contains("[REDACTED]")
        && !text.lines().any(|line| line.ends_with(' '))
        && !text.chars().any(|c| {
            c != ' '
                && c != '\n'
                && (c.is_control()
                    || c.is_whitespace()
                    || draws_as_nothing(c)
                    || is_right_to_left(c))
        })
}

/// Whether `character` is drawn as nothing, or as a blank, though it is no
/// space: a format character (Unicode's Cf, bidirectional controls among
/// them; most draw nothing, and a few draw over the digits after them),
/// another default ignorable code point, or one that system fonts leave
/// blank. Text from elsewhere that a person reads leaves these out.
#[must_use]
pub fn draws_as_nothing(character: char) -> bool {
    is_program_status_format_char(character) || draws_nothing(character)
}

/// The blocks Unicode sets apart for right-to-left scripts, such as Arabic and
/// Hebrew.
fn is_right_to_left(character: char) -> bool {
    matches!(
        u32::from(character),
        0x0590..=0x08FF
            | 0xFB1D..=0xFDFF
            | 0xFE70..=0xFEFE
            | 0x10800..=0x10FFF
            | 0x1E800..=0x1EFFF
    )
}

/// The characters drawn as nothing, or as a blank, that are no format
/// characters: Unicode's other default ignorable code points, the empty Braille
/// cell, the object replacement character, and those that system fonts leave
/// blank, most of them unassigned, and among them two CJK compatibility
/// ideographs (U+FA2E, U+FA2F).
fn draws_nothing(character: char) -> bool {
    matches!(
        u32::from(character),
        0x034F
            | 0x115F..=0x1160
            | 0x17B4..=0x17B5
            | 0x180B..=0x180F
            | 0x2065
            | 0x2800
            | 0x3164
            | 0xFE00..=0xFE0F
            | 0xFFA0
            | 0xFFF0..=0xFFF8
            | 0xE0000..=0xE0FFF
            | 0x0E00
            | 0x181A..=0x181F
            | 0x1879..=0x187F
            | 0x18AB..=0x18AF
            | 0xA48D..=0xA48F
            | 0xFA2E..=0xFA2F
            | 0xFB0F
            | 0xFF00
            | 0xFFBF..=0xFFC1
            | 0xFFC8..=0xFFC9
            | 0xFFD0..=0xFFD1
            | 0xFFD8..=0xFFD9
            | 0xFFDD..=0xFFDF
            | 0xFFE7
            | 0xFFEF
            | 0xFFFC
            | 0x13441..=0x13442
            | 0x16FE4
            | 0x1D159
    )
}

/// `path` as Claude shows it from `cwd`: relative, also when it is elsewhere.
fn relative(path: &str, cwd: &str) -> Option<String> {
    let (path, cwd) = (Path::new(path), Path::new(cwd));
    let plain = |path: &Path| {
        path.is_absolute()
            && path
                .components()
                .all(|part| !matches!(part, Component::ParentDir | Component::CurDir))
    };
    if !plain(path) || !plain(cwd) {
        return None;
    }
    let shared = path
        .components()
        .zip(cwd.components())
        .take_while(|(own, others)| own == others)
        .count();
    let up = cwd.components().skip(shared).map(|_| Component::ParentDir);
    let relative: std::path::PathBuf = up.chain(path.components().skip(shared)).collect();
    relative.to_str().map(Into::into)
}

/// Every input field a Claude permission prompt is summarized from, for a
/// reporter that must slim an oversized hook body without losing it.
pub fn claude_approval_summary_fields() -> impl Iterator<Item = &'static str> {
    CLAUDE_SUMMARY_FIELDS.iter().map(|(_, field)| *field)
}

/// The input field that says what `tool_name` acts on, or None for a tool whose
/// prompt shows its whole input.
fn claude_summary_field(tool_name: &str) -> Option<&'static str> {
    CLAUDE_SUMMARY_FIELDS
        .iter()
        .find(|(tool, _)| *tool == tool_name)
        .map(|(_, field)| *field)
}

/// How many characters a reporter keeps of each text of an oversized event:
/// more than any summary has bytes, so the summary stays as it was.
pub const CLAUDE_SLIM_TEXT_CHARS: usize = 4096;

/// The tool input an oversized `event` keeps when its prompt shows all of it:
/// each text cut to `CLAUDE_SLIM_TEXT_CHARS`. None for a tool summarized from
/// one field, which `claude_approval_summary_fields` keeps.
#[must_use]
pub fn claude_bounded_tool_input(event: &Map<String, Value>) -> Option<Value> {
    let tool_name = event.get("tool_name").and_then(Value::as_str)?;
    if claude_summary_field(tool_name).is_some() {
        return None;
    }
    event
        .get("tool_input")
        .filter(|input| !input.is_null())
        .map(|input| bounded_texts(input, CLAUDE_SLIM_TEXT_CHARS))
}

fn bounded_texts(value: &Value, chars: usize) -> Value {
    match value {
        Value::String(text) => Value::String(text.chars().take(chars).collect()),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| bounded_texts(item, chars))
                .collect(),
        ),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, item)| (key.clone(), bounded_texts(item, chars)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Reads one Claude `PermissionRequest` hook event. The summary is printable
/// (control characters other than line breaks and tabs become spaces) and at
/// most `max_summary_bytes`, cut on a character boundary. Cutting each text in
/// the input to at least `max_summary_bytes` characters leaves the summary
/// unchanged, which is how the hooks slim an oversized event. They
/// also say so (`tool_input_slimmed`): what they dropped does not show, so the
/// summary of such an event is never the whole input.
#[must_use]
pub fn claude_permission_prompt(
    event: &Map<String, Value>,
    max_summary_bytes: usize,
) -> ClaudePermissionPrompt {
    let tool_name = event
        .get("tool_name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if tool_name == CLAUDE_QUESTION_TOOL {
        return ClaudePermissionPrompt::Question(claude_question_request(event));
    }
    if tool_name == CLAUDE_PLAN_TOOL {
        return ClaudePermissionPrompt::Plan(claude_plan_request());
    }
    if tool_name.is_empty() {
        return ClaudePermissionPrompt::Approval(None);
    }
    let input = event.get("tool_input");
    let field = claude_summary_field(tool_name);
    let text = match (field, input) {
        (Some(field), Some(input)) => input
            .get(field)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        (None, Some(input)) if !input.is_null() => input.to_string(),
        _ => String::new(),
    };
    let summary = bounded_summary(&text, max_summary_bytes);
    let whole = summary == text
        && is_drawn_as_written(&text)
        && event.get("tool_input_slimmed").is_none()
        && field.is_none_or(|field| says_the_whole_input(tool_name, field, input));
    ClaudePermissionPrompt::Approval(Some(NativeApprovalPrompt {
        tool_name: tool_name.to_string(),
        summary,
        whole,
        dialog: claude_dialog(event, tool_name, &text),
    }))
}

/// The plan review as the Host follows it: by its dialog, which says all of
/// it. What the plan says is in the terminal, or in a file Claude saved it to.
fn claude_plan_request() -> AgentApprovalRequest {
    AgentApprovalRequest {
        tool_name: CLAUDE_PLAN_TOOL.into(),
        summary: String::new(),
        choices: vec![AgentApprovalChoice::Approve, AgentApprovalChoice::Deny],
        whole: false,
        dialog: Some(AgentApprovalDialog {
            name: CLAUDE_PLAN_DIALOG_NAME.into(),
            drawing: None,
            terminal_only: true,
        }),
        dialog_name: None,
        always: None,
        reason: None,
    }
}

/// Whether `field` says all of `tool_name`'s input but its asides.
fn says_the_whole_input(tool_name: &str, field: &str, input: Option<&Value>) -> bool {
    let Some((_, asides)) = CLAUDE_INPUT_ASIDES
        .iter()
        .find(|(tool, _)| *tool == tool_name)
    else {
        return false;
    };
    input.and_then(Value::as_object).is_some_and(|input| {
        input.iter().all(|(key, value)| {
            let key = key.as_str();
            let is_sandboxed = key == CLAUDE_UNSANDBOXED_FIELD && *value == Value::Bool(false);
            key == field || asides.contains(&key) || is_sandboxed
        })
    })
}

fn bounded_summary(text: &str, max_bytes: usize) -> String {
    const ELLIPSIS: char = '…';
    let printable: String = text
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() && c != '\n' && c != '\t' {
                ' '
            } else {
                c
            }
        })
        .collect();
    if printable.len() <= max_bytes {
        return printable;
    }
    let mut end = max_bytes.saturating_sub(ELLIPSIS.len_utf8());
    while !printable.is_char_boundary(end) {
        end -= 1;
    }
    let mut summary = printable[..end].to_string();
    summary.push(ELLIPSIS);
    summary
}

/// Claude Code numbers its permission options: 1 is "Yes", and Escape is
/// always "No". A number picks its option directly, wherever the pointer
/// stands. Each key is a W3C `KeyboardEvent` key and code. The option that
/// stops Claude asking is 2 where the dialog has one; it saves a rule Claude
/// chooses, which can allow more than the request, so the Host takes it only
/// while the dialog shows the rule a surface showed (`claude_bash_always`).
const CLAUDE_APPROVE: &[(&str, &str)] = &[("1", "Digit1")];
const CLAUDE_APPROVE_ALWAYS: &[(&str, &str)] = &[("2", "Digit2")];
const CLAUDE_DENY: &[(&str, &str)] = &[("Escape", "Escape")];

/// The option of a Bash dialog that allows the command and saves a rule in
/// the project's local settings, as Claude Code 2.1.346 draws it:
/// `2. Yes, and don’t ask again for: npm run *` saves `Bash(npm run *)`.
/// Its rule is not the hook's `permission_suggestions`: for `make` those say
/// `make`, and the option saves `make *`. A dialog with an `ask` rule has no
/// such option, and one for more than one rule words it otherwise; both are
/// answered in the terminal.
fn claude_bash_always() -> AgentApprovalDialogAlways {
    AgentApprovalDialogAlways {
        key: CLAUDE_APPROVE_ALWAYS[0].0.into(),
        before: "Yes, and don\u{2019}t ask again for: ".into(),
        saved_before: "Bash(".into(),
        saved_after: ")".into(),
    }
}

/// The keys (W3C key and code) that pick `choice` (`approve`,
/// `approve_always` or `deny`, the wire names of the Host's approval
/// choices) in `provider_id`'s approval prompt, or `None` when this
/// provider's prompt is not known.
#[must_use]
pub fn native_approval_answer_keys(
    provider_id: &str,
    choice: &str,
) -> Option<&'static [(&'static str, &'static str)]> {
    match (provider_id, choice) {
        ("claude", "approve") => Some(CLAUDE_APPROVE),
        ("claude", "approve_always") => Some(CLAUDE_APPROVE_ALWAYS),
        ("claude", "deny") => Some(CLAUDE_DENY),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(event: Value) -> ClaudePermissionPrompt {
        claude_permission_prompt(event.as_object().unwrap(), 2048)
    }

    fn approval(event: Value) -> NativeApprovalPrompt {
        match prompt(event) {
            ClaudePermissionPrompt::Approval(Some(approval)) => approval,
            other => panic!("expected a plain approval, got {other:?}"),
        }
    }

    #[test]
    fn a_prompt_reads_its_command_path_or_whole_input() {
        let bash = approval(serde_json::json!({
            "tool_name": "Bash",
            "tool_input": { "command": "cargo test -p dure", "description": "Run tests" },
        }));
        assert_eq!(bash.summary, "cargo test -p dure");
        let write = approval(serde_json::json!({
            "tool_name": "Write",
            "tool_input": { "file_path": "/tmp/fixture.txt", "content": "secret body" },
        }));
        assert_eq!(write.summary, "/tmp/fixture.txt");
        let mcp = approval(serde_json::json!({
            "tool_name": "mcp__fixture__lookup",
            "tool_input": { "id": 7 },
        }));
        assert_eq!(mcp.summary, r#"{"id":7}"#);
        assert!(claude_approval_summary_fields().any(|field| field == "file_path"));
    }

    /// The recordings of hmux-runtime's `claude_approval_dialogs` test prove
    /// the wording against the real program.
    #[test]
    fn a_dialog_says_the_whole_request() {
        let dialog = |tool: &str, input: Value| {
            approval(serde_json::json!({
                "tool_name": tool, "tool_input": input, "cwd": "/repo/app",
            }))
            .dialog
        };
        for (tool, input, name, asks) in [
            (
                "Bash",
                serde_json::json!({ "command": "set -e\n\n  echo   two" }),
                "approve Bash: set -e echo two",
                &["set -e", "", "  echo   two"][..],
            ),
            (
                "Read",
                serde_json::json!({ "file_path": "/etc/hosts" }),
                "approve Read: /etc/hosts",
                &["Read(/etc/hosts)"],
            ),
            (
                "WebFetch",
                serde_json::json!({ "url": "http://example.com/a", "prompt": "read" }),
                "approve Fetch: http://example.com/a",
                &["url: http://example.com/a"],
            ),
        ] {
            let dialog = dialog(tool, input).unwrap();
            assert_eq!(dialog.name, name);
            let drawing = dialog.drawing.unwrap();
            assert_eq!(drawing.lines, asks);
            assert_eq!(drawing.keys, ["1", "Escape"]);
        }
        for (path, shown) in [
            ("/repo/app/src/a b.txt", "src/a b.txt"),
            ("/repo/other/a b.txt", "../other/a b.txt"),
            ("/a b.txt", "../../a b.txt"),
        ] {
            let edit = dialog("Edit", serde_json::json!({ "file_path": path })).unwrap();
            assert_eq!(edit.name, format!("approve Update: {path}"));
            let edit = edit.drawing.unwrap();
            assert_eq!(edit.subjects, [path, shown]);
            assert_eq!(
                edit.questions,
                ["Do you want to make this edit to a b.txt?"]
            );
        }
        let write = dialog("Write", serde_json::json!({ "file_path": "a/../b.txt" })).unwrap();
        let subjects = write.drawing.unwrap().subjects;
        assert_eq!(subjects, ["a/../b.txt"], "its folder is not known");
    }

    /// Only a command's dialog saves a rule the Host can read; the others
    /// switch a mode or allow a folder for the session.
    #[test]
    fn only_a_commands_dialog_has_an_option_that_saves_a_rule() {
        let always = |tool: &str, input: Value| {
            approval(serde_json::json!({ "tool_name": tool, "tool_input": input }))
                .dialog
                .and_then(|dialog| dialog.drawing)
                .and_then(|drawing| drawing.always)
        };
        let bash = always("Bash", serde_json::json!({ "command": "npm run build" })).unwrap();
        assert_eq!(bash.key, "2");
        assert_eq!(bash.before, "Yes, and don’t ask again for: ");
        assert_eq!(bash.saved("npm run *"), "Bash(npm run *)");
        assert!(bash.is_valid());
        for (tool, input) in [
            ("Edit", serde_json::json!({ "file_path": "/a.txt" })),
            ("Read", serde_json::json!({ "file_path": "/etc/hosts" })),
            (
                "WebFetch",
                serde_json::json!({ "url": "http://example.com/a" }),
            ),
        ] {
            assert_eq!(always(tool, input), None, "{tool}");
        }
    }

    #[test]
    fn a_subagents_dialog_says_whose_it_is() {
        let titles = |fields: Value| {
            let mut event = serde_json::json!({
                "tool_name": "Bash", "tool_input": { "command": "ls" },
            });
            event
                .as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            let drawing = approval(event).dialog.unwrap().drawing;
            drawing.map(|drawing| drawing.titles)
        };
        assert_eq!(
            titles(serde_json::json!({})),
            Some(vec!["Bash command".into()])
        );
        assert_eq!(
            titles(serde_json::json!({ "agent_id": "a1", "agent_type": "Explore" })),
            Some(vec!["Bash command · from the Explore agent".into()])
        );
        assert_eq!(titles(serde_json::json!({ "agent_id": "a1" })), None);
    }

    /// A card does not say that a request leaves the sandbox.
    #[test]
    fn a_request_to_leave_the_sandbox_takes_no_answer() {
        for (asks, takes_answer) in [
            (serde_json::json!(true), false),
            (serde_json::json!("true"), false),
            (serde_json::json!(false), true),
        ] {
            let dialog = approval(serde_json::json!({
                "tool_name": "Bash",
                "tool_input": { "command": "ls", CLAUDE_UNSANDBOXED_FIELD: asks },
            }))
            .dialog
            .unwrap();
            assert_eq!(dialog.name, "approve Bash: ls");
            assert_eq!(dialog.drawing.is_some(), takes_answer);
        }
    }

    /// A dialog takes no answer where another request could read the same in
    /// it. Its name is still the request's.
    #[test]
    fn a_dialog_that_does_not_show_the_request_as_it_is_takes_no_answer() {
        for (tool, field, text, name) in [
            ("Bash", "command", "a\tb", "Bash: a b"),
            ("Bash", "command", "a\u{a0}b", "Bash: a b"),
            ("Bash", "command", "a\u{200d}b", "Bash: ab"),
            ("Bash", "command", "a \nb", "Bash: a b"),
            ("Bash", "command", "cat [REDACTED]", "Bash: cat [REDACTED]"),
            ("Bash", "command", "mv \u{5d0} b", "Bash: mv \u{5d0} b"),
            ("Edit", "file_path", "/\u{645}.txt", "Update: /\u{645}.txt"),
            ("Read", "file_path", "/two\nlines", "Read: /two lines"),
            ("Edit", "file_path", "/two\nlines", "Update: /two lines"),
            ("Write", "file_path", "/", "Write: /"),
        ] {
            let event = serde_json::json!({ "tool_name": tool, "tool_input": { field: text } });
            let dialog = approval(event).dialog.unwrap();
            assert_eq!(dialog.name, format!("approve {name}"));
            assert_eq!(dialog.drawing, None, "{text:?}");
        }
        // One whose name says only the tool, or little more.
        for (tool, input, name) in [
            (
                "WebSearch",
                serde_json::json!({ "query": "two words" }),
                "Web Search",
            ),
            (
                "NotebookEdit",
                serde_json::json!({ "notebook_path": "/a.ipynb" }),
                "Edit Notebook",
            ),
            (
                "mcp__qa__deploy",
                serde_json::json!({ "id": 7 }),
                "qa - deploy (MCP)",
            ),
            (
                "mcp__qa__deploy",
                serde_json::json!({ "url": "http://example.com" }),
                "qa - deploy (MCP): http://example.com",
            ),
        ] {
            let event = serde_json::json!({ "tool_name": tool, "tool_input": input });
            let dialog = approval(event).dialog.unwrap();
            assert_eq!(dialog.name, format!("approve {name}"));
            assert_eq!(dialog.drawing, None, "{tool}");
        }
        for character in [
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
            (0xFFFC, 0xFFFC),
            (0xFA2E, 0xFA2F),
            (0x181A, 0x181F),
            (0x0590, 0x08FF),
            (0xFB1D, 0xFDFF),
            (0xFE70, 0xFEFE),
            (0x10800, 0x10FFF),
            (0x1E800, 0x1EFFF),
        ]
        .into_iter()
        .flat_map(|(first, last)| first..=last)
        .filter_map(char::from_u32)
        {
            let command = format!("ls{character} -la");
            let event =
                serde_json::json!({ "tool_name": "Bash", "tool_input": { "command": command } });
            let asked = approval(event);
            let drawing = asked.dialog.and_then(|dialog| dialog.drawing);
            assert_eq!(drawing, None, "U+{:04X}", u32::from(character));
            assert!(!asked.whole, "U+{:04X}", u32::from(character));
        }
        for command in [
            "ls -la",
            "cat '한글 파일.txt'",
            "echo é ✓ 日本語 ᠠ ไทย ＡＢ",
        ] {
            let event =
                serde_json::json!({ "tool_name": "Bash", "tool_input": { "command": command } });
            let asked = approval(event);
            assert!(asked.dialog.unwrap().drawing.is_some(), "{command}");
            assert!(asked.whole, "{command}");
        }
        for (tool, input) in [
            ("Task", serde_json::json!({ "prompt": "go" })),
            ("Bash", serde_json::json!({ "command": "printf \u{1b}[2J" })),
            ("Bash", serde_json::json!({ "command": "x".repeat(2048) })),
        ] {
            let event = serde_json::json!({ "tool_name": tool, "tool_input": input });
            assert_eq!(approval(event).dialog, None, "{tool}");
        }
    }

    #[test]
    fn a_summary_is_whole_only_when_it_says_all_of_the_input_as_claude_gave_it() {
        let whole = |tool: &str, input: Value| {
            approval(serde_json::json!({ "tool_name": tool, "tool_input": input })).whole
        };
        for (tool, input) in [
            ("Bash", serde_json::json!({ "command": "npm test" })),
            (
                "Bash",
                serde_json::json!({ "command": "a\n  b", "description": "Run", "timeout": 9 }),
            ),
            (
                "Read",
                serde_json::json!({ "file_path": "/tmp/a", "offset": 1, "limit": 2 }),
            ),
            (
                "Bash",
                serde_json::json!({
                    "command": "ls", "run_in_background": true, "dangerouslyDisableSandbox": false,
                }),
            ),
            ("WebSearch", serde_json::json!({ "query": "two words" })),
            (
                "mcp__fixture__lookup",
                serde_json::json!({ "id": 7, "q": "a\nb" }),
            ),
        ] {
            assert!(whole(tool, input.clone()), "{tool} {input}");
        }
        for (tool, input) in [
            // What the summary leaves out.
            (
                "Write",
                serde_json::json!({ "file_path": "/tmp/a", "content": "body" }),
            ),
            (
                "Edit",
                serde_json::json!({ "file_path": "/tmp/a", "old_string": "a", "new_string": "b" }),
            ),
            (
                "Bash",
                serde_json::json!({ "command": "ls", "dangerouslyDisableSandbox": true }),
            ),
            (
                "WebFetch",
                serde_json::json!({ "url": "https://example.test", "prompt": "read" }),
            ),
            // What a hook that predates `tool_input_slimmed` left of one.
            ("Write", serde_json::json!({ "file_path": "/tmp/a" })),
            ("Edit", serde_json::json!({ "file_path": "/tmp/a" })),
            ("MultiEdit", serde_json::json!({ "file_path": "/tmp/a" })),
            (
                "NotebookEdit",
                serde_json::json!({ "notebook_path": "/a.ipynb" }),
            ),
            (
                "WebFetch",
                serde_json::json!({ "url": "https://example.test" }),
            ),
            // What it alters or cuts.
            ("Bash", serde_json::json!({ "command": "rm a\rb" })),
            ("Bash", serde_json::json!({ "command": "rm a\u{b}b" })),
            ("Bash", serde_json::json!({ "command": "rm a\\ " })),
            ("Bash", serde_json::json!({ "command": "x".repeat(2049) })),
            // What is not drawn as it is written.
            ("Bash", serde_json::json!({ "command": "a\tb" })),
            ("Bash", serde_json::json!({ "command": "a \nb" })),
            ("Bash", serde_json::json!({ "command": "mv \u{5d0} b" })),
            (
                "mcp__fixture__lookup",
                serde_json::json!({ "q": "a\u{202e}b" }),
            ),
            // What it cannot say.
            ("Bash", serde_json::json!({ "command": "" })),
            ("Bash", serde_json::json!({ "command": ["ls"] })),
            ("Bash", serde_json::json!("ls")),
            ("mcp__fixture__lookup", Value::Null),
        ] {
            assert!(!whole(tool, input.clone()), "{tool} {input}");
        }
        // The script hook's last form of an oversized event keeps the
        // summarized field alone, and says so.
        assert!(
            !approval(serde_json::json!({
                "tool_name": "Bash",
                "tool_input": { "command": "ls" },
                "tool_input_slimmed": true,
            }))
            .whole
        );
    }

    #[test]
    fn a_long_or_unprintable_input_is_bounded_on_a_character_boundary() {
        let command = format!("echo {}\r\u{1b}[2J", "가".repeat(2000));
        let bash = approval(serde_json::json!({
            "tool_name": "Bash",
            "tool_input": { "command": command },
        }));
        assert!(bash.summary.len() <= 2048);
        assert!(bash.summary.ends_with('…'));
        assert!(!bash.summary.contains('\u{1b}'));
    }

    /// The hooks slim an oversized event by cutting each text of its tool input;
    /// the summary must not notice.
    #[test]
    fn bounding_each_input_text_past_the_summary_keeps_the_summary() {
        for event in [
            serde_json::json!({
                "tool_name": "mcp__notion__create_page",
                "tool_input": {
                    "title": "가나", "content": "가".repeat(30_000),
                    "blocks": [{ "text": "😀".repeat(9_000) }, 7, null],
                },
            }),
            serde_json::json!({
                "tool_name": "mcp__fixture__escape",
                "tool_input": { "a": "\n\"\u{1}".repeat(5_000), "b": "x".repeat(5_000) },
            }),
            serde_json::json!({
                "tool_name": "Bash",
                "tool_input": { "command": format!("echo {}", "가".repeat(9_000)) },
            }),
            serde_json::json!({
                "tool_name": "mcp__fixture__short",
                "tool_input": { "query": "short", "limit": 3 },
            }),
        ] {
            let mut slimmed = event.clone();
            slimmed["tool_input"] = bounded_texts(&event["tool_input"], CLAUDE_SLIM_TEXT_CHARS);
            assert_eq!(
                prompt(slimmed),
                prompt(event.clone()),
                "{}",
                event["tool_name"]
            );
        }
        // A bound short of the summary would show.
        let event = serde_json::json!({
            "tool_name": "mcp__fixture__long",
            "tool_input": { "text": "x".repeat(5_000) },
        });
        let mut short = event.clone();
        short["tool_input"] = bounded_texts(&event["tool_input"], 2_000);
        assert_ne!(prompt(short), prompt(event));
    }

    #[test]
    fn prompts_that_are_not_plain_approvals_carry_no_content() {
        assert_eq!(
            prompt(serde_json::json!({ "tool_name": "AskUserQuestion" })),
            ClaudePermissionPrompt::Question(None)
        );
        assert_eq!(
            prompt(serde_json::json!({ "tool_input": { "command": "ls" } })),
            ClaudePermissionPrompt::Approval(None)
        );
    }

    /// Claude Code 2.1.346 reports the plan with no input at all, and names
    /// its dialog `approve plan` (`scripts/qa/claude-approval-dialogs.py`).
    #[test]
    fn the_plan_review_names_only_the_dialog_it_is_asked_in() {
        for input in [
            serde_json::json!({}),
            serde_json::json!({ "plan": "# Plan" }),
        ] {
            let ClaudePermissionPrompt::Plan(request) =
                prompt(serde_json::json!({ "tool_name": "ExitPlanMode", "tool_input": input }))
            else {
                panic!("the plan review is its own prompt");
            };
            assert!(request.is_valid());
            assert_eq!(request.tool_name, "ExitPlanMode");
            assert_eq!((request.summary.as_str(), request.whole), ("", false));
            let dialog = request.dialog.unwrap();
            assert_eq!(dialog.name, "approve plan");
            assert!(dialog.terminal_only && dialog.drawing.is_none());
        }
    }

    #[test]
    fn claude_choices_name_their_prompt_options() {
        assert_eq!(
            native_approval_answer_keys("claude", "approve"),
            Some(&[("1", "Digit1")][..])
        );
        assert_eq!(
            native_approval_answer_keys("claude", "approve_always"),
            Some(&[("2", "Digit2")][..])
        );
        assert_eq!(
            native_approval_answer_keys("claude", "deny"),
            Some(&[("Escape", "Escape")][..])
        );
    }

    #[test]
    fn an_unknown_provider_or_choice_has_no_answer() {
        assert_eq!(native_approval_answer_keys("codex", "approve"), None);
        assert_eq!(native_approval_answer_keys("claude", "maybe"), None);
    }
}
