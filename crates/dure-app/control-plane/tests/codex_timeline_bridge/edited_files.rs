include!("../../../provider-runtime/src/codex_timeline_bridge/edited_files.rs");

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
