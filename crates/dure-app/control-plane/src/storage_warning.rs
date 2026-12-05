//! Warns the leads of a host's Runs, once per episode, when a volume holding
//! their projects runs short of space ([`crate::storage_pressure`]).
//!
//! Every few minutes the loop reads the free space of each volume holding a
//! registered project; it measures no folder. While an episode is open, the
//! lead of each Run in those projects, the Agent or Session that started it,
//! receives one Message through the inbox child results use
//! ([`crate::agent_inbox`]). Workers are not told, and a lead that starts a
//! Run there during the episode is told once too. Open episodes and the leads
//! they reached are kept beside the backend descriptor, and every Message has
//! a stable ID, so a restarted control plane warns nobody twice.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dure_app::{AgentSpawnJournalStore, OperationIdV1};
use dure_git_checkout::GitCheckoutVolume;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::time::MissedTickBehavior;

use crate::agent_inbox::{AgentInbox, InboxMessageIds};
use crate::child_result_delivery::ChildParent;
use crate::project_catalog::ProjectProjection;
use crate::storage_pressure::{
    PressureChange, PressureEpisode, SAMPLE_INTERVAL, VolumePressure, warning_message,
};
use crate::{BackendDispatchError, ControlPlaneError, ServiceState, now_ms, projects_catalog};

const RECORD_FILE: &str = "storage-warnings-v1.json";
const MAX_RECORD_BYTES: u64 = 64 * 1024;
/// A lead that can't receive after this many tries in one episode is skipped.
const MAX_ATTEMPTS: u32 = 3;
const LISTING_PAGE: u32 = 256;
const MAX_LISTING_PAGES: usize = 16;

/// Reads the free space of the volume holding a path.
pub(crate) type VolumeReader = fn(&Path) -> Option<GitCheckoutVolume>;

pub(crate) async fn run_loop(state: Arc<ServiceState>) {
    let mut interval = tokio::time::interval(SAMPLE_INTERVAL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut warnings = StorageWarnings::default();
    loop {
        interval.tick().await;
        if !state.is_mutation_authority() {
            continue;
        }
        // A failed pass leaves every unsent warning to the next one.
        let _ = tick(&state, &mut warnings, dure_git_checkout::checkout_volume).await;
    }
}

/// What this control plane knows between passes.
#[derive(Default)]
pub(crate) struct StorageWarnings {
    loaded: bool,
    volumes: BTreeMap<String, VolumeWarning>,
    /// Each parent-linked Run's project and lead, read once per Run.
    runs: BTreeMap<OperationIdV1, Option<(String, ChildParent)>>,
}

#[cfg(test)]
impl StorageWarnings {
    pub(crate) fn episode(&self, volume_id: &str) -> Option<&PressureEpisode> {
        self.volumes.get(volume_id)?.pressure.episode()
    }
}

#[derive(Default)]
struct VolumeWarning {
    pressure: VolumePressure,
    /// The leads told, or found gone, in the open episode.
    settled: BTreeSet<String>,
    /// Failed tries per lead in the open episode.
    failures: BTreeMap<String, u32>,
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
    if !warnings.loaded {
        // An unreadable record starts empty: at worst a lead hears twice.
        warnings.volumes = load(state).unwrap_or_default();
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
    let now = now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;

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
        if warning.pressure.observe(now, &volume) != PressureChange::Unchanged {
            warning.settled.clear();
            warning.failures.clear();
            changed = true;
        }
        if warning.pressure.episode().is_some() {
            open.push((volume, projects));
        }
    }
    if !open.is_empty() {
        refresh_runs(state, &mut warnings.runs).await?;
    }
    for (volume, projects) in open {
        changed |= warn_leads(state, warnings, &volume, &projects, now).await;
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

/// Learns the project and lead of each parent-linked Run not yet read.
async fn refresh_runs(
    state: &ServiceState,
    runs: &mut BTreeMap<OperationIdV1, Option<(String, ChildParent)>>,
) -> Result<(), BackendDispatchError> {
    let unavailable = |_| BackendDispatchError::from("storage_warning_runs_unavailable");
    let mut after = None;
    for _ in 0..MAX_LISTING_PAGES {
        let page = state
            .store
            .parent_linked_agent_spawn_operations(after.as_ref(), LISTING_PAGE)
            .await
            .map_err(unavailable)?;
        for operation_id in &page {
            if runs.contains_key(operation_id) {
                continue;
            }
            let receipt = state
                .store
                .agent_spawn_receipt(operation_id)
                .await
                .map_err(unavailable)?;
            let lead = receipt.and_then(|receipt| {
                let request = &receipt.plan.request;
                Some((
                    request.project_id.as_str().to_owned(),
                    ChildParent::of(request)?,
                ))
            });
            runs.insert(operation_id.clone(), lead);
        }
        if page.len() < LISTING_PAGE as usize {
            break;
        }
        after = page.last().cloned();
    }
    Ok(())
}

/// Tells each lead of a Run in `projects` once in the open episode. Returns
/// whether anyone new was settled.
async fn warn_leads(
    state: &ServiceState,
    warnings: &mut StorageWarnings,
    volume: &GitCheckoutVolume,
    projects: &[ProjectProjection],
    now_ms: i64,
) -> bool {
    let project_ids: BTreeSet<&str> = projects.iter().map(|project| project.id.as_str()).collect();
    let mut leads = BTreeMap::new();
    for (project_id, lead) in warnings.runs.values().flatten() {
        if project_ids.contains(project_id.as_str()) {
            leads.entry(lead_key(lead)).or_insert_with(|| lead.clone());
        }
    }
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
    let (title, markdown) = warning_message(
        episode.trigger,
        volume,
        warning.pressure.fast_fall_per_hour(now_ms, volume),
        &names,
    );
    let mut settled_any = false;
    for (key, lead) in leads {
        if warning.settled.contains(&key) {
            continue;
        }
        let ids = message_ids(&volume.id, &episode, &key);
        let told = match AgentInbox::of(state, &lead).await {
            // A lead that is gone for good has nothing to hear.
            Ok(None) => true,
            Ok(Some(inbox)) => inbox
                .deliver(state, ids, title.clone(), markdown.clone())
                .await
                .is_ok(),
            Err(_) => false,
        };
        let failures = warning.failures.entry(key.clone()).or_default();
        if !told {
            *failures += 1;
        }
        if told || *failures >= MAX_ATTEMPTS {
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

fn load(state: &ServiceState) -> Option<BTreeMap<String, VolumeWarning>> {
    let source =
        crate::private_record::read_bounded(&record_path(state)?, MAX_RECORD_BYTES).ok()??;
    let record: Record = serde_json::from_slice(&source).ok()?;
    (record.schema_version == 1).then(|| {
        record
            .episodes
            .into_iter()
            .map(|recorded| {
                let warning = VolumeWarning {
                    pressure: VolumePressure::resumed(recorded.episode),
                    settled: recorded.settled.into_iter().collect(),
                    failures: BTreeMap::new(),
                };
                (recorded.volume_id, warning)
            })
            .collect()
    })
}

fn save(
    state: &ServiceState,
    volumes: &BTreeMap<String, VolumeWarning>,
) -> Result<(), BackendDispatchError> {
    let unavailable = || BackendDispatchError::from("storage_warning_record_unavailable");
    let path = record_path(state).ok_or_else(unavailable)?;
    let record = Record {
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
