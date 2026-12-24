//! Who keeps a lock file open, for the failure of a test that expected it free.

use std::fs;
use std::path::Path;
use std::process::Command;

/// One entry for each process that has `path` open: its pid, parent, command
/// and arguments. A child that was forked and never reached its own program
/// shows its parent's command, so the entry also has what tells the two apart:
/// how long the process runs and what its threads do.
pub(super) fn lock_holders(path: &Path) -> String {
    let holders = holders(path);
    if holders.is_empty() {
        return format!("no process has {} open any more", path.display());
    }
    format!("{} is open in:\n{}", path.display(), holders.join("\n"))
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

fn process(pid: &str) -> String {
    let columns = "pid=,ppid=,pgid=,stat=,etime=,args=";
    let shown = output("ps", &["-ww", "-o", columns, "-p", pid]);
    format!("pid ppid pgid stat elapsed command: {shown}")
}

#[cfg(target_os = "linux")]
fn holders(path: &Path) -> Vec<String> {
    use std::os::unix::fs::MetadataExt;

    let lock = fs::metadata(path).unwrap();
    let mut holders = Vec::new();
    for entry in fs::read_dir("/proc").unwrap().flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().filter(|name| name.parse::<u32>().is_ok()) else {
            continue;
        };
        // A process that ends meanwhile, or that is another user's, has none.
        let Ok(descriptors) = fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        for descriptor in descriptors.flatten() {
            let same = fs::metadata(descriptor.path())
                .is_ok_and(|file| (file.dev(), file.ino()) == (lock.dev(), lock.ino()));
            if !same {
                continue;
            }
            let fd = descriptor.file_name();
            let read = |file: &Path| fs::read_to_string(entry.path().join(file));
            // Its `lock:` line names the process that took the lock, which a
            // child that inherited the descriptor did not.
            let locks = read(&Path::new("fdinfo").join(&fd)).unwrap_or_default();
            let locks = locks.lines().filter(|line| line.starts_with("lock:"));
            let threads = fs::read_dir(entry.path().join("task")).map_or(0, Iterator::count);
            let waits = read(Path::new("wchan")).unwrap_or_default();
            holders.push(format!(
                "{}\n  fd {} {}\n  {threads} threads, the first waits in {waits:?}",
                process(pid),
                fd.to_string_lossy(),
                locks.collect::<Vec<_>>().join("; "),
            ));
        }
    }
    holders
}

#[cfg(target_os = "macos")]
fn holders(path: &Path) -> Vec<String> {
    let path = fs::canonicalize(path).unwrap();
    let pids = output(
        "/usr/sbin/lsof",
        &["-nP", "-t", "--", path.to_str().unwrap()],
    );
    pids.lines()
        .map(|pid| {
            let sample = output("/usr/bin/sample", &[pid, "1", "-file", "/dev/stdout"]);
            // What follows the stacks lists every library it has loaded.
            let stacks = sample.split("Binary Images:").next().unwrap_or_default();
            format!("{}\n{stacks}", process(pid))
        })
        .collect()
}
