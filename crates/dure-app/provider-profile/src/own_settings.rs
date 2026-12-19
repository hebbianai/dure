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

use super::kept_settings::digest;

/// A settings document: TOML or JSON.
pub(super) trait Document: Clone + PartialEq + Serialize {
    fn read(content: &str) -> Option<Self>;
    fn write(&self) -> Option<String>;
    /// The entries of a table, none for any other value.
    fn entries(&self) -> Option<Vec<(&String, &Self)>>;
    fn table(entries: Vec<(String, Self)>) -> Self;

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
}

/// The settings of a document as digests: the same tables, with the digest of
/// each name, and of each value together with its place.
pub(super) fn digests(document: &impl Document) -> Value {
    digests_at(&mut Vec::new(), document)
}

fn digests_at(place: &mut Vec<String>, value: &impl Document) -> Value {
    let Some(entries) = value.entries() else {
        return digest(serde_json::json!([place, value]).to_string().as_bytes()).into();
    };
    let entries = entries.into_iter().map(|(name, value)| {
        place.push(name.clone());
        let value = digests_at(place, value);
        place.pop();
        (digest(name.as_bytes()), value)
    });
    Value::Object(entries.collect())
}

/// What one file's settings are.
pub(super) struct Rules {
    /// Settings that are one value as a whole. `*` stands for a name a person
    /// chose.
    pub(super) whole: &'static [&'static [&'static str]],
    /// The one of them that Dure writes and that names a program of its
    /// release. Each of its settings is decided alone, so it follows every
    /// update, and it goes when the home's goes.
    pub(super) dures: &'static [&'static str],
    /// The tables whose entries' names a person chose.
    pub(super) named: &'static [&'static str],
    pub(super) limits: &'static [(&'static str, Limit)],
    /// More limits, by their place.
    pub(super) limit_at: fn(&[String]) -> Option<Limit>,
}

/// How to tell the stricter one of two values of a limit.
#[derive(Clone, Copy)]
pub(super) enum Limit {
    /// Not known. The home's value counts.
    Unordered,
    /// The strictest first; those in one group are alike. Unset is none of
    /// them, so only the strictest is stricter than that.
    Ordered(&'static [&'static [&'static str]]),
    /// The switch is strict in this position.
    Switch(bool),
    /// A list of what is allowed: one that holds only some of the other's.
    Allowed,
    /// A folder's trust: a home's `untrusted` counts, any other answer is the
    /// account's own.
    Trust,
    /// No limit, but the home's all the same, as Dure writes to it.
    Dures,
}

impl Limit {
    fn is_stricter(self, account: &Value, home: Option<&Value>) -> bool {
        match self {
            Self::Unordered | Self::Trust | Self::Dures => false,
            Self::Ordered(groups) => {
                let rank = |value: &Value| {
                    let value = value.as_str()?;
                    groups.iter().position(|group| group.contains(&value))
                };
                match (rank(account), home) {
                    (Some(account), Some(home)) => rank(home).is_some_and(|home| account < home),
                    (account, None) => account == Some(0),
                    (None, _) => false,
                }
            }
            Self::Switch(strict) => {
                account.as_bool() == Some(strict)
                    && home.is_none_or(|home| home.as_bool() == Some(!strict))
            }
            Self::Allowed => {
                let Some((account, home)) = account.as_array().zip(home.and_then(Value::as_array))
                else {
                    return false;
                };
                account.len() < home.len() && account.iter().all(|entry| home.contains(entry))
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Side {
    Home,
    Account,
}

/// What the home had at the last launch, as [`digests`]. Outer none: nobody
/// knows. Inner none: it had no such setting.
type Last<'a> = Option<Option<&'a Value>>;

impl Rules {
    /// The content the account's file gets, and what the home's file has as
    /// [`digests`]; none when that can't be read.
    pub(super) fn merge_content<D: Document>(
        &self,
        home: &[u8],
        account: &[u8],
        last: Option<&Value>,
    ) -> (Vec<u8>, Option<Value>) {
        let read = |content| D::read(std::str::from_utf8(content).ok()?);
        // An account without a file has removed nothing.
        let account_document = read(account).filter(|_| !account.is_empty());
        let Some(home_document) = read(home) else {
            // A slip in the home's file must not cost the account its own.
            let content = account_document.map_or(home, |_| account);
            return (content.to_vec(), None);
        };
        let content = account_document.and_then(|account_document| {
            let merged = self.merge(&home_document, &account_document, last);
            // As a person or the provider wrote it, wherever that is possible.
            if merged == home_document {
                None
            } else if merged == account_document {
                Some(account.to_vec())
            } else {
                merged.write().map(String::into_bytes)
            }
        });
        (
            content.unwrap_or_else(|| home.to_vec()),
            Some(digests(&home_document)),
        )
    }

    /// Whether the account's content has every limit it would get. In doubt it
    /// has not.
    pub(super) fn has_every_limit<D: Document>(
        &self,
        home: &[u8],
        account: &[u8],
        last: Option<&Value>,
    ) -> bool {
        let read = |content| D::read(std::str::from_utf8(content).ok()?);
        read(home)
            .zip(read(account))
            .is_some_and(|(home, account)| {
                let merged = self.merge(&home, &account, last);
                self.limits_in(&mut Vec::new(), &merged)
                    == self.limits_in(&mut Vec::new(), &account)
            })
    }

    /// Every limit in `value` with its place.
    fn limits_in<'a, D: Document>(
        &self,
        place: &mut Vec<String>,
        value: &'a D,
    ) -> Vec<(Vec<String>, &'a D)> {
        match self.limit(place) {
            Some(Limit::Dures) => return Vec::new(),
            Some(_) => return vec![(place.clone(), value)],
            None => {}
        }
        let mut limits = Vec::new();
        for (name, value) in value.entries().unwrap_or_default() {
            place.push(name.clone());
            limits.extend(self.limits_in(place, value));
            place.pop();
        }
        limits.sort_by(|(one, _), (other, _)| one.cmp(other));
        limits
    }

    /// What the account gets. `last` is the home at the last launch, when that
    /// is known.
    pub(super) fn merge<D: Document>(&self, home: &D, account: &D, last: Option<&Value>) -> D {
        self.merge_at(
            &mut Vec::new(),
            Some(home),
            Some(account),
            last.map(Some),
            None,
        )
        .unwrap_or_else(|| D::table(Vec::new()))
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
        if let Some(limit) = self.limit(place) {
            let of = |value: Option<&D>| value.and_then(|value| serde_json::to_value(value).ok());
            let (home_value, account_value) = (of(home), of(account));
            if matches!(limit, Limit::Trust) {
                let untrusted = home_value.is_some_and(|value| value == "untrusted");
                return if untrusted { home } else { own(place) }.cloned();
            }
            let changed = last
                .is_some_and(|last| account.map(|value| digests_at(place, value)).as_ref() != last);
            let stricter = account_value
                .is_some_and(|account| limit.is_stricter(&account, home_value.as_ref()));
            return if changed && stricter { account } else { home }.cloned();
        }

        let is_dures = !place.is_empty() && place.iter().eq(self.dures);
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
        let stands = match side {
            Some(Side::Home) => home.is_some(),
            Some(Side::Account) => account.is_some(),
            None => {
                let entries = home.and_then(Document::entries);
                entries.is_some_and(|entries| entries.is_empty())
            }
        };
        (stands || !merged.is_empty()).then(|| D::table(merged))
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
        let named = place.last().is_some_and(|table| self.is_named(table));
        let without_limits =
            |value: Option<&Value>| value.and_then(|value| self.without_limits(value, named));
        if without_limits(account.as_ref()) == without_limits(last) {
            Side::Home
        } else {
            Side::Account
        }
    }

    /// `digests` without the limits in it, none when nothing else is there.
    /// `named` says that a person chose the names in it.
    fn without_limits(&self, digests: &Value, named: bool) -> Option<Value> {
        let Value::Object(entries) = digests else {
            return Some(digests.clone());
        };
        let is = |known: &str, name: &String| digest(known.as_bytes()) == *name;
        let is_limit =
            |name: &String| !named && self.limits.iter().any(|(limit, _)| is(limit, name));
        let entries: serde_json::Map<_, _> = entries
            .iter()
            .filter(|(name, _)| !is_limit(name))
            .filter_map(|(name, value)| {
                let named = self.named.iter().any(|table| is(table, name));
                Some((name.clone(), self.without_limits(value, named)?))
            })
            .collect();
        (!entries.is_empty()).then_some(Value::Object(entries))
    }

    fn is_named(&self, table: &str) -> bool {
        self.named.contains(&table)
    }

    fn is_whole(&self, place: &[String]) -> bool {
        self.whole.iter().any(|whole| {
            whole.len() == place.len()
                && whole
                    .iter()
                    .zip(place)
                    .all(|(name, at)| *name == "*" || name == at)
        })
    }

    fn limit(&self, place: &[String]) -> Option<Limit> {
        if let Some(limit) = (self.limit_at)(place) {
            return Some(limit);
        }
        let (name, tables) = place.split_last()?;
        // A name a person chose says nothing, such as a server's.
        if tables.last().is_some_and(|table| self.is_named(table)) {
            return None;
        }
        self.limits
            .iter()
            .find_map(|(limit, order)| (limit == name).then_some(*order))
    }
}

const APPROVAL_MODES: Limit = Limit::Ordered(&[&["prompt"], &["auto", "writes"], &["approve"]]);

/// Codex's `config.toml`. Codex has the same limits at several levels: for
/// everything, in a profile, for a server, an app or one of their tools.
pub(super) const CODEX_CONFIG: Rules = Rules {
    whole: &[
        &["mcp_servers", "*"],
        &["model_providers", "*"],
        &["marketplaces", "*"],
    ],
    dures: &["mcp_servers", "dure-orchestration"],
    named: &[
        "mcp_servers",
        "model_providers",
        "marketplaces",
        "projects",
        "profiles",
        "plugins",
        "apps",
        "tools",
        "links",
        "env",
        "http_headers",
        "env_http_headers",
    ],
    limits: &[
        (
            "approval_policy",
            Limit::Ordered(&[&["untrusted"], &["on-request"], &["never"]]),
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
        ("network_access", Limit::Switch(false)),
        ("writable_roots", Limit::Allowed),
        ("exclude_slash_tmp", Limit::Switch(true)),
        ("exclude_tmpdir_env_var", Limit::Switch(true)),
        ("default_permissions", Limit::Unordered),
        ("permissions", Limit::Unordered),
        ("auto_review", Limit::Unordered),
        // Codex stops asking about these once they are set.
        ("hide_full_access_warning", Limit::Switch(false)),
        ("hide_world_writable_warning", Limit::Switch(false)),
    ],
    limit_at: codex_limit_at,
};

/// Codex's `hooks.json`: each event's list is one value.
pub(super) const CODEX_HOOKS: Rules = Rules {
    whole: &[],
    dures: &[],
    named: &[],
    limits: &[],
    limit_at: |_| None,
};

fn codex_limit_at(place: &[String]) -> Option<Limit> {
    let place: Vec<_> = place.iter().map(String::as_str).collect();
    match place[..] {
        ["projects", _, "trust_level"] => Some(Limit::Trust),
        // Dure puts its own program there at each launch.
        ["notify"] => Some(Limit::Dures),
        // Any other setting of the sandbox, and how it is set up on Windows.
        ["sandbox_workspace_write", name] | ["profiles", _, "sandbox_workspace_write", name]
            if !CODEX_CONFIG.limits.iter().any(|(limit, _)| *limit == name) =>
        {
            Some(Limit::Unordered)
        }
        ["windows"] | ["profiles", _, "windows"] => Some(Limit::Unordered),
        ["features", name] | ["profiles", _, "features", name] => {
            let about = [
                "approval",
                "guardian",
                "network_proxy",
                "permission",
                "sandbox",
            ];
            about
                .iter()
                .any(|about| name.contains(about))
                .then_some(Limit::Unordered)
        }
        _ => None,
    }
}
