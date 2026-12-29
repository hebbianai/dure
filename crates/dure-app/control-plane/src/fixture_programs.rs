//! Names of paths and programs that this crate's tests use on every system.

use std::path::PathBuf;

/// `path`, which begins with `/`, as this system writes an absolute path. It
/// needn't exist.
pub(crate) fn absolute(path: &str) -> String {
    assert!(path.starts_with('/'), "{path}");
    if cfg!(windows) {
        format!("C:{path}")
    } else {
        path.into()
    }
}

/// A program that runs until its input ends.
pub(crate) const UNTIL_INPUT_ENDS: &str = if cfg!(windows) {
    r"C:\Windows\System32\sort.exe"
} else {
    "/bin/cat"
};

/// The shell that runs a test's scripts.
pub(crate) fn shell() -> PathBuf {
    #[cfg(windows)]
    return crate::fixture_executable::windows_script::shell();
    #[cfg(unix)]
    "/bin/sh".into()
}

/// The script that `write_fixture_executable` put at `path`.
pub(crate) fn script_at(path: &std::path::Path) -> String {
    let program = std::fs::read(path).unwrap();
    #[cfg(windows)]
    let program = {
        let marker = crate::fixture_executable::windows_script::MARKER;
        program
            .windows(marker.len())
            .rposition(|window| window == marker)
            .map_or(&program[..], |start| {
                // The shell's own line comes before the script.
                let rest = &program[start + marker.len()..];
                &rest[rest.iter().position(|byte| *byte == b'\n').unwrap() + 1..]
            })
            .to_vec()
    };
    String::from_utf8(program).unwrap()
}

/// What a script runs to print the folder it is in, as [`printed`] gives it.
pub(crate) const PRINT_FOLDER: &str = if cfg!(windows) { "pwd -W" } else { "pwd -P" };

/// `path` as [`PRINT_FOLDER`] prints it.
pub(crate) fn printed(path: &std::path::Path) -> String {
    let path = path.to_str().unwrap();
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.into()
    }
}

/// A program file nobody else can change, for a test that never starts it.
pub(crate) fn never_started(_folder: &std::path::Path) -> PathBuf {
    #[cfg(unix)]
    return std::env::current_exe().unwrap();
    // The test program itself is in a build folder, whose access list the
    // computer decides.
    #[cfg(windows)]
    {
        let program = _folder.join("never-started.exe");
        if !program.exists() {
            crate::fixture_files::write_private(&program, b"");
        }
        program
    }
}
