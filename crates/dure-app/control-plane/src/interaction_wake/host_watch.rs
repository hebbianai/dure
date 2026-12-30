//! Host pass watcher for queued orchestration wakes (#2410).
//!
//! When a wake is held because its target Session was busy, had unsent text,
//! was signed out, was held at a limit, or just moved to a new Session (#2429), this reader watches that Session
//! through the shared [`crate::host_pass`]. A working Session's Host tells
//! its changes; one that can't is probed at the 5 s quick pace. As soon as a
//! Host reading shows the Session ready to take a prompt at a new revision,
//! the wake retry loop flushes that Session's queued wakes immediately
//! instead of waiting for the 15–30 s (up to 5 min) retry timer.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

use dure_app::{AgentCheckpointBindingAuthorityV1, WorkflowSessionGenerationV1};
use dure_app_sqlite::NativeTerminalAgentV1;
use tokio::sync::Notify;

use crate::ServiceState;
use crate::host_pass::{Between, HostReader, HostReading};

/// Identifies one exact native terminal Session generation across
/// `WorkflowSessionGenerationV1` and `AgentCheckpointBindingAuthorityV1`.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct SessionWatchKey {
    pub(crate) session_id: String,
    pub(crate) workspace_id: String,
    pub(crate) terminal_epoch: String,
}

impl SessionWatchKey {
    pub(crate) fn of_session(session: &WorkflowSessionGenerationV1) -> Self {
        Self {
            session_id: session.session_id.clone(),
            workspace_id: session.workspace_id.clone(),
            terminal_epoch: session.terminal_epoch.clone(),
        }
    }

    pub(crate) fn of_authority(authority: &AgentCheckpointBindingAuthorityV1) -> Self {
        Self {
            session_id: authority.binding.session_id.clone(),
            workspace_id: authority.runtime_workspace_id.clone(),
            terminal_epoch: authority.terminal_epoch.clone(),
        }
    }
}

#[derive(Default)]
struct WatchedSession {
    /// The Host runtime revision we last requested a flush for, so an
    /// unchanged Host that still refuses a wake (for example, due to a draft
    /// the Host reports only on write) does not tight-loop.
    last_flushed_revision: Option<String>,
}

#[derive(Default)]
struct WatchState {
    sessions: BTreeMap<SessionWatchKey, WatchedSession>,
    flush_due: BTreeSet<SessionWatchKey>,
}

/// Shared state between `interaction_wake` and its [`HostReader`].
#[derive(Default)]
pub(crate) struct QueuedWakeWatch {
    pub(super) inputs: super::work::Inputs,
    state: Mutex<WatchState>,
    flush: Notify,
}

impl QueuedWakeWatch {
    fn lock(&self) -> MutexGuard<'_, WatchState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Starts watching `session` for a turn end or ready prompt. Returns
    /// `true` when `session` was not already watched.
    pub(crate) fn watch_session(&self, session: &WorkflowSessionGenerationV1) -> bool {
        let key = SessionWatchKey::of_session(session);
        let mut state = self.lock();
        if state.sessions.contains_key(&key) {
            return false;
        }
        state.sessions.insert(key, WatchedSession::default());
        true
    }

    /// Synchronizes the watched set to the Sessions that currently have
    /// queued wakes in SQLite, preserving `last_flushed_revision` for
    /// Sessions already watched and dropping those whose wakes settled.
    pub(crate) fn sync_sessions(&self, sessions: &[&WorkflowSessionGenerationV1]) {
        let mut state = self.lock();
        let active: BTreeSet<SessionWatchKey> = sessions
            .iter()
            .map(|session| SessionWatchKey::of_session(session))
            .collect();
        state.sessions.retain(|key, _| active.contains(key));
        state.flush_due.retain(|key| active.contains(key));
        for key in active {
            state.sessions.entry(key).or_default();
        }
    }

    /// Requests an immediate flush for `session` (for example after a
    /// session rebind, #2429).
    pub(crate) fn request_flush_session(&self, session: &WorkflowSessionGenerationV1) {
        let key = SessionWatchKey::of_session(session);
        let mut state = self.lock();
        state.sessions.entry(key.clone()).or_default();
        state.flush_due.insert(key);
        self.flush.notify_one();
    }

    /// Resolves once one or more watched Sessions are ready to flush.
    pub(crate) async fn flush_notified(&self) {
        self.flush.notified().await;
    }

    /// Drains the Sessions that are ready to flush now.
    pub(crate) fn take_flush_due(&self) -> BTreeSet<SessionWatchKey> {
        std::mem::take(&mut self.lock().flush_due)
    }

    pub(crate) fn reader(self: &Arc<Self>) -> WakeHostReader {
        WakeHostReader {
            watch: Arc::clone(self),
        }
    }

    fn has_watched(&self) -> bool {
        !self.lock().sessions.is_empty()
    }

    fn watches_authority(&self, authority: &AgentCheckpointBindingAuthorityV1) -> bool {
        let key = SessionWatchKey::of_authority(authority);
        self.lock().sessions.contains_key(&key)
    }

    fn observe(&self, reading: &HostReading) {
        let key = SessionWatchKey::of_authority(&reading.authority);
        let mut state = self.lock();
        let Some(entry) = state.sessions.get_mut(&key) else {
            return;
        };
        if !reading.runtime.ready_for_wake(reading.terminal_epoch()) {
            return;
        }
        let revision = reading.runtime.revision();
        if entry.last_flushed_revision.as_deref() == Some(revision) {
            return;
        }
        entry.last_flushed_revision = Some(revision.to_owned());
        state.flush_due.insert(key);
        self.flush.notify_one();
    }
}

/// Host pass reader for [`QueuedWakeWatch`].
pub(crate) struct WakeHostReader {
    watch: Arc<QueuedWakeWatch>,
}

impl HostReader for WakeHostReader {
    fn widens(&mut self, _: &ServiceState) -> bool {
        self.watch.has_watched()
    }

    fn wants(
        &mut self,
        _: &ServiceState,
        _: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        authority.is_some_and(|authority| self.watch.watches_authority(authority))
    }

    fn read(&mut self, _: &ServiceState, reading: &HostReading) {
        self.watch.observe(reading);
    }

    fn finish(&mut self, _: bool) {}

    fn reads_between(&mut self, _: &ServiceState, between: Between) -> bool {
        matches!(between, Between::Quick | Between::Nudged) && self.watch.has_watched()
    }

    fn reads_working(&self) -> bool {
        self.watch.has_watched()
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use dure_app::ProviderIdV1;
    use serde_json::{Value, json};
    use tokio::time::Duration;

    use super::*;
    use crate::host_pass::HostPass;
    use crate::host_pass::tests::{FakeHosts, OTHER};

    fn state(name: &str, revision: u32, activity: &str, turns: u32, source: Option<&str>) -> Value {
        json!({
            "terminal_epoch": format!("{name}-terminal"),
            "revision": revision.to_string(),
            "observed_through_output_seq": "9",
            "turn_completed_count": turns.to_string(),
            "source": source,
            "lifecycle": "running",
            "activity": activity,
            "attention": "none",
            "attention_id": null,
            "background_work": false,
        })
    }

    fn session(name: &str, provider: &str) -> WorkflowSessionGenerationV1 {
        WorkflowSessionGenerationV1 {
            session_id: format!("{name}-session"),
            workspace_id: format!("{name}-workspace"),
            provider_id: ProviderIdV1::new(provider).unwrap(),
            runner_principal: format!("{name}-runner"),
            runner_instance: format!("{name}-instance"),
            channel_epoch: "1".into(),
            host_instance_id: format!("{name}-host"),
            terminal_epoch: format!("{name}-terminal"),
        }
    }

    async fn notified(watch: &QueuedWakeWatch) -> bool {
        tokio::time::timeout(Duration::ZERO, watch.flush_notified())
            .await
            .is_ok()
    }

    #[tokio::test]
    async fn a_subscribed_session_flushes_a_queued_wake_on_the_first_ready_revision() {
        let mut hosts = FakeHosts::new().await;
        let agent = hosts.add("a", OTHER).await;
        let watch = Arc::new(QueuedWakeWatch::default());
        let mut reader = watch.reader();
        let target = session("a", OTHER);
        assert!(watch.watch_session(&target));
        let mut pass = HostPass::default();
        let nudges = crate::host_pass::Nudges::default();
        let change = pass.subscribed_host(&hosts.state, &agent, &nudges).await;
        hosts.show("a", state("a", 1, "working", 0, Some("provider_event")));
        pass.read(&hosts.state, &mut [&mut reader]).await.unwrap();
        assert!(!notified(&watch).await);
        hosts.show("a", state("a", 2, "waiting", 1, Some("provider_event")));
        change();
        pass.read_nudged(&hosts.state, &mut [&mut reader], &nudges)
            .await
            .unwrap();
        assert!(notified(&watch).await);
        assert_eq!(
            watch.take_flush_due(),
            BTreeSet::from([SessionWatchKey::of_session(&target)])
        );
        assert_eq!(hosts.probes(), [["a"], ["a"]]);
    }

    #[tokio::test]
    async fn working_session_is_flushed_at_quick_pace_as_soon_as_its_turn_ends() {
        let mut hosts = FakeHosts::new().await;
        hosts.add("a", OTHER).await;
        hosts.show("a", state("a", 1, "working", 0, Some("provider_event")));

        let watch = Arc::new(QueuedWakeWatch::default());
        let mut reader = watch.reader();
        let target = session("a", OTHER);
        assert!(watch.watch_session(&target));
        assert!(!watch.watch_session(&target));

        let mut host_pass = HostPass::default();
        host_pass
            .read(&hosts.state, &mut [&mut reader as &mut dyn HostReader])
            .await
            .unwrap();
        assert!(!notified(&watch).await);
        assert!(watch.take_flush_due().is_empty());

        // Turn ends between passes: quick read flushes immediately.
        hosts.show("a", state("a", 2, "waiting", 1, Some("provider_event")));
        host_pass
            .read_working(&hosts.state, &mut [&mut reader as &mut dyn HostReader])
            .await
            .unwrap();
        assert!(notified(&watch).await);
        assert_eq!(
            watch.take_flush_due(),
            BTreeSet::from([SessionWatchKey::of_session(&target)])
        );

        // Same revision does not flush again in a loop.
        host_pass
            .read(&hosts.state, &mut [&mut reader as &mut dyn HostReader])
            .await
            .unwrap();
        assert!(!notified(&watch).await);
        assert!(watch.take_flush_due().is_empty());

        // A later revision flushes again.
        hosts.show("a", state("a", 3, "waiting", 1, Some("provider_event")));
        host_pass
            .read(&hosts.state, &mut [&mut reader as &mut dyn HostReader])
            .await
            .unwrap();
        assert!(notified(&watch).await);
        assert_eq!(
            watch.take_flush_due(),
            BTreeSet::from([SessionWatchKey::of_session(&target)])
        );
    }

    /// agy reports nothing before its first turn (#4104). The Host decides
    /// whether its prompt takes the wake, so a changed state asks again.
    #[tokio::test]
    async fn a_session_that_has_not_reported_is_flushed_as_its_state_changes() {
        let mut hosts = FakeHosts::new().await;
        hosts.add("g", "antigravity").await;
        let watch = Arc::new(QueuedWakeWatch::default());
        let mut reader = watch.reader();
        let target = session("g", "antigravity");
        watch.watch_session(&target);

        let mut host_pass = HostPass::default();
        for (revision, flushes) in [(1, true), (1, false), (2, true)] {
            let shown = state("g", revision, "waiting", 0, Some("process_lifecycle"));
            hosts.show("g", shown);
            host_pass
                .read(&hosts.state, &mut [&mut reader as &mut dyn HostReader])
                .await
                .unwrap();
            assert_eq!(notified(&watch).await, flushes, "revision {revision}");
            assert_eq!(!watch.take_flush_due().is_empty(), flushes);
        }
    }

    #[tokio::test]
    async fn turn_ending_with_background_work_flushes_queued_wakes_immediately() {
        let mut hosts = FakeHosts::new().await;
        hosts.add("g", "antigravity").await;
        hosts.show("g", state("g", 1, "working", 0, Some("provider_event")));

        let watch = Arc::new(QueuedWakeWatch::default());
        let mut reader = watch.reader();
        let target = session("g", "antigravity");
        watch.watch_session(&target);

        let mut host_pass = HostPass::default();
        host_pass
            .read(&hosts.state, &mut [&mut reader as &mut dyn HostReader])
            .await
            .unwrap();
        assert!(!notified(&watch).await);
        assert!(watch.take_flush_due().is_empty());

        // Turn ends with a background timer/command still running: Host projects
        // activity="working" with background_work=true beside the ready prompt.
        let mut background = state("g", 2, "working", 0, Some("provider_event"));
        background["background_work"] = json!(true);
        hosts.show("g", background);
        host_pass
            .read_working(&hosts.state, &mut [&mut reader as &mut dyn HostReader])
            .await
            .unwrap();
        assert!(notified(&watch).await);
        assert_eq!(
            watch.take_flush_due(),
            BTreeSet::from([SessionWatchKey::of_session(&target)])
        );
    }
}
