//! Which folders PATH names, and which files a provider's program can be in one.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The folders `path` names, in its order. On Windows an empty or relative
/// entry names none. Elsewhere it stands for the current folder or one below
/// it, as in a shell, and is passed on as it is.
pub fn folders_in(path: &OsStr) -> impl Iterator<Item = PathBuf> + '_ {
    std::env::split_paths(path).filter(|folder| cfg!(not(windows)) || folder.is_absolute())
}

/// Where the program `executable` can be in the PATH folder `directory`.
#[cfg(unix)]
pub fn programs_in(directory: &Path, executable: &str) -> [PathBuf; 1] {
    [directory.join(executable)]
}

/// Where the program `executable` can be in the PATH folder `directory`: only
/// an `.exe` is a program there. npm puts a shell script by the bare name and a
/// `.cmd` in that folder; Claude's start the program in the package beside them.
#[cfg(windows)]
pub fn programs_in(directory: &Path, executable: &str) -> Vec<PathBuf> {
    let program = if Path::new(executable)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    {
        executable.to_owned()
    } else {
        format!("{executable}.exe")
    };
    let mut programs = vec![directory.join(&program)];
    if program.eq_ignore_ascii_case("claude.exe") && directory.join("claude.cmd").is_file() {
        programs.push(directory.join("node_modules/@anthropic-ai/claude-code/bin/claude.exe"));
    }
    programs
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn an_empty_or_relative_entry_names_no_folder() {
        let folders = |path: &str| folders_in(OsStr::new(path)).collect::<Vec<_>>();
        assert_eq!(
            folders(r"C:\first;;tools;.;C:tools;\tools;%SystemRoot%;D:\second;"),
            [Path::new(r"C:\first"), Path::new(r"D:\second")]
        );
        assert_eq!(
            folders(r"\\server\share\tools"),
            [Path::new(r"\\server\share\tools")]
        );
        assert!(folders("").is_empty());
        assert!(folders(";").is_empty());
    }

    #[test]
    fn only_a_program_that_starts_without_a_shell_is_named() {
        let folder = tempfile::tempdir().unwrap();
        let program = |name: &str| folder.path().join(name);
        assert_eq!(programs_in(folder.path(), "codex"), [program("codex.exe")]);
        assert_eq!(
            programs_in(folder.path(), "Codex.EXE"),
            [program("Codex.EXE")]
        );
        assert_eq!(
            programs_in(folder.path(), "claude"),
            [program("claude.exe")]
        );

        // npm's own folder, with the package beside its two scripts.
        for script in ["claude", "claude.cmd"] {
            std::fs::write(program(script), "").unwrap();
        }
        assert_eq!(
            programs_in(folder.path(), "claude"),
            [
                program("claude.exe"),
                program("node_modules/@anthropic-ai/claude-code/bin/claude.exe"),
            ]
        );
    }
}
