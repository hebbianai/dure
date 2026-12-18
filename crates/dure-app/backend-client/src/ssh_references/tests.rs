use super::*;
use crate::test_support::write_ssh_reference_fixture;
use serde_json::Value;

fn failures() -> Value {
    serde_json::from_str(include_str!("../../testdata/ssh-reference-failures.json")).unwrap()
}

fn assert_unavailable(root: &Path, case: &str) {
    let result = resolve(
        root,
        "remote-a",
        &ProfileAuth::IdentityFile {
            reference: "credential-profile:remote-a".into(),
        },
        &ProfileTrust::KnownHosts {
            reference: "known-hosts-profile:remote-a".into(),
        },
        Compatibility {
            profile_id: None,
            known_hosts_file: None,
            identity_file: None,
        },
    );
    let error = result.expect_err(case);
    assert_eq!(
        error.code, "backend_transport_reference_unavailable",
        "{case}"
    );
    assert_eq!(
        error.message, "the backend SSH reference is unavailable",
        "{case}"
    );
}

#[test]
fn shared_catalog_failures_are_rejected_before_connect() {
    for case in failures()["catalogCases"].as_array().unwrap() {
        let root = tempfile::tempdir().unwrap();
        let paths = write_ssh_reference_fixture(root.path());
        let mut catalog = case["catalog"].clone();
        for entry in catalog["references"].as_array_mut().unwrap() {
            if let Some(path) = paths.get(entry["path"].as_str().unwrap()) {
                entry["path"] = Value::from(path.to_str().unwrap());
            }
        }
        std::fs::write(root.path().join(CATALOG_FILE), catalog.to_string()).unwrap();
        assert_unavailable(root.path(), case["name"].as_str().unwrap());
    }
}

#[test]
fn shared_file_failures_are_rejected_before_connect() {
    for case in failures()["fileCases"].as_array().unwrap() {
        let root = tempfile::tempdir().unwrap();
        let paths = write_ssh_reference_fixture(root.path());
        let target = case["target"].as_str().unwrap();
        let path = match target {
            "catalog" => root.path().join(CATALOG_FILE),
            "knownHosts" => paths["__KNOWN_HOSTS_A__"].clone(),
            "identity" => paths["__IDENTITY_A__"].clone(),
            _ => panic!("unknown target: {target}"),
        };
        match case["fault"].as_str().unwrap() {
            "mode" => {
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            }
            "symlink" => {
                let replacement = root.path().join("replacement");
                std::fs::rename(&path, &replacement).unwrap();
                std::os::unix::fs::symlink(replacement, &path).unwrap();
            }
            "oversize" => {
                let maximum = if target == "catalog" {
                    MAX_SSH_REFERENCE_CATALOG_BYTES
                } else {
                    MAX_MATERIAL_BYTES
                };
                std::fs::write(&path, vec![b'x'; maximum as usize + 1]).unwrap();
            }
            "empty" => std::fs::write(&path, []).unwrap(),
            fault => panic!("unknown fault: {fault}"),
        }
        assert_unavailable(root.path(), &case.to_string());
    }
}

#[test]
fn current_user_ownership_rejects_a_foreign_uid_without_changing_credentials() {
    let current_uid = unsafe { libc::geteuid() };
    assert!(current_user_owns(current_uid));
    assert!(!current_user_owns(current_uid.wrapping_add(1)));
}

fn references(root: &Path) -> SshReferences {
    write_ssh_reference_fixture(root);
    let auth = ProfileAuth::IdentityFile {
        reference: "credential-profile:remote-a".into(),
    };
    let trust = ProfileTrust::KnownHosts {
        reference: "known-hosts-profile:remote-a".into(),
    };
    from_catalog(root, &auth, &trust).unwrap().unwrap()
}

/// The folder holds only names the start-time removal knows, the key file is
/// linked by its resolved path, and the folder goes with its last holder.
#[test]
fn a_connections_folder_links_the_key_and_goes_with_it() {
    let temporary = tempfile::tempdir().unwrap();
    let real = temporary.path().join("real");
    std::fs::create_dir(&real).unwrap();
    // A folder on the way may be a link, as `~/.ssh` can be.
    let root = temporary.path().join("linked");
    std::os::unix::fs::symlink(&real, &root).unwrap();
    let pinned = pin_with_hook(&references(&root), |_| {}).unwrap();
    let identity = pinned.identity_file().unwrap();
    assert_eq!(
        std::fs::read_link(identity).unwrap(),
        std::fs::canonicalize(real.join("identity-a")).unwrap()
    );
    let folder = identity.parent().unwrap().to_path_buf();
    let mut names: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, [IDENTITY_NAME, KNOWN_HOSTS_NAME]);
    for name in names
        .iter()
        .map(String::as_str)
        .chain([ssh_route::ROUTE_REPORT_FILE])
    {
        assert!(LEFT_MATERIAL.files.contains(&name), "{name}");
    }
    let name = folder.file_name().unwrap().to_str().unwrap();
    let random = name.strip_prefix(LEFT_MATERIAL.prefix).unwrap();
    assert_eq!(random.len(), 6, "{name}");
    drop(pinned);
    assert!(!folder.exists());
    assert!(real.join("identity-a").is_file());
}

#[test]
fn a_key_changed_after_it_was_selected_is_not_linked() {
    let root = tempfile::tempdir().unwrap();
    let references = references(root.path());
    let key = root.path().join("identity-a");
    let next = root.path().join("next");
    crate::test_support::write_owner_file(&next, b"another-material\n", false);
    std::fs::rename(&next, &key).unwrap();
    assert!(pin_with_hook(&references, |_| {}).is_err());
    std::fs::rename(&key, &next).unwrap();
    std::os::unix::fs::symlink(&next, &key).unwrap();
    assert!(pin_with_hook(&references, |_| {}).is_err());
}
