//! What a chat agent's permission request asks to run, as the text a phone
//! shows, and whether that is all of it.
//!
//! Two sides decide that: the bridge that read the provider's request says
//! whether it passed on everything (`presentation.whole`), and this module
//! whether its text says everything it got and is drawn as it is written.

use super::agent_chat::text_field;
use super::allow::{Asked, takes_allow};
use dure_hub_protocol::agent_chat::AgentChatPendingKind;
use dure_hub_protocol::allow::{ALLOW_ONCE, AllowShown};
use dure_provider_hooks::native_approval::{
    ClaudePermissionPrompt, claude_permission_prompt, is_drawn_as_written,
};
use hmux_session_protocol::{
    AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES as MAX_SUMMARY_BYTES,
    AGENT_APPROVAL_REQUEST_MAX_TOOL_NAME_BYTES as MAX_TOOL_NAME_BYTES,
};
use serde_json::{Map, Value, json};

pub(super) fn permission_for_phone(provider_id: &str, payload: &Value) -> AgentChatPendingKind {
    let tool_name = text_field(payload.get("toolName")).or_else(|| said(payload, "toolName"));
    let (summary, says_all) = if provider_id == "claude" {
        claude_text(
            tool_name.as_deref().unwrap_or_default(),
            payload.get("input"),
        )
    } else {
        presented_text(payload)
    };
    let passed_on = payload.pointer("/presentation/whole") == Some(&Value::Bool(true));
    // What a phone can show: a name on one line, a text with its lines.
    let named = tool_name
        .as_deref()
        .map(|name| bounded(printable(name, false), MAX_TOOL_NAME_BYTES));
    let shown = summary.as_deref().map(|text| printable(text, true));
    let whole = passed_on
        && says_all
        && !may_change_files_outside(payload)
        && shown.is_some()
        && shown == summary
        && named == tool_name
        && tool_name.as_deref().is_none_or(is_drawn_as_written);
    AgentChatPendingKind::Permission {
        tool_name: named,
        display_name: said(payload, "displayName"),
        summary: shown,
        whole,
        allow_scope: said(payload, "allowScope"),
    }
}

/// Whether the request changes a file outside the agent's workspace, or one
/// that nobody could place. A phone's card cannot say so, so the person
/// allows it on the computer, whose card does (#2569).
fn may_change_files_outside(payload: &Value) -> bool {
    let field = |name: &str| payload.get("presentation").and_then(|said| said.get(name));
    let Some(files) = field("files").and_then(Value::as_array) else {
        return false;
    };
    files.is_empty()
        || field("moreFilesOutside").is_some()
        || files
            .iter()
            .any(|file| file.get("outsideWorkspace") == Some(&Value::Bool(true)))
}

/// Whether the computer takes a phone's Allow for this request, read as it
/// waits now. A phone that predates `AllowShown` showed only the tool's name,
/// and a chat agent's card offers Allow only for a whole request.
pub(super) fn takes_phone_allow(
    provider_id: &str,
    payload: &Value,
    shown: Option<&AllowShown>,
) -> bool {
    let AgentChatPendingKind::Permission {
        whole, allow_scope, ..
    } = permission_for_phone(provider_id, payload)
    else {
        return false;
    };
    let asked = Asked {
        whole,
        scope: allow_scope.as_deref().unwrap_or(ALLOW_ONCE),
    };
    takes_allow(&asked, shown.filter(|shown| !shown.partial))
}

fn said(payload: &Value, field: &str) -> Option<String> {
    text_field(payload.get("presentation")?.get(field))
}

/// A Claude request as its terminal agents show it, when that says all of the
/// input; otherwise the input itself, when it fits.
fn claude_text(tool_name: &str, input: Option<&Value>) -> (Option<String>, bool) {
    let event = Map::from_iter([
        ("tool_name".to_string(), json!(tool_name)),
        ("tool_input".to_string(), json!(input)),
    ]);
    // A plan is reviewed on the computer.
    let ClaudePermissionPrompt::Approval(Some(prompt)) =
        claude_permission_prompt(&event, MAX_SUMMARY_BYTES)
    else {
        return (None, false);
    };
    if prompt.whole {
        return (Some(prompt.summary), true);
    }
    match input.map(written_out).filter(|text| shows_whole(text)) {
        Some(text) => (Some(text), true),
        None => (Some(prompt.summary).filter(|text| !text.is_empty()), false),
    }
}

/// What the other providers' bridges present, and the input.
fn presented_text(payload: &Value) -> (Option<String>, bool) {
    let input = payload.get("input").filter(|input| !input.is_null());
    let command = input.and_then(|input| input.get("command"));
    let description =
        said(payload, "description").filter(|text| command.and_then(Value::as_str) != Some(text));
    let text = [
        said(payload, "title"),
        description,
        said(payload, "blockedPath"),
        said(payload, "decisionReason"),
        input.map(|input| match (command, input.as_object()) {
            (Some(Value::String(command)), Some(fields))
                if fields.len() == 1 && is_drawn_as_written(command) =>
            {
                command.clone()
            }
            _ => written_out(input),
        }),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n\n");
    if text.is_empty() {
        return (None, false);
    }
    let whole = shows_whole(&text);
    (Some(bounded(text, MAX_SUMMARY_BYTES)), whole)
}

fn shows_whole(text: &str) -> bool {
    text.len() <= MAX_SUMMARY_BYTES && is_drawn_as_written(text)
}

/// A control character as a blank, as a terminal agent's summary has it, but
/// for a text's line breaks and tabs: a phone shows nothing with one.
fn printable(text: &str, keeps_lines: bool) -> String {
    let kept = |c: char| keeps_lines && (c == '\n' || c == '\t');
    text.chars()
        .map(|c| if c.is_control() && !kept(c) { ' ' } else { c })
        .collect()
}

/// `input` with every line break and control character as its code.
fn written_out(input: &Value) -> String {
    serde_json::to_string_pretty(input).unwrap_or_default()
}

fn bounded(mut text: String, max_bytes: usize) -> String {
    const ELLIPSIS: char = '…';
    if text.len() > max_bytes {
        let mut end = max_bytes - ELLIPSIS.len_utf8();
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push(ELLIPSIS);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(provider_id: &str, payload: Value) -> (Option<String>, bool) {
        match permission_for_phone(provider_id, &payload) {
            AgentChatPendingKind::Permission { summary, whole, .. } => (summary, whole),
            other => panic!("{other:?}"),
        }
    }

    fn claude(tool: &str, input: Value) -> (Option<String>, bool) {
        asked(
            "claude",
            json!({ "toolName": tool, "input": input, "presentation": { "whole": true } }),
        )
    }

    #[test]
    fn a_claude_request_says_all_of_its_input_or_is_not_whole() {
        assert_eq!(
            claude(
                "Bash",
                json!({ "command": "npm test", "description": "Test" })
            ),
            (Some("npm test".into()), true)
        );
        // What a terminal agent's card leaves out is written out here.
        assert_eq!(
            claude("Write", json!({ "file_path": "/a", "content": "x\ty\n" })),
            (
                Some("{\n  \"content\": \"x\\ty\\n\",\n  \"file_path\": \"/a\"\n}".into()),
                true
            )
        );
        assert_eq!(
            claude(
                "Bash",
                json!({ "command": "ls", "dangerouslyDisableSandbox": true })
            ),
            (
                Some("{\n  \"command\": \"ls\",\n  \"dangerouslyDisableSandbox\": true\n}".into()),
                true
            )
        );
        // Over the bound, or with a character nobody sees.
        assert_eq!(
            claude(
                "Write",
                json!({ "file_path": "/a", "content": "x".repeat(3000) })
            ),
            (Some("/a".into()), false)
        );
        assert!(!claude("Bash", json!({ "command": "ls \u{202e}a" })).1);
        assert!(!claude("mcp__x__\u{200b}y", json!({ "id": 1 })).1);
        assert_eq!(
            claude("ExitPlanMode", json!({ "plan": "# Plan" })),
            (None, false)
        );
    }

    #[test]
    fn a_request_its_bridge_did_not_pass_on_whole_is_not_whole() {
        for presentation in [
            json!({}),
            json!({ "whole": false }),
            json!({ "whole": "true" }),
        ] {
            let payload = json!({
                "toolName": "Bash", "input": { "command": "ls" }, "presentation": presentation,
            });
            assert_eq!(asked("claude", payload), (Some("ls".into()), false));
        }
    }

    #[test]
    fn the_other_providers_requests_say_what_their_bridges_present() {
        let command = json!({
            "presentation": { "description": "Needs the network", "blockedPath": "/qa", "whole": true },
            "input": { "command": "npm install" },
            "providerRequest": { "method": "item/commandExecution/requestApproval" },
        });
        assert_eq!(
            asked("codex", command),
            (Some("Needs the network\n\n/qa\n\nnpm install".into()), true)
        );
        // The command is its own description when Codex gives no reason.
        let unexplained = json!({
            "presentation": { "description": "npm test", "whole": true }, "input": { "command": "npm test" },
        });
        assert_eq!(asked("codex", unexplained), (Some("npm test".into()), true));
        let tabbed = json!({ "presentation": { "whole": true }, "input": { "command": "a\tb" } });
        assert_eq!(
            asked("codex", tabbed),
            (Some("{\n  \"command\": \"a\\tb\"\n}".into()), true)
        );
        let confirm = json!({ "presentation": { "title": "Go on?", "description": "It runs npm test", "whole": true } });
        assert_eq!(
            asked("pi", confirm),
            (Some("Go on?\n\nIt runs npm test".into()), true)
        );
        let patterns = json!({ "presentation": { "title": "bash", "description": "[\"ls\"]" } });
        assert_eq!(
            asked("opencode", patterns),
            (Some("bash\n\n[\"ls\"]".into()), false)
        );
        assert_eq!(
            asked("codex", json!({ "presentation": { "whole": true } })),
            (None, false)
        );
        let (text, whole) = asked(
            "codex",
            json!({ "presentation": { "whole": true }, "input": { "command": "é".repeat(2000) } }),
        );
        assert!(!whole);
        assert!(text.is_some_and(|text| text.len() <= MAX_SUMMARY_BYTES && text.ends_with('…')));
    }

    #[test]
    fn a_phone_allows_no_change_of_a_file_outside_the_workspace() {
        let request = |mut presentation: Value| {
            presentation["whole"] = json!(true);
            json!({
                "presentation": presentation,
                "input": { "changes": [{ "path": "/qa/a", "kind": { "type": "add" }, "diff": "1" }] },
            })
        };
        let inside = json!({ "path": "/qa/a", "change": "add" });
        let outside = json!({ "path": "/b", "change": "add", "outsideWorkspace": true });
        for (files, whole) in [
            (json!({ "files": [inside] }), true),
            (json!({ "files": [inside], "moreFilesInside": 3 }), true),
            (json!({ "files": [outside, inside] }), false),
            (json!({ "files": [inside], "moreFilesOutside": 1 }), false),
            // Codex did not say which files.
            (json!({ "files": [] }), false),
        ] {
            let payload = request(files.clone());
            assert_eq!(asked("codex", payload.clone()).1, whole, "{files}");
            let once = AllowShown {
                scope: ALLOW_ONCE.to_string(),
                partial: false,
                rule: None,
            };
            assert_eq!(takes_phone_allow("codex", &payload, Some(&once)), whole);
        }
    }

    /// A phone shows no text with a control character, so it crosses as a
    /// blank, and the request is not whole.
    #[test]
    fn a_control_character_crosses_as_a_blank() {
        let reason = json!({
            "presentation": { "description": "Needs\r the \u{1b}[2Knetwork", "whole": true },
            "input": { "command": "npm install" },
        });
        assert_eq!(
            asked("codex", reason),
            (Some("Needs  the  [2Knetwork\n\nnpm install".into()), false)
        );
        let confirm = json!({ "presentation": { "title": "Go on?\u{85}", "whole": true } });
        assert_eq!(asked("pi", confirm), (Some("Go on? ".into()), false));
    }

    /// A phone shows a tool's name on one line and up to its bound, so a name it
    /// cannot show crosses as it can, and the request is not whole.
    #[test]
    fn a_tool_name_crosses_as_a_phone_can_show_it() {
        let named = |name: &str| {
            permission_for_phone(
                "codex",
                &json!({
                    "presentation": { "toolName": name, "description": "Remove it?", "whole": true },
                    "input": { "id": 7 },
                }),
            )
        };
        let AgentChatPendingKind::Permission {
            tool_name, whole, ..
        } = named("remove\nfile")
        else {
            panic!("a permission");
        };
        assert_eq!((tool_name.as_deref(), whole), (Some("remove file"), false));
        let AgentChatPendingKind::Permission {
            tool_name, whole, ..
        } = named(&"x".repeat(200))
        else {
            panic!("a permission");
        };
        assert!(!whole);
        assert!(
            tool_name.is_some_and(|name| name.len() <= MAX_TOOL_NAME_BYTES && name.ends_with('…'))
        );
    }

    #[test]
    fn a_phones_allow_is_taken_only_for_a_whole_request_it_showed() {
        let once = |partial| AllowShown {
            scope: ALLOW_ONCE.to_string(),
            partial,
            rule: None,
        };
        let turn = AllowShown {
            scope: "turn".to_string(),
            partial: false,
            rule: None,
        };
        let bash = json!({ "toolName": "Bash", "input": { "command": "ls" }, "presentation": { "whole": true } });
        assert!(takes_phone_allow("claude", &bash, Some(&once(false))));
        // A phone that predates it showed only the tool's name.
        assert!(!takes_phone_allow("claude", &bash, None));
        assert!(!takes_phone_allow("claude", &bash, Some(&turn)));
        // A chat agent's card offers Allow only for a whole request.
        assert!(!takes_phone_allow("claude", &bash, Some(&once(true))));
        let not_passed_on =
            json!({ "toolName": "Bash", "input": { "command": "ls" }, "presentation": {} });
        assert!(!takes_phone_allow(
            "claude",
            &not_passed_on,
            Some(&once(false))
        ));
        let permissions = json!({
            "presentation": { "description": "Network", "allowScope": "turn", "whole": true },
            "input": { "network": true },
        });
        assert!(takes_phone_allow("codex", &permissions, Some(&turn)));
        assert!(!takes_phone_allow(
            "codex",
            &permissions,
            Some(&once(false))
        ));
        let opencode = json!({ "presentation": { "title": "bash", "description": "[\"ls\"]" } });
        assert!(!takes_phone_allow(
            "opencode",
            &opencode,
            Some(&once(false))
        ));
    }

    #[test]
    fn names_the_tool_and_how_long_allow_holds() {
        let payload = json!({
            "presentation": {
                "description": "Allow Files to remove a file?", "toolName": "remove_file",
                "allowScope": "turn", "whole": true,
            },
            "input": { "id": 7 },
        });
        assert_eq!(
            permission_for_phone("codex", &payload),
            AgentChatPendingKind::Permission {
                tool_name: Some("remove_file".into()),
                display_name: None,
                summary: Some("Allow Files to remove a file?\n\n{\n  \"id\": 7\n}".into()),
                whole: true,
                allow_scope: Some("turn".into()),
            }
        );
    }
}
