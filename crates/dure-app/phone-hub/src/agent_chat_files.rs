//! The files a chat agent's request changes, as a phone's card lists them
//! (#2569). The bridge that read the request placed them, with links followed,
//! and made their paths readable (`codex_timeline_bridge::edited_files` in the
//! control plane); this module takes over what it says.

use super::agent_chat::text_field;
use dure_hub_protocol::agent_chat::{AgentChatFile, AgentChatFileChange, MAX_AGENT_CHAT_FILES};
use serde_json::Value;

/// The files of one request.
pub(super) struct RequestFiles {
    /// Those outside the workspace first.
    pub listed: Vec<AgentChatFile>,
    /// How many more there are.
    pub more: u32,
    pub outside: Outside,
}

/// What the list says of the files outside the workspace. One that nobody
/// could place counts as outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outside {
    /// There are none.
    None,
    /// Each of them is listed, under its whole path.
    Listed,
    /// Not all of them are listed, or not under their whole path.
    Unlisted,
}

/// The files a request changes, or `None` for one that changes none. A change
/// may wait without a list: one asked for before this computer made any, or
/// whose files could not be placed in time.
pub(super) fn request_files(payload: &Value) -> Option<RequestFiles> {
    let presentation = payload.get("presentation")?;
    let files = match presentation.get("files").and_then(Value::as_array) {
        Some(files) => files.as_slice(),
        None if changes_files(payload) => &[],
        None => return None,
    };
    let flag = |file: &Value, name: &str| file.get(name) == Some(&Value::Bool(true));
    let count = |field: &str| presentation.get(field).and_then(Value::as_u64).unwrap_or(0);
    let mut more = count("moreFilesInside");
    let mut unlisted_outside = count("moreFilesOutside");
    let mut whole_paths = true;
    let mut listed = Vec::new();
    for file in files {
        let outside = flag(file, "outsideWorkspace");
        match file_for_phone(file, outside) {
            Some(shown) if listed.len() < MAX_AGENT_CHAT_FILES => {
                whole_paths &= !(outside && flag(file, "shortened"));
                listed.push(shown);
            }
            Some(_) if !outside => more += 1,
            _ => unlisted_outside += 1,
        }
    }
    if listed.is_empty() && more + unlisted_outside == 0 {
        unlisted_outside = payload
            .pointer("/input/changes")
            .and_then(Value::as_array)
            .map_or(0, |changes| changes.len() as u64);
    }
    let outside = if listed.is_empty() || unlisted_outside > 0 || !whole_paths {
        Outside::Unlisted
    } else if listed.iter().any(|file| file.outside_workspace) {
        Outside::Listed
    } else {
        Outside::None
    };
    Some(RequestFiles {
        listed,
        more: u32::try_from(more.saturating_add(unlisted_outside)).unwrap_or(u32::MAX),
        outside,
    })
}

fn changes_files(payload: &Value) -> bool {
    payload
        .pointer("/providerRequest/method")
        .and_then(Value::as_str)
        == Some("item/fileChange/requestApproval")
}

fn file_for_phone(file: &Value, outside_workspace: bool) -> Option<AgentChatFile> {
    let text = |field: &str| text_field(file.get(field));
    Some(AgentChatFile {
        path: text("path")?,
        change: match file.get("change").and_then(Value::as_str) {
            Some("add") => AgentChatFileChange::Add,
            Some("delete") => AgentChatFileChange::Delete,
            _ => AgentChatFileChange::Update,
        },
        // Where the file really ends up says more than the link to it.
        moved_to: text("movedToTarget").or_else(|| text("movedTo")),
        target: text("target"),
        outside_workspace,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(presentation: Value) -> (usize, u32, Outside) {
        let files = request_files(&json!({ "presentation": presentation })).unwrap();
        (files.listed.len(), files.more, files.outside)
    }

    #[test]
    fn says_whether_every_file_outside_is_listed_whole() {
        let inside = json!({ "path": "a", "change": "add" });
        let outside = json!({ "path": "/b", "change": "add", "outsideWorkspace": true });
        let shortened = |file: &Value| {
            let mut file = file.clone();
            file["shortened"] = json!(true);
            file
        };
        for (presentation, expected) in [
            (json!({ "files": [inside] }), (1, 0, Outside::None)),
            (
                json!({ "files": [shortened(&inside)], "moreFilesInside": 3 }),
                (1, 3, Outside::None),
            ),
            (
                json!({ "files": [outside, inside], "moreFilesInside": 3 }),
                (2, 3, Outside::Listed),
            ),
            (
                json!({ "files": [outside], "moreFilesOutside": 1, "moreFilesInside": 1 }),
                (1, 2, Outside::Unlisted),
            ),
            (
                json!({ "files": [shortened(&outside)] }),
                (1, 0, Outside::Unlisted),
            ),
            // One that cannot be read is one nobody could place.
            (
                json!({ "files": [inside, { "change": "add" }] }),
                (1, 1, Outside::Unlisted),
            ),
        ] {
            assert_eq!(read(presentation.clone()), expected, "{presentation}");
        }
    }

    #[test]
    fn a_change_without_a_list_says_how_many_files_nobody_placed() {
        let change = |says: Value| {
            json!({
                "presentation": says,
                "input": { "changes": [{ "path": "/a" }, { "path": "b" }] },
                "providerRequest": { "method": "item/fileChange/requestApproval" },
            })
        };
        for says in [json!({ "whole": true }), json!({ "files": [] })] {
            let files = request_files(&change(says)).unwrap();
            assert_eq!(
                (files.listed.len(), files.more, files.outside),
                (0, 2, Outside::Unlisted)
            );
        }
        let mut command = change(json!({ "whole": true }));
        command["providerRequest"]["method"] = json!("item/commandExecution/requestApproval");
        assert!(request_files(&command).is_none());
    }

    #[test]
    fn a_list_longer_than_a_card_takes_is_not_whole_when_it_cuts_a_file_outside() {
        let file = |outside| json!({ "path": "a", "outsideWorkspace": outside });
        let mut files = vec![file(true); 20];
        files.push(file(false));
        assert_eq!(read(json!({ "files": files })), (20, 1, Outside::Listed));
        files.push(file(true));
        assert_eq!(read(json!({ "files": files })), (20, 2, Outside::Unlisted));
    }

    #[test]
    fn says_where_a_file_really_is_and_really_goes() {
        let files = request_files(&json!({ "presentation": { "files": [{
            "path": "link/a", "change": "update", "target": "/b/a",
            "movedTo": "out/a", "movedToTarget": "/c/a", "outsideWorkspace": true,
        }, { "path": "d", "change": "update", "movedTo": "e" }] }}))
        .unwrap();
        assert_eq!(
            files.listed,
            [
                AgentChatFile {
                    path: "link/a".into(),
                    change: AgentChatFileChange::Update,
                    moved_to: Some("/c/a".into()),
                    target: Some("/b/a".into()),
                    outside_workspace: true,
                },
                AgentChatFile {
                    path: "d".into(),
                    change: AgentChatFileChange::Update,
                    moved_to: Some("e".into()),
                    target: None,
                    outside_workspace: false,
                },
            ]
        );
    }
}
