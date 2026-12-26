//! One backend in place of another (#1995). A CLI switches to the new one, and
//! the new one finishes the rest by itself, also when no CLI runs any more: it
//! asks the one it replaced to stop, takes authority once that one is gone, and
//! removes what the switch kept. Its free generation lock is the only proof
//! that it is gone.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub(crate) mod handover;

use crate::{
    BACKEND_ID, BackendShutdownTarget, ControlPlaneError, PersistedReplacementIntent,
    PersistedReplacementSource, SERVICE_DESCRIPTOR_SCHEMA_VERSION, ServiceDescriptor, ServiceState,
    backend_runtime_root, candidate_descriptor_path, descriptor_hmux_identity, generation_lock,
    now_ms, previous_backend, private_record, read_descriptor, read_replacement_intent,
    service_lifecycle::with_descriptor_transition_within, valid_generation,
};

const POLL: Duration = Duration::from_millis(100);
/// Once the wait is `long`, and may last for days.
const SLOW_POLL: Duration = Duration::from_secs(1);
/// Between two requests to stop, the pause doubles from the first to the last.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// A backend only stops once its answer is out, so one that is slow needs time.
const STOP_ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a staged backend waits for the switch to it. The CLI that started it
/// switches within seconds, or finds it again on its next try.
const STAGED_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const TRANSITION_TIMEOUT: Duration = Duration::from_millis(200);
/// A replaced backend takes seconds to stop. Only a wait longer than this is
/// something a person has to know.
const USUAL_WAIT: Duration = Duration::from_secs(60);

/// Only the integration fixtures that deliberately stop a process shorten
/// its waits. They run a debug build of the executable; a release build has no
/// deadline override.
pub(crate) fn wait_limit(normal: Duration) -> Duration {
    #[cfg(debug_assertions)]
    if let Ok(ms) = std::env::var("DURE_TEST_REPLACEMENT_WAIT_MS") {
        return normal.min(Duration::from_millis(
            ms.parse().expect("fixture wait in ms"),
        ));
    }
    normal
}

/// An answer that carries the Hosts of the most agents (#2843) is within it.
const MAX_ANSWER_BYTES: u64 = 128 * 1024;

const KEPT: (&str, &str) = ("control-plane.", ".replaced.json");

/// Where the switch keeps what the backend it replaced recorded about itself.
pub(crate) fn kept_descriptor_path(root: &Path, generation: &str) -> PathBuf {
    root.join(format!("{}{generation}{}", KEPT.0, KEPT.1))
}

/// What the switch kept of the replaced backend `generation`.
pub(crate) fn kept_descriptor(root: &Path, generation: &str) -> Option<ServiceDescriptor> {
    read_descriptor(&kept_descriptor_path(root, generation))
        .ok()
        .flatten()
        .filter(|descriptor| descriptor.generation == generation)
}

fn intent_path(root: &Path, source: &str) -> PathBuf {
    root.join("replacement-intents")
        .join(format!("{source}.json"))
}

/// Whether the replacement of `source` has an intent, or one that can't be
/// looked for.
pub(crate) fn has_intent(root: &Path, source: &str) -> bool {
    !matches!(
        std::fs::symlink_metadata(intent_path(root, source)),
        Err(error) if error.kind() == io::ErrorKind::NotFound
    )
}

/// The backends whose replacement the one at `current` has to finish: the one
/// it replaced, and those that one still waited for when it was replaced too.
fn replaced(root: &Path, current: &ServiceDescriptor) -> io::Result<Vec<String>> {
    let Some(source) = current.activation_source_generation.clone() else {
        return Ok(Vec::new());
    };
    let mut others = named_by_files(root, KEPT)?;
    // A backend of 0.2.141 or older dropped the intent of one that only hung,
    // and it kept nothing of it. What is kept of that backend still names it.
    let earlier = std::iter::once(&source)
        .chain(&others)
        .filter_map(|generation| kept_descriptor(root, generation)?.activation_source_generation)
        .collect::<Vec<_>>();
    others.extend(earlier);
    // A switch by 0.2.147 or older kept nothing of the one it replaced. Of an
    // update of those that was cut short, only the intent is left.
    match named_by_files(&root.join("replacement-intents"), ("", ".json")) {
        Ok(intents) => others.extend(
            intents
                .into_iter()
                .filter(|generation| generation_lock::exists(root, generation)),
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    others.retain(|generation| *generation != source && *generation != current.generation);
    others.sort_unstable();
    others.dedup();
    others.insert(0, source);
    Ok(others)
}

/// The generations that files in `directory` are named for, between a prefix
/// and a suffix.
fn named_by_files(directory: &Path, (prefix, suffix): (&str, &str)) -> io::Result<Vec<String>> {
    let mut generations = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let name = entry?.file_name();
        let generation = name
            .to_str()
            .and_then(|name| name.strip_prefix(prefix)?.strip_suffix(suffix));
        if let Some(generation) = generation
            && valid_generation(generation)
        {
            generations.push(generation.to_owned());
        }
    }
    Ok(generations)
}

/// Whether the process of a replaced backend may still run. Only a backend from
/// before the generation locks has no lock file, and there the intent decides.
pub(crate) fn may_run(root: &Path, generation: &str) -> bool {
    match generation_lock::hold_stopped(root, generation) {
        Ok(Some(_)) => false,
        Ok(None) => has_intent(root, generation),
        Err(_) => true,
    }
}

/// The replaced backend that the one at `current` waits for. While it can't be
/// read which ones there are, that is the one it replaced.
pub(crate) fn waits_for(root: &Path, current: &ServiceDescriptor) -> Option<String> {
    match replaced(root, current) {
        Ok(replaced) => replaced
            .into_iter()
            .find(|generation| may_run(root, generation)),
        Err(_) => current.activation_source_generation.clone(),
    }
}

/// Removes what the switch kept of every backend the one at `current` replaced,
/// once they are gone, and names them.
pub(crate) fn forget(root: &Path, current: &ServiceDescriptor) -> Vec<String> {
    let replaced = replaced(root, current).unwrap_or_default();
    for generation in &replaced {
        // The intent goes last: an older CLI takes the rest as finished without.
        let _ = remove_file(&kept_descriptor_path(root, generation));
        let _ = remove_file(&intent_path(root, generation));
    }
    replaced
}

/// That a backend waits for the one it replaced.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WaitsForPreviousV1 {
    pub(crate) since_ms: i64,
    /// How long so far, by this computer's clock.
    pub(crate) waited_ms: u64,
    /// Whether that is so long that a person has to know.
    pub(crate) long: bool,
    /// The Dure release of the one it waits for, when that is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) release: Option<String>,
    /// The code with which that one refused to stop, when it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) refusal: Option<String>,
}

#[derive(Debug, Default)]
struct Progress {
    /// Asked until it is so, and not again: a generation that was replaced is
    /// never served again.
    finished: bool,
    waits_for: Option<String>,
    since: Option<(Instant, i64)>,
    refusal: Option<String>,
    ended_unused: Option<String>,
}

/// How far a backend is with the replacement that put it in its place.
#[derive(Debug, Default)]
pub(crate) struct Replacement {
    progress: Mutex<Progress>,
    /// The backend this one replaces, as it was proven while this one was
    /// staged: the only process it takes Hosts from (`handover`).
    replaced: OnceLock<handover::Proven>,
}

impl Replacement {
    /// How far a backend is, which proved at staging that the one it
    /// replaces is the process `replaced`, when it could.
    pub(crate) fn of(replaced: Option<handover::Proven>) -> Self {
        let replacement = Self::default();
        if let Some(process) = replaced {
            let _ = replacement.replaced.set(process);
        }
        replacement
    }

    fn progress(&self) -> std::sync::MutexGuard<'_, Progress> {
        // One at a time: looking holds a lock for a moment, which another look
        // would take for the process that served it.
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether every backend that the one at `current` replaced is gone.
    pub(crate) fn is_finished(&self, root: &Path, current: &ServiceDescriptor) -> bool {
        if current.activation_source_generation.is_none() {
            return true;
        }
        let mut progress = self.progress();
        if !progress.finished {
            progress.waits_for = waits_for(root, current);
            progress.finished = progress.waits_for.is_none();
            if !progress.finished && progress.since.is_none() {
                progress.since = Some((Instant::now(), now_ms().unwrap_or_default()));
            }
        }
        progress.finished
    }

    /// How long to leave between two looks at whether it is finished.
    pub(crate) fn poll(&self) -> Duration {
        let since = self.progress().since;
        match since.is_some_and(|(began, _)| began.elapsed() >= USUAL_WAIT) {
            true => SLOW_POLL,
            false => POLL,
        }
    }

    /// The wait of a backend that `is_finished` last said no of.
    pub(crate) fn wait(&self, root: &Path) -> Option<WaitsForPreviousV1> {
        let progress = self.progress();
        let (began, since_ms) = progress.since.filter(|_| !progress.finished)?;
        Some(WaitsForPreviousV1 {
            since_ms,
            waited_ms: u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX),
            long: began.elapsed() >= USUAL_WAIT,
            release: progress
                .waits_for
                .as_deref()
                .and_then(|generation| kept_descriptor(root, generation))
                .as_ref()
                .and_then(previous_backend::release),
            refusal: progress.refusal.clone(),
        })
    }
}

/// Why `state`'s backend ended before it ever took a change. The one that
/// overtook it may have asked it to stop before it saw that by itself.
pub(crate) fn ended_unused(state: &ServiceState) -> Option<String> {
    let source = state.descriptor.activation_source_generation.as_ref()?;
    let progress = state.replacement.progress();
    if progress.finished {
        return None;
    }
    progress.ended_unused.clone().or_else(|| {
        let current = read_descriptor(&state.canonical_descriptor_path);
        let current = current.ok().flatten()?.generation;
        (current != state.descriptor.generation && current != *source)
            .then(|| format!("{current} overtook it"))
    })
}

/// Finishes the replacement that put `state`'s backend in its place, once it is
/// there. A staged or still waiting backend that another one overtakes, and a
/// staged one that nothing switches to, end themselves: they never had authority.
pub(crate) async fn finish(state: Arc<ServiceState>) {
    let Some(source) = state.descriptor.activation_source_generation.as_deref() else {
        return;
    };
    let Some(root) = state.canonical_descriptor_path.parent() else {
        return;
    };
    let staged_until = Instant::now() + STAGED_TIMEOUT;
    let mut pause = FIRST_PAUSE;
    let mut next = Instant::now();
    while !state.is_mutation_authority() {
        if state.is_canonical_authority() {
            if Instant::now() >= next {
                let waits_for = state.replacement.progress().waits_for.clone();
                if let Some(generation) = waits_for {
                    // Hosts come only from the one it replaced itself.
                    let proven = state
                        .replacement
                        .replaced
                        .get()
                        .filter(|_| generation == source);
                    let (refusal, carried) = tokio::select! {
                        asked = ask_to_stop(&state.descriptor, root, &generation, proven) => asked,
                        () = state.wait_for_mutation_authority() => return,
                    };
                    if !carried.is_empty() {
                        state
                            .credential_aware_workflow_launcher
                            .take_carried_hosts(carried);
                    }
                    state.replacement.progress().refusal = refusal;
                }
                next = Instant::now() + pause;
                pause = (pause * 2).min(wait_limit(LONGEST_PAUSE));
            }
        } else if let Some(why) = ends_unused(
            root,
            source,
            &state.descriptor,
            Instant::now() >= staged_until,
        ) {
            state.replacement.progress().ended_unused = Some(why);
            state.shutdown.notify_one();
            return;
        }
        tokio::time::sleep(state.replacement.poll()).await;
    }
}

/// Why the backend `own`, staged to replace `source`, will never be in its
/// place: another one will be, an earlier process of it was, or it is too
/// `late`. From then on nothing can switch to it any more. None while it is
/// there.
pub(crate) fn ends_unused(
    root: &Path,
    source: &str,
    own: &ServiceDescriptor,
    late: bool,
) -> Option<String> {
    let why = || {
        let current = read_descriptor(&root.join("control-plane.json"));
        let current = current.ok().flatten()?;
        if current == *own {
            return None;
        }
        let (current, own) = (current.generation, own.generation.as_str());
        // This process holds the lock of its generation, so the one that was
        // switched to has ended (#3831).
        if current == own {
            return Some("an earlier process of it was switched to".into());
        }
        // A staged one gets there only while `source` is the current backend
        // and the intent to replace that one is for it.
        let next = if current == source {
            let intent = read_replacement_intent(root, source);
            intent.ok().map(|intent| intent.target.generation)
        } else {
            Some(current)
        };
        match next.filter(|next| next != own) {
            Some(other) => Some(format!("{other} overtook it")),
            None => late.then(|| {
                let minutes = STAGED_TIMEOUT.as_secs() / 60;
                format!("nothing switched to it within {minutes} min")
            }),
        }
    };
    why()?;
    // A switch to this very backend may be under way. It holds this lock from
    // when it reads the intent until the descriptor is in its place, and needs
    // the candidate for that.
    with_descriptor_transition_within(root, TRANSITION_TIMEOUT, |_| {
        let why = why();
        if why.is_some() {
            remove_file(&candidate_descriptor_path(root, &own.generation))?;
        }
        Ok(why)
    })
    .ok()
    .flatten()
}

fn remove_file(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Asks the replaced backend `generation` to stop, as a CLI did before. It never
/// sends a signal: ending one that hung is for a person to decide. The code with
/// which it refused, when it did, and the Hosts its agents run in, when
/// `proven` answered (`handover`).
pub(crate) async fn ask_to_stop(
    current: &ServiceDescriptor,
    root: &Path,
    generation: &str,
    proven: Option<&handover::Proven>,
) -> (
    Option<String>,
    Vec<crate::workflow_launch::started_hosts::Carried>,
) {
    let kept = kept_descriptor(root, generation);
    let (schema_version, socket_path) = match kept.as_ref() {
        Some(kept) => (kept.schema_version, kept.socket_path.clone()),
        None => {
            let schema_version = SERVICE_DESCRIPTOR_SCHEMA_VERSION;
            let Ok(runtime_root) = backend_runtime_root::from_durable(root) else {
                return (None, Vec::new());
            };
            let socket_path = runtime_root.control_plane_socket(schema_version, generation);
            let Ok(socket_path) = socket_path else {
                return (None, Vec::new());
            };
            (schema_version, socket_path)
        }
    };
    let body = if schema_version == 1 {
        json!({ "schemaVersion": 1 })
    } else {
        match intended_target(current, root, generation, kept.as_ref()) {
            Ok(target) => json!({ "schemaVersion": 2, "mode": "replace", "target": target }),
            Err(_) => return (Some("replacement_intent_unavailable".into()), Vec::new()),
        }
    };
    let line = request_line(generation, "finish-replacement", "backend.shutdown", &body);
    let asked = handover::exchange(&socket_path, &line, proven, MAX_ANSWER_BYTES);
    let refusal = match tokio::time::timeout(wait_limit(STOP_ANSWER_TIMEOUT), asked).await {
        Ok(Ok((answer, from_proven))) => {
            let carried = match from_proven {
                true => handover::hosts_in(&answer),
                false => Vec::new(),
            };
            return (refusal_code(&answer), carried);
        }
        // Without a lock file, a socket that nobody serves is all there is to
        // see of a backend that ended.
        Ok(Err(error))
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) && !generation_lock::exists(root, generation) =>
        {
            let _ = remove_file(&intent_path(root, generation));
            None
        }
        _ => None,
    };
    (refusal, Vec::new())
}

/// The code of an answer that isn't a yes.
fn refusal_code(answer: &[u8]) -> Option<String> {
    let answer: Value = serde_json::from_slice(answer).ok()?;
    let code = answer["error"]["code"].as_str()?;
    Some(code.chars().take(128).collect())
}

/// What the intent to replace `generation` names as its target. That backend
/// stops only for an intent on disk, so one that an older CLI dropped early, or
/// that can't be read, is written again from what was `kept` of it, with
/// `current` as the target.
fn intended_target(
    current: &ServiceDescriptor,
    root: &Path,
    generation: &str,
    kept: Option<&ServiceDescriptor>,
) -> Result<BackendShutdownTarget, ControlPlaneError> {
    if let Ok(intent) = read_replacement_intent(root, generation) {
        return Ok(intent.target);
    }
    let invalid = || ControlPlaneError::Invalid("the replacement intent is invalid");
    let kept = kept.ok_or_else(invalid)?;
    let target = BackendShutdownTarget {
        generation: current.generation.clone(),
        build_id: current.build_id.clone().ok_or_else(invalid)?,
        control_plane_identity: current.control_plane_identity.clone().ok_or_else(invalid)?,
        hmux_identity: descriptor_hmux_identity(current).ok_or_else(invalid)?,
    };
    let intent = PersistedReplacementIntent {
        schema_version: 1,
        kind: crate::REPLACEMENT_INTENT_KIND.into(),
        source: PersistedReplacementSource {
            generation: generation.to_owned(),
            build_id: kept.build_id.clone(),
            hmux_identity: descriptor_hmux_identity(kept),
        },
        target,
        created_at_ms: now_ms()?,
    };
    private_record::write(&intent_path(root, generation), &intent)?;
    Ok(intent.target)
}

/// One request to the backend `generation`, as a line of its protocol.
pub(crate) fn request_line(
    generation: &str,
    request_id: &str,
    operation: &str,
    body: &Value,
) -> String {
    let request = json!({
        "schemaVersion": 1,
        "apiVersion": "dure.backend-transport/v1",
        "kind": "dure.backend.request",
        "requestId": request_id,
        "operation": operation,
        "expected": {
            "backendId": BACKEND_ID,
            "generation": generation,
            "protocol": {
                "minimum": { "major": 1, "minor": 0 },
                "maximum": { "major": 1, "minor": 0 }
            },
            "requiredCapabilities": []
        },
        "body": body
    });
    format!("{request}\n")
}
