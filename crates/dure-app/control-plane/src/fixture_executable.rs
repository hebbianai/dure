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
/// existing file. Takes the same arguments as `fs::write`. The script reaches
/// the writer as one argument, so it must fit the platform's argument limit
/// (128 KiB on Linux); copy anything larger from a file.
pub(crate) fn write_fixture_executable(path: impl AsRef<Path>, script: impl AsRef<[u8]>) {
    // Some fixtures only name a program or inspect its contents. Tests
    // that actually launch a shell script need Unix.
    #[cfg(windows)]
    fs::write(path, script).unwrap();
    #[cfg(unix)]
    run_writer(
        path.as_ref(),
        r#"printf '%s' "$1""#,
        OsStr::from_bytes(script.as_ref()),
    );
}

/// Copies the file at `source` to `path` as an owner-only executable,
/// replacing any existing file. Takes the same arguments as `fs::copy`.
pub(crate) fn copy_fixture_executable(source: impl AsRef<Path>, path: impl AsRef<Path>) {
    #[cfg(windows)]
    fs::copy(source, path).unwrap();
    #[cfg(unix)]
    run_writer(path.as_ref(), r#"cat -- "$1""#, source.as_ref().as_os_str());
}

/// Puts the program the code under test wrote at `path` into a new file there,
/// with the same contents, as an owner-only executable. The code under test
/// writes in the test process, so a parallel test's fork can hold its file
/// open; the new file is one no fork ever held.
pub(crate) fn rewrite_fixture_executable(path: impl AsRef<Path>) {
    let path = path.as_ref();
    let contents = fs::read(path).unwrap();
    fs::remove_file(path).unwrap();
    write_fixture_executable(path, contents);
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
