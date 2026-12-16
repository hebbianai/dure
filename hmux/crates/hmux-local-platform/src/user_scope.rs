//! A process's own scope of the user's systemd, which it keeps after the
//! user's login ends (#1948, #1429) and which a shutdown stops on its own
//! (#1430).
//!
//! logind gives each login its own control group. On a host set to end a
//! user's processes at logout (`KillUserProcesses=yes`), closing the login
//! ends everything in that group, however the processes detached. The user's
//! systemd (`user@UID.service`) keeps running after the last logout only while
//! the user lingers. A process in its own transient scope of that manager
//! therefore outlives the login only when the user lingers, or when its caller
//! already runs under that manager, which then keeps both alike. Its own scope
//! also lets systemd-oomd and a shutdown act on it alone: a shutdown stops a
//! scope with SIGTERM first, where a service ends what it leaves running by
//! its own rules. The backend's boot service leaves it running
//! (`KillMode=process`), so there a shutdown ended it with SIGKILL.
//!
//! `systemd-run --user --scope` makes the scope around itself and then runs the
//! command in its place, so the process keeps its ID, start time, session,
//! environment and descriptors. The scope keeps what a login's scope and the
//! backend's service allow: no task limit, and a build the kernel ends for
//! memory ends only itself. Without a user systemd that gives such a scope,
//! and on other systems, the process starts where its caller runs.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::Command;

/// When a process gets its own scope of the user's systemd.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UserScope {
    /// Wherever that scope lasts at least as long as the caller: the caller
    /// runs under the user's systemd, or in a login of a user who lingers.
    /// Each agent's Host gets one, so an agent outlives the login and is ended
    /// on its own.
    Own,
    /// Only to leave a login of a user who lingers, or a service of the user's
    /// systemd, such as the backend's boot service. A scope there is kept,
    /// the process's own included, so a process that runs itself again in its
    /// own scope moves once: the backend.
    OutsideLoginOrService,
}

/// `program` with `args`, started in its own scope of the user's systemd when
/// `scope` asks for one here, and otherwise where the caller runs.
pub fn command(program: &Path, args: &[&OsStr], scope: UserScope) -> Command {
    platform::scoped(program, args, scope).unwrap_or_else(|| {
        let mut command = Command::new(program);
        command.args(args);
        command
    })
}

/// Runs this process again, in place and with the same arguments, in its own
/// scope of the user's systemd when `scope` asks for one here. Returns only
/// when the process stays where it is, with the error when a move could not
/// start.
pub fn rerun_in_own_scope(scope: UserScope) -> io::Result<()> {
    platform::rerun(scope)
}

#[cfg(target_os = "linux")]
mod platform {
    use super::UserScope;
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

    /// Where systemd placed a process, by its control group.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(super) enum Placement {
        /// A login session's scope, which logind may end at logout.
        Login,
        /// A scope of the user's own systemd, `user@UID.service`: the
        /// process's own, or an app's or a terminal's.
        ManagerScope,
        /// Any other unit of the user's own systemd, such as a service, which
        /// ends what it leaves running by its own rules.
        ManagerService,
        /// Anywhere else: a system service, a container, another user's tree.
        Elsewhere,
    }

    pub(super) fn wants_own_scope(scope: UserScope, placement: Placement, lingers: bool) -> bool {
        match placement {
            Placement::Login => lingers,
            Placement::ManagerService => true,
            Placement::ManagerScope => scope == UserScope::Own,
            Placement::Elsewhere => false,
        }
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
            // The innermost unit decides; a delegated unit's own groups below
            // it and the slices above it are not units that hold processes.
            match units.rfind(|name| name.ends_with(".scope") || name.ends_with(".service")) {
                Some(innermost) if innermost.ends_with(".scope") => Placement::ManagerScope,
                _ => Placement::ManagerService,
            }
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

    pub(super) fn scoped(program: &Path, args: &[&OsStr], scope: UserScope) -> Option<Command> {
        if expandable(program, args) {
            return None;
        }
        // SAFETY: getuid has no arguments and cannot fail.
        let uid = unsafe { libc::getuid() };
        let placement = placement(&fs::read_to_string("/proc/self/cgroup").ok()?, uid);
        let lingers = placement == Placement::Login && user_lingers(uid);
        if !wants_own_scope(scope, placement, lingers) {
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

    pub(super) fn rerun(scope: UserScope) -> io::Result<()> {
        let program = std::env::current_exe()?;
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        let args: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
        match scoped(&program, &args, scope) {
            Some(mut command) => Err(command.exec()),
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

#[cfg(not(target_os = "linux"))]
mod platform {
    use super::UserScope;
    use std::ffi::OsStr;
    use std::io;
    use std::path::Path;
    use std::process::Command;

    pub(super) fn scoped(_program: &Path, _args: &[&OsStr], _scope: UserScope) -> Option<Command> {
        None
    }

    pub(super) fn rerun(_scope: UserScope) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::UserScope;
    use super::platform::{
        Placement, SCOPE_PROPERTIES, accepted_properties, expandable, placement,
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
                Placement::ManagerService,
            ),
            (
                "0::/user.slice/user-1000.slice/user@1000.service/app.slice/run-r1.scope\n",
                Placement::ManagerScope,
            ),
            // A desktop app's or a terminal's scope, and a group of its own
            // that a delegated unit made below it.
            (
                "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-gnome-dure-41.scope\n",
                Placement::ManagerScope,
            ),
            (
                "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-dure@a1.service/payload\n",
                Placement::ManagerService,
            ),
            // The manager's own group, as cgroup v1 may leave it.
            (
                "1:name=systemd:/user.slice/user-1000.slice/user@1000.service\n",
                Placement::ManagerService,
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
        for scope in [UserScope::Own, UserScope::OutsideLoginOrService] {
            // Without lingering the user's systemd ends with the last logout,
            // where a login a host does not end keeps running.
            assert!(!wants_own_scope(scope, Placement::Login, false));
            assert!(wants_own_scope(scope, Placement::Login, true));
            assert!(!wants_own_scope(scope, Placement::Elsewhere, true));
            // A service such as the backend's boot service leaves its
            // processes to a shutdown's SIGKILL; a scope is stopped with
            // SIGTERM first.
            assert!(wants_own_scope(scope, Placement::ManagerService, false));
        }
        assert!(wants_own_scope(
            UserScope::Own,
            Placement::ManagerScope,
            false
        ));
        // The backend keeps a scope it already has, its own included; moving
        // again would never settle.
        assert!(!wants_own_scope(
            UserScope::OutsideLoginOrService,
            Placement::ManagerScope,
            true
        ));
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
