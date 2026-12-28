//! A process's own scope of the user's systemd, which it keeps after the
//! user's login ends (#1948, #1429) and which a shutdown and systemd-oomd stop
//! apart from everything else (#1430).
//!
//! logind gives each login its own control group. On a host set to end a
//! user's processes at logout (`KillUserProcesses=yes`), closing the login
//! ends everything in that group, however the processes detached. The user's
//! systemd (`user@UID.service`) keeps running after the last logout only while
//! the user lingers. A process in its own transient scope of that manager
//! therefore outlives the login only when the user lingers, or when its caller
//! already runs under that manager, which then keeps both alike. Its own scope
//! also lets systemd-oomd and a shutdown act on it alone: a shutdown stops a
//! scope with SIGTERM first, where the backend's boot service leaves what it
//! started (`KillMode=process`) to the final SIGKILL, and oomd ends one scope
//! at a time, not whatever shares the caller's unit.
//!
//! `systemd-run --user --scope` makes the scope around itself and then runs the
//! command in its place, so the process keeps its ID, start time, session,
//! environment and descriptors. The scope keeps what a login's scope and the
//! backend's service allow: no task limit, and a build the kernel ends for
//! memory ends only itself. Without a user systemd that gives such a scope,
//! and on other systems, the process starts where its caller runs.
//!
//! Windows has jobs instead of scopes: a program that starts another in a job
//! can end everything in it, also what that one left running. A rerun leaves
//! the job there, where its owner allows that, and gets a new process ID. It also
//! gets a console without a window where the first run had none.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::Command;

/// `program` with `args`, started in its own scope of the user's systemd
/// wherever that scope lasts at least as long as the caller: the caller runs
/// under the user's systemd, or in a login of a user who lingers. Otherwise it
/// starts where the caller runs. Each agent's Host starts so: an agent
/// outlives the login and is ended on its own.
pub fn command(program: &Path, args: &[&OsStr]) -> Command {
    platform::scoped(program, args).unwrap_or_else(|| {
        let mut command = Command::new(program);
        command.args(args);
        command
    })
}

/// Runs this process again, in place and with the same arguments, in its own
/// scope of the user's systemd where [`command`] would start it in one. The
/// run it starts there stays: it moves once, out of whatever unit started it,
/// a service, an app's scope or an agent's included. Returns only when the
/// process stays where it is, with the error when a move could not start. On
/// Windows, which can't replace a running program, the run that stayed ends
/// with the other one's status, or with success once that one runs for a while.
///
/// # Safety
///
/// No other thread may run in this process yet: the run that moved reads its
/// mark from the environment and removes it, so that the processes it starts
/// do not inherit it.
pub unsafe fn rerun_in_own_scope() -> io::Result<()> {
    // SAFETY: the caller keeps this function's contract.
    unsafe { platform::rerun() }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::ffi::{OsStr, OsString};
    use std::fs;
    use std::io;
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    /// `--collect` unloads the scope once its processes are gone, even after
    /// one failed; `--quiet` keeps its name off the caller's error output.
    const SYSTEMD_RUN_OPTIONS: [&str; 4] = ["--user", "--scope", "--quiet", "--collect"];
    /// What a login's scope and the backend's service already allow: an agent
    /// may start as many tasks as the user may, and a build the kernel ends
    /// for memory ends only itself, not the agent. systemd before 253 knows no
    /// `OOMPolicy` for a scope, and there an out-of-memory kill stops none.
    pub(super) const SCOPE_PROPERTIES: [&[&str]; 2] = [
        &[
            "--property=TasksMax=infinity",
            "--property=OOMPolicy=continue",
        ],
        &["--property=TasksMax=infinity"],
    ];
    /// How long a question to systemd may take before the process starts
    /// where its caller runs.
    const SYSTEMD_ANSWER_LIMIT: Duration = Duration::from_secs(5);
    /// The variable a rerun sets for the run it starts in its scope: the
    /// process's ID, which systemd-run keeps. A process that run starts has
    /// another ID, so an inherited mark never keeps a process where it is.
    const RERUN_MARK: &str = "HMUX_USER_SCOPE_RERUN";

    /// Where systemd placed a process, by its control group.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(super) enum Placement {
        /// A login session's scope, which logind may end at logout.
        Login,
        /// Somewhere under the user's own systemd, `user@UID.service`.
        UserManager,
        /// Anywhere else: a system service, a container, another user's tree.
        Elsewhere,
    }

    pub(super) fn wants_own_scope(placement: Placement, lingers: bool) -> bool {
        match placement {
            Placement::Login => lingers,
            Placement::UserManager => true,
            Placement::Elsewhere => false,
        }
    }

    /// Whether `mark`, a rerun's mark in this process's environment, says that
    /// the process `process_id` already runs in the scope its rerun made.
    pub(super) fn already_moved(mark: Option<&OsStr>, process_id: u32) -> bool {
        mark.is_some_and(|mark| mark.to_str() == Some(&process_id.to_string()))
    }

    /// The placement `/proc/<pid>/cgroup` states for the user `uid`: the
    /// unified hierarchy's line, or the systemd hierarchy's under cgroup v1.
    pub(super) fn placement(cgroup: &str, uid: u32) -> Placement {
        let Some(path) = cgroup.lines().find_map(|line| {
            let mut fields = line.splitn(3, ':');
            let (hierarchy, controllers, path) = (fields.next()?, fields.next()?, fields.next()?);
            let systemd = (hierarchy == "0" && controllers.is_empty())
                || controllers.split(',').any(|name| name == "name=systemd");
            systemd.then_some(path)
        }) else {
            return Placement::Elsewhere;
        };
        let mut units = path.split('/').filter(|unit| !unit.is_empty());
        let (Some("user.slice"), Some(slice), Some(unit)) =
            (units.next(), units.next(), units.next())
        else {
            return Placement::Elsewhere;
        };
        if slice != format!("user-{uid}.slice") {
            Placement::Elsewhere
        } else if unit == format!("user@{uid}.service") {
            Placement::UserManager
        } else if unit.starts_with("session-") && unit.ends_with(".scope") {
            Placement::Login
        } else {
            Placement::Elsewhere
        }
    }

    /// Whether systemd may expand a word of `program args`: it may expand `$`
    /// in a scope's arguments, as it does in a unit's command line.
    pub(super) fn expandable(program: &Path, args: &[&OsStr]) -> bool {
        std::iter::once(program.as_os_str())
            .chain(args.iter().copied())
            .any(|word| word.as_encoded_bytes().contains(&b'$'))
    }

    /// The `systemd-run` command that runs `program args` in its own scope
    /// with `properties`.
    pub(super) fn systemd_run_command(
        systemd_run: &Path,
        properties: &[&str],
        program: &Path,
        args: &[&OsStr],
    ) -> Command {
        let mut command = Command::new(systemd_run);
        command
            .args(SYSTEMD_RUN_OPTIONS)
            .args(properties)
            .arg("--")
            .arg(program)
            .args(args);
        command
    }

    /// The first of SCOPE_PROPERTIES the user's systemd `accepts`.
    pub(super) fn accepted_properties(
        mut accepts: impl FnMut(&[&str]) -> bool,
    ) -> Option<&'static [&'static str]> {
        SCOPE_PROPERTIES
            .into_iter()
            .find(|properties| accepts(properties))
    }

    pub(super) fn scoped(program: &Path, args: &[&OsStr]) -> Option<Command> {
        if expandable(program, args) {
            return None;
        }
        // SAFETY: getuid has no arguments and cannot fail.
        let uid = unsafe { libc::getuid() };
        let placement = placement(&fs::read_to_string("/proc/self/cgroup").ok()?, uid);
        let lingers = placement == Placement::Login && user_lingers(uid);
        if !wants_own_scope(placement, lingers) {
            return None;
        }
        let systemd_run = reachable_systemd_run(uid)?;
        // A scope that systemd refuses would end the process with it, as
        // systemd-run runs the command only once its scope is there. A trial
        // run with the same properties keeps such a process where it is.
        let properties = accepted_properties(|properties| {
            bounded_output(systemd_run_command(
                &systemd_run,
                properties,
                Path::new("true"),
                &[],
            ))
            .is_some_and(|output| output.status.success())
        })?;
        Some(systemd_run_command(&systemd_run, properties, program, args))
    }

    /// # Safety
    ///
    /// No other thread may run in this process yet.
    pub(super) unsafe fn rerun() -> io::Result<()> {
        let process_id = std::process::id();
        let mark = std::env::var_os(RERUN_MARK);
        if mark.is_some() {
            // SAFETY: no other thread runs yet, by this function's contract.
            unsafe { std::env::remove_var(RERUN_MARK) };
        }
        if already_moved(mark.as_deref(), process_id) {
            return Ok(());
        }
        let program = std::env::current_exe()?;
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        let args: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
        match scoped(&program, &args) {
            Some(mut command) => Err(command.env(RERUN_MARK, process_id.to_string()).exec()),
            None => Ok(()),
        }
    }

    /// `systemd-run`, once the systemd of the user `uid` has its private
    /// socket where `systemd-run --user` looks for it.
    fn reachable_systemd_run(uid: u32) -> Option<PathBuf> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
        let socket = fs::metadata(Path::new(&runtime).join("systemd/private")).ok()?;
        if !socket.file_type().is_socket() || socket.uid() != uid {
            return None;
        }
        on_path("systemd-run")
    }

    /// Whether logind keeps the systemd of the user `uid` running without a
    /// login, as `loginctl enable-linger` sets it. logind is asked by uid: a
    /// user from a directory service may have no account entry this process
    /// can read.
    fn user_lingers(uid: u32) -> bool {
        let Some(loginctl) = on_path("loginctl") else {
            return false;
        };
        let mut command = Command::new(loginctl);
        command.args(["show-user", &uid.to_string(), "--property=Linger"]);
        bounded_output(command).is_some_and(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .any(|line| line == "Linger=yes")
        })
    }

    fn on_path(name: &str) -> Option<PathBuf> {
        std::env::split_paths(&std::env::var_os("PATH")?)
            .map(|directory| directory.join(name))
            .find(|candidate| {
                fs::metadata(candidate)
                    .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
            })
    }

    /// `command`'s exit and output, or None when it could not start or did
    /// not end within SYSTEMD_ANSWER_LIMIT.
    fn bounded_output(mut command: Command) -> Option<Output> {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let deadline = Instant::now() + SYSTEMD_ANSWER_LIMIT;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return child.wait_with_output().ok(),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::System::Console::GetConsoleProcessList;
    use windows_sys::Win32::System::JobObjects::IsProcessInJob;
    use windows_sys::Win32::System::Threading::{
        CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, GetCurrentProcess,
    };

    /// Set for the second run, which removes it: a program moves once. It holds
    /// the error for which the second run is still in the job, or nothing.
    const RERUN_MARK: &str = "HMUX_USER_SCOPE_RERUN";
    /// How long the run that stayed passes on how the other one ended. Whoever
    /// starts a backend waits 15 seconds for its first answer.
    const PASSED_ON: Duration = Duration::from_secs(20);

    pub(super) fn scoped(_program: &Path, _args: &[&OsStr]) -> Option<Command> {
        None
    }

    fn in_a_job() -> io::Result<bool> {
        let mut inside = 0;
        // SAFETY: the pseudo handle needs no closing, and `inside` outlives
        // the call.
        if unsafe { IsProcessInJob(GetCurrentProcess(), std::ptr::null_mut(), &raw mut inside) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(inside != 0)
    }

    /// Whether this process has a console, with a window or without one. What it
    /// starts shares that. Without one, Windows opens a console window for each
    /// console program it starts, and closing that window ends the program.
    fn has_a_console() -> bool {
        let mut first = 0;
        // SAFETY: `first` is writable for the one entry named.
        unsafe { GetConsoleProcessList(&raw mut first, 1) != 0 }
    }

    fn second_run(refused: Option<i32>, flags: u32) -> io::Result<Child> {
        Command::new(std::env::current_exe()?)
            .args(std::env::args_os().skip(1))
            .env(
                RERUN_MARK,
                refused.map(|code| code.to_string()).unwrap_or_default(),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .creation_flags(flags | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
            .spawn()
    }

    /// # Safety
    ///
    /// No other thread may run in this process yet.
    pub(super) unsafe fn rerun() -> io::Result<()> {
        if let Some(mark) = std::env::var_os(RERUN_MARK) {
            // SAFETY: no other thread runs yet, by this function's contract.
            unsafe { std::env::remove_var(RERUN_MARK) };
            return match mark.to_str().and_then(|code| code.parse().ok()) {
                Some(code) => Err(io::Error::from_raw_os_error(code)),
                None => Ok(()),
            };
        }
        let (in_a_job, has_a_console) = (in_a_job()?, has_a_console());
        if !in_a_job && has_a_console {
            return Ok(());
        }
        // Whoever reads this program's output must not wait for the run that
        // stays. Standard error is still passed on, since a start that fails
        // says why there.
        crate::standard_handles::keep_from_children()?;
        let mut moved = if in_a_job {
            match second_run(None, CREATE_BREAKAWAY_FROM_JOB) {
                Err(refused) if !has_a_console => second_run(refused.raw_os_error(), 0)?,
                moved => moved?,
            }
        } else {
            second_run(None, 0)?
        };
        let deadline = Instant::now() + PASSED_ON;
        // From here on this run only ever ends: the other one is the program now.
        while Instant::now() < deadline {
            match moved.try_wait() {
                Ok(Some(status)) => std::process::exit(status.code().unwrap_or(1)),
                Ok(None) => thread::sleep(Duration::from_millis(50)),
                Err(_) => break,
            }
        }
        std::process::exit(0)
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    use std::ffi::OsStr;
    use std::io;
    use std::path::Path;
    use std::process::Command;

    pub(super) fn scoped(_program: &Path, _args: &[&OsStr]) -> Option<Command> {
        None
    }

    /// # Safety
    ///
    /// Nothing to keep here; the signature matches Linux's.
    pub(super) unsafe fn rerun() -> io::Result<()> {
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::platform::{
        Placement, SCOPE_PROPERTIES, accepted_properties, already_moved, expandable, placement,
        systemd_run_command, wants_own_scope,
    };
    use std::ffi::OsStr;
    use std::path::Path;

    #[test]
    fn a_login_session_and_the_user_manager_are_told_apart_by_the_control_group() {
        let cases = [
            (
                "0::/user.slice/user-1000.slice/session-4.scope\n",
                Placement::Login,
            ),
            (
                "0::/user.slice/user-1000.slice/user@1000.service/app.slice/dure-backend.service\n",
                Placement::UserManager,
            ),
            (
                "0::/user.slice/user-1000.slice/user@1000.service/app.slice/run-r1.scope\n",
                Placement::UserManager,
            ),
            // A desktop app's scope is under the user's systemd too.
            (
                "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-gnome-dure-41.scope\n",
                Placement::UserManager,
            ),
            // cgroup v1 names the systemd hierarchy; the others say nothing.
            (
                "12:pids:/user.slice/user-1000.slice/user@1000.service\n\
                 1:name=systemd:/user.slice/user-1000.slice/session-c2.scope\n",
                Placement::Login,
            ),
            ("0::/system.slice/ssh.service\n", Placement::Elsewhere),
            ("0::/\n", Placement::Elsewhere),
            (
                "0::/user.slice/user-1001.slice/session-4.scope\n",
                Placement::Elsewhere,
            ),
            (
                "0::/user.slice/user-1000.slice/user@1001.service\n",
                Placement::Elsewhere,
            ),
            ("0::/user.slice/user-1000.slice\n", Placement::Elsewhere),
            ("", Placement::Elsewhere),
        ];
        for (cgroup, expected) in cases {
            assert_eq!(placement(cgroup, 1000), expected, "{cgroup:?}");
        }
    }

    #[test]
    fn only_a_scope_that_lasts_as_long_as_the_caller_is_asked_for() {
        // Without lingering the user's systemd ends with the last logout,
        // where a login a host does not end keeps running.
        assert!(!wants_own_scope(Placement::Login, false));
        assert!(wants_own_scope(Placement::Login, true));
        // Under the user's systemd any unit is left, a service such as the
        // backend's boot service and an agent's or an app's scope alike.
        assert!(wants_own_scope(Placement::UserManager, false));
        assert!(!wants_own_scope(Placement::Elsewhere, true));
    }

    #[test]
    fn only_the_run_a_rerun_started_in_its_scope_stays_there() {
        // systemd-run keeps the process ID, so the run it starts finds its own.
        assert!(already_moved(Some(OsStr::new("4242")), 4242));
        // A process the moved one starts inherits the mark with another ID, and
        // moves out of that scope as any other.
        assert!(!already_moved(Some(OsStr::new("4242")), 5151));
        assert!(!already_moved(Some(OsStr::new("")), 4242));
        assert!(!already_moved(None, 4242));
    }

    #[test]
    fn systemd_run_runs_the_command_itself_in_a_scope_it_collects() {
        let command = systemd_run_command(
            Path::new("/usr/bin/systemd-run"),
            SCOPE_PROPERTIES[0],
            Path::new("/opt/dure/hmux-runtime"),
            &[OsStr::new("internal-hmux-host")],
        );
        assert_eq!(command.get_program(), "/usr/bin/systemd-run");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "--user",
                "--scope",
                "--quiet",
                "--collect",
                "--property=TasksMax=infinity",
                "--property=OOMPolicy=continue",
                "--",
                "/opt/dure/hmux-runtime",
                "internal-hmux-host",
            ]
        );
    }

    #[test]
    fn a_systemd_without_oom_policy_for_scopes_still_gives_one_without_a_task_limit() {
        let mut asked = 0;
        let accepted = accepted_properties(|properties| {
            asked += 1;
            !properties
                .iter()
                .any(|property| property.contains("OOMPolicy"))
        });
        assert_eq!(accepted, Some(&["--property=TasksMax=infinity"][..]));
        assert_eq!(asked, 2);
        // A systemd that refuses every scope keeps the process where it is.
        assert_eq!(accepted_properties(|_| false), None);
    }

    #[test]
    fn a_command_line_systemd_could_expand_stays_where_it_is() {
        assert!(expandable(Path::new("/home/a$b/dure"), &[]));
        assert!(expandable(
            Path::new("/opt/dure"),
            &[OsStr::new("--home"), OsStr::new("/home/${USER}/.dure")],
        ));
        assert!(!expandable(
            Path::new("/opt/dure/hmux-runtime"),
            &[OsStr::new("internal-hmux-host")],
        ));
    }
}
