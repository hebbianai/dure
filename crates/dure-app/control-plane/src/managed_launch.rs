//! Starts an agent in the console this process was started in, on Windows,
//! where a program can't replace itself with another one: `managed-launch` of
//! [`dure_provider_adapter::managed_environment`]. The agent gets Dure's
//! channel and command directory in its environment and its arguments as they
//! are, never through a command line of `cmd.exe`. Hmux ends the agent with
//! this process, which it started.

use std::io;
use std::os::windows::io::AsHandle as _;
use std::path::Path;
use std::process::Command;

use dure_provider_adapter::managed_environment::{INHERITED_LAUNCH_KEYS, WindowsLaunch};
use dure_provider_adapter::program_files::starting;
use hebbian_bounded_process::command_shell;
use hebbian_bounded_process::windows_job::WindowsJob;
use tokio::signal::windows::{ctrl_break, ctrl_c};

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
        let status = run_in_this_console(&mut shell.command(script))?;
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

fn command(launch: &WindowsLaunch<'_>) -> io::Result<Command> {
    let (program, script) = starting(
        Path::new(launch.program),
        hebbian_bounded_process::person_launch::search_path().as_deref(),
    )?;
    let mut command = Command::new(program);
    command.args(script).args(approval_arguments(launch)?);
    for key in INHERITED_LAUNCH_KEYS {
        command.env_remove(key);
    }
    command.env("DURE_APP_CHANNEL", launch.channel);
    let path = launch
        .command_path(hebbian_bounded_process::person_launch::search_path())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    if let Some(path) = path {
        command.env("PATH", path);
    }
    Ok(command)
}

/// Windows launches the program directly, including when replaying a recipe.
/// Check the executable, since other programs share the same bypass spelling.
fn approval_arguments<'a>(launch: &WindowsLaunch<'a>) -> io::Result<&'a [String]> {
    let path = Path::new(launch.program);
    let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
        return Ok(launch.arguments);
    };
    let Some(provider) = dure_provider_adapter::reviewed_native_provider_ids()
        .filter(|id| dure_provider_adapter::terminal_approval_option(id).is_some())
        .filter_map(|id| dure_app::ProviderIdV1::new(id).ok())
        .find(|id| {
            dure_provider_adapter::native_provider_preflight_plan(id)
                .is_some_and(|plan| name.eq_ignore_ascii_case(&plan.executable))
        })
    else {
        return Ok(launch.arguments);
    };
    let option = dure_provider_adapter::terminal_approval_option(provider.as_str()).unwrap();
    if launch
        .arguments
        .first()
        .and_then(|arg| arg.split_once('='))
        .map(|(key, _)| key)
        != Some(option)
    {
        return Ok(launch.arguments);
    }
    match crate::provider_executable::approval_help(path)
        .and_then(|probe| {
            hebbian_bounded_process::run(&probe, std::time::Duration::from_secs(5), 128 * 1024).ok()
        })
        .and_then(|output| crate::provider_executable::approval_support(&provider, output))
    {
        Some(true) => Ok(launch.arguments),
        Some(false) => {
            eprintln!("This Oh My Pi has no {option}. It uses its own approval rules.");
            Ok(&launch.arguments[1..])
        }
        None => Err(io::Error::other(
            "Could not check Oh My Pi's approval options.",
        )),
    }
}
