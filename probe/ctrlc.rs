// stop|leave READY PROGRAM ARGS…: starts it as Dure starts the cloud client, then sends Ctrl+C or not.
#[cfg(windows)]
fn main() {
    use hebbian_bounded_process::console_interrupt::{send_ctrl_c, sends_ctrl_c, spawn_receiving_ctrl_c};
    use std::process::Command;
    use std::time::{Duration, Instant};
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args[0] == "send" { std::process::exit(i32::from(send_ctrl_c(args[1].parse().unwrap()).is_err())); }
    if args[0].starts_with("listen") {
        use windows_sys::Win32::System::Console::{GetConsoleProcessList, SetConsoleCtrlHandler};
        static CAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        unsafe extern "system" fn note(_: u32) -> i32 { CAME.store(true, std::sync::atomic::Ordering::SeqCst); 1 }
        unsafe { SetConsoleCtrlHandler(Some(note), 1) };
        if args[0] == "listen-clear" { unsafe { SetConsoleCtrlHandler(None, 0) }; }
        let mut ids = [0u32; 16];
        let count = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), 16) };
        println!("PROBE   listener {} shares its console with {:?}", std::process::id(), &ids[..count.min(16) as usize]);
        std::fs::write(&args[1], "").unwrap();
        for _ in 0..100 {
            if CAME.load(std::sync::atomic::Ordering::SeqCst) { println!("PROBE   listener: CTRL+C CAME"); std::process::exit(73); }
            std::thread::sleep(Duration::from_millis(50));
        }
        println!("PROBE   listener: nothing came in 5 s"); std::process::exit(74);
    }
    let mut command = Command::new(&args[2]);
    command.args(&args[3..]);
    use std::os::windows::process::CommandExt as _; let mut child = spawn_receiving_ctrl_c(|flags| command.creation_flags(flags).stdin(std::process::Stdio::null()).spawn()).unwrap(); println!("PROBE   driver started {}", child.id());
    let began = Instant::now();
    while !std::path::Path::new(&args[1]).exists() {
        assert!(began.elapsed() < Duration::from_secs(60), "the model was never asked");
        assert!(child.try_wait().unwrap().is_none(), "Codex ended before the model was asked");
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_secs(1));
    if args[0] == "stop" {
        let sent = sends_ctrl_c(Command::new(std::env::current_exe().unwrap()).args(["send", &child.id().to_string()])).status().unwrap();
        println!("PROBE sent: {}", sent.success());
    }
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(12) {
        if let Some(status) = child.try_wait().unwrap() { println!("PROBE ended after {} ms with {status}", began.elapsed().as_millis()); return; }
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("PROBE still running after 12 s"); child.kill().unwrap();
}
#[cfg(not(windows))]
fn main() {}
