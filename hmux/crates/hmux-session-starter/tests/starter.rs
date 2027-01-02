//! The starter as its own process: this test program again, which serves the
//! order as the starter does, for the process that started it.
#![cfg(target_os = "macos")]

use std::ffi::{CString, c_char, c_void};
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use hmux_session_starter::caller::no_other_process_counted;
use hmux_session_starter::desk::{Desk, Report};
use hmux_session_starter::order::{LABEL_PREFIX, Order};

const SERVICE: &str = "HMUX_SESSION_STARTER_TEST_SERVICE";
const DURE: &str = "HMUX_SESSION_STARTER_TEST_DURE";
const MODE: &str = "HMUX_SESSION_STARTER_TEST_MODE";

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(20)
}

/// Making a socket pair and starting a program take turns. macOS marks a new
/// socket close-on-exec only after making it, so a program that another test
/// starts in between keeps this test's end open, and a close that the test
/// waits for comes only when that program ends.
static TURNS: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURNS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn pair() -> (UnixStream, UnixStream) {
    let _turn = turn();
    UnixStream::pair().unwrap()
}

fn spawn(command: &mut Command) -> Child {
    let _turn = turn();
    command.spawn().unwrap()
}

/// Not a test of its own: the starter of the tests below.
#[test]
fn starter() {
    match std::env::var(MODE).ok().as_deref() {
        Some("clean") => {
            let service = std::env::var(SERVICE).unwrap();
            let dure: u32 = std::env::var(DURE).unwrap().parse().unwrap();
            assert!(no_other_process_counted());
            let _ = hmux_session_starter::serve(
                &service,
                |token| token[5] == dure,
                no_other_process_counted,
            );
            return;
        }
        Some("child") => {
            let mut child = Command::new("/bin/sleep")
                .arg("30")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let clean = no_other_process_counted();
            let refused = hmux_session_starter::serve(
                "io.hebbian.ade.session-starter.never",
                |_| true,
                no_other_process_counted,
            );
            let _ = child.kill();
            let _ = child.wait();
            assert!(!clean);
            assert_eq!(
                refused.unwrap_err().kind(),
                std::io::ErrorKind::PermissionDenied
            );
            return;
        }
        Some("orphan") => {
            let output = Command::new("/bin/sh")
                .args(["-c", "/bin/sleep 30 </dev/null >/dev/null 2>&1 & echo $!"])
                .output()
                .unwrap();
            assert!(output.status.success());
            let orphan: libc::pid_t = String::from_utf8(output.stdout)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let clean = no_other_process_counted();
            let refused = hmux_session_starter::serve(
                "io.hebbian.ade.session-starter.never",
                |_| true,
                no_other_process_counted,
            );
            // SAFETY: `orphan` is the pid started by this test above.
            unsafe { libc::kill(orphan, libc::SIGKILL) };
            assert!(!clean);
            assert_eq!(
                refused.unwrap_err().kind(),
                std::io::ErrorKind::PermissionDenied
            );
            return;
        }
        Some("plain") => {
            assert!(!no_other_process_counted());
            return;
        }
        Some("drop-and-serve") => {
            let service = std::env::var(SERVICE).unwrap();
            hmux_session_starter::drop_inherited_files().unwrap();
            // Reject the asker (matching `caller::may_ask` on an unsigned test
            // binary) so `serve` returns `Ok(())` without exec'ing `launchctl`.
            let _ = hmux_session_starter::serve(&service, |_| false, no_other_process_counted);
            return;
        }
        Some("null-stdio") => {
            hmux_session_starter::drop_inherited_files().unwrap();
            // SAFETY: `/dev/null` is a C string and `stat` structs are zero-initialized.
            unsafe {
                let mut null_stat: libc::stat = std::mem::zeroed();
                assert_eq!(libc::stat(c"/dev/null".as_ptr(), &mut null_stat), 0);
                for fd in [libc::STDIN_FILENO, libc::STDOUT_FILENO, libc::STDERR_FILENO] {
                    let mut fd_stat: libc::stat = std::mem::zeroed();
                    assert_eq!(libc::fstat(fd, &mut fd_stat), 0);
                    assert_eq!(
                        (fd_stat.st_dev, fd_stat.st_ino),
                        (null_stat.st_dev, null_stat.st_ino)
                    );
                }
            }
            return;
        }
        Some(other) => panic!("unknown test mode: {other}"),
        None => {}
    }
    let Ok(service) = std::env::var(SERVICE) else {
        return;
    };
    let dure: u32 = std::env::var(DURE).unwrap().parse().unwrap();
    // A plain child here, not a launchd job, so the clean-start check is tested
    // below on disclaimed processes; this serves the order itself.
    let _ = hmux_session_starter::serve(&service, |token| token[5] == dure, || true);
}

fn spawn_disclaimed_program(
    program: &std::path::Path,
    extra_args: &[&str],
    env: &[(&str, String)],
    dup2_fds: &[(libc::c_int, libc::c_int)],
) -> libc::pid_t {
    type SetDisclaim =
        unsafe extern "C" fn(*mut libc::posix_spawnattr_t, libc::c_int) -> libc::c_int;
    let path = CString::new(program.as_os_str().as_bytes()).unwrap();
    let mut args = vec![path.clone()];
    args.extend(extra_args.iter().map(|arg| CString::new(*arg).unwrap()));
    let mut argv: Vec<*mut c_char> = args.iter().map(|arg| arg.as_ptr().cast_mut()).collect();
    argv.push(std::ptr::null_mut());
    let envs: Vec<CString> = env
        .iter()
        .map(|(name, value)| CString::new(format!("{name}={value}")).unwrap())
        .collect();
    let mut envp: Vec<*mut c_char> = envs.iter().map(|entry| entry.as_ptr().cast_mut()).collect();
    envp.push(std::ptr::null_mut());

    // SAFETY: `attr` and `actions` are initialized and destroyed once; all C
    // strings live across `posix_spawn`.
    unsafe {
        let mut attr: libc::posix_spawnattr_t = std::ptr::null_mut();
        assert_eq!(libc::posix_spawnattr_init(&mut attr), 0);
        let found = libc::dlsym(
            libc::RTLD_DEFAULT,
            c"responsibility_spawnattrs_setdisclaim".as_ptr(),
        );
        assert!(
            !found.is_null(),
            "responsibility_spawnattrs_setdisclaim missing"
        );
        let set_disclaim: SetDisclaim = std::mem::transmute::<*mut c_void, SetDisclaim>(found);
        assert_eq!(set_disclaim(&mut attr, 1), 0);
        let mut actions: libc::posix_spawn_file_actions_t = std::ptr::null_mut();
        let actions_ptr = if dup2_fds.is_empty() {
            std::ptr::null()
        } else {
            assert_eq!(libc::posix_spawn_file_actions_init(&mut actions), 0);
            for &(from, to) in dup2_fds {
                assert_eq!(
                    libc::posix_spawn_file_actions_adddup2(&mut actions, from, to),
                    0
                );
            }
            std::ptr::from_ref(&actions)
        };
        let mut pid: libc::pid_t = 0;
        let spawning = turn();
        let code = libc::posix_spawn(
            &mut pid,
            path.as_ptr(),
            actions_ptr,
            &attr,
            argv.as_ptr(),
            envp.as_ptr(),
        );
        drop(spawning);
        if !dup2_fds.is_empty() {
            libc::posix_spawn_file_actions_destroy(&mut actions);
        }
        libc::posix_spawnattr_destroy(&mut attr);
        assert_eq!(code, 0, "posix_spawn failed with {code}");
        pid
    }
}

fn spawn_disclaimed(env: &[(&str, String)]) -> libc::pid_t {
    spawn_disclaimed_program(
        &std::env::current_exe().unwrap(),
        &["--exact", "starter", "--nocapture"],
        env,
        &[],
    )
}

fn wait_pid(pid: libc::pid_t) -> libc::c_int {
    let mut status: libc::c_int = 0;
    // SAFETY: `pid` is a child started by this test.
    assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
    status
}

fn started_starter(desk: &Desk, dure: u32) -> Child {
    spawn(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "starter", "--nocapture"])
            .env(SERVICE, desk.name())
            .env(DURE, dure.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null()),
    )
}

/// No launchd job has this name, so the starter's last step finds nothing.
fn label() -> String {
    format!("{LABEL_PREFIX}test-{}", std::process::id())
}

fn shell(script: &str) -> Order {
    Order {
        label: label(),
        folder: "/private/tmp".into(),
        umask: 0o27,
        open_files: 1234,
        program: "/bin/sh".into(),
        arguments: vec!["-c".into(), script.into()],
        environment: vec![("GIVEN".into(), "by Dure".into())],
    }
}

#[test]
fn it_starts_what_the_order_says_and_reports_the_end() {
    let desk = Desk::open().unwrap();
    let mut starter = started_starter(&desk, std::process::id());
    let (input, mut into_input) = pair();
    let (mut from_output, output) = pair();
    let errors = std::fs::File::open("/dev/null").unwrap();
    let order = shell(
        "read line; echo \"$line|$GIVEN|${HOME-none}|$(pwd)|$(umask)|$(ulimit -n)|$(ps -o pgid= -p $$ | tr -d ' ')\"; exit 73",
    );
    let pid = starter.id();
    let files = [input.as_fd(), output.as_fd(), errors.as_fd()];
    let token = desk
        .give(&order, files, |token| token[5] == pid, soon())
        .unwrap();
    drop((input, output));
    let Report::Started(host) = desk.hear(&token, soon()).unwrap() else {
        panic!("nothing was started");
    };
    // It waits for its input: only then does Dure send what to run.
    into_input.write_all(b"packet\n").unwrap();
    drop(into_input);
    let mut said = String::new();
    from_output.read_to_string(&mut said).unwrap();
    assert_eq!(
        said.trim_end(),
        format!("packet|by Dure|none|/private/tmp|0027|1234|{host}")
    );
    let Report::Ended(status) = desk.hear(&token, soon()).unwrap() else {
        panic!("the end was not reported");
    };
    assert_eq!(status.code(), Some(73));
    starter.wait().unwrap();
}

#[test]
fn it_says_when_nothing_could_be_started() {
    let desk = Desk::open().unwrap();
    let mut starter = started_starter(&desk, std::process::id());
    let null = std::fs::File::open("/dev/null").unwrap();
    let mut order = shell("");
    order.program = "/nowhere/hmux-runtime".into();
    let pid = starter.id();
    let token = desk
        .give(&order, [null.as_fd(); 3], |token| token[5] == pid, soon())
        .unwrap();
    assert_eq!(
        desk.hear(&token, soon()).unwrap(),
        Report::NotStarted(2) // ENOENT
    );
    starter.wait().unwrap();
}

#[test]
fn it_starts_nothing_for_another_program() {
    let desk = Desk::open().unwrap();
    // This starter serves launchd only.
    let mut starter = started_starter(&desk, 1);
    let (mut from_output, output) = pair();
    let null = std::fs::File::open("/dev/null").unwrap();
    let pid = starter.id();
    let files = [null.as_fd(), output.as_fd(), null.as_fd()];
    desk.give(
        &shell("echo started"),
        files,
        |token| token[5] == pid,
        soon(),
    )
    .unwrap();
    drop(output);
    starter.wait().unwrap();
    let mut said = String::new();
    from_output.read_to_string(&mut said).unwrap();
    assert_eq!(said, "");
}

#[test]
fn a_disclaimed_starter_begins_clean_and_serves_an_order() {
    let desk = Desk::open().unwrap();
    let pid = spawn_disclaimed(&[
        (MODE, "clean".into()),
        (SERVICE, desk.name().into()),
        (DURE, std::process::id().to_string()),
    ]);
    let (mut from_output, output) = pair();
    let null = std::fs::File::open("/dev/null").unwrap();
    let files = [null.as_fd(), output.as_fd(), null.as_fd()];
    let token = desk
        .give(
            &shell("echo clean"),
            files,
            |token| token[5] == pid as u32,
            soon(),
        )
        .unwrap();
    drop(output);
    let Report::Started(_) = desk.hear(&token, soon()).unwrap() else {
        panic!("nothing was started");
    };
    let mut said = String::new();
    from_output.read_to_string(&mut said).unwrap();
    assert_eq!(said.trim_end(), "clean");
    let Report::Ended(status) = desk.hear(&token, soon()).unwrap() else {
        panic!("the end was not reported");
    };
    assert_eq!(status.code(), Some(0));
    wait_pid(pid);
}

#[test]
fn a_starter_with_another_process_counted_to_it_refuses() {
    for mode in ["child", "orphan"] {
        let pid = spawn_disclaimed(&[(MODE, mode.into())]);
        let status = wait_pid(pid);
        assert!(
            libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
            "{mode}: child exited with status {status}"
        );
    }
    let plain = spawn(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "starter", "--nocapture"])
            .env(MODE, "plain"),
    )
    .wait()
    .unwrap();
    assert!(plain.success());
}

#[test]
fn an_inherited_file_is_closed_before_the_starter_asks() {
    let desk = Desk::open().unwrap();
    let (extra_read, extra_write) = pair();
    let (out_read, out_write) = pair();
    extra_read.set_nonblocking(true).unwrap();
    out_read.set_nonblocking(true).unwrap();
    let inherited_fd = if extra_write.as_raw_fd() == 100 {
        101
    } else {
        100
    };
    let test_exe = std::env::current_exe().unwrap();
    let pid = spawn_disclaimed_program(
        &test_exe,
        &["--exact", "starter", "--nocapture", "--test-threads=1"],
        &[
            (MODE, "drop-and-serve".into()),
            (SERVICE, desk.name().into()),
        ],
        &[
            (extra_write.as_raw_fd(), inherited_fd),
            (out_write.as_raw_fd(), libc::STDOUT_FILENO),
        ],
    );
    drop((extra_write, out_write));
    let null = std::fs::File::open("/dev/null").unwrap();
    desk.give(
        &shell("exit 0"),
        [null.as_fd(); 3],
        |token| {
            if token[5] != pid as u32 {
                return false;
            }
            // Both inherited descriptors are already closed while the starter
            // is still alive and asking for its order. Drain any libtest banner
            // written to stdout before `starter()` ran and require EOF (not
            // WouldBlock) on both pipes.
            assert_eq!((&extra_read).read(&mut [0; 1]).unwrap(), 0);
            let mut buf = [0u8; 256];
            loop {
                match (&out_read).read(&mut buf) {
                    Ok(0) => break,
                    Ok(_) => continue,
                    Err(error) => panic!("stdout was not closed before asking: {error}"),
                }
            }
            true
        },
        soon(),
    )
    .unwrap();
    let status = wait_pid(pid);
    assert!(
        libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
        "starter exited with status {status}"
    );

    let stdio = spawn(
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "starter", "--nocapture", "--test-threads=1"])
            .env(MODE, "null-stdio"),
    )
    .wait()
    .unwrap();
    assert!(stdio.success());
}

#[test]
fn unsigned_shared_executable_refuses_starter_mode_even_with_service_arg() {
    let desk = Desk::open().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_hmux-session-starter"))
        .arg(desk.name())
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "unsigned shared executable must not enter starter mode"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("dure:"),
        "expected loader error on stderr, got: {stderr}"
    );
}

#[test]
fn shared_executable_loads_and_runs_bundled_app_library() {
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("Dure.app");
    let macos = app.join("Contents/MacOS");
    let frameworks = app.join("Contents/Frameworks");
    std::fs::create_dir_all(&macos).unwrap();
    std::fs::create_dir_all(&frameworks).unwrap();

    let exe = macos.join("dure");
    std::fs::copy(env!("CARGO_BIN_EXE_hmux-session-starter"), &exe).unwrap();

    let marker = root.path().join("ran.txt");
    let source = root.path().join("stub_app.c");
    std::fs::write(
        &source,
        "#include <stdio.h>\n#include <stdlib.h>\n\
         void dure_app_run(void) {\n\
           const char *p = getenv(\"DURE_TEST_MARKER\");\n\
           if (!p) exit(91);\n\
           FILE *f = fopen(p, \"wb\");\n\
           if (!f) exit(92);\n\
           fputs(\"ok\", f);\n\
           fclose(f);\n\
         }\n",
    )
    .unwrap();
    let dylib = frameworks.join(hmux_session_starter::app_loader::APP_LIBRARY_NAME);
    let compile = Command::new("/usr/bin/clang")
        .args(["-dynamiclib", "-o"])
        .arg(&dylib)
        .arg(&source)
        .status()
        .unwrap();
    assert!(
        compile.success(),
        "failed to compile stub libdure_app.dylib"
    );

    let output = Command::new(&exe)
        .env("DURE_TEST_MARKER", &marker)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "shared executable failed to run bundled dylib: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "ok");
}
