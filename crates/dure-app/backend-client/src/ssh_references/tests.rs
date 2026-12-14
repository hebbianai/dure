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
