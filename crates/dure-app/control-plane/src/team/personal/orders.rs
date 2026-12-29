//! Before #4086 an agent's order and the person's first message were
//! stored alike. Project only the person's authorized answers. In particular,
//! replay, delivery, signatures and access checks keep their original facts.
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

use dure_team::conversation::{Message, dm_parties};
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
    retry: Option<(Instant, Duration)>,
}

struct Order {
    child: PrincipalId,
    lead: Party,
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
            let order = found.by_dm.entry(m.conversation).or_insert_with(|| {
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
            && self
                .orders
                .lock()
                .by_dm
                .get(dm)
                .is_some_and(|order| order.report(seq))
    }

    /// Check the candidates from one answer in one read. When project_orders
    /// could not identify orders, offer no replies to an uncertain audience.
    pub(crate) async fn direct_to_person(
        &self,
        candidates: Vec<(ResourceId, PrincipalId, u64)>,
    ) -> BTreeSet<ResourceId> {
        if candidates.is_empty() || !self.orders.ready.initialized() {
            return BTreeSet::new();
        }
        let person = self.person.clone();
        let orders = Arc::clone(&self.orders);
        self.look(move |facts| {
            candidates
                .into_iter()
                .filter_map(|(place, author, seq)| {
                    if orders
                        .lock()
                        .by_dm
                        .get(&place)
                        .is_some_and(|o| seq == 1 || o.report(seq))
                    {
                        return None;
                    }
                    if facts.principal(&author)?.owner.as_ref() != Some(&person) {
                        return None;
                    }
                    let direct = facts.dm_between(&dm_parties(&person, &author))?;
                    (direct == place).then_some(place)
                })
                .collect()
        })
        .await
        .unwrap_or_default()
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
                    row.unread -= order
                        .not_theirs(newest.seq, row.last_read_seq)
                        .min(row.unread);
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
                        let last = row.conversation.last_seq;
                        row.unread -= order.not_theirs(last, row.last_read_seq).min(row.unread);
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
    fn report(&self, seq: u64) -> bool {
        self.reports.contains(&seq) && self.joined.is_none_or(|joined| seq < joined)
    }

    /// How many messages after `read`, up to `last`, are not for the person
    /// to read: the lead's order, and each report to it. A notice between
    /// the two stays unread until they open the conversation, which alone
    /// advances its real read mark.
    fn not_theirs(&self, last: u64, read: u64) -> u64 {
        let order = u64::from(read == 0 && last > 0);
        let after = read.max(1) + 1;
        if last < after {
            return order;
        }
        order + self.reports.range(after..=last).count() as u64
    }
}
