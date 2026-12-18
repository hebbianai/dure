//! Files handed to a Windows terminal that runs a real `ssh.exe` (#2469).

use super::{send_shell_command, wait_for_child_process, wait_for_process_generation_exit};
use hmux_client::{
    LocalSessionCatalog, SessionSelector, StandaloneSessionCreator, session_files::route_files,
};
use hmux_runtime_contract::StandaloneCreateRequest;
use std::io;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

/// A server that takes a connection and never answers, so `ssh.exe` stays
/// connected until the test drops the connection.
struct SilentServer(TcpListener);

impl SilentServer {
    fn start() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self(listener)
    }

    fn ssh_command(&self) -> String {
        let port = self.0.local_addr().unwrap().port();
        format!("ssh.exe -F none -o ConnectTimeout=60 -p {port} nobody@127.0.0.1")
    }

    fn accept(&self) -> TcpStream {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match self.0.accept() {
                Ok((connection, _)) => return connection,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "ssh.exe never connected");
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => panic!("accept ssh.exe's connection: {error}"),
            }
        }
    }
}

#[test]
fn files_are_refused_only_while_ssh_runs_in_the_terminal() {
    let state = tempfile::tempdir().unwrap();
    let discovery_root = state.path().join("discovery");
    let mut created = StandaloneSessionCreator::new(env!("CARGO_BIN_EXE_hmux-runtime"))
        .with_discovery_root(&discovery_root)
        .create(
            StandaloneCreateRequest::new(
                state.path().canonicalize().unwrap(),
                Some("windows-session-files".into()),
                Vec::new(),
                24,
                80,
            )
            .unwrap(),
        )
        .unwrap();
    let session = created.session().clone();
    let descriptor = session.descriptor().clone();
    let shell = descriptor.provider_process.process_id;
    let mut controller = created.connect_controller().unwrap();

    let catalog = LocalSessionCatalog::new(&discovery_root);
    let selector = SessionSelector::new(
        descriptor.session_id.clone(),
        Some(descriptor.workspace_id.clone()),
    );
    let picture = state.path().join("picture.png");
    std::fs::write(&picture, b"picture").unwrap();
    let paths = vec![picture.to_string_lossy().into_owned()];
    let route =
        |terminal_epoch: &str| route_files(&catalog, &selector, terminal_epoch, paths.clone());

    assert_eq!(route(&descriptor.terminal_epoch), Ok(paths.clone()));
    assert_eq!(
        route("another-terminal-epoch"),
        Err("session_file_session_changed".into())
    );

    let server = SilentServer::start();
    let ssh = server.ssh_command();

    // Started from the terminal, yet with a console of its own.
    send_shell_command(
        &mut controller,
        format!("start \"\" /min {ssh}\r\n").as_bytes(),
    );
    let elsewhere = wait_for_child_process(shell, "ssh.exe");
    let connection = server.accept();
    assert_eq!(route(&descriptor.terminal_epoch), Ok(paths.clone()));
    drop(connection);
    wait_for_process_generation_exit(elsewhere);

    // In the terminal, below another shell there.
    send_shell_command(
        &mut controller,
        format!("cmd.exe /D /C {ssh}\r\n").as_bytes(),
    );
    let inner_shell = wait_for_child_process(shell, "cmd.exe");
    let in_terminal = wait_for_child_process(inner_shell.process_id, "ssh.exe");
    let connection = server.accept();
    assert_eq!(
        route(&descriptor.terminal_epoch),
        Err("session_file_ssh_transfer_unsupported".into())
    );
    drop(connection);
    wait_for_process_generation_exit(in_terminal);
    assert_eq!(route(&descriptor.terminal_epoch), Ok(paths.clone()));

    controller.detach().unwrap();
    session
        .terminate_standalone(&catalog, Duration::from_secs(5))
        .unwrap();
}
