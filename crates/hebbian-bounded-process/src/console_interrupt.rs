//! Ctrl+C for one program, on Windows, where it isn't a signal to a process
//! but goes to every program of a console. So the program gets a console of
//! its own, and a second short-lived process joins that console to send it:
//! a process has one console at a time, and the caller's own holds the
//! programs it started.

use std::io;
use std::os::windows::process::CommandExt as _;
use std::process::Command;
use std::sync::{Mutex, PoisonError};

use windows_sys::Win32::System::Console::{
    AttachConsole, CTRL_C_EVENT, GenerateConsoleCtrlEvent, SetConsoleCtrlHandler,
};
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, DETACHED_PROCESS};

/// Starts a program that receives Ctrl+C, in a console without a window that
/// nothing but its own children share: `spawn` gets the creation flags.
///
/// A program started in a process group of its own, as Dure's backend is,
/// ignores Ctrl+C and hands that on to its children. So the calling process
/// stops ignoring it while `spawn` runs, and ignores it afterwards.
///
/// # Errors
///
/// The program doesn't start, or Windows does not let this process receive
/// Ctrl+C again.
pub fn spawn_receiving_ctrl_c<T>(spawn: impl FnOnce(u32) -> io::Result<T>) -> io::Result<T> {
    /// What this process does is one setting for all its threads.
    static STARTS: Mutex<()> = Mutex::new(());

    struct IgnoresAgain;
    impl Drop for IgnoresAgain {
        fn drop(&mut self) {
            // SAFETY: without a handler the call only sets this process's mark.
            unsafe { SetConsoleCtrlHandler(None, 1) };
        }
    }

    let _one_at_a_time = STARTS.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: without a handler the call only clears this process's own mark.
    if unsafe { SetConsoleCtrlHandler(None, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _ignores_again = IgnoresAgain;
    spawn(CREATE_NO_WINDOW)
}

/// Starts the process that calls [`send_ctrl_c`] without a console, so it can
/// join another one.
pub fn sends_ctrl_c(command: &mut Command) -> &mut Command {
    command.creation_flags(DETACHED_PROCESS)
}

/// Sends Ctrl+C to the program with the ID `process` and to all that share its
/// console. For a process started with [`sends_ctrl_c`]. The caller of that
/// process holds the program's handle, so its ID can't have become another's.
///
/// # Errors
///
/// The program has ended or has no console.
pub fn send_ctrl_c(process: u32) -> io::Result<()> {
    // SAFETY: the calls take plain numbers and no handler. This process
    // ignores the event, which it would receive as part of the console.
    let sent = unsafe {
        AttachConsole(process) != 0
            && SetConsoleCtrlHandler(None, 1) != 0
            && GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) != 0
    };
    if sent {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::{send_ctrl_c, sends_ctrl_c, spawn_receiving_ctrl_c};
    use std::io::{BufRead as _, BufReader};
    use std::os::windows::process::CommandExt as _;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};

    /// Which part this test program plays when a test starts it again.
    const PART: &str = "CONSOLE_INTERRUPT_TEST_PART";
    const INTERRUPTED: i32 = 73;
    const LEFT_ALONE: i32 = 74;

    static CAME: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn note(_event: u32) -> i32 {
        CAME.store(true, Ordering::SeqCst);
        1
    }

    fn part(name: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "console_interrupt::tests::plays_a_part"])
            .args(["--nocapture", "--test-threads=1"])
            .env(PART, name);
        command
    }

    /// A program that says when it can be interrupted.
    fn listener() -> Child {
        let mut command = part("listen");
        command.stdout(Stdio::piped());
        let mut child =
            spawn_receiving_ctrl_c(|flags| command.creation_flags(flags).spawn()).unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        while !line.contains("listening") {
            line.clear();
            assert_ne!(output.read_line(&mut line).unwrap(), 0, "it didn't start");
        }
        // Read to its end, so the program can always write.
        std::thread::spawn(move || std::io::copy(&mut output, &mut std::io::sink()));
        child
    }

    fn interrupt(process: u32) -> bool {
        sends_ctrl_c(&mut part(&process.to_string()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    #[test]
    fn plays_a_part() {
        match std::env::var(PART).as_deref() {
            Err(_) => {}
            Ok("listen") => {
                // SAFETY: the handler only sets a flag.
                assert_ne!(unsafe { SetConsoleCtrlHandler(Some(note), 1) }, 0);
                println!("listening");
                for _ in 0..100 {
                    if CAME.load(Ordering::SeqCst) {
                        std::process::exit(INTERRUPTED);
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                std::process::exit(LEFT_ALONE);
            }
            Ok("backend") => {
                let (mut meant, mut other) = (listener(), listener());
                // It has no handler, so it would end here if it didn't ignore it.
                assert!(interrupt(std::process::id()));
                assert!(interrupt(meant.id()));
                assert_eq!(meant.wait().unwrap().code(), Some(INTERRUPTED));
                assert!(!interrupt(meant.id()), "it had ended");
                assert_eq!(other.wait().unwrap().code(), Some(LEFT_ALONE));
                std::process::exit(INTERRUPTED);
            }
            Ok(process) => {
                let sent = send_ctrl_c(process.parse().unwrap()).is_ok();
                std::process::exit(i32::from(!sent));
            }
        }
    }

    /// The caller is started as Dure's backend is, so it ignores Ctrl+C itself.
    #[test]
    fn ctrl_c_reaches_only_the_program_it_is_meant_for() {
        let output = part("backend")
            .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(INTERRUPTED),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
