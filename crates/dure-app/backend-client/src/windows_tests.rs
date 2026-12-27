//! A profile on disk, the pipe it names, a request and its answer, and what is
//! refused on the way.

use std::path::Path;
use std::process::Command;

use serde_json::json;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::time::{Duration, Instant};

use super::*;
use crate::local_stream::{LocalListener, comes_from_this_account};
use crate::test_support::{
    local_profile, ssh_selected, write_catalog, write_ssh_reference_fixture,
};

fn for_everyone(path: &Path) {
    let output = Command::new("icacls")
        .arg(path)
        .args(["/grant", "*S-1-1-0:R"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[tokio::test]
async fn a_saved_profile_reaches_the_backend_behind_its_pipe() {
    let root = tempfile::tempdir().unwrap();
    let name = root.path().file_name().unwrap().to_str().unwrap();
    let address = format!(r"\\.\pipe\dure-test-{name}");
    write_catalog(root.path(), local_profile(Path::new(&address)));
    let config = RuntimeConfig::default();
    let selected = selected_profile(root.path(), &config, Some("local")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);

    let nobody = PersistentConnection::connect(&selected, &config, deadline).await;
    assert_eq!(
        nobody.err().unwrap().code(),
        "backend_transport_unavailable"
    );

    let listener = LocalListener::bind(&address).unwrap();
    let backend = async {
        let (stream, ()) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let mut request = String::new();
        stream.read_line(&mut request).await.unwrap();
        comes_from_this_account(stream.get_ref()).unwrap();
        stream.get_mut().write_all(b"answer\n").await.unwrap();
        request
    };
    let client = async {
        let connected = PersistentConnection::connect(&selected, &config, deadline).await;
        connected.unwrap().exchange(b"request\n", deadline).await
    };
    let (request, answer) = tokio::join!(backend, client);
    assert_eq!(request, "request\n");
    assert_eq!(answer.unwrap(), b"answer\n");
}

#[test]
fn a_catalog_others_may_read_is_not_taken() {
    let root = tempfile::tempdir().unwrap();
    write_catalog(root.path(), local_profile(Path::new(r"\\.\pipe\dure-test")));
    assert_eq!(read_catalog(root.path()).unwrap().profiles.len(), 1);
    for_everyone(&root.path().join("backend-profiles.json"));
    let refused = read_catalog(root.path()).unwrap_err();
    assert_eq!(refused.code(), "backend_transport_profile_untrusted");
}

#[test]
fn a_key_file_changed_or_opened_to_others_is_told_from_the_one_selected() {
    let root = tempfile::tempdir().unwrap();
    let paths = write_ssh_reference_fixture(root.path());
    let key = paths["__IDENTITY_A__"].clone();
    let state = || ssh_references::material_identity_with_hook(key.clone(), || {});
    let selected = state().unwrap();
    assert_eq!(state().unwrap(), selected);
    std::fs::write(&key, "another-material\n").unwrap();
    assert_ne!(state().unwrap().state, selected.state);
    for_everyone(&key);
    assert!(state().is_err());
}

#[test]
fn the_record_of_removed_profiles_is_made_private_again() {
    let root = tempfile::tempdir().unwrap();
    let record = root
        .path()
        .join(profile_removals::PROFILE_REMOVALS_DIRECTORY);
    dure_private_files::create_private_directory(&record).unwrap();
    assert!(
        profile_removals::profile_removals(root.path())
            .unwrap()
            .is_empty()
    );
    std::fs::write(record.join("not-a-removal"), json!({}).to_string()).unwrap();
    for_everyone(&record);
    assert!(profile_removals::profile_removals(root.path()).is_err());
    profile_removals::reset_profile_removals(root.path()).unwrap();
    assert!(
        profile_removals::profile_removals(root.path())
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_server_is_refused_with_the_reason() {
    let selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 1,
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let config = RuntimeConfig::default();
    let refused = PersistentConnection::connect(&selected, &config, deadline);
    let refused = refused.await.err().unwrap();
    assert_eq!(refused.code(), "backend_transport_ssh_unavailable");
    assert!(refused.message().contains("can't connect to servers yet"));
}
