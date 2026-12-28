//! A lead hears once per login and limit window, while it has a live
//! child there that recovery cannot move. Read the same snapshots whether
//! the backend or the app beside it collects them.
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
/// Provider reset timestamps can drift by a few seconds or minutes inside one
/// window; treat resets within this tolerance of a kept reading as the same
/// window, and keep the receipt that much past the reset so drift at the end
/// of the window does not warn again.
const RESET_DRIFT_MS: i64 = 10 * 60 * 1000;

fn same_window(kept_until: i64, reset_ms: Option<i64>) -> bool {
    match reset_ms {
        Some(reset) => {
            let kept_reset = kept_until.saturating_sub(RESET_DRIFT_MS);
            reset.abs_diff(kept_reset) <= RESET_DRIFT_MS as u64
        }
        None => true,
    }
}

pub(super) async fn follow(state: &ServiceState, mut closing: watch::Receiver<bool>) {
    // A refresh may come from the app. Recheck on the catalog cadence
    // even when no provider's collection schedule runs here.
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

fn warning_windows<'a>(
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

// A pin belongs to one agent. The target pool depends on its login, model
// and terminal setup, so only inspect it once for those children per pass.
type Targets = BTreeMap<(Option<String>, bool), bool>;

// Use the same eligibility and pool exclusions as recovery's check_target.
// A failed lookup is not evidence that the agent will stay.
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
    let model = selected.model.as_ref().map(|m| m.as_str());
    let terminal = selected.interaction_profile == AgentInteractionProfileV1::NativeCli;
    let key = (model.map(str::to_owned), terminal);
    if let Some(available) = targets.get(&key) {
        return Some(!available);
    }
    let policy = state
        .store
        .provider_recovery_policy(provider)
        .await
        .ok()??;
    let source = &selected.execution_profile;
    let mut pool = observe_pool(state, &policy, source, model, now, terminal)
        .await
        .ok()?;
    pool.set_aside.unusable.extend(pool.listed_signed_out);
    let available = state
        .store
        .recovery_has_target(&policy, source, pool.set_aside, now)
        .await
        .ok()?;
    targets.insert(key, available);
    Some(!available)
}

struct Notice {
    lead: ChildParent,
    provider: ProviderIdV1,
    login: AgentExecutionProfileV1,
    kind: &'static str,
    scope: Option<String>,
    window: UsageWindowV1,
    children: Vec<String>,
}

fn label(name: &str) -> String {
    shown_name(&redact(name).text)
}

impl Notice {
    fn include(&mut self, lead: &ChildParent, name: &str) {
        // Runs of the same agent can differ in whether they recorded its session.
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

    fn message(&self, id: &str, name: Option<String>) -> InboxMessage {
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

    async fn deliver(&self, state: &ServiceState, id: &str) -> bool {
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
        inbox.deliver(state, self.message(id, name)).await.is_ok()
    }
}

pub(crate) async fn check(state: &ServiceState, now: i64) {
    if state.run_links.refresh(state).await.is_err() {
        return;
    }
    let parents: BTreeMap<_, _> = state
        .run_links
        .since(0)
        .0
        .into_iter()
        .filter_map(|link| {
            let LinkedParent::Here(parent) = link.parent else {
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
        // Keep the reset out of the receipt ID so small provider timestamp
        // jitter does not re-warn for the same window; tie the inbox message
        // ID to the first reading's reset (or capture time when unknown).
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
        if notice.deliver(state, &message_id).await {
            sent.insert(id, until);
        }
    }
    sent.save().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_provider_profile::login_usage::{GroupUsageWindowV1, ModelUsageWindowV1};

    #[test]
    fn the_notice_bounds_the_list_and_does_not_expose_login_identifiers() {
        let lead = ChildParent::Agent {
            agent_id: dure_app::AgentIdV1::new("lead").unwrap(),
            session: None,
        };
        let mut notice = Notice {
            lead: lead.clone(),
            provider: ProviderIdV1::new("codex").unwrap(),
            login: AgentExecutionProfileV1::CredentialReference {
                reference_id: "internal-reference".into(),
                credential_generation: Some("internal-generation".into()),
            },
            kind: "weekly",
            scope: Some("Gemini Models".into()),
            window: UsageWindowV1 {
                used_percent: 81.5,
                captured_at_ms: 1,
                resets_at_ms: None,
            },
            children: (1..=10).map(|i| format!("worker-{i}")).collect(),
        };
        notice.include(&lead, "worker-2");
        assert_eq!(notice.children.len(), 10);
        let body = notice
            .message("notice", Some("internal-reference".into()))
            .markdown;
        assert!(body.contains("81.5%") && body.contains("weekly limit for Gemini Models"));
        assert!(body.contains("worker-8") && body.contains("and 2 more"));
        assert!(!body.contains("worker-9") && !body.contains("resets at"));
        assert!(!body.contains("internal-"));
    }

    #[test]
    fn the_threshold_is_per_current_window_and_selected_model() {
        let window = UsageWindowV1 {
            used_percent: 80.0,
            captured_at_ms: 1,
            resets_at_ms: Some(10),
        };
        let mut login = ProviderLoginObservationV1::default();
        login.usage.five_hour = Some(UsageWindowV1 {
            used_percent: 79.99,
            ..window
        });
        login.usage.weekly = Some(window);
        login.usage.group_windows.push(GroupUsageWindowV1 {
            group: "Gemini Models".into(),
            window: "weekly".into(),
            usage: window,
        });
        login.usage.model_weekly.push(ModelUsageWindowV1 {
            model: "Fable".into(),
            window,
        });
        let gemini = Some("gemini-4-neon");
        assert_eq!(
            warning_windows(&login, gemini, 2).collect::<Vec<_>>(),
            [
                ("weekly", None, window),
                ("weekly", Some(("group", "Gemini Models")), window)
            ]
        );
        assert_eq!(
            warning_windows(&login, Some("fable"), 2).last(),
            Some(("weekly", Some(("model", "Fable")), window))
        );
        assert_eq!(warning_windows(&login, None, 2).count(), 1);
        assert_eq!(warning_windows(&login, gemini, 10).count(), 0);
        login.usage.weekly = Some(UsageWindowV1 {
            resets_at_ms: None,
            ..window
        });
        assert_eq!(warning_windows(&login, None, 10).count(), 1);
        login.pay_by_use = true;
        assert_eq!(warning_windows(&login, gemini, 2).count(), 0);
        login.pay_by_use = false;
        login.usage.paid_usage = true;
        assert_eq!(warning_windows(&login, gemini, 2).count(), 0);
    }
}
