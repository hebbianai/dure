#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

use serde_json::json;
#[cfg(unix)]
use tempfile::tempdir;

use crate::catalog::*;
#[cfg(unix)]
use crate::owner_write_access::{SystemAccounts, account_fixture::Accounts};
use dure_private_files::Entry;
use dure_provider_profile::shared_project::{SHARED_ROOT, SharedProject};
use std::fs;
use std::path::{Path, PathBuf};

/// Where the temporary folder is one that others can read, a private one.
#[cfg(windows)]
fn tempdir() -> std::io::Result<tempfile::TempDir> {
    Ok(crate::fixture_files::private_root())
}

fn owner_file(path: &Path, source: &[u8]) {
    #[cfg(windows)]
    crate::private_record::write_bytes(path, source).unwrap();
    #[cfg(unix)]
    {
        fs::write(path, source).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
}

fn repository(root: &Path, id: &str) -> PathBuf {
    let path = root.join(id);
    fs::create_dir(&path).unwrap();
    fs::create_dir(path.join(".git")).unwrap();
    dunce::canonicalize(&path).unwrap()
}

fn catalog(projects: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "schemaVersion": 1,
        "kind": "dure.backend_projects",
        "projects": projects,
    }))
    .unwrap()
}

#[cfg(windows)]
#[test]
fn a_folder_others_may_change_is_trusted_only_where_nobody_else_can_sign_in() {
    struct Others(bool);
    impl crate::owner_write_access::AccountDirectory for Others {
        fn another_can_sign_in(&self) -> bool {
            self.0
        }
    }
    let root = tempdir().unwrap();
    let path = root.path().join("project");
    dure_private_files::create_private_directory(&path).unwrap();
    assert!(only_the_user_writes(&path, &Others(true)));
    // Everyone, by the number that is the same in every language.
    let granted = std::process::Command::new("icacls")
        .arg(&path)
        .args(["/grant", "*S-1-1-0:(OI)(CI)M"])
        .output()
        .unwrap();
    assert!(granted.status.success());
    assert!(only_the_user_writes(&path, &Others(false)));
    assert!(!only_the_user_writes(&path, &Others(true)));
}

/// Another program may let its accounts read Dure's folder. The records in it
/// keep lists of their own, so they are still read and written.
#[cfg(windows)]
#[test]
fn a_record_is_taken_from_a_folder_others_may_read_and_not_change() {
    use crate::private_record::{read, write_bytes};
    let root = tempdir().unwrap();
    let home = root.path().join("home");
    dure_private_files::create_private_directory(&home).unwrap();
    let record = home.join("record");
    write_bytes(&record, b"first").unwrap();
    let grant = |right: &str| {
        let everyone = format!("*S-1-1-0:(OI)(CI)({right})");
        let icacls = std::process::Command::new("icacls")
            .arg(&home)
            .args(["/grant", &everyone])
            .output()
            .unwrap();
        assert!(icacls.status.success());
    };
    grant("RX");
    assert!(dure_private_files::assert_owner_directory(&home).is_err());
    assert_eq!(read(&record).unwrap().unwrap(), b"first");
    write_bytes(&record, b"second").unwrap();
    assert_eq!(read(&record).unwrap().unwrap(), b"second");
    assert!(Entry::at(&record).unwrap().owner_only());
    // One that took the folder's list over is refused.
    let open = home.join("open");
    fs::write(&open, b"open").unwrap();
    assert!(read(&open).is_err());
    grant("M");
    assert!(read(&record).is_err());
    assert!(write_bytes(&record, b"third").is_err());
}

#[test]
fn shared_project_answers_cover_only_a_real_project_and_its_linked_worktree() {
    let fixture = tempdir().unwrap();
    let parent = dunce::canonicalize(fixture.path()).unwrap();
    let home = parent.join("dure");
    dure_private_files::create_private_directory(&home).unwrap();
    let root = repository(&parent, "project");
    let child = repository(&root, "other");
    let linked = |tree: &str, name: &str| {
        let tree = root.join(tree);
        let record = root.join(".git/worktrees").join(name);
        fs::create_dir_all(&tree).unwrap();
        fs::create_dir_all(&record).unwrap();
        fs::write(tree.join(".git"), format!("gitdir: {}\n", record.display())).unwrap();
        fs::write(record.join("commondir"), "../..\n").unwrap();
        let pointer = format!("{}\n", tree.join(".git").display());
        fs::write(record.join("gitdir"), pointer).unwrap();
        (tree, record)
    };
    let (tree, record) = linked(".worktrees/topic", "topic");
    let (claudes, _) = linked(".claude/worktrees/review", "review");
    let check = |path: &Path, others: bool| project_snapshot_in(path, Some(&home), |_| !others);
    assert!(check(&root, false).is_ok());
    assert_eq!(check(&root, true).unwrap_err(), SHARED_ROOT);
    let asked = SharedProject::observe(&home, &root).unwrap();
    asked.allow(&home).unwrap();
    assert!(check(&root, true).is_ok());
    assert_eq!(
        observed_repository_id(&root, Some(&home)),
        observed_repository_id(&tree, Some(&home))
    );
    assert!(observed_repository_id(&tree, Some(&home)).is_some());
    assert!(check(&tree, true).is_ok());
    assert!(check(&claudes, true).is_ok());
    assert!(check(&root.join(".claude"), true).is_err());
    assert_eq!(check(&child, true).unwrap_err(), SHARED_ROOT);
    assert_eq!(
        project_snapshot_in(&root, None, |_| false).unwrap_err(),
        SHARED_ROOT
    );
    fs::remove_file(record.join("gitdir")).unwrap();
    assert_eq!(check(&tree, true).unwrap_err(), SHARED_ROOT);
    dure_provider_profile::shared_project::forget(&home, &root).unwrap();
    assert_eq!(check(&root, true).unwrap_err(), SHARED_ROOT);
}

#[cfg(unix)]
#[test]
fn a_legacy_catalog_entry_never_invites_approval_of_another_project() {
    let fixture = tempdir().unwrap();
    let parent = dunce::canonicalize(fixture.path()).unwrap();
    let home = parent.join("dure");
    dure_private_files::create_private_directory(&home).unwrap();
    let other = repository(&parent, "other");
    fs::set_permissions(&other, fs::Permissions::from_mode(0o777)).unwrap();
    let source = catalog(json!([{ "id": "other", "displayName": "Other", "root": other }]));
    assert_eq!(
        project_catalog(serde_json::from_slice(&source).unwrap(), Some(&home)).unwrap_err(),
        "backend_projects_catalog_unsafe"
    );
}

#[cfg(unix)]
#[test]
fn a_shared_project_is_rechecked_at_use_and_never_changes_provider_trust() {
    let fixture = tempdir().unwrap();
    let parent = dunce::canonicalize(fixture.path()).unwrap();
    let home = parent.join("dure");
    dure_private_files::create_private_directory(&home).unwrap();
    let root = repository(&parent, "shared");
    for folder in [&root, &root.join(".git")] {
        fs::set_permissions(folder, fs::Permissions::from_mode(0o777)).unwrap();
    }
    let source = ProjectSource {
        id: "shared".into(),
        display_name: "Shared".into(),
        root: root.to_str().unwrap().into(),
        root_id: None,
        repository_id: None,
    };
    assert_eq!(
        project_entry(source.clone(), Some(&home)).unwrap_err(),
        SHARED_ROOT
    );
    SharedProject::observe(&home, &root)
        .unwrap()
        .allow(&home)
        .unwrap();
    let entry = project_entry(source.clone(), Some(&home)).unwrap();
    let project = ProjectAuthority::from(&entry);
    assert_eq!(
        observed_project_root_identity(&project).unwrap(),
        entry.projection.root_id
    );
    assert_eq!(
        observed_repository_id(&root, Some(&home)).unwrap(),
        entry.projection.repository_id
    );
    assert!(observed_repository_id(&root, None).is_none());
    assert!(!only_the_user_writes(&root, &SystemAccounts));
    assert_eq!(
        project_entry(source, windows_home(&home)).unwrap_err(),
        SHARED_ROOT
    );
    dure_provider_profile::shared_project::forget(&home, &root).unwrap();
    assert_eq!(validate_project_root(&project).unwrap_err(), SHARED_ROOT);
}

#[test]
fn a_link_or_another_owner_is_never_an_answerable_refusal() {
    for (directory, link, owned) in [
        (true, true, true),
        (true, false, false),
        (false, false, true),
    ] {
        assert_eq!(
            check_directory(directory, link, owned),
            Err("backend_project_root_unsafe")
        );
    }
}

#[test]
fn loads_sorted_projects_without_project_paths_in_the_projection() {
    let fixture = tempdir().unwrap();
    let first = repository(fixture.path(), "first");
    let second = repository(fixture.path(), "second");
    let path = fixture.path().join("backend-projects.json");
    owner_file(
        &path,
        &catalog(json!([
            { "id": "second", "displayName": "Second", "root": second },
            { "id": "first", "displayName": "First", "root": first },
        ])),
    );

    let loaded = load_project_catalog(&path).unwrap();
    assert_eq!(
        loaded
            .projections()
            .iter()
            .map(|project| project.id.as_str())
            .collect::<Vec<_>>(),
        vec!["first", "second"]
    );
    let output = serde_json::to_string(&loaded.projections()).unwrap();
    assert!(!output.contains(first.to_str().unwrap()));
}

#[test]
fn resolves_a_path_to_the_nearest_catalog_project() {
    let fixture = tempdir().unwrap();
    let parent = repository(fixture.path(), "parent");
    let nested = repository(&parent, "nested");
    let parent_directory = parent.join("parent-directory");
    let nested_directory = nested.join("nested-directory");
    fs::create_dir(&parent_directory).unwrap();
    fs::create_dir(&nested_directory).unwrap();
    let unrelated = fixture.path().join("unrelated");
    fs::create_dir(&unrelated).unwrap();
    let path = fixture.path().join("backend-projects.json");
    owner_file(
        &path,
        &catalog(json!([
            { "id": "parent", "displayName": "Parent", "root": parent },
            { "id": "nested", "displayName": "Nested", "root": nested },
        ])),
    );

    let loaded = load_project_catalog(&path).unwrap();
    assert_eq!(
        loaded
            .project_for_path(parent_directory.to_str().unwrap())
            .unwrap()
            .projection()
            .id,
        "parent"
    );
    assert_eq!(
        loaded
            .project_for_path(nested_directory.to_str().unwrap())
            .unwrap()
            .projection()
            .id,
        "nested"
    );
    assert!(
        loaded
            .project_for_path(unrelated.to_str().unwrap())
            .is_none()
    );
    assert!(loaded.project_for_path("relative/path").is_none());
}

#[test]
fn accepts_a_linked_worktree_pointer_and_uses_the_common_repository_identity() {
    let fixture = tempdir().unwrap();
    let common = fixture.path().join("common.git");
    let worktree_git = common.join("worktrees/linked");
    let project = fixture.path().join("linked");
    fs::create_dir_all(&worktree_git).unwrap();
    fs::create_dir(&project).unwrap();
    owner_file(
        &project.join(".git"),
        format!("gitdir: {}\n", worktree_git.display()).as_bytes(),
    );
    owner_file(&worktree_git.join("commondir"), b"../..\n");
    let path = fixture.path().join("backend-projects.json");
    owner_file(
        &path,
        &catalog(json!([
            { "id": "linked", "displayName": "Linked", "root": dunce::canonicalize(&project).unwrap() },
        ])),
    );

    let loaded = load_project_catalog(&path).unwrap();
    assert!(
        loaded
            .project("linked")
            .unwrap()
            .projection()
            .repository_id
            .starts_with("repo_")
    );
}

#[cfg(unix)]
#[test]
fn reads_a_missing_catalog_as_empty_and_rejects_unsafe_symlinked_and_oversized_catalogs() {
    let fixture = tempdir().unwrap();
    let path = fixture.path().join("backend-projects.json");
    assert!(load_project_catalog(&path).unwrap().projects.is_empty());
    owner_file(&path, &catalog(json!([])));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        load_project_catalog(&path).unwrap_err(),
        "backend_projects_catalog_unsafe"
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let link = fixture.path().join("link.json");
    symlink(&path, &link).unwrap();
    assert_eq!(
        load_project_catalog(&link).unwrap_err(),
        "backend_projects_catalog_unsafe"
    );
    owner_file(
        &fixture.path().join("large.json"),
        &vec![b'x'; MAX_CATALOG_BYTES as usize + 1],
    );
    assert_eq!(
        load_project_catalog(&fixture.path().join("large.json")).unwrap_err(),
        "backend_projects_catalog_too_large"
    );
}

#[test]
fn rejects_unknown_fields_duplicate_ids_and_duplicate_roots() {
    let fixture = tempdir().unwrap();
    let root = repository(fixture.path(), "repo");
    let path = fixture.path().join("backend-projects.json");
    owner_file(
        &path,
        &catalog(json!([
            { "id": "same", "displayName": "One", "root": root },
            { "id": "same", "displayName": "Two", "root": root },
        ])),
    );
    assert_eq!(
        load_project_catalog(&path).unwrap_err(),
        "backend_projects_catalog_duplicate"
    );
    owner_file(
        &path,
        &serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "kind": "dure.backend_projects",
            "projects": [],
            "token": "forbidden",
        }))
        .unwrap(),
    );
    assert_eq!(
        load_project_catalog(&path).unwrap_err(),
        "backend_projects_catalog_invalid"
    );
}

#[test]
fn detects_catalog_and_root_replacement_at_the_authority_boundary() {
    let fixture = tempdir().unwrap();
    let path = fixture.path().join("backend-projects.json");
    owner_file(&path, &catalog(json!([])));
    let replacement = fixture.path().join("replacement.json");
    owner_file(&replacement, &catalog(json!([])));
    assert_eq!(
        read_bounded_file_with_hook(&path, MAX_CATALOG_BYTES, true, || {
            fs::rename(&replacement, &path).unwrap();
        })
        .unwrap_err(),
        "backend_projects_catalog_changed"
    );

    let root = repository(fixture.path(), "root");
    let replacement_root = repository(fixture.path(), "replacement-root");
    let source = ProjectSource {
        id: "root".into(),
        display_name: "Root".into(),
        root: root.to_string_lossy().into_owned(),
        root_id: None,
        repository_id: None,
    };
    assert_eq!(
        project_entry_with_hook(source, None, || {
            fs::rename(&root, fixture.path().join("retired-root")).unwrap();
            fs::rename(&replacement_root, &root).unwrap();
        })
        .unwrap_err(),
        "backend_project_root_changed"
    );

    let repository_root = repository(fixture.path(), "repository-root");
    let replacement_repository = repository(fixture.path(), "replacement-repository");
    let source = ProjectSource {
        id: "repository".into(),
        display_name: "Repository".into(),
        root: repository_root.to_string_lossy().into_owned(),
        root_id: None,
        repository_id: None,
    };
    assert_eq!(
        project_entry_with_hook(source, None, || {
            fs::rename(
                repository_root.join(".git"),
                repository_root.join(".git-retired"),
            )
            .unwrap();
            fs::rename(
                replacement_repository.join(".git"),
                repository_root.join(".git"),
            )
            .unwrap();
        })
        .unwrap_err(),
        "backend_project_repository_changed"
    );
}

#[test]
fn registers_plain_folders_without_git_metadata() {
    assert_folder_registration_without_git(|_| {});
}

#[cfg(unix)]
#[test]
fn registers_folders_with_unreadable_git_metadata() {
    assert_folder_registration_without_git(|root| {
        fs::create_dir(root.join("metadata")).unwrap();
        owner_file(&root.join(".git"), b"gitdir: metadata\n");
        fs::set_permissions(root.join(".git"), fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(
            fs::read(root.join(".git")).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied,
        );
    });
}

#[test]
fn registers_folders_with_invalid_git_metadata() {
    assert_folder_registration_without_git(|root| {
        owner_file(&root.join(".git"), b"invalid pointer\n");
    });
}

#[cfg(unix)]
#[test]
fn refuses_invalid_folder_roots_without_git() {
    let fixture = tempdir().unwrap();
    let path = fixture.path().join("backend-projects.json");
    let folder = fixture.path().join("folder");
    let file = fixture.path().join("file");
    let link = fixture.path().join("link");
    fs::create_dir(&folder).unwrap();
    fs::write(&file, b"not a directory").unwrap();
    symlink(&folder, &link).unwrap();
    for (root, code) in [
        (
            fixture.path().join("missing"),
            "backend_project_root_unavailable",
        ),
        (file, "backend_project_root_unsafe"),
        (link, "backend_project_root_unsafe"),
    ] {
        assert_eq!(
            register_project(
                &path,
                "folder".into(),
                "Folder".into(),
                root.to_string_lossy().into_owned()
            )
            .unwrap_err(),
            code,
        );
        assert!(!path.exists());
    }
}

#[cfg(unix)]
#[test]
fn accepts_group_write_only_from_the_owners_private_group() {
    let fixture = tempdir().unwrap();
    let root = fixture.path().join("folder");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o775)).unwrap();
    let metadata = fs::metadata(&root).unwrap();
    let (uid, gid) = (metadata.uid(), metadata.gid());
    let private = Accounts::private_group(uid, gid);
    assert_eq!(
        owner_directory_snapshot_in(&root, &private).unwrap(),
        FileSnapshot::from(&Entry::at(&root).unwrap()),
    );
    assert_eq!(
        owner_directory_snapshot_in(&root, &Accounts::shared_group(uid, gid)).unwrap_err(),
        "backend_project_root_writable_by_others",
    );
}

#[cfg(unix)]
#[test]
fn refuses_a_folder_of_another_user() {
    let root = Path::new("/");
    let owner = fs::metadata(root).unwrap();
    let accounts = Accounts::private_group(owner.uid(), owner.gid());
    // Only a run as its owner may take it for its own.
    let own = owner.uid() == unsafe { libc::geteuid() };
    assert_eq!(only_the_user_writes(root, &accounts), own);
}

#[cfg(unix)]
#[test]
fn refuses_folders_other_users_can_write() {
    let fixture = tempdir().unwrap();
    let path = fixture.path().join("backend-projects.json");
    let root = fixture.path().join("folder");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(
        register_project(
            &path,
            "folder".into(),
            "Folder".into(),
            dunce::canonicalize(&root)
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        )
        .unwrap_err(),
        "backend_project_root_writable_by_others",
    );
    assert!(!path.exists());
}

#[test]
fn refuses_git_changes_during_folder_registration() {
    let fixture = tempdir().unwrap();
    let root = fixture.path().join("folder");
    fs::create_dir(&root).unwrap();
    let root = dunce::canonicalize(&root).unwrap();
    let path = fixture.path().join("backend-projects.json");
    assert_eq!(
        register_project_with_hook(
            &path,
            "folder".into(),
            "Folder".into(),
            root.to_string_lossy().into_owned(),
            || fs::create_dir(root.join(".git")).unwrap(),
        )
        .unwrap_err(),
        "backend_project_repository_changed",
    );
    assert!(!path.exists());
}

fn assert_folder_registration_without_git(prepare: impl FnOnce(&Path)) {
    let fixture = tempdir().unwrap();
    #[cfg(unix)]
    fs::set_permissions(fixture.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = fixture.path().join("folder");
    fs::create_dir(&root).unwrap();
    let root = dunce::canonicalize(&root).unwrap();
    prepare(&root);
    let path = fixture.path().join("backend-projects.json");
    let register = || {
        register_project(
            &path,
            "folder".into(),
            "Folder".into(),
            root.to_string_lossy().into_owned(),
        )
    };
    let registered = register().unwrap();
    let loaded = load_project_catalog(&path).unwrap();
    let project = loaded.project_for_path(root.to_str().unwrap()).unwrap();
    assert_eq!(project.projection(), &registered);
    validate_project_root(&project).unwrap();
    let before = FileSnapshot::from(&Entry::behind(&path).unwrap());
    assert_eq!(register().unwrap(), registered);
    assert_eq!(FileSnapshot::from(&Entry::behind(&path).unwrap()), before);

    if root.join(".git").exists() {
        fs::remove_file(root.join(".git")).unwrap();
    }
    fs::create_dir(root.join(".git")).unwrap();
    let recovered = register().unwrap();
    assert_eq!(recovered.root_id, registered.root_id);
    assert_ne!(recovered.repository_id, registered.repository_id);
    assert_eq!(register().unwrap(), recovered);
    fs::rename(root.join(".git"), root.join("retired.git")).unwrap();
    assert_eq!(register().unwrap(), registered);
}

#[test]
fn registers_once_and_replays_without_rewriting_the_catalog() {
    let fixture = tempdir().unwrap();
    #[cfg(unix)]
    fs::set_permissions(fixture.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = repository(fixture.path(), "root");
    let other = repository(fixture.path(), "other");
    let path = fixture.path().join("backend-projects.json");

    let registered = register_project(
        &path,
        "dure".into(),
        "Dure".into(),
        root.to_string_lossy().into_owned(),
    )
    .unwrap();
    assert_eq!(
        load_project_catalog(&path)
            .unwrap()
            .project("dure")
            .unwrap()
            .projection(),
        &registered
    );
    let document: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(document["schemaVersion"], CATALOG_SCHEMA_VERSION);
    assert_eq!(document["projects"][0]["rootId"], registered.root_id);
    assert_eq!(
        document["projects"][0]["repositoryId"],
        registered.repository_id
    );
    let before = FileSnapshot::from(&Entry::behind(&path).unwrap());
    let replayed = register_project(
        &path,
        "dure".into(),
        "Dure".into(),
        root.to_string_lossy().into_owned(),
    )
    .unwrap();
    assert_eq!(replayed, registered);
    assert_eq!(FileSnapshot::from(&Entry::behind(&path).unwrap()), before);

    assert_eq!(
        register_project(
            &path,
            "dure".into(),
            "Other".into(),
            root.to_string_lossy().into_owned(),
        )
        .unwrap_err(),
        "backend_project_registration_conflict"
    );
    assert_eq!(
        register_project(
            &path,
            "other-id".into(),
            "Other".into(),
            root.to_string_lossy().into_owned(),
        )
        .unwrap_err(),
        "backend_project_registration_conflict"
    );
    assert_eq!(
        register_project(
            &path,
            "dure".into(),
            "Dure".into(),
            other.to_string_lossy().into_owned(),
        )
        .unwrap_err(),
        "backend_project_registration_conflict"
    );
    assert_eq!(FileSnapshot::from(&Entry::behind(&path).unwrap()), before);
}

#[test]
fn upgrades_a_valid_legacy_catalog_to_persisted_identity_snapshots() {
    let fixture = tempdir().unwrap();
    #[cfg(unix)]
    fs::set_permissions(fixture.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let first = repository(fixture.path(), "first");
    let second = repository(fixture.path(), "second");
    let path = fixture.path().join("backend-projects.json");
    owner_file(
        &path,
        &catalog(json!([
            { "id": "first", "displayName": "First", "root": first },
        ])),
    );

    register_project(
        &path,
        "first".into(),
        "First".into(),
        first.to_string_lossy().into_owned(),
    )
    .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&path).unwrap()).unwrap()["schemaVersion"],
        CATALOG_SCHEMA_VERSION
    );

    register_project(
        &path,
        "second".into(),
        "Second".into(),
        second.to_string_lossy().into_owned(),
    )
    .unwrap();

    let document: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(document["schemaVersion"], CATALOG_SCHEMA_VERSION);
    for project in document["projects"].as_array().unwrap() {
        assert!(project["rootId"].as_str().unwrap().starts_with("root_"));
        assert!(
            project["repositoryId"]
                .as_str()
                .unwrap()
                .starts_with("repo_")
        );
    }
}

#[test]
fn rejects_repository_root_and_catalog_replacement_without_publication() {
    let fixture = tempdir().unwrap();
    #[cfg(unix)]
    fs::set_permissions(fixture.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = repository(fixture.path(), "root");
    let path = fixture.path().join("backend-projects.json");
    register_project(
        &path,
        "dure".into(),
        "Dure".into(),
        root.to_string_lossy().into_owned(),
    )
    .unwrap();
    fs::rename(root.join(".git"), root.join(".git-retired")).unwrap();
    fs::create_dir(root.join(".git")).unwrap();
    // A repository identity that changed between registrations is a stale
    // observation, not a mid-write swap: the catalog stays loadable and a
    // replay converges the stored pin to the current identity.
    let stale = load_project_catalog(&path).unwrap();
    let replayed = register_project(
        &path,
        "dure".into(),
        "Dure".into(),
        root.to_string_lossy().into_owned(),
    )
    .unwrap();
    assert_ne!(
        stale.project("dure").unwrap().projection().repository_id,
        replayed.repository_id
    );
    assert_eq!(
        load_project_catalog(&path)
            .unwrap()
            .project("dure")
            .unwrap()
            .projection()
            .repository_id,
        replayed.repository_id
    );

    let fresh_root = repository(fixture.path(), "fresh-root");
    let fresh_path = fixture.path().join("fresh-projects.json");
    assert_eq!(
        register_project_with_hook(
            &fresh_path,
            "fresh".into(),
            "Fresh".into(),
            fresh_root.to_string_lossy().into_owned(),
            || owner_file(&fresh_path, &catalog(json!([]))),
        )
        .unwrap_err(),
        "backend_projects_catalog_changed"
    );
    assert_eq!(
        load_project_catalog(&fresh_path).unwrap().projections(),
        Vec::new()
    );

    let moving_root = repository(fixture.path(), "moving-root");
    let replacement = repository(fixture.path(), "replacement-root");
    let moving_path = fixture.path().join("moving-projects.json");
    assert_eq!(
        register_project_with_hook(
            &moving_path,
            "moving".into(),
            "Moving".into(),
            moving_root.to_string_lossy().into_owned(),
            || {
                fs::rename(&moving_root, fixture.path().join("retired-moving-root")).unwrap();
                fs::rename(&replacement, &moving_root).unwrap();
            },
        )
        .unwrap_err(),
        "backend_project_root_changed"
    );
    assert!(!moving_path.exists());

    let moving_repository = repository(fixture.path(), "moving-repository");
    let repository_replacement = repository(fixture.path(), "repository-replacement");
    let repository_path = fixture.path().join("repository-projects.json");
    assert_eq!(
        register_project_with_hook(
            &repository_path,
            "repository".into(),
            "Repository".into(),
            moving_repository.to_string_lossy().into_owned(),
            || {
                fs::rename(
                    moving_repository.join(".git"),
                    moving_repository.join(".git-retired"),
                )
                .unwrap();
                fs::rename(
                    repository_replacement.join(".git"),
                    moving_repository.join(".git"),
                )
                .unwrap();
            },
        )
        .unwrap_err(),
        "backend_project_repository_changed"
    );
    assert!(!repository_path.exists());
}

#[cfg(unix)]
#[test]
fn never_overwrites_a_malformed_or_unowned_catalog() {
    let fixture = tempdir().unwrap();
    fs::set_permissions(fixture.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = repository(fixture.path(), "root");
    let linked_root = fixture.path().join("linked-root");
    symlink(&root, &linked_root).unwrap();
    let linked_catalog = fixture.path().join("linked-projects.json");
    assert_eq!(
        register_project(
            &linked_catalog,
            "linked".into(),
            "Linked".into(),
            linked_root.to_string_lossy().into_owned(),
        )
        .unwrap_err(),
        "backend_project_root_unsafe"
    );
    assert!(!linked_catalog.exists());

    let path = fixture.path().join("backend-projects.json");
    owner_file(&path, b"{");
    let malformed = fs::read(&path).unwrap();
    assert_eq!(
        register_project(
            &path,
            "dure".into(),
            "Dure".into(),
            root.to_string_lossy().into_owned(),
        )
        .unwrap_err(),
        "backend_projects_catalog_invalid"
    );
    assert_eq!(fs::read(&path).unwrap(), malformed);

    owner_file(&path, &catalog(json!([])));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let unsafe_source = fs::read(&path).unwrap();
    assert_eq!(
        register_project(
            &path,
            "dure".into(),
            "Dure".into(),
            root.to_string_lossy().into_owned(),
        )
        .unwrap_err(),
        "backend_projects_catalog_unsafe"
    );
    assert_eq!(fs::read(&path).unwrap(), unsafe_source);
}

/// Rewrites every persisted identity pin in the catalog file to a
/// different valid-format value — exactly what a macOS device renumber
/// (reboot/remount changing `st_dev`) does to hashes derived from
/// device+inode while the directories themselves never moved.
fn drift_identity_pins(path: &Path) {
    let mut document: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    for project in document["projects"].as_array_mut().unwrap() {
        project["rootId"] = json!(format!("root_{}", "d".repeat(32)));
        project["repositoryId"] = json!(format!("repo_{}", "d".repeat(32)));
    }
    owner_file(path, &serde_json::to_vec(&document).unwrap());
}

#[test]
fn survives_identity_pin_drift_and_converges_pins_on_replay() {
    let fixture = tempdir().unwrap();
    #[cfg(unix)]
    fs::set_permissions(fixture.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = repository(fixture.path(), "root");
    let path = fixture.path().join("backend-projects.json");
    let registered = register_project(
        &path,
        "dure".into(),
        "Dure".into(),
        root.to_string_lossy().into_owned(),
    )
    .unwrap();
    drift_identity_pins(&path);

    // Drifted pins are stale observations, not a root swap: the catalog
    // must stay loadable and the project resolvable by id and by path.
    let loaded = load_project_catalog(&path).unwrap();
    let authority = loaded.project("dure").unwrap();
    assert_eq!(authority.root(), root.as_path());
    assert!(
        loaded
            .project_for_path(root.to_str().unwrap())
            .is_some_and(|resolved| resolved.projection().id == "dure")
    );
    validate_project_root(&authority).unwrap();

    // A replay of the same registration converges the pins back to the
    // current filesystem identity instead of reporting a conflict.
    let replayed = register_project(
        &path,
        "dure".into(),
        "Dure".into(),
        root.to_string_lossy().into_owned(),
    )
    .unwrap();
    assert_eq!(replayed, registered);
    let document: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(document["projects"][0]["rootId"], registered.root_id);
    assert_eq!(
        document["projects"][0]["repositoryId"],
        registered.repository_id
    );

    // A different root under an existing id is still a genuine conflict,
    // even while the stored pins are stale.
    drift_identity_pins(&path);
    let other = repository(fixture.path(), "other");
    assert_eq!(
        register_project(
            &path,
            "dure".into(),
            "Dure".into(),
            other.to_string_lossy().into_owned(),
        )
        .unwrap_err(),
        "backend_project_registration_conflict"
    );
    // So is the same root under a new id: duplicate detection follows the
    // root path, which stale pins can no longer hide.
    assert_eq!(
        register_project(
            &path,
            "other-id".into(),
            "Other".into(),
            root.to_string_lossy().into_owned(),
        )
        .unwrap_err(),
        "backend_project_registration_conflict"
    );
}

#[test]
fn one_broken_entry_does_not_block_the_other_projects() {
    let fixture = tempdir().unwrap();
    #[cfg(unix)]
    fs::set_permissions(fixture.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let kept = repository(fixture.path(), "kept");
    let removed = repository(fixture.path(), "removed");
    let path = fixture.path().join("backend-projects.json");
    register_project(
        &path,
        "kept".into(),
        "Kept".into(),
        kept.to_string_lossy().into_owned(),
    )
    .unwrap();
    register_project(
        &path,
        "removed".into(),
        "Removed".into(),
        removed.to_string_lossy().into_owned(),
    )
    .unwrap();
    fs::remove_dir_all(&removed).unwrap();

    // A vanished root (deleted worktree) breaks only its own project.
    let loaded = load_project_catalog(&path).unwrap();
    assert_eq!(loaded.projections().len(), 2);
    let intact = loaded.project("kept").unwrap();
    validate_project_root(&intact).unwrap();
    let broken = loaded.project("removed").unwrap();
    assert_eq!(
        validate_project_root(&broken).unwrap_err(),
        "backend_project_root_unavailable"
    );
}
