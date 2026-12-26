//! What `dure backend activate` does with the store file it finds: it takes
//! one the app's helper made on this host before the backend came, and where
//! the backend can't start on it, it says why (#4085).

use super::*;

fn activate(root: &Path) -> std::process::Output {
    let hmux = root.join("hmux");
    write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
    command_with_control_plane(
        root,
        &hmux,
        Path::new(env!("CARGO_BIN_EXE_dure-control-plane")),
        &["backend", "activate", "--json"],
    )
}

/// A Dure home whose backend folder is there and whose backend never ran.
fn home_before_the_backend() -> tempfile::TempDir {
    let temporary = tempfile::Builder::new()
        .prefix("dure-start-failure-")
        .tempdir_in("/tmp")
        .unwrap();
    for folder in [temporary.path().into(), temporary.path().join("backend")] {
        fs::create_dir_all(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    }
    temporary
}

#[test]
fn a_backend_starts_on_a_store_file_others_could_read() {
    let _fixture = process_fixture_lock();
    let temporary = home_before_the_backend();
    let root = temporary.path();
    let store = root.join("backend/application-state.sqlite3");
    fs::write(&store, b"").unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o644)).unwrap();

    let activated = activate(root);
    assert!(
        activated.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&activated.stdout),
        String::from_utf8_lossy(&activated.stderr)
    );
    let descriptor = read_descriptor(root);
    // The file the CLI reads a failed start from is let go of.
    #[cfg(target_os = "linux")]
    let stderr = fs::read_link(format!("/proc/{}/fd/2", descriptor.process_id)).unwrap();
    stop_owned_service(root, &descriptor);
    #[cfg(target_os = "linux")]
    assert_eq!(stderr, Path::new("/dev/null"));
    let mode = fs::metadata(&store).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

/// Two activations of one update: the other one's backend took the place of
/// the source first, so this one's refuses to start. That is no failure.
#[test]
fn a_start_that_lost_to_another_is_not_called_a_failure() {
    let _fixture = process_fixture_lock();
    let temporary = home_before_the_backend();
    let root = temporary.path();
    assert!(activate(root).status.success());
    let descriptor = read_descriptor(root);
    stop_owned_service(root, &descriptor);
    let published = root.join("backend/control-plane.json");
    let taken = root.join("taken.json");
    let mut other: Value = serde_json::from_slice(&fs::read(&published).unwrap()).unwrap();
    other["generation"] = json!("local-v1-22222222222222222222222222222222");
    other["socketPath"] = json!(other["socketPath"].as_str().unwrap().replace(
        &descriptor.generation,
        "local-v1-22222222222222222222222222222222"
    ));
    fs::write(&taken, serde_json::to_vec(&other).unwrap()).unwrap();
    fs::set_permissions(&taken, fs::Permissions::from_mode(0o600)).unwrap();
    let control_plane = root.join("overtaken-control-plane");
    write_fixture_executable(
        &control_plane,
        format!(
            "#!/bin/sh\nif [ \"$1\" = serve ]; then mv '{}' '{}'; fi\nexec '{}' \"$@\"\n",
            taken.display(),
            published.display(),
            env!("CARGO_BIN_EXE_dure-control-plane")
        )
        .as_bytes(),
    );

    let refused = command_with_control_plane(
        root,
        &root.join("hmux"),
        &control_plane,
        &["backend", "activate", "--json"],
    );
    let answer = String::from_utf8_lossy(&[refused.stdout, refused.stderr].concat()).into_owned();
    assert!(!taken.exists(), "the backend was not started: {answer}");
    let receipt: Value = serde_json::from_str(answer.trim()).expect(&answer);
    assert_eq!(receipt["error"]["code"], "recovering", "{answer}");
    let message = receipt["error"]["message"].as_str().unwrap();
    assert!(!message.contains("could not start"), "{message}");
}

#[test]
fn an_activation_says_why_the_backend_could_not_start() {
    let _fixture = process_fixture_lock();
    let temporary = home_before_the_backend();
    let root = temporary.path();
    let elsewhere = root.join("elsewhere.sqlite3");
    std::os::unix::fs::symlink(&elsewhere, root.join("backend/application-state.sqlite3")).unwrap();

    let refused = activate(root);
    let answer = String::from_utf8_lossy(&[refused.stdout, refused.stderr].concat()).into_owned();
    assert!(!refused.status.success(), "{answer}");
    let receipt: Value = serde_json::from_str(answer.trim()).expect(&answer);
    assert_eq!(receipt["error"]["code"], "recovering", "{answer}");
    assert_eq!(
        receipt["error"]["message"],
        "the local backend could not start: backend/application-state.sqlite3 is a link, \
         not the backend's own file"
    );
    assert!(!elsewhere.exists());
}
