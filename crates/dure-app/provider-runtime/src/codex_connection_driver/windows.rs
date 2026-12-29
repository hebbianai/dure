//! Codex's side on Windows. Codex speaks to its clients over an `AF_UNIX`
//! socket and can't use a pipe, so for it alone there is one, in a folder of
//! this account that lasts as long as its driver.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use dure_backend_client::local_stream::{LocalListener, LocalStream};
use dure_private_files::{Entry, create_private_directory, ensure_owner_subdirectory};
use dure_session_runtime::host_command::{application_home_override, application_home_under};
use hebbian_bounded_process::windows_job::{STARTS_WAITING, WindowsJob};
use tokio::process::{Child, Command};

use super::CodexConnectionDriverError as Error;

/// Where the drivers' folders are, in Dure's own. Every byte counts: a
/// socket's whole path has 107.
const FOLDERS: &str = "cx";
/// Open as long as the driver runs, and no other program can open it then.
const HELD: &str = "held";
/// The socket that Codex's terminal connects to.
const CLIENTS: &str = "c";
/// Codex makes this folder itself, and refuses one that is there.
const SERVER_FOLDER: &str = "o";
const SERVER: &str = "s";
/// A folder without [`HELD`] is being made, or its driver died doing so.
const MAKING: Duration = Duration::from_secs(60 * 60);
/// How long the ended programs of a driver may take to let go of its folder.
const LETTING_GO: Duration = Duration::from_secs(3);
/// A socket's longest path.
const LONGEST: usize = 107;

/// The folder of one driver, removed with it. What the driver started in it
/// ends first.
pub(crate) struct SocketFolder {
    path: PathBuf,
    held: Option<File>,
    server: OnceLock<Arc<WindowsJob>>,
}

impl SocketFolder {
    pub(crate) fn create() -> Result<Self, Error> {
        let home = application_home_override(std::env::var_os("DURE_HOME"))
            .or_else(|| std::env::home_dir().map(|home| application_home_under(&home)))
            .ok_or_else(|| Error::new("native_socket_directory_failed"))?;
        Self::create_in(&home)
    }

    pub(crate) fn create_in(home: &Path) -> Result<Self, Error> {
        let failed = || Error::new("native_socket_directory_failed");
        let folders = ensure_owner_subdirectory(home, FOLDERS).map_err(|_| failed())?;
        remove_left(&folders);
        let mut name = [0_u8; 6];
        getrandom::fill(&mut name).map_err(|_| failed())?;
        let name: String = name.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = dunce::simplified(&folders).join(name);
        create_private_directory(&path).map_err(|_| failed())?;
        let mut folder = Self {
            path,
            held: None,
            server: OnceLock::new(),
        };
        if folder.server().as_os_str().len() > LONGEST {
            return Err(Error::new("socket_path_too_long"));
        }
        folder.held = Some(hold(&folder.path, true).map_err(|_| failed())?);
        Ok(folder)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn clients(&self) -> PathBuf {
        self.path.join(CLIENTS)
    }

    fn server(&self) -> PathBuf {
        self.path.join(SERVER_FOLDER).join(SERVER)
    }

    /// Serves [`Self::clients`].
    pub(crate) fn listen(&self) -> Result<LocalListener, Error> {
        LocalListener::bind_socket(self.clients()).map_err(|_| Error::new("endpoint_bind_failed"))
    }

    /// Starts Codex's server with `command`, to listen in this folder.
    pub(crate) fn start_server(&self, command: &mut Command) -> Result<(Child, AppServer), Error> {
        let failed = || Error::new("upstream_launch_failed");
        let path = self.server();
        let processes = WindowsJob::create(None).map_err(|_| failed())?;
        // Dure's backend can be started by a command of the agent's, and goes
        // on after it.
        processes.let_leave_on_request().map_err(|_| failed())?;
        // It waits until it is among them. With a console of its own, what it
        // starts doesn't write into the agent's terminal.
        let child = command
            .creation_flags(STARTS_WAITING)
            .arg("--listen")
            .arg(address(&path))
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| failed())?;
        let process = child.raw_handle().ok_or_else(failed)?;
        // SAFETY: the child owns its handle and outlives the borrow.
        let process = unsafe { std::os::windows::io::BorrowedHandle::borrow_raw(process) };
        processes.assign_waiting(process).map_err(|_| failed())?;
        let processes = Arc::clone(self.server.get_or_init(|| Arc::new(processes)));
        Ok((child, AppServer { path, processes }))
    }
}

impl Drop for SocketFolder {
    fn drop(&mut self) {
        // Codex keeps its folder open until it is gone, also the one that
        // npm's script started.
        let until = Instant::now() + LETTING_GO;
        if let Some(server) = self.server.get() {
            let _ = server.terminate(1);
            let _ = server.wait_empty(LETTING_GO);
        }
        self.held = None;
        remove(&self.path);
        // The job is empty a little before its programs have closed all they
        // had open.
        while self.server.get().is_some() && self.path.exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
            remove(&self.path);
        }
    }
}

/// Starts `executable`, which npm installs as a script for Node.
pub(crate) fn codex(executable: impl AsRef<Path>) -> Result<Command, Error> {
    let path = hebbian_bounded_process::person_launch::search_path();
    let (program, script) =
        dure_provider_adapter::program_files::starting(executable.as_ref(), path.as_deref())
            .map_err(|_| Error::new("upstream_launch_failed"))?;
    let mut command = Command::new(program);
    command.args(script);
    Ok(command)
}

/// How Codex is told a socket.
pub(crate) fn address(socket: &Path) -> String {
    format!("unix://{}", socket.display())
}

/// The server that a driver started, and all that runs in it. It ends with the
/// last of these.
#[derive(Clone)]
pub(crate) struct AppServer {
    path: PathBuf,
    processes: Arc<WindowsJob>,
}

impl AppServer {
    /// A connection to it, once it listens. Nothing was sent yet, and what
    /// answers is a process that the driver started.
    pub(crate) async fn connect(&self) -> Result<Option<LocalStream>, Error> {
        let not_ours = || Error::new("upstream_socket_unsafe");
        let folder = self.path.parent().ok_or_else(not_ours)?;
        match Entry::at(folder) {
            Ok(entry) if entry.metadata().is_dir() && !entry.is_link() && entry.owner_only() => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            _ => return Err(not_ours()),
        }
        let stream = match LocalStream::connect_socket(&self.path).await {
            Ok(stream) => stream,
            // It is there a moment before it listens.
            Err(error) if refused_yet(&error) => return Ok(None),
            Err(_) => return Err(Error::new("upstream_connect_failed")),
        };
        let peer = stream.socket_peer().map_err(|_| not_ours())?;
        match self.processes.holds(peer.process()) {
            Ok(true) => Ok(Some(stream)),
            _ => Err(not_ours()),
        }
    }
}

fn refused_yet(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
    )
}

fn hold(folder: &Path, new: bool) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(new)
        .share_mode(0)
        .open(folder.join(HELD))
}

/// Removes what drivers left that ended without doing so.
fn remove_left(folders: &Path) {
    let Ok(entries) = std::fs::read_dir(folders) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let is_ours = name.len() == 12 && name.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit);
        if is_ours && nobody_holds(&entry.path()) {
            remove(&entry.path());
        }
    }
}

fn nobody_holds(folder: &Path) -> bool {
    let is_own = Entry::at(folder)
        .is_ok_and(|entry| entry.metadata().is_dir() && !entry.is_link() && entry.owner_only());
    if !is_own {
        return false;
    }
    match hold(folder, false) {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => std::fs::metadata(folder)
            .and_then(|metadata| metadata.created())
            .is_ok_and(|made| {
                SystemTime::now()
                    .duration_since(made)
                    .is_ok_and(|age| age > MAKING)
            }),
        Err(_) => false,
    }
}

/// Only what a driver and its Codex make. With anything else the folder stays,
/// and so does [`HELD`], by which the next driver knows that it may try again.
fn remove(folder: &Path) {
    let server = folder.join(SERVER_FOLDER);
    if Entry::at(&server).is_ok_and(|entry| entry.metadata().is_dir() && !entry.is_link()) {
        let _ = std::fs::remove_file(server.join(SERVER));
        let _ = std::fs::remove_dir(&server);
    }
    for file in [CLIENTS, super::native::diagnostics::FILE] {
        let _ = std::fs::remove_file(folder.join(file));
    }
    let only_held = std::fs::read_dir(folder)
        .is_ok_and(|entries| entries.flatten().all(|entry| entry.file_name() == HELD));
    if only_held {
        let _ = std::fs::remove_file(folder.join(HELD));
        let _ = std::fs::remove_dir(folder);
    }
}
