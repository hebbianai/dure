//! Which processes keep a lock file open, and what they are.

use std::fs;
use std::path::Path;
use std::process::Command;

/// One entry for each process that has `path` open: its pid, parent, command
/// and arguments. A child that was forked and never reached its own program
/// shows its parent's command, so the entry also has what tells the two apart:
/// how long the process runs and what its threads do.
pub(super) fn describe_holders(path: &Path) -> String {
    // All of them before any detail, which takes longer than some may live.
    let shown: Vec<_> = holders(path)
        .into_iter()
        .map(|pid| (pid, process(pid)))
        .collect();
    if shown.is_empty() {
        return format!("no process has {} open any more", path.display());
    }
    let mut report = format!("{} is open in:", path.display());
    for (pid, process) in shown {
        report += &format!("\n{process}\n{}", detail(pid, path));
    }
    report
}

fn output(program: &str, arguments: &[&str]) -> String {
    match Command::new(program).args(arguments).output() {
        Ok(output) => {
            let text = [output.stdout, output.stderr].concat();
            String::from_utf8_lossy(&text).trim().to_owned()
        }
        Err(error) => format!("{program}: {error}"),
    }
}

fn process(pid: i32) -> String {
    let columns = "ppid=,pgid=,stat=,etime=,args=";
    let shown = output("ps", &["-ww", "-o", columns, "-p", &pid.to_string()]);
    format!("pid ppid pgid stat elapsed command: {pid} {shown}")
}

/// The processes that have `file` open.
#[cfg(target_os = "linux")]
pub(super) fn holders(file: &Path) -> Vec<i32> {
    let mut holders: Vec<i32> = fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .filter(|pid| !descriptors(*pid, file).is_empty())
        .collect();
    holders.sort_unstable();
    holders
}

/// The descriptors `pid` has `file` open at; none once it ended.
#[cfg(target_os = "linux")]
fn descriptors(pid: i32, file: &Path) -> Vec<String> {
    let file = dunce::canonicalize(file).unwrap();
    let Ok(open) = fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    open.flatten()
        .filter(|entry| fs::read_link(entry.path()).is_ok_and(|target| target == file))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

#[cfg(target_os = "linux")]
fn detail(pid: i32, file: &Path) -> String {
    let read = |name: &str| fs::read_to_string(format!("/proc/{pid}/{name}")).unwrap_or_default();
    let threads = fs::read_dir(format!("/proc/{pid}/task")).map_or(0, Iterator::count);
    let mut detail = format!(
        "  {threads} threads, the first waits in {:?}",
        read("wchan")
    );
    for fd in descriptors(pid, file) {
        // A `lock:` line names the process that took the lock, which a child
        // that inherited the descriptor did not.
        let information = read(&format!("fdinfo/{fd}"));
        let locks = information.lines().filter(|line| line.starts_with("lock:"));
        detail += &format!("\n  fd {fd} {}", locks.collect::<Vec<_>>().join("; "));
    }
    detail
}

/// The processes that have `file` open.
#[cfg(target_os = "macos")]
pub(super) fn holders(file: &Path) -> Vec<i32> {
    let file = dunce::canonicalize(file).unwrap();
    let pids = output(
        "/usr/sbin/lsof",
        &["-nP", "-t", "--", file.to_str().unwrap()],
    );
    pids.lines().filter_map(|pid| pid.parse().ok()).collect()
}

#[cfg(target_os = "macos")]
fn detail(pid: i32, _file: &Path) -> String {
    let pid = pid.to_string();
    let sample = output("/usr/bin/sample", &[&pid, "1", "-file", "/dev/stdout"]);
    // What follows the stacks lists every library it has loaded.
    let stacks = sample.split("Binary Images:").next().unwrap_or_default();
    stacks.to_owned()
}
