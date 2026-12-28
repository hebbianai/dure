//! Claude Chat in-place model/effort confirmation evidence (#2718).

use std::collections::BTreeMap;
use std::sync::{Mutex as SyncMutex, MutexGuard, PoisonError};

use dure_app::{
    AgentProviderMessageIdV1, AgentSpawnEffortSelectionV1, AgentTimelineItemBodyV1 as Body,
    AgentTimelineLifecycleStateV1 as Lifecycle, AgentTimelineMessageRoleV1 as Role,
    AgentTimelineRowV1, ProviderIdV1,
};
use dure_provider_adapter::native_provider_effort_level;
use dure_provider_profile::transcript::ProviderSessionSettings;
use serde_json::{Map, Value, json};

use crate::agent_turn_model::{
    CLAUDE_MODEL_FAMILIES, is_claude_dated_release, split_model_window_suffix,
};

/// Distinct from `turn_settings` (Codex) so older desktop clients never
/// misread Claude aliases or hide context usage (#2718).
pub(super) const TURN_SETTINGS_EVIDENCE_KIND: &str = "session_turn_settings";

pub(super) fn evidence_value(phase: &str, settings: &ProviderSessionSettings) -> Value {
    json!({ "phase": phase, "model": settings.model, "effort": settings.effort })
}

fn from_payload(p: &Map<String, Value>) -> ProviderSessionSettings {
    ProviderSessionSettings {
        model: str_field(p.get("model")),
        effort: str_field(p.get("effort")),
    }
}

fn is_named(s: &ProviderSessionSettings) -> bool {
    s.model.is_some() || s.effort.is_some()
}

fn differs(
    ran: &ProviderSessionSettings,
    want: &ProviderSessionSettings,
    aliases: &BTreeMap<String, String>,
) -> bool {
    want.model.as_deref().is_some_and(|m| {
        ran.model
            .as_deref()
            .is_none_or(|r| !same_model(m, r, aliases))
    }) || want
        .effort
        .as_deref()
        .is_some_and(|e| ran.effort.as_deref().is_none_or(|r| !same_effort(e, r)))
}

fn resolve(value: &str, aliases: &BTreeMap<String, String>) -> String {
    if let Some(r) = aliases.get(value) {
        return r.clone();
    }
    let (base, suffix) = split_model_window_suffix(value);
    if !suffix.is_empty()
        && let Some(r) = aliases.get(base)
    {
        return format!("{}{suffix}", split_model_window_suffix(r).0);
    }
    value.to_owned()
}

fn same_model(selected: &str, ran: &str, aliases: &BTreeMap<String, String>) -> bool {
    if selected == ran {
        return true;
    }
    let (sel, obs) = (resolve(selected, aliases), resolve(ran, aliases));
    if sel == obs {
        return true;
    }
    let ((sb, ss), (ob, os)) = (
        split_model_window_suffix(&sel),
        split_model_window_suffix(&obs),
    );
    let fam = |a: &str, c: &str| {
        CLAUDE_MODEL_FAMILIES.contains(&a)
            && c.starts_with("claude-")
            && c.split('-').any(|p| p == a)
    };
    if ss != os {
        return (ss.is_empty() && fam(sb, ob)) || (os.is_empty() && fam(ob, sb));
    }
    sb == ob
        || fam(sb, ob)
        || fam(ob, sb)
        || is_claude_dated_release(sb, ob)
        || is_claude_dated_release(ob, sb)
}

fn same_effort(selected: &str, ran: &str) -> bool {
    selected == ran || effort_level(selected) == effort_level(ran)
}

fn effort_level(effort: &str) -> String {
    match (
        ProviderIdV1::new("claude"),
        AgentSpawnEffortSelectionV1::parse(effort),
    ) {
        (Ok(p), Ok(e)) => native_provider_effort_level(&p, &e).to_owned(),
        _ => effort.to_owned(),
    }
}

fn parse_aliases(p: &Map<String, Value>) -> Option<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for entry in p.get("models")?.as_array()? {
        if let Some(o) = entry.as_object()
            && let (Some(v), Some(r)) =
                (str_field(o.get("value")), str_field(o.get("resolvedModel")))
        {
            out.insert(v, r);
        }
    }
    Some(out)
}

fn str_field(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn is_real_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with("result-")
}

fn locked<T>(m: &SyncMutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Default)]
struct State {
    enabled: bool,
    needs_hydration: bool,
    unconfirmed: bool,
    ids: Vec<String>,
    last_ran: Option<ProviderSessionSettings>,
    aliases: BTreeMap<String, String>,
    session_id: Option<String>,
}

pub(super) struct TurnSettingsPlan {
    pub(super) evidence: Option<(&'static str, ProviderSessionSettings)>,
    next: Option<State>,
}

impl TurnSettingsPlan {
    pub(super) fn apply(self, tracker: &ClaudeTurnSettingsTracker) {
        if let Some(next) = self.next {
            *locked(&tracker.state) = next;
        }
    }
}

#[derive(Default)]
pub(super) struct ClaudeTurnSettingsTracker {
    state: SyncMutex<State>,
}

impl ClaudeTurnSettingsTracker {
    pub(super) fn mark_adopted(&self) {
        let mut s = locked(&self.state);
        s.enabled = true;
        s.needs_hydration = true;
    }

    pub(super) fn needs_hydration(&self) -> bool {
        locked(&self.state).needs_hydration
    }

    pub(super) fn note_provider_session_id(&self, id: &str) {
        if !id.trim().is_empty() {
            locked(&self.state).session_id = Some(id.trim().to_owned());
        }
    }

    pub(super) fn provider_session_id(&self) -> Option<String> {
        locked(&self.state).session_id.clone()
    }

    pub(super) fn turn_assistant_message_ids(&self) -> Option<Vec<String>> {
        let s = locked(&self.state);
        (s.enabled && !s.ids.is_empty()).then(|| s.ids.clone())
    }

    pub(super) fn hydrate_from_timeline(&self, rows: &[AgentTimelineRowV1]) {
        let start = rows
            .iter()
            .rposition(|r| {
                matches!(
                    r.item.body,
                    Body::Lifecycle {
                        state: Lifecycle::SessionExited,
                        ..
                    }
                )
            })
            .map_or(0, |i| i + 1);
        let mut s = locked(&self.state);
        let (mut last_ran, mut aliases, mut unconfirmed, mut ids) = (None, None, false, Vec::new());
        for row in &rows[start..] {
            match &row.item.body {
                Body::ProviderEvidence {
                    namespace,
                    kind,
                    value,
                } if namespace == "provider.claude" => {
                    if kind == "provider_catalog"
                        && let Some(p) = value.as_object().and_then(parse_aliases)
                    {
                        aliases = Some(p);
                    } else if kind == TURN_SETTINGS_EVIDENCE_KIND
                        && let Some(o) = value.as_object()
                    {
                        match o.get("phase").and_then(Value::as_str) {
                            Some("ran") => {
                                last_ran = Some(from_payload(o));
                                unconfirmed = false;
                                ids.clear();
                            }
                            Some("started") => {
                                unconfirmed = true;
                                ids.clear();
                            }
                            _ => {}
                        }
                    }
                }
                Body::Lifecycle {
                    state: Lifecycle::TurnStarted,
                    ..
                } => ids.clear(),
                Body::Lifecycle {
                    state:
                        Lifecycle::TurnCompleted | Lifecycle::TurnFailed | Lifecycle::TurnCanceled,
                    ..
                } => {
                    unconfirmed = false;
                    ids.clear();
                }
                Body::Message {
                    role: Role::Assistant,
                    ..
                }
                | Body::Tool { .. } => {
                    if let Some(id) = row
                        .item
                        .provider_message_id
                        .as_ref()
                        .map(AgentProviderMessageIdV1::as_str)
                        .filter(|id| is_real_id(id))
                        && ids.last().map(String::as_str) != Some(id)
                    {
                        ids.push(id.to_owned());
                    }
                }
                _ => {}
            }
        }
        if let Some(ran) = last_ran {
            s.last_ran = Some(ran);
        }
        if let Some(p) = aliases {
            s.aliases = p;
        }
        s.ids = ids;
        s.unconfirmed = unconfirmed;
        s.needs_hydration = false;
    }

    pub(super) fn plan(
        &self,
        kind: &str,
        p: &Map<String, Value>,
        recorded: Option<ProviderSessionSettings>,
    ) -> TurnSettingsPlan {
        if !matches!(
            kind,
            "initialized"
                | "provider_session_initialized"
                | "provider_catalog"
                | "assistant_message_completed"
                | "user_message_accepted"
                | "turn_started"
                | "turn_completed"
                | "turn_failed"
                | "provider_turn_failed"
        ) {
            return TurnSettingsPlan {
                evidence: None,
                next: None,
            };
        }
        let mut next = locked(&self.state).clone();
        let mut changed = true;
        let evidence = match kind {
            "initialized" => {
                if let Some(id) = str_field(p.get("providerSessionId")) {
                    next.session_id = Some(id);
                }
                next.ids.clear();
                next.unconfirmed = false;
                next.aliases.clear();
                if p.get("takesTurnSettings").and_then(Value::as_bool) == Some(true) {
                    let s = from_payload(p);
                    next.enabled = true;
                    next.last_ran = Some(s.clone());
                    Some(("ran", s))
                } else {
                    None
                }
            }
            "provider_session_initialized" => {
                if let Some(id) = str_field(p.get("providerSessionId")) {
                    next.session_id = Some(id);
                } else {
                    changed = false;
                }
                None
            }
            "provider_catalog" => {
                if let Some(a) = parse_aliases(p) {
                    next.aliases = a;
                } else {
                    changed = false;
                }
                None
            }
            "assistant_message_completed" => {
                if p.get("parentToolUseId") == Some(&Value::Null)
                    && let Some(id) = str_field(p.get("providerMessageId"))
                    && is_real_id(&id)
                    && next.ids.last().map(String::as_str) != Some(id.as_str())
                {
                    next.ids.push(id);
                } else {
                    changed = false;
                }
                None
            }
            "user_message_accepted" | "turn_started" => {
                if let Some(ts) = p.get("turnSettings").and_then(Value::as_object) {
                    next.enabled = true;
                    next.ids.clear();
                    let started = from_payload(ts);
                    let d = is_named(&started)
                        && next
                            .last_ran
                            .as_ref()
                            .is_none_or(|r| differs(r, &started, &next.aliases));
                    next.unconfirmed = d;
                    d.then_some(("started", started))
                } else {
                    changed = false;
                    None
                }
            }
            "turn_completed" => {
                let unconfirmed = next.unconfirmed;
                next.ids.clear();
                next.unconfirmed = false;
                if !next.enabled {
                    None
                } else if let Some(obs) = recorded.filter(is_named) {
                    next.last_ran = Some(obs.clone());
                    Some(("ran", obs))
                } else if unconfirmed {
                    None
                } else {
                    next.last_ran.clone().map(|last| ("ran", last))
                }
            }
            "turn_failed" | "provider_turn_failed" => {
                next.ids.clear();
                next.unconfirmed = false;
                None
            }
            _ => {
                changed = false;
                None
            }
        };
        TurnSettingsPlan {
            evidence,
            next: changed.then_some(next),
        }
    }
}
