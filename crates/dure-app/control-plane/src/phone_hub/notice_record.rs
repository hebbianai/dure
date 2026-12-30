//! What the notice path keeps across restarts, each in an owner-only file: an
//! id is a SHA-256 in hex, with the time it is kept until. Each kind of
//! notice has its own file so one cannot crowd another out.

use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, MutexGuard};

use crate::private_record;

const LIMITS: &str = "limit-notices.json";
const ANSWERS: &str = "answer-alerts.json";
pub(crate) const MAX_IDS: usize = 2048;

type Ids = BTreeMap<String, i64>;

pub(crate) struct NoticeRecord {
    path: PathBuf,
    ids: Mutex<Option<Ids>>,
}

impl NoticeRecord {
    /// The answers already alerted, across restarts.
    pub(super) fn answers(dure_home: &Path) -> Self {
        Self::at(dure_home.join(ANSWERS))
    }

    /// The grouped limit notices sent, across restarts.
    pub(super) fn limits(dure_home: &Path) -> Self {
        Self::at(dure_home.join(LIMITS))
    }

    pub(crate) fn lead_limits(dure_home: &Path) -> Self {
        Self::at(dure_home.join("lead-limit-notices.json"))
    }

    fn at(path: PathBuf) -> Self {
        Self {
            path,
            ids: Mutex::new(None),
        }
    }

    /// The ids still kept at `now`, for one owner at a time.
    pub(crate) async fn open(&self, now: i64) -> OpenRecord<'_> {
        let mut ids = self.ids.lock().await;
        let held = ids.get_or_insert_with(|| load(&self.path));
        let before = held.clone();
        let began = began_id();
        held.retain(|id, until| *until > now || *id == began);
        OpenRecord {
            path: &self.path,
            ids,
            before,
        }
    }

    /// When this home's answers began to alert: the time of the first call.
    pub(super) async fn answers_since(&self, now: i64) -> i64 {
        let mut record = self.open(now).await;
        let since = *record.entry(began_id()).or_insert(now);
        record.save().await;
        since
    }
}

/// The marker's value is its time, not an expiry: it is never dropped.
fn began_id() -> String {
    opaque(&"answer-alerts-began")
}

/// A registration's aliases share a generation. An older selection can
/// name only its account ID, which is never itself a generation.
pub(crate) fn limit_login(
    login: &dure_app::AgentExecutionProfileV1,
) -> (&'static str, Option<&str>) {
    match login {
        dure_app::AgentExecutionProfileV1::CredentialReference {
            credential_generation: Some(generation),
            ..
        } => ("generation", Some(generation.as_str())),
        login => ("reference", login.reference_id()),
    }
}

pub(crate) fn opaque(key: &impl serde::Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(key).expect("notice identity"))
    )
}

pub(crate) struct OpenRecord<'a> {
    path: &'a Path,
    ids: MutexGuard<'a, Option<Ids>>,
    before: Ids,
}

impl Deref for OpenRecord<'_> {
    type Target = Ids;

    fn deref(&self) -> &Ids {
        self.ids.as_ref().expect("an open record is loaded")
    }
}

impl DerefMut for OpenRecord<'_> {
    fn deref_mut(&mut self) -> &mut Ids {
        self.ids.as_mut().expect("an open record is loaded")
    }
}

impl OpenRecord<'_> {
    /// Keep one more id across a restart: whether it is new and kept. A full
    /// record takes none, for it would drop another.
    pub(super) async fn keep(mut self, id: String, until: i64) -> bool {
        if self.len() >= MAX_IDS || self.contains_key(&id) {
            return false;
        }
        self.insert(id, until);
        self.save().await
    }

    /// Keep the ids across a restart: whether they are.
    pub(crate) async fn save(mut self) -> bool {
        let began = began_id();
        while self.len() > MAX_IDS {
            let oldest = self
                .iter()
                .filter(|(id, _)| **id != began)
                .min_by_key(|(_, until)| **until)
                .map(|(id, _)| id.clone())
                .expect("more than the marker is kept");
            self.remove(&oldest);
        }
        if self.deref() == &self.before {
            return true;
        }
        let (path, ids) = (self.path.to_owned(), (*self).clone());
        tokio::task::spawn_blocking(move || private_record::write(&path, &ids))
            .await
            .is_ok_and(|written| written.is_ok())
    }
}

fn load(path: &Path) -> Ids {
    private_record::read_bounded(path, (MAX_IDS * 100) as u64)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<Ids>(&bytes).ok())
        .filter(|ids| {
            ids.len() <= MAX_IDS
                && ids
                    .keys()
                    .all(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .unwrap_or_default()
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
#[path = "notice_record_tests.rs"]
mod tests;
