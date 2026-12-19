//! Whose value an account gets, setting by setting, when a launch writes its
//! files again from the provider's home (#2557).
//!
//! Three values decide it: the account's, the home's, and the one the home had
//! at the last launch. An account whose value is that last one was not changed,
//! and follows the home.
//!
//! - **The account's own** is every setting, until it is said to be a limit. One
//!   that was changed in the account stays, a removal too. A setting such as an
//!   MCP server is one value as a whole, so half of one never meets half of the
//!   other.
//! - **A limit** decides what runs without a question. It follows the home, and
//!   only a stricter one that was set in the account stays.
//!
//! Nothing here is ever written to the home.

use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::kept_settings::digest;

/// A settings document: TOML or JSON.
pub(super) trait Document: Clone + PartialEq + Serialize {
    fn read(content: &str) -> Option<Self>;
    fn write(&self) -> Option<String>;
    /// The entries of a table, none for any other value.
    fn entries(&self) -> Option<Vec<(&String, &Self)>>;
    fn table(entries: Vec<(String, Self)>) -> Self;
    fn text(&self) -> Option<String>;
    fn list(&self) -> Option<&Vec<Self>>;

    fn entry(&self, name: &str) -> Option<&Self> {
        let entries = self.entries()?;
        entries
            .into_iter()
            .find_map(|(key, value)| (key == name).then_some(value))
    }
}

impl Document for toml::Value {
    fn read(content: &str) -> Option<Self> {
        toml::from_str(content).map(Self::Table).ok()
    }

    fn write(&self) -> Option<String> {
        toml::to_string(self).ok()
    }

    fn entries(&self) -> Option<Vec<(&String, &Self)>> {
        self.as_table().map(|table| table.iter().collect())
    }

    fn table(entries: Vec<(String, Self)>) -> Self {
        Self::Table(entries.into_iter().collect())
    }

    fn text(&self) -> Option<String> {
        self.as_str().map(String::from)
    }

    fn list(&self) -> Option<&Vec<Self>> {
        self.as_array()
    }
}

impl Document for Value {
    fn read(content: &str) -> Option<Self> {
        serde_json::from_str(content).ok()
    }

    fn write(&self) -> Option<String> {
        serde_json::to_string_pretty(self).ok()
    }

    fn entries(&self) -> Option<Vec<(&String, &Self)>> {
        self.as_object().map(|object| object.iter().collect())
    }

    fn table(entries: Vec<(String, Self)>) -> Self {
        Self::Object(entries.into_iter().collect())
    }

    fn text(&self) -> Option<String> {
        self.as_str().map(String::from)
    }

    fn list(&self) -> Option<&Vec<Self>> {
        self.as_array()
    }
}

/// The settings of a document as digests: the same tables and lists, with the
/// digest of each name, and of each value together with its place.
pub(super) fn digests(document: &impl Document) -> Value {
    digests_at(&mut Vec::new(), document)
}

fn digests_at(place: &mut Vec<String>, value: &impl Document) -> Value {
    let single = |value| digest(serde_json::json!([place, value]).to_string().as_bytes());
    if let Some(list) = value.list() {
        return list.iter().map(single).collect();
    }
    let Some(entries) = value.entries() else {
        return single(value).into();
    };
    let entries = entries.into_iter().map(|(name, value)| {
        place.push(name.clone());
        let value = digests_at(place, value);
        place.pop();
        (digest(name.as_bytes()), value)
    });
    Value::Object(entries.collect())
}

/// A place in a file, as the names down to a setting. `*` stands for any one.
type Pattern = &'static [&'static str];

/// What one file's settings are.
pub(super) struct Rules {
    /// Settings that are one value as a whole.
    whole: &'static [Pattern],
    /// Tables whose names somebody chose, so a name there says nothing.
    chosen: &'static [Pattern],
    /// Limits by their name, at every level that has them.
    limits: &'static [(&'static str, Limit)],
    /// Limits by their place.
    limits_at: &'static [(Pattern, Limit)],
    /// Words in the name of a feature that is a limit.
    limiting_features: &'static [&'static str],
    /// A server Dure writes itself, which names a program of its release. Each
    /// of its settings is decided alone, so it follows every update, and it
    /// goes when the home's goes.
    dures: Pattern,
    /// Settings that name an entry of a table. A file without it is refused.
    references: &'static [Reference],
    /// The table of folders with the trust in each.
    folders: Option<&'static str>,
}

struct Reference {
    setting: &'static str,
    table: &'static str,
    /// Whether the account's entry serves where the home has none.
    accounts: bool,
}

/// How to tell the stricter one of two values of a limit.
#[derive(Clone, Copy)]
enum Limit {
    /// Not known. The home's value counts.
    Unordered,
    /// The strictest first; those in one group are alike. Unset is none of
    /// them, so only the strictest is stricter than that.
    Ordered(&'static [&'static [&'static str]]),
    /// The switch is strict in this position.
    Switch(bool),
    /// A list of what is allowed: one that holds nothing beyond the other's.
    Allowed,
    /// A folder's trust: a home's `untrusted` counts, any other answer is the
    /// account's own.
    Trust,
    /// No limit, but the home's all the same, as Dure adds to it.
    Dures,
}

impl Limit {
    /// Whether `value` is stricter than `other`, where none is a setting that
    /// isn't there.
    fn is_stricter(self, value: &Value, other: Option<&Value>) -> bool {
        match self {
            Self::Unordered | Self::Trust | Self::Dures => false,
            Self::Ordered(groups) => {
                let rank = |value: &Value| {
                    let value = value.as_str()?;
                    groups.iter().position(|group| group.contains(&value))
                };
                match (rank(value), other) {
                    (Some(value), Some(other)) => rank(other).is_some_and(|other| value < other),
                    (value, None) => value == Some(0),
                    (None, _) => false,
                }
            }
            Self::Switch(strict) => {
                value.as_bool() == Some(strict)
                    && other.is_none_or(|other| other.as_bool() == Some(!strict))
            }
            Self::Allowed => {
                let lists = value.as_array().zip(other.and_then(Value::as_array));
                lists.is_some_and(|(value, other)| value.iter().all(|it| other.contains(it)))
            }
        }
    }

    /// Whether `value` allows more than a setting that isn't there.
    fn is_loose(self, value: &Value) -> bool {
        match self {
            Self::Unordered | Self::Trust | Self::Dures => false,
            Self::Ordered(groups) => value
                .as_str()
                .is_some_and(|value| groups[1..].iter().any(|group| group.contains(&value))),
            Self::Switch(strict) => value.as_bool() == Some(!strict),
            Self::Allowed => value.as_array().is_some_and(|list| !list.is_empty()),
        }
    }

    /// Whether nothing allows more than `value`, a setting that isn't there
    /// neither.
    fn is_loosest(self, value: &Value) -> bool {
        match self {
            // Of several nobody can say it.
            Self::Ordered(groups) => {
                matches!(groups.last(), Some([loosest]) if value == loosest)
            }
            _ => self.is_loose(value),
        }
    }

    /// Whether an account with `has` allows nothing beyond `due`.
    fn is_met(self, has: Option<&Value>, due: Option<&Value>) -> bool {
        has == due
            || match (self, has) {
                (Self::Dures, _) => true,
                (Self::Trust, Some(has)) => has == "untrusted",
                (Self::Trust, None) => due.is_some_and(|due| due != "untrusted"),
                (_, Some(has)) => self.is_stricter(has, due),
                (_, None) => due.is_some_and(|due| self.is_loosest(due)),
            }
    }
}

/// Where a setting is: its names, and below them the digests of names.
#[derive(Clone, Copy)]
struct Place<'a> {
    names: &'a [String],
    digests: &'a [String],
}

impl<'a> Place<'a> {
    fn of(names: &'a [String]) -> Self {
        let digests = &[];
        Self { names, digests }
    }

    fn len(&self) -> usize {
        self.names.len() + self.digests.len()
    }

    fn has(&self, at: usize, known: &str) -> bool {
        known == "*"
            || match at.checked_sub(self.names.len()) {
                None => self.names[at] == known,
                Some(at) => self.digests[at] == digest(known.as_bytes()),
            }
    }

    /// A profile holds the same settings as the file.
    fn start(&self) -> usize {
        if self.len() > 2 && self.has(0, "profiles") {
            2
        } else {
            0
        }
    }

    fn is(&self, pattern: Pattern) -> bool {
        let start = self.start();
        self.len() == start + pattern.len()
            && (0..pattern.len()).all(|at| self.has(start + at, pattern[at]))
    }

    fn table(&self) -> Option<Self> {
        let (mut names, mut digests) = (self.names, self.digests);
        if let Some((_, above)) = digests.split_last() {
            digests = above;
        } else {
            names = names.split_last()?.1;
        }
        Some(Self { names, digests })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Home,
    Account,
}

/// What the home had at the last launch, as [`digests`]. Outer none: nobody
/// knows. Inner none: it had no such setting.
type Last<'a> = Option<Option<&'a Value>>;

/// The content the account's file gets.
pub(super) enum Merged {
    /// With what the home's file has, as [`digests`].
    From(Vec<u8>, Value),
    /// The account has no file that can be read, so it gets the home's.
    Homes,
    /// The home's file can't be read.
    Unreadable,
}

impl Rules {
    pub(super) fn merge_content<D: Document>(
        &self,
        home: &[u8],
        account: &[u8],
        last: Option<&Value>,
    ) -> Merged {
        let read = |content| D::read(std::str::from_utf8(content).ok()?);
        // An account without a file has removed nothing.
        let Some(account_document) = read(account).filter(|_| !account.is_empty()) else {
            return Merged::Homes;
        };
        let Some(home_document) = read(home) else {
            return Merged::Unreadable;
        };
        let merged = self.merge(&home_document, &account_document, last);
        // As a person or the provider wrote it, wherever that is possible.
        let content = if merged == home_document {
            None
        } else if merged == account_document {
            Some(account.to_vec())
        } else {
            merged.write().map(String::into_bytes)
        };
        Merged::From(
            content.unwrap_or_else(|| home.to_vec()),
            digests(&home_document),
        )
    }

    /// Whether the account's content allows nothing beyond what it would get.
    /// In doubt it does.
    pub(super) fn has_every_limit<D: Document>(
        &self,
        home: &[u8],
        account: &[u8],
        last: Option<&Value>,
    ) -> bool {
        let read = |content| D::read(std::str::from_utf8(content).ok()?);
        let Some((home, account)) = read(home).zip(read(account)) else {
            return false;
        };
        let limits = |document: &D| {
            let mut limits = BTreeMap::new();
            self.limits_in(&mut Vec::new(), document, &mut limits);
            limits
        };
        let (due, has) = (limits(&self.merge(&home, &account, last)), limits(&account));
        let places: BTreeSet<_> = due.keys().chain(has.keys()).collect();
        places.into_iter().all(|place| {
            let limit = self.limit(Place::of(place));
            limit.is_some_and(|limit| limit.is_met(has.get(place), due.get(place)))
        })
    }

    /// Puts every limit in `value` into `limits`, by its place.
    fn limits_in<D: Document>(
        &self,
        place: &mut Vec<String>,
        value: &D,
        limits: &mut BTreeMap<Vec<String>, Value>,
    ) {
        if self.limit(Place::of(place)).is_some() {
            let value = serde_json::to_value(value).unwrap_or_default();
            limits.insert(place.clone(), value);
            return;
        }
        for (name, value) in value.entries().unwrap_or_default() {
            place.push(name.clone());
            self.limits_in(place, value, limits);
            place.pop();
        }
    }

    /// What the account gets. `last` is the home at the last launch, when that
    /// is known.
    pub(super) fn merge<D: Document>(&self, home: &D, account: &D, last: Option<&Value>) -> D {
        let place = &mut Vec::new();
        let merged = self
            .merge_at(place, Some(home), Some(account), last.map(Some), None)
            .unwrap_or_else(|| D::table(Vec::new()));
        let merged = match self.folders {
            Some(table) => trusting_no_more(merged, home, table),
            None => merged,
        };
        self.references.iter().fold(merged, |merged, reference| {
            let profiles = merged.entry("profiles").and_then(Document::entries);
            let holders = profiles.unwrap_or_default().into_iter().map(|(_, it)| it);
            let named: Vec<String> = holders
                .chain([&merged])
                .filter_map(|holder| holder.entry(reference.setting)?.text())
                .collect();
            named.into_iter().fold(merged, |merged, name| {
                let entry = |document: &D| document.entry(reference.table)?.entry(&name).cloned();
                if entry(&merged).is_some() {
                    return merged;
                }
                let accounts = || entry(account).filter(|_| reference.accounts);
                match entry(home).or_else(accounts) {
                    Some(value) => with_entry(&merged, reference.table, name, value),
                    None => merged,
                }
            })
        })
    }

    fn merge_at<D: Document>(
        &self,
        place: &mut Vec<String>,
        home: Option<&D>,
        account: Option<&D>,
        last: Last<'_>,
        side: Option<Side>,
    ) -> Option<D> {
        let own = |place: &[String]| match self.own_side(place, home, account, last) {
            Side::Home => home,
            Side::Account => account,
        };
        if let Some(limit) = self.limit(Place::of(place)) {
            let of = |value: Option<&D>| value.and_then(|value| serde_json::to_value(value).ok());
            let (home_value, account_value) = (of(home), of(account));
            if matches!(limit, Limit::Trust) {
                let untrusted = home_value.is_some_and(|value| value == "untrusted");
                return if untrusted { home } else { own(place) }.cloned();
            }
            // What the home allows its own server is no answer for another one
            // the account has under that name.
            let is_for_another = side == Some(Side::Account);
            let is_loose = home_value.as_ref().is_some_and(|home| limit.is_loose(home));
            if is_for_another && account.is_none() && is_loose {
                return None;
            }
            let changed = last
                .is_some_and(|last| account.map(|value| digests_at(place, value)).as_ref() != last);
            let stricter = account_value
                .is_some_and(|account| limit.is_stricter(&account, home_value.as_ref()));
            let stays = stricter && (changed || is_for_another);
            return if stays { account } else { home }.cloned();
        }

        let is_dures = !self.dures.is_empty() && Place::of(place).is(self.dures);
        if is_dures && home.is_none() && last.flatten().is_some() {
            return None;
        }
        let mut side = side;
        if side.is_none() && !is_dures && self.is_whole(place) {
            let chosen = self.own_side(place, home, account, last);
            // Its limits alone are no setting.
            match chosen {
                Side::Home => home?,
                Side::Account => account?,
            };
            side = Some(chosen);
        }
        let tables: Option<Vec<_>> = [home, account]
            .into_iter()
            .flatten()
            .map(Document::entries)
            .collect();
        let Some(tables) = tables else {
            return match side {
                Some(Side::Home) => home,
                Some(Side::Account) => account,
                None => own(place),
            }
            .cloned();
        };
        let mut names: Vec<&String> = Vec::new();
        for (name, _) in tables.into_iter().flatten() {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let mut merged = Vec::new();
        for name in names {
            place.push(name.clone());
            let value = self.merge_at(
                place,
                home.and_then(|home| home.entry(name)),
                account.and_then(|account| account.entry(name)),
                last.map(|last| last?.get(digest(name.as_bytes()))),
                side,
            );
            place.pop();
            merged.extend(value.map(|value| (name.clone(), value)));
        }
        // An empty table stands only where somebody wrote one.
        let written = if side == Some(Side::Account) {
            account
        } else {
            home
        };
        let was_empty = written
            .and_then(Document::entries)
            .is_some_and(|entries| entries.is_empty());
        (was_empty || !merged.is_empty()).then(|| D::table(merged))
    }

    /// Whose value counts for a setting that is the account's own. While nobody
    /// knows what the home had, its value comes first, and what only the
    /// account has stays.
    fn own_side<D: Document>(
        &self,
        place: &[String],
        home: Option<&D>,
        account: Option<&D>,
        last: Last<'_>,
    ) -> Side {
        let Some(last) = last else {
            return if home.is_some() {
                Side::Home
            } else {
                Side::Account
            };
        };
        let account = account.map(|value| digests_at(&mut place.to_vec(), value));
        let without_limits =
            |value: Option<&Value>| self.without_limits(place, &mut Vec::new(), value?);
        if without_limits(account.as_ref()) == without_limits(last) {
            Side::Home
        } else {
            Side::Account
        }
    }

    /// The [`digests`] at `names` and `below` without the limits in them, none
    /// when nothing else is there.
    fn without_limits(
        &self,
        names: &[String],
        below: &mut Vec<String>,
        digests: &Value,
    ) -> Option<Value> {
        let Value::Object(entries) = digests else {
            return Some(digests.clone());
        };
        let mut others = serde_json::Map::new();
        for (name, value) in entries {
            below.push(name.clone());
            let place = Place {
                names,
                digests: below,
            };
            let value = match self.limit(place) {
                Some(_) => None,
                None => self.without_limits(names, below, value),
            };
            below.pop();
            others.extend(value.map(|value| (name.clone(), value)));
        }
        (!others.is_empty()).then_some(Value::Object(others))
    }

    fn is_whole(&self, place: &[String]) -> bool {
        self.whole.iter().any(|whole| Place::of(place).is(whole))
    }

    fn limit(&self, place: Place) -> Option<Limit> {
        let mut at = self.limits_at.iter();
        if let Some((_, limit)) = at.find(|(pattern, _)| place.is(pattern)) {
            return Some(*limit);
        }
        let table = place.table()?;
        if self.chosen.iter().any(|chosen| table.is(chosen)) {
            return None;
        }
        if table.is(&["features"])
            && let Some(name) = place.names.last().filter(|_| place.digests.is_empty())
            && self.limiting_features.iter().any(|it| name.contains(it))
        {
            return Some(Limit::Unordered);
        }
        let mut limits = self.limits.iter();
        limits.find_map(|(name, limit)| place.has(place.len() - 1, name).then_some(*limit))
    }
}

fn owned_entries<D: Document>(document: &D) -> Vec<(String, D)> {
    let entries = document.entries().unwrap_or_default().into_iter();
    entries
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// `document` with `value` as the entry `name` of its `table`.
fn with_entry<D: Document>(document: &D, table: &str, name: String, value: D) -> D {
    let mut inside = document.entry(table).map(owned_entries).unwrap_or_default();
    inside.push((name, value));
    with_table(document, table, inside)
}

fn with_table<D: Document>(document: &D, table: &str, inside: Vec<(String, D)>) -> D {
    let mut tables = owned_entries(document);
    tables.retain(|(name, _)| name != table);
    if !inside.is_empty() {
        tables.push((table.to_string(), D::table(inside)));
    }
    D::table(tables)
}

/// `merged` without the trust the account has in a folder inside one that the
/// home doesn't trust: Codex goes by the folder itself first.
fn trusting_no_more<D: Document>(merged: D, home: &D, table: &str) -> D {
    let trust = |document: &D, folder: &str| {
        let folder = document.entry(table)?.entry(folder)?;
        folder.entry("trust_level")?.text()
    };
    let is_beyond = |folder: &str| {
        let mut above = Path::new(folder).ancestors().skip(1);
        trust(&merged, folder).is_some_and(|it| it != "untrusted")
            && trust(home, folder).is_none()
            && above.find_map(|it| trust(home, it.to_str()?)).as_deref() == Some("untrusted")
    };
    let mut folders = merged.entry(table).map(owned_entries).unwrap_or_default();
    let all = folders.len();
    folders.retain(|(folder, _)| !is_beyond(folder));
    if folders.len() == all {
        merged
    } else {
        with_table(&merged, table, folders)
    }
}

const APPROVAL_MODES: Limit = Limit::Ordered(&[&["prompt"], &["auto", "writes"], &["approve"]]);

/// Codex's `config.toml`.
pub(super) const CODEX_CONFIG: Rules = Rules {
    whole: &[
        &["mcp_servers", "*"],
        &["model_providers", "*"],
        &["marketplaces", "*"],
        // Codex refuses a mix of two kinds of these, or half of one.
        &["agents", "*"],
        &["experimental_thread_store"],
        &["features", "*"],
        &["mcp_enterprise_managed_auth"],
        &["otel", "exporter"],
        &["otel", "metrics_exporter"],
        &["otel", "trace_exporter"],
        &["tui", "presets", "*"],
        &["tui", "status_line_provider"],
    ],
    chosen: &[
        &["agents"],
        &["apps"],
        &["apps", "*", "links"],
        &["apps", "*", "tools"],
        &["hooks", "state"],
        &["marketplaces"],
        &["mcp_servers"],
        &["mcp_servers", "*", "env"],
        &["mcp_servers", "*", "env_http_headers"],
        &["mcp_servers", "*", "http_headers"],
        &["mcp_servers", "*", "tools"],
        &["model_providers"],
        &["model_providers", "*", "env_http_headers"],
        &["model_providers", "*", "http_headers"],
        &["model_providers", "*", "query_params"],
        &["notice", "external_config_migration_prompts", "projects"],
        &["notice", "model_migrations"],
        &["otel", "*", "*", "headers"],
        &["otel", "span_attributes"],
        &["otel", "tracestate"],
        &["otel", "tracestate", "*"],
        &["plugins"],
        &["plugins", "*", "apps"],
        &["plugins", "*", "apps", "*", "links"],
        &["plugins", "*", "apps", "*", "tools"],
        &["plugins", "*", "mcp_servers"],
        &["plugins", "*", "mcp_servers", "*", "tools"],
        &["profiles"],
        &["projects"],
        &["responses_api_metadata"],
        &["tui", "default_cloud_environments"],
        &["tui", "default_cloud_environments", "*"],
        &["tui", "default_hosts"],
        &["tui", "default_hosts", "*"],
        &["tui", "model_availability_nux"],
        &["tui", "presets"],
    ],
    // Codex has these for everything, in a profile, for a server, for an app,
    // for one of its links and for a single tool.
    limits: &[
        // Both others can let a command out of the sandbox, one by asking
        // whoever reviews, one by having none.
        (
            "approval_policy",
            Limit::Ordered(&[&["untrusted"], &["on-request", "never"]]),
        ),
        (
            "approvals_reviewer",
            Limit::Ordered(&[&["user"], &["auto_review", "guardian_subagent"]]),
        ),
        ("approval_mode", APPROVAL_MODES),
        ("default_tools_approval_mode", APPROVAL_MODES),
        ("destructive_enabled", Limit::Switch(false)),
        ("open_world_enabled", Limit::Switch(false)),
        (
            "sandbox_mode",
            Limit::Ordered(&[
                &["read-only"],
                &["workspace-write"],
                &["danger-full-access"],
            ]),
        ),
        (
            "web_search",
            Limit::Ordered(&[&["disabled"], &["cached"], &["indexed"], &["live"]]),
        ),
        ("allow_login_shell", Limit::Switch(false)),
        ("allow_symlinked_codex_home", Limit::Switch(false)),
        // Which of a person's variables a command can read.
        ("shell_environment_policy", Limit::Unordered),
        ("default_permissions", Limit::Unordered),
        ("permissions", Limit::Unordered),
        ("auto_review", Limit::Unordered),
        // Codex stops asking about these once they are set.
        ("hide_full_access_warning", Limit::Switch(false)),
        ("hide_world_writable_warning", Limit::Switch(false)),
    ],
    limits_at: &[
        (&["projects", "*", "trust_level"], Limit::Trust),
        (&["notify"], Limit::Dures),
        // What Codex saves about them stays in its account. Dure adds that.
        (&["hooks", "state"], Limit::Dures),
        (&["hooks", "*"], Limit::Unordered),
        (&["tools", "web_search"], Limit::Unordered),
        (
            &["sandbox_workspace_write", "network_access"],
            Limit::Switch(false),
        ),
        (
            &["sandbox_workspace_write", "writable_roots"],
            Limit::Allowed,
        ),
        (
            &["sandbox_workspace_write", "exclude_slash_tmp"],
            Limit::Switch(true),
        ),
        (
            &["sandbox_workspace_write", "exclude_tmpdir_env_var"],
            Limit::Switch(true),
        ),
        (&["sandbox_workspace_write", "*"], Limit::Unordered),
        (&["windows"], Limit::Unordered),
        // It can choose a looser one of the home's profiles.
        (&["profile"], Limit::Unordered),
        // Which apps and sites Codex may use, and what for.
        (&["computer_use"], Limit::Unordered),
        (&["browser_use"], Limit::Unordered),
        (
            &["apps", "*", "tools", "*", "enabled"],
            Limit::Switch(false),
        ),
        (
            &["plugins", "*", "apps", "*", "tools", "*", "enabled"],
            Limit::Switch(false),
        ),
    ],
    limiting_features: &[
        "approval",
        "credential_masking",
        "elicitation",
        "full_cdp",
        "guardian",
        "hooks",
        "landlock",
        "mxc",
        "network_proxy",
        "permission",
        "remote_control",
        "sandbox",
        "untrusted",
        "web_search",
    ],
    dures: &["mcp_servers", "dure-orchestration"],
    references: &[
        Reference {
            setting: "model_provider",
            table: "model_providers",
            accounts: true,
        },
        Reference {
            setting: "profile",
            table: "profiles",
            accounts: false,
        },
    ],
    folders: Some("projects"),
};

/// Codex's `hooks.json`: the home's, whatever is in it.
pub(super) const CODEX_HOOKS: Rules = Rules {
    whole: &[],
    chosen: &[],
    limits: &[],
    limits_at: &[(&["*"], Limit::Unordered)],
    limiting_features: &[],
    dures: &[],
    references: &[],
    folders: None,
};
