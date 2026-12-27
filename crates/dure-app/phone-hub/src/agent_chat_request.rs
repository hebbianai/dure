//! What a chat agent's permission request asks to run, as the text a phone
//! shows, and whether that is all of it.
//!
//! Two sides decide that: the bridge that read the provider's request says
//! whether it passed on everything (`presentation.whole`), and this module
//! whether its text says everything it got and is drawn as it is written.
//!
//! And the connector a provider asks the person to reconnect.

use super::agent_chat::text_field;
use super::agent_chat_files::{Outside, changes_files, request_files};
use super::allow::{Asked, takes_allow};
use dure_hub_protocol::agent_chat::{AgentChatPendingKind, MAX_AGENT_CHAT_LABEL_BYTES};
use dure_hub_protocol::allow::{ALLOW_ONCE, AllowShown};
use dure_provider_hooks::native_approval::{
    ClaudePermissionPrompt, claude_permission_prompt, is_drawn_as_written,
};
use hmux_session_protocol::{
    AGENT_APPROVAL_REQUEST_MAX_SUMMARY_BYTES as MAX_SUMMARY_BYTES,
    AGENT_APPROVAL_REQUEST_MAX_TOOL_NAME_BYTES as MAX_TOOL_NAME_BYTES,
};
use serde_json::{Map, Value, json};

pub(super) fn permission_for_phone(
    shows_chat_diffs: bool,
    provider_id: &str,
    payload: &Value,
) -> AgentChatPendingKind {
    let with_diffs = shows_chat_diffs && provider_id == "codex" && changes_files(payload);
    let files = request_files(payload, with_diffs);
    let has_diffs = files
        .as_ref()
        .is_some_and(|files| files.listed.iter().any(|file| file.diff.is_some()));
    let tool_name = text_field(payload.get("toolName")).or_else(|| said(payload, "toolName"));
    let (summary, says_all) = if provider_id == "claude" {
        claude_text(
            tool_name.as_deref().unwrap_or_default(),
            payload.get("input"),
        )
    } else {
        presented_text(payload, has_diffs)
    };
    // What a phone can show: a name on one line, a text with its lines.
    let named = tool_name
        .as_deref()
        .map(|name| bounded(printable(name, false), MAX_TOOL_NAME_BYTES));
    let shown = summary.as_deref().map(|text| printable(text, true));
    let says_everything = says_all
        && (shown.is_some() || has_diffs)
        && shown == summary
        && named == tool_name
        && tool_name.as_deref().is_none_or(is_drawn_as_written);
    let passed_on = |flag: &str| {
        payload.get("presentation").and_then(|says| says.get(flag)) == Some(&Value::Bool(true))
    };
    let allow_scope = said(payload, "allowScope");
    // Even inside the workspace a summary alone cannot speak for a diff.
    // A file list says everything about one change only.
    let outside = files.as_ref().map(|files| files.outside);
    let complete = match outside {
        Some(Outside::Listed) => passed_on("wholeWithFiles"),
        Some(Outside::Unlisted) => false,
        _ => passed_on("whole"),
    } && says_everything
        && (!with_diffs || files.as_ref().is_some_and(|files| files.all_diffs));
    let needs_files = with_diffs || outside == Some(Outside::Listed);
    let (files, more_files) = files.map_or((Vec::new(), 0), |files| (files.listed, files.more));
    AgentChatPendingKind::Permission {
        tool_name: named,
        display_name: said(payload, "displayName"),
        summary: shown,
        whole: complete && !needs_files,
        whole_with_files: complete && needs_files && holds_once(allow_scope.as_deref()),
        allow_scope,
        files,
        more_files,
    }
}

/// The connector a provider's question asks the person to reconnect, or none
/// for any other question. Its page crosses whole or not at all: a phone must
/// not open an address that was cut.
pub(super) fn reconnect_for_phone(payload: &Value) -> Option<AgentChatPendingKind> {
    let reconnect = payload.get("reconnect")?;
    let connector = text_field(reconnect.get("connector"))?;
    let url = text_field(reconnect.get("url"))?;
    (url.len() <= MAX_AGENT_CHAT_LABEL_BYTES).then(|| AgentChatPendingKind::Reconnect {
        connector: bounded(printable(&connector, false), MAX_TOOL_NAME_BYTES),
        message: said(payload, "description")
            .map(|text| bounded(printable(&text, true), MAX_SUMMARY_BYTES)),
        url,
    })
}

fn holds_once(scope: Option<&str>) -> bool {
    scope.is_none_or(|scope| scope == ALLOW_ONCE)
}

/// Whether the computer takes a phone's Allow for this request, read as it
/// waits now. A phone that predates `AllowShown` showed only the tool's name,
/// and a chat agent's card offers Allow only for a whole request, or for one
/// that is whole with its files when it showed them. That it did is enough to
/// know which: the store keeps what waits under a request's ID as it is
/// (`a_request_never_changes_under_its_id` in its tests).
/// The greeting chooses the card even on the answer. A paths-only proof
/// cannot select the legacy rules on a phone that opted into diffs.
pub(super) fn takes_phone_allow(
    shows_chat_diffs: bool,
    provider_id: &str,
    payload: &Value,
    shown: Option<&AllowShown>,
) -> bool {
    let AgentChatPendingKind::Permission {
        whole,
        whole_with_files,
        allow_scope,
        files,
        ..
    } = permission_for_phone(shows_chat_diffs, provider_id, payload)
    else {
        return false;
    };
    let asked = Asked {
        whole: whole || (whole_with_files && shown.is_some_and(|shown| shown.files)),
        scope: allow_scope.as_deref().unwrap_or(ALLOW_ONCE),
    };
    let diffs = files.iter().any(|file| file.diff.is_some());
    takes_allow(
        &asked,
        shown.filter(|shown| !shown.partial && shown.diffs == diffs),
    )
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
fn presented_text(payload: &Value, with_diffs: bool) -> (Option<String>, bool) {
    let input = payload
        .get("input")
        .filter(|input| !with_diffs && !input.is_null());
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
        return (None, with_diffs);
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
        match permission_for_phone(false, provider_id, &payload) {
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
                false,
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

    /// As the Codex bridge presents it (`codex_timeline_bridge::pending`).
    #[test]
    fn a_connector_to_reconnect_crosses_with_its_whole_page_or_not_at_all() {
        let asked = |connector: &str, url: &str| {
            reconnect_for_phone(&json!({
                "presentation": { "description": "Reconnect GitHub on ChatGPT.", "blockedPath": null },
                "reconnect": { "connector": connector, "url": url },
                "providerRequest": { "method": "mcpServer/elicitation/request" },
            }))
        };
        let page = "https://chatgpt.com/apps/github/connector_1";
        let crossed = |connector: &str, url: &str| {
            Some(AgentChatPendingKind::Reconnect {
                connector: connector.into(),
                message: Some("Reconnect GitHub on ChatGPT.".into()),
                url: url.into(),
            })
        };
        assert_eq!(asked("GitHub", page), crossed("GitHub", page));
        assert_eq!(asked("Git\nHub", page), crossed("Git Hub", page));
        let filler = MAX_AGENT_CHAT_LABEL_BYTES - page.len();
        let longest = format!("{page}{}", "x".repeat(filler));
        assert_eq!(asked("GitHub", &longest), crossed("GitHub", &longest));
        assert_eq!(asked("GitHub", &format!("{longest}x")), None);
        assert_eq!(asked(" ", page), None);
        assert_eq!(asked("GitHub", ""), None);
        assert_eq!(
            reconnect_for_phone(&json!({ "input": { "questions": [] } })),
            None
        );
    }

    #[test]
    fn a_phones_allow_is_taken_only_for_a_whole_request_it_showed() {
        let once = |partial| AllowShown {
            scope: ALLOW_ONCE.to_string(),
            partial,
            rule: None,
            files: false,
            diffs: false,
        };
        let turn = AllowShown {
            scope: "turn".to_string(),
            partial: false,
            rule: None,
            files: false,
            diffs: false,
        };
        let bash = json!({ "toolName": "Bash", "input": { "command": "ls" }, "presentation": { "whole": true } });
        assert!(takes_phone_allow(
            false,
            "claude",
            &bash,
            Some(&once(false))
        ));
        // A phone that predates it showed only the tool's name.
        assert!(!takes_phone_allow(false, "claude", &bash, None));
        assert!(!takes_phone_allow(false, "claude", &bash, Some(&turn)));
        // A chat agent's card offers Allow only for a whole request.
        assert!(!takes_phone_allow(
            false,
            "claude",
            &bash,
            Some(&once(true))
        ));
        let not_passed_on =
            json!({ "toolName": "Bash", "input": { "command": "ls" }, "presentation": {} });
        assert!(!takes_phone_allow(
            false,
            "claude",
            &not_passed_on,
            Some(&once(false))
        ));
        let permissions = json!({
            "presentation": { "description": "Network", "allowScope": "turn", "whole": true },
            "input": { "network": true },
        });
        assert!(takes_phone_allow(false, "codex", &permissions, Some(&turn)));
        assert!(!takes_phone_allow(
            false,
            "codex",
            &permissions,
            Some(&once(false))
        ));
        let opencode = json!({ "presentation": { "title": "bash", "description": "[\"ls\"]" } });
        assert!(!takes_phone_allow(
            false,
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
            permission_for_phone(false, "codex", &payload),
            AgentChatPendingKind::Permission {
                tool_name: Some("remove_file".into()),
                display_name: None,
                summary: Some("Allow Files to remove a file?\n\n{\n  \"id\": 7\n}".into()),
                whole: true,
                allow_scope: Some("turn".into()),
                files: Vec::new(),
                more_files: 0,
                whole_with_files: false,
            }
        );
    }

    /// A change as the Codex bridge presents it, with `says` over it.
    fn file_change(says: Value) -> Value {
        let mut presentation = json!({ "description": null, "blockedPath": null });
        for (field, value) in says.as_object().unwrap() {
            presentation[field] = value.clone();
        }
        json!({
            "presentation": presentation,
            "input": { "changes": [{ "path": "/b", "kind": { "type": "add" }, "diff": "+1" }] },
            "providerRequest": { "method": "item/fileChange/requestApproval" },
        })
    }

    fn diff_card(payload: &Value) -> Value {
        serde_json::to_value(permission_for_phone(true, "codex", payload)).unwrap()
    }

    #[test]
    fn chat_diffs_agree_with_the_phone_on_visible_content() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../testdata/chat-diffs-v1.json")).unwrap();
        let mut mismatches = Vec::new();
        for case in cases {
            let kind = &case["change"];
            let mut payload =
                file_change(json!({"files":[{"path":"/b","change":kind}], "whole":true}));
            payload["input"]["changes"][0] =
                json!({"path":"/b","kind":{"type":kind},"diff":case["diff"]});
            let card = diff_card(&payload);
            let visible = case["shown"] == true;
            let diff = &card["files"][0]["diff"];
            if visible != (card["whole_with_files"] == true)
                || (visible && *diff != case["diff"])
                || (!visible && !diff.is_null())
            {
                mismatches.push(case);
            }
        }
        assert!(mismatches.is_empty(), "{mismatches:?}");
    }

    #[test]
    fn chat_diffs_keep_tabs_in_file_contents_but_never_in_a_path() {
        for kind in ["add", "delete"] {
            let mut payload =
                file_change(json!({"files":[{"path":"/b","change":kind}], "whole":true}));
            payload["input"]["changes"][0] =
                json!({"path":"/b","kind":{"type":kind},"diff":"\ttext\n"});
            let card = diff_card(&payload);
            assert_eq!(card["whole_with_files"], true);
            assert!(
                card["files"][0]["diff"]
                    .as_str()
                    .unwrap()
                    .contains("\ttext\n")
            );
            payload["presentation"]["files"][0]["path"] = json!("a\tb");
            payload["input"]["changes"][0]["path"] = json!("a\tb");
            assert!(diff_card(&payload)["whole_with_files"].is_null());
        }
    }

    #[test]
    fn chat_diffs_fall_back_to_bounded_text_only_when_none_cross() {
        let mut payload =
            file_change(json!({"files":[{"path":"/b","change":"add"}], "whole":true}));
        payload["input"]["changes"][0]["diff"] = json!("x".repeat(25 * 1024));
        let card = diff_card(&payload);
        let old = serde_json::to_value(permission_for_phone(false, "codex", &payload)).unwrap();
        assert_eq!(card["summary"], old["summary"]);
        assert!(card["summary"].as_str().unwrap().len() <= MAX_SUMMARY_BYTES);
        assert!(card["whole"].is_null() && card["whole_with_files"].is_null());
        payload["presentation"]["files"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path":"a", "change":"add"}));
        payload["input"]["changes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path":"a","kind":{"type":"add"},"diff":"new\n"}));
        let mixed = diff_card(&payload);
        assert!(mixed["summary"].is_null());
        assert!(mixed["files"][0]["diff"].is_null());
        assert!(mixed["files"][1]["diff"].is_string());
        assert!(mixed["whole"].is_null() && mixed["whole_with_files"].is_null());
    }

    #[test]
    fn chat_diffs_sign_whole_file_contents_and_keep_their_own_signs() {
        let mut payload =
            file_change(json!({"files":[{"path":"/b","change":"add"}], "whole":true}));
        for (kind, expected) in [
            ("add", "@@ -0,0 +1,3 @@\n+first\n+\n+-second\n"),
            ("delete", "@@ -1,3 +0,0 @@\n-first\n-\n--second\n"),
        ] {
            payload["presentation"]["files"][0]["change"] = json!(kind);
            payload["input"]["changes"][0] =
                json!({"path":"/b", "kind":{"type":kind}, "diff":"first\n\n-second\n"});
            assert_eq!(diff_card(&payload)["files"][0]["diff"], expected);
        }
    }

    #[test]
    fn chat_diffs_accept_codex_path_metadata_and_reject_legacy_proof_even_for_a_small_edit() {
        let mut payload =
            file_change(json!({"files":[{"path":"/b","change":"update"}], "whole":true}));
        payload["input"]["changes"][0] = json!({
            "path":"/b", "pathUri":"file:///b", "kind":{"type":"update", "move_path":null,"movePathUri":null},
            "diff":"@@ -1 +1 @@\n-old\n+new\n"
        });
        let old = serde_json::to_value(permission_for_phone(false, "codex", &payload)).unwrap();
        assert!(old["files"][0]["diff"].is_null());
        assert!(old["summary"].as_str().unwrap().contains("\"changes\""));
        assert_eq!(old["whole"], true);
        let shown = serde_json::from_value(json!({"scope":"once", "files":true})).unwrap();
        assert!(takes_phone_allow(false, "codex", &payload, Some(&shown)));
        assert!(!takes_phone_allow(true, "codex", &payload, Some(&shown)));
        assert_eq!(diff_card(&payload)["whole_with_files"], true);
    }

    #[test]
    fn chat_diffs_follow_paths_even_when_the_bridge_puts_outside_files_first() {
        let mut payload = file_change(json!({
            "files":[
                {"path":"b","change":"update","movedTo":"/c","outsideWorkspace":true},
                {"path":"a","change":"add"}, {"path":"d","change":"delete"}
            ],
            "title":"Apply?", "description":"Repair", "blockedPath":"/c", "wholeWithFiles":true
        }));
        payload["input"] = json!({"command":null,"changes":[
            {"path":"a","kind":{"type":"add"},"diff":"new\n"},
            {"path":"b","kind":{"type":"update","move_path":"/c"},"diff":"@@ -1 +1 @@\n-old\n+새\n"},
            {"path":"d","kind":{"type":"delete"},"diff":"gone\n"}
        ]});
        let card = diff_card(&payload);
        assert_eq!(card["summary"], "Apply?\n\nRepair\n\n/c");
        assert_eq!(card["whole_with_files"], true);
        assert!(card["whole"].is_null());
        assert_eq!(card["files"][0]["diff"], "@@ -1 +1 @@\n-old\n+새\n");
        assert_eq!(card["files"][1]["diff"], "@@ -0,0 +1,1 @@\n+new\n");
        assert_eq!(card["files"][2]["diff"], "@@ -1,1 +0,0 @@\n-gone\n");
        for (pointer, value) in [
            ("/input/changes/1/kind/move_path", json!("/elsewhere")),
            ("/input/changes/1/path", json!("a")),
            ("/input/changes/1/kind/type", json!("unknown")),
            ("/input/changes/2/diff", Value::Null),
            ("/presentation/wholeWithFiles", json!(false)),
            ("/presentation/files/1/path", json!("short…")),
        ] {
            let mut bad = payload.clone();
            *bad.pointer_mut(pointer).unwrap() = value;
            assert!(diff_card(&bad)["whole_with_files"].is_null(), "{pointer}");
        }
    }

    #[test]
    fn chat_diffs_need_every_file_and_only_drawable_text() {
        let payload = file_change(json!({"files":[{"path":"/b","change":"add"}], "whole":true}));
        let card = diff_card(&payload);
        assert_eq!(
            card["files"][0]["diff"],
            "@@ -0,0 +1,1 @@\n++1\n\\ No newline at end of file\n"
        );
        assert!(card["summary"].is_null());
        assert!(card["whole"].is_null());
        assert_eq!(card["whole_with_files"], true);
        for invalid in [
            "+a b ",
            "+a\rb",
            "+a\u{202e}b",
            "+a\u{200b}",
            "+abc\0",
            "GIT binary patch\nliteral 1",
            "Binary files a and b differ",
        ] {
            let mut bad = payload.clone();
            bad["input"]["changes"][0]["diff"] = json!(invalid);
            let shown = diff_card(&bad);
            assert!(shown["whole"].is_null() && shown["whole_with_files"].is_null());
            assert!(shown["files"][0]["diff"].is_null());
            let old = serde_json::to_value(permission_for_phone(false, "codex", &bad)).unwrap();
            assert_eq!(shown["summary"], old["summary"]);
        }
        for field in ["shortened", "binary", "truncated", "more", "scope", "extra"] {
            let mut bad = payload.clone();
            match field {
                "shortened" => bad["presentation"]["files"][0]["shortened"] = json!(true),
                "more" => bad["presentation"]["moreFilesInside"] = json!(1),
                "scope" => bad["presentation"]["allowScope"] = json!("turn"),
                "extra" => bad["input"]["other"] = json!(1),
                _ => bad["input"]["changes"][0][field] = json!(true),
            }
            let shown = diff_card(&bad);
            assert!(
                shown["whole"].is_null() && shown["whole_with_files"].is_null(),
                "{field}"
            );
        }
    }

    #[test]
    fn chat_diffs_share_one_byte_limit_and_require_a_matching_allow() {
        use dure_hub_protocol::agent_chat::MAX_AGENT_CHAT_DIFF_BYTES;
        let mut payload = file_change(json!({"files":[
            {"path":"/b","change":"update","outsideWorkspace":true}, {"path":"a","change":"update"}
        ], "wholeWithFiles":true}));
        payload["input"]["changes"][0]["kind"]["type"] = json!("update");
        let changes = payload["input"]["changes"].as_array_mut().unwrap();
        changes.push(json!({"path":"a","kind":{"type":"update","move_path":null},
            "diff":format!("+한{}", "x".repeat(MAX_AGENT_CHAT_DIFF_BYTES - 6))}));
        assert_eq!(flags(&payload), (false, false));
        let allow = |payload: &Value, files, diffs| {
            let shown =
                serde_json::from_value(json!({"scope":"once", "files":files, "diffs":diffs}))
                    .unwrap();
            takes_phone_allow(true, "codex", payload, Some(&shown))
        };
        let card = diff_card(&payload);
        assert_eq!(card["whole_with_files"], true);
        assert!(!allow(&payload, true, false));
        assert!(!allow(&payload, false, true));
        assert!(allow(&payload, true, true));
        payload["input"]["changes"][0]["diff"] = json!("+12");
        assert!(diff_card(&payload)["whole_with_files"].is_null());
        assert!(!allow(&payload, true, true));
    }

    fn flags(payload: &Value) -> (bool, bool) {
        match permission_for_phone(false, "codex", payload) {
            AgentChatPendingKind::Permission {
                whole,
                whole_with_files,
                ..
            } => (whole, whole_with_files),
            other => panic!("{other:?}"),
        }
    }

    /// Which phones may allow a change: any, only one that shows the files, or
    /// none. A phone that predates the files says nothing of them.
    #[test]
    fn a_change_outside_the_workspace_is_allowed_only_by_a_phone_that_showed_its_files() {
        let inside = json!({ "path": "a", "change": "add" });
        let outside = json!({ "path": "/b", "change": "add", "outsideWorkspace": true });
        let shortened = json!({ "path": "/b", "outsideWorkspace": true, "shortened": true });
        let (any, with_files, none) = ((true, false), (false, true), (false, false));
        for (says, expected) in [
            (json!({ "files": [inside], "whole": true }), any),
            (
                json!({ "files": [outside, inside], "wholeWithFiles": true }),
                with_files,
            ),
            (
                json!({ "files": [outside], "moreFilesInside": 2, "wholeWithFiles": true, "allowScope": "once" }),
                with_files,
            ),
            // An Allow that holds longer lets more through than the list says.
            (
                json!({ "files": [outside], "wholeWithFiles": true, "allowScope": "turn" }),
                none,
            ),
            (json!({ "files": [outside] }), none),
            (
                json!({ "files": [outside], "moreFilesOutside": 1, "wholeWithFiles": true }),
                none,
            ),
            (
                json!({ "files": [shortened], "wholeWithFiles": true }),
                none,
            ),
            // Never `whole` with a file outside, whatever its bridge says.
            (
                json!({ "files": [outside], "whole": true, "wholeWithFiles": true }),
                with_files,
            ),
            (json!({ "files": [outside], "whole": true }), none),
            // Asked before this computer listed the files.
            (json!({ "whole": true }), none),
        ] {
            let payload = file_change(says);
            assert_eq!(flags(&payload), expected, "{payload}");
            let allowed = |scope: &str, files: bool| {
                let shown = AllowShown {
                    scope: scope.to_string(),
                    partial: false,
                    rule: None,
                    files,
                    diffs: false,
                };
                takes_phone_allow(false, "codex", &payload, Some(&shown))
            };
            assert_eq!(
                (allowed(ALLOW_ONCE, false), allowed(ALLOW_ONCE, true)),
                (expected.0, expected.0 || expected.1),
                "{payload}"
            );
            assert!(!allowed("turn", true), "{payload}");
            assert!(
                !takes_phone_allow(false, "codex", &payload, None),
                "{payload}"
            );
        }
    }

    #[test]
    fn a_request_that_does_not_say_everything_is_not_whole_with_its_files() {
        let outside = json!({ "path": "/b", "change": "add", "outsideWorkspace": true });
        let mut payload = file_change(json!({ "files": [outside], "wholeWithFiles": true }));
        assert_eq!(flags(&payload), (false, true));
        for diff in ["x".repeat(3000), "\u{202e}".to_string()] {
            payload["input"]["changes"][0]["diff"] = json!(diff);
            assert_eq!(flags(&payload), (false, false));
        }
    }

    #[test]
    fn a_phone_gets_the_files_a_request_changes() {
        let outside = json!({ "path": "/b", "change": "add", "outsideWorkspace": true });
        let payload = file_change(
            json!({ "files": [outside], "moreFilesInside": 2, "wholeWithFiles": true }),
        );
        let sent = serde_json::to_value(permission_for_phone(false, "codex", &payload)).unwrap();
        assert_eq!(
            sent["files"],
            json!([{ "path": "/b", "change": "add", "outside_workspace": true }])
        );
        assert_eq!(sent["more_files"], 2);
        assert_eq!(sent["whole_with_files"], true);
        assert_eq!(sent.get("whole"), None);
    }
}
