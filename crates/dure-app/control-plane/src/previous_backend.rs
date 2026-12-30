//! The older backend a replacement still waits for, and ending it (#1995). The
//! same for one that the removal of this computer's backend told to stop
//! (#2245): nothing takes its place, and its files can't go while it runs.
//!
//! A replacement never takes over beside the backend it replaces, so one that
//! hung keeps the activation waiting. The replacement intent on disk names its
//! generation, and only that generation's process is ever looked at. It is
//! identified by what it recorded about itself and what the kernel says of it
//! now: its owner, the program it runs, when it started, and the generation
//! lock it has open. A check that fails, or that can't be read, means nothing
//! is offered and nothing is signalled. So does a socket it still listens on
//! and that can't be asked from here: only silence says that it hung. All of
//! them run again before each signal, and the signal goes to the process they
//! were read from, never to a PID, a name or a process group.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dure_backend_client::FileState;
use dure_backend_client::local_stream::connect_to_own;
use dure_private_files::Entry;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::held_process::{self, HeldLocalProcess, LocalFileIdentity, SIGKILL, SIGTERM};
use crate::{
    ControlPlaneError, PERSISTENT_IDLE_TIMEOUT, ServiceDescriptor, ensure_backend_root,
    generation_lock, hub_run_record, now_ms, private_record, read_descriptor, replacement,
    start_gate,
};
use start_gate::Closing;

/// After the socket closes, allow both phone hub waits (delivery and
/// cancellation), up to 3 s to detach Chat providers, and 2 s of margin
/// before showing a normally stopping backend as hung.
const SHOWN_ANSWER_TIMEOUT: Duration =
    Duration::from_secs(5).saturating_add(crate::phone_hub::PERSONAL_TASK_GRACE.saturating_mul(2));
/// And before it is ended. A backend whose connections are all taken is silent
/// too, until it drops the idle ones after `PERSISTENT_IDLE_TIMEOUT`; the
/// question waits in line until then.
const ANSWER_TIMEOUT: Duration = PERSISTENT_IDLE_TIMEOUT.saturating_add(Duration::from_secs(2));
/// Again before SIGKILL, for one that came back after SIGTERM.
const LAST_ANSWER_TIMEOUT: Duration = Duration::from_secs(2);
const TERMINATE_TIMEOUT: Duration = Duration::from_secs(5);
const KILL_TIMEOUT: Duration = Duration::from_secs(10);
/// A start under way when the end was asked for may still open the store. None
/// of its own waits are longer (`service_lifecycle::START_TIMEOUT`).
const GATE_TIMEOUT: Duration = Duration::from_secs(20);
/// From when a process can't be looked at any more until it let go of its lock.
const EXIT_TIMEOUT: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(40);
/// What ended an older backend, for the backend that took its place to keep
/// in its own run record. Names no path.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EndedBackendV1 {
    pub(crate) schema_version: u16,
    /// The Dure release it ran, when its installation still says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) release: Option<String>,
    pub(crate) started_at_ms: i64,
    pub(crate) signal: String,
    pub(crate) signalled_at_ms: i64,
}

fn ended_path(root: &Path, generation: &str) -> PathBuf {
    root.join(format!("service.{generation}.ended.json"))
}

/// Takes the record of how the older backend `generation` was ended, once.
pub(crate) fn take_ended(root: &Path, generation: &str) -> Option<EndedBackendV1> {
    let path = ended_path(root, generation);
    let source = private_record::read(&path).ok()??;
    let ended = serde_json::from_slice::<EndedBackendV1>(&source).ok();
    std::fs::remove_file(&path).ok()?;
    ended.filter(|ended| ended.schema_version == 1)
}

/// Drops what says that an earlier process of `generation` was ended.
pub(crate) fn forget_ended(root: &Path, generation: &str) {
    let _ = std::fs::remove_file(ended_path(root, generation));
}

#[derive(Clone, Debug)]
pub struct PreviousBackendOptions {
    pub home: PathBuf,
}

#[derive(Clone, Debug)]
pub struct EndPreviousBackendOptions {
    pub home: PathBuf,
    /// The process a person was shown, as `process` in [`PreviousBackendV1`].
    pub process: String,
}

/// Where an end stands, for the person who waits for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EndStage {
    /// It is asked once more whether it answers.
    Asking,
    /// It was told to stop.
    Ending,
}

/// One thing that has to match, as `recorded` by Dure and as `found` now.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckV1 {
    check: Check,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    recorded: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    found: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Check {
    Process,
    Owner,
    Executable,
    Start,
    Lock,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum PreviousState {
    /// No replacement waits for an older backend.
    None,
    /// It answers, so an activation stops it the usual way.
    Answers,
    /// It still listens, but not where this process can ask it.
    Unreachable,
    /// A check failed: Dure can't tell which process it is.
    Unverified,
    /// Every check held, and `process` names it for an end.
    Hung,
}

/// What `dure-control-plane previous-backend` prints.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviousBackendV1 {
    schema_version: u16,
    state: PreviousState,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    process_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    started_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    executable: Option<PathBuf>,
    checks: Vec<CheckV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    process: Option<String>,
    /// Whether a command ends it now, so another would be refused.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    being_ended: bool,
    /// Whether the new backend is in its place already: then that one asks it to
    /// stop, and takes over by itself.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    switched: bool,
}

/// What `dure-control-plane end-previous-backend` prints.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EndPreviousOutcomeV1 {
    Ended {
        #[serde(skip_serializing_if = "Option::is_none")]
        release: Option<String>,
        signal: &'static str,
        /// As in [`PreviousBackendV1`].
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        switched: bool,
    },
    /// Nothing was signalled, or not again after `signal`.
    Refused {
        reason: EndRefusal,
        #[serde(skip_serializing_if = "Option::is_none")]
        signal: Option<&'static str>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        switched: bool,
    },
    /// It was sent SIGKILL and still holds its generation lock.
    StillRunning,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EndRefusal {
    /// No replacement waits for an older backend.
    None,
    /// A backend is starting.
    Starting,
    /// Another command ends it already.
    Ending,
    /// It answers, so an activation stops it the usual way.
    Answers,
    /// It still listens, but not where this process can ask it.
    Unreachable,
    /// A check failed.
    Unverified,
    /// Another process than the one named.
    Changed,
}

/// What asking the older backend came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Answer {
    /// It did something with the question: it answered, or closed the
    /// connection. A process that hung does neither.
    Answers,
    /// It took the question and did nothing, or it listens no more, for all
    /// of the time it had.
    Silent,
    /// It could not be asked, which says nothing about it.
    Unreachable,
}

/// The older backend's generation and what it recorded about itself.
struct Previous {
    root: PathBuf,
    generation: String,
    /// None when a CLI from before this one switched away from it.
    descriptor: Option<ServiceDescriptor>,
    /// Whether the new backend is in its place already.
    switched: bool,
}

/// The generation a replacement, or a removal, waits for, and its descriptor
/// when that was kept.
pub(crate) fn waits_for(
    root: &Path,
) -> Result<Option<(String, Option<ServiceDescriptor>)>, ControlPlaneError> {
    let Some(current) = read_descriptor(&root.join("control-plane.json"))? else {
        return Ok(None);
    };
    // The switch is done, and the new backend waits for authority.
    if let Some(generation) = replacement::waits_for(root, &current) {
        let descriptor = replacement::kept_descriptor(root, &generation);
        return Ok(Some((generation, descriptor)));
    }
    // The switch, or a removal, waits for this one to stop.
    let stops = replacement::has_intent(root, &current.generation)
        || removal_waits(root, &current.generation);
    Ok(stops.then(|| (current.generation.clone(), Some(current))))
}

/// The process every check held for.
struct Verified {
    process: HeldLocalProcess,
    started_at_ms: i64,
}

impl Previous {
    /// The older backend a replacement or a removal waits for, while some
    /// process still serves its generation.
    fn find(root: &Path) -> Result<Option<Self>, ControlPlaneError> {
        let Some((generation, descriptor)) = waits_for(root)? else {
            return Ok(None);
        };
        let current = read_descriptor(&root.join("control-plane.json"))?;
        let previous = Self {
            root: root.to_path_buf(),
            switched: current.is_some_and(|current| current.generation != generation),
            generation,
            descriptor,
        };
        Ok((!previous.is_gone()).then_some(previous))
    }

    /// Asks it whether it is there, waiting up to `timeout`. Only `process`
    /// itself can tell a socket it closed, which nobody can ask, from one that
    /// is out of reach from here, as under another `/tmp`. One that closed it
    /// may be stopping the usual way, so it has the whole time to let go of its
    /// lock.
    async fn ask(&self, process: Option<&HeldLocalProcess>, timeout: Duration) -> Answer {
        let Some(descriptor) = self.descriptor.as_ref() else {
            return Answer::Unreachable;
        };
        let request = replacement::request_line(
            &descriptor.generation,
            "previous-backend",
            "backend.ping",
            &json!({ "schemaVersion": 1 }),
        );
        let listens = || process.map(|process| process.listens_at(&descriptor.socket_path));
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let (listening, full) = match connect_to_own(&descriptor.socket_path).await {
                Ok(mut stream) => {
                    let asked = async {
                        stream.write_all(request.as_bytes()).await?;
                        stream.read(&mut [0; 1]).await
                    };
                    match tokio::time::timeout_at(deadline, asked).await {
                        Err(_) => return Answer::Silent,
                        Ok(Ok(_)) => return Answer::Answers,
                        // Dropped unread: by a process that still listens, or
                        // because it closed the socket with everyone in line.
                        Ok(Err(_)) => match listens() {
                            Some(Ok(true)) => return Answer::Answers,
                            listening => (listening, false),
                        },
                    }
                }
                Err(error) => (listens(), line_is_full(&error)),
            };
            let silent = match listening {
                Some(Ok(false)) => true,
                // Its line of waiting connections is full.
                Some(Ok(true)) if full => true,
                Some(Ok(true)) => return Answer::Unreachable,
                // A process that is just ending can't be looked at either, so
                // this says nothing until the time is up.
                Some(Err(_)) | None => false,
            };
            if self.is_gone() {
                return Answer::Silent;
            }
            if tokio::time::Instant::now() >= deadline {
                return if silent {
                    Answer::Silent
                } else {
                    Answer::Unreachable
                };
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Runs every check, and returns the process they all held for.
    fn verify(&self) -> (Vec<CheckV1>, Option<Verified>) {
        let mut checks = Checks::default();
        let verified = self.verify_into(&mut checks);
        (checks.0, verified)
    }

    fn verify_into(&self, checks: &mut Checks) -> Option<Verified> {
        let descriptor = self.descriptor.as_ref();
        let process_id = descriptor.map(|descriptor| descriptor.process_id);
        let record = process_id.and_then(|process_id| {
            hub_run_record::running_record(&self.root, &self.generation, process_id)
        });
        let process = process_id
            .filter(|process_id| *process_id != std::process::id())
            .map(HeldLocalProcess::hold);
        let held = process.as_ref().and_then(|held| held.as_ref().ok());
        checks.add(
            Check::Process,
            record.is_some() && held.is_some(),
            process_id.map(|process_id| process_id.to_string()),
            match (&process, &record) {
                (Some(Err(error)), _) => Some(error.to_string()),
                (Some(Ok(_)), None) => Some("no run record names it".into()),
                _ => None,
            },
        );
        let (held, record, descriptor) = (held?, record?, descriptor?);

        let user = held_process::user();
        let owner = held.owner();
        checks.add(
            Check::Owner,
            owner
                .as_ref()
                .is_ok_and(|owner| owner.real_user == user && owner.effective_user == user),
            Some(user.to_string()),
            Some(found(&owner, |owner| owner.effective_user.to_string())),
        );

        let recorded_file = descriptor
            .control_plane_identity
            .as_ref()
            .and_then(crate::LocalExecutableIdentity::file_identity);
        let file = |file: &LocalFileIdentity| format!("{}:{}", file.device, file.inode);
        let executable = held.executable();
        checks.add(
            Check::Executable,
            recorded_file.is_some() && executable.as_ref().ok() == recorded_file.as_ref(),
            recorded_file.as_ref().map(file),
            Some(found(&executable, file)),
        );

        // A process that reused the PID started after the old one ended, so
        // after the old one wrote its record. From this release on the record
        // also has the kernel's own start identity, which is exact.
        let started = held.started_at_unix_ms();
        let same_start = match record.start_marker.as_deref() {
            Some(marker) => marker == held.start_marker(),
            None => started.as_ref().is_ok_and(|started| {
                i64::try_from(*started).is_ok_and(|started| started <= record.started_at_ms)
            }),
        };
        checks.add(
            Check::Start,
            same_start,
            Some(record.started_at_ms.to_string()),
            Some(found(&started, u64::to_string)),
        );

        let lock = generation_lock::file(&self.root, &self.generation);
        let open = lock.and_then(|lock| held.has_open(lock));
        checks.add(
            Check::Lock,
            lock_check(
                &open,
                generation_lock::released(&self.root, &self.generation),
            ),
            None,
            open.as_ref().err().map(io::Error::to_string),
        );

        // Last: while the held process still has its PID, every read above
        // was of it.
        let current = held.is_current().is_ok_and(|current| current);
        if !current || checks.0.iter().any(|check| !check.ok) {
            return None;
        }
        Some(Verified {
            started_at_ms: started
                .ok()
                .and_then(|started| i64::try_from(started).ok())?,
            process: process?.ok()?,
        })
    }

    /// The process to signal now: the one `token` names, with every check held
    /// before it was asked and after it stayed silent.
    async fn ready_to_end(&self, token: &str, timeout: Duration) -> Result<Verified, EndRefusal> {
        let checked = || match self.verify().1 {
            None => Err(EndRefusal::Unverified),
            Some(verified) if verified.process.start_marker() != token => Err(EndRefusal::Changed),
            Some(verified) => Ok(verified),
        };
        // First, so that a refusal that is certain doesn't wait for an answer.
        let verified = checked()?;
        match self.ask(Some(&verified.process), timeout).await {
            // The activation stops a backend that answers, never this.
            Answer::Answers => Err(EndRefusal::Answers),
            Answer::Unreachable => Err(EndRefusal::Unreachable),
            Answer::Silent => checked(),
        }
    }

    fn release(&self) -> Option<String> {
        self.descriptor.as_ref().and_then(release)
    }

    /// As the replacement decides it that waits for it.
    fn is_gone(&self) -> bool {
        !replacement::may_run(&self.root, &self.generation)
    }

    async fn gone_within(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while !self.is_gone() {
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(POLL).await;
        }
        true
    }
}

#[derive(Default)]
struct Checks(Vec<CheckV1>);

impl Checks {
    fn add(&mut self, check: Check, ok: bool, recorded: Option<String>, found: Option<String>) {
        self.0.push(CheckV1 {
            check,
            ok,
            recorded,
            found,
        });
    }
}

fn found<T>(read: &io::Result<T>, show: impl FnOnce(&T) -> String) -> String {
    match read {
        Ok(value) => show(value),
        Err(error) => error.to_string(),
    }
}

/// Whether the process holds its generation's lock: it has the file open
/// itself, and the lock is held. This is the check a process that only got the
/// same PID can't pass, so one that can't be read decides it.
fn lock_check(open: &io::Result<bool>, released: bool) -> bool {
    open.as_ref().is_ok_and(|open| *open) && !released
}

/// How the kernel refuses a connection to a listening socket whose line of
/// waiting connections is full.
fn line_is_full(error: &io::Error) -> bool {
    error.kind()
        == if cfg!(target_os = "linux") {
            io::ErrorKind::WouldBlock
        } else {
            io::ErrorKind::ConnectionRefused
        }
}

/// Whether the removal of this computer's backend told the process that runs
/// `generation` to stop, as cli/lib/backend-remove-here.mjs records it just
/// before it does. Each start writes the descriptor anew, also one at the same
/// generation, so the record names that file: an old one says nothing of a
/// process that started since.
fn removal_waits(root: &Path, generation: &str) -> bool {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Removal {
        schema_version: u16,
        generation: String,
        descriptor: String,
    }
    let Ok(descriptor) = Entry::at(&root.join("control-plane.json")) else {
        return false;
    };
    let descriptor = FileState::of(&descriptor);
    private_record::read(&root.join("removal.json"))
        .ok()
        .flatten()
        .and_then(|source| serde_json::from_slice::<Removal>(&source).ok())
        .is_some_and(|removal| {
            removal.schema_version == 1
                && removal.generation == generation
                && removal.descriptor
                    == format!("{}:{}", descriptor.inode, descriptor.changed_seconds)
        })
}

/// The Dure release of the backend at `descriptor`, when it runs one.
pub(crate) fn release(descriptor: &ServiceDescriptor) -> Option<String> {
    installed_release(&descriptor.control_plane_identity.as_ref()?.executable_path)
}

/// The release of the installed version whose `bin/` holds `executable`, as the
/// CLI's `installedRelease` reads it: a development channel's build has main's
/// version, which is no release.
fn installed_release(executable: &Path) -> Option<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Installed {
        package_version: String,
        bundle: Bundle,
    }
    #[derive(Deserialize)]
    struct Bundle {
        app: App,
    }
    #[derive(Deserialize)]
    struct App {
        channel: String,
    }
    const MAX_BYTES: u64 = 64 * 1024;
    let path = executable.parent()?.parent()?.join("install.json");
    if std::fs::metadata(&path).ok()?.len() > MAX_BYTES {
        return None;
    }
    let installed: Installed = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let version = installed.package_version;
    (installed.bundle.app.channel == "stable"
        && version.len() <= 32
        && version.split('.').count() == 3
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())))
    .then_some(version)
}

/// The older backend a replacement waits for, with every check made now.
/// Changes nothing.
pub async fn previous_backend(
    options: PreviousBackendOptions,
) -> Result<PreviousBackendV1, ControlPlaneError> {
    let none = PreviousBackendV1 {
        schema_version: 1,
        state: PreviousState::None,
        generation: None,
        release: None,
        process_id: None,
        started_at_ms: None,
        executable: None,
        checks: Vec::new(),
        process: None,
        being_ended: false,
        switched: false,
    };
    let backend_root = ensure_backend_root(&options.home)?;
    let root = backend_root.durable();
    let Some(previous) = Previous::find(root)? else {
        return Ok(none);
    };
    let (checks, verified) = previous.verify();
    let process = verified.as_ref().map(|verified| &verified.process);
    let answer = previous
        .ask(process, replacement::wait_limit(SHOWN_ANSWER_TIMEOUT))
        .await;
    // It was stopping, and is gone now.
    if previous.is_gone() {
        return Ok(none);
    }
    let state = match answer {
        Answer::Answers => PreviousState::Answers,
        _ if verified.is_none() => PreviousState::Unverified,
        Answer::Unreachable => PreviousState::Unreachable,
        Answer::Silent => PreviousState::Hung,
    };
    let descriptor = previous.descriptor.as_ref();
    Ok(PreviousBackendV1 {
        schema_version: 1,
        state,
        release: previous.release(),
        process_id: descriptor.map(|descriptor| descriptor.process_id),
        started_at_ms: verified.as_ref().map(|verified| verified.started_at_ms),
        executable: descriptor
            .and_then(|descriptor| descriptor.control_plane_identity.as_ref())
            .map(|identity| identity.executable_path.clone()),
        checks,
        process: (state == PreviousState::Hung)
            .then(|| verified.map(|verified| verified.process.start_marker().to_owned()))
            .flatten(),
        being_ended: start_gate::is_closed(root),
        switched: previous.switched,
        generation: Some(previous.generation),
    })
}

/// Ends the older backend a replacement waits for, when it is the process
/// `options.process` names and every check holds. It is told to stop with
/// SIGTERM, and ended with SIGKILL when that doesn't work. Its generation lock
/// is the proof that it ended. Nothing starts or is switched to meanwhile.
pub async fn end_previous_backend(
    options: EndPreviousBackendOptions,
    on_stage: impl Fn(EndStage),
) -> Result<EndPreviousOutcomeV1, ControlPlaneError> {
    let refused = |reason| {
        Ok(EndPreviousOutcomeV1::Refused {
            reason,
            signal: None,
            switched: false,
        })
    };
    let backend_root = ensure_backend_root(&options.home)?;
    let root = backend_root.durable();
    let _gate = match start_gate::close(root, GATE_TIMEOUT).await? {
        Closing::Closed(gate) => gate,
        Closing::Starting => return refused(EndRefusal::Starting),
        Closing::Ending => return refused(EndRefusal::Ending),
    };
    let Some(previous) = Previous::find(root)? else {
        return refused(EndRefusal::None);
    };
    let release = previous.release();
    let trail = ended_path(root, &previous.generation);
    // The last signal it got, and the record of it.
    let mut sent: Option<(&'static str, EndedBackendV1)> = None;
    let mut ended = false;
    on_stage(EndStage::Asking);
    for (signal, name, answer_timeout, wait) in [
        (
            SIGTERM,
            "SIGTERM",
            ANSWER_TIMEOUT,
            replacement::wait_limit(TERMINATE_TIMEOUT),
        ),
        (SIGKILL, "SIGKILL", LAST_ANSWER_TIMEOUT, KILL_TIMEOUT),
    ] {
        let verified = match previous
            .ready_to_end(&options.process, replacement::wait_limit(answer_timeout))
            .await
        {
            Ok(verified) => verified,
            Err(reason) => {
                // It may have ended while it was looked at, or be about to: a
                // process that is ending can't be looked at any more.
                ended = previous
                    .gone_within(replacement::wait_limit(EXIT_TIMEOUT))
                    .await;
                if ended {
                    break;
                }
                return Ok(EndPreviousOutcomeV1::Refused {
                    reason,
                    signal: sent.map(|(name, _)| name),
                    switched: previous.switched,
                });
            }
        };
        let record = EndedBackendV1 {
            schema_version: 1,
            release: release.clone(),
            started_at_ms: verified.started_at_ms,
            signal: name.into(),
            signalled_at_ms: now_ms()?,
        };
        // Written first: once the lock is free, the replacement may finish
        // before this process runs again.
        private_record::write(&trail, &record)?;
        let delivered = verified.process.signal(signal);
        if !matches!(delivered, Ok(true)) {
            // It never got this signal, so the trail must not say it did.
            match sent.as_ref() {
                Some((_, earlier)) => private_record::write(&trail, earlier)?,
                None => std::fs::remove_file(&trail)?,
            }
            // An error, or it had ended by itself.
            delivered?;
            ended = true;
            break;
        }
        if sent.replace((name, record)).is_none() {
            on_stage(EndStage::Ending);
        }
        ended = previous.gone_within(wait).await;
        if ended {
            break;
        }
    }
    match sent {
        // It ended by itself.
        None => refused(EndRefusal::None),
        Some((signal, _)) if ended => Ok(EndPreviousOutcomeV1::Ended {
            release,
            signal,
            switched: previous.switched,
        }),
        Some(_) => Ok(EndPreviousOutcomeV1::StillRunning),
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::fd::OwnedFd;
    #[cfg(unix)]
    use std::os::unix::net::UnixListener;
    #[cfg(unix)]
    use std::process::{Child, Command, Stdio};
    #[cfg(unix)]
    use std::sync::Arc;
    #[cfg(unix)]
    use std::sync::atomic::{AtomicBool, Ordering};

    const GENERATION: &str = "local-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    #[cfg(unix)]
    const A_MOMENT: Duration = Duration::from_millis(300);

    /// A process that does nothing but keep `input` open.
    #[cfg(unix)]
    fn idle_process(input: Stdio) -> (Child, HeldLocalProcess) {
        let child = Command::new("/bin/sleep")
            .arg("60")
            .stdin(input)
            .spawn()
            .unwrap();
        let held = HeldLocalProcess::hold(child.id()).unwrap();
        (child, held)
    }

    #[cfg(unix)]
    fn previous(root: &Path, socket_path: PathBuf) -> Previous {
        let descriptor = serde_json::from_value(json!({
            "schemaVersion": 5,
            "backendId": crate::BACKEND_ID,
            "generation": GENERATION,
            "socketPath": socket_path,
            "databasePath": root.join("application-state.sqlite3"),
            "processId": 1,
            "observedAtMs": 1
        }))
        .unwrap();
        Previous {
            switched: false,
            root: root.into(),
            generation: GENERATION.into(),
            descriptor: Some(descriptor),
        }
    }

    // Only a backend that took the question and did nothing, or that closed
    // its own socket, counts as hung. One that can't be asked does not.
    #[cfg(unix)]
    #[tokio::test]
    async fn only_a_backend_that_was_asked_or_listens_no_more_is_silent() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("cp.sock");
        let previous = previous(root.path(), path.clone());
        let _running = generation_lock::acquire(root.path(), GENERATION).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let answering = listener.try_clone().unwrap();
        let (mut listening, held) = idle_process(Stdio::from(OwnedFd::from(listener)));
        let (mut elsewhere, other) = idle_process(Stdio::null());

        // It accepts connections and does nothing with them.
        assert_eq!(previous.ask(Some(&held), A_MOMENT).await, Answer::Silent);
        // Anything it does with one is a sign of life, also closing it. The
        // first connection in line is the question above.
        let closing = std::thread::spawn(move || {
            drop(answering.accept().unwrap());
            drop(answering.accept().unwrap());
        });
        assert_eq!(
            previous.ask(Some(&held), Duration::from_secs(10)).await,
            Answer::Answers
        );
        closing.join().unwrap();

        // Nothing leads to its socket from here, but it still listens there.
        std::fs::rename(&path, root.path().join("moved")).unwrap();
        assert_eq!(
            previous.ask(Some(&held), A_MOMENT).await,
            Answer::Unreachable
        );
        // Nobody can say whether it does.
        assert_eq!(previous.ask(None, A_MOMENT).await, Answer::Unreachable);
        // This one closed its socket, so nobody can ever ask it.
        assert_eq!(previous.ask(Some(&other), A_MOMENT).await, Answer::Silent);

        for child in [&mut listening, &mut elsewhere] {
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }

    // One that stops closes its socket first. Asking it takes until it let go
    // of its lock, and only one that never does was silent for all that time.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_backend_that_closed_its_socket_has_the_whole_time_to_stop() {
        let root = tempfile::tempdir().unwrap();
        let previous = previous(root.path(), root.path().join("cp.sock"));
        let (mut closed, held) = idle_process(Stdio::null());
        let lock = generation_lock::acquire(root.path(), GENERATION).unwrap();
        assert_eq!(previous.ask(Some(&held), A_MOMENT).await, Answer::Silent);
        assert!(!generation_lock::released(root.path(), GENERATION));

        let let_go = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&let_go);
        let stopping = std::thread::spawn(move || {
            std::thread::sleep(A_MOMENT);
            stopped.store(true, Ordering::SeqCst);
            drop(lock);
        });
        assert_eq!(
            previous.ask(Some(&held), Duration::from_secs(60)).await,
            Answer::Silent
        );
        assert!(
            let_go.load(Ordering::SeqCst),
            "it was given up on while it stopped"
        );
        stopping.join().unwrap();
        closed.kill().unwrap();
        closed.wait().unwrap();
    }

    // While a process ends, the system says nothing of what it has open, and
    // its lock may not be free yet.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_backend_that_is_just_ending_is_never_out_of_reach() {
        let root = tempfile::tempdir().unwrap();
        let previous = previous(root.path(), root.path().join("cp.sock"));
        let (mut ending, held) = idle_process(Stdio::null());
        ending.kill().unwrap();
        ending.wait().unwrap();
        let lock = generation_lock::acquire(root.path(), GENERATION).unwrap();
        for process in [Some(&held), None] {
            // One that never lets go can't be told from one out of reach.
            assert_eq!(previous.ask(process, A_MOMENT).await, Answer::Unreachable);
        }

        let let_go = Arc::new(AtomicBool::new(false));
        let ended = Arc::clone(&let_go);
        let exiting = std::thread::spawn(move || {
            std::thread::sleep(A_MOMENT);
            ended.store(true, Ordering::SeqCst);
            drop(lock);
        });
        assert_eq!(
            previous.ask(Some(&held), Duration::from_secs(60)).await,
            Answer::Silent
        );
        assert!(let_go.load(Ordering::SeqCst));
        exiting.join().unwrap();
    }

    #[test]
    fn a_release_is_named_only_for_an_installed_stable_version() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let executable = bin.join("dure-control-plane");
        assert_eq!(installed_release(&executable), None);
        for (version, channel, release) in [
            ("0.2.140", "stable", Some("0.2.140")),
            ("0.2.140", "dev", None),
            ("0.2", "stable", None),
            ("../../etc", "stable", None),
        ] {
            let installed = json!({
                "packageVersion": version,
                "bundle": { "app": { "channel": channel } }
            });
            std::fs::write(root.path().join("install.json"), installed.to_string()).unwrap();
            assert_eq!(installed_release(&executable).as_deref(), release);
        }
    }

    // A check that can't be read is one that failed.
    #[test]
    fn a_lock_file_that_cannot_be_read_never_counts_as_open() {
        assert!(lock_check(&Ok(true), false));
        assert!(!lock_check(&Ok(false), false));
        assert!(!lock_check(&Ok(true), true));
        let unreadable = Err(io::Error::from(io::ErrorKind::PermissionDenied));
        assert!(!lock_check(&unreadable, false));
    }

    #[test]
    fn how_a_backend_was_ended_is_taken_once_and_dropped_when_it_serves_again() {
        let root = tempfile::tempdir().unwrap();
        let ended = EndedBackendV1 {
            schema_version: 1,
            release: None,
            started_at_ms: 1,
            signal: "SIGKILL".into(),
            signalled_at_ms: 2,
        };
        let path = ended_path(root.path(), GENERATION);
        private_record::write(&path, &ended).unwrap();
        assert_eq!(take_ended(root.path(), GENERATION), Some(ended.clone()));
        assert_eq!(take_ended(root.path(), GENERATION), None);
        private_record::write(&path, &ended).unwrap();
        forget_ended(root.path(), GENERATION);
        assert_eq!(take_ended(root.path(), GENERATION), None);
    }
}
