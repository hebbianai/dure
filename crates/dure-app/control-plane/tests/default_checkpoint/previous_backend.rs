//! A backend that hangs while it is being replaced, against the real CLI and
//! real control planes (#1995). SIGSTOP stands in for the hang: the process
//! keeps its generation lock, the kernel still accepts its connections, and
//! nothing ever answers.

use super::*;

use std::os::unix::process::ExitStatusExt;
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// How long the app lets `dure backend activate` run.
const APP_ACTIVATION_LIMIT: Duration = Duration::from_secs(30);

/// A backend the CLI started, paused, and ended with the test.
pub(super) struct PausedBackend {
    process_id: i32,
    pub(super) ended: bool,
}

impl PausedBackend {
    pub(super) fn pause(process_id: i32) -> Self {
        Self::try_pause(process_id).unwrap()
    }

    /// None when the process is gone already.
    pub(super) fn try_pause(process_id: i32) -> Option<Self> {
        (unsafe { libc::kill(process_id, libc::SIGSTOP) } == 0).then_some(Self {
            process_id,
            ended: false,
        })
    }

    fn pause_again(&self) {
        assert_eq!(unsafe { libc::kill(self.process_id, libc::SIGSTOP) }, 0);
    }

    pub(super) fn resume(&self) {
        assert_eq!(unsafe { libc::kill(self.process_id, libc::SIGCONT) }, 0);
    }

    pub(super) fn kill(&mut self) {
        assert_eq!(unsafe { libc::kill(self.process_id, libc::SIGKILL) }, 0);
        self.ended = true;
    }

    fn runs(&self) -> bool {
        unsafe { libc::kill(self.process_id, 0) == 0 }
    }
}

impl Drop for PausedBackend {
    fn drop(&mut self) {
        if !self.ended {
            unsafe { libc::kill(self.process_id, libc::SIGKILL) };
        }
    }
}

pub(super) struct Home {
    temporary: tempfile::TempDir,
    pub(super) hmux: PathBuf,
    /// Another installation's control plane, which an activation puts in the
    /// running one's place.
    pub(super) other: PathBuf,
}

impl Home {
    pub(super) fn new(prefix: &str) -> Self {
        let temporary = tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in("/tmp")
            .unwrap();
        fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let root = temporary.path();
        // Start as on a desktop where the app already published its hooks.
        // Writing every provider's hooks can exhaust the startup budget before
        // the test even pauses the owner.
        write_provider_runtime_integration_fixture(root);
        let hmux = root.join("hmux");
        write_fixture_executable(&hmux, b"#!/bin/sh\nexit 1\n");
        let release = root.join("other-release/bin");
        fs::create_dir_all(&release).unwrap();
        let other = release.join("dure-control-plane");
        copy_fixture_executable(env!("CARGO_BIN_EXE_dure-control-plane"), &other);
        Self {
            hmux,
            other,
            temporary,
        }
    }

    pub(super) fn root(&self) -> &Path {
        self.temporary.path()
    }

    pub(super) fn boot(&self) -> Descriptor {
        let boot = output_with_recovery(&mut cli_command(
            self.root(),
            &self.hmux,
            &["backend", "reconcile", "--json"],
        ));
        assert!(boot.status.success(), "{boot:?}");
        read_descriptor(self.root())
    }

    /// Only after boot, when both pings of the source will go unanswered.
    fn pause_owner(&self, owner: &Descriptor) -> PausedBackend {
        shorten_cli_wait(
            self.root(),
            "local-backend-service-wait.mjs",
            "const SERVICE_ANSWER_MS = 3_000;",
            750,
        );
        PausedBackend::pause(owner.process_id)
    }

    /// `dure backend activate` of the installation with `control_plane`.
    pub(super) fn activation(&self, control_plane: &Path) -> Command {
        let mut command = cli_command(
            self.root(),
            &self.hmux,
            &["backend", "activate", "--backend", "local", "--json"],
        );
        command
            .env("DURE_CONTROL_PLANE_BIN", control_plane)
            // The successor retries shutdown while its source is paused.
            .env("DURE_TEST_REPLACEMENT_WAIT_MS", "750")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// `dure backend activate` as the app runs it: ended after its limit.
    pub(super) fn activate(&self) -> Output {
        let mut child = self.activation(&self.other).spawn().unwrap();
        let deadline = Instant::now() + APP_ACTIVATION_LIMIT;
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= deadline {
                child.kill().unwrap();
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        child.wait_with_output().unwrap()
    }

    /// What the CLI reported, and each line it wrote meanwhile.
    fn cli(&self, arguments: &[&str], limit_ms: Option<u64>) -> (ExitStatus, Value, String) {
        let mut command = cli_command(self.root(), &self.hmux, arguments);
        command.env("DURE_CONTROL_PLANE_BIN", &self.other);
        if let Some(ms) = limit_ms {
            command.env("DURE_TEST_REPLACEMENT_WAIT_MS", ms.to_string());
        }
        let output = command.output().unwrap();
        let report = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{error}: {output:?}"));
        (
            output.status,
            report,
            String::from_utf8(output.stderr).unwrap(),
        )
    }

    pub(super) fn previous(&self) -> Value {
        self.previous_with_limit(Some(250))
    }

    fn previous_with_limit(&self, limit_ms: Option<u64>) -> Value {
        let (status, previous, _) = self.cli(&["backend", "previous", "--json"], limit_ms);
        assert!(status.success(), "{previous}");
        previous
    }

    pub(super) fn end_previous(&self, process: &str) -> (Option<i32>, Value) {
        self.end_previous_with_limit(process, Some(500))
    }

    fn end_previous_with_limit(
        &self,
        process: &str,
        limit_ms: Option<u64>,
    ) -> (Option<i32>, Value) {
        let (status, outcome, progress) = self.cli(
            &["backend", "end-previous", "--process", process, "--json"],
            limit_ms,
        );
        // It says that it asks once more, and that it ends it only once it
        // told it to stop.
        let stages = progress
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|line| line["kind"] == "dure.backend.end_previous.progress")
            .map(|line| line["stage"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        let told = outcome["outcome"] != "refused" || outcome.get("signal").is_some();
        // One that is refused the start lock asks nothing.
        let asked = !["starting", "ending"].contains(&outcome["reason"].as_str().unwrap_or(""));
        assert_eq!(
            stages,
            &["asking", "ending"][..usize::from(asked) + usize::from(told)],
            "{outcome}: {progress}"
        );
        (status.code(), outcome)
    }

    /// The lock of a descriptor transition, which a backend that hung inside
    /// one holds until its process ends.
    fn hold_transition(&self) -> fs::File {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.root().join("backend/descriptor.transition.lock"))
            .unwrap();
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);
        lock
    }

    pub(super) fn backend_files(&self, suffix: &str) -> Vec<String> {
        let mut names = fs::read_dir(self.root().join("backend"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.ends_with(suffix))
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    pub(super) fn intent(&self, generation: &str) -> PathBuf {
        self.root()
            .join("backend/replacement-intents")
            .join(format!("{generation}.json"))
    }

    /// The run record of the process that serves now, and its file.
    pub(super) fn run_record(&self, process_id: i32) -> (PathBuf, Value) {
        fs::read_dir(self.root().join("backend/hub-runs"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|kind| kind == "json"))
            .map(|path| {
                let record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                (path, record)
            })
            .find(|(_, record)| record["processId"] == process_id)
            .unwrap_or_else(|| panic!("no run record for {process_id}"))
    }

    /// The trail the new backend keeps of an older one that was ended.
    fn assert_trail(&self, successor: &Descriptor, signal: &str, started_at_ms: &Value) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let ended = loop {
            let (_, record) = self.run_record(successor.process_id);
            if record.get("endedPrevious").is_some() || Instant::now() >= deadline {
                break record["endedPrevious"].clone();
            }
            thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(ended["signal"], signal, "{ended}");
        assert_eq!(&ended["startedAtMs"], started_at_ms);
        assert!(ended["signalledAtMs"].as_i64().unwrap() > 0);
        assert!(
            !ended
                .to_string()
                .contains(self.root().file_name().unwrap().to_str().unwrap()),
            "{ended}"
        );
        // Taken once.
        assert!(self.backend_files(".ended.json").is_empty());
    }
}

#[track_caller]
fn assert_waits_for_an_older_backend(output: &Output) {
    assert!(waits_for_an_older_backend(output), "{output:?}");
}

/// Whether the process is gone, or finished exiting and only waits to be
/// reaped: it can no longer run, and the kernel closed its files.
fn exited(process_id: i32) -> bool {
    let gone = unsafe { libc::kill(process_id, 0) } != 0;
    gone || hmux_client::local_process_exit_finished(u32::try_from(process_id).unwrap())
        .unwrap_or(false)
}

fn failed_checks(previous: &Value) -> Vec<&str> {
    previous["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|check| check["ok"] == false)
        .map(|check| check["check"].as_str().unwrap())
        .collect()
}

// The removal of this computer's backend tells it to stop, and it hung: nothing
// takes its place, so only its own record leads here.
#[test]
fn a_hung_backend_that_a_removal_told_to_stop_can_be_ended() {
    let _fixture = process_fixture_lock();
    let home = Home::new("dure-hung-removal-");
    let owner = home.boot();
    let mut paused = PausedBackend::pause(owner.process_id);
    let record = home.root().join("backend/removal.json");
    let descriptor = fs::metadata(home.root().join("backend/control-plane.json")).unwrap();
    let file = format!("{}:{}", descriptor.ino(), descriptor.ctime());
    let told = |generation: &str, descriptor: &str| {
        let removal = json!({
            "schemaVersion": 1,
            "generation": generation,
            "descriptor": descriptor,
            "stopped": false
        });
        fs::write(&record, removal.to_string()).unwrap();
        fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
    };
    assert_eq!(home.previous()["state"], "none");
    // The record of an earlier backend's removal says nothing of this one.
    told(&format!("local-v1-{}", "0".repeat(32)), &file);
    assert_eq!(home.previous()["state"], "none");
    // Nor that of an earlier process at the same generation.
    told(&owner.generation, "1:1");
    assert_eq!(home.previous()["state"], "none");

    told(&owner.generation, &file);
    let shown = home.previous();
    assert_eq!(shown["state"], "hung", "{shown}");
    assert_eq!(shown["processId"], owner.process_id);
    let (status, refused) = home.end_previous("linux-proc-start-v2:0:1");
    assert_eq!((status, &refused["reason"]), (Some(1), &json!("changed")));
    assert!(paused.runs());

    let (status, ended) = home.end_previous(shown["process"].as_str().unwrap());
    assert_eq!(
        (status, &ended["outcome"]),
        (Some(0), &json!("ended")),
        "{ended}"
    );
    // Its lock is free a moment before the process is gone.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !exited(owner.process_id) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(exited(owner.process_id), "the hung backend still runs");
    paused.ended = true;
    assert_eq!(home.previous()["state"], "none");
}

// Before the switch: the owner hung, so nothing is switched, and the only way
// on is to end exactly the process that was shown, while it doesn't answer.
// The app's activation retries all the while.
#[test]
fn a_hung_owner_is_ended_by_the_process_shown_while_activations_keep_retrying() {
    let _fixture = process_fixture_lock();
    let home = Home::new("dure-hung-owner-");
    let root = home.root();
    let owner = home.boot();
    assert_eq!(home.previous()["state"], "none");
    let mut paused = home.pause_owner(&owner);
    // It hung inside a transition. The staged backend must start without
    // waiting for that, or it would keep the owner from ever being ended.
    let transition = home.hold_transition();

    assert_waits_for_an_older_backend(&home.activate());
    assert_eq!(read_descriptor(root).generation, owner.generation);

    let shown = home.previous();
    assert_eq!(shown["state"], "hung", "{shown}");
    assert_eq!(shown["processId"], owner.process_id);
    assert_eq!(shown["generation"], owner.generation.as_str());
    assert!(failed_checks(&shown).is_empty(), "{shown}");
    let process = shown["process"].as_str().unwrap();

    // Another process than the one shown is never ended.
    let (status, refused) = home.end_previous("linux-proc-start-v2:0:1");
    assert_eq!((status, &refused["reason"]), (Some(1), &json!("changed")));
    assert!(paused.runs());
    drop(transition);

    // Nor is one that answers again: the activation stops that one.
    paused.resume();
    let (status, refused) = home.end_previous_with_limit(process, None);
    assert_eq!((status, &refused["reason"]), (Some(1), &json!("answers")));
    assert!(refused.get("signal").is_none(), "{refused}");
    assert!(paused.runs());
    // Nor one that answers only while it is asked, as after the computer slept
    // while it was busy and the person pressed the button on waking.
    paused.pause_again();
    let (status, refused) = thread::scope(|scope| {
        // This checks that even a reply three seconds later prevents a signal.
        let end = scope.spawn(|| home.end_previous_with_limit(process, None));
        thread::sleep(Duration::from_secs(3));
        assert!(!end.is_finished(), "it was not asked for long");
        paused.resume();
        end.join().unwrap()
    });
    assert_eq!((status, &refused["reason"]), (Some(1), &json!("answers")));
    assert!(refused.get("signal").is_none(), "{refused}");
    assert!(paused.runs());
    let answering = home.previous_with_limit(None);
    assert_eq!(answering["state"], "answers");
    assert!(answering.get("process").is_none());
    // Nor one that still listens where this shell can't ask it.
    let hidden = owner.socket_path.with_extension("hidden");
    fs::rename(&owner.socket_path, &hidden).unwrap();
    let out_of_reach = home.previous();
    assert_eq!(out_of_reach["state"], "unreachable", "{out_of_reach}");
    assert!(out_of_reach.get("process").is_none());
    let (status, refused) = home.end_previous(process);
    assert_eq!(
        (status, &refused["reason"]),
        (Some(1), &json!("unreachable"))
    );
    assert!(paused.runs());
    fs::rename(&hidden, &owner.socket_path).unwrap();
    paused.pause_again();

    let done = AtomicBool::new(false);
    let (status, ended) = thread::scope(|scope| {
        // The app's activation, over and over.
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                home.activate();
            }
        });
        // One writer at a time: the new backend is never in place while the
        // old one's process can still run. Its generation lock can't tell
        // here, because the activation holds it itself across the switch.
        let watched = scope.spawn(|| {
            let mut switched = false;
            loop {
                // Once more after the end, or it could miss a switch that
                // only the loop below saw.
                let last = done.load(Ordering::SeqCst);
                let current = read_descriptor(root).generation;
                if current != owner.generation {
                    switched = true;
                    assert!(exited(owner.process_id), "the old backend still runs");
                }
                if last {
                    break switched;
                }
                thread::sleep(Duration::from_millis(1));
            }
        });
        // Asked for twice at the same moment, as by a second press or by the
        // app and a terminal: one acts, and the other says that it didn't.
        let end = || home.end_previous_with_limit(process, Some(2500));
        let second = scope.spawn(end);
        // Whoever looks meanwhile sees that one is under way.
        let looked = scope.spawn(|| {
            thread::sleep(Duration::from_secs(3));
            home.previous()
        });
        let first = end();
        let looked = looked.join().unwrap();
        assert_eq!(looked["beingEnded"], true, "{looked}");
        let second = second.join().unwrap();
        let (ended, refused) = if first.0 == Some(0) {
            (first, second)
        } else {
            (second, first)
        };
        assert_eq!(
            (refused.0, &refused.1["reason"], refused.1.get("signal")),
            (Some(1), &json!("ending"), None),
            "{refused:?}"
        );
        // A retry under way may still fail; the next one finishes the switch.
        let deadline = Instant::now() + 2 * APP_ACTIVATION_LIMIT;
        while read_descriptor(root).generation == owner.generation && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
        done.store(true, Ordering::SeqCst);
        assert!(watched.join().unwrap(), "no retry finished the switch");
        ended
    });
    paused.ended = true;
    assert_eq!(status, Some(0), "{ended}");
    assert_eq!(ended["outcome"], "ended");
    // A paused process can't act on SIGTERM.
    assert_eq!(ended["signal"], "SIGKILL");

    let activated = home.activate();
    assert!(activated.status.success(), "{activated:?}");
    let successor = read_descriptor(root);
    assert_ne!(successor.generation, owner.generation);
    assert_eq!(
        locked_service_generations(root),
        vec![successor.generation.clone()]
    );
    assert!(!home.intent(&owner.generation).exists());
    assert!(home.backend_files(".replaced.json").is_empty());
    home.assert_trail(&successor, "SIGKILL", &shown["startedAtMs"]);
    assert_eq!(home.previous()["state"], "none");
    stop_owned_service(root, &successor);
    assert_service_locks_stably_released(root);
}

// After the switch: the source answered until its successor was in its place,
// then hung. The switch overwrote its descriptor, so the saved copy is what
// identifies its process. This one hung inside a descriptor transition, whose
// lock the test holds for it: nothing that starts or switches meanwhile may
// wait for that lock and keep the source from being ended.
#[test]
fn a_source_that_hangs_after_the_switch_is_ended_from_its_saved_descriptor() {
    let _fixture = process_fixture_lock();
    let home = Home::new("dure-hung-source-after-");
    let root = home.root();
    let source = home.boot();
    shorten_takeover_wait(root);

    let (refused, mut paused) = thread::scope(|scope| {
        let activation = scope.spawn(|| home.activate());
        while read_descriptor(root).generation == source.generation {
            assert!(!activation.is_finished(), "nothing was switched");
            thread::sleep(Duration::from_millis(1));
        }
        let paused = PausedBackend::pause(source.process_id);
        (activation.join().unwrap(), paused)
    });
    assert_waits_for_an_older_backend(&refused);
    let successor = read_descriptor(root);
    assert_ne!(successor.generation, source.generation);
    assert!(home.intent(&source.generation).exists());
    assert_eq!(
        home.backend_files(".replaced.json"),
        [format!("control-plane.{}.replaced.json", source.generation)]
    );
    let transition = home.hold_transition();
    assert_waits_for_an_older_backend(&home.activate());

    let shown = home.previous();
    assert_eq!(shown["state"], "hung", "{shown}");
    assert_eq!(shown["processId"], source.process_id);
    // An older CLI drops the intent because the source is silent. It holds its
    // lock, so it is still there to be ended.
    fs::remove_file(home.intent(&source.generation)).unwrap();
    assert_eq!(home.previous()["process"], shown["process"]);
    assert_waits_for_an_older_backend(&home.activate());
    // The successor writes it again when it next asks the source to stop: after
    // its longest pause and an answer's time at the latest.
    until(Duration::from_secs(80), "the intent, written again", || {
        home.intent(&source.generation).exists().then_some(())
    });
    // It comes back once it was told to stop, and SIGTERM ends it.
    let trail = root.join(format!("backend/service.{}.ended.json", source.generation));
    let (status, ended) = thread::scope(|scope| {
        let end = scope
            .spawn(|| home.end_previous_with_limit(shown["process"].as_str().unwrap(), Some(2500)));
        while !trail.exists() {
            assert!(!end.is_finished(), "it was never told to stop");
            thread::sleep(Duration::from_millis(5));
        }
        // The trail is written right before the signal.
        thread::sleep(Duration::from_millis(500));
        paused.resume();
        end.join().unwrap()
    });
    paused.ended = true;
    assert_eq!(status, Some(0), "{ended}");
    assert_eq!(ended["signal"], "SIGTERM");
    drop(transition);

    let activated = home.activate();
    assert!(activated.status.success(), "{activated:?}");
    assert_eq!(read_descriptor(root).generation, successor.generation);
    assert!(!home.intent(&source.generation).exists());
    assert!(home.backend_files(".replaced.json").is_empty());
    home.assert_trail(&successor, "SIGTERM", &shown["startedAtMs"]);
    stop_owned_service(root, &successor);
    assert_service_locks_stably_released(root);
}

/// A process in the place of `owner`, which is ended: it holds that
/// generation's lock for `seconds` and listens nowhere, as a backend does that
/// closed its socket to stop. Every record of `owner` is made to name it.
fn in_place_of(home: &Home, owner: &Descriptor, seconds: &str) -> Child {
    let root = home.root();
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.join(format!("backend/service.{}.lock", owner.generation)))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        assert!(Instant::now() < deadline, "the lock was never let go");
        thread::sleep(Duration::from_millis(10));
    }
    // The child has the same open file, so it holds the lock once this copy
    // is gone.
    let child = Command::new("/bin/sleep")
        .arg(seconds)
        .stdin(Stdio::from(lock))
        .spawn()
        .unwrap();
    let program = fs::metadata("/bin/sleep").unwrap();
    let process_id = json!(child.id());
    let descriptor_path = root.join("backend/control-plane.json");
    let mut descriptor: Value =
        serde_json::from_slice(&fs::read(&descriptor_path).unwrap()).unwrap();
    let was = i32::try_from(descriptor["processId"].as_i64().unwrap()).unwrap();
    descriptor["processId"] = process_id.clone();
    descriptor["controlPlaneIdentity"]["executableDevice"] = json!(program.dev().to_string());
    descriptor["controlPlaneIdentity"]["executableInode"] = json!(program.ino().to_string());
    fs::write(&descriptor_path, descriptor.to_string()).unwrap();
    let (record_path, mut record) = home.run_record(was);
    record["processId"] = process_id;
    record.as_object_mut().unwrap().remove("startMarker");
    record["startedAtMs"] = json!(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
            + 1_000
    );
    fs::write(record_path, record.to_string()).unwrap();
    child
}

// A backend that stops closes its socket first, and takes up to 3 s to let go
// of its lock. It is never offered meanwhile, nor told to stop again. One that
// hangs there holds its lock and listens nowhere: it counts as hung.
#[test]
fn a_source_that_listens_no_more_is_ended_only_once_it_hung() {
    let _fixture = process_fixture_lock();
    let home = Home::new("dure-hung-closed-");
    let root = home.root();
    let owner = home.boot();
    let mut paused = home.pause_owner(&owner);
    assert_waits_for_an_older_backend(&home.activate());
    paused.kill();
    let _ = fs::remove_file(&owner.socket_path);

    let mut stopping = in_place_of(&home, &owner, "3");
    // Both normal exits need the real grace period to prove three seconds is safe.
    let shown = home.previous_with_limit(None);
    assert_eq!(shown["state"], "none", "{shown}");
    assert!(stopping.wait().unwrap().success(), "it was ended");

    // Nor when it was asked to be ended.
    let mut stopping = in_place_of(&home, &owner, "3");
    let held = hmux_client::HeldLocalProcess::hold(stopping.id()).unwrap();
    let (status, refused) = home.end_previous_with_limit(held.start_marker(), None);
    assert_eq!((status, &refused["reason"]), (Some(1), &json!("none")));
    assert!(refused.get("signal").is_none(), "{refused}");
    assert!(stopping.wait().unwrap().success(), "it was ended");

    let mut hung = in_place_of(&home, &owner, "300");
    let shown = home.previous();
    assert_eq!(shown["state"], "hung", "{shown}");
    assert_eq!(shown["processId"], hung.id());
    let (status, ended) = home.end_previous(shown["process"].as_str().unwrap());
    assert_eq!(status, Some(0), "{ended}");
    assert_eq!(ended["signal"], "SIGTERM");
    assert_eq!(hung.wait().unwrap().signal(), Some(libc::SIGTERM));

    let activated = home.activate();
    assert!(activated.status.success(), "{activated:?}");
    let successor = read_descriptor(root);
    assert_ne!(successor.generation, owner.generation);
    stop_owned_service(root, &successor);
    assert_service_locks_stably_released(root);
}

// Each recorded fact is made false, one at a time. The process is then not
// offered, not ended, and still there.
#[test]
fn a_process_is_not_ended_unless_every_check_holds() {
    let _fixture = process_fixture_lock();
    let home = Home::new("dure-hung-checks-");
    let root = home.root();
    let owner = home.boot();
    let paused = home.pause_owner(&owner);
    assert_waits_for_an_older_backend(&home.activate());
    let process = home.previous()["process"].as_str().unwrap().to_owned();
    let descriptor_path = root.join("backend/control-plane.json");
    let (record_path, _) = home.run_record(owner.process_id);

    // A second live backend of the same program and user, from another home.
    let decoy_home = Home::new("dure-hung-decoy-");
    let decoy = decoy_home.boot();
    let decoy_program: Value = serde_json::from_slice(
        &fs::read(decoy_home.root().join("backend/control-plane.json")).unwrap(),
    )
    .unwrap();
    let decoy_marker = decoy_home.run_record(decoy.process_id).1["startMarker"].clone();

    type Edit<'a> = Box<dyn Fn(&mut Value, &mut Value) + 'a>;
    let edits: Vec<(&str, Edit)> = vec![
        (
            "process",
            Box::new(|_, record| record["generation"] = json!("local-v1-other")),
        ),
        (
            "process",
            Box::new(|_, record| {
                record["exit"] = json!({ "cause": "shutdown", "recordedAtMs": 1, "uptimeMs": 1 })
            }),
        ),
        (
            "executable",
            Box::new(|descriptor, _| {
                descriptor["controlPlaneIdentity"]["executableInode"] = json!("1");
            }),
        ),
        (
            "start",
            Box::new(|_, record| record["startMarker"] = decoy_marker.clone()),
        ),
        // A backend from before the exact start identity: the process must
        // have started no later than it recorded.
        (
            "start",
            Box::new(|_, record| {
                record.as_object_mut().unwrap().remove("startMarker");
                record["startedAtMs"] = json!(1_000);
            }),
        ),
        // Everything says it is the decoy, except that the decoy doesn't
        // serve this generation.
        (
            "lock",
            Box::new(|descriptor, record| {
                descriptor["processId"] = json!(decoy.process_id);
                descriptor["controlPlaneIdentity"] = decoy_program["controlPlaneIdentity"].clone();
                record["processId"] = json!(decoy.process_id);
                record["startMarker"] = decoy_marker.clone();
            }),
        ),
    ];
    let originals = [&descriptor_path, &record_path].map(|path| fs::read(path).unwrap());
    for (check, edit) in &edits {
        let [mut descriptor, mut record] = originals
            .each_ref()
            .map(|source| serde_json::from_slice::<Value>(source).unwrap());
        edit(&mut descriptor, &mut record);
        fs::write(&descriptor_path, descriptor.to_string().as_bytes()).unwrap();
        fs::write(&record_path, record.to_string().as_bytes()).unwrap();

        let shown = home.previous();
        assert_eq!(shown["state"], "unverified", "{check}: {shown}");
        assert_eq!(failed_checks(&shown), [*check], "{shown}");
        assert!(shown.get("process").is_none());
        let (status, refused) = home.end_previous(&process);
        assert_eq!(
            (status, &refused["reason"]),
            (Some(1), &json!("unverified")),
            "{check}: {refused}"
        );
        assert!(paused.runs(), "{check}");
        assert!(backend_ping_available(&decoy), "{check}");
    }
    // A record from before this release, with its own start time, still holds.
    let mut record: Value = serde_json::from_slice(&originals[1]).unwrap();
    record.as_object_mut().unwrap().remove("startMarker");
    fs::write(&descriptor_path, &originals[0]).unwrap();
    fs::write(&record_path, record.to_string().as_bytes()).unwrap();
    assert_eq!(home.previous()["state"], "hung");
    // Its replacement waits for it without its lock file too, so it is shown.
    let lock = root.join(format!("backend/service.{}.lock", owner.generation));
    let aside = root.join("lock-aside");
    fs::rename(&lock, &aside).unwrap();
    let shown = home.previous();
    assert_eq!(shown["state"], "unverified", "{shown}");
    assert_eq!(failed_checks(&shown), ["lock"], "{shown}");
    let (_, refused) = home.end_previous(&process);
    assert_eq!(refused["reason"], "unverified", "{refused}");
    fs::rename(&aside, &lock).unwrap();

    stop_owned_service(decoy_home.root(), &decoy);
    stop_staged_backends(root);
}

/// Ends the staged backends a refused activation left, by the PIDs they
/// recorded in this test's own home.
fn stop_staged_backends(root: &Path) {
    for entry in fs::read_dir(root.join("backend")).unwrap() {
        let path = entry.unwrap().path();
        if path.to_str().unwrap().ends_with(".candidate.json") {
            let candidate: Descriptor = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            unsafe { libc::kill(candidate.process_id, libc::SIGTERM) };
        }
    }
}

// Ending a backend holds `backend.start.lock` alone. While it does, no backend
// starts and none is switched to.
#[test]
fn nothing_starts_or_is_activated_while_an_older_backend_is_being_ended() {
    let _fixture = process_fixture_lock();
    let home = Home::new("dure-hung-gate-");
    let root = home.root();
    let owner = home.boot();
    let gate = OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.join("backend/backend.start.lock"))
        .unwrap();
    assert_eq!(
        unsafe { libc::flock(gate.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let runs = || fs::read_dir(root.join("backend/hub-runs")).unwrap().count();
    let before = runs();

    shorten_cli_wait(
        root,
        "local-backend-service-wait.mjs",
        "const EXITED_SERVICE_READY_MS = 4_000;",
        500,
    );
    let refused = home.activate();
    assert!(!refused.status.success(), "{refused:?}");
    assert_eq!(read_descriptor(root).generation, owner.generation);
    assert!(home.backend_files(".candidate.json").is_empty());
    assert_eq!(runs(), before);
    assert_eq!(
        locked_service_generations(root),
        vec![owner.generation.clone()]
    );

    drop(gate);
    let activated = home.activate();
    assert!(activated.status.success(), "{activated:?}");
    wait_owned_service_exit(&owner);
    stop_owned_service(root, &read_descriptor(root));
    assert_service_locks_stably_released(root);
}
