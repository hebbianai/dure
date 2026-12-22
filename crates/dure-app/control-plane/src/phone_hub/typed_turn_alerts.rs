//! Alerts with the answer's first line when a finished terminal turn answers
//! only the person's own typed prompts (#3242).
//!
//! Runs on the Host pass even without a paired phone, so desktop apps receive
//! the alert on the existing un-kept notice path, and paired phones receive
//! the notice push with words fetched by notice ID (never in the push).

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use dure_app::{AgentCheckpointBindingAuthorityV1, AgentIdV1};
use dure_app_sqlite::NativeTerminalAgentV1;
use dure_hub_protocol::notice::is_unseen_character;
use dure_provider_profile::transcript::final_turn::InputOrigin;
use dure_team::conversation::beginning;
use dure_team::host::RECENT_TEXT_CHARACTERS;
use dure_team::id::AgentRef;
use dure_team::redact::redact;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::agent_final_response::turn;
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::host_pass::{Between, HostReader, HostReading};
use crate::{ServiceState, private_record};

use super::notices;
use super::personal_ops;
use super::personal_replies::answers_a_work_message;

/// Persisted list of turn keys already alerted, beside the backend's state.
pub(crate) const ALERTED_FILE: &str = "typed-turn-alerts.json";
const RECORD_VERSION: u16 = 1;
const MAX_ALERTED_KEYS: usize = 1_024;
const MAX_RECORD_BYTES: u64 = 256 * 1024;

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AlertedRecord {
    version: u16,
    keys: VecDeque<String>,
}

/// Bounded durable set of turn keys already alerted so restarts never repeat
/// an alert for the same completed turn.
pub(crate) struct AlertedStore {
    path: PathBuf,
    keys: VecDeque<String>,
}

impl AlertedStore {
    pub(crate) fn open(path: PathBuf) -> Self {
        let keys = read_alerted(&path).unwrap_or_default();
        Self { path, keys }
    }

    pub(crate) fn contains(&self, key: &str) -> bool {
        self.keys.iter().any(|existing| existing == key)
    }

    pub(crate) fn record(&mut self, key: String) {
        if self.contains(&key) {
            return;
        }
        self.keys.push_back(key);
        while self.keys.len() > MAX_ALERTED_KEYS {
            self.keys.pop_front();
        }
        let record = AlertedRecord {
            version: RECORD_VERSION,
            keys: self.keys.clone(),
        };
        if let Err(error) = private_record::write(&self.path, &record) {
            eprintln!("[phone-hub] Could not persist alerted typed-turn keys: {error}");
        }
    }
}

fn read_alerted(path: &Path) -> Option<VecDeque<String>> {
    let bytes = private_record::read_bounded(path, MAX_RECORD_BYTES).ok()??;
    let record: AlertedRecord = serde_json::from_slice(&bytes).ok()?;
    (record.version == RECORD_VERSION).then_some(record.keys)
}

/// First non-empty line of the answer, redacted and cleaned for a notice.
pub(crate) fn first_line_of_answer(response: &str) -> Option<String> {
    let redacted = redact(response).text;
    for raw_line in redacted.lines() {
        let cleaned = clean_notice_line(raw_line);
        if !cleaned.is_empty() {
            return Some(beginning(&cleaned, RECENT_TEXT_CHARACTERS));
        }
    }
    None
}

fn clean_notice_line(line: &str) -> String {
    let cleaned: String = line
        .chars()
        .filter(|character| !is_unseen_character(*character))
        .map(|character| if character.is_control() { ' ' } else { character })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Evaluates the #3242 rule on one completed turn and returns the alert's
/// first line when the turn should alert, or `None` when it must stay silent.
pub(crate) async fn alert_line_for_turn(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    turn: &turn::Completed,
) -> Option<String> {
    if turn.chat_turn_id.is_some() || !turn.inputs_complete {
        return None;
    }
    if turn.inputs.is_empty()
        || !turn
            .inputs
            .iter()
            .all(|input| input.taken && matches!(input.origin, InputOrigin::Unattributed))
    {
        return None;
    }
    let first_line = first_line_of_answer(turn.response.as_deref()?)?;
    // #3143 owns every turn that took a Work message; fail closed on read error.
    match answers_a_work_message(state, agent_id, turn).await {
        Ok(false) => {}
        Ok(true) | Err(_) => return None,
    }
    if let Some(started_at_ms) = turn.started_at_ms {
        if state
            .phone_hub
            .notices
            .agent_notified_since(agent_id, started_at_ms)
        {
            return None;
        }
        if let Ok((opened, home)) = personal_ops::opened(state, None).await
            && let Ok(agent_ref) = AgentRef::new(agent_id.as_str())
        {
            match opened.agent_wrote_since(home, agent_ref, started_at_ms).await {
                Ok(false) => {}
                Ok(true) | Err(_) => return None,
            }
        }
    }
    Some(first_line)
}

/// Evaluates `turn` against the #3242 rules, deduplicates across restarts via
/// `alerted`, and raises an un-kept notice once per turn key.
pub(crate) async fn alert_if_due(
    state: &ServiceState,
    alerted: &mut AlertedStore,
    agent_id: &AgentIdV1,
    turn: &turn::Completed,
) -> bool {
    if alerted.contains(&turn.key) {
        return false;
    }
    let Some(first_line) = alert_line_for_turn(state, agent_id, turn).await else {
        return false;
    };
    let claim = CallerAgentClaimV1 {
        agent_id: Some(agent_id.clone()),
        session: None,
    };
    let Some(sender) = notices::resolve(state, &claim).await else {
        return false;
    };
    alerted.record(turn.key.clone());
    notices::alert_typed_turn(state, &sender, &turn.key, &first_line).await
}

enum Event {
    Listed(AgentIdV1),
    Read {
        agent_id: AgentIdV1,
        epoch: String,
        turns: u64,
    },
    End {
        complete: bool,
    },
    #[cfg(test)]
    Settled(tokio::sync::oneshot::Sender<()>),
}

/// Host-pass reader that watches every open native terminal agent, even when
/// no phone is paired, and alerts once per finished turn answering only the
/// person's own typed prompts.
pub(crate) struct TypedTurnAlerts {
    behind: Arc<AtomicBool>,
    told: mpsc::UnboundedSender<Event>,
}

impl TypedTurnAlerts {
    pub(crate) fn new(state: &Arc<ServiceState>) -> Self {
        let (told, heard) = mpsc::unbounded_channel();
        let behind = Arc::new(AtomicBool::new(false));
        let path = state.phone_hub.typed_turn_alerts_path().to_path_buf();
        let worker = Worker {
            state: Arc::downgrade(state),
            behind: Arc::clone(&behind),
            seen: HashMap::new(),
            listed: BTreeSet::new(),
            alerted: AlertedStore::open(path),
        };
        tokio::spawn(worker.run(heard));
        Self { behind, told }
    }

    #[cfg(test)]
    pub(crate) async fn settled(&self) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = self.told.send(Event::Settled(tx));
        let _ = rx.await;
    }
}

impl HostReader for TypedTurnAlerts {
    fn widens(&mut self, _: &ServiceState) -> bool {
        true
    }

    fn wants(
        &mut self,
        _: &ServiceState,
        agent: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        let Some(_) = authority else {
            return false;
        };
        if !self.behind.load(Ordering::Acquire) {
            let _ = self.told.send(Event::Listed(agent.agent_id.clone()));
        }
        true
    }

    fn read(&mut self, _: &ServiceState, reading: &HostReading) {
        if self.behind.load(Ordering::Acquire) {
            return;
        }
        let Some(turns) = reading.runtime.completed_turn_count() else {
            return;
        };
        let _ = self.told.send(Event::Read {
            agent_id: reading.agent_id.clone(),
            epoch: reading.terminal_epoch().to_owned(),
            turns,
        });
    }

    fn finish(&mut self, complete: bool) {
        if !self.behind.swap(true, Ordering::AcqRel) {
            let _ = self.told.send(Event::End { complete });
        }
    }

    fn reads_between(&mut self, _: &ServiceState, _between: Between) -> bool {
        !self.behind.load(Ordering::Acquire)
    }

    fn reads_working(&self) -> bool {
        true
    }
}

struct Worker {
    state: Weak<ServiceState>,
    behind: Arc<AtomicBool>,
    seen: HashMap<AgentIdV1, (String, u64)>,
    listed: BTreeSet<AgentIdV1>,
    alerted: AlertedStore,
}

impl Worker {
    async fn run(mut self, mut heard: mpsc::UnboundedReceiver<Event>) {
        while let Some(event) = heard.recv().await {
            match event {
                Event::Listed(agent_id) => {
                    self.listed.insert(agent_id);
                }
                Event::Read {
                    agent_id,
                    epoch,
                    turns,
                } => {
                    self.on_reading(agent_id, epoch, turns).await;
                }
                Event::End { complete } => {
                    let listed = std::mem::take(&mut self.listed);
                    if complete {
                        self.seen.retain(|agent_id, _| listed.contains(agent_id));
                    }
                    self.behind.store(false, Ordering::Release);
                }
                #[cfg(test)]
                Event::Settled(tx) => {
                    let _ = tx.send(());
                }
            }
        }
    }

    async fn on_reading(&mut self, agent_id: AgentIdV1, epoch: String, turns: u64) {
        self.on_reading_with(agent_id, epoch, turns, |state, id| async move {
            turn::read(&state, &id).await.ok().flatten()
        })
        .await;
    }

    async fn on_reading_with<F, Fut>(
        &mut self,
        agent_id: AgentIdV1,
        epoch: String,
        turns: u64,
        read_turn: F,
    ) where
        F: FnOnce(Arc<ServiceState>, AgentIdV1) -> Fut,
        Fut: std::future::Future<Output = Option<turn::Completed>>,
    {
        let advanced = match self.seen.get(&agent_id) {
            None => {
                // First observation in this process: seed baseline without alerting old turns.
                self.seen.insert(agent_id, (epoch, turns));
                return;
            }
            Some((prev_epoch, prev_turns)) => {
                (*prev_epoch == epoch && turns > *prev_turns) || (*prev_epoch != epoch && turns > 0)
            }
        };
        if !advanced {
            self.seen.insert(agent_id, (epoch, turns));
            return;
        }
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let Some(completed) = read_turn(Arc::clone(&state), agent_id.clone()).await else {
            // Keep the prior seen count so a later Host reading retries the transient miss.
            return;
        };
        let _ = alert_if_due(&state, &mut self.alerted, &agent_id, &completed).await;
        self.seen.insert(agent_id, (epoch, turns));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_final_response::turn::{Completed, Input};
    use crate::host_pass::tests::{FakeHosts, OTHER};
    use dure_app::AgentSpawnPromptDigestV1;
    use dure_provider_profile::transcript::final_turn::input_origin;

    fn sample_turn(key: &str, inputs: Vec<Input>, response: Option<&str>) -> Completed {
        Completed {
            key: key.to_owned(),
            started_at_ms: Some(1_000),
            finished_at_ms: Some(2_000),
            inputs,
            inputs_complete: true,
            response: response.map(str::to_owned),
            chat_turn_id: None,
            initial_prompt_digest: None,
        }
    }

    #[test]
    fn first_line_preview_trims_redacts_and_ignores_leading_blank_lines() {
        assert_eq!(
            first_line_of_answer("\n\n  First line answer.\nSecond line details."),
            Some("First line answer.".into())
        );
        assert_eq!(first_line_of_answer("   \n\t  "), None);
    }

    #[test]
    fn alerted_store_persists_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(ALERTED_FILE);
        {
            let mut store = AlertedStore::open(path.clone());
            assert!(!store.contains("native:claude:c1:p1"));
            store.record("native:claude:c1:p1".into());
            assert!(store.contains("native:claude:c1:p1"));
        }
        let reopened = AlertedStore::open(path);
        assert!(reopened.contains("native:claude:c1:p1"));
        assert!(!reopened.contains("native:claude:c1:p2"));
    }

    #[tokio::test]
    async fn alerts_once_for_typed_prompt_and_silences_non_person_or_notified_turns() {
        let mut hosts = FakeHosts::new().await;
        let dir = tempfile::tempdir().unwrap();
        hosts.state.phone_hub.enable_notices_for_test(dir.path());
        let agent_id = hosts.add("worker-typed", OTHER).await;
        let (_subscriber, mut feed) = hosts.state.phone_hub.notices.join().unwrap();
        let mut alerted = AlertedStore::open(dir.path().join(ALERTED_FILE));

        // 1. Person's own typed prompt -> raises un-kept notice with first line (even with no paired phone).
        let typed = sample_turn(
            "native:claude:conv1:prompt-1",
            vec![Input {
                client_message_id: None,
                origin: InputOrigin::Unattributed,
                taken: true,
            }],
            Some("Build succeeded.\nFull output below."),
        );
        alert_if_due(&hosts.state, &mut alerted, &agent_id, &typed).await;
        let event = feed.try_recv().expect("desktop notice should be emitted");
        assert_eq!(event.text, "Build succeeded.");
        assert!(event.kept.is_none());
        assert_eq!(event.sender.as_ref().unwrap().agent_id, agent_id);
        assert_eq!(event.sender.as_ref().unwrap().name, "worker-typed");

        // 2. Restart / re-reading the same turn key raises no second alert.
        let mut reopened = AlertedStore::open(dir.path().join(ALERTED_FILE));
        alert_if_due(&hosts.state, &mut reopened, &agent_id, &typed).await;
        assert!(feed.try_recv().is_err());

        // 3. `dure send` (AgentMessage) stays silent.
        let from_agent = sample_turn(
            "native:claude:conv1:prompt-2",
            vec![Input {
                client_message_id: None,
                origin: InputOrigin::AgentMessage,
                taken: true,
            }],
            Some("Done with agent request."),
        );
        alert_if_due(&hosts.state, &mut reopened, &agent_id, &from_agent).await;
        assert!(feed.try_recv().is_err());

        // 4. Scheduled / provider wake-up stays silent.
        let scheduled = sample_turn(
            "native:claude:conv1:prompt-3",
            vec![Input {
                client_message_id: None,
                origin: InputOrigin::Provider,
                taken: true,
            }],
            Some("Scheduled check finished."),
        );
        alert_if_due(&hosts.state, &mut reopened, &agent_id, &scheduled).await;
        assert!(feed.try_recv().is_err());

        // 5. Work message (InboxWake) stays silent (#3143 handles it).
        let wake_origin = input_origin(
            "Dure inbox message: abcdef012345\nRead and acknowledge it with the installed dure-orchestration tools.",
        );
        assert!(matches!(wake_origin, InputOrigin::InboxWake(_)));
        let work_turn = sample_turn(
            "native:claude:conv1:prompt-4",
            vec![Input {
                client_message_id: None,
                origin: wake_origin,
                taken: true,
            }],
            Some("Answered in Work."),
        );
        alert_if_due(&hosts.state, &mut reopened, &agent_id, &work_turn).await;
        assert!(feed.try_recv().is_err());

        // 6. Incomplete inputs stay silent.
        let mut incomplete = sample_turn(
            "native:claude:conv1:prompt-5",
            vec![Input {
                client_message_id: None,
                origin: InputOrigin::Unattributed,
                taken: true,
            }],
            Some("Uncertain origin."),
        );
        incomplete.inputs_complete = false;
        alert_if_due(&hosts.state, &mut reopened, &agent_id, &incomplete).await;
        assert!(feed.try_recv().is_err());

        // 7. Turn during which agent already ran `dure notify` stays silent.
        hosts
            .state
            .phone_hub
            .notices
            .record_agent_notify_at(agent_id.clone(), 1_500);
        let already_notified = sample_turn(
            "native:claude:conv1:prompt-6",
            vec![Input {
                client_message_id: None,
                origin: InputOrigin::Unattributed,
                taken: true,
            }],
            Some("Already told the person."),
        );
        alert_if_due(&hosts.state, &mut reopened, &agent_id, &already_notified).await;
        assert!(feed.try_recv().is_err());

        // 8. A newer turn started AFTER that `dure notify` alerts again.
        let mut later = sample_turn(
            "native:claude:conv1:prompt-7",
            vec![Input {
                client_message_id: None,
                origin: InputOrigin::Unattributed,
                taken: true,
            }],
            Some("Next prompt answered."),
        );
        later.started_at_ms = Some(2_500);
        later.initial_prompt_digest = Some(AgentSpawnPromptDigestV1::sha256("other"));
        alert_if_due(&hosts.state, &mut reopened, &agent_id, &later).await;
        let second = feed.try_recv().expect("later typed turn should alert");
        assert_eq!(second.text, "Next prompt answered.");

        // 9. Muted agent stays silent.
        hosts
            .state
            .agent_mutes
            .set(
                dure_app::AgentMuteV1 {
                    agent_id: agent_id.clone(),
                    muted: true,
                },
                false,
            )
            .await
            .unwrap();
        let mut muted_turn = sample_turn(
            "native:claude:conv1:prompt-8",
            vec![Input {
                client_message_id: None,
                origin: InputOrigin::Unattributed,
                taken: true,
            }],
            Some("Muted answer."),
        );
        muted_turn.started_at_ms = Some(3_500);
        alert_if_due(&hosts.state, &mut reopened, &agent_id, &muted_turn).await;
        assert!(feed.try_recv().is_err());
    }

    #[tokio::test]
    async fn host_pass_reader_widens_without_a_phone_and_seeds_on_first_look() {
        let mut hosts = FakeHosts::new().await;
        let dir = tempfile::tempdir().unwrap();
        hosts.state.phone_hub.enable_notices_for_test(dir.path());
        hosts.add("worker-pass", OTHER).await;
        hosts.show(
            "worker-pass",
            serde_json::json!({
                "lifecycle": "running",
                "activity": "idle",
                "attention": "none",
                "attention_id": null,
                "source": "provider_event",
                "turn_completed_count": "1",
                "observed_through_output_seq": "1",
                "revision": "1",
                "terminal_epoch": "worker-pass-terminal"
            }),
        );
        let state = Arc::new(hosts.state);
        let (_subscriber, mut feed) = state.phone_hub.notices.join().unwrap();
        let mut reader = TypedTurnAlerts::new(&state);
        let mut pass = crate::host_pass::HostPass::default();
        let mut readers: [&mut dyn HostReader; 1] = [&mut reader];
        pass.read(&state, &mut readers).await.unwrap();
        reader.settled().await;
        // First look seeds turn_completed_count=1 without alerting an old turn.
        assert!(feed.try_recv().is_err());
    }

    #[tokio::test]
    async fn retries_completed_turn_read_before_advancing_seen_count() {
        let mut hosts = FakeHosts::new().await;
        let dir = tempfile::tempdir().unwrap();
        hosts.state.phone_hub.enable_notices_for_test(dir.path());
        let agent_id = hosts.add("worker-retry", OTHER).await;
        let state = Arc::new(hosts.state);
        let (_subscriber, mut feed) = state.phone_hub.notices.join().unwrap();
        let mut worker = Worker {
            state: Arc::downgrade(&state),
            behind: Arc::new(AtomicBool::new(false)),
            seen: HashMap::new(),
            listed: BTreeSet::new(),
            alerted: AlertedStore::open(dir.path().join(ALERTED_FILE)),
        };

        // Initial baseline at turn 0.
        worker
            .on_reading_with(agent_id.clone(), "epoch-1".into(), 0, |_, _| async {
                panic!("initial seed must not read completed turns");
            })
            .await;

        // First observation of turn 1 hits a transient read miss -> seen stays at 0.
        worker
            .on_reading_with(agent_id.clone(), "epoch-1".into(), 1, |_, _| async { None })
            .await;
        assert_eq!(worker.seen.get(&agent_id), Some(&("epoch-1".into(), 0)));
        assert!(feed.try_recv().is_err());

        // Subsequent reading at turn 1 retries, alerts once, and advances seen to 1.
        let completed = sample_turn(
            "native:claude:conv1:prompt-retry",
            vec![Input {
                client_message_id: None,
                origin: InputOrigin::Unattributed,
                taken: true,
            }],
            Some("Recovered answer."),
        );
        worker
            .on_reading_with(agent_id.clone(), "epoch-1".into(), 1, move |_, _| async move {
                Some(completed)
            })
            .await;
        assert_eq!(worker.seen.get(&agent_id), Some(&("epoch-1".into(), 1)));
        let event = feed.try_recv().expect("retried read should emit alert");
        assert_eq!(event.text, "Recovered answer.");

        // Next reading at turn 1 does not re-read once seen advanced.
        worker
            .on_reading_with(agent_id.clone(), "epoch-1".into(), 1, |_, _| async {
                panic!("already-evaluated turn must not be read again");
            })
            .await;
    }
}
