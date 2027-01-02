use super::*;
use crate::os::process_start_time;
use std::process::{Child, Command, Stdio};

/// A child stopped and reaped when the test ends, however it ends.
struct Running(Child);

impl Running {
    /// `program` itself. std's spawn returns once the program has replaced
    /// the forked child, so its name stays the same unless it execs again:
    /// use it for a program that doesn't, such as `sleep`, not `/bin/sh`.
    fn program(program: &str, arguments: &[&str]) -> Self {
        Self(Command::new(program).args(arguments).spawn().unwrap())
    }

    fn shell(script: &str, arguments: &[&str]) -> Self {
        Self(
            Command::new("/bin/sh")
                .args(["-c", script])
                .args(arguments)
                .spawn()
                .unwrap(),
        )
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }

    fn stop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

fn listed(pid: u32) -> Option<Listed> {
    list(usize::MAX)
        .unwrap()
        .0
        .into_iter()
        .find(|process| process.pid == pid)
}

/// `ps -o <columns>= -p <pid>`, its words.
fn ps(columns: &str, pid: u32) -> Vec<String> {
    let output = Command::new("ps")
        .args(["-o", columns, "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8(output.stdout)
        .unwrap()
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_process_is_listed_as_ps_shows_it() {
    // Not through /bin/sh: on macOS that starts as `sh` and then becomes
    // `bash`, and a read on each side of that showed `sh` against `bash`.
    let child = Running::program("sleep", &["300"]);
    let process = listed(child.pid()).expect("the child is listed");
    let shown = ps("ppid=,pgid=,tpgid=", child.pid());
    assert_eq!(
        shown,
        [
            process.parent_pid.to_string(),
            process.process_group.to_string(),
            process.foreground_process_group.to_string(),
        ]
    );
    assert_eq!(process.parent_pid, std::process::id());
    assert_eq!(process.start_time, process_start_time(child.pid()));
    assert!(process.start_time.is_some());
    // The short name `ps` keeps.
    #[cfg(target_os = "macos")]
    let name = ps("ucomm=", child.pid());
    #[cfg(target_os = "linux")]
    let name = ps("comm=", child.pid());
    assert_eq!(std::slice::from_ref(&process.name), name.as_slice());
    assert!(!process.zombie);
    #[cfg(target_os = "linux")]
    assert_eq!(
        process.session_id.map(|session| session.to_string()),
        ps("sid=", child.pid()).first().cloned()
    );
}

#[test]
fn a_command_line_is_what_ps_shows() {
    // Not through /bin/sh, as above: a read while that replaces itself on macOS
    // finds no arguments. `cat` waits for its input, which stays open, and
    // never gets to the files it is told to read after that.
    let child = Running(
        Command::new("/bin/cat")
            .args(["-", "probe", "two words", "\u{c548}\u{b155}"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let shown = Command::new("ps")
        .args(["-o", "command=", "-p", &child.pid().to_string()])
        .output()
        .unwrap();
    let shown = String::from_utf8_lossy(&shown.stdout).trim_end().to_owned();
    let (read, wait) = command_line(child.pid()).expect("the child's command line");
    assert_eq!(wait, None);
    // `ps` escapes what it cannot print; this reads the arguments as they are.
    assert_eq!(read, "/bin/cat - probe two words \u{c548}\u{b155}");
    assert_eq!(
        shown.split_whitespace().take(5).collect::<Vec<_>>(),
        read.split_whitespace().take(5).collect::<Vec<_>>()
    );
}

#[test]
fn a_process_that_exits_is_skipped_rather_than_an_error() {
    let mut child = Running::shell("sleep 300; :", &[]);
    let pid = child.pid();
    assert!(listed(pid).is_some());
    child.stop();
    assert!(listed(pid).is_none());
    assert_eq!(command_line(pid), None);
}

#[test]
fn the_kernel_is_not_listed_as_a_process() {
    assert!(
        list(usize::MAX)
            .unwrap()
            .0
            .iter()
            .all(|process| process.pid != 0)
    );
}

/// A child that exited and is not reaped yet is listed as a zombie, as `ps`
/// shows it.
#[test]
fn an_unreaped_child_is_listed_as_a_zombie() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "exit 0"])
        .spawn()
        .unwrap();
    let pid = child.id();
    assert!(!process_has_ended(std::process::id()));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let process = loop {
        if let Some(process) = listed(pid).filter(|process| process.zombie) {
            break process;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the child never exited"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    #[cfg(target_os = "macos")]
    assert_eq!(
        ps("state=", pid).first().map(|state| &state[..1]),
        Some("Z")
    );
    #[cfg(target_os = "linux")]
    assert_eq!(ps("stat=", pid).first().map(|state| &state[..1]), Some("Z"));
    assert_eq!(command_line(pid), None);
    assert!(process_has_ended(pid), "it waits to be collected");
    child.wait().unwrap();
    assert!(listed(process.pid).is_none());
    assert!(process_has_ended(pid), "none has the ID");
    assert!(!process_has_ended(1), "another user's");
    assert!(!process_has_ended(0) && !process_has_ended(u32::MAX));
}

#[test]
fn a_listing_past_its_limit_says_so() {
    let (listed, truncated) = list(1).unwrap();
    assert_eq!(listed.len(), 1);
    assert!(truncated);
    assert!(!list(usize::MAX).unwrap().1);
}

#[test]
fn a_process_without_a_command_line_shows_its_name() {
    #[cfg(target_os = "macos")]
    {
        assert_eq!(
            shown_without_command_line("kworker/0:1", false),
            "(kworker/0:1)"
        );
        assert_eq!(shown_without_command_line("sh", true), "<defunct>");
    }
    #[cfg(target_os = "linux")]
    {
        assert_eq!(
            shown_without_command_line("kworker/0:1", false),
            "[kworker/0:1]"
        );
        assert_eq!(shown_without_command_line("sh", true), "[sh] <defunct>");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn procargs_are_read_to_the_argument_count_and_no_further() {
    let mut bytes = 2_i32.to_ne_bytes().to_vec();
    bytes.extend_from_slice(b"/usr/bin/claude\0\0\0\0claude\0--resume\0HOME=/Users/a\0");
    assert_eq!(
        imp::command_line(&bytes).as_deref(),
        Some("claude --resume")
    );
    let mut three = 3_i32.to_ne_bytes().to_vec();
    three.extend_from_slice(b"/bin/sh\0sh\0-c\0");
    assert_eq!(imp::command_line(&three[..three.len() - 1]), None);
    // Fewer arguments than counted: not read rather than guessed.
    assert_eq!(imp::command_line(&three), None);
    assert_eq!(imp::command_line(&0_i32.to_ne_bytes()), None);
    assert_eq!(imp::command_line(&[1, 0]), None);
}

#[cfg(target_os = "linux")]
#[test]
fn a_stat_line_is_read_past_a_name_with_spaces_and_parentheses() {
    let stat =
        "4242 (my (odd) name) S 1 4242 4200 34816 4242 4194560 0 0 0 0 0 0 0 0 20 0 1 0 98765 0 0";
    let process = imp::parse_stat(4242, stat).unwrap();
    assert_eq!(process.name, "my (odd) name");
    assert_eq!(process.parent_pid, 1);
    assert_eq!(process.process_group, 4242);
    assert_eq!(process.session_id, Some(4200));
    assert_eq!(process.foreground_process_group, 4242);
    assert_eq!(process.start_time, Some(98765));
    assert!(!process.zombie);
    assert!(imp::parse_stat(1, "1 (init").is_none());
    assert_eq!(
        imp::command_line(b"node\0/opt/claude/cli.js\0--print\x07\0").as_deref(),
        Some("node /opt/claude/cli.js --print?")
    );
    assert_eq!(imp::command_line(b""), None);
}
