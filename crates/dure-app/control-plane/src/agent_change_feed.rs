//! A feed of which Agents changed one kind of backend fact, for the clients
//! that show it. A client that did not make a change (the desktop while the
//! CLI changes one of its Agents) holds a copy only the backend can correct.
//! Every commit that changes the fact announces the Agent once it has
//! committed, and a subscriber reads that Agent's fact again. Announcements
//! are hints: the committed record stays the authority, and a subscriber
//! that may have missed some is told to read again everything it shows.
//!
//! Each fact is one [`AgentChangeTopic`]: its subscribe operation's topic and
//! refusal codes, and the announcements its commits send. Adding a fact adds
//! a topic, not another feed.
use std::collections::BTreeSet;
use std::io;
use std::sync::Arc;

use dure_app::AgentIdV1;
use dure_backend_client::local_stream::LocalStream;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, BufReader};
use tokio::sync::{OwnedSemaphorePermit, broadcast};
use tokio::time::{Duration, Instant};

use crate::agent_conversation_api::{serve_subscription, write_subscription_event};
use crate::{BackendDispatchError, BackendRequest, ServiceState};

/// Announcements a subscriber may fall behind before it is told to read
/// everything again.
const CAPACITY: usize = 256;
/// Announcements within this window go out as one event: a transition
/// commits each of its stages in quick succession.
const COALESCE: Duration = Duration::from_millis(100);
/// More Agents than this in one window go out as a resync instead.
const MAX_EVENT_AGENTS: usize = 512;

/// A subscriber that needs this says at least every [`SILENCE`] that it is
/// still there, with any byte. One whose computer sleeps or lost its network
/// leaves its connection standing on a server, and is dropped after that.
pub(crate) const SAYS_ALIVE: &str = "backend.subscription.alive.v1";
/// About as long as the app's own SSH takes to give up on a silent server.
const SILENCE: Duration = Duration::from_secs(60);

/// One kind of fact's announcements and how its feed names itself.
pub(crate) struct AgentChangeTopic {
    topic: &'static str,
    invalid_request: &'static str,
    closed: &'static str,
    /// The Agent whose fact changed, or `None` where it may be any.
    sender: broadcast::Sender<Option<AgentIdV1>>,
}

impl AgentChangeTopic {
    pub(crate) fn new(
        topic: &'static str,
        invalid_request: &'static str,
        closed: &'static str,
    ) -> Self {
        let (sender, _) = broadcast::channel(CAPACITY);
        Self {
            topic,
            invalid_request,
            closed,
            sender,
        }
    }

    /// Announces a committed change to one Agent's fact. Call it after the
    /// commit; the commit is the authority.
    pub(crate) fn announce(&self, agent_id: &AgentIdV1) {
        // No subscriber is not a failure: nobody holds a copy to correct.
        let _ = self.sender.send(Some(agent_id.clone()));
    }

    /// Announces a committed change to the fact of Agents it doesn't know.
    pub(crate) fn announce_any(&self) {
        let _ = self.sender.send(None);
    }

    /// Whether any subscriber listens now.
    pub(crate) fn followed(&self) -> bool {
        self.sender.receiver_count() > 0
    }

    /// A new subscriber's queue, from now on.
    pub(crate) fn feed(&self) -> AgentChangeFeed {
        self.feed_with_coalesce(COALESCE)
    }

    pub(crate) fn feed_with_coalesce(&self, coalesce: Duration) -> AgentChangeFeed {
        AgentChangeFeed {
            announcements: self.sender.subscribe(),
            coalesce,
            closed: self.closed,
        }
    }
}

/// What a subscriber is sent.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum AgentChangeEvent {
    /// These Agents' fact changed.
    Changed(Vec<AgentIdV1>),
    /// Announcements were dropped: any Agent's fact may have changed.
    Resync,
}

/// One subscriber's queue of announcements.
pub(crate) struct AgentChangeFeed {
    announcements: broadcast::Receiver<Option<AgentIdV1>>,
    coalesce: Duration,
    closed: &'static str,
}

impl AgentChangeFeed {
    /// Waits for the next change. `Err` once the backend stops announcing.
    pub(crate) async fn next(&mut self) -> Result<AgentChangeEvent, BackendDispatchError> {
        let mut changed = BTreeSet::new();
        let mut lagged = false;
        match self.announcements.recv().await {
            Ok(Some(agent_id)) => {
                changed.insert(agent_id);
            }
            Ok(None) => lagged = true,
            Err(broadcast::error::RecvError::Lagged(_)) => lagged = true,
            Err(broadcast::error::RecvError::Closed) => {
                return Err(BackendDispatchError::from(self.closed));
            }
        }
        if !self.coalesce.is_zero() {
            tokio::time::sleep(self.coalesce).await;
        }
        Ok(self.take_queued(changed, lagged))
    }

    /// What changed since the last read, without waiting; `None` for nothing.
    pub(crate) fn queued(&mut self) -> Option<AgentChangeEvent> {
        match self.take_queued(BTreeSet::new(), false) {
            AgentChangeEvent::Changed(agent_ids) if agent_ids.is_empty() => None,
            event => Some(event),
        }
    }

    fn take_queued(
        &mut self,
        mut changed: BTreeSet<AgentIdV1>,
        mut lagged: bool,
    ) -> AgentChangeEvent {
        loop {
            match self.announcements.try_recv() {
                Ok(Some(agent_id)) => {
                    changed.insert(agent_id);
                }
                Ok(None) => lagged = true,
                Err(broadcast::error::TryRecvError::Lagged(_)) => lagged = true,
                Err(_) => break,
            }
        }
        if lagged || changed.len() > MAX_EVENT_AGENTS {
            AgentChangeEvent::Resync
        } else {
            AgentChangeEvent::Changed(changed.into_iter().collect())
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SubscribeBodyV1 {
    schema_version: u16,
}

/// Serves one subscription to the topic `topic_of` selects from the state.
pub(crate) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<LocalStream>,
    request: BackendRequest,
    topic_of: fn(&ServiceState) -> &AgentChangeTopic,
) -> io::Result<()> {
    let required = &request.expected.required_capabilities;
    let silence = required
        .iter()
        .any(|capability| capability == SAYS_ALIVE)
        .then_some(SILENCE);
    serve_subscription(
        state,
        reader,
        request,
        move |state, body| async move {
            let topic = topic_of(&state);
            match serde_json::from_value::<SubscribeBodyV1>(body) {
                Ok(body) if body.schema_version == 1 => {}
                _ => return Err(BackendDispatchError::terminal(topic.invalid_request)),
            }
            Ok((json!({ "schemaVersion": 1 }), (topic.topic, topic.feed())))
        },
        move |state, stream, request_id, feed, permit| {
            serve(state, stream, request_id, feed, silence, permit)
        },
    )
    .await
}

/// Waits for the next change while the subscriber is there: `None` once it hung
/// up, or was silent for longer than it said it would be. A sign of life leaves
/// the wait for the change as it is: starting that again would lose a change
/// that is being gathered.
async fn next_while_there(
    reader: &mut (impl AsyncRead + Unpin),
    feed: &mut AgentChangeFeed,
    silence: Option<Duration>,
    heard: &mut Instant,
) -> Option<Result<AgentChangeEvent, BackendDispatchError>> {
    let mut next = std::pin::pin!(feed.next());
    loop {
        let gone = async {
            match silence {
                Some(silence) => tokio::time::sleep_until(*heard + silence).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            // A sign of life that waited while this process was held up counts
            // before the silence it seems to end.
            biased;
            read = reader.read_u8() => match (read, silence) {
                (Ok(_), Some(_)) => *heard = Instant::now(),
                _ => return None,
            },
            () = gone => return None,
            event = &mut next => return Some(event),
        }
    }
}

async fn serve(
    state: Arc<ServiceState>,
    stream: LocalStream,
    request_id: String,
    (topic, mut feed): (&'static str, AgentChangeFeed),
    silence: Option<Duration>,
    _subscription_permit: OwnedSemaphorePermit,
) -> io::Result<()> {
    let (mut reader, mut writer) = stream.into_split();
    let mut catch_up = true;
    let mut heard = Instant::now();
    loop {
        // A client cannot ask for the links of children it has never seen.
        // Subscribe before this snapshot so a concurrent start is queued.
        if catch_up && topic == state.agent_manager_changes.topic {
            let Ok(children) = state.store.current_run_children().await else {
                return Ok(()); // Reconnect, as after a lost feed.
            };
            for batch in children.chunks(MAX_EVENT_AGENTS) {
                let event = AgentChangeEvent::Changed(batch.to_vec());
                write_subscription_event(
                    &mut writer,
                    &state,
                    event_body(topic, &request_id, event),
                )
                .await?;
            }
        }
        let event = next_while_there(&mut reader, &mut feed, silence, &mut heard).await;
        // The subscriber reconnects and reads everything again.
        let Some(Ok(event)) = event else {
            return Ok(());
        };
        catch_up = event == AgentChangeEvent::Resync;
        write_subscription_event(&mut writer, &state, event_body(topic, &request_id, event))
            .await?;
    }
}

fn event_body(topic: &str, request_id: &str, event: AgentChangeEvent) -> Value {
    let mut body = json!({
        "schemaVersion": 1,
        "topic": topic,
        "subscriptionRequestId": request_id,
    });
    match event {
        AgentChangeEvent::Changed(agent_ids) => body["agentIds"] = json!(agent_ids),
        AgentChangeEvent::Resync => body["resync"] = json!(true),
    }
    body
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt as _;

    #[test]
    fn events_name_their_topic_and_carry_either_agents_or_a_resync() {
        assert_eq!(
            event_body(
                "agent_runtime.changes",
                "request-1",
                AgentChangeEvent::Changed(vec![
                    AgentIdV1::new("agent-1").unwrap(),
                    AgentIdV1::new("agent-2").unwrap(),
                ]),
            ),
            json!({
                "schemaVersion": 1,
                "topic": "agent_runtime.changes",
                "subscriptionRequestId": "request-1",
                "agentIds": ["agent-1", "agent-2"],
            })
        );
        assert_eq!(
            event_body(
                "agent_manager.changes",
                "request-1",
                AgentChangeEvent::Resync
            ),
            json!({
                "schemaVersion": 1,
                "topic": "agent_manager.changes",
                "subscriptionRequestId": "request-1",
                "resync": true,
            })
        );
    }

    #[tokio::test]
    async fn a_feed_coalesces_its_topics_announcements_and_ignores_other_topics() {
        let runtime = AgentChangeTopic::new("runtime", "invalid", "closed");
        let manager = AgentChangeTopic::new("manager", "invalid", "closed");
        let mut feed = manager.feed_with_coalesce(Duration::ZERO);
        let agent = |id: &str| AgentIdV1::new(id).unwrap();
        runtime.announce(&agent("agent-runtime"));
        manager.announce(&agent("agent-b"));
        manager.announce(&agent("agent-a"));
        manager.announce(&agent("agent-b"));
        assert_eq!(
            feed.next().await.unwrap(),
            AgentChangeEvent::Changed(vec![agent("agent-a"), agent("agent-b")])
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_subscriber_that_says_it_is_there_is_dropped_once_it_is_silent() {
        let topic = AgentChangeTopic::new("folders", "invalid", "closed");
        let mut feed = topic.feed();
        let (mut app, mut reader) = tokio::io::duplex(8);
        let mut heard = Instant::now();
        let start = heard;
        let signs = async {
            for _ in 0..4 {
                tokio::time::sleep(SILENCE / 4 * 3).await;
                app.write_all(b"\n").await.unwrap();
            }
        };
        let waits = next_while_there(&mut reader, &mut feed, Some(SILENCE), &mut heard);
        let ((), ended) = tokio::join!(signs, waits);
        assert!(ended.is_none());
        assert_eq!(start.elapsed().as_secs(), (SILENCE * 4).as_secs());
        // Its connection still stands, and it counts no more.
        drop(feed);
        assert!(!topic.followed());
        drop(app);
    }

    #[tokio::test(start_paused = true)]
    async fn a_sign_of_life_loses_no_change_that_is_being_gathered() {
        let topic = AgentChangeTopic::new("folders", "invalid", "closed");
        let mut feed = topic.feed();
        let (mut app, mut reader) = tokio::io::duplex(8);
        let mut heard = Instant::now();
        let agent = AgentIdV1::new("agent-1").unwrap();
        topic.announce(&agent);
        let sign = async {
            tokio::time::sleep(COALESCE / 2).await;
            app.write_all(b"\n").await.unwrap();
        };
        let waits = next_while_there(&mut reader, &mut feed, Some(SILENCE), &mut heard);
        let ((), event) = tokio::join!(sign, waits);
        let changed = AgentChangeEvent::Changed(vec![agent]);
        assert_eq!(event.unwrap().unwrap(), changed);
    }

    #[tokio::test(start_paused = true)]
    async fn a_subscriber_that_never_said_so_stays_until_it_hangs_up() {
        let topic = AgentChangeTopic::new("folders", "invalid", "closed");
        let mut feed = topic.feed();
        let (app, mut reader) = tokio::io::duplex(8);
        let mut heard = Instant::now();
        {
            let waits = next_while_there(&mut reader, &mut feed, None, &mut heard);
            let ended = tokio::time::timeout(SILENCE * 10, waits).await;
            assert!(ended.is_err());
        }
        drop(app);
        let ended = next_while_there(&mut reader, &mut feed, None, &mut heard).await;
        assert!(ended.is_none());
    }
}
