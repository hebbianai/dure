//! The files an edit changes, as the card that asks for it names them
//! (#2569). Codex's question carries neither a path nor a reason; the edit it
//! is about, which Codex reports just before it, has the paths.

use std::path::{Component, Path, PathBuf};

use dure_provider_hooks::native_approval::draws_as_nothing;
use serde_json::{Value, json};

/// The most files a card lists. Those outside the workspace come first.
const MAX_LISTED_FILES: usize = 20;
/// The longest path a card shows whole, in bytes of its text.
const MAX_PATH_BYTES: usize = 1024;
/// As many links as a system follows before it gives up.
const MAX_LINKS: usize = 40;

/// What an edit does to one file. `None` for an entry without a path.
pub(super) type EditedFile = Option<(String, FileChange)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FileChange {
    Add,
    Update { moved_to: Option<String> },
    Delete,
}

/// The files of a `fileChange` item's `changes`, without what changes in them.
pub(super) fn edited_files(changes: &Value) -> Vec<EditedFile> {
    changes
        .as_array()
        .into_iter()
        .flatten()
        .map(|change| {
            let path = change.get("path").and_then(Value::as_str)?;
            let change = match change.pointer("/kind/type").and_then(Value::as_str) {
                Some("add") => FileChange::Add,
                Some("delete") => FileChange::Delete,
                _ => FileChange::Update {
                    moved_to: change
                        .pointer("/kind/move_path")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                },
            };
            (!path.is_empty()).then(|| (path.to_owned(), change))
        })
        .collect()
}

/// What a card says of an edit's files, as fields of its `presentation`:
/// `files`, those outside `folders` first, and how many more there are of
/// each. `folders` are the workspace and what else the turn may write to. A
/// file whose place cannot be told counts as outside.
pub(super) fn files_presentation(files: &[EditedFile], folders: &[PathBuf]) -> Value {
    let workspace = folders.first().map_or(Path::new("/"), PathBuf::as_path);
    let real_folders: Vec<_> = folders
        .iter()
        .filter_map(|folder| folder.canonicalize().ok())
        .collect();
    let is_inside = |place: &Path| real_folders.iter().any(|folder| place.starts_with(folder));
    let (mut outside, mut inside) = (Vec::new(), Vec::new());
    let mut unnamed = 0;
    for file in files {
        let Some((path, change)) = file else {
            unnamed += 1;
            continue;
        };
        let mut shown = serde_json::Map::new();
        let mut shortened = false;
        let mut show = |field: &str, path: &str| {
            let (text, cut) = shown_path(path);
            shortened |= cut;
            shown.insert(field.into(), json!(text));
        };
        show("path", path);
        let (name, moved_to) = match change {
            FileChange::Add => ("add", None),
            FileChange::Update { moved_to } => ("update", moved_to.as_deref()),
            FileChange::Delete => ("delete", None),
        };
        // Deleting a link deletes the link; any other change goes through it.
        let place = real_place(&workspace.join(path), *change != FileChange::Delete);
        let mut is_outside = !place.as_deref().is_some_and(is_inside);
        // A link that leads out of the workspace: the path alone looks inside.
        if is_outside
            && let Some(place) = &place
            && folders
                .iter()
                .any(|folder| Path::new(path).starts_with(folder))
        {
            show("target", &place.to_string_lossy());
        }
        if let Some(moved_to) = moved_to {
            show("movedTo", moved_to);
            is_outside |= !real_place(&workspace.join(moved_to), true)
                .as_deref()
                .is_some_and(is_inside);
        }
        shown.insert("change".into(), json!(name));
        if shortened {
            shown.insert("shortened".into(), json!(true));
        }
        if is_outside {
            shown.insert("outsideWorkspace".into(), json!(true));
            outside.push(Value::Object(shown));
        } else {
            inside.push(Value::Object(shown));
        }
    }
    let more_outside = unnamed + outside.len().saturating_sub(MAX_LISTED_FILES);
    outside.truncate(MAX_LISTED_FILES);
    let room = MAX_LISTED_FILES - outside.len();
    let more_inside = inside.len().saturating_sub(room);
    inside.truncate(room);
    outside.append(&mut inside);
    let mut presentation = json!({ "files": outside });
    for (field, count) in [
        ("moreFilesOutside", more_outside),
        ("moreFilesInside", more_inside),
    ] {
        if count > 0 {
            presentation[field] = json!(count);
        }
    }
    presentation
}

/// Where `path` really is: the links on the way to it are followed, also one
/// whose target is not there yet, and, with `follow_last`, the path itself.
/// `None` when that cannot be told.
fn real_place(path: &Path, follow_last: bool) -> Option<PathBuf> {
    let mut existing = without_dots(path);
    let mut missing = Vec::new();
    if !follow_last {
        missing.push(existing.file_name()?.to_owned());
        existing.pop();
    }
    let mut links = 0;
    loop {
        if let Ok(real) = existing.canonicalize() {
            return Some(
                missing
                    .iter()
                    .rev()
                    .fold(real, |place, name| place.join(name)),
            );
        }
        if let Ok(target) = existing.read_link() {
            links += 1;
            if links > MAX_LINKS {
                return None;
            }
            existing = without_dots(&existing.parent()?.join(target));
            continue;
        }
        missing.push(existing.file_name()?.to_owned());
        existing.pop();
    }
}

/// `path` without `.` and `..`, read as Codex reads a patch's paths.
fn without_dots(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                plain.pop();
            }
            part => plain.push(part),
        }
    }
    plain
}

/// `path` as a card shows it, and whether it had to be shortened. A character
/// that nobody sees, or that reorders the text around it, is written as its
/// code, so a name cannot pass for another one.
fn shown_path(path: &str) -> (String, bool) {
    let mut text = String::new();
    let mut characters = path.chars().peekable();
    while let Some(character) = characters.next() {
        let unseen = match character {
            ' ' => characters.peek().is_none_or(|next| *next == '/'),
            other => other.is_control() || other.is_whitespace() || draws_as_nothing(other),
        };
        if unseen {
            text.extend(character.escape_unicode());
        } else {
            text.push(character);
        }
    }
    if text.len() <= MAX_PATH_BYTES {
        return (text, false);
    }
    // The start says where it is, and the end which file.
    let half = (MAX_PATH_BYTES - '…'.len_utf8()) / 2;
    let mut start = half;
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = text.len() - half;
    while !text.is_char_boundary(end) {
        end += 1;
    }
    (format!("{}…{}", &text[..start], &text[end..]), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presented(changes: Value, folders: &[PathBuf]) -> Value {
        files_presentation(&edited_files(&changes), folders)
    }

    fn added(path: impl AsRef<Path>) -> Value {
        json!({ "path": path.as_ref(), "kind": { "type": "add" }, "diff": "+1" })
    }

    #[test]
    fn names_what_happens_to_each_file_and_lists_those_outside_first() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let (workspace, outside) = (root.join("workspace"), root.join("workspace-notes"));
        for folder in [&workspace, &outside] {
            std::fs::create_dir(folder).unwrap();
        }
        assert_eq!(
            presented(
                json!([
                    added(workspace.join("new/a.txt")),
                    { "path": workspace.join("b.txt"), "kind": { "type": "update", "move_path": null }, "diff": "" },
                    { "path": outside.join("c.txt"), "kind": { "type": "delete" }, "diff": "" },
                    { "path": workspace.join("d.txt"), "kind": { "type": "update", "move_path": outside.join("d.txt") }, "diff": "" },
                ]),
                std::slice::from_ref(&workspace)
            ),
            json!({ "files": [
                { "path": outside.join("c.txt"), "change": "delete", "outsideWorkspace": true },
                {
                    "path": workspace.join("d.txt"), "change": "update",
                    "movedTo": outside.join("d.txt"), "outsideWorkspace": true,
                },
                { "path": workspace.join("new/a.txt"), "change": "add" },
                { "path": workspace.join("b.txt"), "change": "update" },
            ]})
        );
        // A folder that the turn may write to besides the workspace.
        assert_eq!(
            presented(
                json!([added(outside.join("e.txt"))]),
                &[workspace, outside.clone()]
            ),
            json!({ "files": [{ "path": outside.join("e.txt"), "change": "add" }] })
        );
    }

    #[cfg(unix)]
    #[test]
    fn follows_links_out_of_the_workspace() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let (workspace, outside) = (root.join("workspace"), root.join("outside"));
        for folder in [&workspace, &outside] {
            std::fs::create_dir(folder).unwrap();
        }
        symlink(&outside, workspace.join("link")).unwrap();
        symlink("../outside/not-there-yet", workspace.join("dangling")).unwrap();
        symlink("round", workspace.join("round")).unwrap();
        for (path, target) in [
            ("link/a.txt", Some(outside.join("a.txt"))),
            ("dangling", Some(outside.join("not-there-yet"))),
            ("round", None),
        ] {
            let path = workspace.join(path);
            let mut file = json!({ "path": path, "change": "add", "outsideWorkspace": true });
            if let Some(target) = target {
                file["target"] = json!(target);
            }
            assert_eq!(
                presented(json!([added(&path)]), std::slice::from_ref(&workspace)),
                json!({ "files": [file] })
            );
        }
        // Deleting the link leaves what it leads to.
        let link = workspace.join("link");
        assert_eq!(
            presented(
                json!([{ "path": link, "kind": { "type": "delete" }, "diff": "" }]),
                std::slice::from_ref(&workspace)
            ),
            json!({ "files": [{ "path": link, "change": "delete" }] })
        );
        // The workspace itself may be named through a link.
        let named = root.join("named");
        symlink(&workspace, &named).unwrap();
        assert_eq!(
            presented(
                json!([added(named.join("a.txt"))]),
                std::slice::from_ref(&named)
            ),
            json!({ "files": [{ "path": named.join("a.txt"), "change": "add" }] })
        );
    }

    #[test]
    fn a_file_whose_place_cannot_be_told_is_outside() {
        let gone = tempfile::tempdir().unwrap().path().to_path_buf();
        assert_eq!(
            presented(
                json!([added(gone.join("a.txt"))]),
                std::slice::from_ref(&gone)
            )["files"][0]["outsideWorkspace"],
            true
        );
        let workspace = tempfile::tempdir().unwrap();
        let workspace = [workspace.path().to_path_buf()];
        assert_eq!(
            presented(json!([added("../a.txt")]), &workspace)["files"][0]["outsideWorkspace"],
            true
        );
        // One that Codex does not name is counted, and as outside.
        assert_eq!(
            presented(json!([{ "diff": "" }, { "path": "" }]), &workspace),
            json!({ "files": [], "moreFilesOutside": 2 })
        );
    }

    #[test]
    fn counts_what_it_does_not_list() {
        let workspace = tempfile::tempdir().unwrap();
        let workspace = workspace.path().canonicalize().unwrap();
        let files = |inside: usize, outside: usize| {
            let names = (0..inside).map(|name| workspace.join(name.to_string()));
            let others = (0..outside).map(|name| Path::new("/elsewhere").join(name.to_string()));
            presented(
                names.chain(others).map(added).collect(),
                std::slice::from_ref(&workspace),
            )
        };
        let shown = files(30, 5);
        assert_eq!(shown["files"].as_array().unwrap().len(), MAX_LISTED_FILES);
        assert_eq!(shown["files"][4]["outsideWorkspace"], true);
        assert_eq!(shown["files"][5].get("outsideWorkspace"), None);
        assert_eq!(shown["moreFilesInside"], 15);
        assert_eq!(shown.get("moreFilesOutside"), None);
        let shown = files(3, 22);
        assert_eq!(
            (&shown["moreFilesOutside"], &shown["moreFilesInside"]),
            (&json!(2), &json!(3))
        );
    }

    #[test]
    fn writes_out_what_nobody_would_see_in_a_path() {
        for (path, shown) in [
            ("/a/자료 1/é.txt", "/a/자료 1/é.txt"),
            ("/a/b\nc", "/a/b\\u{a}c"),
            ("/a/\u{202e}txt.sh", "/a/\\u{202e}txt.sh"),
            ("/a/b\u{200b}/c \u{a0}", "/a/b\\u{200b}/c \\u{a0}"),
            ("/a /b ", "/a\\u{20}/b\\u{20}"),
        ] {
            assert_eq!(shown_path(path), (shown.to_owned(), false));
        }
        let (shown, shortened) = shown_path(&format!("/start/{}/end.txt", "é".repeat(1000)));
        assert!(shortened && shown.len() <= MAX_PATH_BYTES);
        assert!(
            shown.starts_with("/start/é") && shown.contains('…') && shown.ends_with("é/end.txt")
        );
    }
}
