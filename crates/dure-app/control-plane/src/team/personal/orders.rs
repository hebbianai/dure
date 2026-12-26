//! Before #4086 an agent's order and the person's first message were
//! stored alike. Project only the person's authorized answers. In particular,
//! replay, delivery, signatures and access checks keep their original facts.
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

use dure_team::conversation::Message;
use dure_team::host::{Answer, Change, Event, Party};
use dure_team::id::{AgentRef, HomeId, PrincipalId, PrincipalKind, ResourceId};
use tokio::sync::OnceCell;

use super::replies::automatic_reply_to;
use super::{Home, Opened, PersonalError};
use crate::{ServiceState, agent_start};

#[derive(Default)]
pub(super) struct Orders {
    ready: OnceCell<()>,
    by_dm: Mutex<HashMap<ResourceId, Order>>,
}

struct Order {
    child: PrincipalId,
    lead: Party,
    /// The uninterrupted prefix of the order and its automatic replies.
    through: u64,
    /// Invalidate open timelines on every client when the person joins.
    joined: Option<u64>,
}

impl Orders {
    fn lock(&self) -> MutexGuard<'_, HashMap<ResourceId, Order>> {
        self.by_dm.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// The store calls this after commit, on the same thread as the snapshot.
    pub(super) fn changed(&self, change: &Change) {
        match change {
            Change::AppendMessage(message) => {
                let mut orders = self.lock();
                let Some(order) = orders.get_mut(&message.conversation) else {
                    return;
                };
                if message.author != order.child {
                    order.joined.get_or_insert(message.seq);
                } else if message.seq == order.through + 1
                    && message.ask.is_none()
                    && message.answers.is_none()
                    && message.signed.is_none()
                    && automatic_reply_to(&message.client_id) == Some(1)
                {
                    order.through = message.seq;
                }
            }
            Change::EditMessage {
                conversation,
                seq: 1,
                ..
            }
            | Change::DeleteMessage {
                conversation,
                seq: 1,
                ..
            }
            | Change::Purge { conversation, .. } => {
                self.lock().remove(conversation);
            }
            _ => {}
        }
    }
}

impl Home<'_> {
    fn read_orders(&self, runs: Vec<dure_app_sqlite::RunParentage>) -> HashMap<ResourceId, Order> {
        let mut parents = HashMap::new();
        for run in &runs {
            if let Some(parent) = agent_start::order_parent(run) {
                parents.insert(
                    format!("start-{}", run.operation_id.as_str()),
                    (run, parent),
                );
            }
        }
        let mut found = HashMap::new();
        if parents.is_empty() {
            return found;
        }
        let mut local = HashMap::new();
        for m in self.records.start_messages(self.person, self.home) {
            let Some(&(run, parent)) = parents.get(m.start.as_str()) else {
                continue;
            };
            if run.agent_id.as_str() != m.agent.as_str() {
                continue;
            }
            let order = found.entry(m.conversation).or_insert_with(|| {
                // A parent on another computer has no principal here.
                // Never resolve its ID against a local agent. Where we
                // lack a principal use a display identity just for this
                // start, outside the namespace of issued principals.
                let mut lead = Party {
                    principal: PrincipalId::new(m.start.as_str())
                        .expect("client IDs are valid principal IDs"),
                    kind: PrincipalKind::new(PrincipalKind::AGENT)
                        .expect("agent is a principal kind"),
                    name: Some(parent.as_str().to_owned()),
                    agent_id: None,
                    here: None,
                };
                if run.request.parent_client.is_none()
                    && let Some((principal, name)) = local.entry(parent).or_insert_with(|| {
                        let agent = AgentRef::new(parent.as_str()).ok()?;
                        let principal = self.facts.agent_principal(self.home, &agent)?;
                        Some((principal, self.records.name(&agent)))
                    })
                {
                    lead.principal = principal.clone();
                    if name.is_some() {
                        lead.name = name.clone();
                    }
                }
                Order {
                    child: m.principal,
                    lead,
                    through: m.last_seq,
                    joined: None,
                }
            });
            if m.seq > 1 && (m.question || automatic_reply_to(&m.client_id) != Some(1)) {
                order.through = order.through.min(m.seq - 1);
            }
        }
        found
    }
}

impl Opened {
    /// One bulk read of each store per hosting, on demand. Never run a
    /// migration at startup or look up a Run for each conversation listed.
    async fn orders(&self, state: &ServiceState, home: &HomeId) -> Result<(), PersonalError> {
        self.orders
            .ready
            .get_or_try_init(|| async {
                let runs = state
                    .store
                    .parented_runs()
                    .await
                    .map_err(|error| PersonalError::Unavailable(error.to_string()))?;
                if runs.is_empty() {
                    return Ok(());
                }
                let orders = Arc::clone(&self.orders);
                self.at_home(home, BTreeSet::new(), move |here| {
                    let found = here.read_orders(runs);
                    *orders.lock() = found;
                })
                .await
            })
            .await
            .map(|_| ())
    }

    pub(crate) async fn order_report(
        &self,
        state: &ServiceState,
        home: &HomeId,
        dm: &ResourceId,
        seq: u64,
    ) -> Result<bool, PersonalError> {
        self.orders(state, home).await?;
        Ok(self
            .orders
            .lock()
            .get(dm)
            .is_some_and(|order| order.joined.is_none() && seq <= order.through))
    }

    pub(crate) async fn project_orders(
        &self,
        state: &ServiceState,
        home: &HomeId,
        answer: &mut Answer,
        phone: bool,
    ) {
        match answer {
            Answer::Recent(_)
            | Answer::Conversations { .. }
            | Answer::Messages(_)
            | Answer::Found(_) => {}
            Answer::Watched(watch) if !watch.events.is_empty() => {}
            _ => return,
        }
        if self.orders(state, home).await.is_err() {
            return;
        }
        let orders = self.orders.lock();
        if orders.is_empty() {
            return;
        }
        let active = |dm: &ResourceId| orders.get(dm).filter(|order| order.joined.is_none());
        let show = |message: &mut Message| {
            if message.seq == 1
                && let Some(order) = active(&message.conversation)
            {
                message.author = order.lead.principal.clone();
            }
        };
        match answer {
            Answer::Recent(page) => {
                for row in &mut page.items {
                    let Some(order) = active(&row.conversation) else {
                        continue;
                    };
                    let Some(newest) = &mut row.newest else {
                        continue;
                    };
                    order.count(newest.seq, &mut row.last_read_seq, &mut row.unread);
                    if newest.seq == 1 {
                        newest.author = order.lead.principal.clone();
                    }
                    // The phone recognizes speakers by this list. Desktop
                    // uses it for the preview. Keep the DM target first.
                    if phone || newest.seq == 1 {
                        row.with.push(order.lead.clone());
                    }
                }
            }
            Answer::Conversations { items, .. } => {
                for row in items {
                    if let Some(order) = active(&row.conversation.id) {
                        order.count(
                            row.conversation.last_seq,
                            &mut row.last_read_seq,
                            &mut row.unread,
                        );
                    }
                }
            }
            Answer::Messages(page) => page.messages.iter_mut().for_each(show),
            Answer::Found(page) => page.hits.iter_mut().for_each(show),
            Answer::Watched(watch) => {
                for event in &mut watch.events {
                    if let Event::Posted(message)
                    | Event::Edited(message)
                    | Event::Deleted(message) = event
                    {
                        show(message);
                        if let Some(order) = orders.get(&message.conversation) {
                            watch.gap |=
                                message.seq <= order.through || order.joined == Some(message.seq);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

impl Order {
    fn count(&self, last: u64, read: &mut u64, unread: &mut u64) {
        *read = (*read).max(self.through.min(last));
        *unread = last.saturating_sub(*read);
    }
}
