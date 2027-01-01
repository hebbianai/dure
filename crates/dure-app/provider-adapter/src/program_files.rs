//! Which folders PATH names, which files a provider's program can be in one,
//! and what starts such a file.

#[cfg(any(windows, test))]
use hmux_runtime_contract::windows_launch::npm_packages;
use std::ffi::OsStr;
use std::io;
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

/// Where the program `executable` can be in the PATH folder `directory`: an
/// `.exe`, or what npm installed there. npm puts a shell script by the bare
/// name and a `.cmd` in that folder, which start a file of the package beside
/// them. That file is the program here, a script too ([`starting`]).
#[cfg(windows)]
pub fn programs_in(directory: &Path, executable: &str) -> Vec<PathBuf> {
    let (name, program) = match executable.rsplit_once('.') {
        Some((name, end)) if end.eq_ignore_ascii_case("exe") => (name, executable.to_owned()),
        _ => (executable, format!("{executable}.exe")),
    };
    let mut programs = vec![directory.join(program)];
    if directory.join(format!("{name}.cmd")).is_file() {
        programs.extend(npm_programs(directory, name));
    }
    programs
}

/// The files that the command `name` starts in its packages in `directory`, as
/// each package's own `package.json` names them. Amp and Claude Code are
/// programs of their own by now. An older version that is a script counts as not
/// installed: what asks for their logins and usage starts them without Node.
#[cfg(any(windows, test))]
fn npm_programs(directory: &Path, name: &str) -> Vec<PathBuf> {
    npm_packages(name)
        .filter_map(|(command, package)| {
            let package = directory.join("node_modules").join(package);
            let manifest = std::fs::read(package.join("package.json")).ok()?;
            let manifest: serde_json::Value = serde_json::from_slice(&manifest).ok()?;
            let file = match &manifest["bin"] {
                serde_json::Value::String(file) => file,
                files => files[command].as_str()?,
            };
            let file = Path::new(file.strip_prefix("./").unwrap_or(file));
            let within = file
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)));
            let starts = is_node_script(file) && !matches!(command, "amp" | "claude")
                || file
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"));
            (within && starts).then(|| package.join(file))
        })
        .collect()
}

#[cfg(any(windows, test))]
fn is_node_script(file: &Path) -> bool {
    file.extension().is_some_and(|extension| {
        ["js", "mjs", "cjs"]
            .iter()
            .any(|script| extension.eq_ignore_ascii_case(script))
    })
}

/// What starts `program`, a file that [`programs_in`] names: a program, and the
/// first argument before all others if it needs one. A system with `#!` lines
/// starts each such file itself. Windows starts only an `.exe`, so there a
/// script goes to Node ([`with_node`]).
///
/// # Errors
///
/// The program is a script and there is no Node.
pub fn starting(program: &Path, path: Option<&OsStr>) -> io::Result<(PathBuf, Option<PathBuf>)> {
    #[cfg(windows)]
    return with_node(program, path);
    #[cfg(unix)]
    {
        let _ = path;
        Ok((program.to_path_buf(), None))
    }
}

/// A command that starts `program`, a file that [`programs_in`] names. On
/// Windows `Command::new` on such a file fails where npm installed a script.
///
/// # Errors
///
/// As [`starting`].
pub fn command(program: &Path, path: Option<&OsStr>) -> io::Result<std::process::Command> {
    let (program, script) = starting(program, path)?;
    let mut command = std::process::Command::new(program);
    command.args(script);
    Ok(command)
}

/// `program`, or the Node that starts it: the one beside npm's commands, as
/// those take it, or else the one on `path`.
#[cfg(windows)]
fn with_node(program: &Path, path: Option<&OsStr>) -> io::Result<(PathBuf, Option<PathBuf>)> {
    // Node takes no path that begins with `\\?\`.
    let program = dunce::simplified(program).to_path_buf();
    if !is_node_script(&program) {
        return Ok((program, None));
    }
    let node = windows_node(&program, path)?;
    Ok((node, Some(program)))
}

fn node_folders<'a>(program: &Path, path: Option<&'a OsStr>) -> impl Iterator<Item = PathBuf> + 'a {
    let beside_commands = program
        .ancestors()
        .filter(|folder| {
            folder
                .file_name()
                .is_some_and(|name| name == "node_modules")
        })
        .last()
        .and_then(Path::parent)
        .map(Path::to_path_buf);
    beside_commands
        .into_iter()
        .chain(std::env::split_paths(path.unwrap_or_default()))
        .filter(|folder| folder.is_absolute())
}

/// The same Node for the npm entry point, extension installer and hooks.
/// Never resolve an executable relative to the project.
pub fn windows_node(program: &Path, path: Option<&OsStr>) -> io::Result<PathBuf> {
    node_folders(program, path)
        .map(|folder| folder.join("node.exe"))
        .find(|node| node.is_file())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "{} needs Node.js, and node.exe isn't on PATH",
                    program.display()
                ),
            )
        })
}

#[cfg(test)]
mod npm_tests {
    use super::*;

    #[test]
    fn hook_node_uses_the_agents_npm_installation_then_only_absolute_search_folders() {
        let root = tempfile::tempdir().unwrap();
        let npm = root.path().join("npm & agent");
        let elsewhere = root.path().join("elsewhere");
        let script = npm.join("node_modules/@google/gemini-cli/cli.js");
        let path = std::env::join_paths([
            Path::new(""),
            Path::new("."),
            Path::new("tools"),
            &elsewhere,
        ])
        .unwrap();
        assert_eq!(
            node_folders(&script, Some(&path)).collect::<Vec<_>>(),
            [npm.clone(), elsewhere.clone()]
        );
        for folder in [&elsewhere, &npm] {
            std::fs::create_dir(folder).unwrap();
            std::fs::write(folder.join("node.exe"), "").unwrap();
            assert_eq!(
                windows_node(&script, Some(&path)).unwrap(),
                folder.join("node.exe")
            );
        }
        assert!(windows_node(Path::new("tools/node_modules/pi/cli.js"), None).is_err());
    }

    fn installed(folder: &Path, package: &str, bin: &str) -> PathBuf {
        let package = folder.join("node_modules").join(package);
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("package.json"), format!(r#"{{"bin":{bin}}}"#)).unwrap();
        package
    }

    #[test]
    fn a_package_names_the_file_its_command_starts() {
        let folder = tempfile::tempdir().unwrap();
        let named = |name: &str, package: &str, bin: &str| {
            let package = installed(folder.path(), package, bin);
            (npm_programs(folder.path(), name), package)
        };
        let (programs, package) = named(
            "gemini",
            "@google/gemini-cli",
            r#"{"gemini":"bundle/gemini.js"}"#,
        );
        assert_eq!(programs, [package.join("bundle/gemini.js")]);
        let (programs, package) = named("opencode", "opencode-ai", r#""./bin/opencode.exe""#);
        assert_eq!(programs, [package.join("bin/opencode.exe")]);
        let (programs, package) = named("amp", "@ampcode/cli", r#"{"amp":"bin/amp.exe"}"#);
        assert_eq!(programs, [package.join("bin/amp.exe")]);

        // Another package's, another command's, a way out of the package, and
        // what Windows can't start.
        for (name, package, bin) in [
            ("qwen", "someone-elses", r#"{"qwen":"cli.js"}"#),
            ("qwen", "@qwen-code/qwen-code", r#"{"other":"cli.js"}"#),
            ("qwen", "@qwen-code/qwen-code", r#"{"qwen":"../../cli.js"}"#),
            ("qwen", "@qwen-code/qwen-code", r#"{"qwen":"/cli.js"}"#),
            ("qwen", "@qwen-code/qwen-code", r#"{"qwen":"cli.sh"}"#),
            ("qwen", "@qwen-code/qwen-code", "7"),
            (
                "claude",
                "@anthropic-ai/claude-code",
                r#"{"claude":"cli.js"}"#,
            ),
        ] {
            assert!(named(name, package, bin).0.is_empty(), "{package} {bin}");
        }
    }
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
        let package = program("node_modules/@anthropic-ai/claude-code");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{"bin":{"claude":"bin/claude.exe"}}"#,
        )
        .unwrap();
        assert_eq!(
            programs_in(folder.path(), "claude"),
            [program("claude.exe")]
        );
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

    #[test]
    fn a_package_names_no_file_outside_itself() {
        let folder = tempfile::tempdir().unwrap();
        let package = folder.path().join("node_modules/@qwen-code/qwen-code");
        std::fs::create_dir_all(&package).unwrap();
        for file in [
            r"..\..\x.js",
            r"C:\x.js",
            "C:x.js",
            r"\x.js",
            r"\\server\share\x.js",
        ] {
            let manifest = serde_json::json!({ "bin": { "qwen": file } });
            std::fs::write(package.join("package.json"), manifest.to_string()).unwrap();
            assert!(npm_programs(folder.path(), "qwen").is_empty(), "{file}");
        }
    }

    #[test]
    fn a_script_starts_with_the_node_beside_npms_commands_or_on_path() {
        let folder = tempfile::tempdir().unwrap();
        let (npm, elsewhere) = (folder.path().join("npm"), folder.path().join("nodejs"));
        for folder in [&npm, &elsewhere] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let script = npm.join(r"node_modules\@google\gemini-cli\bundle\gemini.js");
        let path = std::env::join_paths([&elsewhere]).unwrap();
        let start = || starting(&script, Some(&path));

        assert_eq!(start().unwrap_err().kind(), io::ErrorKind::NotFound);
        std::fs::write(elsewhere.join("node.exe"), "").unwrap();
        assert_eq!(
            start().unwrap(),
            (elsewhere.join("node.exe"), Some(script.clone()))
        );
        std::fs::write(npm.join("node.exe"), "").unwrap();
        assert_eq!(
            start().unwrap(),
            (npm.join("node.exe"), Some(script.clone()))
        );

        let started = command(&script, Some(&path)).unwrap();
        assert_eq!(started.get_program(), npm.join("node.exe"));
        assert_eq!(started.get_args().collect::<Vec<_>>(), [script.as_os_str()]);

        let program = npm.join("claude.exe");
        let started = command(&program, None).unwrap();
        assert_eq!(started.get_program(), program);
        assert_eq!(started.get_args().count(), 0);
        assert_eq!(starting(&program, None).unwrap(), (program, None));
    }
}
