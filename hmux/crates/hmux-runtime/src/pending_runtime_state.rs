//! Windows sends state over a synchronous channel. One queue position can
//! stand for many revisions until the writer takes the record for I/O.

pub(crate) struct PendingRuntimeState<T> {
    revision: Option<u64>,
    record: Option<(u64, T)>,
    after_identity: bool,
}

impl<T> Default for PendingRuntimeState<T> {
    fn default() -> Self {
        Self {
            revision: None,
            record: None,
            after_identity: false,
        }
    }
}

impl<T> PendingRuntimeState<T> {
    pub(crate) fn offer(&mut self, revision: u64, value: T) -> Option<u64> {
        // A publication that raced the attach can already be in its seed.
        if self.revision.is_some_and(|last| last >= revision) {
            return None;
        }
        self.revision = Some(revision);
        if !self.after_identity
            && let Some((_, record)) = &mut self.record
        {
            *record = value;
            return None;
        }
        // A newer state invalidates any position before the identity.
        // A writer taking that position skips it without consuming this one.
        self.after_identity = false;
        self.record = Some((revision, value));
        Some(revision)
    }

    pub(crate) fn identity_queued(&mut self) {
        self.after_identity = true;
    }

    pub(crate) fn take(&mut self, position: u64) -> Option<T> {
        self.record
            .take_if(|(queued, _)| *queued == position)
            .map(|(_, record)| record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_states_share_one_place_before_exit() {
        let mut pending = PendingRuntimeState::default();
        let (sender, receiver) = std::sync::mpsc::sync_channel(2);
        for revision in 1..=10_000 {
            if let Some(position) = pending.offer(revision, revision) {
                sender.try_send(Some(position)).unwrap();
            }
        }
        sender.try_send(None).expect("room for exit");
        let first = receiver.try_recv().unwrap().unwrap();
        assert_eq!(pending.take(first), Some(10_000));
        assert_eq!(receiver.try_recv(), Ok(None));
        assert_eq!(pending.take(first), None);
        assert_eq!(pending.offer(10_000, 10_000), None);
    }

    #[test]
    fn a_new_revision_moves_behind_the_conversation_identity() {
        let mut pending = PendingRuntimeState::default();
        let first = pending.offer(1, "old").unwrap();
        pending.identity_queued();
        assert_eq!(pending.offer(1, "already seeded"), None);
        let next = pending.offer(2, "new").expect("a new place after identity");
        assert_eq!(pending.offer(3, "latest"), None);
        assert_eq!(pending.take(first), None);
        assert_eq!(pending.take(next), Some("latest"));
    }

    #[test]
    fn identity_alone_does_not_erase_the_seed_or_its_revision() {
        let mut pending = PendingRuntimeState::default();
        let first = pending.offer(4, "seed").unwrap();
        pending.identity_queued();
        assert_eq!(pending.offer(3, "stale"), None);
        assert_eq!(pending.take(first), Some("seed"));
        assert_eq!(pending.offer(4, "already seeded"), None);
        assert!(pending.offer(5, "new").is_some());
    }
}
