//! Warns the leads of a host's live Runs, once per episode, when a volume
//! holding their projects runs short of space ([`crate::storage_pressure`]).
//!
//! Every few minutes the loop reads the free space of each volume holding a
//! registered project. It scans folders only before sending a warning. The
//! lead of each Run in those projects whose child Agent is still live (the
//! Agent or Session that started it, from the backend's one map of Run links)
//! receives one Message through the inbox child results use
//! ([`crate::agent_inbox`]). Workers are not told, and a lead whose Runs there
//! have all ended hears nothing. A lead that can't receive now, stopped or
//! mid-rehost, is tried again at each reading while the episode lasts. Open
//! episodes and the leads they reached are kept beside the backend
//! descriptor, and every Message has a stable ID, so a restarted control
//! plane warns nobody twice.
//!
//! The same loop keeps the store itself small ([`crate::store_upkeep`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use dure_git_checkout::auto_remove::{
    AUTO_REMOVE_MIN_AGE, auto_remove_repository_worktrees, read_prefs, record_history,
    repository_key,
};
use dure_git_checkout::{GitCheckoutVolume, git_repository_identity, list_checkouts};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::time::MissedTickBehavior;

use crate::agent_final_response::inspect_terminal;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::child_result_delivery::ChildParent;
use crate::project_catalog::ProjectProjection;
use crate::run_links::{ChildRuntime, LinkedParent, RunLink, child_ended, child_runtime};
use crate::storage_pressure::{
    PressureChange, PressureEpisode, Reading, ReclaimableBuildOutputHint, SAMPLE_INTERVAL,
    VolumePressure, warning_message_with_candidates,
};
use crate::store_upkeep::StoreUpkeep;
use crate::{BackendDispatchError, ControlPlaneError, ServiceState, now_ms, projects_catalog};

const RECORD_FILE: &str = "storage-warnings-v1.json";
/// The record is read back with this cap; it is written with a newline, so
/// its JSON stays below it.
const MAX_RECORD_BYTES: usize = 64 * 1024;

/// Reads the free space of the volume holding a path.
pub(crate) type VolumeReader = fn(&Path) -> Option<GitCheckoutVolume>;

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut interval = tokio::time::interval(SAMPLE_INTERVAL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut warnings = StorageWarnings::default();
    let mut upkeep = StoreUpkeep::default();
    let mut auto_remove = WorktreeAutoRemove::default();
    loop {
        interval.tick().await;
        if !state.is_mutation_authority() {
            continue;
        }
        // First, so the reading below counts the space it frees.
        upkeep.pass(&state).await;
        auto_remove.pass(&state).await;
        // A failed pass leaves every unsent warning to the next one.
        let _ = tick(&state, &mut warnings, dure_git_checkout::checkout_volume).await;
    }
}

/// How often the storage loop sweeps opted-in projects for finished worktrees
/// idle for at least 24 hours (#4806).
const AUTO_REMOVE_INTERVAL: Duration = Duration::from_secs(30 * 60);
const AUTO_REMOVE_SCAN_BUDGET: Duration = Duration::from_secs(15);
const AUTO_REMOVE_MAX_PER_PROJECT: usize = 16;

#[derive(Default)]
struct WorktreeAutoRemove {
    last_pass: Option<Instant>,
    cursors: BTreeMap<String, Option<String>>,
}

impl WorktreeAutoRemove {
    async fn pass(&mut self, state: &ServiceState) {
        if self
            .last_pass
            .is_some_and(|last| last.elapsed() < AUTO_REMOVE_INTERVAL)
        {
            return;
        }
        let Ok(now_ms) = now_ms() else {
            return;
        };
        let _ = auto_remove_tick(state, &mut self.cursors, SystemTime::now(), now_ms).await;
        self.last_pass = Some(Instant::now());
    }
}

/// Sweeps opted-in local projects for clean, merged finished worktrees idle
/// for at least 24 hours, resuming each project where the previous pass
/// stopped when its scan budget runs out. Off by default; fails closed when
/// preferences are missing or unreadable, and sends no per-worktree notice (#4806).
pub(crate) async fn auto_remove_tick(
    state: &ServiceState,
    cursors: &mut BTreeMap<String, Option<String>>,
    now: SystemTime,
    now_ms: i64,
) -> Result<u32, BackendDispatchError> {
    if !state.is_mutation_authority() {
        return Ok(0);
    }
    let Some(dure_home) = state.projects_catalog_path.parent().map(Path::to_path_buf) else {
        return Ok(0);
    };
    let prefs = read_prefs(&dure_home);
    let enabled_keys: BTreeSet<String> = prefs
        .into_iter()
        .filter_map(|(key, pref)| pref.enabled.then_some(key))
        .collect();
    if enabled_keys.is_empty() {
        cursors.clear();
        return Ok(0);
    }
    cursors.retain(|key, _| enabled_keys.contains(key));
    let Some(walk) = state.storage_inspection.turn().await else {
        return Ok(0);
    };
    let catalog = projects_catalog(state).await?;
    let protected: Vec<PathBuf> = catalog
        .projects()
        .map(|project| project.root().to_path_buf())
        .collect();
    let roots: Vec<PathBuf> = catalog
        .projects()
        .map(|project| project.root().to_path_buf())
        .collect();
    let mut pass_cursors = std::mem::take(cursors);
    let (results, updated_cursors) = tokio::task::spawn_blocking(move || {
        let _walk = walk;
        let deadline = Instant::now() + AUTO_REMOVE_SCAN_BUDGET;
        let mut seen = BTreeSet::new();
        let mut outcomes = Vec::new();
        for root in roots {
            if Instant::now() >= deadline {
                break;
            }
            let Some(key) = repository_key(&root) else {
                continue;
            };
            if !enabled_keys.contains(&key) || !seen.insert(key.clone()) {
                continue;
            }
            let cursor = pass_cursors.entry(key.clone()).or_insert(None);
            if let Ok(outcome) = auto_remove_repository_worktrees(
                &root,
                &protected,
                now,
                AUTO_REMOVE_MIN_AGE,
                AUTO_REMOVE_MAX_PER_PROJECT,
                cursor,
                || Instant::now() >= deadline,
            ) && outcome.removed_count > 0
            {
                outcomes.push((key, outcome));
            }
        }
        (outcomes, pass_cursors)
    })
    .await
    .map_err(|_| BackendDispatchError::from("worktree_auto_remove_failed"))?;
    *cursors = updated_cursors;

    let mut total_removed = 0_u32;
    if !results.is_empty() {
        state.credential_profiles.prune_worktree_trust().await;
        if let Some(root) = state.canonical_descriptor_path.parent() {
            let _ = crate::service_lifecycle::with_descriptor_transition(root, |_| {
                if !state.is_mutation_authority() {
                    return Err(ControlPlaneError::Invalid(
                        "worktree_auto_remove_authority_unavailable",
                    ));
                }
                for (key, outcome) in &results {
                    let _ = record_history(&dure_home, key, *outcome, now_ms);
                }
                Ok(())
            });
        }
        for (_, outcome) in results {
            total_removed = total_removed.saturating_add(outcome.removed_count);
        }
    }
    Ok(total_removed)
}

/// What this control plane knows between passes.
#[derive(Default)]
pub(crate) struct StorageWarnings {
    loaded: bool,
    volumes: BTreeMap<String, VolumeWarning>,
}

#[derive(Default)]
struct VolumeWarning {
    pressure: VolumePressure,
    /// The leads told, or found gone for good, in the open episode.
    settled: BTreeSet<String>,
}

#[cfg(test)]
impl StorageWarnings {
    pub(crate) fn episode(&self, volume_id: &str) -> Option<&PressureEpisode> {
        self.volumes.get(volume_id)?.pressure.episode()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u16,
    episodes: Vec<RecordedEpisode>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecordedEpisode {
    volume_id: String,
    episode: PressureEpisode,
    settled: Vec<String>,
}

pub(crate) async fn tick(
    state: &ServiceState,
    warnings: &mut StorageWarnings,
    read_volume: VolumeReader,
) -> Result<(), BackendDispatchError> {
    let now = Reading {
        at: Instant::now(),
        since_boot: crate::boot_clock::since_boot(),
        wall_ms: now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?,
    };
    if !warnings.loaded {
        // An unreadable record starts empty: at worst a lead hears twice.
        warnings.volumes = load(state, now).unwrap_or_default();
        warnings.loaded = true;
    }
    let catalog = projects_catalog(state).await?;
    let projects: Vec<_> = catalog
        .projects()
        .map(|project| (project.projection().clone(), project.root().to_path_buf()))
        .collect();
    let readings = tokio::task::spawn_blocking(move || by_volume(projects, read_volume))
        .await
        .map_err(|_| BackendDispatchError::from("storage_warning_reading_failed"))?;

    let present: BTreeSet<_> = readings
        .iter()
        .map(|(volume, _)| volume.id.clone())
        .collect();
    let before = warnings.volumes.len();
    warnings.volumes.retain(|id, _| present.contains(id));
    let mut changed = warnings.volumes.len() != before;
    let mut open = Vec::new();
    for (volume, projects) in readings {
        let warning = warnings.volumes.entry(volume.id.clone()).or_default();
        let episode_before = warning.pressure.episode().cloned();
        if warning.pressure.observe(now, &volume) != PressureChange::Unchanged {
            warning.settled.clear();
        }
        // The lowest point is kept too, so a restart resumes it.
        changed |= warning.pressure.episode() != episode_before.as_ref();
        if warning.pressure.episode().is_some() {
            open.push((volume, projects));
        }
    }
    if !open.is_empty() {
        state.run_links.refresh(state).await?;
    }
    for (volume, projects) in open {
        changed |= warn_leads(state, warnings, &volume, &projects, now.at).await;
    }
    if changed {
        save(state, &warnings.volumes)?;
    }
    Ok(())
}

/// The registered projects by the volume holding them, with one reading each.
fn by_volume(
    projects: Vec<(ProjectProjection, PathBuf)>,
    read_volume: VolumeReader,
) -> Vec<(GitCheckoutVolume, Vec<ProjectProjection>)> {
    let mut grouped: Vec<(GitCheckoutVolume, Vec<ProjectProjection>)> = Vec::new();
    for (project, root) in projects {
        let Some(volume) = read_volume(&root) else {
            continue;
        };
        match grouped.iter_mut().find(|(known, _)| known.id == volume.id) {
            Some((_, members)) => members.push(project),
            None => grouped.push((volume, vec![project])),
        }
    }
    grouped
}

/// Whether the Run's child still runs, by the shared definition
/// ([`child_ended`]). An end is kept for the runtime it was found on, so the
/// Host is not asked again until a resume or rehost gives the child a new
/// one; then it counts again. A Host that can't answer leaves it counted.
async fn child_runs(state: &ServiceState, run: &RunLink) -> bool {
    let Ok(runtime) = child_runtime(state, &run.agent_id).await else {
        return true;
    };
    let identity = runtime.identity();
    if run.ended_on.as_deref() == Some(identity.as_str()) {
        return false;
    }
    let terminal = match &runtime {
        ChildRuntime::Terminal(selection, authority) => {
            if state.host_absences.archives(authority) {
                None
            } else {
                match inspect_terminal(state, selection, authority).await {
                    Ok(inspection) => inspection,
                    Err(_) => return true,
                }
            }
        }
        _ => None,
    };
    let ended = child_ended(&runtime, terminal.as_ref(), &state.host_absences);
    state
        .run_links
        .record_end(&run.operation_id, ended.then_some(identity));
    !ended
}

/// The leads of the live Runs in `projects`, each once.
async fn live_leads(
    state: &ServiceState,
    projects: &[ProjectProjection],
) -> BTreeMap<String, ChildParent> {
    let project_ids: BTreeSet<&str> = projects.iter().map(|project| project.id.as_str()).collect();
    let mut leads = BTreeMap::new();
    for run in state.run_links.in_projects(&project_ids) {
        // A lead on a computer that uses this backend isn't warned here.
        let LinkedParent::Here(parent) = &run.parent else {
            continue;
        };
        let key = lead_key(parent);
        if !leads.contains_key(&key) && child_runs(state, &run).await {
            leads.insert(key, parent.clone());
        }
    }
    leads
}

const MAX_WARNING_SCAN: Duration = Duration::from_secs(5);
const MAX_WARNING_CANDIDATES: usize = 3;

/// Bounded scan for the largest reclaimable `CACHEDIR.TAG` build outputs on
/// this volume, called only when a lead is about to be warned (#2685).
async fn largest_reclaimable_build_outputs(
    state: &ServiceState,
    projects: &[ProjectProjection],
    volume_id: &str,
) -> Vec<ReclaimableBuildOutputHint> {
    let volume_id = volume_id.to_owned();
    let Ok(catalog) = projects_catalog(state).await else {
        return Vec::new();
    };
    let protected: Vec<PathBuf> = catalog
        .projects()
        .map(|project| project.root().to_path_buf())
        .collect();
    let targets: Vec<(String, PathBuf)> = projects
        .iter()
        .filter_map(|project| {
            let root = catalog.project(&project.id)?.root().to_path_buf();
            Some((project.id.clone(), root))
        })
        .collect();
    tokio::task::spawn_blocking(move || {
        let deadline = Instant::now() + MAX_WARNING_SCAN;
        let mut seen_repos = BTreeSet::new();
        let mut found = Vec::new();
        for (project_id, root) in targets {
            if Instant::now() >= deadline {
                break;
            }
            if let Ok(identity) = git_repository_identity(&root)
                && !seen_repos.insert(identity)
            {
                continue;
            }
            let Ok(listing) = list_checkouts(&root, &protected) else {
                continue;
            };
            let measured = listing.measure(|| Instant::now() >= deadline);
            for checkout in measured.checkouts {
                for candidate in checkout.reclaimable_build_outputs {
                    let path = Path::new(&candidate.checkout_path).join(&candidate.relative_path);
                    if !dure_git_checkout::checkout_volume(&path)
                        .is_some_and(|volume| volume.id == volume_id)
                    {
                        continue;
                    }
                    let path = path.to_string_lossy().into_owned();
                    found.push(ReclaimableBuildOutputHint {
                        project_id: project_id.clone(),
                        path,
                        size_bytes: candidate.size_bytes,
                    });
                }
            }
        }
        found.sort_by(|left, right| {
            right
                .size_bytes
                .cmp(&left.size_bytes)
                .then_with(|| left.path.cmp(&right.path))
        });
        found.truncate(MAX_WARNING_CANDIDATES);
        found
    })
    .await
    .unwrap_or_default()
}

/// Tells each lead of a live Run in `projects` once in the open episode.
/// Returns whether anyone new was settled.
async fn warn_leads(
    state: &ServiceState,
    warnings: &mut StorageWarnings,
    volume: &GitCheckoutVolume,
    projects: &[ProjectProjection],
    at: Instant,
) -> bool {
    let leads = live_leads(state, projects).await;
    let has_unsettled = warnings
        .volumes
        .get(&volume.id)
        .is_some_and(|warning| leads.keys().any(|key| !warning.settled.contains(key)));
    if !has_unsettled {
        return false;
    }
    let candidates = largest_reclaimable_build_outputs(state, projects, &volume.id).await;
    let Some(warning) = warnings.volumes.get_mut(&volume.id) else {
        return false;
    };
    let Some(episode) = warning.pressure.episode().cloned() else {
        return false;
    };
    let names: Vec<String> = projects
        .iter()
        .map(|project| project.display_name.clone())
        .collect();
    let (title, markdown) = warning_message_with_candidates(
        volume,
        warning.pressure.fast_fall_per_hour(at, volume),
        &names,
        &candidates,
    );
    let mut settled_any = false;
    for (key, lead) in leads {
        if warning.settled.contains(&key) {
            continue;
        }
        let ids = message_ids(&volume.id, &episode, &key);
        let settled = match AgentInbox::of(state, &lead).await {
            // A lead that is gone for good has nothing to hear.
            Ok(None) => true,
            Ok(Some(inbox)) => inbox
                .deliver(
                    state,
                    InboxMessage {
                        ids,
                        title: title.clone(),
                        markdown: markdown.clone(),
                        from: None,
                        hearing: Hearing::NextStep,
                        chat_notice: None,
                    },
                )
                .await
                .is_ok(),
            // Stopped, changing runtime or unreachable: the next reading
            // tries again while the episode lasts.
            Err(_) => false,
        };
        if settled {
            warning.settled.insert(key);
            settled_any = true;
        }
    }
    settled_any
}

/// The Agent alone names a lead, as in child results.
pub(crate) fn lead_key(lead: &ChildParent) -> String {
    match lead {
        ChildParent::Agent { agent_id, .. } => format!("agent:{}", agent_id.as_str()),
        ChildParent::Session(session) => {
            format!("session:{}:{}", session.workspace_id, session.session_id)
        }
    }
}

/// One Message per volume, episode and lead.
pub(crate) fn message_ids(
    volume_id: &str,
    episode: &PressureEpisode,
    lead_key: &str,
) -> InboxMessageIds {
    let mut hash = Sha256::new();
    for part in [volume_id, &episode.opened_at_ms.to_string(), lead_key] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    let digest: String = hash.finalize()[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    InboxMessageIds {
        interaction_id: format!("message.storage-warning.{digest}"),
        input_id: format!("storage-warning-{digest}"),
    }
}

fn record_path(state: &ServiceState) -> Option<PathBuf> {
    Some(state.canonical_descriptor_path.parent()?.join(RECORD_FILE))
}

fn load(state: &ServiceState, now: Reading) -> Option<BTreeMap<String, VolumeWarning>> {
    let source = crate::private_record::read_bounded(&record_path(state)?, MAX_RECORD_BYTES as u64)
        .ok()??;
    let record: Record = serde_json::from_slice(&source).ok()?;
    (record.schema_version == 1).then(|| {
        record
            .episodes
            .into_iter()
            .map(|recorded| {
                let warning = VolumeWarning {
                    pressure: VolumePressure::resumed(recorded.episode, now),
                    settled: recorded.settled.into_iter().collect(),
                };
                (recorded.volume_id, warning)
            })
            .collect()
    })
}

/// Only open episodes are kept. When the leads they reached would make the
/// record larger than it can be read back, the most recent are left out:
/// after a restart those leads could hear once more, which is better than a
/// record nobody can read.
fn bounded_record(volumes: &BTreeMap<String, VolumeWarning>) -> Option<Vec<u8>> {
    let mut record = Record {
        schema_version: 1,
        episodes: volumes
            .iter()
            .filter_map(|(volume_id, warning)| {
                Some(RecordedEpisode {
                    volume_id: volume_id.clone(),
                    episode: warning.pressure.episode()?.clone(),
                    settled: warning.settled.iter().cloned().collect(),
                })
            })
            .collect(),
    };
    loop {
        let source = serde_json::to_vec(&record).ok()?;
        if source.len() < MAX_RECORD_BYTES {
            return Some(source);
        }
        let fullest = record
            .episodes
            .iter_mut()
            .max_by_key(|episode| episode.settled.len())?;
        if fullest.settled.pop().is_none() {
            record.episodes.pop()?;
        }
    }
}

fn save(
    state: &ServiceState,
    volumes: &BTreeMap<String, VolumeWarning>,
) -> Result<(), BackendDispatchError> {
    let unavailable = || BackendDispatchError::from("storage_warning_record_unavailable");
    let path = record_path(state).ok_or_else(unavailable)?;
    let source = bounded_record(volumes).ok_or_else(unavailable)?;
    let record: serde_json::Value = serde_json::from_slice(&source).map_err(|_| unavailable())?;
    let root = path.parent().ok_or_else(unavailable)?;
    crate::service_lifecycle::with_descriptor_transition(root, |_| {
        if !state.is_mutation_authority() {
            return Err(ControlPlaneError::Invalid(
                "storage_warning_authority_unavailable",
            ));
        }
        crate::private_record::write(&path, &record)
    })
    .map_err(|_| unavailable())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn warning_with(settled: usize, key_length: usize) -> VolumeWarning {
        let now = Reading {
            at: Instant::now(),
            since_boot: Duration::from_secs(1),
            wall_ms: 1_000,
        };
        VolumeWarning {
            pressure: VolumePressure::resumed(
                PressureEpisode {
                    opened_at_ms: 1_000,
                    lowest_free_bytes: 1,
                },
                now,
            ),
            settled: (0..settled)
                .map(|index| format!("{index:0>width$}", width = key_length))
                .collect(),
        }
    }

    #[test]
    fn the_record_is_never_larger_than_it_can_be_read_back() {
        let volumes = BTreeMap::from([
            ("a".to_owned(), warning_with(2_000, 64)),
            ("b".to_owned(), warning_with(3, 16)),
            ("closed".to_owned(), VolumeWarning::default()),
        ]);
        let source = bounded_record(&volumes).unwrap();
        assert!(
            source.len() < MAX_RECORD_BYTES,
            "with its newline it still reads back"
        );
        let record: Record = serde_json::from_slice(&source).unwrap();
        let volume_ids: Vec<&str> = record
            .episodes
            .iter()
            .map(|episode| episode.volume_id.as_str())
            .collect();
        assert_eq!(volume_ids, ["a", "b"], "only open episodes are kept");
        assert_eq!(record.episodes[1].settled.len(), 3);
        assert!(record.episodes[0].settled.len() < 2_000);
    }
}
