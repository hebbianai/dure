//! `dure.exe`, the command people and agents run on Windows. The CLI is a
//! script, and a script there needs a `.cmd` file: Git Bash, in which agents
//! run their commands, doesn't find one under its bare name, and `cmd.exe`
//! changes arguments that hold `&` or `%`. This program starts the Node that
//! came with the CLI instead, with the arguments as they are.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::managed_launch::run_in_this_console;

/// The places a copy of this program has, as the script and the Node it runs
/// there, both seen from its own directory.
const LAYOUTS: [(&str, &str); 3] = [
    // A version's own executables.
    ("dure.mjs", "node.exe"),
    // A version's `commands`, the directory an agent gets on its PATH.
    ("..\\bin\\dure.mjs", "..\\bin\\node.exe"),
    // The installed channel, whose launcher runs the current version.
    ("..\\launcher\\dure.mjs", "..\\current\\bin\\node.exe"),
];

/// How long an update may take to point `current` at the new version: it waits
/// 5 seconds for a scanner at each of two moves (`cli/lib/installed-paths.mjs`).
const UPDATE: Duration = Duration::from_secs(12);

/// Runs the CLI this program belongs to and returns its exit code.
///
/// # Errors
///
/// No CLI is installed around this program, or its Node doesn't start.
pub fn run(arguments: impl Iterator<Item = OsString>) -> io::Result<i32> {
    let program = std::env::current_exe()?;
    let directory = program
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    let deadline = Instant::now() + UPDATE;
    let (script, node) = loop {
        if let Some(found) = cli_around(directory) {
            break found;
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "the Dure command line isn't complete. Open the Dure app to install it again",
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    run_in_this_console(Command::new(node).arg(script).args(arguments))
}

fn cli_around(directory: &Path) -> Option<(PathBuf, PathBuf)> {
    LAYOUTS
        .iter()
        .map(|(script, node)| (directory.join(script), directory.join(node)))
        .find(|(script, node)| script.is_file() && node.is_file())
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: PathBuf) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"").unwrap();
    }

    #[test]
    fn each_copy_finds_its_own_cli() {
        let root = tempfile::tempdir().unwrap();
        let version = root.path().join("versions").join("1");
        let channel = root.path().join("bin");
        std::fs::create_dir_all(&channel).unwrap();
        assert_eq!(cli_around(&channel), None);
        for name in ["dure.mjs", "node.exe"] {
            file(version.join("bin").join(name));
        }
        file(root.path().join("launcher").join("dure.mjs"));
        file(root.path().join("current").join("bin").join("node.exe"));
        for (directory, script) in [
            (version.join("bin"), version.join("bin")),
            (version.join("commands"), version.join("bin")),
            (channel, root.path().join("launcher")),
        ] {
            std::fs::create_dir_all(&directory).unwrap();
            let (found, _) = cli_around(&directory).unwrap();
            assert_eq!(
                dunce::canonicalize(&found).unwrap(),
                dunce::canonicalize(script.join("dure.mjs")).unwrap()
            );
        }
    }
}
