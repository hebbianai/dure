//! What a Claude Chat ran its turns at, which tells whether a model or effort
//! pick applied without a restart (#2718). Claude Code's `applyFlagSettings`
//! takes effect from its next model call (including mid-turn) without modifying
//! `settings.json`, and each main-thread `assistant` record in Claude's JSONL
//! transcript records `requestedModel` (preserving `[1m]`) and `effort`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex as SyncMutex, MutexGuard, PoisonError};

use dure_app::{
    AgentSpawnEffortSelectionV1, AgentTimelineItemBodyV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMessageRoleV1, AgentTimelineRowV1, ProviderIdV1,
};
use dure_provider_adapter::native_provider_effort_level;
use dure_provider_profile::transcript::{
    TranscriptRoots, bounded_suffix, find_claude_conversation, read_session_settings_roots, safe_id,
};
use serde_json::{Map, Value, json};

use crate::agent_turn_model::{
    CLAUDE_MODEL_FAMILIES, is_claude_dated_release, split_model_window_suffix,
};

/// Timeline evidence kind for runtimes that take model and effort picks in
/// session from the next step (Claude Chat). Distinct from `turn_settings`
/// (Codex) so older desktop clients reading `turn_settings` with strict model
/// equality never misread Claude aliases or hide context usage (#2718).
pub(super) const TURN_SETTINGS_EVIDENCE_KIND: &str = "session_turn_settings";

const NEAR_TRANSCRIPT_BYTES: u64 = 512 * 1024;
const MAX_TRANSCRIPT_BYTES: u64 = 4 * 1024 * 1024;

/// The model and effort a Claude Chat runs or starts a turn with.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct ClaudeTurnSettings {
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
}

impl ClaudeTurnSettings {
    pub(super) fn named(model: Option<String>, effort: Option<String>) -> Option<Self> {
        let model = normalize(model);
        let effort = normalize(effort);
        (model.is_some() || effort.is_some()).then_some(Self { model, effort })
    }

    pub(super) fn from_payload(payload: &Map<String, Value>) -> Self {
        Self {
            model: setting(payload.get("model")),
            effort: setting(payload.get("effort")),
        }
    }

    pub(super) fn is_named(&self) -> bool {
        self.model.is_some() || self.effort.is_some()
    }

    /// Whether `selected` asks for a model or effort other than what `self`
    /// already ran. Claude aliases (resolved through the session catalog when
    /// reported) and mapped effort modes (`ultracode` vs `xhigh`) count as met
    /// when they resolve to the same running value.
    pub(super) fn differs_from_selected(
        &self,
        selected: &Self,
        aliases: &BTreeMap<String, String>,
    ) -> bool {
        let model_differs = selected.model.as_deref().is_some_and(|want| {
            self.model
                .as_deref()
                .is_none_or(|ran| !same_claude_model(want, ran, aliases))
        });
        let effort_differs = selected.effort.as_deref().is_some_and(|want| {
            self.effort
                .as_deref()
                .is_none_or(|ran| !same_claude_effort(want, ran))
        });
        model_differs || effort_differs
    }

    pub(super) fn evidence(&self, phase: &str) -> Value {
        json!({
            "phase": phase,
            "model": self.model,
            "effort": self.effort,
        })
    }
}

fn resolve_claude_alias(value: &str, aliases: &BTreeMap<String, String>) -> String {
    if let Some(resolved) = aliases.get(value) {
        return resolved.clone();
    }
    let (base, suffix) = split_model_window_suffix(value);
    if !suffix.is_empty()
        && let Some(resolved) = aliases.get(base)
    {
        let (resolved_base, _) = split_model_window_suffix(resolved);
        return format!("{resolved_base}{suffix}");
    }
    value.to_owned()
}

fn same_claude_model(selected: &str, ran: &str, aliases: &BTreeMap<String, String>) -> bool {
    if selected == ran {
        return true;
    }
    let resolved_sel = resolve_claude_alias(selected, aliases);
    let resolved_ran = resolve_claude_alias(ran, aliases);
    if resolved_sel == resolved_ran {
        return true;
    }
    let (sel_base, sel_suffix) = split_model_window_suffix(&resolved_sel);
    let (ran_base, ran_suffix) = split_model_window_suffix(&resolved_ran);
    if sel_suffix != ran_suffix {
        // Without a catalog entry, an unqualified family alias (`opus`) can
        // resolve to a `[1m]` canonical model (`claude-opus-5-5[1m]`), whereas
        // an explicit `[1m]` pick (`opus[1m]` or `claude-opus-5-6[1m]`) never
        // matches a 200k model.
        let unqualified_sel_matches_family = sel_suffix.is_empty()
            && CLAUDE_MODEL_FAMILIES.contains(&sel_base)
            && ran_base.starts_with("claude-")
            && ran_base.split('-').any(|part| part == sel_base);
        let unqualified_ran_matches_family = ran_suffix.is_empty()
            && CLAUDE_MODEL_FAMILIES.contains(&ran_base)
            && sel_base.starts_with("claude-")
            && sel_base.split('-').any(|part| part == ran_base);
        return unqualified_sel_matches_family || unqualified_ran_matches_family;
    }
    if sel_base == ran_base {
        return true;
    }
    if CLAUDE_MODEL_FAMILIES.contains(&sel_base) {
        return ran_base.starts_with("claude-") && ran_base.split('-').any(|part| part == sel_base);
    }
    if CLAUDE_MODEL_FAMILIES.contains(&ran_base) {
        return sel_base.starts_with("claude-") && sel_base.split('-').any(|part| part == ran_base);
    }
    is_claude_dated_release(sel_base, ran_base) || is_claude_dated_release(ran_base, sel_base)
}

fn same_claude_effort(selected: &str, ran: &str) -> bool {
    selected == ran || claude_effort_level(selected) == claude_effort_level(ran)
}

fn claude_effort_level(effort: &str) -> String {
    let Ok(provider) = ProviderIdV1::new("claude") else {
        return effort.to_owned();
    };
    let Ok(parsed) = AgentSpawnEffortSelectionV1::parse(effort) else {
        return effort.to_owned();
    };
    native_provider_effort_level(&provider, &parsed).to_owned()
}

fn parse_catalog_aliases(payload: &Map<String, Value>) -> Option<BTreeMap<String, String>> {
    let models = payload.get("models")?.as_array()?;
    let mut aliases = BTreeMap::new();
    for entry in models {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let Some(value) = setting(object.get("value")) else {
            continue;
        };
        if let Some(resolved) = setting(object.get("resolvedModel")) {
            aliases.insert(value, resolved);
        }
    }
    Some(aliases)
}

/// Reads the recorded `requestedModel` and `effort` of a specific main-thread
/// assistant reply from Claude's JSONL transcript (#2718). Scoping by
/// `target_message_id` prevents a synthetic, API-error, or not-yet-flushed
/// turn from reading the previous turn's settings. Only falls back to the
/// newest transcript record when `target_message_id` is `None` (a replay gap
/// dropped `assistant_message_completed`).
pub(super) fn read_claude_turn_settings(
    home: &Path,
    session_id: &str,
    target_message_ids: Option<&[String]>,
) -> Option<ClaudeTurnSettings> {
    if !safe_id(session_id) {
        return None;
    }
    let Some(target_ids) = target_message_ids else {
        let recorded = read_session_settings_roots(
            &TranscriptRoots::in_state_directory(home),
            "claude",
            session_id,
            None,
        )
        .ok()?;
        return ClaudeTurnSettings::named(recorded.model, recorded.effort);
    };
    if target_ids.is_empty() {
        return None;
    }
    let (_, path) = find_claude_conversation(&home.join("projects"), session_id)?;
    for max_bytes in [NEAR_TRANSCRIPT_BYTES, MAX_TRANSCRIPT_BYTES] {
        let content = bounded_suffix(&path, max_bytes)?;
        for target_id in target_ids.iter().rev() {
            for line in content.lines().rev() {
                if !line.contains(target_id.as_str()) {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                if value.get("type").and_then(Value::as_str) != Some("assistant")
                    || value.get("isSidechain").and_then(Value::as_bool) == Some(true)
                    || value.get("isApiErrorMessage").and_then(Value::as_bool) == Some(true)
                    || value.pointer("/message/model").and_then(Value::as_str)
                        == Some("<synthetic>")
                {
                    continue;
                }
                if value.pointer("/message/id").and_then(Value::as_str) != Some(target_id.as_str())
                {
                    continue;
                }
                if let Some(found) = ClaudeTurnSettings::named(
                    setting(value.get("requestedModel")),
                    setting(value.get("effort")),
                ) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn normalize(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

fn setting(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn is_real_assistant_message_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with("result-")
}

fn locked<T>(mutex: &SyncMutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the bridge needs to read from Claude's transcript on `turn_completed`.
pub(super) enum TranscriptLookup {
    /// No transcript read is needed (not enabled, or no main-thread reply ran).
    Skip,
    /// Match the newest real main-thread assistant message id from this turn
    /// in the JSONL (newest last; tried in reverse order).
    MessageIds(Vec<String>),
    /// A replay gap dropped `assistant_message_completed`; read the newest
    /// recorded assistant settings from the JSONL.
    NewestAfterGap,
}

enum AssistantIdsUpdate {
    Clear,
    Push(String),
}

/// Planned evidence and post-commit tracker update for one provider event.
/// Calling [`Self::apply`] only after the timeline commit succeeds keeps the
/// in-memory tracker aligned with durable state on transient store failures.
pub(super) struct TurnSettingsPlan {
    pub(super) evidence: Option<(&'static str, ClaudeTurnSettings)>,
    update: TrackerUpdate,
}

#[derive(Default)]
struct TrackerUpdate {
    enable: bool,
    provider_session_id: Option<String>,
    catalog_aliases: Option<BTreeMap<String, String>>,
    last_ran: Option<ClaudeTurnSettings>,
    assistant_ids: Option<AssistantIdsUpdate>,
    turn_started_unconfirmed: Option<bool>,
}

impl TurnSettingsPlan {
    pub(super) fn apply(self, tracker: &ClaudeTurnSettingsTracker) {
        if self.update.enable {
            tracker.enable();
        }
        if let Some(session_id) = self.update.provider_session_id {
            tracker.note_provider_session_id(&session_id);
        }
        if let Some(aliases) = self.update.catalog_aliases {
            *locked(&tracker.catalog_aliases) = aliases;
        }
        if let Some(ran) = self.update.last_ran {
            *locked(&tracker.last_ran) = Some(ran);
        }
        if let Some(ids_update) = self.update.assistant_ids {
            let mut ids = locked(&tracker.turn_assistant_message_ids);
            match ids_update {
                AssistantIdsUpdate::Clear => ids.clear(),
                AssistantIdsUpdate::Push(id) => {
                    if ids.last().map(String::as_str) != Some(id.as_str()) {
                        ids.push(id);
                    }
                }
            }
        }
        if let Some(unconfirmed) = self.update.turn_started_unconfirmed {
            tracker
                .turn_started_unconfirmed
                .store(unconfirmed, Ordering::Release);
        }
    }
}

/// Per-Query tracker of Claude's turn-settings evidence on a timeline bridge.
#[derive(Default)]
pub(super) struct ClaudeTurnSettingsTracker {
    enabled: AtomicBool,
    needs_hydration: AtomicBool,
    turn_started_unconfirmed: AtomicBool,
    turn_assistant_message_ids: SyncMutex<Vec<String>>,
    last_ran: SyncMutex<Option<ClaudeTurnSettings>>,
    catalog_aliases: SyncMutex<BTreeMap<String, String>>,
    provider_session_id: SyncMutex<Option<String>>,
}

impl ClaudeTurnSettingsTracker {
    pub(super) fn enable(&self) {
        self.enabled.store(true, Ordering::Release);
    }

    pub(super) fn mark_adopted(&self) {
        self.enable();
        self.needs_hydration.store(true, Ordering::Release);
    }

    pub(super) fn needs_hydration(&self) -> bool {
        self.needs_hydration.load(Ordering::Acquire)
    }

    pub(super) fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    pub(super) fn note_provider_session_id(&self, session_id: &str) {
        let trimmed = session_id.trim();
        if !trimmed.is_empty() {
            *locked(&self.provider_session_id) = Some(trimmed.to_owned());
        }
    }

    pub(super) fn provider_session_id(&self) -> Option<String> {
        locked(&self.provider_session_id).clone()
    }

    /// Reconstructs tracker state from durable timeline rows after a backend
    /// restart adopts a still-running Claude Query, covering both between-turn
    /// and mid-turn handovers.
    pub(super) fn hydrate_from_timeline(&self, rows: &[AgentTimelineRowV1]) {
        let mut session_start = 0;
        for (index, row) in rows.iter().enumerate().rev() {
            if matches!(
                row.item.body,
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::SessionReady
                        | AgentTimelineLifecycleStateV1::SessionExited,
                    ..
                }
            ) {
                session_start = index + 1;
                break;
            }
        }
        let mut last_ran = None;
        let mut aliases: Option<BTreeMap<String, String>> = None;
        let mut turn_started_unconfirmed = false;
        let mut turn_assistant_message_ids: Vec<String> = Vec::new();
        for row in &rows[session_start..] {
            match &row.item.body {
                AgentTimelineItemBodyV1::ProviderEvidence {
                    namespace,
                    kind,
                    value,
                } if namespace == "provider.claude" => {
                    if kind == "provider_catalog"
                        && let Some(parsed) = value.as_object().and_then(parse_catalog_aliases)
                    {
                        aliases = Some(parsed);
                    } else if kind == TURN_SETTINGS_EVIDENCE_KIND
                        && let Some(obj) = value.as_object()
                    {
                        match obj.get("phase").and_then(Value::as_str) {
                            Some("ran") => {
                                last_ran = Some(ClaudeTurnSettings::from_payload(obj));
                            }
                            Some("started") => {
                                turn_started_unconfirmed = true;
                            }
                            _ => {}
                        }
                    }
                }
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::TurnStarted,
                    ..
                } => {
                    turn_assistant_message_ids.clear();
                }
                AgentTimelineItemBodyV1::Lifecycle {
                    state:
                        AgentTimelineLifecycleStateV1::TurnCompleted
                        | AgentTimelineLifecycleStateV1::TurnFailed
                        | AgentTimelineLifecycleStateV1::TurnCanceled,
                    ..
                } => {
                    turn_started_unconfirmed = false;
                    turn_assistant_message_ids.clear();
                }
                AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::Assistant,
                    ..
                }
                | AgentTimelineItemBodyV1::Tool { .. } => {
                    if let Some(id) = row
                        .item
                        .provider_message_id
                        .as_ref()
                        .map(|id| id.as_str())
                        .filter(|id| is_real_assistant_message_id(id))
                        && turn_assistant_message_ids.last().map(String::as_str) != Some(id)
                    {
                        turn_assistant_message_ids.push(id.to_owned());
                    }
                }
                _ => {}
            }
        }
        if let Some(ran) = last_ran {
            *locked(&self.last_ran) = Some(ran);
        }
        if let Some(parsed) = aliases {
            *locked(&self.catalog_aliases) = parsed;
        }
        *locked(&self.turn_assistant_message_ids) = turn_assistant_message_ids;
        self.turn_started_unconfirmed
            .store(turn_started_unconfirmed, Ordering::Release);
        self.needs_hydration.store(false, Ordering::Release);
    }

    pub(super) fn transcript_lookup_on_turn_completed(
        &self,
        replay_gap_observed: bool,
    ) -> TranscriptLookup {
        if !self.is_enabled() {
            return TranscriptLookup::Skip;
        }
        let ids = locked(&self.turn_assistant_message_ids).clone();
        if !ids.is_empty() {
            return TranscriptLookup::MessageIds(ids);
        }
        if replay_gap_observed {
            return TranscriptLookup::NewestAfterGap;
        }
        TranscriptLookup::Skip
    }

    pub(super) fn plan(
        &self,
        kind: &str,
        payload: &Map<String, Value>,
        recorded_turn_settings: Option<ClaudeTurnSettings>,
    ) -> TurnSettingsPlan {
        let mut update = TrackerUpdate::default();
        let evidence = match kind {
            "initialized" => {
                // Reset any state hydrated from a moved predecessor Query (#2553).
                update.provider_session_id = setting(payload.get("providerSessionId"));
                update.assistant_ids = Some(AssistantIdsUpdate::Clear);
                update.turn_started_unconfirmed = Some(false);
                update.catalog_aliases = Some(BTreeMap::new());
                if payload.get("takesTurnSettings").and_then(Value::as_bool) == Some(true) {
                    let settings = ClaudeTurnSettings::from_payload(payload);
                    update.enable = true;
                    update.last_ran = Some(settings.clone());
                    Some(("ran", settings))
                } else {
                    None
                }
            }
            "provider_session_initialized" => {
                update.provider_session_id = setting(payload.get("providerSessionId"));
                None
            }
            "provider_catalog" => {
                update.catalog_aliases = parse_catalog_aliases(payload);
                None
            }
            "assistant_message_completed" => {
                if payload.get("parentToolUseId") == Some(&Value::Null)
                    && let Some(id) = setting(payload.get("providerMessageId"))
                    && is_real_assistant_message_id(&id)
                {
                    update.assistant_ids = Some(AssistantIdsUpdate::Push(id));
                }
                None
            }
            "user_message_accepted" | "turn_started" => {
                // Only a new turn start carries `turnSettings`; steers and older
                // SDK hosts omit it, so they never emit `started` or clear the
                // active turn's recorded assistant message ids.
                if let Some(ts) = payload.get("turnSettings").and_then(Value::as_object) {
                    update.enable = true;
                    update.assistant_ids = Some(AssistantIdsUpdate::Clear);
                    let started = ClaudeTurnSettings::from_payload(ts);
                    let aliases = locked(&self.catalog_aliases);
                    let differs = started.is_named()
                        && locked(&self.last_ran)
                            .as_ref()
                            .is_none_or(|ran| ran.differs_from_selected(&started, &aliases));
                    update.turn_started_unconfirmed = Some(differs);
                    differs.then_some(("started", started))
                } else {
                    None
                }
            }
            "turn_completed" => {
                let started_unconfirmed = self.turn_started_unconfirmed.load(Ordering::Acquire);
                update.assistant_ids = Some(AssistantIdsUpdate::Clear);
                update.turn_started_unconfirmed = Some(false);
                if !self.is_enabled() {
                    None
                } else if let Some(observed) =
                    recorded_turn_settings.filter(ClaudeTurnSettings::is_named)
                {
                    update.last_ran = Some(observed.clone());
                    Some(("ran", observed))
                } else if started_unconfirmed {
                    // When the turn ran no non-synthetic model reply (e.g.
                    // `/compact`) or its transcript record was not readable,
                    // never re-emit stale `last_ran`, which would falsely flag
                    // the pick as not taken.
                    None
                } else {
                    locked(&self.last_ran).clone().map(|last| ("ran", last))
                }
            }
            "turn_failed" | "provider_turn_failed" => {
                update.assistant_ids = Some(AssistantIdsUpdate::Clear);
                update.turn_started_unconfirmed = Some(false);
                None
            }
            _ => None,
        };
        TurnSettingsPlan { evidence, update }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(model: Option<&str>, effort: Option<&str>) -> ClaudeTurnSettings {
        ClaudeTurnSettings {
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
        }
    }

    #[test]
    fn claude_aliases_context_suffixes_and_ultracode_match_recorded_values() {
        let mut aliases = BTreeMap::new();
        aliases.insert("default".into(), "claude-opus-5-5[1m]".into());
        aliases.insert("opus".into(), "claude-opus-5-5[1m]".into());
        aliases.insert("sonnet".into(), "claude-sonnet-5-6".into());

        // Real 1M transcript/catalog shapes
        let ran_1m = settings(Some("claude-opus-5-5[1m]"), Some("xhigh"));
        assert!(!ran_1m.differs_from_selected(&settings(Some("opus"), Some("xhigh")), &aliases));
        assert!(!ran_1m.differs_from_selected(&settings(Some("default"), Some("xhigh")), &aliases));
        assert!(
            !ran_1m.differs_from_selected(&settings(Some("opus[1m]"), Some("ultracode")), &aliases)
        );
        assert!(!ran_1m.differs_from_selected(
            &settings(Some("claude-opus-5-5-20260501[1m]"), Some("xhigh")),
            &aliases
        ));
        // Unqualified alias still matches `[1m]` even before catalog arrives
        let empty = BTreeMap::new();
        assert!(!ran_1m.differs_from_selected(&settings(Some("opus"), Some("xhigh")), &empty));
        assert!(!ran_1m.differs_from_selected(&settings(Some("opus[1m]"), Some("xhigh")), &empty));

        // 200k vs 1M switches MUST differ (no false confirmation)
        let ran_200k = settings(Some("claude-opus-5-6"), Some("xhigh"));
        assert!(ran_200k.differs_from_selected(&settings(Some("opus[1m]"), Some("xhigh")), &empty));
        assert!(ran_200k.differs_from_selected(
            &settings(Some("claude-opus-5-6[1m]"), Some("xhigh")),
            &empty
        ));
        assert!(
            settings(Some("opus[1m]"), None)
                .differs_from_selected(&settings(Some("opus"), None), &empty)
        );
        assert!(
            settings(Some("opus"), None)
                .differs_from_selected(&settings(Some("opus[1m]"), None), &empty)
        );

        // Model and effort mismatches
        assert!(ran_200k.differs_from_selected(&settings(Some("sonnet"), Some("xhigh")), &aliases));
        assert!(ran_200k.differs_from_selected(&settings(Some("opus"), Some("high")), &empty));
        assert!(ran_200k.differs_from_selected(&settings(Some("opus"), Some("max")), &empty));
    }

    #[test]
    fn tracker_emits_ran_on_init_started_on_pick_and_confirms_at_turn_end() {
        let tracker = ClaudeTurnSettingsTracker::default();
        let init_payload = json!({
            "providerSessionId": "sess-1",
            "takesTurnSettings": true,
            "model": "opus",
            "effort": "low",
        });
        let init_plan = tracker.plan("initialized", init_payload.as_object().unwrap(), None);
        assert_eq!(
            init_plan.evidence,
            Some(("ran", settings(Some("opus"), Some("low"))))
        );
        init_plan.apply(&tracker);

        // Catalog maps `default` to `claude-sonnet-5-6`.
        tracker
            .plan(
                "provider_catalog",
                json!({
                    "models": [
                        { "value": "default", "resolvedModel": "claude-sonnet-5-6" },
                        { "value": "sonnet", "resolvedModel": "claude-sonnet-5-6" },
                    ]
                })
                .as_object()
                .unwrap(),
                None,
            )
            .apply(&tracker);

        // Unchanged turn start emits no `started`.
        let unchanged = json!({
            "clientMessageId": "m1",
            "turnSettings": { "model": "opus", "effort": "low" },
        });
        let unchanged_plan = tracker.plan(
            "user_message_accepted",
            unchanged.as_object().unwrap(),
            None,
        );
        assert_eq!(unchanged_plan.evidence, None);
        unchanged_plan.apply(&tracker);

        // Picked turn start emits `started`.
        let picked = json!({
            "clientMessageId": "m2",
            "turnSettings": { "model": "default", "effort": "ultracode" },
        });
        let picked_plan = tracker.plan("user_message_accepted", picked.as_object().unwrap(), None);
        assert_eq!(
            picked_plan.evidence,
            Some(("started", settings(Some("default"), Some("ultracode"))))
        );
        picked_plan.apply(&tracker);

        // Synthetic result fallback id does NOT overwrite or trigger lookup.
        tracker
            .plan(
                "assistant_message_completed",
                json!({ "parentToolUseId": null, "providerMessageId": "result-m2" })
                    .as_object()
                    .unwrap(),
                None,
            )
            .apply(&tracker);
        assert!(matches!(
            tracker.transcript_lookup_on_turn_completed(false),
            TranscriptLookup::Skip
        ));

        // Real main-thread assistant reply records its exact message id.
        tracker
            .plan(
                "assistant_message_completed",
                json!({ "parentToolUseId": null, "providerMessageId": "msg_real_2" })
                    .as_object()
                    .unwrap(),
                None,
            )
            .apply(&tracker);
        assert!(matches!(
            tracker.transcript_lookup_on_turn_completed(false),
            TranscriptLookup::MessageIds(ids) if ids == vec!["msg_real_2".to_owned()]
        ));

        // Turn completion records the resolved model and mapped effort.
        let end_plan = tracker.plan(
            "turn_completed",
            json!({ "clientMessageId": "m2" }).as_object().unwrap(),
            Some(settings(Some("claude-sonnet-5-6"), Some("xhigh"))),
        );
        assert_eq!(
            end_plan.evidence,
            Some(("ran", settings(Some("claude-sonnet-5-6"), Some("xhigh"))))
        );
        end_plan.apply(&tracker);

        // Subsequent turn at `default` + `ultracode` no longer differs because
        // `default` resolved through the session catalog.
        let again = tracker.plan("user_message_accepted", picked.as_object().unwrap(), None);
        assert_eq!(again.evidence, None);
    }

    #[test]
    fn missing_transcript_record_never_falsely_refutes_an_unconfirmed_pick() {
        let tracker = ClaudeTurnSettingsTracker::default();
        tracker
            .plan(
                "initialized",
                json!({ "takesTurnSettings": true, "model": "opus", "effort": "low" })
                    .as_object()
                    .unwrap(),
                None,
            )
            .apply(&tracker);
        tracker
            .plan(
                "user_message_accepted",
                json!({
                    "clientMessageId": "m1",
                    "turnSettings": { "model": "sonnet", "effort": "high" },
                })
                .as_object()
                .unwrap(),
                None,
            )
            .apply(&tracker);
        // Even if an assistant_message_completed arrived (e.g. `<synthetic>` or
        // unflushed JSONL), `recorded_turn_settings == None` must NOT emit
        // stale `last_ran` (`opus`/`low`).
        tracker
            .plan(
                "assistant_message_completed",
                json!({ "parentToolUseId": null, "providerMessageId": "msg_synth" })
                    .as_object()
                    .unwrap(),
                None,
            )
            .apply(&tracker);
        let end_plan = tracker.plan(
            "turn_completed",
            json!({ "clientMessageId": "m1" }).as_object().unwrap(),
            None,
        );
        assert_eq!(end_plan.evidence, None);
    }
}
