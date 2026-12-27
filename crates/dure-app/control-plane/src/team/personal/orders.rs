//! Before #4086 an agent's order and the person's first message were
//! stored alike. Project only the person's authorized answers. In particular,
//! replay, delivery, signatures and access checks keep their original facts.
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

use dure_team::conversation::Message;
use dure_team::host::{Answer, Change, Event, Party};
use dure_team::id::{AgentRef, HomeId, PrincipalId, PrincipalKind, ResourceId};
use tokio::sync::OnceCell;
use tokio::time::{Duration, Instant};

use super::replies::automatic_reply_to;
use super::{Home, Opened, PersonalError, WorkStep, record_work_failed};
use crate::{ServiceState, agent_start};

#[derive(Default)]
pub(super) struct Orders {
    ready: OnceCell<()>,
    index: Mutex<Index>,
}

#[derive(Default)]
struct Index {
    by_dm: HashMap<ResourceId, Order>,
    /// A start awaiting delivery can still need login or folder approval.
    held: HashMap<String, ResourceId>,
    retry: Option<(Instant, Duration)>,
}

struct Order {
    child: PrincipalId,
    lead: Party,
    waiting: bool,
    /// Replies to the lead can follow a notice for the person.
    reports: BTreeSet<u64>,
    /// Invalidate open timelines on every client when the person joins.
    joined: Option<u64>,
}

impl Orders {
    fn lock(&self) -> MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// The store calls this after commit, on the same thread as the snapshot.
    pub(super) fn changed(&self, change: &Change) {
        match change {
            Change::AppendMessage(message) => {
                let mut orders = self.lock();
                let Some(order) = orders.by_dm.get_mut(&message.conversation) else {
                    return;
                };
                if message.author != order.child {
                    order.joined.get_or_insert(message.seq);
                } else if message.ask.is_none()
                    && message.answers.is_none()
                    && message.signed.is_none()
                    && automatic_reply_to(&message.client_id) == Some(1)
                {
                    order.reports.insert(message.seq);
                }
            }
            Change::SettleDelivery { id, .. } if agent_start::is_note_delivery(id) => {
                let mut index = self.lock();
                if let Some(dm) = index.held.remove(id.as_str())
                    && let Some(order) = index.by_dm.get_mut(&dm)
                {
                    order.waiting = false;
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
                self.lock().by_dm.remove(conversation);
            }
            _ => {}
        }
    }
}

impl Home<'_> {
    fn read_orders(&self, runs: Vec<dure_app_sqlite::RunParentage>) -> Index {
        let mut parents = HashMap::new();
        for run in &runs {
            if let Some(parent) = agent_start::order_parent(run) {
                parents.insert(
                    format!("start-{}", run.operation_id.as_str()),
                    (run, parent),
                );
            }
        }
        let mut found = Index::default();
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
            let order = found.by_dm.entry(m.conversation).or_insert_with_key(|dm| {
                if m.held {
                    found.held.insert(m.start.to_string(), dm.clone());
                }
                // A parent on another computer has no principal here.
                // Never resolve its ID against a local agent. Where we
                // lack a principal use a display identity just for this
                // start, outside the namespace of issued principals.
                let agent_id = run
                    .request
                    .parent_client
                    .is_none()
                    .then(|| AgentRef::new(parent.as_str()).ok())
                    .flatten();
                let principal = agent_id.as_ref().and_then(|agent| {
                    local
                        .entry(agent.clone())
                        .or_insert_with(|| self.facts.agent_principal(self.home, agent))
                        .clone()
                });
                let lead = Party {
                    principal: principal.unwrap_or_else(|| {
                        PrincipalId::new(m.start.as_str())
                            .expect("client IDs are valid principal IDs")
                    }),
                    kind: PrincipalKind::new(PrincipalKind::AGENT)
                        .expect("agent is a principal kind"),
                    name: None,
                    agent_id,
                    here: None,
                    provider: None,
                    project: None,
                };
                Order {
                    child: m.principal,
                    lead,
                    waiting: m.held,
                    reports: BTreeSet::new(),
                    joined: None,
                }
            });
            if m.seq > 1 && !m.question && automatic_reply_to(&m.client_id) == Some(1) {
                order.reports.insert(m.seq);
            }
        }
        found
    }
}

impl Opened {
    /// One bulk read of each store per hosting, on demand. Never run a
    /// migration at startup or look up a Run for each conversation listed.
    async fn load_orders(&self, state: &ServiceState, home: &HomeId) -> Result<(), PersonalError> {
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
    }

    /// Serialize both the read and its retry decision. A failed optional
    /// lookup leaves all callers on the original personal facts.
    async fn orders_ready(&self, state: &ServiceState, home: &HomeId) -> bool {
        self.orders
            .ready
            .get_or_try_init(|| async {
                let retry = self.orders.lock().retry;
                if retry.is_some_and(|(after, _)| Instant::now() < after) {
                    return Err(());
                }
                if let Err(error) = self.load_orders(state, home).await {
                    let delay = retry.map_or(Duration::from_secs(1), |(_, last)| {
                        (last * 2).min(Duration::from_secs(60))
                    });
                    self.orders.lock().retry = Some((Instant::now() + delay, delay));
                    record_work_failed(WorkStep::ReadOrders, None, &error);
                    return Err(());
                }
                Ok(())
            })
            .await
            .is_ok()
    }

    pub(crate) async fn order_report(
        &self,
        state: &ServiceState,
        home: &HomeId,
        dm: &ResourceId,
        seq: u64,
    ) -> bool {
        self.orders_ready(state, home).await
            && self.orders.lock().by_dm.get(dm).is_some_and(|order| {
                order.reports.contains(&seq) && order.joined.is_none_or(|joined| seq < joined)
            })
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
        if !self.orders_ready(state, home).await {
            return;
        }
        let index = self.orders.lock();
        let orders = &index.by_dm;
        if orders.is_empty() {
            return;
        }
        // Released desktops use the reader's waiting message to surface
        // a failed start. Preserve it until the journal settles delivery.
        let active = |dm: &ResourceId| {
            orders
                .get(dm)
                .filter(|order| order.joined.is_none() && (phone || !order.waiting))
        };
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
                    row.unread = order.unread(newest.seq, row.last_read_seq);
                    // Desktop DMs have exactly one other party. Their preview
                    // only distinguishes "You" from that party. The phone
                    // also needs the lead to recognize the timeline speaker.
                    if newest.seq == 1 {
                        newest.author = if phone {
                            order.lead.principal.clone()
                        } else {
                            order.child.clone()
                        };
                    }
                    if phone {
                        row.with.push(order.lead.clone());
                    }
                }
            }
            Answer::Conversations { items, .. } => {
                for row in items {
                    if let Some(order) = active(&row.conversation.id) {
                        row.unread = order.unread(row.conversation.last_seq, row.last_read_seq);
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
                            // Older clients recalculate unread from the mark
                            // on every post. Refresh their counts as well.
                            watch.gap |=
                                order.joined.is_none() || order.joined == Some(message.seq);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

impl Order {
    /// Only opening the conversation should advance its real read mark.
    fn unread(&self, last: u64, read: u64) -> u64 {
        let read = read.max(1);
        if last <= read {
            return 0;
        }
        // Exclude the lead's reports individually. A notice between the
        // order and a delayed report stays unread until the person reads it.
        last - read - self.reports.range(read + 1..=last).count() as u64
    }
}
