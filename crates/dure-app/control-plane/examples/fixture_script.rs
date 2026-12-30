//! What a test's shell script is on Windows, which starts no scripts:
//! `write_fixture_executable` puts this program there, followed by the script
//! and the shell that runs it. The shell ends when this program does.

#[cfg(windows)]
#[path = "../src/fixture_executable.rs"]
// Only the marker is used here.
#[allow(dead_code)]
mod fixture_executable;

#[cfg(windows)]
fn main() -> std::io::Result<()> {
    use std::os::windows::io::AsHandle as _;

    // This program holds it as a constant too, so the last one counts.
    use fixture_executable::windows_script::MARKER;

    let own = std::env::current_exe()?;
    let contents = std::fs::read(&own)?;
    let start = contents
        .windows(MARKER.len())
        .rposition(|window| window == MARKER)
        .expect("a script follows this program")
        + MARKER.len();
    let (shell, script) = std::str::from_utf8(&contents[start..])
        .expect("the script is text")
        .split_once('\n')
        .expect("a shell comes before the script");
    // Git's shell and its tools read `/` in a path everywhere.
    let own = own.to_string_lossy().replace('\\', "/");
    let job = hebbian_bounded_process::windows_job::WindowsJob::create(None)?;
    // Git's shell splits its command line by rules of its own, so the script
    // brings its arguments along, and `Shell` spells it for that shell.
    let mut call = String::from("set --");
    for argument in std::env::args().skip(1) {
        call.push_str(&format!(" '{}'", argument.replace('\'', r"'\''")));
    }
    // A command line holds 32,767 characters. Long arguments go through a file.
    if call.len() > 8_000 {
        let long = format!("{own}.{}.args", std::process::id());
        std::fs::write(&long, &call)?;
        call = format!(". '{long}'; rm '{long}'");
    }
    let shell = hebbian_bounded_process::command_shell::Shell {
        program: shell.into(),
        search_path: std::env::var_os("PATH"),
    };
    // Ctrl+C is the script's to answer.
    let _left_to_the_script = tokio::signal::windows::ctrl_c()?;
    let mut child = std::process::Command::new(&shell.program)
        .args(shell.args(&format!("{call}\n{script}")))
        .arg(&own)
        .spawn()?;
    job.assign(child.as_handle())?;
    let status = child.wait()?;
    // What the script left running goes on, as on Unix.
    job.release()?;
    std::process::exit(status.code().unwrap_or(1));
}

#[cfg(not(windows))]
fn main() {}
