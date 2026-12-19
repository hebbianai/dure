//! Which processes name something: in the program they run, their working
//! folder, their arguments or their environment.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::os::unix::ffi::OsStrExt as _;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::path::{Path, PathBuf};

/// For each of `names`, the live processes of this machine that name it, as a
/// folder a program runs from or a path on an agent's `PATH` does. A name no
/// process holds is left out.
///
/// Two users can each have their own copy of what is named, under their homes.
/// So another user's process doesn't count when it names it below that user's
/// home alone. One of root always counts: it can run any copy, and in a
/// container under any path.
///
/// An error means the answer is unknown: the process table, or something a
/// process shows this user, could not be read. What the kernel hides from this
/// user for good is not an error: what another user's process was given, and on
/// Linux the program of a process that hides itself (`sshd`'s per-login
/// process, Codex), whose arguments are read. macOS leaves out the environment
/// of the system's own programs. On macOS nothing else is taken as hidden.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn processes_naming(names: &[String]) -> io::Result<BTreeMap<String, Vec<u32>>> {
    naming_among(names, super::listing::pids, imp::read)
}

/// What one process showed. One that has `ended` by then may have started
/// another since the list was taken.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct Read {
    shown: Vec<Vec<u8>>,
    ended: bool,
    /// The home of the other user whose process it is, as that account spells
    /// it and as it really is. Empty for this user's, for root's, and where the
    /// home isn't known or holds this user's own.
    others_home: Vec<PathBuf>,
}

/// How often the processes are listed while some end before they are read.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const LISTS: u32 = 100;

/// Reads each process of `list` once, and lists again for the ones that came
/// since, until none ended before it was read: every process that was there at
/// the last list was then read, or started by one that was.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn naming_among(
    names: &[String],
    mut list: impl FnMut() -> io::Result<Vec<u32>>,
    mut read: impl FnMut(u32) -> io::Result<Read>,
) -> io::Result<BTreeMap<String, Vec<u32>>> {
    let mut naming = BTreeMap::<String, Vec<u32>>::new();
    let mut met = BTreeSet::new();
    for _ in 0..LISTS {
        let mut some_ended = false;
        for pid in list()? {
            if !met.insert(pid) {
                continue;
            }
            let Read {
                shown,
                ended,
                others_home,
            } = read(pid)?;
            some_ended |= ended;
            for name in names {
                if shown
                    .iter()
                    .any(|bytes| counts(bytes, name.as_bytes(), &others_home))
                {
                    naming.entry(name.clone()).or_default().push(pid);
                }
            }
        }
        if !some_ended {
            return Ok(naming);
        }
    }
    Err(io::Error::other(
        "processes end faster than they can be read",
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn processes_naming(_names: &[String]) -> io::Result<BTreeMap<String, Vec<u32>>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "which processes name a path can only be read on Linux and macOS",
    ))
}

/// Whether `bytes` name it anywhere but below one of `homes`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn counts(bytes: &[u8], name: &[u8], homes: &[PathBuf]) -> bool {
    !name.is_empty()
        && bytes
            .windows(name.len())
            .enumerate()
            .filter(|(_, window)| *window == name)
            .any(|(at, _)| !homes.iter().any(|home| is_below(&bytes[..at], home)))
}

/// Whether the path that `before` ends in leads below `home`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn is_below(before: &[u8], home: &Path) -> bool {
    let start = before
        .iter()
        .rposition(|byte| byte.is_ascii_whitespace() || b"\0:=\"'".contains(byte))
        .map_or(0, |separator| separator + 1);
    let path = &before[start..];
    path.strip_prefix(home.as_os_str().as_bytes())
        .is_some_and(|rest| rest.starts_with(b"/"))
        && !path.windows(4).any(|step| step == b"/../")
}

/// The home of user `uid`, when a process of theirs can only mean their own
/// copy by a path below it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn others_home(uid: u32) -> Vec<PathBuf> {
    // SAFETY: reads this process's own user.
    let own = unsafe { libc::geteuid() };
    if uid == 0 || uid == own {
        return Vec::new();
    }
    let (Some(home), Some(own_home)) = (home_of(uid), home_of(own)) else {
        return Vec::new();
    };
    let spellings = |home: PathBuf| {
        let real = std::fs::canonicalize(&home).ok();
        [Some(home), real].into_iter().flatten().collect::<Vec<_>>()
    };
    let (homes, own_homes) = (spellings(home), spellings(own_home));
    // `starts_with` compares whole folder names.
    if homes
        .iter()
        .any(|home| own_homes.iter().any(|own| own.starts_with(home)))
    {
        return Vec::new();
    }
    homes
}

/// The home that the account database gives user `uid`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn home_of(uid: u32) -> Option<PathBuf> {
    let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut found = std::ptr::null_mut();
    let mut text = vec![0 as libc::c_char; 64 * 1024];
    // SAFETY: the call fills `entry`, whose pointers lead into `text`, and
    // sets `found` to it, or leaves `found` null.
    let answer = unsafe {
        libc::getpwuid_r(
            uid,
            entry.as_mut_ptr(),
            text.as_mut_ptr(),
            text.len(),
            &raw mut found,
        )
    };
    if answer != 0 || found.is_null() {
        return None;
    }
    // SAFETY: `found` is set, so `entry` is filled and its home is a string
    // that ends within `text`, which lives until it is copied here.
    let home = unsafe { std::ffi::CStr::from_ptr((*found).pw_dir) };
    let home = PathBuf::from(std::ffi::OsStr::from_bytes(home.to_bytes()));
    (home.is_absolute() && home.parent().is_some()).then_some(home)
}

#[cfg(target_os = "macos")]
mod imp {
    use super::Read;
    use std::ffi::c_void;
    use std::io;
    use std::os::unix::ffi::OsStringExt as _;
    use std::time::Duration;

    /// How often, and how far apart, a process is read that does not show
    /// itself: a second in all. One that starts a program shows nothing for a
    /// few milliseconds, longer for a program this Mac never ran.
    const READS: u32 = 200;
    const PAUSE: Duration = Duration::from_millis(5);

    /// What the kernel shows of one process: one block that holds the path it
    /// was started by, its arguments and its environment, its program where it
    /// is now, and its working folder.
    ///
    /// Whatever it does not show of a live process of this user leaves the
    /// answer unknown, for whatever reason it gives.
    pub(super) fn read(pid: u32) -> io::Result<Read> {
        until_shown(|| read_once(pid)).map_err(|error| {
            io::Error::new(error.kind(), format!("cannot read process {pid}: {error}"))
        })
    }

    /// `read`, again while it fails. Its last failure is the answer.
    pub(super) fn until_shown<T>(mut read: impl FnMut() -> io::Result<T>) -> io::Result<T> {
        let mut answer = read();
        for _ in 1..READS {
            if answer.is_ok() {
                break;
            }
            std::thread::sleep(PAUSE);
            answer = read();
        }
        answer
    }

    fn read_once(pid: u32) -> io::Result<Read> {
        let mut shown = Vec::with_capacity(3);
        let mut others_home = Vec::new();
        // The kernel's own entry is no process.
        let whose = if pid == 0 { None } else { whose(pid)? };
        let ended = whose.is_none() && pid != 0;
        match whose {
            None => {}
            // The kernel hides another user's arguments and folder for as long
            // as it runs. Its program it shows.
            Some(Whose::AnotherUsers) => {
                shown.extend(program(pid)?);
                others_home = crate::os::listing::table_state(pid)?
                    .map_or_else(Vec::new, |state| super::others_home(state.uid));
            }
            Some(Whose::Own) => {
                // First, as it is what a process that is starting a program
                // refuses: until then the rest is of the program before.
                shown.push(arguments(pid)?);
                shown.extend(program(pid)?);
                shown.extend(
                    crate::os::read_process_cwd(pid)?.map(|path| path.into_os_string().into_vec()),
                );
            }
        }
        Ok(Read {
            shown,
            ended,
            others_home,
        })
    }

    enum Whose {
        Own,
        AnotherUsers,
    }

    /// Whose live process this is; `None` for one that ended, a zombie too.
    fn whose(pid: u32) -> io::Result<Option<Whose>> {
        match crate::os::process_state(pid) {
            Some(state) if state.zombie => Ok(None),
            Some(state) if state.inspectable => Ok(Some(Whose::Own)),
            Some(_) => Ok(Some(Whose::AnotherUsers)),
            None if crate::os::listing::table_state(pid)?.is_none() => Ok(None),
            None => Err(io::Error::other("it runs, and its state is not shown")),
        }
    }

    /// The file a process runs, where it is now; `None` when it was deleted.
    /// The arguments still hold the path it was started by.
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
            let error = io::Error::last_os_error();
            return match error.raw_os_error() {
                Some(libc::ENOENT) => Ok(None),
                _ => Err(error),
            };
        }
        path.truncate(length as usize);
        Ok(Some(path))
    }

    /// The `KERN_PROCARGS2` block, which is never larger than `KERN_ARGMAX`.
    fn arguments(pid: u32) -> io::Result<Vec<u8>> {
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
        // The argument count, then the path the program was started by.
        if bytes.get(4).is_none_or(|first| *first == 0) {
            return Err(io::Error::other("its arguments are empty"));
        }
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
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Read;
    use std::fs::{self, File};
    use std::io::{self, Read as _};
    use std::os::unix::ffi::OsStringExt as _;

    /// More than the kernel lets a program start with.
    const MAX_SHOWN_BYTES: u64 = 16 * 1024 * 1024;

    /// What the kernel shows of one process: its program and working folder,
    /// its environment and, last, its arguments, which are empty once it ended.
    pub(super) fn read(pid: u32) -> io::Result<Read> {
        let mut shown = Vec::with_capacity(4);
        for link in ["exe", "cwd"] {
            let target = fs::read_link(format!("/proc/{pid}/{link}"));
            shown.extend(readable(pid, link, target)?.map(|path| path.into_os_string().into_vec()));
        }
        let mut ended = false;
        for file in ["environ", "cmdline"] {
            let contents = readable(pid, file, read_file(&format!("/proc/{pid}/{file}")))?;
            ended = contents.as_ref().is_none_or(Vec::is_empty);
            shown.extend(contents);
        }
        let others_home = if ended {
            Vec::new()
        } else {
            user(pid)?.map_or_else(Vec::new, super::others_home)
        };
        Ok(Read {
            shown,
            ended,
            others_home,
        })
    }

    /// The user a process runs as, by all its IDs; `None` when they differ or
    /// it ended. Not the owner of its folder: that is root for a process that
    /// hides itself.
    fn user(pid: u32) -> io::Result<Option<u32>> {
        let status = readable(pid, "status", read_file(&format!("/proc/{pid}/status")))?;
        let status = String::from_utf8_lossy(status.as_deref().unwrap_or_default());
        let mut ids = status
            .lines()
            .find_map(|line| line.strip_prefix("Uid:"))
            .unwrap_or_default()
            .split_whitespace()
            .map(|id| id.parse::<u32>().ok());
        let first = ids.next().flatten();
        Ok(first.filter(|_| ids.all(|id| id == first)))
    }

    fn read_file(path: &str) -> io::Result<Vec<u8>> {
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

    /// Until a process runs the program it starts, macOS refuses its arguments
    /// and still gives the program before it. A copy that this Mac never ran
    /// takes longest.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_program_is_named_from_the_moment_its_process_is_there() {
        let folder = tempfile::tempdir().unwrap();
        let mut read_early = 0;
        for round in 0..20 {
            let release = name(&format!("starting-{round}"));
            let copied = folder.path().join(&release).join("program");
            std::fs::create_dir(copied.parent().unwrap()).unwrap();
            copy_to(&copied);
            let before = super::super::listing::pids().unwrap();
            let mut first = BTreeMap::new();
            let running = std::thread::scope(|scope| {
                let starting = scope.spawn(|| started(&mut waiting(&copied)));
                while !starting.is_finished() {
                    for pid in super::super::listing::pids().unwrap() {
                        if !before.contains(&pid) {
                            first.entry(pid).or_insert_with(|| imp::read(pid));
                        }
                    }
                }
                starting.join().unwrap()
            });
            if let Some(read) = first.remove(&running.0.id()) {
                read_early += 1;
                let shown = read.unwrap().shown;
                assert!(
                    shown
                        .iter()
                        .any(|bytes| contains(bytes, release.as_bytes()))
                );
            }
            drop(running);
            std::fs::remove_file(&copied).unwrap();
        }
        assert!(read_early > 0, "no process was read while it started");
    }

    #[test]
    fn what_the_kernel_hides_and_a_process_that_exited_are_no_errors() {
        // The first process's program and environment are hidden from every
        // user but its own. macOS shows its program.
        let first = imp::read(1).unwrap();
        assert!(!first.ended);
        #[cfg(target_os = "macos")]
        assert_eq!(first.shown, [b"/sbin/launchd"]);
        let gone = imp::read(i32::MAX as u32).unwrap();
        assert!(gone.ended && gone.shown.is_empty());
    }

    /// Nothing may be removed then, for whatever reason the kernel gives.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_process_that_never_shows_itself_leaves_the_answer_unknown() {
        for errno in [libc::EINVAL, libc::EIO, libc::EPERM, libc::ESRCH] {
            let refused = || Err::<Read, _>(io::Error::from_raw_os_error(errno));
            assert!(imp::until_shown(refused).is_err(), "{errno}");
        }
        let mut reads = 0;
        let shown_late = || {
            reads += 1;
            if reads < 3 {
                return Err(io::Error::from_raw_os_error(libc::EINVAL));
            }
            Ok(reads)
        };
        assert_eq!(imp::until_shown(shown_late).unwrap(), 3);
        let answer = naming_among(
            &[name("any")],
            || Ok(vec![7]),
            |_| Err(io::Error::other("no")),
        );
        assert!(answer.is_err());
    }

    #[test]
    fn a_process_started_by_one_that_ended_before_it_was_read_is_read_too() {
        let release = name("passed-on");
        let mut lists = vec![vec![7, 9], vec![8, 9], vec![7]].into_iter();
        let read = |pid| {
            let shown = match pid {
                8 => vec![format!("/versions/{release}/bin/node").into_bytes()],
                _ => Vec::new(),
            };
            Ok(Read {
                shown,
                ended: pid == 7,
            })
        };

        let naming = naming_among(
            std::slice::from_ref(&release),
            || Ok(lists.next().unwrap()),
            read,
        )
        .unwrap();

        assert_eq!(naming.get(&release), Some(&vec![8]));
        assert_eq!(lists.len(), 1, "nobody ended unread in the second list");
        // With one ending unread in every list, no answer is final.
        let mut pid = 0;
        let always_new = || {
            pid += 1;
            Ok(vec![pid])
        };
        let ends = |_| {
            Ok(Read {
                shown: Vec::new(),
                ended: true,
            })
        };
        assert!(naming_among(&[release], always_new, ends).is_err());
    }
}
