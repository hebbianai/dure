//! What the notice path keeps across restarts, each in an owner-only file: an
//! id is a SHA-256 in hex, with the time it is kept until. The grouped limit
//! notices (#3057) have one file, and the answers already alerted share the
//! other with the prompts Dure typed itself (#3242), so that neither fills
//! the other's.

use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dure_app::{
    WorkflowPromptDeliverer, WorkflowPromptDeliveryFutureV1, WorkflowPromptDeliveryRequestV1,
};
use dure_provider_profile::transcript::final_turn::{InputOrigin, input_origin};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, MutexGuard};

use crate::private_record;

const LIMITS: &str = "limit-notices.json";
const ANSWERS: &str = "answer-alerts.json";
const MAX_IDS: usize = 2048;
/// How long a prompt Dure typed is told from the person's: longer than a
/// turn that takes it runs.
const TYPED_FOR_MS: i64 = 24 * 60 * 60 * 1000;

type Ids = BTreeMap<String, i64>;

pub(crate) struct NoticeRecord {
    path: PathBuf,
    ids: Mutex<Option<Ids>>,
}

impl NoticeRecord {
    /// The answers alerted and the prompts Dure typed.
    pub(super) fn new(dure_home: &Path) -> Self {
        Self::at(dure_home.join(ANSWERS))
    }

    pub(super) fn limits(dure_home: &Path) -> Self {
        Self::at(dure_home.join(LIMITS))
    }

    fn at(path: PathBuf) -> Self {
        Self {
            path,
            ids: Mutex::new(None),
        }
    }

    /// The ids still kept at `now`, for one owner at a time.
    pub(super) async fn open(&self, now: i64) -> OpenRecord<'_> {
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

    /// Whether Dure typed `text` into the terminal `session` itself.
    pub(crate) async fn dure_typed(&self, session: &str, text: &str, now: i64) -> bool {
        self.open(now).await.contains_key(&typed_id(session, text))
    }
}

/// The marker's value is its time, not an expiry: it is never dropped.
fn began_id() -> String {
    opaque(&"answer-alerts-began")
}

/// Providers record a prompt with their own line ends and margins.
fn typed_id(session: &str, text: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    opaque(&("typed", session, words))
}

pub(super) fn opaque(key: &impl serde::Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(key).expect("notice identity"))
    )
}

pub(super) struct OpenRecord<'a> {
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
    pub(super) async fn save(mut self) -> bool {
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

/// Types Dure's prompts into terminals, and records those a transcript could
/// not tell from the person's own: a schedule's, an agent's, a recovery's.
/// A wake or a `dure send` says what it is in its text.
pub(crate) struct RecordedPrompts {
    deliverer: Arc<dyn WorkflowPromptDeliverer>,
    record: Arc<NoticeRecord>,
}

impl RecordedPrompts {
    pub(crate) fn new(
        deliverer: Arc<dyn WorkflowPromptDeliverer>,
        record: Arc<NoticeRecord>,
    ) -> Self {
        Self { deliverer, record }
    }
}

impl WorkflowPromptDeliverer for RecordedPrompts {
    fn deliver(&self, request: WorkflowPromptDeliveryRequestV1) -> WorkflowPromptDeliveryFutureV1 {
        if input_origin(&request.handoff) != InputOrigin::Unattributed {
            return self.deliverer.deliver(request);
        }
        let record = Arc::clone(&self.record);
        let deliverer = Arc::clone(&self.deliverer);
        Box::pin(async move {
            let now = super::alerts::now_ms() as i64;
            let id = typed_id(&request.session.session_id, &request.handoff);
            // Before it is typed: its turn may end before this returns.
            let mut open = record.open(now).await;
            let known = open.contains_key(&id);
            // Without room for it, its turn would read as the person's: then
            // no turn is news until this one is over.
            let kept = if known || open.len() < MAX_IDS {
                id.clone()
            } else {
                began_id()
            };
            open.insert(kept, now + TYPED_FOR_MS);
            open.save().await;
            let delivered = deliverer.deliver(request).await;
            if let Err(failure) = &delivered
                && !known
                && !failure.may_have_written
            {
                let mut open = record.open(now).await;
                open.remove(&id);
                open.save().await;
            }
            delivered
        })
    }
}

#[cfg(test)]
#[path = "notice_record_tests.rs"]
mod tests;
