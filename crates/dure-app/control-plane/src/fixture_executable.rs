//! Test fixture executables that a parallel test's fork cannot keep busy.
//!
//! Linux refuses to execute a file that any process holds open for writing
//! (`ETXTBSY`). When a test writes a fixture itself (`fs::write`,
//! `fs::copy`), a child that another test thread forks meanwhile keeps a copy
//! of the writable descriptor until it execs or exits, and the fixture's next
//! launch fails intermittently. Writing a temporary file and renaming it into
//! place does not help: the renamed file is the inode that copied descriptor
//! still refers to. These helpers hand every write to a short-lived writer
//! process instead. It owns the only writable descriptor and closes it when it
//! exits, so no fork of the test process can inherit one.
//!
//! This crate's unit and integration tests share this file, and other crates'
//! tests (Hmux's too) include it by path, so fixtures are written one way.

#[cfg(unix)]
use std::ffi::OsStr;
use std::fs;
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
#[cfg(unix)]
use std::process::Command;

/// Writes `script` to `path` as an owner-only executable, replacing any
/// existing file. On Windows it gets its folder's access, and this crate's
/// shell scripts become programs there (`examples/fixture_script.rs`).
/// Takes the same arguments as `fs::write`. The script reaches
/// the writer as one argument, so it must fit the platform's argument limit
/// (128 KiB on Linux); copy anything larger from a file.
pub fn write_fixture_executable(path: impl AsRef<Path>, script: impl AsRef<[u8]>) {
    #[cfg(windows)]
    {
        let script = script.as_ref();
        // Other crates' tests have no such program and start no script there.
        if matches!(
            env!("CARGO_PKG_NAME"),
            "dure-control-plane" | "dure-provider-runtime"
        ) && script.starts_with(b"#!/bin/sh\n")
        {
            windows_script::put(path.as_ref(), &windows_script::program(script));
        } else {
            fs::write(path, script).unwrap();
        }
    }
    #[cfg(unix)]
    run_writer(
        path.as_ref(),
        r#"printf '%s' "$1""#,
        OsStr::from_bytes(script.as_ref()),
    );
}

/// Copies the file at `source` to `path` as an owner-only executable,
/// replacing any existing file. On Windows it is an ordinary file with its
/// folder's access. Takes the same arguments as `fs::copy`.
pub fn copy_fixture_executable(source: impl AsRef<Path>, path: impl AsRef<Path>) {
    #[cfg(windows)]
    fs::copy(source, path).unwrap();
    #[cfg(unix)]
    run_writer(path.as_ref(), r#"cat -- "$1""#, source.as_ref().as_os_str());
}

/// Puts the program the code under test wrote at `path` into a new file there,
/// with the same contents, as an owner-only executable. The code under test
/// writes in the test process, so a parallel test's fork can hold its file
/// open; the new file is one no fork ever held.
pub fn rewrite_fixture_executable(path: impl AsRef<Path>) {
    let path = path.as_ref();
    let contents = fs::read(path).unwrap();
    fs::remove_file(path).unwrap();
    write_fixture_executable(path, contents);
}

#[cfg(windows)]
pub mod windows_script {
    use std::path::{Path, PathBuf};

    /// Comes between the program and its script.
    pub const MARKER: &[u8] = b"\n-- fixture script 6f0c1f5e --\n";

    /// The program that runs `script` with the shell of Git for Windows.
    pub fn program(script: &[u8]) -> Vec<u8> {
        let test = std::env::current_exe().unwrap();
        let runner = test
            .parent()
            .and_then(|folder| folder.parent())
            .unwrap()
            .join("examples")
            .join("fixture_script.exe");
        let mut program = std::fs::read(&runner).unwrap_or_else(|error| {
            panic!(
                "{}: {error}; build it first: cargo build -p dure-control-plane --example fixture_script",
                runner.display()
            )
        });
        program.extend_from_slice(MARKER);
        program.extend_from_slice(shell().to_str().unwrap().as_bytes());
        program.push(b'\n');
        program.extend_from_slice(script);
        program
    }

    /// Windows keeps the file of a program that was just stopped for a moment.
    pub fn put(path: &Path, program: &[u8]) {
        const IN_USE: [Option<i32>; 2] = [Some(5), Some(32)];
        for _ in 0..100 {
            match std::fs::write(path, program) {
                Err(error) if IN_USE.contains(&error.raw_os_error()) => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                written => return written.unwrap(),
            }
        }
        panic!("{} is still in use", path.display());
    }

    /// The shell beside the Git that runs here. Git says where it is: a build
    /// script's tests compile this file, so it reads no variable itself.
    pub fn shell() -> PathBuf {
        static SHELL: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        let find = || {
            let output = std::process::Command::new("git")
                .arg("--exec-path")
                .env_remove("GIT_EXEC_PATH")
                .output()
                .ok()?;
            let folder = String::from_utf8(output.stdout).ok()?;
            Path::new(folder.trim_end())
                .ancestors()
                .map(|above| above.join("bin").join("sh.exe"))
                .find(|shell| shell.is_file())
        };
        SHELL
            .get_or_init(|| find().expect("Git for Windows, whose shell runs the tests' scripts"))
            .clone()
    }
}

/// Has a writer process redirect `producer`, which reads `input` as `$1`,
/// into `path`.
#[cfg(unix)]
fn run_writer(path: &Path, producer: &str, input: &OsStr) {
    let status = Command::new("/bin/sh")
        .arg("-c")
        .arg(format!(r#"umask 077 && {producer} > "$2""#))
        .arg("fixture-executable-writer")
        .arg(input)
        .arg(path)
        .status()
        .expect("start the fixture writer");
    assert!(
        status.success(),
        "write fixture executable {}: {status}",
        path.display()
    );
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn owner_only_executable(path: &Path) -> bool {
        fs::metadata(path).unwrap().permissions().mode() & 0o777 == 0o700
    }

    #[test]
    fn writes_the_script_verbatim_as_an_owner_only_executable() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("fixture with 'quotes'");
        let script =
            "#!/bin/sh\n# 'single' \"double\" \\n 100% $HOME `date` --\nprintf '%s\\n' \"$1\"\n\n";

        write_fixture_executable(&path, script);

        assert_eq!(fs::read_to_string(&path).unwrap(), script);
        assert!(owner_only_executable(&path));
        let output = Command::new(&path).arg("ran").output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"ran\n");
    }

    #[test]
    fn rewrites_an_existing_fixture_in_place() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("fixture");
        write_fixture_executable(&path, "#!/bin/sh\nexit 3\n");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();

        write_fixture_executable(&path, b"#!/bin/sh\nexit 4\n");

        assert!(owner_only_executable(&path));
        assert_eq!(Command::new(&path).status().unwrap().code(), Some(4));
    }

    #[test]
    fn a_rewritten_program_is_a_new_file_that_runs_while_the_old_one_is_held_open() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("program");
        let script = "#!/bin/sh\nexit 6\n";
        fs::write(&path, script).unwrap();
        let held = fs::OpenOptions::new().append(true).open(&path).unwrap();

        rewrite_fixture_executable(&path);

        assert_eq!(fs::read_to_string(&path).unwrap(), script);
        assert!(owner_only_executable(&path));
        assert_eq!(Command::new(&path).status().unwrap().code(), Some(6));
        drop(held);
    }

    #[test]
    fn copies_the_source_verbatim_as_an_owner_only_executable() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        let contents = b"#!/bin/sh\nexit 5\n# \xff\x00 not text\n";
        fs::write(&source, contents).unwrap();
        let path = root.path().join("copy with 'quotes'");

        copy_fixture_executable(&source, &path);

        assert_eq!(fs::read(&path).unwrap(), contents);
        assert!(owner_only_executable(&path));
        assert_eq!(Command::new(&path).status().unwrap().code(), Some(5));
    }
}
