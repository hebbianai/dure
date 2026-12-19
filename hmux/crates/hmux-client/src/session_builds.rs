//! The installed Hmux builds this user's sessions still need, from one census
//! of Hmux's own session records. `hmux builds prune` keeps these builds, and
//! Dure keeps the releases that carry them.

use crate::{
    ClientError, LocalProcessGenerationStatus, LocalSessionCatalog, ProcessDescriptor,
    probe_local_process_generation,
};
use hmux_host::local_discovery::{DiscoveryManifest, SessionRecord};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

/// Why a session needs the build it names, in the order a person reads them.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionBuildUse {
    /// Its Host runs, whether the session is Starting, Ready or Exited.
    LiveHost,
    /// It is Ready and its Host is gone: its rehost runs that build's hooks.
    DurableReadyReceipt,
    /// Whether its Host runs cannot be told.
    ProcessLivenessIndeterminate,
}

/// Why the builds sessions need are unknown. Nothing may be removed then: what
/// could not be read may hold a newer build's session.
#[derive(Debug)]
pub enum SessionBuildsError {
    Catalog(ClientError),
    Unreadable { count: usize, first: PathBuf },
    UnsafeBuildId(String),
}

impl fmt::Display for SessionBuildsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Catalog(error) => error.fmt(formatter),
            Self::Unreadable { count, first } => write!(
                formatter,
                "{count} session record(s) cannot be read, so the builds they use are unknown (first: {})",
                first.display()
            ),
            Self::UnsafeBuildId(build_id) => {
                write!(
                    formatter,
                    "a session names a build id that is not safe: {build_id:?}"
                )
            }
        }
    }
}

impl std::error::Error for SessionBuildsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Catalog(error) => Some(error),
            Self::Unreadable { .. } | Self::UnsafeBuildId(_) => None,
        }
    }
}

/// The rule installed builds are named by.
pub fn safe_build_id(value: &str) -> bool {
    value.len() <= 128
        && value
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-'))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostProcess {
    Live,
    Absent,
    Unknown,
}

/// Each build a session needs, and why.
#[derive(Debug, Default)]
pub struct SessionBuilds(BTreeMap<String, BTreeSet<SessionBuildUse>>);

impl SessionBuilds {
    /// Read every session record of `catalog`'s roots, Starting sessions and
    /// misplaced records included.
    pub fn read(catalog: &LocalSessionCatalog) -> Result<Self, SessionBuildsError> {
        let mut builds = Self::default();
        let mut unreadable = 0_usize;
        let mut first = None;
        let mut refused = None;
        catalog
            .visit_session_records(|record| {
                let manifest = match &record {
                    SessionRecord::Session(session) => &session.manifest,
                    SessionRecord::Misplaced { manifest, .. } => manifest.as_ref(),
                    SessionRecord::Unreadable(path) => {
                        unreadable += 1;
                        first.get_or_insert_with(|| path.clone());
                        return;
                    }
                };
                if refused.is_some() {
                    return;
                }
                let common = manifest.common();
                let ready = matches!(manifest, DiscoveryManifest::Ready(_));
                let host = host_process(&ProcessDescriptor {
                    process_id: common.host_process.process_id,
                    start_marker: common.host_process.start_marker.clone(),
                });
                refused = builds
                    .observe(&common.host_build_version, ready, host)
                    .err();
            })
            .map_err(SessionBuildsError::Catalog)?;
        if let Some(error) = refused {
            return Err(error);
        }
        match first {
            Some(first) => Err(SessionBuildsError::Unreadable {
                count: unreadable,
                first,
            }),
            None => Ok(builds),
        }
    }

    /// Why sessions need `build_id`; nothing when none does.
    pub fn uses(&self, build_id: &str) -> impl Iterator<Item = SessionBuildUse> + '_ {
        self.0.get(build_id).into_iter().flatten().copied()
    }

    pub fn needs(&self, build_id: &str) -> bool {
        self.0.contains_key(build_id)
    }

    /// Every needed build, with why.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &BTreeSet<SessionBuildUse>)> {
        self.0
            .iter()
            .map(|(build_id, uses)| (build_id.as_str(), uses))
    }

    fn observe(
        &mut self,
        build_id: &str,
        ready: bool,
        host: HostProcess,
    ) -> Result<(), SessionBuildsError> {
        if !ready && host == HostProcess::Absent {
            return Ok(());
        }
        if !safe_build_id(build_id) {
            return Err(SessionBuildsError::UnsafeBuildId(build_id.to_owned()));
        }
        let uses = self.0.entry(build_id.to_owned()).or_default();
        if ready {
            uses.insert(SessionBuildUse::DurableReadyReceipt);
        }
        match host {
            HostProcess::Live => {
                uses.insert(SessionBuildUse::LiveHost);
            }
            HostProcess::Unknown => {
                uses.insert(SessionBuildUse::ProcessLivenessIndeterminate);
            }
            HostProcess::Absent => {}
        }
        Ok(())
    }
}

impl<Build: Into<String>> FromIterator<(Build, SessionBuildUse)> for SessionBuilds {
    fn from_iter<Uses: IntoIterator<Item = (Build, SessionBuildUse)>>(uses: Uses) -> Self {
        let mut builds = Self::default();
        for (build_id, reason) in uses {
            builds.0.entry(build_id.into()).or_default().insert(reason);
        }
        builds
    }
}

fn host_process(process: &ProcessDescriptor) -> HostProcess {
    match probe_local_process_generation(process) {
        Ok(LocalProcessGenerationStatus::Live) => HostProcess::Live,
        Ok(LocalProcessGenerationStatus::Absent) => HostProcess::Absent,
        Err(_) => HostProcess::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uses(builds: &SessionBuilds, build_id: &str) -> Vec<SessionBuildUse> {
        builds.uses(build_id).collect()
    }

    #[test]
    fn a_ready_session_needs_its_build_without_its_host_and_others_only_with_it() {
        let mut builds = SessionBuilds::default();
        builds
            .observe("ready-build", true, HostProcess::Absent)
            .unwrap();
        // A Starting or Exited session counts only while its Host runs.
        builds
            .observe("live-build", false, HostProcess::Live)
            .unwrap();
        builds
            .observe("exited-build", false, HostProcess::Absent)
            .unwrap();

        assert_eq!(
            uses(&builds, "ready-build"),
            [SessionBuildUse::DurableReadyReceipt]
        );
        assert_eq!(uses(&builds, "live-build"), [SessionBuildUse::LiveHost]);
        assert!(!builds.needs("exited-build"));
    }

    #[test]
    fn a_host_that_cannot_be_checked_needs_its_build_without_counting_as_live() {
        let mut builds = SessionBuilds::default();
        builds
            .observe("ready-build", true, HostProcess::Unknown)
            .unwrap();
        builds
            .observe("starting-build", false, HostProcess::Unknown)
            .unwrap();

        assert_eq!(
            uses(&builds, "ready-build"),
            [
                SessionBuildUse::DurableReadyReceipt,
                SessionBuildUse::ProcessLivenessIndeterminate
            ]
        );
        assert_eq!(
            uses(&builds, "starting-build"),
            [SessionBuildUse::ProcessLivenessIndeterminate]
        );
    }

    #[test]
    fn an_unsafe_build_id_is_refused_only_when_its_session_needs_it() {
        let mut builds = SessionBuilds::default();
        builds
            .observe("../unsafe", false, HostProcess::Absent)
            .unwrap();
        assert_eq!(builds.iter().count(), 0);

        let error = builds
            .observe("../unsafe", true, HostProcess::Absent)
            .unwrap_err();
        assert!(error.to_string().contains("not safe"), "{error}");
    }
}
