//! The app opens again beside the running backend, with the real CLI and real
//! control planes. On macOS it replaces one whose app process is gone (#4060);
//! on macOS and Linux it replaces one running at a lowered priority (#4860).

use super::previous_backend::Home;
use super::*;

use std::os::unix::process::CommandExt;
use std::process::Child;

struct App(Child);

impl App {
    fn open() -> Self {
        Self(Command::new("sleep").arg("600").spawn().unwrap())
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Who runs `dure backend activate`.
enum Caller<'a> {
    Terminal,
    OpeningApp(&'a App),
    OpenApp(&'a App),
}

fn process_nice(pid: i32) -> libc::c_int {
    assert!(pid > 0, "expected positive process id, got {pid}");
    #[cfg(target_os = "macos")]
    unsafe {
        *libc::__error() = 0;
    }
    #[cfg(target_os = "linux")]
    unsafe {
        *libc::__errno_location() = 0;
    }
    let value = unsafe { libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t) };
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(0),
        "getpriority failed for pid {pid}"
    );
    value
}

fn activate_with(home: &Home, caller: Caller, nice_value: Option<libc::c_int>) -> Descriptor {
    let mut command = cli_command(home.root(), &home.hmux, &["backend", "activate", "--json"]);
    command
        .env_remove("DURE_APP_PROCESS_ID")
        .env_remove("DURE_APP_IS_OPEN");
    if let Caller::OpeningApp(app) | Caller::OpenApp(app) = &caller {
        command.env("DURE_APP_PROCESS_ID", app.0.id().to_string());
    }
    if let Caller::OpenApp(_) = caller {
        command.env("DURE_APP_IS_OPEN", "1");
    }
    if let Some(nice) = nice_value {
        unsafe {
            command.pre_exec(move || {
                if libc::setpriority(libc::PRIO_PROCESS, 0, nice) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let started = Instant::now();
    let output = output_with_recovery(&mut command);
    assert!(output.status.success(), "{output:?}");
    println!("activated in {:?}", started.elapsed());
    read_descriptor(home.root())
}

fn activate(home: &Home, caller: Caller) -> Descriptor {
    activate_with(home, caller, None)
}

#[cfg(target_os = "macos")]
#[test]
fn an_open_app_replaces_the_backend_of_an_app_that_is_gone() {
    let _fixture = process_fixture_lock();
    let home = Home::new("dure-app-restart-");

    let first_app = App::open();
    let first = activate(&home, Caller::OpeningApp(&first_app)).process_id;
    let second_app = App::open();
    assert_eq!(
        activate(&home, Caller::OpenApp(&second_app)).process_id,
        first
    );

    drop(first_app);
    // Neither a terminal nor an app that still opens replaces it.
    for caller in [Caller::Terminal, Caller::OpeningApp(&second_app)] {
        assert_eq!(activate(&home, caller).process_id, first);
    }
    let second = activate(&home, Caller::OpenApp(&second_app));
    assert_ne!(second.process_id, first);
    // The new one is noted in its turn, and stays while its app does.
    assert_eq!(
        activate(&home, Caller::OpenApp(&second_app)).process_id,
        second.process_id
    );
    stop_owned_service(home.root(), &second);
}

#[test]
fn a_backend_that_a_terminal_started_stays_when_an_app_opens() {
    let _fixture = process_fixture_lock();
    let home = Home::new("dure-terminal-start-");
    let started = activate(&home, Caller::Terminal);
    let app = App::open();
    assert_eq!(
        activate(&home, Caller::OpenApp(&app)).process_id,
        started.process_id
    );
    stop_owned_service(home.root(), &started);
}

#[test]
fn an_open_app_replaces_a_lowered_priority_backend() {
    let _fixture = process_fixture_lock();
    let home = Home::new("dure-lowered-backend-");

    let baseline = process_nice(std::process::id() as i32);
    let lowered_nice = baseline.max(0).saturating_add(10).min(19);
    let lowered = activate_with(&home, Caller::Terminal, Some(lowered_nice));
    assert!(
        process_nice(lowered.process_id) >= lowered_nice,
        "expected lowered backend to inherit nice >= {lowered_nice}, got {}",
        process_nice(lowered.process_id)
    );

    let app = App::open();
    // Neither a terminal nor an app that still opens replaces it.
    for caller in [Caller::Terminal, Caller::OpeningApp(&app)] {
        assert_eq!(activate(&home, caller).process_id, lowered.process_id);
    }

    let replaced = activate(&home, Caller::OpenApp(&app));
    assert_ne!(replaced.process_id, lowered.process_id);
    assert_eq!(process_nice(replaced.process_id), baseline);

    // The normal-priority backend stays when the open app checks again.
    assert_eq!(
        activate(&home, Caller::OpenApp(&app)).process_id,
        replaced.process_id
    );
    stop_owned_service(home.root(), &replaced);
}

#[cfg(target_os = "linux")]
#[test]
fn on_linux_a_normal_backend_stays_when_its_app_quits() {
    let _fixture = process_fixture_lock();
    let home = Home::new("dure-linux-app-quit-");

    let first_app = App::open();
    let first = activate(&home, Caller::OpeningApp(&first_app));
    drop(first_app);

    let second_app = App::open();
    assert_eq!(
        activate(&home, Caller::OpenApp(&second_app)).process_id,
        first.process_id
    );
    stop_owned_service(home.root(), &first);
}
