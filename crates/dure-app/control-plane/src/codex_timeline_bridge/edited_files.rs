//! The files an edit changes, as the card that asks for it names them
//! (#2569). Codex's question carries neither a path nor a reason; the edit it
//! is about, which Codex reports just before it, has the paths.

use std::ffi::OsString;
use std::io::ErrorKind;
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
/// `files`, those outside `workspace` first, and how many more there are of
/// each. A file whose place cannot be told counts as outside.
pub(super) fn files_presentation(files: &[EditedFile], workspace: &Path) -> Value {
    let real_workspace = dunce::canonicalize(workspace).ok();
    let is_outside = |place: &Option<Place>| match (place, &real_workspace) {
        (Some(place), Some(workspace)) => !place.path.starts_with(workspace),
        _ => true,
    };
    let (mut outside, mut inside) = (Vec::new(), Vec::new());
    let mut unnamed = 0;
    for file in files {
        let Some((path, change)) = file else {
            unnamed += 1;
            continue;
        };
        let (name, moved_to) = match change {
            FileChange::Add => ("add", None),
            FileChange::Update { moved_to } => ("update", moved_to.as_deref()),
            FileChange::Delete => ("delete", None),
        };
        // Deleting a link deletes the link; any other change goes through it.
        let place = real_place(&workspace.join(path), *change != FileChange::Delete);
        let new_place = moved_to.map(|path| real_place(&workspace.join(path), true));
        let leaves = is_outside(&place) || new_place.as_ref().is_some_and(is_outside);
        let mut shown = serde_json::Map::from_iter([("change".to_owned(), json!(name))]);
        let mut shortened = false;
        let mut show = |field: &str, path: &str| {
            let (text, cut) = shown_path(path);
            shortened |= cut;
            shown.insert(field.into(), json!(text));
        };
        show("path", path);
        if let Some(moved_to) = moved_to {
            show("movedTo", moved_to);
        }
        // Where a link leads: the path alone does not say it.
        for (field, place) in [
            ("target", place.as_ref()),
            ("movedToTarget", new_place.as_ref().and_then(Option::as_ref)),
        ] {
            if let Some(place) = place.filter(|place| leaves && place.through_link) {
                show(field, &place.path.to_string_lossy());
            }
        }
        if shortened {
            shown.insert("shortened".into(), json!(true));
        }
        if leaves {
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

/// Whether `presentation` places every file in the workspace.
pub(super) fn stays_inside(presentation: &Value) -> bool {
    presentation.get("moreFilesOutside").is_none()
        && presentation
            .get("files")
            .and_then(Value::as_array)
            .is_some_and(|files| {
                !files.is_empty()
                    && files
                        .iter()
                        .all(|file| file.get("outsideWorkspace").is_none())
            })
}

/// Whether `presentation` names every file outside the workspace, whole.
pub(super) fn names_all_outside(presentation: &Value) -> bool {
    presentation.get("moreFilesOutside").is_none()
        && presentation
            .get("files")
            .and_then(Value::as_array)
            .is_some_and(|files| {
                !files.is_empty()
                    && files.iter().all(|file| {
                        file.get("outsideWorkspace").is_none() || file.get("shortened").is_none()
                    })
            })
}

/// Where a path really is.
struct Place {
    path: PathBuf,
    through_link: bool,
}

/// Where `path` really is: each link on the way is followed as the system
/// follows it, also one whose target is not there yet, and, with
/// `follow_last`, the path itself. `None` when that cannot be told.
fn real_place(path: &Path, follow_last: bool) -> Option<Place> {
    let mut real = PathBuf::new();
    let mut links = 0;
    // What is left to walk, the next part last.
    let mut left: Vec<OsString> = Vec::new();
    let walk = |left: &mut Vec<OsString>, path: &Path| {
        left.extend(
            path.components()
                .rev()
                .map(|part| part.as_os_str().to_owned()),
        );
    };
    walk(&mut left, path);
    while let Some(part) = left.pop() {
        match Path::new(&part).components().next()? {
            Component::CurDir => continue,
            Component::ParentDir => {
                real.pop();
                continue;
            }
            Component::Prefix(_) | Component::RootDir => {
                real.push(&part);
                continue;
            }
            Component::Normal(_) => {}
        }
        let next = real.join(&part);
        match next.symlink_metadata() {
            Ok(found) if found.is_symlink() && (follow_last || !left.is_empty()) => {
                links += 1;
                if links > MAX_LINKS {
                    return None;
                }
                // An absolute target starts over from the root.
                walk(&mut left, &next.read_link().ok()?);
            }
            Ok(_) => real = next,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                // From here on nothing is there, so nothing leads elsewhere.
                // The folder that is there has one spelling, whatever case
                // the path has.
                let mut place = dunce::canonicalize(&real).ok()?;
                place.push(&part);
                while let Some(part) = left.pop() {
                    match Path::new(&part).components().next()? {
                        Component::CurDir => {}
                        Component::Normal(name) => place.push(name),
                        _ => return None,
                    }
                }
                return Some(Place {
                    path: place,
                    through_link: links > 0,
                });
            }
            Err(_) => return None,
        }
    }
    let place = if follow_last {
        dunce::canonicalize(&real).ok()?
    } else {
        dunce::canonicalize(real.parent()?)
            .ok()?
            .join(real.file_name()?)
    };
    Some(Place {
        path: place,
        through_link: links > 0,
    })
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

    fn presented(changes: Value, workspace: &Path) -> Value {
        files_presentation(&edited_files(&changes), workspace)
    }

    fn added(path: impl AsRef<Path>) -> Value {
        json!({ "path": path.as_ref(), "kind": { "type": "add" }, "diff": "+1" })
    }

    fn moved(path: impl AsRef<Path>, to: impl AsRef<Path>) -> Value {
        json!({
            "path": path.as_ref(),
            "kind": { "type": "update", "move_path": to.as_ref() },
            "diff": "",
        })
    }

    /// A workspace and a folder beside it whose name starts the same.
    fn folders() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let real = dunce::canonicalize(root.path()).unwrap();
        let (workspace, outside) = (real.join("workspace"), real.join("workspace-notes"));
        for folder in [&workspace, &outside] {
            std::fs::create_dir(folder).unwrap();
        }
        (root, workspace, outside)
    }

    #[test]
    fn names_what_happens_to_each_file_and_lists_those_outside_first() {
        let (_root, workspace, outside) = folders();
        let shown = presented(
            json!([
                added(workspace.join("new/a.txt")),
                { "path": workspace.join("b.txt"), "kind": { "type": "update", "move_path": null }, "diff": "" },
                { "path": outside.join("c.txt"), "kind": { "type": "delete" }, "diff": "" },
                moved(workspace.join("d.txt"), outside.join("d.txt")),
            ]),
            &workspace,
        );
        assert_eq!(
            shown,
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
        assert!(!stays_inside(&shown) && names_all_outside(&shown));
    }

    #[cfg(unix)]
    #[test]
    fn follows_links_out_of_the_workspace_and_says_where_they_lead() {
        use std::os::unix::fs::symlink;
        let (_root, workspace, outside) = folders();
        std::fs::create_dir_all(workspace.join("deep/er")).unwrap();
        std::fs::create_dir(outside.join("dir")).unwrap();
        for (target, link) in [
            (outside.to_str().unwrap(), "link"),
            ("../workspace-notes/not-there-yet", "dangling"),
            ("round", "round"),
            // What `..` leaves depends on where the link before it led.
            (outside.join("dir").to_str().unwrap(), "to-dir"),
            ("to-dir/../new.txt", "beside-dir"),
            ("../../../workspace-notes/b.txt", "deep/er/up"),
            ("deep/er", "down"),
            ("to-dir/not-there/../../x.txt", "unknown"),
        ] {
            symlink(target, workspace.join(link)).unwrap();
        }
        for (path, target) in [
            ("link/a.txt", Some(outside.join("a.txt"))),
            ("dangling", Some(outside.join("not-there-yet"))),
            ("beside-dir", Some(outside.join("new.txt"))),
            ("down/up", Some(outside.join("b.txt"))),
            ("round", None),
            ("unknown", None),
        ] {
            let path = workspace.join(path);
            let mut file = json!({ "path": path, "change": "add", "outsideWorkspace": true });
            if let Some(target) = target {
                file["target"] = json!(target);
            }
            assert_eq!(
                presented(json!([added(&path)]), &workspace),
                json!({ "files": [file] })
            );
        }
        // A link outside, and a move through a link, say it too.
        symlink(outside.join("dir"), outside.join("other")).unwrap();
        let shown = presented(
            json!([
                added(outside.join("other/a.txt")),
                moved(workspace.join("in.txt"), workspace.join("link/moved.txt")),
            ]),
            &workspace,
        );
        assert_eq!(
            shown["files"][0]["target"],
            json!(outside.join("dir/a.txt"))
        );
        assert_eq!(shown["files"][1].get("target"), None);
        assert_eq!(
            shown["files"][1]["movedToTarget"],
            json!(outside.join("moved.txt"))
        );
        // Deleting the link leaves what it leads to.
        let link = workspace.join("link");
        assert_eq!(
            presented(
                json!([{ "path": link, "kind": { "type": "delete" }, "diff": "" }]),
                &workspace
            ),
            json!({ "files": [{ "path": link, "change": "delete" }] })
        );
        // The workspace itself may be named through a link, and so may a file
        // that stays in it.
        let named = outside.join("named");
        symlink(&workspace, &named).unwrap();
        let shown = presented(json!([added(named.join("down/a.txt"))]), &named);
        assert_eq!(
            shown,
            json!({ "files": [{ "path": named.join("down/a.txt"), "change": "add" }] })
        );
        assert!(stays_inside(&shown));
    }

    #[test]
    fn a_file_whose_place_cannot_be_told_is_outside() {
        let gone = tempfile::tempdir().unwrap().path().to_path_buf();
        assert_eq!(
            presented(json!([added(gone.join("a.txt"))]), &gone)["files"][0]["outsideWorkspace"],
            true
        );
        let (_root, workspace, _outside) = folders();
        assert_eq!(
            presented(json!([added("../a.txt")]), &workspace)["files"][0]["outsideWorkspace"],
            true
        );
        // A file is no folder, so nobody can say where this would be. Windows
        // calls it a file that isn't there yet, in the workspace.
        std::fs::write(workspace.join("file"), "").unwrap();
        assert_eq!(
            presented(json!([added(workspace.join("file/a.txt"))]), &workspace)["files"][0]["outsideWorkspace"]
                == true,
            cfg!(unix)
        );
        // One that Codex does not name is counted, and as outside.
        let shown = presented(json!([{ "diff": "" }, { "path": "" }]), &workspace);
        assert_eq!(shown, json!({ "files": [], "moreFilesOutside": 2 }));
        assert!(!stays_inside(&shown) && !names_all_outside(&shown));
        let none = presented(json!([]), &workspace);
        assert!(!stays_inside(&none) && !names_all_outside(&none));
    }

    #[test]
    fn counts_what_it_does_not_list() {
        let (_root, workspace, _outside) = folders();
        let files = |inside: usize, outside: usize| {
            let names = (0..inside).map(|name| workspace.join(name.to_string()));
            let others = (0..outside).map(|name| Path::new("/elsewhere").join(name.to_string()));
            presented(names.chain(others).map(added).collect(), &workspace)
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
