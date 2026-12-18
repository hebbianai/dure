//! Which processes name something: in the program they run, their working
//! folder, their arguments or their environment.

use std::collections::BTreeMap;
use std::io;

/// For each of `names`, the live processes of this machine that name it, as a
/// folder a program runs from or a path on an agent's `PATH` does. A name no
/// process holds is left out.
///
/// An error means the answer is unknown: the process table, or something a
/// process shows this user, could not be read. What the kernel hides from this
/// user is not an error: another user's environment, and the program of a
/// process that hides itself (`sshd`'s per-login process, Codex). Their
/// arguments are read where the kernel shows them. macOS also leaves out the
/// environment of the system's own programs.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn processes_naming(names: &[String]) -> io::Result<BTreeMap<String, Vec<u32>>> {
    let mut naming = BTreeMap::<String, Vec<u32>>::new();
    for pid in super::listing::pids()? {
        let shown = imp::shown(pid)?;
        for name in names {
            if shown.iter().any(|bytes| contains(bytes, name.as_bytes())) {
                naming.entry(name.clone()).or_default().push(pid);
            }
        }
    }
    Ok(naming)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn processes_naming(_names: &[String]) -> io::Result<BTreeMap<String, Vec<u32>>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "which processes name a path can only be read on Linux and macOS",
    ))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn contains(bytes: &[u8], name: &[u8]) -> bool {
    !name.is_empty() && bytes.windows(name.len()).any(|window| window == name)
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;
    use std::io;
    use std::os::unix::ffi::OsStringExt as _;
    use std::time::Duration;

    /// How often, and how far apart, a process that is starting a program is
    /// read: a second in all, where it takes a few milliseconds.
    const STARTING_READS: u32 = 200;
    const STARTING_PAUSE: Duration = Duration::from_millis(5);

    /// What the kernel shows of one process: its program where it is now, its
    /// working folder, and one block that holds the path it was started by,
    /// its arguments and its environment.
    pub(super) fn shown(pid: u32) -> io::Result<Vec<Vec<u8>>> {
        let mut shown = Vec::with_capacity(3);
        shown.extend(program(pid)?);
        shown.extend(working_folder(pid)?);
        shown.extend(arguments(pid)?);
        Ok(shown)
    }

    fn working_folder(pid: u32) -> io::Result<Option<Vec<u8>>> {
        match crate::os::read_process_cwd(pid) {
            Ok(folder) => Ok(folder.map(|path| path.into_os_string().into_vec())),
            Err(error) => hidden(pid, "the working folder", error),
        }
    }

    fn program(pid: u32) -> io::Result<Option<Vec<u8>>> {
        let mut path = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: the call writes at most `path.len()` bytes into `path`.
        let length = unsafe {
            libc::proc_pidpath(
                pid as libc::c_int,
                path.as_mut_ptr().cast::<c_void>(),
                path.len() as u32,
            )
        };
        if length <= 0 {
            return hidden(pid, "the program", io::Error::last_os_error());
        }
        path.truncate(length as usize);
        Ok(Some(path))
    }

    /// The block of one process. The kernel answers `EIO` while it starts a
    /// program, so that one is read again until the new program shows.
    fn arguments(pid: u32) -> io::Result<Option<Vec<u8>>> {
        for _ in 0..STARTING_READS {
            match argument_block(pid) {
                Err(error) if error.raw_os_error() == Some(libc::EIO) => {
                    std::thread::sleep(STARTING_PAUSE);
                }
                Err(error) => return hidden(pid, "the arguments", error),
                Ok(block) => return Ok(Some(block)),
            }
        }
        Err(io::Error::other(format!(
            "cannot read the arguments of process {pid}: it is still starting a program"
        )))
    }

    /// The `KERN_PROCARGS2` block, which is never larger than `KERN_ARGMAX`.
    fn argument_block(pid: u32) -> io::Result<Vec<u8>> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
        let mut bytes = vec![0_u8; argument_limit()?];
        let mut size = bytes.len();
        // SAFETY: `size` is the length of `bytes`, which the call writes at
        // most `size` bytes into and then sets `size` to.
        let read = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                bytes.as_mut_ptr().cast::<c_void>(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if read != 0 {
            return Err(io::Error::last_os_error());
        }
        bytes.truncate(size);
        Ok(bytes)
    }

    fn argument_limit() -> io::Result<usize> {
        let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
        let mut limit: libc::c_int = 0;
        let mut size = std::mem::size_of::<libc::c_int>();
        // SAFETY: the call writes one `c_int` into `limit`, whose size it is told.
        let read = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                (&raw mut limit).cast::<c_void>(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if read != 0 {
            return Err(io::Error::last_os_error());
        }
        usize::try_from(limit).map_err(io::Error::other)
    }

    /// `None` for what a process that exited, the kernel, a zombie or another
    /// user's process does not show.
    fn hidden(pid: u32, what: &str, error: io::Error) -> io::Result<Option<Vec<u8>>> {
        match error.raw_os_error() {
            // A program deleted under its process has no path (ENOENT); the
            // arguments still name the one it was started by.
            Some(libc::ESRCH | libc::EPERM | libc::EINVAL | libc::ENOENT) => Ok(None),
            _ => Err(io::Error::new(
                error.kind(),
                format!("cannot read {what} of process {pid}: {error}"),
            )),
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::fs::{self, File};
    use std::io::{self, Read as _};
    use std::os::unix::ffi::OsStringExt as _;

    /// More than the kernel lets a program start with.
    const MAX_SHOWN_BYTES: u64 = 16 * 1024 * 1024;

    /// What the kernel shows of one process: its program and working folder,
    /// its arguments and its environment.
    pub(super) fn shown(pid: u32) -> io::Result<Vec<Vec<u8>>> {
        let mut shown = Vec::with_capacity(4);
        for link in ["exe", "cwd"] {
            let target = fs::read_link(format!("/proc/{pid}/{link}"));
            shown.extend(readable(pid, link, target)?.map(|path| path.into_os_string().into_vec()));
        }
        for file in ["cmdline", "environ"] {
            let contents = read(&format!("/proc/{pid}/{file}"));
            shown.extend(readable(pid, file, contents)?);
        }
        Ok(shown)
    }

    fn read(path: &str) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_SHOWN_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_SHOWN_BYTES {
            return Err(io::Error::other("it is too large to read"));
        }
        Ok(bytes)
    }

    /// `None` for what a process that exited, a kernel thread or a process
    /// hidden from this user does not show.
    fn readable<T>(pid: u32, what: &str, read: io::Result<T>) -> io::Result<Option<T>> {
        match read {
            Ok(value) => Ok(Some(value)),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) || error.raw_os_error() == Some(libc::ESRCH) =>
            {
                Ok(None)
            }
            Err(error) => Err(io::Error::new(
                error.kind(),
                format!("cannot read {what} of process {pid}: {error}"),
            )),
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::io::{BufRead as _, BufReader};
    use std::path::Path;
    use std::process::{Child, Command, Stdio};

    struct Running(Child);

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    const WAITS: &str = "ZZ_NAMING_CHILD_WAITS";

    /// Not a test of its own: the program the tests start and look for. It is
    /// their own one because macOS ends a copy of a system program such as
    /// `sleep`, and hides a system program's environment.
    #[test]
    fn a_child_waits_for_its_input() {
        if std::env::var_os(WAITS).is_some() {
            let _ = std::io::stdin().read_line(&mut String::new());
        }
    }

    /// `program`, a copy of this test's own or a link to one, waiting.
    fn waiting(program: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .args(["--exact", "os::naming::tests::a_child_waits_for_its_input"])
            .env(WAITS, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        command
    }

    fn copy_to(program: &Path) {
        std::fs::copy(std::env::current_exe().unwrap(), program).unwrap();
    }

    fn name(label: &str) -> String {
        format!("0.2.1+{label}-{}", std::process::id())
    }

    /// Starts `command`. A program just copied is busy while a process another
    /// test is starting still holds the descriptor that wrote it.
    fn started(command: &mut Command) -> Running {
        loop {
            match command.spawn() {
                Ok(mut child) => {
                    // Its first line: only a program that has loaded whole
                    // outlives its folder.
                    let stdout = child.stdout.as_mut().unwrap();
                    BufReader::new(stdout)
                        .read_line(&mut String::new())
                        .unwrap();
                    return Running(child);
                }
                Err(error) if error.kind() == io::ErrorKind::ExecutableFileBusy => {
                    std::thread::yield_now();
                }
                Err(error) => panic!("{error}"),
            }
        }
    }

    fn naming(names: &[&String]) -> BTreeMap<String, Vec<u32>> {
        let names: Vec<String> = names.iter().map(|name| (*name).clone()).collect();
        processes_naming(&names).unwrap()
    }

    #[test]
    fn a_process_names_what_it_runs_where_it_works_and_what_it_was_given() {
        let folder = tempfile::tempdir().unwrap();
        let (program, cwd, argument, variable, nobody) = (
            name("program"),
            name("cwd"),
            name("argument"),
            name("variable"),
            name("nobody"),
        );
        for directory in [&program, &cwd] {
            std::fs::create_dir(folder.path().join(directory)).unwrap();
        }
        let copied = folder.path().join(&program).join("program");
        copy_to(&copied);
        // Started by a name that says nothing, so only the program it runs does.
        let alias = folder.path().join("alias");
        std::os::unix::fs::symlink(&copied, &alias).unwrap();

        let runs_it = started(&mut waiting(&alias));
        let works_there = started(
            waiting(&std::env::current_exe().unwrap()).current_dir(folder.path().join(&cwd)),
        );
        // A shell waiting on its input, which shows the argument as given.
        let given_it = started(
            Command::new("sh")
                .args([
                    "-c",
                    "echo started; read -r line; :",
                    &format!("/install/versions/{argument}/bin/dure.mjs"),
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped()),
        );
        let on_its_path = started(waiting(&std::env::current_exe().unwrap()).env(
            "ZZ_PATH",
            format!("/install/versions/{variable}/commands:/bin"),
        ));

        let found = naming(&[&program, &cwd, &argument, &variable, &nobody]);

        assert_eq!(found.get(&program), Some(&vec![runs_it.0.id()]));
        assert_eq!(found.get(&cwd), Some(&vec![works_there.0.id()]));
        assert_eq!(found.get(&argument), Some(&vec![given_it.0.id()]));
        assert_eq!(found.get(&variable), Some(&vec![on_its_path.0.id()]));
        assert_eq!(found.get(&nobody), None);
    }

    // Linux cuts a name at 15 bytes; macOS keeps its own copy of it whole.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_whose_name_the_kernel_cut_inside_a_character_is_not_missed() {
        let folder = tempfile::tempdir().unwrap();
        let release = name("cut");
        std::fs::create_dir(folder.path().join(&release)).unwrap();
        // 15 bytes end inside the last character the kernel keeps.
        let copied = folder.path().join(&release).join("deploy-서버시작");
        copy_to(&copied);
        let running = started(&mut waiting(&copied));
        let stat = std::fs::read(format!("/proc/{}/stat", running.0.id())).unwrap();
        assert!(std::str::from_utf8(&stat).is_err());

        assert_eq!(
            naming(&[&release]).get(&release),
            Some(&vec![running.0.id()])
        );
        let (listed, _) = super::super::listing::list(usize::MAX).unwrap();
        assert!(listed.iter().any(|process| process.pid == running.0.id()));
    }

    #[test]
    fn a_program_removed_under_its_process_is_still_named() {
        let folder = tempfile::tempdir().unwrap();
        let program = name("removed");
        std::fs::create_dir(folder.path().join(&program)).unwrap();
        let copied = folder.path().join(&program).join("program");
        copy_to(&copied);
        let running = started(&mut waiting(&copied));
        std::fs::remove_dir_all(copied.parent().unwrap()).unwrap();

        assert!(naming(&[&program])[&program].contains(&running.0.id()));
    }

    #[test]
    fn a_program_whose_folder_moved_is_named_by_where_it_is_now() {
        let folder = tempfile::tempdir().unwrap();
        let release = name("moved");
        let versions = folder.path().join("versions").join(&release);
        std::fs::create_dir_all(&versions).unwrap();
        let copied = versions.join("program");
        copy_to(&copied);
        // Started by a name that says nothing, so only the program it runs does.
        let alias = folder.path().join("alias");
        std::os::unix::fs::symlink(&copied, &alias).unwrap();
        let running = started(&mut waiting(&alias));

        std::fs::rename(
            &versions,
            folder.path().join(format!(".remove.{release}.0a1b2c3d")),
        )
        .unwrap();

        assert_eq!(
            naming(&[&release]).get(&release),
            Some(&vec![running.0.id()])
        );
    }

    /// macOS does not show a process while it starts a program. On a busy
    /// machine some process always does.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_process_that_is_starting_a_program_is_read_once_it_started() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        Command::new("/usr/bin/true").status().unwrap();
                    }
                });
            }
            let read = (0..40).map(|_| processes_naming(&[name("starting")]));
            let failed = read.filter_map(Result::err).collect::<Vec<_>>();
            done.store(true, Ordering::Relaxed);
            assert!(failed.is_empty(), "{failed:?}");
        });
    }

    #[test]
    fn what_the_kernel_hides_and_a_process_that_exited_are_no_errors() {
        // The first process's program and environment are hidden from every
        // user but its own.
        assert!(imp::shown(1).is_ok());
        assert!(imp::shown(i32::MAX as u32).unwrap().is_empty());
    }
}
