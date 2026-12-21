//! The phone push of an agent's kept message that a desktop was told of
//! waits a while (#2968): when the person reads that message on a desktop
//! meanwhile, no phone buzzes for it. Only a desktop's read lets it go: one
//! on a phone, or a desktop that never answers, leaves the push to go out
//! when the wait is over. Nothing of it is written down.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use dure_team::id::ResourceId;

/// How long such a push waits.
pub(super) const PHONE_WAIT: Duration = Duration::from_secs(10);
/// How long a desktop's read is remembered: past the wait of a push it may
/// let go, which can begin a while after the message was kept and read.
const READ_KEPT: Duration = Duration::from_secs(30);

/// The newest read of each conversation a desktop sent lately: the message
/// it read through, and when.
#[derive(Default)]
pub(super) struct DesktopReads(Mutex<BTreeMap<ResourceId, (u64, Instant)>>);

impl DesktopReads {
    fn reads(&self) -> MutexGuard<'_, BTreeMap<ResourceId, (u64, Instant)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A desktop read `conversation` through `seq`. A desktop reads forward,
    /// so its newest read stands for it.
    pub(super) fn read(&self, conversation: &ResourceId, seq: u64) {
        let now = Instant::now();
        let mut reads = self.reads();
        reads.retain(|_, (_, at)| now.duration_since(*at) < READ_KEPT);
        reads.insert(conversation.clone(), (seq, now));
    }

    fn has_read(&self, conversation: &ResourceId, seq: u64) -> bool {
        (self.reads().get(conversation))
            .is_some_and(|(through, at)| *through >= seq && at.elapsed() < READ_KEPT)
    }
}

/// Waits `wait`: whether message `seq` of `conversation` is still unread on
/// every desktop then.
pub(super) async fn unread_after(
    reads: Arc<DesktopReads>,
    conversation: ResourceId,
    seq: u64,
    wait: Duration,
) -> bool {
    tokio::time::sleep(wait).await;
    !reads.has_read(&conversation, seq)
}
