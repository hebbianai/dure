//! The app opens again beside the backend that its last process started, with
//! the real CLI and real control planes (#4060). macOS lets sessions reach the
//! local network only as that process, so an open app starts its own.

use super::previous_backend::Home;
use super::*;

use std::process::Child;

struct App(Child);

impl App {
    fn open() -> Self {
        Self(Command::new("/bin/sleep").arg("600").spawn().unwrap())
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

fn activate(home: &Home, caller: Caller) -> Descriptor {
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
    let started = Instant::now();
    let output = output_with_recovery(&mut command);
    assert!(output.status.success(), "{output:?}");
    println!("activated in {:?}", started.elapsed());
    read_descriptor(home.root())
}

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
