//! A backend that was killed leaves the processes it started behind. None of
//! them may keep its generation lock held: nothing takes over from it until
//! that lock is free (#1995).
//!
//! The backend runs as the CLI starts it, with a real `ssh` to another
//! backend (`client_link_ssh`) and a provider it signs in. Linux only, as that
//! `ssh` is.

use super::client_link_ssh::{Lab, kill_backend};
use super::provider_sign_in::{Adding, write_codex_sign_in};
use super::*;

/// The processes that have `file` open.
fn holders(file: &Path) -> Vec<i32> {
    let file = fs::canonicalize(file).unwrap();
    let mut holders: Vec<i32> = fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .filter(|process_id| {
            fs::read_dir(format!("/proc/{process_id}/fd")).is_ok_and(|open| {
                open.flatten()
                    .any(|entry| fs::read_link(entry.path()).is_ok_and(|target| target == file))
            })
        })
        .collect();
    holders.sort_unstable();
    holders
}

/// The program `process_id` runs and the process that started it.
fn program_and_parent(process_id: i32) -> Option<(String, i32)> {
    let status = fs::read_to_string(format!("/proc/{process_id}/status")).ok()?;
    let field = |name: &str| {
        status
            .lines()
            .find_map(|line| Some(line.strip_prefix(name)?.trim().to_owned()))
    };
    Some((field("Name:")?, field("PPid:")?.parse().ok()?))
}

/// A process the backend left behind, ended with the test.
struct LeftBehind(i32);

impl LeftBehind {
    fn runs(&self) -> bool {
        fs::read_to_string(format!("/proc/{}/stat", self.0))
            .is_ok_and(|stat| !stat.contains(") Z "))
    }
}

impl Drop for LeftBehind {
    fn drop(&mut self) {
        unsafe { libc::kill(self.0, libc::SIGKILL) };
    }
}

#[test]
fn nothing_a_killed_backend_started_keeps_its_lock() {
    let _fixture = process_fixture_lock();
    let lab = Lab::start(true);
    let root = lab.computer.as_path();
    // That `ssh` waits for an answer, whether or not its backend still runs.
    lab.machine.freeze();
    lab.consent();
    write_codex_sign_in(root);
    let mut adding = Adding::start(root, &lab.computer_hmux, "codex", "work");
    assert_eq!(adding.next()["stage"], "waiting_for_person");

    let backend = read_descriptor(root);
    let lock = root.join(format!("backend/service.{}.lock", backend.generation));
    let started = |program: &str| {
        until(Duration::from_secs(20), program, || {
            fs::read_dir("/proc")
                .unwrap()
                .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
                .find(|process_id| {
                    program_and_parent(*process_id).is_some_and(|(name, parent)| {
                        name == program && parent == backend.process_id
                    })
                })
        })
    };
    let left = [started("ssh"), started("codex")].map(LeftBehind);
    assert_eq!(holders(&lock), [backend.process_id]);

    kill_backend(root).expect("the computer's backend serves its home");
    wait_owned_service_exit(&backend);
    let runs = left.each_ref().map(LeftBehind::runs);
    assert_eq!(runs, [true, true], "ssh, the provider");
    assert!(holders(&lock).is_empty());
    let lock = fs::File::open(&lock).unwrap();
    assert_eq!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0,
        "a process it started keeps its lock"
    );

    adding.child.kill().unwrap();
    adding.child.wait().unwrap();
    stop_owned_service(&lab.remote, &read_descriptor(&lab.remote));
}
