//! `dure.exe` on Windows. macOS and Linux run the CLI's script itself.

#[cfg(windows)]
fn main() {
    match dure_control_plane::cli_command::run(std::env::args_os().skip(1)) {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("dure: {error}");
            std::process::exit(1);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("dure-command: only Windows needs this program");
    std::process::exit(1);
}
