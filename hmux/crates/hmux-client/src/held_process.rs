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
        platform::listens_at(self.process_id(), path)
    }

    /// Delivers `signal` to this process alone. False when it has ended.
    pub fn signal(&self, signal: libc::c_int) -> io::Result<bool> {
        self.handle.signal(&self.process, signal)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{LocalFileIdentity, LocalProcessOwner};
    use crate::ProcessDescriptor;
    use std::fs;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::Path;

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

    /// `/proc/<pid>/net/unix` names every Unix socket of the process's own
    /// network namespace with its flags, its inode and the path it was bound
    /// to; the process's open files say which of them are its own.
    pub(super) fn listens_at(process_id: u32, path: &Path) -> io::Result<bool> {
        const ACCEPTS_CONNECTIONS: u32 = 0x0001_0000;
        let path = path
            .to_str()
            .ok_or_else(|| io::Error::other("socket path is not UTF-8"))?;
        let table = fs::read(format!("/proc/{process_id}/net/unix"))?;
        let listening: Vec<String> = String::from_utf8_lossy(&table)
            .lines()
            .filter(|line| {
                line.strip_suffix(path)
                    .is_some_and(|before| before.ends_with(' '))
            })
            .filter_map(|line| {
                let mut fields = line.split_ascii_whitespace();
                let flags = u32::from_str_radix(fields.nth(3)?, 16).ok()?;
                let inode = fields.nth(2)?;
                (flags & ACCEPTS_CONNECTIONS != 0).then(|| format!("socket:[{inode}]"))
            })
            .collect();
        if listening.is_empty() {
            return Ok(false);
        }
        for (index, entry) in fs::read_dir(format!("/proc/{process_id}/fd"))?.enumerate() {
            if index >= MAX_OPEN_FILES {
                return Err(io::Error::other("the process has too many open files"));
            }
            match fs::read_link(entry?.path()) {
                Ok(open)
                    if listening
                        .iter()
                        .any(|socket| open.as_os_str() == socket.as_str()) =>
                {
                    return Ok(true);
                }
                Ok(_) => {}
                // Closed since the folder was listed.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(false)
    }
}

#[cfg(target_os = "macos")]
pub(crate) use platform::open_files;

#[cfg(target_os = "macos")]
mod platform {
    use super::{LocalFileIdentity, LocalProcessOwner};
    use crate::ProcessDescriptor;
    use crate::legacy_terminate::{exact_generation_is_current, signal_exact_generation};
    use std::ffi::CStr;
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
        before_options: [u8; 164],
        options: i16,
        before_kind: [u8; 66],
        kind: i32,
        before_address: [u8; 20],
        /// Of a Unix socket, the address it was bound to.
        address: libc::sockaddr_un,
        rest: [u8; 406],
    }
    const _: [(); 792] = [(); size_of::<SocketDescriptor>()];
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

    pub(super) fn listens_at(process_id: u32, path: &Path) -> io::Result<bool> {
        let process = checked(process_id)?;
        for open in open_files(process)? {
            if open.proc_fdtype != libc::PROX_FDTYPE_SOCKET as u32 {
                continue;
            }
            let Some(socket) =
                open_file_info::<SocketDescriptor>(process, open.proc_fd, PROC_PIDFDSOCKETINFO)?
            else {
                continue;
            };
            if socket.kind != SOCKINFO_UN
                || i32::from(socket.options) & libc::SO_ACCEPTCONN == 0
                || i32::from(socket.address.sun_family) != libc::AF_UNIX
            {
                continue;
            }
            // SAFETY: any bytes are valid to read as bytes.
            let bound = unsafe {
                std::slice::from_raw_parts(
                    socket.address.sun_path.as_ptr().cast::<u8>(),
                    socket.address.sun_path.len(),
                )
            };
            if CStr::from_bytes_until_nul(bound)
                .is_ok_and(|bound| bound.to_bytes() == path.as_os_str().as_bytes())
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The files a process has open, all of them or an error.
    pub(crate) fn open_files(process: libc::pid_t) -> io::Result<Vec<libc::proc_fdinfo>> {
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
    use super::{LocalFileIdentity, LocalProcessOwner};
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

    pub(super) fn listens_at(_process_id: u32, _path: &Path) -> io::Result<bool> {
        unsupported()
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Child, Command, Stdio};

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
        for _ in 0..200 {
            if held.executable().ok() == Some(program) {
                break;
            }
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
    fn nothing_is_held_for_a_process_that_is_gone_or_never_signalled() {
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        child.wait().unwrap();
        assert!(HeldLocalProcess::hold(child.id()).is_err());
        for process_id in [0, 1, u32::MAX] {
            assert!(HeldLocalProcess::hold(process_id).is_err());
        }
    }
}
