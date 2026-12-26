//! What `dure backend activate` does with the store file it finds: it takes
//! one the app's helper made on this host before the backend came, and where
//! the backend can't start on it, it says why (#4085).

use super::*;

fn activation(root: &Path, control_plane: &Path) -> Command {
    let hmux = root.join("hmux");
    if !hmux.exists() {
        write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
    }
    let mut command = cli_command(root, &hmux, &["backend", "activate", "--json"]);
    command.env("DURE_CONTROL_PLANE_BIN", control_plane);
    command
}

fn real_control_plane() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_dure-control-plane"))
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

    let activated = output_with_recovery(&mut activation(root, real_control_plane()));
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

/// Another activation changed the backend in place while this one's was
/// starting, which refuses to start on what it finds. That is no failure.
#[test]
fn a_start_that_lost_to_another_is_not_called_a_failure() {
    let _fixture = process_fixture_lock();
    let temporary = home_before_the_backend();
    let root = temporary.path();
    let published = root.join("backend/control-plane.json");
    let taken = root.join("taken.json");
    let control_plane = root.join("overtaken-control-plane");
    write_fixture_executable(
        &control_plane,
        format!(
            "#!/bin/sh\nif [ \"$1\" = serve ] && [ -e '{0}' ]; then mv '{0}' '{1}'; fi\n\
             exec '{2}' \"$@\"\n",
            taken.display(),
            published.display(),
            env!("CARGO_BIN_EXE_dure-control-plane")
        )
        .as_bytes(),
    );
    let first = output_with_recovery(&mut activation(root, &control_plane));
    assert!(first.status.success(), "{first:?}");
    let descriptor = read_descriptor(root);
    stop_owned_service(root, &descriptor);
    let mut other: Value = serde_json::from_slice(&fs::read(&published).unwrap()).unwrap();
    other["activationSourceGeneration"] = json!("local-v1-22222222222222222222222222222222");
    fs::write(&taken, serde_json::to_vec(&other).unwrap()).unwrap();
    fs::set_permissions(&taken, fs::Permissions::from_mode(0o600)).unwrap();

    let refused = activation(root, &control_plane).output().unwrap();
    let answer = String::from_utf8_lossy(&[refused.stdout, refused.stderr].concat()).into_owned();
    assert!(!taken.exists(), "the backend was not started: {answer}");
    let receipt: Value = serde_json::from_str(answer.trim()).expect(&answer);
    assert_eq!(receipt["error"]["code"], "recovering", "{answer}");
    let message = receipt["error"]["message"].as_str().unwrap();
    assert!(message.contains("retry this operation"), "{message}");
}

#[test]
fn an_activation_says_why_the_backend_could_not_start() {
    let _fixture = process_fixture_lock();
    let temporary = home_before_the_backend();
    let root = temporary.path();
    let elsewhere = root.join("elsewhere.sqlite3");
    std::os::unix::fs::symlink(&elsewhere, root.join("backend/application-state.sqlite3")).unwrap();

    let refused = activation(root, real_control_plane()).output().unwrap();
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
