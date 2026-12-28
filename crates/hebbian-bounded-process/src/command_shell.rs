//! A non-interactive shell for a person's command. Never look up bash on PATH.

use std::borrow::Cow;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

pub struct Shell {
    pub program: PathBuf,
    pub search_path: Option<OsString>,
}

impl Shell {
    /// `script` in this shell. Git's bash reads no startup file.
    #[must_use]
    pub fn command(self, script: &str) -> std::process::Command {
        let mut command = std::process::Command::new(&self.program);
        command.args(self.args(script));
        if let Some(path) = self.search_path {
            command
                .env_remove("BASH_ENV")
                .env_remove("ENV")
                .env("PATH", path);
        }
        command
    }

    pub fn args<'a>(&self, script: &'a str) -> impl Iterator<Item = Cow<'a, OsStr>> {
        let git_bash = self.search_path.is_some();
        ["--noprofile", "--norc"]
            .into_iter()
            .filter(move |_| git_bash)
            .chain(["-c"])
            .map(|argument| Cow::Borrowed(OsStr::new(argument)))
            .chain([if git_bash {
                Cow::Owned(for_git_bash(script).into())
            } else {
                Cow::Borrowed(OsStr::new(script))
            }])
    }
}

/// `script` as an argument that Git's bash reads back unchanged. It splits its
/// command line itself: unlike other programs it takes `\\` for one backslash
/// everywhere in a quoted argument, and in one without quotes it also splits at
/// a line break and expands `*`. Rust quotes only an argument with a space, and
/// doubles only the backslashes before a quote or the end.
fn for_git_bash(script: &str) -> String {
    let mut argument = String::with_capacity(script.len() + 1);
    if !script.contains([' ', '\t']) {
        argument.push(' ');
    }
    let mut rest = script.chars().peekable();
    let mut backslashes = 0;
    while let Some(next) = rest.next() {
        argument.push(next);
        if next != '\\' {
            continue;
        }
        backslashes += 1;
        if rest.peek() == Some(&'\\') {
            continue;
        }
        if rest.peek().is_some_and(|after| *after != '"') {
            argument.extend(std::iter::repeat_n('\\', backslashes));
        }
        backslashes = 0;
    }
    argument
}

#[must_use]
pub fn resolve(project: &Path, unix_shell: &str) -> Option<Shell> {
    #[cfg(unix)]
    {
        let _ = project;
        Some(Shell {
            program: unix_shell.into(),
            search_path: None,
        })
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

        let _ = unix_shell;
        let path = crate::person_launch::search_path().unwrap_or_default();
        let registry = [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER]
            .into_iter()
            .filter_map(install_path);
        let canonical = project.canonicalize().ok();
        choose(
            project,
            std::env::split_paths(&path),
            registry,
            |root, file| installed(root, file, canonical.as_deref().unwrap_or(project)),
        )
    }
}

// Check the resolved file as well as the spelling on PATH. A junction in
// the installation must not redirect a command into the project or WSL.
#[cfg(any(windows, test))]
fn installed(root: &Path, file: &Path, project: &Path) -> bool {
    let (Ok(actual), Ok(relative)) = (file.canonicalize(), file.strip_prefix(root)) else {
        return false;
    };
    actual.is_file()
        && allowed(&actual, project)
        && root
            .canonicalize()
            .is_ok_and(|base| actual == base.join(relative))
}

#[cfg(windows)]
fn install_path(hive: windows_sys::Win32::System::Registry::HKEY) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
    use windows_sys::core::w;

    let mut buffer = vec![0u16; 32768];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: both strings are terminated and bytes bounds the writable buffer.
    let status = unsafe {
        RegGetValueW(
            hive,
            w!("SOFTWARE\\GitForWindows"),
            w!("InstallPath"),
            RRF_RT_REG_SZ,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let end = buffer.iter().position(|unit| *unit == 0)?;
    Some(OsString::from_wide(&buffer[..end]).into())
}

#[cfg(any(windows, test))]
fn allowed(path: &Path, project: &Path) -> bool {
    path.is_absolute()
        && !path.starts_with(project)
        && !path.components().any(|part| {
            ["..", "System32", "SysWOW64", "Sysnative", "WindowsApps"]
                .iter()
                .any(|name| part.as_os_str().eq_ignore_ascii_case(name))
        })
}

#[cfg(any(windows, test))]
fn git_root(folder: &Path) -> Option<PathBuf> {
    let name = folder.file_name()?;
    let parent = folder.parent()?;
    if name.eq_ignore_ascii_case("bin") && parent.file_name()?.eq_ignore_ascii_case("mingw64") {
        return Some(parent.parent()?.to_path_buf());
    }
    (name.eq_ignore_ascii_case("cmd") || name.eq_ignore_ascii_case("bin"))
        .then(|| parent.to_path_buf())
}

#[cfg(any(windows, test))]
fn choose(
    project: &Path,
    folders: impl IntoIterator<Item = PathBuf>,
    registry: impl IntoIterator<Item = PathBuf>,
    regular: impl Fn(&Path, &Path) -> bool,
) -> Option<Shell> {
    let path: Vec<_> = folders
        .into_iter()
        .filter(|dir| dir.is_absolute() && !dir.starts_with(project))
        .collect();
    // A second Git on PATH must not silently supply the first Git's shell.
    let first = path
        .iter()
        .filter(|dir| allowed(dir, project))
        .find_map(|dir| {
            let root = git_root(dir);
            regular(root.as_deref().unwrap_or(dir), &dir.join("git.exe")).then_some(root)
        })
        .flatten();
    for root in first.into_iter().chain(registry) {
        let tools = root.join("usr").join("bin");
        for bin in [&tools, &root.join("bin")] {
            let program = bin.join("bash.exe");
            if allowed(&program, project) && regular(&root, &program) {
                // Git's own tools go first, as in Git Bash: Windows has another
                // `find` and `sort`, and with WSL another `bash`.
                let path = [root.join("mingw64").join("bin"), tools.clone()]
                    .into_iter()
                    .chain(path);
                return Some(Shell {
                    program,
                    search_path: Some(std::env::join_paths(path).ok()?),
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_regular_file_inside_the_installation_qualifies() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let project = root.join("project");
        let file = root.join("bash.exe");
        assert!(!installed(root, root, &project));
        assert!(!installed(root, &file, &project));
        std::fs::write(&file, "").unwrap();
        assert!(installed(root, &file, &project));
        #[cfg(unix)]
        {
            let alias = root.join("alias.exe");
            std::os::unix::fs::symlink(&file, &alias).unwrap();
            assert!(!installed(root, &alias, &project));
        }
    }

    #[test]
    fn only_git_bash_gets_a_script_in_its_own_spelling() {
        let shell = |search_path| Shell {
            program: "bash".into(),
            search_path,
        };
        for (script, git_bash) in [
            ("one two", "one two"),
            ("one\ntwo", " one\ntwo"),
            (r"a \n \\b", r"a \\n \\\\b"),
            (r#"a \"b\\" c\"#, r#"a \"b\\" c\"#),
        ] {
            let last = |shell: Shell| shell.args(script).last().unwrap().into_owned();
            assert_eq!(last(shell(None)), script);
            assert_eq!(last(shell(Some("tools".into()))), git_bash);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_script_reaches_git_bash_unchanged() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a"), "").unwrap();
        let shell = resolve(folder.path(), "").expect("Git for Windows");
        // The rest of each script is only read back, never run.
        let show = "printf${IFS}%s${IFS}\"$BASH_EXECUTION_STRING\";exit\n";
        let mut wrong = Vec::new();
        for rest in [
            "one\ntwo",
            "one\r\ntwo",
            "two words",
            r"a\b \\c \\\d \n",
            r"a\b\\c\\\d\n",
            r#"say "x" \"y\" \\"z\\" """#,
            r#"say"x"\"y\"\\"z\\"""#,
            r"ends \",
            r"ends\",
            "'one' 'two  words' it's",
            "'one''two'it's",
            "* ? [a-z] ~ {a,b}",
            "*",
            "[a-z]?~{a,b}",
            "%PATH% ^ & | < > ! $HOME `x` $(x)",
            "/c/work //server C:\\work",
            "@file",
            "한글 é 🙂",
        ] {
            let script = format!("{show}{rest}");
            let output = std::process::Command::new(&shell.program)
                .args(shell.args(&script))
                .env("PATH", shell.search_path.as_ref().unwrap())
                .current_dir(folder.path())
                .output()
                .unwrap();
            let got = String::from_utf8_lossy(&output.stdout);
            if got.trim_start() != script {
                wrong.push(format!(
                    "{rest:?} -> {:?} {}",
                    got.strip_prefix(show).unwrap_or(&got),
                    String::from_utf8_lossy(&output.stderr)
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[cfg(windows)]
    #[test]
    fn a_script_finds_gits_own_tools_and_then_the_persons() {
        let folder = tempfile::tempdir().unwrap();
        let shell = resolve(folder.path(), "").expect("Git for Windows");
        let output = shell
            .command("type -P bash find sort whoami cmd")
            .current_dir(folder.path())
            .output()
            .unwrap();
        let found = String::from_utf8(output.stdout).unwrap().to_lowercase();
        let found: Vec<_> = found.lines().collect();
        assert_eq!(
            found[..4],
            ["bash", "find", "sort", "whoami"].map(|tool| format!("/usr/bin/{tool}"))
        );
        assert!(found[4].ends_with("/system32/cmd"), "{found:?}");
    }

    #[test]
    fn git_layouts_put_the_matching_tools_before_the_persons_path() {
        let base = std::env::temp_dir();
        let project = base.join("project");
        let root = base.join("Program Files/Git");
        let other = base.join("other");
        for folder in ["cmd", "BIN", "mingw64/bin"] {
            let git = root.join(folder);
            let second = other.join("cmd");
            let files = [
                git.join("git.exe"),
                root.join("bin/bash.exe"),
                second.join("git.exe"),
                other.join("bin/bash.exe"),
            ];
            let shell = choose(
                &project,
                [git.clone(), second.clone()],
                [other.clone()],
                |_, file| files.iter().any(|found| found == file),
            )
            .unwrap();
            assert_eq!(shell.program, root.join("bin/bash.exe"));
            let script = "echo '$1'";
            assert_eq!(
                shell.args(script).collect::<Vec<_>>(),
                ["--noprofile", "--norc", "-c", script].map(OsStr::new)
            );
            let path = shell.search_path.unwrap();
            assert_eq!(
                std::env::split_paths(&path).collect::<Vec<_>>(),
                [root.join("mingw64/bin"), root.join("usr/bin"), git, second]
            );
        }
    }

    #[test]
    fn registry_cannot_supply_a_relative_project_or_wsl_shell() {
        let base = std::env::temp_dir();
        let project = base.join("work");
        let installs = [
            PathBuf::from("relative"),
            project.clone(),
            base.join("Windows/System32"),
            base.join("Microsoft/WindowsApps"),
        ];
        assert!(choose(&project, [], installs, |_, _| true).is_none());
    }

    #[test]
    fn only_the_first_git_then_machine_then_user_can_supply_bash() {
        let base = std::env::temp_dir();
        let project = base.join("project");
        let machine = base.join("machine");
        let user = base.join("user");
        let first = base.join("first/cmd");
        let folders = [
            base.join("Windows/System32"),
            base.join("WindowsApps"),
            PathBuf::new(),
            PathBuf::from("relative/bin"),
            project.join("bin"),
            first.clone(),
            base.join("second/bin"),
        ];
        let select = |available: &[PathBuf]| {
            choose(
                &project,
                folders.clone(),
                [machine.clone(), user.clone()],
                |_, file| {
                    file == first.join("git.exe")
                        || available.iter().any(|entry| entry == file)
                        || folders.iter().any(|dir| {
                            dir != &first && !dir.as_os_str().is_empty() && file.starts_with(dir)
                        })
                },
            )
            .map(|shell| shell.program)
        };
        let system = machine.join("usr/bin/bash.exe");
        let account = user.join("bin/bash.exe");
        assert_eq!(select(&[]), None);
        assert_eq!(
            select(std::slice::from_ref(&account)),
            Some(account.clone())
        );
        assert_eq!(select(&[account, system.clone()]), Some(system));
    }
}
