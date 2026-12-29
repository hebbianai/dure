use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dure_backend_client::local_stream::{LocalListener, LocalStream};
use dure_private_files::{Entry, create_private_directory};
use tokio::io::AsyncReadExt as _;
use tokio::process::{Child, Command};

use crate::driver::windows::{AppServer, SocketFolder};

/// A Dure folder in the profile, as short as the real one. The temporary
/// folder leaves a socket's path too little room on some machines.
fn home() -> tempfile::TempDir {
    let home = std::env::home_dir().unwrap();
    tempfile::Builder::new()
        .prefix("t")
        .rand_bytes(4)
        .tempdir_in(home)
        .unwrap()
}

/// What a driver leaves that was ended from outside.
fn left(folders: &Path, name: &str) -> PathBuf {
    let folder = folders.join(name);
    create_private_directory(&folder).unwrap();
    create_private_directory(&folder.join("o")).unwrap();
    for file in ["held", "c", "lifecycle.json", "o/s"] {
        fs::write(folder.join(file), "").unwrap();
    }
    folder
}

#[test]
fn a_driver_removes_its_own_folder_and_those_of_drivers_that_were_ended() {
    let home = home();
    let running = SocketFolder::create_in(home.path()).unwrap();
    let folders = running.path().parent().unwrap().to_path_buf();
    assert!(Entry::at(running.path()).unwrap().owner_only());

    let ended = left(&folders, "0123456789ab");
    let with_more = left(&folders, "0123456789ac");
    fs::write(with_more.join("a person's file"), "").unwrap();
    let not_a_drivers = left(&folders, "a folder of a person");
    let being_made = folders.join("0123456789ad");
    create_private_directory(&being_made).unwrap();

    let next = SocketFolder::create_in(home.path()).unwrap();
    let own = next.path().to_path_buf();

    assert!(!ended.exists());
    assert!(with_more.join("a person's file").exists());
    assert!(not_a_drivers.join("held").exists());
    assert!(being_made.exists());
    assert!(running.path().join("held").exists());
    drop(next);
    assert!(!own.exists());
}

/// A program that stands for Codex's server and serves nothing.
fn server(folder: &SocketFolder) -> (Child, AppServer) {
    let mut command = Command::new("cmd.exe");
    command.args(["/d", "/c", "ping -n 60 127.0.0.1 >nul & rem"]);
    folder.start_server(&mut command).unwrap()
}

#[tokio::test]
async fn a_socket_that_codex_does_not_serve_gets_no_byte() {
    let home = home();
    let folder = SocketFolder::create_in(home.path()).unwrap();
    let (_codex, server) = server(&folder);
    assert!(server.connect().await.unwrap().is_none(), "nothing yet");

    let inner = folder.path().join("o");
    create_private_directory(&inner).unwrap();
    // This process runs as the same account, and no driver started it.
    let listener = LocalListener::bind_socket(inner.join("s")).unwrap();
    let refused = server.connect().await.err().unwrap();
    assert!(refused.to_string().ends_with("upstream_socket_unsafe"));

    // Who left may not be known any more; then nothing was read either.
    if let Ok(mut stranger) = listener.accept().await.unwrap().check().await {
        let read = stranger.read(&mut [0]).await;
        assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
    }
}

#[tokio::test]
async fn a_folder_that_others_can_open_is_refused_before_a_connection() {
    let home = home();
    let folder = SocketFolder::create_in(home.path()).unwrap();
    let (_codex, server) = server(&folder);
    let inner = folder.path().join("o");
    create_private_directory(&inner).unwrap();
    let granted = std::process::Command::new("icacls")
        .arg(&inner)
        .args(["/grant", "*S-1-1-0:(OI)(CI)R"])
        .output()
        .unwrap();
    assert!(granted.status.success(), "{granted:?}");
    let listener = LocalListener::bind_socket(inner.join("s")).unwrap();

    let refused = server.connect().await.err().unwrap();

    assert!(refused.to_string().ends_with("upstream_socket_unsafe"));
    let connected = tokio::time::timeout(Duration::from_millis(500), listener.accept()).await;
    assert!(connected.is_err(), "{connected:?}");
}

/// npm's Codex is a script whose program Dure never waits for.
#[tokio::test]
async fn a_folder_goes_although_a_program_of_the_server_still_uses_it() {
    let home = home();
    let folder = SocketFolder::create_in(home.path()).unwrap();
    let path = folder.path().to_path_buf();
    let inner = path.join("o");
    create_private_directory(&inner).unwrap();
    let mut command = Command::new("cmd.exe");
    command.args(["/d", "/c", "ping -n 60 127.0.0.1 >s & rem"]);
    command.current_dir(&inner);
    let (_script, _server) = folder.start_server(&mut command).unwrap();
    let from = Instant::now();
    while !inner.join("s").exists() {
        assert!(from.elapsed() < Duration::from_secs(10), "it never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    drop(folder);

    let left = std::fs::read_dir(&path).map(|left| left.flatten().collect::<Vec<_>>());
    assert!(!path.exists(), "{left:?} {:?}", std::fs::remove_dir(&inner));
}

#[tokio::test]
async fn the_clients_socket_works_in_a_folder_with_a_korean_name() {
    let home = home();
    let korean = home.path().join("홍길동");
    create_private_directory(&korean).unwrap();
    let folder = SocketFolder::create_in(&korean).unwrap();
    let listener = folder.listen().unwrap();

    let _client = LocalStream::connect_socket(folder.clients()).await.unwrap();

    listener.accept().await.unwrap().check().await.unwrap();
}
