//! Starts an agent in the console this process was started in, on Windows,
//! where a program can't replace itself with another one: `managed-launch` of
//! [`dure_provider_adapter::managed_environment`]. The agent gets Dure's
//! channel and command directory in its environment and its arguments as they
//! are, never through a command line of `cmd.exe`. Hmux ends the agent with
//! this process, which it started.

use std::io;
#[cfg(windows)]
use std::os::windows::io::AsHandle as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use dure_provider_adapter::managed_environment::{INHERITED_LAUNCH_KEYS, WindowsLaunch};
use dure_provider_adapter::program_files::{starting, windows_node};
#[cfg(windows)]
use hebbian_bounded_process::{command_shell, windows_job::WindowsJob};
#[cfg(windows)]
use tokio::signal::windows::{ctrl_break, ctrl_c};

#[cfg(windows)]
/// Runs the agent that `arguments` name to its end and returns its exit code.
/// A setup command runs first, and when it fails its exit code is returned
/// and the agent doesn't start.
///
/// # Errors
///
/// The arguments are not a launch, Git for Windows is missing for the setup
/// command, or a program doesn't start.
pub fn managed_launch(arguments: &[String]) -> io::Result<i32> {
    let launch = WindowsLaunch::parse(arguments)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a managed launch"))?;
    if let Some(script) = launch.setup {
        let shell = command_shell::resolve(&std::env::current_dir()?, "").ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Git for Windows is missing, and the setup command needs it",
            )
        })?;
        let mut setup = shell.command(script);
        clear_hooks(&mut setup);
        let status = run_in_this_console(&mut setup)?;
        if status != 0 {
            return Ok(status);
        }
    }
    run_in_this_console(&mut command(&launch)?)
}

#[cfg(windows)]
/// Runs `command` to its end as if it were this process, in the same console,
/// and returns its exit code. It ends with this process; what it started, such
/// as a backend, does not.
///
/// # Errors
///
/// The program doesn't start.
pub fn run_in_this_console(command: &mut Command) -> io::Result<i32> {
    // Ctrl+C reaches every program of the console, and is the program's to
    // answer. While someone listens for it, it doesn't end this process, and
    // the program doesn't inherit that.
    let _left_to_the_program = (ctrl_c()?, ctrl_break()?);
    hmux_local_platform::standard_handles::keep_from_children()?;
    let mut program = command.spawn().map_err(|error| {
        io::Error::new(error.kind(), {
            let program = command.get_program().to_string_lossy();
            format!("{program}: {error}")
        })
    })?;
    // There is none for a program that has ended already.
    let _ends_with_this_process = WindowsJob::of_one(program.as_handle());
    Ok(program.wait()?.code().unwrap_or(1))
}

fn clear_hooks(command: &mut Command) {
    for variable in dure_app::managed_hook_variables_v1() {
        command.env_remove(variable);
    }
}

fn command(launch: &WindowsLaunch<'_>) -> io::Result<Command> {
    use std::io::Write;

    let search = hebbian_bounded_process::person_launch::search_path();
    let (program, script) = starting(Path::new(launch.program), search.as_deref())?;
    let mut command = Command::new(&program);
    command.args(&script);
    clear_hooks(&mut command);
    for key in INHERITED_LAUNCH_KEYS {
        command.env_remove(key);
    }
    command.env("DURE_APP_CHANNEL", launch.channel);
    let path = launch
        .command_path(search.clone())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    if let Some(path) = &path {
        command.env("PATH", path);
    }
    let node = || {
        if script.is_some() {
            Ok(program)
        } else {
            windows_node(&program, search.as_deref())
        }
    };
    if let Some(entry) = launch.hook {
        if let Err(error) = apply_hook(&mut command, Path::new(entry), node, path.as_deref()) {
            let _ = writeln!(
                io::stderr(),
                "Dure: starting without activity reporting ({entry}): {error}"
            );
        }
    } else {
        // A shared extension may still run its inert command in a channel
        // that did not publish an integration.
        use hmux_runtime_contract::windows_launch::{is_of_npm_package, windows_executable_name};
        if ["gemini", "qwen"].iter().any(|name| {
            windows_executable_name(launch.program).eq_ignore_ascii_case(name)
                || is_of_npm_package(name, launch.program)
        }) {
            let _ = pin_node(&mut command, node(), path.as_deref());
        }
    }
    command.args(launch.arguments);
    Ok(command)
}

/// cmd normally searches the working directory before PATH. Disable that
/// search and keep only absolute entries, even if the installer cannot run.
fn pin_node(
    agent: &mut Command,
    node: io::Result<PathBuf>,
    path: Option<&std::ffi::OsStr>,
) -> io::Result<PathBuf> {
    agent.env("NoDefaultCurrentDirectoryInExePath", "1");
    let parent = node
        .as_ref()
        .ok()
        .and_then(|node| node.parent())
        .filter(|p| p.is_absolute());
    let folders = std::env::split_paths(path.unwrap_or_default())
        .filter(|p| p.is_absolute() && Some(p.as_path()) != parent);
    let pinned = std::env::join_paths(parent.map(Path::to_owned).into_iter().chain(folders))
        .map_err(io::Error::other)?;
    agent.env("PATH", pinned);
    node
}

/// Only change the agent's argv or activate a reporter after all checks
/// succeed. The installer's stderr belongs to the agent's terminal.
fn apply_hook(
    agent: &mut Command,
    entry: &Path,
    node: impl FnOnce() -> io::Result<PathBuf>,
    path: Option<&std::ffi::OsStr>,
) -> io::Result<()> {
    use dure_private_files::{assert_owner_directory, assert_owner_regular_file};

    let entry = dunce::simplified(entry);
    let directory = entry
        .parent()
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("expected an absolute hook path"))?;
    let step = dure_app::MANAGED_HOOK_PROVIDERS_V1
        .into_iter()
        .filter_map(dure_app::managed_hook_step_v1)
        .find(|step| entry.file_name() == Some(step.entry.as_ref()))
        .ok_or_else(|| io::Error::other("unknown hook file"))?;
    let pinned = step.variable.map(|_| pin_node(agent, node(), path));
    assert_owner_directory(directory).map_err(io::Error::other)?;
    for file in step.files() {
        assert_owner_regular_file(&directory.join(file)).map_err(io::Error::other)?;
    }
    if let Some(argument) = step.argument {
        agent.arg(argument).arg(entry);
    } else if let (Some(variable), Some(pinned)) = (step.variable, pinned) {
        let node = pinned?;
        let mut installer = Command::new(&node);
        clear_hooks(&mut installer);
        let output = installer
            .arg(entry)
            .stderr(std::process::Stdio::inherit())
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "hook installer exited with {}",
                output.status
            )));
        }
        let answer = String::from_utf8(output.stdout).map_err(io::Error::other)?;
        let hook = Path::new(answer.trim_end_matches(['\r', '\n']));
        if hook != directory.join(step.reporter) {
            return Err(io::Error::other("unexpected hook installer answer"));
        }
        agent.env(variable, hook);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_existing_windows_extension_gets_safe_node_lookup_even_without_a_publication() {
        // The shared extension still has to return {} in a channel that
        // has no integration, including when its files have gone missing.
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("node.exe"), "").unwrap();
        for file in [
            "gemini.exe",
            "qwen.exe",
            "node_modules/@google/gemini-cli/cli.js",
            "node_modules/@qwen-code/qwen-code/cli.js",
        ] {
            let program = root.path().join(file);
            let launch = WindowsLaunch {
                channel: "stable",
                command_directory: Some("relative"),
                hook: None,
                setup: None,
                program: program.to_str().unwrap(),
                arguments: &[],
            };
            let agent = command(&launch).unwrap();
            let env = |name: &str| {
                agent
                    .get_envs()
                    .find(|(key, _)| key.eq_ignore_ascii_case(name))
                    .and_then(|(_, value)| value)
            };
            assert_eq!(env("NoDefaultCurrentDirectoryInExePath").unwrap(), "1");
            let path = env("PATH").unwrap();
            assert!(std::env::split_paths(path).all(|entry| entry.is_absolute()));
            if file.ends_with(".js") {
                assert_eq!(std::env::split_paths(path).next().unwrap(), root.path());
            }
        }
    }

    #[test]
    fn a_hook_only_activates_with_private_files_and_a_valid_installer_answer() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("channel & hooks");
        dure_private_files::create_private_directory(&folder).unwrap();
        let node = Command::new("node")
            .args(["-p", "process.execPath"])
            .output()
            .unwrap();
        let node = PathBuf::from(String::from_utf8(node.stdout).unwrap().trim());
        let input = folder.join("managed-gemini-extension.mjs");
        let hook = folder.join("managed-gemini-hook.mjs");
        let write =
            |path: &Path, bytes: &[u8]| crate::private_record::write_bytes(path, bytes).unwrap();
        for name in [
            "managed-hook-extension.mjs",
            "managed-hook-report.mjs",
            "managed-gemini-hook.mjs",
            "managed-pi-extension.mjs",
        ] {
            write(&folder.join(name), b"");
        }
        let path =
            std::env::join_paths([Path::new(""), Path::new("relative"), temp.path()]).unwrap();
        let prepare = |entry: &Path| {
            let mut command = Command::new(&node);
            command.arg("agent.js");
            let result = apply_hook(&mut command, entry, || Ok(node.clone()), Some(&path));
            command.arg("--resume").arg("a & b");
            (command, result)
        };
        let pi = folder.join("managed-pi-extension.mjs");
        let (command, result) = prepare(&pi);
        result.unwrap();
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "agent.js",
                "--extension",
                pi.to_str().unwrap(),
                "--resume",
                "a & b"
            ]
        );
        let plain = WindowsLaunch {
            channel: "stable",
            command_directory: None,
            setup: None,
            hook: None,
            program: node.to_str().unwrap(),
            arguments: &[],
        };
        let clean = super::command(&plain).unwrap();
        for name in [
            "DURE_GEMINI_HOOK_PATH",
            "DURE_QWEN_HOOK_PATH",
            "DURE_CURSOR_ORCHESTRATION",
        ] {
            assert!(
                clean
                    .get_envs()
                    .any(|(key, value)| key.eq_ignore_ascii_case(name) && value.is_none())
            );
        }
        let variable = "DURE_GEMINI_HOOK_PATH";
        for script in [
            "process.exit(9)",
            "console.log('relative')",
            "console.log('')",
        ] {
            write(&input, script.as_bytes());
            let (command, result) = prepare(&input);
            assert!(result.is_err());
            assert!(
                !command
                    .get_envs()
                    .any(|(key, value)| key == variable && value.is_some())
            );
        }
        write(
            &input,
            b"console.log(process.argv[1].replace('-extension.mjs', '-hook.mjs'))",
        );
        let (command, result) = prepare(&input);
        result.unwrap();
        let env = |name: &str| {
            command
                .get_envs()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .unwrap()
                .1
                .unwrap()
                .to_owned()
        };
        assert_eq!(env(variable), hook);
        assert_eq!(env("NoDefaultCurrentDirectoryInExePath"), "1");
        assert_eq!(
            std::env::split_paths(&env("PATH")).collect::<Vec<_>>(),
            [node.parent().unwrap(), temp.path()]
        );
        std::fs::remove_file(folder.join("managed-hook-report.mjs")).unwrap();
        assert!(prepare(&input).1.is_err());
        assert!(prepare(&pi).1.is_err());
        write(&folder.join("managed-hook-report.mjs"), b"");
        write(
            &input,
            b"import fs from 'node:fs'; fs.writeFileSync(process.argv[1] + '.ran', '')",
        );
        crate::fixture_files::share_directory(&folder);
        assert!(prepare(&input).1.is_err());
        assert!(!folder.join("managed-gemini-extension.mjs.ran").exists());
    }
}
