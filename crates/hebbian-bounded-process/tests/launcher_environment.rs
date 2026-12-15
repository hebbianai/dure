#![cfg(unix)]
//! The recorded values belong to the whole process, so this binary holds one
//! test.

use hebbian_bounded_process::{CommandSpec, launcher_environment, person_launch, run};
use std::collections::BTreeMap;
use std::process::Command;
use std::time::Duration;

const SEARCH_PATH: &str = "DURE_TEST_LAUNCHER_SEARCH_PATH";
const LAUNCHER_ONLY: &str = "DURE_TEST_LAUNCHER_ONLY";
const CHOSEN: &str = "DURE_TEST_CHOSEN_BY_THE_COMMAND";
const UNRECORDED: &str = "DURE_TEST_UNRECORDED";

fn variables(output: &[u8]) -> BTreeMap<String, String> {
    String::from_utf8_lossy(output)
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

fn environment_of_bounded_command(
    configure: impl FnOnce(&mut CommandSpec),
) -> BTreeMap<String, String> {
    let mut command = CommandSpec::new("/usr/bin/env");
    configure(&mut command);
    variables(
        &run(&command, Duration::from_secs(5), 64 * 1024)
            .unwrap()
            .stdout,
    )
}

fn environment_of_restored_command(
    configure: impl FnOnce(&mut Command),
) -> BTreeMap<String, String> {
    let mut command = Command::new("/usr/bin/env");
    configure(&mut command);
    person_launch::restore(&mut command);
    variables(&command.output().unwrap().stdout)
}

fn value<'a>(environment: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    environment.get(name).map(String::as_str)
}

#[test]
fn launches_for_the_person_get_the_recorded_values_and_the_process_keeps_its_own() {
    // SAFETY: this binary runs no other test, so no other thread reads the
    // environment.
    unsafe {
        std::env::set_var(SEARCH_PATH, "/image/lib:/person/lib");
        std::env::set_var(LAUNCHER_ONLY, "/image");
        std::env::set_var(CHOSEN, "inherited");
        std::env::set_var(UNRECORDED, "kept");
    }

    // A process that recorded nothing launches its programs unchanged.
    for environment in [
        environment_of_bounded_command(|_| {}),
        environment_of_restored_command(|_| {}),
    ] {
        assert_eq!(
            value(&environment, SEARCH_PATH),
            Some("/image/lib:/person/lib")
        );
        assert_eq!(value(&environment, LAUNCHER_ONLY), Some("/image"));
    }

    launcher_environment::record(vec![
        (SEARCH_PATH.into(), Some("/person/lib".into())),
        (LAUNCHER_ONLY.into(), None),
        (CHOSEN.into(), Some("recorded".into())),
    ]);
    // Only the first record counts.
    launcher_environment::record(vec![(UNRECORDED.into(), None)]);

    for environment in [
        environment_of_bounded_command(|_| {}),
        environment_of_restored_command(|_| {}),
    ] {
        assert_eq!(value(&environment, SEARCH_PATH), Some("/person/lib"));
        assert_eq!(value(&environment, LAUNCHER_ONLY), None);
        assert_eq!(value(&environment, CHOSEN), Some("recorded"));
        assert_eq!(value(&environment, UNRECORDED), Some("kept"));
    }

    // What a command sets or removes itself wins over the recorded values.
    let bounded = environment_of_bounded_command(|command| {
        command.env(CHOSEN, "chosen");
    });
    assert_eq!(value(&bounded, CHOSEN), Some("chosen"));
    let restored = environment_of_restored_command(|command| {
        command.env(CHOSEN, "chosen").env_remove(SEARCH_PATH);
    });
    assert_eq!(value(&restored, CHOSEN), Some("chosen"));
    assert_eq!(value(&restored, SEARCH_PATH), None);

    // A command with an environment of its own clears it after the restore,
    // so it gets nothing back.
    let own_environment = BTreeMap::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]);
    let cleared = environment_of_bounded_command(|command| {
        command.clear_env().env("PATH", "/usr/bin:/bin");
    });
    assert_eq!(cleared, own_environment);
    let mut command = Command::new("/usr/bin/env");
    person_launch::restore(&mut command);
    command.env_clear().env("PATH", "/usr/bin:/bin");
    assert_eq!(
        variables(&command.output().unwrap().stdout),
        own_environment
    );

    // The process itself keeps the launcher's values.
    assert_eq!(
        std::env::var(SEARCH_PATH).as_deref(),
        Ok("/image/lib:/person/lib")
    );
    assert_eq!(std::env::var(LAUNCHER_ONLY).as_deref(), Ok("/image"));
}
