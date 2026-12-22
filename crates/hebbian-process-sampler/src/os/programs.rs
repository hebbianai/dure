//! The programs this user runs: for each of their live processes, the file it
//! runs, the arguments it was started with and its environment, read in this
//! process.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io;
use std::path::PathBuf;

/// One of this user's live processes, as the kernel shows it. What the kernel
/// does not show is empty: the arguments and environment of a process caught
/// while it starts a program, or on macOS the file of one whose file was
/// deleted. Linux names that file by the path it had.
///
/// The environment holds this user's secrets, such as API keys and tokens:
/// it is read and matched in this process only, and shown by name alone.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct RunningProgram {
    pub pid: u32,
    /// The short name the OS keeps for it.
    pub name: OsString,
    pub executable: Option<PathBuf>,
    pub arguments: Vec<OsString>,
    /// Each entry as `NAME=value`.
    pub environment: Vec<OsString>,
}

/// The environment's names, never its values, so that no log, panic or
/// failed test prints a secret.
impl fmt::Debug for RunningProgram {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<_> = self
            .environment
            .iter()
            .map(|entry| variable_name(entry))
            .collect();
        formatter
            .debug_struct("RunningProgram")
            .field("pid", &self.pid)
            .field("name", &self.name)
            .field("executable", &self.executable)
            .field("arguments", &self.arguments)
            .field("environment", &names)
            .finish()
    }
}

/// The name of an environment entry, `NAME=value`. An entry without one,
/// such as what a program wrote over its environment, shows as `?`.
fn variable_name(entry: &OsStr) -> String {
    let entry = entry.as_encoded_bytes();
    match entry.iter().position(|byte| *byte == b'=') {
        Some(end) => String::from_utf8_lossy(&entry[..end]).into_owned(),
        None => "?".to_owned(),
    }
}

/// Every live process this user runs, with what it shows; an error when the
/// process table can't be read. Another user's processes are left out: the
/// kernel hides their environment, so nothing would tell what they use.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn running_programs() -> io::Result<Vec<RunningProgram>> {
    let (listed, _) = super::listing::list(usize::MAX)?;
    Ok(listed
        .into_iter()
        .filter(|process| !process.zombie && imp::is_own(process.pid))
        .map(|process| {
            let (arguments, environment) = imp::arguments_and_environment(process.pid);
            RunningProgram {
                pid: process.pid,
                name: process.name.into(),
                executable: imp::executable(process.pid),
                arguments,
                environment,
            }
        })
        .collect())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn running_programs() -> io::Result<Vec<RunningProgram>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "the programs this user runs can only be read on Linux and macOS",
    ))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn owned(strings: Vec<&[u8]>) -> Vec<OsString> {
    use std::os::unix::ffi::OsStringExt as _;
    strings
        .into_iter()
        .map(|string| OsString::from_vec(string.to_vec()))
        .collect()
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt as _;
    use std::path::PathBuf;

    /// `proc_pidinfo` answers only for a process whose effective user is
    /// this one's.
    pub(super) fn is_own(pid: u32) -> bool {
        crate::os::process_state(pid).is_some_and(|state| state.inspectable)
    }

    pub(super) fn executable(pid: u32) -> Option<PathBuf> {
        let path = crate::os::program_path(pid).ok().flatten()?;
        Some(PathBuf::from(OsString::from_vec(path)))
    }

    pub(super) fn arguments_and_environment(pid: u32) -> (Vec<OsString>, Vec<OsString>) {
        crate::os::process_argument_bytes(pid)
            .as_deref()
            .and_then(crate::os::procargs2)
            .map(|strings| {
                (
                    super::owned(strings.arguments),
                    super::owned(strings.environment),
                )
            })
            .unwrap_or_default()
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt as _;
    use std::os::unix::fs::MetadataExt as _;
    use std::path::PathBuf;

    /// `/proc/<pid>` belongs to the process's effective user.
    pub(super) fn is_own(pid: u32) -> bool {
        // SAFETY: geteuid has no preconditions and cannot fail.
        let user = unsafe { libc::geteuid() };
        std::fs::metadata(format!("/proc/{pid}")).is_ok_and(|folder| folder.uid() == user)
    }

    /// The kernel puts " (deleted)" after the path of a deleted file.
    pub(super) fn executable(pid: u32) -> Option<PathBuf> {
        let path = std::fs::read_link(format!("/proc/{pid}/exe"))
            .ok()?
            .into_os_string()
            .into_vec();
        let path = match path.strip_suffix(b" (deleted)") {
            Some(path) => path.to_vec(),
            None => path,
        };
        Some(PathBuf::from(OsString::from_vec(path)))
    }

    pub(super) fn arguments_and_environment(pid: u32) -> (Vec<OsString>, Vec<OsString>) {
        let read = |file| crate::os::process_file(pid, file).unwrap_or_default();
        let (arguments, environment) = (read("cmdline"), read("environ"));
        let mut entries = crate::os::nul_ended(&environment);
        // No entry is empty: NULs there are a program's writing over them.
        entries.retain(|entry| !entry.is_empty());
        (
            super::owned(crate::os::nul_ended(&arguments)),
            super::owned(entries),
        )
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::io::{BufRead as _, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    struct Running(Child);

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    const WAITS: &str = "ZZ_PROGRAMS_CHILD_WAITS";

    /// Not a test of its own: the program the tests start and look for. It is
    /// their own one because macOS ends a copy of a system program such as
    /// `sleep`, and hides a system program's environment.
    #[test]
    fn a_child_waits_for_its_input() {
        if std::env::var_os(WAITS).is_some() {
            let _ = std::io::stdin().read_line(&mut String::new());
        }
    }

    /// The process `pid` once it shows its arguments: one caught while it
    /// starts a program shows none yet.
    fn shown(pid: u32) -> Option<RunningProgram> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let found = running_programs()
                .unwrap()
                .into_iter()
                .find(|program| program.pid == pid);
            if found
                .as_ref()
                .is_some_and(|program| !program.arguments.is_empty())
                || Instant::now() >= deadline
            {
                return found;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_program_this_user_runs_shows_its_file_arguments_and_environment() {
        let program = std::env::current_exe().unwrap();
        let mark = format!("ZZ_PROGRAMS_MARK=run-{}", std::process::id());
        let (name, value) = mark.split_once('=').unwrap();
        let mut child = Command::new(&program)
            .args([
                "--exact",
                "os::programs::tests::a_child_waits_for_its_input",
                "",
            ])
            .env(WAITS, "1")
            .env(name, value)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // Its first line: the test harness has started.
        BufReader::new(child.stdout.as_mut().unwrap())
            .read_line(&mut String::new())
            .unwrap();
        let running = Running(child);

        let found = shown(running.0.id()).expect("the child is listed");

        assert_eq!(
            found.executable.map(|path| path.canonicalize().unwrap()),
            Some(program.canonicalize().unwrap())
        );
        // Exactly as given, the empty one too.
        let given: Vec<OsString> = vec![
            program.clone().into_os_string(),
            "--exact".into(),
            "os::programs::tests::a_child_waits_for_its_input".into(),
            "".into(),
        ];
        assert_eq!(found.arguments, given);
        assert!(found.environment.iter().any(|entry| *entry == *mark));
        assert!(!found.name.is_empty());
    }

    #[test]
    fn a_program_shows_its_environment_by_name_alone() {
        let program = RunningProgram {
            pid: 7,
            name: "claude".into(),
            environment: vec![
                "ANTHROPIC_API_KEY=sk-ant-fixture-secret".into(),
                "CLAUDE_CONFIG_DIR=/home/qa/.dure/accounts/claude-work".into(),
                "fixture-token-without-a-name".into(),
            ],
            ..RunningProgram::default()
        };
        for shown in [format!("{program:?}"), format!("{program:#?}")] {
            assert!(shown.contains("ANTHROPIC_API_KEY"), "{shown}");
            assert!(shown.contains("CLAUDE_CONFIG_DIR"), "{shown}");
            for value in [
                "sk-ant-fixture-secret",
                "/home/qa/.dure/accounts/claude-work",
                "fixture-token-without-a-name",
            ] {
                assert!(!shown.contains(value), "{value} in {shown}");
            }
        }
    }

    #[test]
    fn another_users_process_is_left_out() {
        // SAFETY: geteuid has no preconditions and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        // launchd, and init outside a container, run as root.
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt as _;
            // Not where `/proc` hides other users' processes.
            if !std::fs::metadata("/proc/1").is_ok_and(|init| init.uid() == 0) {
                return;
            }
        }
        let programs = running_programs().unwrap();
        assert!(programs.iter().all(|program| program.pid != 1));
        assert!(
            programs
                .iter()
                .any(|program| program.pid == std::process::id())
        );
    }
}
