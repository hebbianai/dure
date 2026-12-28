//! Canonical append/cursor handling for providers that expose durable snapshots.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use dure_app::*;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::agent_conversation::{AgentConversationService, AgentProviderCommandErrorV1 as Error};

struct Position {
    sequence: i64,
    rows: BTreeSet<AgentTimelineItemIdV1>,
}

#[derive(Default)]
pub(crate) struct HydratedTimeline {
    pub(crate) rows: Vec<AgentTimelineRowV1>,
    pub(crate) active_turn: Option<AgentTimelineActiveTurnV1>,
    /// The text streams no row holds yet, which a reattach may go on with.
    pub(crate) live_text: Vec<AgentTimelineLiveTextV1>,
    /// The cards the person was shown last, which a reattach may close.
    pub(crate) pending_requests: Vec<AgentPendingRequestV1>,
}

pub(crate) struct ProviderTimelineJournal<S> {
    service: Arc<AgentConversationService<S>>,
    binding: AgentInteractionBindingV1,
    position: Mutex<Position>,
}

impl<S: AgentTimelineStore + 'static> ProviderTimelineJournal<S> {
    pub(crate) async fn new(
        service: Arc<AgentConversationService<S>>,
        binding: &AgentInteractionBindingV1,
    ) -> Result<Self, Error> {
        let cursor = service
            .provider_cursor(&binding.interaction_session_id, &binding.runtime)
            .await
            .map_err(store_error)?;
        Ok(Self {
            service,
            binding: binding.clone(),
            position: Mutex::new(Position {
                sequence: cursor.committed_through_sequence,
                rows: BTreeSet::new(),
            }),
        })
    }

    pub(crate) async fn existing_rows(&self) -> Result<HydratedTimeline, Error> {
        let mut position = self.position.lock().await;
        let mut cursor = None;
        let mut direction = AgentTimelineReadDirectionV1::Tail;
        let mut rows = Vec::new();
        let mut active_turn = None;
        let mut live_text = Vec::new();
        let mut pending_requests = Vec::new();
        loop {
            let read = self
                .service
                .read(&AgentTimelineReadRequestV1 {
                    schema_version: 1,
                    interaction_session_id: self.binding.interaction_session_id.clone(),
                    direction: direction.clone(),
                    cursor,
                    limit: MAX_AGENT_TIMELINE_PAGE_ITEMS_V1,
                })
                .await
                .map_err(store_error)?;
            let AgentTimelineReadV1::Page { page } = read else {
                return Err(protocol_error("timeline reset during snapshot attachment"));
            };
            if direction == AgentTimelineReadDirectionV1::Tail {
                active_turn = page.active_turn;
                live_text = page.live_text;
                pending_requests = page.pending_requests;
            }
            position
                .rows
                .extend(page.rows.iter().map(|row| row.item.item_id.clone()));
            cursor = page.rows.first().map(|row| row.cursor.clone());
            if page.has_more && cursor.is_none() {
                return Err(protocol_error("empty timeline page has a successor"));
            }
            rows.extend(page.rows);
            if !page.has_more {
                break;
            }
            direction = AgentTimelineReadDirectionV1::Before;
        }
        Ok(HydratedTimeline {
            rows,
            active_turn,
            live_text,
            pending_requests,
        })
    }

    pub(crate) async fn sequence(&self) -> i64 {
        self.position.lock().await.sequence
    }

    /// Whether the conversation still runs the turn `client_message_id`
    /// started, rather than having ended it or gone on with another one.
    pub(crate) async fn runs_turn(
        &self,
        client_message_id: &AgentClientMessageIdV1,
    ) -> Result<bool, Error> {
        let read = self
            .service
            .read(&AgentTimelineReadRequestV1 {
                schema_version: 1,
                interaction_session_id: self.binding.interaction_session_id.clone(),
                direction: AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 1,
            })
            .await
            .map_err(store_error)?;
        let AgentTimelineReadV1::Page { page } = read else {
            return Err(protocol_error("timeline reset while its provider runs"));
        };
        Ok(page
            .active_turn
            .is_some_and(|turn| turn.client_message_id == *client_message_id))
    }

    /// Whether the timeline already holds any of `items`.
    pub(crate) async fn holds_any(&self, items: &[AgentTimelineItemDraftV1]) -> bool {
        let position = self.position.lock().await;
        items
            .iter()
            .any(|item| position.rows.contains(&item.item_id))
    }

    /// The index of the last of `items` the timeline holds that `items`
    /// place once. A row projected at more than one place, such as the end of
    /// a turn that went on after it, does not say where it is held.
    pub(crate) async fn newest_held_once(
        &self,
        items: &[AgentTimelineItemDraftV1],
    ) -> Option<usize> {
        let mut places = BTreeMap::<_, usize>::new();
        for item in items {
            *places.entry(&item.item_id).or_default() += 1;
        }
        let position = self.position.lock().await;
        items.iter().rposition(|item| {
            places.get(&item.item_id) == Some(&1) && position.rows.contains(&item.item_id)
        })
    }

    pub(crate) async fn append_once(
        &self,
        items: Vec<AgentTimelineItemDraftV1>,
    ) -> Result<(), Error> {
        let mut position = self.position.lock().await;
        let mut seen = BTreeSet::new();
        let items = items
            .into_iter()
            .filter(|item| {
                !position.rows.contains(&item.item_id) && seen.insert(item.item_id.clone())
            })
            .collect::<Vec<_>>();
        for chunk in items.chunks(MAX_AGENT_TIMELINE_EVENT_MUTATIONS_V1) {
            self.commit_at(
                &mut position,
                chunk
                    .iter()
                    .cloned()
                    .map(|item| AgentTimelineMutationV1::Append { item })
                    .collect(),
            )
            .await?;
            position
                .rows
                .extend(chunk.iter().map(|item| item.item_id.clone()));
        }
        Ok(())
    }

    /// Records that this journal's runtime has its provider session up
    /// ([`session_start`]).
    pub(crate) async fn start_session(&self) -> Result<(), Error> {
        self.commit(vec![session_start(&self.binding.runtime)?])
            .await
    }

    /// Reports that the history read at attach is reconciled, so the store
    /// settles whether the timeline holds all of it.
    pub(crate) async fn settle_history(&self) -> Result<(), Error> {
        self.commit(vec![AgentTimelineMutationV1::SettleHistory {
            settled_at_ms: now_ms()?,
        }])
        .await
    }

    pub(crate) async fn commit(
        &self,
        mutations: Vec<AgentTimelineMutationV1>,
    ) -> Result<(), Error> {
        self.commit_at(&mut *self.position.lock().await, mutations)
            .await
    }

    async fn commit_at(
        &self,
        position: &mut Position,
        mutations: Vec<AgentTimelineMutationV1>,
    ) -> Result<(), Error> {
        if mutations.is_empty() {
            return Ok(());
        }
        let sequence = position
            .sequence
            .checked_add(1)
            .ok_or_else(|| protocol_error("provider sequence exhausted"))?;
        self.service
            .commit_provider_event(&AgentProviderEventCommitV1 {
                schema_version: 1,
                interaction_session_id: self.binding.interaction_session_id.clone(),
                event: AgentProviderEventIdentityV1 {
                    runtime: self.binding.runtime.clone(),
                    sequence,
                },
                source_fingerprint: digest(
                    &serde_json::to_string(&mutations).map_err(store_error)?,
                ),
                mutations,
                recorded_at_ms: now_ms()?,
            })
            .await
            .map_err(store_error)?;
        position.sequence = sequence;
        Ok(())
    }
}

/// The start of `runtime`'s provider session, as each structured provider
/// records it once it is up. The row is the runtime's own: a conversation
/// never reuses a runtime generation, so a relaunch's start lands after the
/// turn its replacement closed, while the store takes a replay from the same
/// runtime as the start it already holds
/// ([`AgentTimelineMutationV1::StartSession`]).
pub(crate) fn session_start(
    runtime: &AgentProviderRuntimeFenceV1,
) -> Result<AgentTimelineMutationV1, Error> {
    Ok(AgentTimelineMutationV1::StartSession {
        item: AgentTimelineItemDraftV1 {
            item_id: AgentTimelineItemIdV1::new(format!(
                "session-ready-{}",
                digest(&runtime.runtime_generation)
            ))
            .map_err(store_error)?,
            turn_id: None,
            client_message_id: None,
            provider_message_id: None,
            body: AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionReady,
                detail: None,
            },
            created_at_ms: now_ms()?,
        },
    })
}

/// The starts of Dure's whose answer was lost, by the timeline's rows (#4817).
/// Codex and Pi report no acceptance of an input: their bridges emit
/// [`AgentTimelineMutationV1::AcceptInput`] for one of these once the
/// provider's own history or event names its message.
pub(crate) struct LostStarts {
    /// The messages whose delivery reads as not confirmed now.
    unconfirmed: BTreeSet<AgentClientMessageIdV1>,
}

impl LostStarts {
    pub(crate) fn new(rows: &[AgentTimelineRowV1]) -> Self {
        let unconfirmed = rows
            .iter()
            .filter(|row| {
                matches!(&row.item.body, AgentTimelineItemBodyV1::Error { code, .. }
                    if code == AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
            })
            .filter_map(|row| row.item.client_message_id.clone())
            .collect();
        Self { unconfirmed }
    }

    /// Whether `row` ends the turn of such a start and names no turn of the
    /// provider's: Dure's own end, which says nothing of how the provider
    /// ended it.
    pub(crate) fn closed_by(&self, row: &AgentTimelineRowV1) -> bool {
        row.item.provider_message_id.is_none()
            && matches!(
                row.item.body,
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::TurnCompleted
                        | AgentTimelineLifecycleStateV1::TurnFailed
                        | AgentTimelineLifecycleStateV1::TurnCanceled,
                    ..
                }
            )
            && row
                .item
                .client_message_id
                .as_ref()
                .is_some_and(|id| self.unconfirmed.contains(id))
    }

    /// The starts the provider may still answer for: the lost ones among
    /// `rows`, and the one whose turn is `open`, which a backend that ended
    /// may have left unanswered.
    pub(crate) fn unanswered(
        &self,
        rows: &[AgentTimelineRowV1],
        open: Option<&AgentTimelineActiveTurnV1>,
    ) -> BTreeSet<AgentClientMessageIdV1> {
        rows.iter()
            .filter(|row| self.closed_by(row))
            .filter_map(|row| row.item.client_message_id.clone())
            .chain(open.map(|turn| turn.client_message_id.clone()))
            .collect()
    }
}

/// Says that the provider has the message of the start `client_message_id`.
/// It follows what the provider ended of that turn, so the store opens the
/// turn again only while the provider runs it.
pub(crate) fn accept_input(
    client_message_id: AgentClientMessageIdV1,
) -> Result<AgentTimelineMutationV1, Error> {
    Ok(AgentTimelineMutationV1::AcceptInput {
        client_message_id,
        accepted_at_ms: now_ms()?,
    })
}

pub(crate) fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
pub(crate) fn now_ms() -> Result<i64, Error> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|time| i64::try_from(time.as_millis()).ok())
        .ok_or_else(|| protocol_error("clock unavailable"))
}
pub(crate) fn store_error(error: impl std::fmt::Display) -> Error {
    Error::new("provider_timeline_unavailable", error.to_string())
}
pub(crate) fn protocol_error(detail: impl Into<String>) -> Error {
    Error::new("provider_protocol_invalid", detail)
}

pub(crate) fn evidence_value(
    row: &AgentTimelineRowV1,
    namespace: &str,
    kind: &str,
) -> Option<Value> {
    match &row.item.body {
        AgentTimelineItemBodyV1::ProviderEvidence {
            namespace: actual,
            kind: actual_kind,
            value,
        } if actual == namespace && actual_kind == kind => Some(value.clone()),
        _ => None,
    }
}
