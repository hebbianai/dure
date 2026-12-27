//! Which files a provider's program can be in a folder of PATH. The app and
//! the backend look for providers through this module.

use std::path::{Path, PathBuf};

/// Where the program `executable` can be in the PATH folder `directory`.
#[cfg(unix)]
pub fn programs_in(directory: &Path, executable: &str) -> [PathBuf; 1] {
    [directory.join(executable)]
}

/// Where the program `executable` can be in the PATH folder `directory`: only
/// an `.exe` is a program there. What npm puts in that folder are a shell
/// script by the bare name and a `.cmd`, both of which start the program in the
/// package beside them.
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
