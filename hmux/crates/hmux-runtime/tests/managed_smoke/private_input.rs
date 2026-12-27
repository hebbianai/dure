use super::*;

fn assert_marker_absent(directory: &std::path::Path, marker: &[u8]) {
    for entry in fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            assert_marker_absent(&entry.path(), marker);
        } else if kind.is_file() {
            let bytes = fs::read(entry.path()).unwrap();
            assert!(
                !bytes.windows(marker.len()).any(|window| window == marker),
                "unexpected input in {:?}",
                entry.path()
            );
        }
    }
}

#[test]
fn private_input_is_read_once_and_bound_to_the_create_digest() {
    let state = tempfile::tempdir().unwrap();
    let root = state.path().join("discovery");
    let cwd = state.path().canonicalize().unwrap();
    let marker = "fixture-private-launch-marker";
    let input = format!("{marker}\n{}", "x".repeat(16 * 1024 - marker.len() - 1));
    let base = ManagedCreateRequest::new(
        "private-create",
        "private-session",
        "private-workspace",
        "fixture",
        PermissionMode::Default,
        &cwd,
        vec![
            "/bin/sh".into(),
            "-c".into(),
            r#"
set -eu
test -t 0
cat <&3 >> first
/bin/sh -c 'cat <&3 > second'
cat /dev/fd/3 > reopened
touch complete
exec sleep 120
"#
            .into(),
        ],
        24,
        80,
    )
    .unwrap();
    assert!(
        base.clone()
            .with_private_input(format!("{input}x"))
            .is_err()
    );
    let request = base.clone().with_private_input(input.clone()).unwrap();
    let creator =
        ManagedSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime")).with_discovery_root(&root);
    let launch = |request| match creator.create_or_reconcile_and_advance(request).unwrap() {
        ManagedCreateAdvanceResolution::Current(created) => created,
        other => panic!("unexpected private launch resolution: {other:?}"),
    };
    let created = launch(request.clone());
    wait_for_path(&cwd.join("complete"));
    let conflict = creator
        .create_or_reconcile_and_advance(base.with_private_input("changed".into()).unwrap())
        .unwrap_err();
    assert_eq!(
        conflict.code(),
        hmux_runtime_contract::MANAGED_CREATE_REQUEST_DIGEST_CONFLICT_CODE
    );
    let replay = launch(request);
    assert_eq!(
        created.session().descriptor().host_instance_id,
        replay.session().descriptor().host_instance_id
    );
    stop_ready_managed_test_sessions(&root, &cwd);
    assert_eq!(fs::read_to_string(cwd.join("first")).unwrap(), input);
    assert_eq!(fs::read(cwd.join("second")).unwrap(), b"");
    assert_eq!(fs::read(cwd.join("reopened")).unwrap(), b"");
    assert_marker_absent(&root, marker.as_bytes());
}
