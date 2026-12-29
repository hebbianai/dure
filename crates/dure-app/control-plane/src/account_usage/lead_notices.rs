//! A lead hears once per login and limit window while a live child cannot be moved.
use std::collections::{BTreeMap, btree_map::Entry};

use dure_app::{
    AgentExecutionProfileV1, AgentInteractionBindingV1, AgentInteractionProfileV1,
    AgentRuntimeSelectionV1, ProviderIdV1, ProviderRecoveryStore as _,
};
use dure_provider_profile::login_usage::UsageWindowV1;
use dure_team::redact::redact;
use tokio::sync::watch;

use crate::agent_conversation_outcome::{ConversationOutcome, OUTCOME_TAIL_ROWS, read_tail};
use crate::agent_final_response::inspect_terminal;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, InboxMessageIds};
use crate::agent_recovery::{account_name, moves_at_a_limit, observe_pool, shown_name};
use crate::child_result_delivery::{ChildParent, recipient};
use crate::phone_hub::notice_record::{MAX_IDS, limit_login, opaque};
use crate::provider_login_observation::{
    ProviderLoginObservationV1, ScopedWindow, shown_limit_scope,
};
use crate::run_links::{ChildRuntime, LinkedParent, child_ended, child_runtime};
use crate::{ServiceState, now_ms, utc_minute};

const MAX_CHILDREN: usize = 8;
/// Treat reset jitter within 10 minutes as one window and keep receipts that much past reset.
const RESET_DRIFT_MS: i64 = 10 * 60 * 1000;

fn same_window(kept_until: i64, reset_ms: Option<i64>) -> bool {
    match reset_ms {
        Some(reset) => {
            reset.abs_diff(kept_until.saturating_sub(RESET_DRIFT_MS)) <= RESET_DRIFT_MS as u64
        }
        None => true,
    }
}

pub(super) async fn follow(state: &ServiceState, mut closing: watch::Receiver<bool>) {
    // Recheck on the catalog cadence even when refreshes come from the app.
    let mut interval = tokio::time::interval(super::PACES.catalog);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let checks = async {
        loop {
            interval.tick().await;
            if state.is_mutation_authority()
                && let Ok(now) = now_ms()
            {
                check(state, now).await;
            }
        }
    };
    tokio::select! {
        biased;
        _ = closing.wait_for(|&closed| closed) => {}
        () = checks => {}
    }
}

pub(crate) fn warning_windows<'a>(
    login: &'a ProviderLoginObservationV1,
    model: Option<&'a str>,
    now: i64,
) -> impl Iterator<Item = ScopedWindow<'a>> {
    login
        .scoped_launch_windows(model)
        .filter(move |(kind, _, window)| {
            !login.pay_by_use
                && !login.usage.paid_usage
                && matches!(*kind, "5h" | "weekly")
                && window.used_percent >= 80.0
                && window.captured_at_ms <= now
                && window.resets_at_ms.is_none_or(|at| at > now)
        })
}

async fn chat_alive(state: &ServiceState, binding: &AgentInteractionBindingV1) -> bool {
    read_tail(&state.store, binding, OUTCOME_TAIL_ROWS)
        .await
        .ok()
        .flatten()
        .is_some_and(|page| {
            ConversationOutcome::from_page(&page)
                .provider_exit
                .is_none()
        })
}

async fn still_running(state: &ServiceState, selected: &AgentRuntimeSelectionV1) -> bool {
    let Ok(runtime) = child_runtime(state, &selected.agent_id).await else {
        return false;
    };
    match &runtime {
        ChildRuntime::Terminal(current, authority) if **current == *selected => {
            let Ok(Some(host)) = inspect_terminal(state, current, authority).await else {
                return false;
            };
            !child_ended(&runtime, Some(&host), &state.host_absences)
        }
        ChildRuntime::Chat(binding)
            if binding.provider_id == selected.provider_id
                && binding.execution_profile == selected.execution_profile =>
        {
            chat_alive(state, binding).await
        }
        _ => false,
    }
}

// Cache target-pool checks per (model, terminal, project) within one pass.
type Targets = BTreeMap<(Option<String>, bool, Option<String>), bool>;

// Match recovery's eligibility and pool exclusions; lookup errors stay silent.
async fn will_stay(
    targets: &mut Targets,
    state: &ServiceState,
    selected: &AgentRuntimeSelectionV1,
    now: i64,
) -> Option<bool> {
    let provider = &selected.provider_id;
    if !moves_at_a_limit(state, &selected.agent_id, provider, now).await? {
        return Some(true);
    }
    let (project_set, effective_policy) =
        crate::project_accounts::effective_recovery_policy_for_agent(
            state,
            &selected.agent_id,
            provider,
            now,
        )
        .await
        .ok()?;
    let model = selected.model.as_ref().map(|m| m.as_str());
    let terminal = selected.interaction_profile == AgentInteractionProfileV1::NativeCli;
    let project_key = if project_set.is_restricted() {
        crate::project_accounts::project_id_for_agent(state, &selected.agent_id)
            .await
            .ok()
            .flatten()
            .map(|id| id.as_str().to_owned())
    } else {
        None
    };
    // Cross-project helpers carry an intersected set beyond a single project;
    // do not share their cache entry with single-project agents.
    let cacheable = project_set
        .restrictions()
        .is_none_or(|sets| sets.len() <= 1);
    let key = (model.map(str::to_owned), terminal, project_key);
    if cacheable && let Some(available) = targets.get(&key) {
        return Some(!available);
    }
    let policy = match effective_policy {
        Some(policy) => policy,
        None if project_set.is_restricted() => return Some(true),
        None => state
            .store
            .provider_recovery_policy(provider)
            .await
            .ok()??,
    };
    let source = &selected.execution_profile;
    let mut pool = observe_pool(
        state,
        &policy,
        (&policy, source),
        model,
        now,
        terminal,
        &project_set,
    )
    .await
    .ok()?;
    pool.set_aside.unusable.extend(pool.listed_signed_out);
    let available = state
        .store
        .recovery_has_target(&policy, source, pool.set_aside, now)
        .await
        .ok()?;
    if cacheable {
        targets.insert(key, available);
    }
    Some(!available)
}

pub(crate) struct Notice {
    pub(crate) lead: ChildParent,
    pub(crate) provider: ProviderIdV1,
    pub(crate) login: AgentExecutionProfileV1,
    pub(crate) kind: &'static str,
    pub(crate) scope: Option<String>,
    pub(crate) window: UsageWindowV1,
    pub(crate) children: Vec<String>,
}

fn label(name: &str) -> String {
    shown_name(&redact(name).text)
}

impl Notice {
    pub(crate) fn include(&mut self, lead: &ChildParent, name: &str) {
        // Runs of one agent may differ in whether they recorded a session.
        if let (
            ChildParent::Agent { session, .. },
            ChildParent::Agent {
                session: fallback, ..
            },
        ) = (&mut self.lead, lead)
            && session.is_none()
        {
            session.clone_from(fallback);
        }
        if !self.children.iter().any(|child| child == name) {
            self.children.push(name.into());
        }
    }

    pub(crate) fn message(&self, id: &str, name: Option<String>) -> InboxMessage {
        let account = match &self.login {
            AgentExecutionProfileV1::ProviderDefault => "default login".to_string(),
            _ => name
                .filter(|n| Some(n.as_str()) != self.login.reference_id())
                .map(|name| format!("login \"{}\"", label(&name)))
                .unwrap_or_else(|| "registered login".to_string()),
        };
        let kind = if self.kind == "5h" {
            "5-hour"
        } else {
            "weekly"
        };
        let scope = self
            .scope
            .as_ref()
            .map_or_else(String::new, |scope| format!(" for {}", label(scope)));
        let reset = self.window.resets_at_ms.map_or_else(String::new, |at| {
            format!(" It resets at {}.", utc_minute(at))
        });
        let mut agents = self
            .children
            .iter()
            .take(MAX_CHILDREN)
            .map(|name| format!("\"{}\"", label(name)))
            .collect::<Vec<_>>()
            .join(", ");
        if self.children.len() > MAX_CHILDREN {
            agents += &format!(" and {} more", self.children.len() - MAX_CHILDREN);
        }
        let markdown = format!(
            "The {} {} has used {}% of its {kind} limit{scope}.{reset} \
             Your agents using it include {agents}. Automatic recovery will not move them to another login.",
            self.provider.as_str(),
            account,
            self.window.used_percent
        );
        InboxMessage {
            ids: InboxMessageIds {
                interaction_id: format!("message.lead-limit.{id}"),
                input_id: format!("lead-limit-{id}"),
            },
            title: "A login is nearing its usage limit".into(),
            markdown,
            from: None,
            hearing: Hearing::NextStep,
            chat_notice: None,
        }
    }

    async fn deliver(
        &self,
        state: &ServiceState,
        id: &str,
        routes: &crate::run_links::NoticeParents,
    ) -> bool {
        let Ok(Some(inbox)) = AgentInbox::of(state, &self.lead).await else {
            return false;
        };
        if let AgentInbox::Conversation(binding) = &inbox
            && (!matches!(child_runtime(state, &binding.agent_id).await, Ok(ChildRuntime::Chat(current)) if &current == binding)
                || !chat_alive(state, binding).await)
        {
            return false;
        }
        let Ok(name) = account_name(&state.store, &self.provider, &self.login).await else {
            return false;
        };
        let Some(_delivery) = routes.try_delivery(state).await else {
            return false;
        };
        inbox.deliver(state, self.message(id, name)).await.is_ok()
    }
}

pub(crate) async fn check(state: &ServiceState, now: i64) {
    if state.run_links.refresh(state).await.is_err() {
        return;
    }
    let Ok(routes) = crate::run_links::NoticeParents::read(&state.store).await else {
        return;
    };
    let parents: BTreeMap<_, _> = state
        .run_links
        .since(0)
        .0
        .into_iter()
        .filter_map(|link| {
            let LinkedParent::Here(parent) = routes.current(&link.agent_id, &link.parent) else {
                return None;
            };
            Some((link.agent_id, parent))
        })
        .collect();
    if parents.is_empty() {
        return;
    }
    let Ok(assignments) = state.store.active_login_agents().await else {
        return;
    };
    let mut readings = BTreeMap::new();
    let mut pending = BTreeMap::new();
    let mut sent = state.account_usage.lead_limits.open(now).await;
    for (selected, name) in &assignments {
        let child = &selected.agent_id;
        let Some(parent) = parents.get(child) else {
            continue;
        };
        let provider = &selected.provider_id;
        let login = &selected.execution_profile;
        let key = (provider, limit_login(login));
        let (reading, targets) = match readings.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert((
                state
                    .credential_profiles
                    .observe_profile_login(provider, login, now)
                    .await,
                Targets::default(),
            )),
        };
        let Some(reading) = reading else { continue };
        let model = selected.model.as_ref().map(|model| model.as_str());
        let mut windows = warning_windows(reading, model, now).peekable();
        if windows.peek().is_none() {
            continue;
        }
        let Ok((lead, _)) = recipient(state, child, parent).await else {
            continue;
        };
        let unsent: Vec<_> = windows
            .filter_map(|(kind, scope, window)| {
                let slot = (&key, kind, scope);
                let id = match &lead {
                    ChildParent::Agent { agent_id, .. } => opaque(&(("agent", agent_id), slot)),
                    ChildParent::Session(session) => opaque(&(
                        ("session", &session.workspace_id, &session.session_id),
                        slot,
                    )),
                };
                let already_sent = sent
                    .get(&id)
                    .copied()
                    .is_some_and(|kept| same_window(kept, window.resets_at_ms));
                (!already_sent).then_some((id, kind, scope, window))
            })
            .collect();
        if unsent.is_empty()
            || will_stay(targets, state, selected, now).await != Some(true)
            || !still_running(state, selected).await
        {
            continue;
        }
        for (id, kind, scope, window) in unsent {
            let notice = pending.entry(id).or_insert_with(|| Notice {
                lead: lead.clone(),
                provider: provider.clone(),
                login: login.clone(),
                kind,
                scope: scope.map(|(_, name)| {
                    shown_limit_scope(name.into()).unwrap_or_else(|| "this model".into())
                }),
                window,
                children: Vec::new(),
            });
            notice.include(&lead, super::by_agent::agent_name(child.as_str(), name));
        }
    }
    for (id, notice) in pending {
        if !sent.contains_key(&id) && sent.len() >= MAX_IDS {
            break;
        }
        // Leave reset out of the receipt ID so jitter never warns twice; tie
        // the inbox ID to the first reading's reset (or capture time if none).
        let (message_id, until) = match notice.window.resets_at_ms {
            Some(reset) => (opaque(&(&id, reset)), reset.saturating_add(RESET_DRIFT_MS)),
            None => {
                let length = if notice.kind == "5h" {
                    5 * 60 * 60 * 1000
                } else {
                    dure_app::ProviderAccountWeekV1::LENGTH_MS
                };
                (
                    opaque(&(&id, notice.window.captured_at_ms)),
                    now.saturating_add(length),
                )
            }
        };
        if notice.deliver(state, &message_id, &routes).await {
            sent.insert(id, until);
        }
    }
    sent.save().await;
}
