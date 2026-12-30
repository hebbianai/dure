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

use dure_app::{ManagedHookActivationV1, ManagedHookStepV1};
use dure_provider_adapter::managed_environment::{INHERITED_LAUNCH_KEYS, WindowsLaunch};
use dure_provider_adapter::program_files::{starting, windows_node};
#[cfg(windows)]
use hebbian_bounded_process::{command_shell, windows_job::WindowsJob};
#[cfg(windows)]
use tokio::signal::windows::{ctrl_break, ctrl_c};

/// Runs the agent that `arguments` name to its end and returns its exit code.
/// A setup command runs first, and when it fails its exit code is returned
/// and the agent doesn't start.
///
/// # Errors
///
/// The arguments are not a launch, Git for Windows is missing for the setup
/// command, or a program doesn't start.
#[cfg(windows)]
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

/// Runs `command` to its end as if it were this process, in the same console,
/// and returns its exit code. It ends with this process; what it started, such
/// as a backend, does not.
///
/// # Errors
///
/// The program doesn't start.
#[cfg(windows)]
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
    for variable in dure_app::managed_launch_selections_v1() {
        command.env_remove(variable);
    }
}

fn command(launch: &WindowsLaunch<'_>) -> io::Result<Command> {
    let search = hebbian_bounded_process::person_launch::search_path();
    let (program, script) = starting(Path::new(launch.program), search.as_deref())?;
    let driver = launch.hook.map(Path::new).filter(|entry| {
        step_of(entry).is_some_and(|step| step.activation == ManagedHookActivationV1::Driver)
    });
    let mut command = if let Some(entry) = driver {
        let mut command = under_driver(entry).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "Dure can't start Codex without {}: {error}",
                    entry.display()
                ),
            )
        })?;
        command.arg(launch.program);
        command
    } else {
        let mut command = Command::new(&program);
        command.args(&script);
        command
    };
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
    // Qwen Code's extension is shared: its hook asks for Node in every
    // launch, also in one of a channel that published no integration.
    let node = if is_qwen(launch) {
        let node = if script.is_some() {
            Ok(program)
        } else {
            windows_node(&program, search.as_deref())
        };
        see_to_node(&mut command, node.as_deref().ok(), path.as_deref()).and(node)
    } else {
        Err(io::ErrorKind::NotFound.into())
    };
    if let Some(entry) = launch.hook.filter(|_| driver.is_none())
        && let Err(error) = apply_hook(&mut command, Path::new(entry), node)
    {
        without_reports(entry, &error);
    }
    command.args(approval_arguments(launch, &command));
    Ok(command)
}

/// Windows launches the program directly, including when replaying a recipe.
/// Check the executable, since other programs share the same bypass spelling.
fn approval_arguments<'a>(launch: &WindowsLaunch<'a>, command: &Command) -> &'a [String] {
    use dure_provider_adapter as adapter;
    use hebbian_bounded_process::{CommandSpec, run};

    let args = launch.arguments;
    let Some(argument) = args.first() else {
        return args;
    };
    let Some(name) = Path::new(launch.program)
        .file_stem()
        .and_then(|s| s.to_str())
    else {
        return args;
    };
    if !adapter::reviewed_native_provider_ids()
        .filter(|id| adapter::terminal_approval_argument(id) == Some(argument.as_str()))
        .filter_map(|id| dure_app::ProviderIdV1::new(id).ok())
        .any(|id| {
            adapter::native_provider_preflight_plan(&id)
                .is_some_and(|plan| name.eq_ignore_ascii_case(&plan.executable))
        })
    {
        return args;
    }
    // Use the same executable, script and environment as the actual launch.
    let mut probe = CommandSpec::new(command.get_program());
    probe
        .args(command.get_args())
        .arg("--version")
        .capture_stderr(true)
        .clear_env();
    for (key, value) in std::env::vars_os() {
        if !command
            .get_envs()
            .any(|(name, _)| name.eq_ignore_ascii_case(&key))
        {
            probe.env(key, value);
        }
    }
    for (key, value) in command.get_envs() {
        if let Some(value) = value {
            probe.env(key, value);
        }
    }
    probe.env("NO_COLOR", "1");
    let supported = run(&probe, std::time::Duration::from_secs(5), 4096)
        .ok()
        .filter(|output| output.status.success() && !output.exceeded_limit)
        .and_then(|mut output| {
            output.stdout.push(b'\n');
            output.stdout.extend(output.stderr);
            adapter::oh_my_pi_supports_approvals(std::str::from_utf8(&output.stdout).ok()?)
        });
    match supported {
        Some(true) => args,
        Some(false) => {
            say(adapter::managed_environment::APPROVAL_LEGACY);
            &args[1..]
        }
        None => {
            say(adapter::managed_environment::APPROVAL_UNCHECKED);
            args
        }
    }
}

fn without_reports(entry: &str, error: &io::Error) {
    say(&format!(
        "Dure: starting without activity reporting ({entry}): {error}"
    ));
}

/// Tells the person in the agent's terminal.
fn say(notice: &str) {
    use std::io::Write as _;
    let _ = writeln!(io::stderr(), "{notice}");
}

/// This program as Codex's driver, before the Codex it starts.
fn under_driver(entry: &Path) -> io::Result<Command> {
    let entry = dunce::simplified(entry);
    checked_step(entry)?;
    let driver: dure_app::CodexDriverV1 = serde_json::from_slice(&std::fs::read(entry)?)?;
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["codex-native-driver", "--runtime"])
        .arg(driver.hmux_runtime)
        .arg("--");
    Ok(command)
}

fn is_qwen(launch: &WindowsLaunch<'_>) -> bool {
    use hmux_runtime_contract::windows_launch::{is_of_npm_package, windows_executable_name};
    let installs = |entry: &str| {
        step_of(Path::new(entry)).is_some_and(|step| {
            matches!(step.activation, ManagedHookActivationV1::Installer { .. })
        })
    };
    windows_executable_name(launch.program).eq_ignore_ascii_case("qwen")
        || is_of_npm_package("qwen", launch.program)
        || launch.hook.is_some_and(installs)
}

fn step_of(entry: &Path) -> Option<ManagedHookStepV1> {
    dure_app::MANAGED_HOOK_PROVIDERS_V1
        .into_iter()
        .chain(["codex"])
        .filter_map(dure_app::managed_hook_step_v1)
        .find(|step| entry.file_name() == Some(step.entry.as_ref()))
}

/// The agent looks for the hook's `node.exe` on its PATH, and would take a
/// relative entry from the project's folder. So the agent gets no relative
/// entries, and its own Node behind the others when they have none.
fn see_to_node(
    agent: &mut Command,
    node: Option<&Path>,
    path: Option<&std::ffi::OsStr>,
) -> io::Result<()> {
    let mut folders: Vec<_> = std::env::split_paths(path.unwrap_or_default())
        .filter(|folder| folder.is_absolute())
        .collect();
    let has_node = |folder: &PathBuf| folder.join("node.exe").is_file();
    if let Some(own) = node.and_then(Path::parent)
        && own.is_absolute()
        && !folders.iter().any(has_node)
    {
        folders.push(own.to_owned());
    }
    agent.env(
        "PATH",
        std::env::join_paths(folders).map_err(io::Error::other)?,
    );
    Ok(())
}

/// The published folder and step of `entry`, whose files only this account can
/// have written.
fn checked_step(entry: &Path) -> io::Result<(&Path, ManagedHookStepV1)> {
    use dure_private_files::{assert_only_owner_writes, assert_owner_regular_file};

    let directory = entry
        .parent()
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("expected an absolute hook path"))?;
    let step = step_of(entry).ok_or_else(|| io::Error::other("unknown hook file"))?;
    assert_only_owner_writes(directory).map_err(io::Error::other)?;
    for file in step.files() {
        assert_owner_regular_file(&directory.join(file)).map_err(io::Error::other)?;
    }
    Ok((directory, step))
}

/// Only change the agent's argv or activate a reporter after all checks
/// succeed. The installer's stderr belongs to the agent's terminal.
fn apply_hook(agent: &mut Command, entry: &Path, node: io::Result<PathBuf>) -> io::Result<()> {
    use std::process::Stdio;

    let entry = dunce::simplified(entry);
    let (directory, step) = checked_step(entry)?;
    match step.activation {
        // The agent's own command (`under_driver`).
        ManagedHookActivationV1::Driver => {}
        ManagedHookActivationV1::Argument(flag) => {
            agent.arg(flag).arg(entry);
        }
        ManagedHookActivationV1::Installer { variable, reporter } => {
            let mut installer = Command::new(node?);
            clear_hooks(&mut installer);
            // Its answer is the reporter beside it, which is checked above.
            let status = installer
                .arg(entry)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .status()?;
            if !status.success() {
                return Err(io::Error::other(format!(
                    "hook installer exited with {status}"
                )));
            }
            agent.env(variable, directory.join(reporter));
        }
    }
    Ok(())
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn approval_version_is_checked_again_for_each_windows_launch() {
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("omp");
        let args = [
            "--approval-mode=always-ask".to_owned(),
            "--resume".into(),
            "saved".into(),
        ];
        let launch = WindowsLaunch {
            channel: "stable",
            command_directory: None,
            hook: None,
            setup: None,
            program: program.to_str().unwrap(),
            arguments: &args,
        };
        for (reply, skip) in [
            ("sleep 0.6; echo omp/15.4.3 >&2", 1),
            ("echo omp/15.5.0", 0),
            ("exit 2", 0),
            ("echo omp/15.4.bad", 0),
            ("exec sleep 9", 0),
        ] {
            crate::fixture_executable::write_fixture_executable(
                &program,
                format!("#!/bin/sh\n[ \"$1\" = --version ] && [ $# = 1 ] || exit 1\n{reply}\n"),
            );
            let before = std::time::Instant::now();
            let agent = command(&launch).unwrap();
            if reply == "exec sleep 9" {
                assert!((4.8..8.0).contains(&before.elapsed().as_secs_f64()));
            }
            assert_eq!(
                agent.get_args().collect::<Vec<_>>(),
                args[skip..]
                    .iter()
                    .map(std::ffi::OsStr::new)
                    .collect::<Vec<_>>()
            );
        }
        crate::fixture_executable::write_fixture_executable(
            &program,
            "#!/bin/sh\ntouch \"$0.probed\"\necho omp/15.4.3\n",
        );
        let bypass = ["--approval-mode=yolo".to_owned()];
        let agent = command(&WindowsLaunch {
            arguments: &bypass,
            ..launch
        })
        .unwrap();
        assert_eq!(agent.get_args().next().unwrap(), "--approval-mode=yolo");
        assert!(!program.with_extension("probed").exists());
    }

    #[test]
    fn an_existing_windows_extension_finds_a_node_even_without_a_publication() {
        // The shared extension still has to return {} in a channel that
        // has no integration, including when its files have gone missing.
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("node.exe"), "").unwrap();
        for file in ["qwen.exe", "node_modules/@qwen-code/qwen-code/cli.js"] {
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
            let folders: Vec<_> = std::env::split_paths(env("PATH").unwrap()).collect();
            assert!(folders.iter().all(|folder| folder.is_absolute()));
            let node = |folder: &PathBuf| folder.join("node.exe").is_file();
            assert!(!file.ends_with(".js") || folders.iter().any(node));
        }
    }

    #[test]
    fn codex_starts_under_its_driver_only_with_the_channels_own_file() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("channel & hooks");
        dure_private_files::create_private_directory(&folder).unwrap();
        let hook = folder.join("managed-codex-driver.json");
        let driver = dure_app::CodexDriverV1 {
            hmux_runtime: temp.path().join("hmux runtime.exe"),
        };
        let written = serde_json::to_vec(&driver).unwrap();
        crate::private_record::write_bytes(&hook, &written).unwrap();
        let codex = temp.path().join("codex.exe");
        let arguments = ["--".to_owned(), "a & b".to_owned()];
        let launch = WindowsLaunch {
            channel: "stable",
            command_directory: None,
            hook: hook.to_str(),
            setup: None,
            program: codex.to_str().unwrap(),
            arguments: &arguments,
        };
        let words = |command: &Command| {
            let program = std::iter::once(command.get_program());
            program
                .chain(command.get_args())
                .map(|word| word.to_owned())
                .collect::<Vec<_>>()
        };

        let own = std::env::current_exe().unwrap();
        let expected = [
            own.as_os_str(),
            "codex-native-driver".as_ref(),
            "--runtime".as_ref(),
            driver.hmux_runtime.as_os_str(),
            "--".as_ref(),
            codex.as_os_str(),
            "--".as_ref(),
            "a & b".as_ref(),
        ];
        assert_eq!(words(&command(&launch).unwrap()), expected);

        crate::fixture_files::open_too_far(&folder);
        let refused = command(&launch).err().unwrap().to_string();
        assert!(refused.contains("managed-codex-driver.json"), "{refused}");
    }

    #[test]
    fn a_hook_only_activates_with_private_files_and_a_finished_installer() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("channel & hooks");
        dure_private_files::create_private_directory(&folder).unwrap();
        let node = Command::new("node")
            .args(["-p", "process.execPath"])
            .output()
            .unwrap();
        let node = PathBuf::from(String::from_utf8(node.stdout).unwrap().trim());
        let input = folder.join("managed-qwen-extension.mjs");
        let hook = folder.join("managed-qwen-hook.mjs");
        let write =
            |path: &Path, bytes: &[u8]| crate::private_record::write_bytes(path, bytes).unwrap();
        for name in [
            "managed-hook-extension.mjs",
            "managed-hook-report.mjs",
            "managed-qwen-hook.mjs",
            "managed-pi-extension.mjs",
        ] {
            write(&folder.join(name), b"");
        }
        let path =
            std::env::join_paths([Path::new(""), Path::new("relative"), temp.path()]).unwrap();
        let prepare = |entry: &Path| {
            let mut command = Command::new(&node);
            command.arg("agent.js");
            see_to_node(&mut command, Some(&node), Some(&path)).unwrap();
            let result = apply_hook(&mut command, entry, Ok(node.clone()));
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
        let variable = "DURE_QWEN_HOOK_PATH";
        write(&input, b"process.exit(9)");
        let (command, result) = prepare(&input);
        assert!(result.is_err());
        assert!(
            !command
                .get_envs()
                .any(|(key, value)| key == variable && value.is_some())
        );
        write(&input, b"");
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
        assert_eq!(
            std::env::split_paths(&env("PATH")).collect::<Vec<_>>(),
            [temp.path(), node.parent().unwrap()]
        );
        std::fs::remove_file(folder.join("managed-hook-report.mjs")).unwrap();
        assert!(prepare(&input).1.is_err());
        assert!(prepare(&pi).1.is_err());
        write(&folder.join("managed-hook-report.mjs"), b"");
        write(
            &input,
            b"import fs from 'node:fs'; fs.writeFileSync(process.argv[1] + '.ran', '')",
        );
        crate::fixture_files::open_too_far(&folder);
        assert!(prepare(&input).1.is_err());
        assert!(!folder.join("managed-qwen-extension.mjs.ran").exists());
    }
}
