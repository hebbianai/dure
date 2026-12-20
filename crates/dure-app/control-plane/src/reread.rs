//! The one place that decides to read again when a read saw its subject
//! change while it looked (#2909).
//!
//! A read reports [`ReadFailure::Changed`] only from the exact spot where two
//! of its own looks disagreed, so nothing has run on what it read. One look
//! cannot tell a lasting disagreement from a change; the second read can, and
//! a lasting one costs that one read before the same refusal. A request that
//! has not run anything yet may read once more through [`once`] and go on
//! from that read in the same handler, under the locks it already holds,
//! inside the same permit and deadline. A second change ends with the read's
//! own refusal. Every other failure, and every caller past its first effect,
//! keeps a single read.

use std::future::Future;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadFailure {
    /// Two looks within this read disagreed: the subject changed while it was
    /// read, and nothing ran on it.
    Changed(&'static str),
    /// Every other failure. Reading again would see the same.
    Refused(&'static str),
}

impl ReadFailure {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Changed(code) | Self::Refused(code) => code,
        }
    }
}

impl From<ReadFailure> for String {
    fn from(failure: ReadFailure) -> Self {
        failure.code().to_string()
    }
}

/// Reads once and, only when that read saw its subject change, once more. The
/// caller continues from the second read and reapplies its own checks to it.
pub(crate) async fn once<T, Fut>(mut read: impl FnMut() -> Fut) -> Result<T, String>
where
    Fut: Future<Output = Result<T, ReadFailure>>,
{
    match read().await {
        Err(ReadFailure::Changed(_)) => read().await.map_err(String::from),
        first => first.map_err(String::from),
    }
}

/// Lets a test change a subject between the two looks of its next read and
/// count the reads that got that far. Other builds compile it away.
#[cfg(test)]
pub(crate) mod seam {
    use std::collections::{BTreeMap, VecDeque};
    use std::future::Future;
    use std::sync::Mutex;

    use futures_util::future::BoxFuture;

    type Change = Box<dyn FnOnce() -> BoxFuture<'static, ()> + Send>;

    #[derive(Default)]
    struct Subject {
        changes: VecDeque<Change>,
        reads: usize,
    }

    static SUBJECTS: Mutex<BTreeMap<String, Subject>> = Mutex::new(BTreeMap::new());

    /// Runs `change` inside the next read of `subject` that has not been
    /// given a change yet, between its two looks.
    pub(crate) fn change_during_next_read<F, Fut>(subject: &str, change: F)
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        SUBJECTS
            .lock()
            .unwrap()
            .entry(subject.to_string())
            .or_default()
            .changes
            .push_back(Box::new(move || Box::pin(change())));
    }

    pub(crate) fn reads(subject: &str) -> usize {
        SUBJECTS
            .lock()
            .unwrap()
            .get(subject)
            .map_or(0, |subject| subject.reads)
    }

    fn next(subject: &str) -> Option<Change> {
        let mut subjects = SUBJECTS.lock().unwrap();
        let subject = subjects.entry(subject.to_string()).or_default();
        subject.reads += 1;
        subject.changes.pop_front()
    }

    pub(crate) async fn between_looks(subject: &str) {
        if let Some(change) = next(subject) {
            change().await;
        }
    }

    /// [`between_looks`] for a read that runs on a blocking thread.
    pub(crate) fn between_looks_blocking(subject: &str) {
        if let Some(change) = next(subject) {
            tokio::runtime::Handle::current().block_on(change());
        }
    }
}

#[cfg(not(test))]
pub(crate) mod seam {
    pub(crate) async fn between_looks(_subject: &str) {}

    pub(crate) fn between_looks_blocking(_subject: &str) {}
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    async fn reads(answers: Vec<Result<u8, ReadFailure>>) -> (Result<u8, String>, usize) {
        let answers = RefCell::new(answers.into_iter());
        let count = RefCell::new(0);
        let result = once(|| {
            *count.borrow_mut() += 1;
            let answer = answers.borrow_mut().next().expect("no more reads expected");
            async move { answer }
        })
        .await;
        (result, count.into_inner())
    }

    #[tokio::test]
    async fn a_stable_read_stays_one_read() {
        assert_eq!(reads(vec![Ok(1)]).await, (Ok(1), 1));
    }

    #[tokio::test]
    async fn a_changed_read_reads_once_more_and_goes_on_from_it() {
        assert_eq!(
            reads(vec![Err(ReadFailure::Changed("subject_changed")), Ok(2)]).await,
            (Ok(2), 2)
        );
    }

    #[tokio::test]
    async fn a_second_change_ends_with_the_reads_own_refusal() {
        assert_eq!(
            reads(vec![
                Err(ReadFailure::Changed("subject_changed")),
                Err(ReadFailure::Changed("subject_changed")),
            ])
            .await,
            (Err("subject_changed".into()), 2)
        );
        assert_eq!(
            reads(vec![
                Err(ReadFailure::Changed("subject_changed")),
                Err(ReadFailure::Refused("subject_unsafe")),
            ])
            .await,
            (Err("subject_unsafe".into()), 2)
        );
    }

    #[tokio::test]
    async fn any_other_failure_is_not_read_again() {
        assert_eq!(
            reads(vec![Err(ReadFailure::Refused("subject_unsafe"))]).await,
            (Err("subject_unsafe".into()), 1)
        );
    }
}
