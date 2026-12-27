//! One local process a caller holds on to, so that what it checks about the
//! process and what it signals are the same process, never another one that
//! got its PID later.
//!
//! Linux holds a pidfd, which keeps naming the process it was opened on.
//! macOS names a process by the unique ID the kernel never gives out again,
//! and its signal checks that identity as it delivers. A platform with neither
//! holds nothing: there is no fallback to a signal by PID.

use std::io;
use std::path::Path;

use crate::ProcessDescriptor;
use crate::legacy_terminate::{exact_local_process_generation, exact_process_start_unix_ms};

/// A file, wherever it is named: its device and inode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalFileIdentity {
    pub device: u64,
    pub inode: u64,
}

impl LocalFileIdentity {
    /// The file at `path` now, following links.
    pub fn at(path: &Path) -> io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::metadata(path)?;
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
}

/// The users a process runs as.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalProcessOwner {
    pub real_user: u32,
    pub effective_user: u32,
}

/// What a process's open sockets say about one path a Unix socket was bound
/// to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct SocketsAt {
    /// It listens there.
    pub(crate) listens: bool,
    /// One of them is named by the path: the socket it listens on there, or
    /// a connection that socket accepted, which keeps the name for as long
    /// as it is open.
    pub(crate) named: bool,
    /// Nothing says of one of them whether it is a Unix socket and which, or
    /// the open files kept changing while they were read.
    pub(crate) unread: bool,
}

/// How often a process's open files are read before the answer is that they
/// keep changing.
const SOCKET_READINGS: usize = 4;

/// Reads them of the process that has `process_id` now, by the path as it
/// was bound, whether or not `path` leads there from here. A file closed
/// while they were read may have been a socket, so they are read again. A
/// caller that means one exact process checks its generation around this.
pub(crate) fn sockets_at(process_id: u32, path: &Path) -> io::Result<SocketsAt> {
    let (mut found, mut whole) = platform::read_sockets(process_id, path)?;
    for _ in 1..SOCKET_READINGS {
        if whole {
            break;
        }
        (found, whole) = platform::read_sockets(process_id, path)?;
    }
    found.unread |= !whole;
    Ok(found)
}

pub struct HeldLocalProcess {
    process: ProcessDescriptor,
    handle: platform::Handle,
}

impl HeldLocalProcess {
    /// Holds the process that has `process_id` now. Every read below is by
    /// PID, so a caller that has read what it needs asks [`Self::is_current`]
    /// last: while the held process is there, nothing else has its PID.
    pub fn hold(process_id: u32) -> io::Result<Self> {
        let handle = platform::Handle::open(process_id)?;
        let process = exact_local_process_generation(process_id).map_err(io::Error::other)?;
        let held = Self { process, handle };
        if held.is_current()? {
            Ok(held)
        } else {
            Err(io::Error::other("the process ended while it was read"))
        }
    }

    pub fn process_id(&self) -> u32 {
        self.process.process_id
    }

    /// The kernel's own identity of when this process started. No other
    /// process on this computer ever has it.
    pub fn start_marker(&self) -> &str {
        &self.process.start_marker
    }

    /// Whether the held process still has its PID. One that exited and was
    /// not reaped yet still does on Linux.
    pub fn is_current(&self) -> io::Result<bool> {
        self.handle.is_current(&self.process)
    }

    /// When the kernel started it, by the wall clock.
    pub fn started_at_unix_ms(&self) -> io::Result<u64> {
        exact_process_start_unix_ms(&self.process).map_err(io::Error::other)
    }

    pub fn owner(&self) -> io::Result<LocalProcessOwner> {
        platform::owner(self.process_id())
    }

    /// The file its main program is mapped from, which is the file it was
    /// started from even when another one has that path now.
    pub fn executable(&self) -> io::Result<LocalFileIdentity> {
        platform::executable(self.process_id())
    }

    /// Whether it has `file` open itself. An open file that can't be read is
    /// an error, never a no.
    pub fn has_open(&self, file: LocalFileIdentity) -> io::Result<bool> {
        platform::has_open(self.process_id(), file)
    }

    /// Whether it still has a Unix socket open that it listens on at `path`,
    /// as it was bound, whether or not `path` leads there from here.
    pub fn listens_at(&self, path: &Path) -> io::Result<bool> {
        sockets_at(self.process_id(), path).map(|sockets| sockets.listens)
    }

    /// Delivers `signal` to this process alone. False when it has ended.
    pub fn signal(&self, signal: libc::c_int) -> io::Result<bool> {
        self.handle.signal(&self.process, signal)
    }
}

#[cfg(target_os = "linux")]
mod socket_diagnostics;

#[cfg(target_os = "linux")]
mod platform {
    use super::socket_diagnostics::SocketDiagnostics;
    use super::{LocalFileIdentity, LocalProcessOwner, SocketsAt};
    use crate::ProcessDescriptor;
    use std::collections::HashMap;
    use std::fmt::Display;
    use std::fs;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::{Path, PathBuf};

    const MAX_OPEN_FILES: usize = 65_536;

    /// A pidfd, close-on-exec as the kernel opens every one.
    pub(super) struct Handle(OwnedFd);

    impl Handle {
        pub(super) fn open(process_id: u32) -> io::Result<Self> {
            let process = libc::pid_t::try_from(process_id)
                .ok()
                .filter(|process| *process > 1)
                .ok_or_else(|| io::Error::other("process id is not signal-safe"))?;
            // SAFETY: pidfd_open takes two integers and returns a new
            // descriptor or -1.
            let descriptor = unsafe { libc::syscall(libc::SYS_pidfd_open, process, 0) };
            if descriptor < 0 {
                return Err(io::Error::last_os_error());
            }
            let descriptor = libc::c_int::try_from(descriptor)
                .map_err(|_| io::Error::other("process handle is out of range"))?;
            // SAFETY: the kernel just returned this descriptor, and nothing
            // else owns it.
            Ok(Self(unsafe { OwnedFd::from_raw_fd(descriptor) }))
        }

        pub(super) fn is_current(&self, process: &ProcessDescriptor) -> io::Result<bool> {
            self.signal(process, 0)
        }

        pub(super) fn signal(
            &self,
            _process: &ProcessDescriptor,
            signal: libc::c_int,
        ) -> io::Result<bool> {
            // SAFETY: the descriptor is an open pidfd, and a null siginfo
            // makes the kernel fill in what kill() would.
            let result = unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    self.0.as_raw_fd(),
                    signal,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                )
            };
            if result == 0 {
                return Ok(true);
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                Ok(false)
            } else {
                Err(error)
            }
        }
    }

    pub(super) fn owner(process_id: u32) -> io::Result<LocalProcessOwner> {
        let status = fs::read_to_string(format!("/proc/{process_id}/status"))?;
        let mut users = status
            .lines()
            .find_map(|line| line.strip_prefix("Uid:"))
            .ok_or_else(|| io::Error::other("process status names no user"))?
            .split_whitespace()
            .map(|user| user.parse::<u32>().map_err(io::Error::other));
        let mut user = || {
            users
                .next()
                .unwrap_or_else(|| Err(io::Error::other("process status names no user")))
        };
        Ok(LocalProcessOwner {
            real_user: user()?,
            effective_user: user()?,
        })
    }

    pub(super) fn executable(process_id: u32) -> io::Result<LocalFileIdentity> {
        // The link leads to the mapped file itself, also once it is deleted.
        LocalFileIdentity::at(Path::new(&format!("/proc/{process_id}/exe")))
    }

    pub(super) fn has_open(process_id: u32, file: LocalFileIdentity) -> io::Result<bool> {
        for (index, entry) in fs::read_dir(format!("/proc/{process_id}/fd"))?.enumerate() {
            if index >= MAX_OPEN_FILES {
                return Err(io::Error::other("the process has too many open files"));
            }
            match LocalFileIdentity::at(&entry?.path()) {
                Ok(open) if open == file => return Ok(true),
                Ok(_) => {}
                // Closed since the folder was listed.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(false)
    }

    /// A Unix socket as the table of its network namespace shows it.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct TableSocket<'a> {
        listens: bool,
        /// The path it was bound to, or its listener was; none when unbound.
        name: Option<&'a str>,
    }

    /// `/proc/<process>/net/unix` names every Unix socket of that process's
    /// own network namespace with its flags, its inode and the path it was
    /// bound to. `thread-self` is this thread.
    fn socket_table(process: &dyn Display) -> io::Result<String> {
        let table = fs::read(format!("/proc/{process}/net/unix"))?;
        Ok(String::from_utf8_lossy(&table).into_owned())
    }

    /// The table's sockets by inode, None for an inode that more than one
    /// line has. A line is `Num RefCount Protocol Flags Type St Inode`, then
    /// one space and the name when the socket has one. The kernel gives a
    /// socket one line, so only an inode's single line says what that socket
    /// is.
    fn table_sockets(table: &str) -> HashMap<&str, Option<TableSocket<'_>>> {
        const ACCEPTS_CONNECTIONS: u32 = 0x0001_0000;
        fn field<'a>(rest: &mut &'a str) -> Option<&'a str> {
            let from = rest.trim_start_matches(' ');
            let (field, after) = from.split_at(from.find(' ').unwrap_or(from.len()));
            *rest = after;
            (!field.is_empty()).then_some(field)
        }
        fn row(line: &str) -> Option<(&str, TableSocket<'_>)> {
            let mut rest = line;
            for _ in 0..3 {
                field(&mut rest)?;
            }
            let flags = u32::from_str_radix(field(&mut rest)?, 16).ok()?;
            for _ in 0..2 {
                field(&mut rest)?;
            }
            let inode = field(&mut rest)?;
            let socket = TableSocket {
                listens: flags & ACCEPTS_CONNECTIONS != 0,
                name: rest.strip_prefix(' ').filter(|name| !name.is_empty()),
            };
            Some((inode, socket))
        }
        let mut sockets = HashMap::new();
        for (inode, socket) in table.lines().filter_map(row) {
            sockets
                .entry(inode)
                .and_modify(|seen| *seen = None)
                .or_insert(Some(socket));
        }
        sockets
    }

    /// The inode of the socket this open file of a process is, or None for
    /// another kind of file.
    fn open_socket(file: &Path) -> io::Result<Option<String>> {
        Ok(fs::read_link(file)?
            .to_str()
            .and_then(|open| open.strip_prefix("socket:[")?.strip_suffix(']'))
            .map(str::to_owned))
    }

    /// Who says what the Unix sockets of this network namespace are.
    enum Reader {
        /// The kernel, asked about each socket by itself.
        Kernel(SocketDiagnostics),
        /// The table of every Unix socket in the namespace, which shows each
        /// name as it was bound: where the kernel has no diagnostics for
        /// Unix sockets, or keeps this process from them.
        Table,
    }

    impl Reader {
        fn new() -> io::Result<Self> {
            Ok(SocketDiagnostics::open()?.map_or(Self::Table, Self::Kernel))
        }
    }

    /// Whether the process is in another network namespace than this thread.
    /// One that is just ending has none, which is an error.
    fn is_elsewhere(process_id: u32) -> io::Result<bool> {
        let namespace = |process: &dyn Display| {
            LocalFileIdentity::at(Path::new(&format!("/proc/{process}/ns/net")))
        };
        Ok(namespace(&process_id)? != namespace(&"thread-self")?)
    }

    /// What a reader says of one Unix socket and one path.
    #[derive(Clone, Copy)]
    struct SocketAt {
        /// The path is its name.
        named: bool,
        listens: bool,
    }

    /// Each of the listed sockets as the kernel answers for it, None for one
    /// that is no Unix socket of this namespace.
    fn kernel_sockets(
        mut kernel: SocketDiagnostics,
        open: &[(PathBuf, String)],
        path: &Path,
    ) -> io::Result<Vec<Option<SocketAt>>> {
        let inodes = open
            .iter()
            .map(|(_, inode)| {
                let unasked = || io::Error::other("the kernel cannot be asked about this inode");
                inode.parse::<u32>().map_err(|_| unasked())
            })
            .collect::<io::Result<Vec<_>>>()?;
        let sockets = kernel.sockets(&inodes)?.into_iter().map(|socket| {
            socket.map(|socket| SocketAt {
                named: socket.is_named(path),
                listens: socket.listens,
            })
        });
        Ok(sockets.collect())
    }

    /// Each of the listed sockets as the table of `process`'s network
    /// namespace shows it, None for one that has no line. The table is read
    /// after they were listed, so it has the line of every Unix socket of
    /// that namespace among them that is still open.
    fn table_sockets_at(
        process: &dyn Display,
        open: &[(PathBuf, String)],
        path: &Path,
    ) -> io::Result<Vec<Option<SocketAt>>> {
        let path = path
            .to_str()
            // The table gives a socket one line, so it shows no such path.
            .filter(|path| !path.contains('\n'))
            .ok_or_else(|| io::Error::other("the socket table cannot show this path"))?;
        let table = socket_table(process)?;
        let sockets = table_sockets(&table);
        let socket = |(_, inode): &(PathBuf, String)| match sockets.get(inode.as_str()) {
            Some(Some(socket)) => Ok(Some(SocketAt {
                named: socket.name == Some(path),
                listens: socket.listens,
            })),
            Some(None) => Err(io::Error::other(
                "the socket table has more than one line for a socket",
            )),
            None => Ok(None),
        };
        open.iter().map(socket).collect()
    }

    /// One reading, and whether no file was closed while it was made. The
    /// process's open files say which sockets are its own, and the reader
    /// says what each of them is.
    pub(super) fn read_sockets(process_id: u32, path: &Path) -> io::Result<(SocketsAt, bool)> {
        let closed = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
        let mut found = SocketsAt::default();
        let mut whole = true;
        let mut open = Vec::new();
        for (index, entry) in fs::read_dir(format!("/proc/{process_id}/fd"))?.enumerate() {
            if index >= MAX_OPEN_FILES {
                return Err(io::Error::other("the process has too many open files"));
            }
            let file = entry?.path();
            match open_socket(&file) {
                Ok(Some(inode)) => open.push((file, inode)),
                Ok(None) => {}
                Err(error) if closed(&error) => whole = false,
                Err(error) => return Err(error),
            }
        }
        // Asked for after the files were listed, also of a process without
        // sockets: one that is just ending lists no files, and only this
        // says that it cannot be read.
        let elsewhere = is_elsewhere(process_id)?;
        let here = match Reader::new()? {
            Reader::Kernel(kernel) => kernel_sockets(kernel, &open, path)?,
            Reader::Table => table_sockets_at(&"thread-self", &open, path)?,
        };
        // A process in another network namespace can hold sockets of that
        // one too, which only the table of its own namespace shows.
        let there = if elsewhere {
            table_sockets_at(&process_id, &open, path)?
        } else {
            vec![None; open.len()]
        };
        for (((file, inode), here), there) in open.iter().zip(here).zip(there) {
            let socket = match (here, there) {
                (Some(_), Some(_)) => {
                    return Err(io::Error::other(
                        "the process's network namespace and this one both show a socket with this inode",
                    ));
                }
                (here, there) => here.or(there),
            };
            match socket {
                Some(socket) if socket.named => {
                    found.named = true;
                    found.listens |= socket.listens;
                }
                Some(_) => {}
                // It is no Unix socket of a namespace that was asked, unless
                // it was closed since it was listed.
                None => match open_socket(file) {
                    Ok(still) if still.as_deref() == Some(inode.as_str()) => found.unread = true,
                    Ok(_) => whole = false,
                    Err(error) if closed(&error) => whole = false,
                    Err(error) => return Err(error),
                },
            }
        }
        Ok((found, whole))
    }

    #[cfg(test)]
    mod tests {
        use super::{
            Reader, TableSocket, is_elsewhere, open_socket, read_sockets, socket_table,
            table_sockets,
        };
        use crate::held_process::SocketsAt;
        use crate::held_process::tests::{holding, shows};
        use crate::state_wait::STATE_WAIT;
        use std::os::fd::AsRawFd;
        use std::path::Path;
        use std::process::Command;
        use std::time::{Duration, Instant};

        /// Set for a run on a kernel that has no diagnostics for Unix
        /// sockets: there the table must answer, and nowhere else.
        const NO_DIAGNOSTICS: &str = "HMUX_TEST_KERNEL_WITHOUT_SOCKET_DIAGNOSTICS";

        #[test]
        fn the_kernel_answers_wherever_it_can_be_asked() {
            let table = matches!(Reader::new().unwrap(), Reader::Table);
            assert_eq!(
                table,
                std::env::var_os(NO_DIAGNOSTICS).is_some(),
                "the table answers only on a kernel that {NO_DIAGNOSTICS} names"
            );
        }

        #[test]
        fn the_name_of_another_socket_changes_nothing_about_a_process() {
            use std::os::linux::net::SocketAddrExt;
            use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};

            if std::env::var_os(NO_DIAGNOSTICS).is_some() {
                // The table shows a name as it was bound.
                return;
            }
            let folder = tempfile::tempdir_in("/tmp").unwrap();
            let path = folder.path().join("socket");
            let listener = UnixListener::bind(&path).unwrap();
            let asking = UnixStream::connect(&path).unwrap();
            let internet =
                socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None).unwrap();
            let inode = |socket: &dyn AsRawFd| {
                let file = format!("/proc/self/fd/{}", socket.as_raw_fd());
                open_socket(Path::new(&file)).unwrap().unwrap()
            };
            // Three more sockets, each bound to a name that holds a line of
            // the table: the listener as a socket without a name that does
            // not listen, and the other two as listening at the path.
            let line = |flags: &str, inode: String, name: &str| {
                format!("0000000000000000: 00000002 00000000 {flags} 0001 01 {inode}{name}")
            };
            let at_path = format!(" {}", path.display());
            let lines = [
                line("00000000", inode(&listener), ""),
                line("00010000", inode(&asking), &at_path),
                line("00010000", inode(&internet), &at_path),
            ];
            let _bound: Vec<UnixListener> = lines
                .iter()
                .map(|line| {
                    let name = SocketAddr::from_abstract_name(format!("x\n{line}")).unwrap();
                    UnixListener::bind_addr(&name).unwrap()
                })
                .collect();
            let table = socket_table(&std::process::id()).unwrap();
            for line in &lines {
                assert!(table.contains(&format!("\n{line}\n")), "no line {line:?}");
            }

            let mut listening = holding(listener.into());
            let mut asking = holding(asking.into());
            let mut internet = holding(internet.into());
            shows(
                &listening,
                &path,
                SocketsAt {
                    listens: true,
                    named: true,
                    unread: false,
                },
            );
            shows(&asking, &path, SocketsAt::default());
            shows(
                &internet,
                &path,
                SocketsAt {
                    unread: true,
                    ..SocketsAt::default()
                },
            );
            for child in [&mut listening, &mut asking, &mut internet] {
                child.kill().unwrap();
                child.wait().unwrap();
            }
        }

        /// A process in another network namespace, with one socket that was
        /// made in this test's namespace and one that it made in its own.
        /// What answers for this namespace says what the first is, and the
        /// table of the process's namespace what the second is. Where a
        /// process may not make a namespace, nothing is checked.
        #[test]
        fn a_process_in_another_network_namespace_is_asked_about_here_and_in_its_own_table() {
            use std::os::unix::ffi::OsStrExt;
            use std::os::unix::net::UnixListener;
            use std::os::unix::process::CommandExt;

            let folder = tempfile::tempdir_in("/tmp").unwrap();
            let (here, there) = (folder.path().join("here"), folder.path().join("there"));
            let listener = UnixListener::bind(&here).unwrap();
            // SAFETY: sockaddr_un is plain integers, for which zero is a
            // value.
            let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
            address.sun_family = libc::AF_UNIX as libc::sa_family_t;
            for (to, from) in address
                .sun_path
                .iter_mut()
                .zip(there.as_os_str().as_bytes())
            {
                *to = *from as libc::c_char;
            }
            let mut command = Command::new("/bin/sleep");
            command
                .arg("60")
                .stdin(std::os::fd::OwnedFd::from(listener))
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            // SAFETY: only system calls, which a process may make between
            // fork and exec. The socket it makes stays open in the program.
            unsafe {
                command.pre_exec(move || {
                    if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    // A socket that could not be made is one the test misses.
                    let length = size_of::<libc::sockaddr_un>() as libc::socklen_t;
                    let socket = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
                    libc::bind(socket, (&raw const address).cast(), length);
                    libc::listen(socket, 1);
                    Ok(())
                });
            }
            let Ok(mut child) = command.spawn() else {
                eprintln!("not checked: this process may not make a network namespace");
                return;
            };
            assert!(is_elsewhere(child.id()).unwrap());
            let listens = SocketsAt {
                listens: true,
                named: true,
                unread: false,
            };
            shows(&child, &here, listens);
            shows(&child, &there, listens);
            child.kill().unwrap();
            child.wait().unwrap();
        }

        #[test]
        fn a_process_that_ended_is_an_error_and_never_one_without_sockets() {
            let mut child = Command::new("/usr/bin/true").spawn().unwrap();
            // Ended, and still there until it is waited for.
            let ended = || {
                let stat = std::fs::read_to_string(format!("/proc/{}/stat", child.id())).unwrap();
                stat.rsplit(')')
                    .next()
                    .unwrap()
                    .trim_start()
                    .starts_with('Z')
            };
            let deadline = Instant::now() + STATE_WAIT;
            while !ended() {
                assert!(Instant::now() < deadline, "the process did not end");
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(read_sockets(child.id(), Path::new("/run/socket")).is_err());
            child.wait().unwrap();
        }

        #[test]
        fn only_the_single_line_of_an_inode_says_what_the_socket_is() {
            let sockets = table_sockets(
                "Num       RefCount Protocol Flags    Type St Inode Path\n\
                 0000000000000000: 00000002 00000000 00010000 0001 01 41234 /run/a socket\n\
                 0000000000000000: 00000003 00000000 00000000 0001 03 41235\n\
                 0000000000000000: 00000003 00000000 00000000 0001 03 41236 /run/a socket\n\
                 0000000000000000: 00000002 00000000 00000000 0001 01 41236\n",
            );
            let listener = TableSocket {
                listens: true,
                name: Some("/run/a socket"),
            };
            let unbound = TableSocket {
                listens: false,
                name: None,
            };
            assert_eq!(sockets.get("41234"), Some(&Some(listener)));
            assert_eq!(sockets.get("41235"), Some(&Some(unbound)));
            assert_eq!(sockets.get("41236"), Some(&None));
            assert_eq!(sockets.len(), 3);
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{LocalFileIdentity, LocalProcessOwner, SocketsAt};
    use crate::ProcessDescriptor;
    use crate::legacy_terminate::{exact_generation_is_current, signal_exact_generation};
    use std::io;
    use std::mem::{MaybeUninit, offset_of, size_of};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    const PROC_PIDREGIONPATHINFO: libc::c_int = 8;
    const PROC_PIDFDVNODEINFO: libc::c_int = 1;
    const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
    const SOCKINFO_UN: i32 = 3;
    const MAX_REGIONS: usize = 4_096;
    const MAX_OPEN_FILES: usize = 65_536;

    /// XNU's `proc_regioninfo`, `proc_regionwithpathinfo`, `proc_fileinfo`,
    /// `vnode_fdinfo` and `socket_fdinfo` (bsd/sys/proc_info.h), which libc
    /// does not name. Fields nothing here reads are left as bytes.
    #[repr(C)]
    struct RegionInfo {
        protection: u32,
        max_protection: u32,
        inheritance: u32,
        flags: u32,
        offset: u64,
        usage: [u32; 14],
        address: u64,
        size: u64,
    }
    #[repr(C)]
    struct RegionWithPath {
        region: RegionInfo,
        file: libc::vnode_info_path,
    }
    #[repr(C)]
    struct FileInfo {
        open_flags: u32,
        status: u32,
        offset: libc::off_t,
        kind: i32,
        guard_flags: u32,
    }
    #[repr(C)]
    struct VnodeDescriptor {
        file: FileInfo,
        vnode: libc::vnode_info,
    }
    #[repr(C)]
    struct SocketDescriptor {
        file: FileInfo,
        before_family: [u8; 160],
        family: i32,
        options: i16,
        before_kind: [u8; 66],
        kind: i32,
        before_address: [u8; 20],
        /// Of a Unix socket, the address it was bound to.
        address: libc::sockaddr_un,
        rest: [u8; 406],
    }
    const _: [(); 792] = [(); size_of::<SocketDescriptor>()];
    const _: [(); 184] = [(); offset_of!(SocketDescriptor, family)];
    const _: [(); 188] = [(); offset_of!(SocketDescriptor, options)];
    const _: [(); 256] = [(); offset_of!(SocketDescriptor, kind)];
    const _: [(); 280] = [(); offset_of!(SocketDescriptor, address)];
    const _: [(); 96] = [(); size_of::<RegionInfo>()];
    const _: [(); 1272] = [(); size_of::<RegionWithPath>()];
    const _: [(); 24] = [(); size_of::<FileInfo>()];
    const _: [(); 176] = [(); size_of::<VnodeDescriptor>()];

    /// The process's unique ID is all the handle there is.
    pub(super) struct Handle;

    impl Handle {
        pub(super) fn open(process_id: u32) -> io::Result<Self> {
            checked(process_id).map(|_| Self)
        }

        pub(super) fn is_current(&self, process: &ProcessDescriptor) -> io::Result<bool> {
            exact_generation_is_current(process)
        }

        pub(super) fn signal(
            &self,
            process: &ProcessDescriptor,
            signal: libc::c_int,
        ) -> io::Result<bool> {
            signal_exact_generation(process, signal)
        }
    }

    fn checked(process_id: u32) -> io::Result<libc::pid_t> {
        libc::pid_t::try_from(process_id)
            .ok()
            .filter(|process| *process > 1)
            .ok_or_else(|| io::Error::other("process id is not signal-safe"))
    }

    /// `device` as `MetadataExt::dev` gives it.
    fn identity(stat: &libc::vinfo_stat) -> LocalFileIdentity {
        LocalFileIdentity {
            device: stat.vst_dev as i32 as u64,
            inode: stat.vst_ino,
        }
    }

    /// One `T` that `flavor` fills whole for the process.
    fn process_info<T>(process: libc::pid_t, flavor: libc::c_int, argument: u64) -> io::Result<T> {
        let size = libc::c_int::try_from(size_of::<T>())
            .map_err(|_| io::Error::other("process info buffer is too large"))?;
        let mut info = MaybeUninit::<T>::zeroed();
        // SAFETY: `info` is writable for `size` bytes, and only an answer
        // that filled all of it is read.
        let written = unsafe {
            libc::proc_pidinfo(process, flavor, argument, info.as_mut_ptr().cast(), size)
        };
        if written != size {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the kernel filled the whole structure.
        Ok(unsafe { info.assume_init() })
    }

    pub(super) fn owner(process_id: u32) -> io::Result<LocalProcessOwner> {
        let info: libc::proc_bsdinfo =
            process_info(checked(process_id)?, libc::PROC_PIDTBSDINFO, 0)?;
        Ok(LocalProcessOwner {
            real_user: info.pbi_ruid,
            effective_user: info.pbi_uid,
        })
    }

    /// The kernel maps the main program below everything else a process maps
    /// from a file, so the first file-backed region is it.
    pub(super) fn executable(process_id: u32) -> io::Result<LocalFileIdentity> {
        let process = checked(process_id)?;
        let mut address = 0;
        for _ in 0..MAX_REGIONS {
            let found: RegionWithPath = process_info(process, PROC_PIDREGIONPATHINFO, address)?;
            let stat = &found.file.vip_vi.vi_stat;
            if stat.vst_ino != 0 {
                return if found.region.protection & libc::PROT_EXEC as u32 != 0 {
                    Ok(identity(stat))
                } else {
                    Err(io::Error::other("the process maps no program first"))
                };
            }
            address = found
                .region
                .address
                .checked_add(found.region.size)
                .filter(|next| *next > address)
                .ok_or_else(|| io::Error::other("the process's memory map is malformed"))?;
        }
        Err(io::Error::other("the process maps no program"))
    }

    /// What `flavor` says of one open file, or None once it is closed.
    fn open_file_info<T>(
        process: libc::pid_t,
        file: i32,
        flavor: libc::c_int,
    ) -> io::Result<Option<T>> {
        let size = libc::c_int::try_from(size_of::<T>())
            .map_err(|_| io::Error::other("open file buffer is too large"))?;
        let mut info = MaybeUninit::<T>::zeroed();
        // SAFETY: `info` is writable for `size` bytes, and only an answer
        // that filled all of it is read.
        let written =
            unsafe { libc::proc_pidfdinfo(process, file, flavor, info.as_mut_ptr().cast(), size) };
        if written != size {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(libc::EBADF) {
                Ok(None)
            } else {
                Err(error)
            };
        }
        // SAFETY: the kernel filled the whole structure.
        Ok(Some(unsafe { info.assume_init() }))
    }

    pub(super) fn has_open(process_id: u32, file: LocalFileIdentity) -> io::Result<bool> {
        let process = checked(process_id)?;
        for open in open_files(process)? {
            if open.proc_fdtype != libc::PROX_FDTYPE_VNODE as u32 {
                continue;
            }
            if open_file_info::<VnodeDescriptor>(process, open.proc_fd, PROC_PIDFDVNODEINFO)?
                .is_some_and(|open| identity(&open.vnode.vi_stat) == file)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// One reading, and whether no socket was closed while it was made. The
    /// kernel says of each open socket its address family, whether it accepts
    /// connections and, of a Unix socket, the path it was bound to or its
    /// listener was. A socket of another family has no such path: a process
    /// can have one it never opened, since macOS looks names up over a kernel
    /// control socket that the programs started meanwhile inherit.
    pub(super) fn read_sockets(process_id: u32, path: &Path) -> io::Result<(SocketsAt, bool)> {
        let process = checked(process_id)?;
        let mut found = SocketsAt::default();
        let mut whole = true;
        for open in open_files(process)? {
            if open.proc_fdtype != libc::PROX_FDTYPE_SOCKET as u32 {
                continue;
            }
            let Some(socket) =
                open_file_info::<SocketDescriptor>(process, open.proc_fd, PROC_PIDFDSOCKETINFO)?
            else {
                // Closed since the files were listed.
                whole = false;
                continue;
            };
            if !matches!(socket.family, libc::AF_UNSPEC | libc::AF_UNIX) {
                continue;
            }
            if socket.kind != SOCKINFO_UN {
                found.unread = true;
                continue;
            }
            // An unbound socket has no address.
            if i32::from(socket.address.sun_family) != libc::AF_UNIX {
                continue;
            }
            // SAFETY: any bytes are valid to read as bytes.
            let bound = unsafe {
                std::slice::from_raw_parts(
                    socket.address.sun_path.as_ptr().cast::<u8>(),
                    socket.address.sun_path.len(),
                )
            };
            let bound = bound.split(|byte| *byte == 0).next().unwrap_or(bound);
            if bound == path.as_os_str().as_bytes() {
                found.named = true;
                found.listens |= i32::from(socket.options) & libc::SO_ACCEPTCONN != 0;
            }
        }
        Ok((found, whole))
    }

    /// The files a process has open, all of them or an error.
    fn open_files(process: libc::pid_t) -> io::Result<Vec<libc::proc_fdinfo>> {
        let record = size_of::<libc::proc_fdinfo>();
        let mut capacity = 256;
        while capacity <= MAX_OPEN_FILES {
            let mut files = Vec::<libc::proc_fdinfo>::with_capacity(capacity);
            let bytes = libc::c_int::try_from(capacity * record)
                .map_err(|_| io::Error::other("open file list is too large"))?;
            // SAFETY: `files` is writable for `bytes` bytes.
            let written = unsafe {
                libc::proc_pidinfo(
                    process,
                    libc::PROC_PIDLISTFDS,
                    0,
                    files.as_mut_ptr().cast(),
                    bytes,
                )
            };
            let written = usize::try_from(written)
                .ok()
                .filter(|written| *written > 0 && written % record == 0)
                .ok_or_else(io::Error::last_os_error)?;
            // A full buffer may have been cut short.
            if written / record < capacity {
                // SAFETY: the kernel filled this many whole records.
                unsafe { files.set_len(written / record) };
                return Ok(files);
            }
            capacity *= 2;
        }
        Err(io::Error::other("the process has too many open files"))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    use super::{LocalFileIdentity, LocalProcessOwner, SocketsAt};
    use crate::ProcessDescriptor;
    use std::io;
    use std::path::Path;

    fn unsupported<T>() -> io::Result<T> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    /// Never made: `open` refuses here.
    pub(super) struct Handle;

    impl Handle {
        pub(super) fn open(_process_id: u32) -> io::Result<Self> {
            unsupported()
        }

        pub(super) fn is_current(&self, _process: &ProcessDescriptor) -> io::Result<bool> {
            unsupported()
        }

        pub(super) fn signal(
            &self,
            _process: &ProcessDescriptor,
            _signal: libc::c_int,
        ) -> io::Result<bool> {
            unsupported()
        }
    }

    pub(super) fn owner(_process_id: u32) -> io::Result<LocalProcessOwner> {
        unsupported()
    }

    pub(super) fn executable(_process_id: u32) -> io::Result<LocalFileIdentity> {
        unsupported()
    }

    pub(super) fn has_open(_process_id: u32, _file: LocalFileIdentity) -> io::Result<bool> {
        unsupported()
    }

    pub(super) fn read_sockets(_process_id: u32, _path: &Path) -> io::Result<(SocketsAt, bool)> {
        unsupported()
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use crate::state_wait::STATE_WAIT;
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Child, Command, Stdio};

    /// A process that has the one socket open and no other.
    pub(super) fn holding(socket: std::os::fd::OwnedFd) -> Child {
        let mut command = Command::new("/bin/sleep");
        command
            .arg("60")
            .stdin(Stdio::from(socket))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command.spawn().unwrap()
    }

    /// A child still has this test's other sockets until its program
    /// starts, so it is read until it shows only its own.
    pub(super) fn shows(child: &Child, path: &Path, expected: SocketsAt) {
        let deadline = std::time::Instant::now() + STATE_WAIT;
        loop {
            let sockets = sockets_at(child.id(), path).ok();
            if sockets == Some(expected) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{sockets:?} is not {expected:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn sleeper(open: &Path) -> Child {
        Command::new("/bin/sleep")
            .arg("60")
            .stdin(Stdio::from(std::fs::File::open(open).unwrap()))
            .spawn()
            .unwrap()
    }

    #[test]
    fn a_held_process_shows_its_own_program_owner_and_open_files() {
        let folder = tempfile::tempdir().unwrap();
        let (open, other) = (folder.path().join("open"), folder.path().join("other"));
        std::fs::write(&open, "").unwrap();
        std::fs::write(&other, "").unwrap();
        let mut child = sleeper(&open);
        let held = HeldLocalProcess::hold(child.id()).unwrap();
        // exec may still be under way in a child that was just started.
        let program = LocalFileIdentity::at(Path::new("/bin/sleep")).unwrap();
        let deadline = std::time::Instant::now() + STATE_WAIT;
        while held.executable().ok() != Some(program) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let user = unsafe { libc::geteuid() };

        assert_eq!(held.process_id(), child.id());
        assert_eq!(held.executable().unwrap(), program);
        assert_eq!(
            held.owner().unwrap(),
            LocalProcessOwner {
                real_user: user,
                effective_user: user
            }
        );
        assert!(
            held.has_open(LocalFileIdentity::at(&open).unwrap())
                .unwrap()
        );
        assert!(
            !held
                .has_open(LocalFileIdentity::at(&other).unwrap())
                .unwrap()
        );
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        assert!(u128::from(held.started_at_unix_ms().unwrap()) <= now + 1_000);
        assert!(held.is_current().unwrap());

        assert!(held.signal(libc::SIGKILL).unwrap());
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
        assert!(!held.is_current().unwrap());
        assert!(!held.signal(libc::SIGKILL).unwrap());
    }

    #[test]
    fn a_process_listens_where_its_socket_was_bound_until_it_closes_it() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("socket");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let connected = std::os::unix::net::UnixStream::connect(&path).unwrap();
        let child = |input: Stdio| {
            let mut command = Command::new("/bin/sleep");
            command.arg("60").stdin(input).spawn().unwrap()
        };
        let mut listening = child(Stdio::from(std::os::fd::OwnedFd::from(listener)));
        let mut other = child(Stdio::from(std::os::fd::OwnedFd::from(connected)));
        let held = HeldLocalProcess::hold(listening.id()).unwrap();
        assert!(held.listens_at(&path).unwrap());
        assert!(!held.listens_at(&folder.path().join("other")).unwrap());
        assert!(!held.listens_at(Path::new("socket")).unwrap());
        // Also once nothing leads there any more.
        std::fs::rename(&path, folder.path().join("moved")).unwrap();
        assert!(held.listens_at(&path).unwrap());
        // A connected socket is not one it listens on.
        let held = HeldLocalProcess::hold(other.id()).unwrap();
        assert!(!held.listens_at(&path).unwrap());
        for child in [&mut listening, &mut other] {
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }

    #[test]
    fn a_socket_keeps_the_name_it_was_bound_or_accepted_under_and_no_other_has_it() {
        use std::os::unix::net::{UnixListener, UnixStream};

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let asking = UnixStream::connect(&path).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        let elsewhere = UnixListener::bind(folder.path().join("elsewhere")).unwrap();
        let internet =
            socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None).unwrap();
        let mut listening = holding(listener.into());
        let mut accepted = holding(accepted.into());
        let mut asking = holding(asking.into());
        let mut elsewhere = holding(elsewhere.into());
        let mut internet = holding(internet.into());
        let named = SocketsAt {
            listens: false,
            named: true,
            unread: false,
        };
        let has = |child: &Child, expected: SocketsAt| shows(child, &path, expected);

        has(
            &listening,
            SocketsAt {
                listens: true,
                ..named
            },
        );
        has(&accepted, named);
        // Neither the side that asked nor a socket bound elsewhere has it.
        has(&asking, SocketsAt::default());
        has(&elsewhere, SocketsAt::default());
        // The Linux kernel says only that this is no Unix socket it knows
        // here, which one of another network namespace is not either. macOS
        // names the family.
        has(
            &internet,
            SocketsAt {
                unread: cfg!(target_os = "linux"),
                ..SocketsAt::default()
            },
        );
        // A connection outlives the socket that accepted it.
        listening.kill().unwrap();
        listening.wait().unwrap();
        has(&accepted, named);
        for child in [&mut accepted, &mut asking, &mut elsewhere, &mut internet] {
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }

    /// The socket macOS looks names up over, which a program started
    /// meanwhile inherits.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_kernel_control_socket_leaves_a_listening_one_read() {
        use std::os::fd::OwnedFd;

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("socket");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let control = socket2::Socket::new(
            socket2::Domain::from(libc::PF_SYSTEM),
            socket2::Type::DGRAM,
            Some(socket2::Protocol::from(libc::SYSPROTO_CONTROL)),
        )
        .unwrap();
        let mut child = Command::new("/bin/sleep")
            .arg("60")
            .stdin(Stdio::from(OwnedFd::from(listener)))
            .stdout(Stdio::from(OwnedFd::from(control)))
            .spawn()
            .unwrap();
        shows(
            &child,
            &path,
            SocketsAt {
                listens: true,
                named: true,
                unread: false,
            },
        );
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn nothing_is_held_for_a_process_that_is_gone_or_never_signalled() {
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        child.wait().unwrap();
        assert!(HeldLocalProcess::hold(child.id()).is_err());
        for process_id in [0, 1, u32::MAX] {
            assert!(HeldLocalProcess::hold(process_id).is_err());
        }
    }
}
