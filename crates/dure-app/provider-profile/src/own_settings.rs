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

use super::claude_shapes::{self, Shape};
use super::kept_settings::digest;
use super::trust_file::folder_key;

/// A settings document: TOML or JSON.
pub(super) trait Document: Clone + PartialEq + Serialize {
    /// Whether an empty file says something.
    const EMPTY_COUNTS: bool = false;

    fn read(content: &str) -> Option<Self>;
    fn write(&self) -> Option<String>;
    /// The entries of a table, none for any other value.
    fn entries(&self) -> Option<Vec<(&String, &Self)>>;
    fn table(entries: Vec<(String, Self)>) -> Self;
    fn text(&self) -> Option<String>;
    fn list(&self) -> Option<&Vec<Self>>;
    fn of_list(list: Vec<Self>) -> Self;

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

    fn of_list(list: Vec<Self>) -> Self {
        Self::Array(list)
    }
}

impl Document for Value {
    /// Anything but an object is no settings file. An empty one has none.
    fn read(content: &str) -> Option<Self> {
        if content.trim().is_empty() {
            return Some(Self::Object(serde_json::Map::new()));
        }
        serde_json::from_str(content).ok().filter(Self::is_object)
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

    fn of_list(list: Vec<Self>) -> Self {
        Self::Array(list)
    }
}

/// A file that is one text.
#[derive(Clone, PartialEq, Serialize)]
pub(super) struct Text(String);

impl Document for Text {
    const EMPTY_COUNTS: bool = true;

    fn read(content: &str) -> Option<Self> {
        Some(Self(content.into()))
    }

    fn write(&self) -> Option<String> {
        Some(self.0.clone())
    }

    fn entries(&self) -> Option<Vec<(&String, &Self)>> {
        None
    }

    /// Never asked for, as nothing in a text is a table.
    fn table(_: Vec<(String, Self)>) -> Self {
        Self(String::new())
    }

    fn text(&self) -> Option<String> {
        None
    }

    fn list(&self) -> Option<&Vec<Self>> {
        None
    }

    fn of_list(_: Vec<Self>) -> Self {
        Self(String::new())
    }
}

/// A file's text. The providers read one with a byte order mark as well.
pub(super) fn as_text(content: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(content).ok()?;
    Some(text.strip_prefix('\u{feff}').unwrap_or(text))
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

type ShapeAt = fn(&[String]) -> Option<&'static Shape>;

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
    /// Words that make an entry of a table a limit.
    limits_about: &'static [(Pattern, &'static [&'static str])],
    /// A server Dure writes itself, which names a program of its release. Each
    /// of its settings is decided alone, so it follows every update, and it
    /// goes when the home's goes.
    dures: Pattern,
    /// Settings that name an entry of a table. A file without it is refused.
    references: &'static [Reference],
    /// The table of folders with the trust in each.
    folders: Option<&'static str>,
    /// The shape of a setting, for a provider that leaves out a whole file over
    /// one value it doesn't accept. What has none is never the account's own.
    shape_at: Option<ShapeAt>,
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
    /// The strictest first; those in one group are alike. A setting that isn't
    /// there allows as much as the group of this number.
    Ordered(&'static [&'static [&'static str]], usize),
    /// The switch is strict in this position.
    Switch(bool),
    /// A list of what is allowed: one that holds nothing beyond the other's.
    Allowed,
    /// A list of rules that allow something, each for itself: the home's,
    /// without those that were taken out in the account.
    Grants,
    /// A list of rules that refuse or ask, each for itself: the home's, and
    /// those that were added in the account in a shape the provider takes.
    Refusals(&'static Shape),
    /// The hooks of one of Codex's events: the home's, and for these events
    /// after them those that were added in the account in this shape.
    Hooks(&'static [&'static str], &'static Shape),
    /// A folder's trust: a home's `untrusted` counts, any other answer is the
    /// account's own.
    Trust,
    /// No limit, but the home's all the same, as Dure adds to it.
    Dures,
    /// A table of limits, each for itself.
    Each,
}

impl Limit {
    /// Whether `value` is stricter than `other`, where none is a setting that
    /// isn't there.
    fn is_stricter(self, value: &Value, other: Option<&Value>) -> bool {
        match self {
            Self::Ordered(groups, unset) => {
                let rank = |value: &Value| {
                    let value = value.as_str()?;
                    groups.iter().position(|group| group.contains(&value))
                };
                match (rank(value), other) {
                    (Some(value), Some(other)) => rank(other).is_some_and(|other| value < other),
                    (value, None) => value.is_some_and(|value| value < unset),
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
            _ => false,
        }
    }

    /// Whether `value` allows more than a setting that isn't there.
    fn is_loose(self, value: &Value) -> bool {
        match self {
            Self::Ordered(groups, unset) => value.as_str().is_some_and(|value| {
                let looser = groups.iter().skip(unset + 1);
                looser.flat_map(|group| group.iter()).any(|it| *it == value)
            }),
            Self::Switch(strict) => value.as_bool() == Some(!strict),
            Self::Allowed => value.as_array().is_some_and(|list| !list.is_empty()),
            _ => false,
        }
    }

    /// Whether nothing allows more than `value`, a setting that isn't there
    /// neither.
    fn is_loosest(self, value: &Value) -> bool {
        match self {
            // Of several nobody can say it.
            Self::Ordered(groups, _) => {
                matches!(groups, [_, .., [loosest]] if value == loosest)
            }
            _ => self.is_loose(value),
        }
    }

    /// Whether an account with `has` allows nothing beyond `due`.
    fn is_met(self, has: Option<&Value>, due: Option<&Value>) -> bool {
        has == due
            || match (self, has) {
                (Self::Dures, _) => true,
                (Self::Grants, has) => is_within(has, due),
                (Self::Refusals(shape), has) => {
                    let is_within = is_within(due, has);
                    let mut entries = has.and_then(Value::as_array).into_iter().flatten();
                    let due = due.and_then(Value::as_array);
                    let is_due = |entry| due.is_some_and(|due| due.contains(entry));
                    is_within && entries.all(|entry| shape.fits(entry) || is_due(entry))
                }
                (Self::Trust, Some(has)) => has == "untrusted",
                (Self::Trust, None) => due.is_some_and(|due| due != "untrusted"),
                (_, Some(has)) => self.is_stricter(has, due),
                (_, None) => due.is_some_and(|due| self.is_loosest(due)),
            }
    }
}

/// Whether every entry of one list is in the other. No list has no entry.
fn is_within(list: Option<&Value>, other: Option<&Value>) -> bool {
    let entries = |list: Option<&Value>| list.map_or(Some(Vec::new()), |it| it.as_array().cloned());
    entries(list)
        .zip(entries(other))
        .is_some_and(|(list, other)| list.iter().all(|entry| other.contains(entry)))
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
        account: Option<&[u8]>,
        last: Option<&Value>,
        answered: &[String],
    ) -> Merged {
        let read = |content| D::read(as_text(content)?);
        // An account without a file has removed nothing.
        let account = account.filter(|account| D::EMPTY_COUNTS || !account.is_empty());
        let Some((account, account_document)) =
            account.and_then(|account| Some((account, read(account)?)))
        else {
            return Merged::Homes;
        };
        let Some(home_document) = read(home) else {
            return Merged::Unreadable;
        };
        let merged = self.merge(&home_document, &account_document, last, answered);
        // As a person or the provider wrote it, wherever that is possible.
        let content = if merged == home_document {
            None
        } else if merged == account_document {
            Some(account.to_vec())
        } else {
            merged.write().map(String::into_bytes)
        };
        let mut from = digests(&home_document);
        if let Some(table) = self.folders {
            keep_account_trust(
                table,
                [&home_document, &account_document],
                last,
                answered,
                &mut from,
            );
        }
        Merged::From(content.unwrap_or_else(|| home.to_vec()), from)
    }

    /// Whether the account's content allows nothing beyond what it would get.
    /// In doubt it does.
    pub(super) fn has_every_limit<D: Document>(
        &self,
        home: &[u8],
        account: &[u8],
        last: Option<&Value>,
        answered: &[String],
    ) -> bool {
        let read = |content| D::read(as_text(content)?);
        let Some((home, account)) = read(home).zip(read(account)) else {
            return false;
        };
        let limits = |document: &D| {
            let mut limits = BTreeMap::new();
            self.limits_in(&mut Vec::new(), document, &mut limits);
            limits
        };
        if !self.is_loaded(&mut Vec::new(), Some(&home), &account) {
            return false;
        }
        let (due, has) = (
            limits(&self.merge(&home, &account, last, answered)),
            limits(&account),
        );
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
        let at = Place::of(place);
        let is_no_table = value.entries().is_none() && self.is_table_of_limits(at);
        if is_no_table || self.limit(at).is_some() {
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
    /// is known, and `answered` the folders the person trusted for this account.
    pub(super) fn merge<D: Document>(
        &self,
        home: &D,
        account: &D,
        last: Option<&Value>,
        answered: &[String],
    ) -> D {
        let place = &mut Vec::new();
        let merged = self
            .merge_at(place, Some(home), Some(account), last.map(Some), None)
            .unwrap_or_else(|| D::table(Vec::new()));
        let merged = match self.folders {
            Some(table) => {
                let merged = trusting_no_more(merged, home, table);
                if last.is_some() {
                    merged
                } else {
                    without_unknown_trust(merged, home, table, answered)
                }
            }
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
        // Anything else in the place of a table of limits would leave them out.
        let mut both = home.into_iter().chain(account);
        if self.is_table_of_limits(Place::of(place)) && both.any(|it| it.entries().is_none()) {
            return home.cloned();
        }
        let own = |place: &[String]| match self.own_side(place, home, account, last) {
            Side::Home => home,
            Side::Account => account,
        };
        if let Some(limit) = self.limit(Place::of(place)) {
            let of = |value: Option<&D>| value.and_then(|value| serde_json::to_value(value).ok());
            let (home_value, account_value) = (of(home), of(account));
            if matches!(limit, Limit::Grants | Limit::Refusals(_))
                && let Some(merged) = merge_lists(limit, place, home, account, last)
            {
                return merged;
            }
            if let Limit::Hooks(events, shape) = limit {
                let is_open = place.last().is_some_and(|it| events.contains(&it.as_str()));
                return merge_hooks(place, home, account.filter(|_| is_open), last, shape);
            }
            if matches!(limit, Limit::Trust) {
                if home_value.is_some_and(|value| value == "untrusted") {
                    return home.cloned();
                }
                if last.is_none() && account_value.is_some_and(|value| value == "untrusted") {
                    return account.cloned();
                }
                return own(place).cloned();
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
            home.or(account)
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
        if account.is_some_and(|account| !self.is_accepted(place, account)) {
            return Side::Home;
        }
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
        let Some(entries) = digests.as_object().filter(|entries| !entries.is_empty()) else {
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

    /// Whether the provider accepts this value in an account, as far as Dure
    /// knows.
    fn is_accepted<D: Document>(&self, place: &[String], value: &D) -> bool {
        self.shape_at.is_none_or(|shape_at| {
            let value = serde_json::to_value(value).unwrap_or_default();
            shape_at(place).is_some_and(|shape| shape.fits(&value))
        })
    }

    /// Whether the provider loads a file with every setting in `account` that is
    /// no limit: each is the home's, or one it accepts.
    fn is_loaded<D: Document>(
        &self,
        place: &mut Vec<String>,
        home: Option<&D>,
        account: &D,
    ) -> bool {
        let at = Place::of(place);
        if self.shape_at.is_none() || home == Some(account) || self.limit(at).is_some() {
            return true;
        }
        let Some(entries) = account.entries().filter(|_| !self.is_whole(place)) else {
            return self.is_accepted(place, account);
        };
        entries.into_iter().all(|(name, value)| {
            place.push(name.clone());
            let home = home.and_then(|home| home.entry(name));
            let is_loaded = self.is_loaded(place, home, value);
            place.pop();
            is_loaded
        })
    }

    fn is_whole(&self, place: &[String]) -> bool {
        self.whole.iter().any(|whole| Place::of(place).is(whole))
    }

    fn is_table_of_limits(&self, place: Place) -> bool {
        let mut at = self.limits_at.iter();
        at.any(|(pattern, limit)| matches!(limit, Limit::Each) && place.is(pattern))
    }

    fn limit(&self, place: Place) -> Option<Limit> {
        let mut at = self.limits_at.iter();
        if let Some((_, limit)) = at.find(|(pattern, _)| place.is(pattern)) {
            return Some(*limit).filter(|limit| !matches!(limit, Limit::Each));
        }
        let table = place.table()?;
        if self.chosen.iter().any(|chosen| table.is(chosen)) {
            return None;
        }
        let mut about = self.limits_about.iter();
        if let Some((_, words)) = about.find(|(pattern, _)| table.is(pattern))
            && let Some(name) = place.names.last().filter(|_| place.digests.is_empty())
            && words.iter().any(|it| name.contains(it))
        {
            return Some(Limit::Unordered);
        }
        let mut limits = self.limits.iter();
        limits.find_map(|(name, limit)| place.has(place.len() - 1, name).then_some(*limit))
    }
}

/// A list of limits merged entry by entry. Outer none: one of them is no list.
fn merge_lists<D: Document>(
    limit: Limit,
    place: &[String],
    home: Option<&D>,
    account: Option<&D>,
    last: Last<'_>,
) -> Option<Option<D>> {
    let entries = |list: Option<&D>| match list {
        Some(list) => list.list().cloned(),
        None => Some(Vec::new()),
    };
    let (homes, accounts) = (entries(home)?, entries(account)?);
    let was_homes = |entry: &D| was_homes(place, entry, last);
    let merged: Vec<D> = if let Limit::Refusals(shape) = limit {
        let fits = |entry: &D| serde_json::to_value(entry).is_ok_and(|entry| shape.fits(&entry));
        let added = |entry: &&D| !was_homes(entry) && !homes.contains(entry) && fits(entry);
        let added = accounts.iter().filter(added);
        homes.iter().chain(added).cloned().collect()
    } else {
        let stays = |entry: &&D| !was_homes(entry) || accounts.contains(entry);
        homes.iter().filter(stays).cloned().collect()
    };
    Some((home.is_some() || !merged.is_empty()).then(|| D::of_list(merged)))
}

/// Whether an entry of the list at `place` was in the home's at the last launch.
fn was_homes<D: Document>(place: &[String], entry: &D, last: Last<'_>) -> bool {
    let entry = digests_at(&mut place.to_vec(), &D::of_list(vec![entry.clone()]));
    last.flatten()
        .and_then(Value::as_array)
        .is_some_and(|last| entry.as_array().is_some_and(|it| last.contains(&it[0])))
}

/// The home's hooks of one event and after them the account's own, as Codex
/// ties an approval to the position. With nothing known of the last launch an
/// old one of the home's would look like the account's own, so none is added.
fn merge_hooks<D: Document>(
    place: &[String],
    home: Option<&D>,
    account: Option<&D>,
    last: Last<'_>,
    shape: &Shape,
) -> Option<D> {
    let homes = match home.map(Document::list) {
        Some(None) => return home.cloned(),
        Some(Some(homes)) => homes.clone(),
        None => Vec::new(),
    };
    let accounts = account.filter(|_| last.is_some()).and_then(Document::list);
    let value = |it: &D| serde_json::to_value(it).unwrap_or_default();
    let of_homes: Vec<_> = homes.iter().map(value).collect();
    let mut merged = homes;
    for group in accounts.into_iter().flatten() {
        let content = value(group);
        if was_homes(place, group, last) || !shape.fits(&content) {
            continue;
        }
        // One the home has as well would run twice.
        let same_matcher = of_homes
            .iter()
            .filter(|it| matcher(it) == matcher(&content));
        let theirs: Vec<_> = same_matcher
            .filter_map(|it| it["hooks"].as_array())
            .flatten()
            .collect();
        let is_theirs = |hook: &D| {
            let hook = value(hook);
            theirs.iter().any(|it| it["command"] == hook["command"])
        };
        let hooks = group.entry("hooks").and_then(Document::list);
        let hooks = hooks.into_iter().flatten().filter(|it| !is_theirs(it));
        let hooks: Vec<_> = hooks.cloned().collect();
        if !hooks.is_empty() {
            let mut entries = owned_entries(group);
            for (_, value) in entries.iter_mut().filter(|(name, _)| name == "hooks") {
                *value = D::of_list(hooks.clone());
            }
            merged.push(D::table(entries));
        }
    }
    (home.is_some() || !merged.is_empty()).then(|| D::of_list(merged))
}

/// What a group of hooks is for, where none is everything.
fn matcher(group: &Value) -> &str {
    let matcher = group["matcher"].as_str().unwrap_or_default();
    if matcher == "*" { "" } else { matcher }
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

/// What the account said about a folder before the home said the same is not a
/// copy: recorded as one, it would follow the home's answer when that changes.
/// With nothing known of the last launch it may be a copy, and counts as one,
/// unless it was `answered` for this account.
fn keep_account_trust<D: Document>(
    table: &str,
    [home, account]: [&D; 2],
    last: Option<&Value>,
    answered: &[String],
    from: &mut Value,
) {
    let projects = |doc| Document::entry(doc, table).and_then(Document::entries);
    let (Some(shared), Some(own)) = (projects(home), projects(account)) else {
        return;
    };
    let said = |project: &D| project.entry("trust_level").and_then(Document::text);
    let table = digest(table.as_bytes());
    let level = digest(b"trust_level");
    for (folder, project) in shared {
        let same = own.iter().any(|(name, project_there)| {
            *name == folder && said(project_there).is_some_and(|it| Some(it) == said(project))
        });
        if !same {
            continue;
        }
        let key = digest(folder.as_bytes());
        let source = &mut from[&table][&key];
        let its_own = match last {
            Some(last) => last[&table][&key][&level] != source[&level],
            None => answered
                .iter()
                .any(|it| folder_key(it) == folder_key(folder)),
        };
        if its_own && let Some(project) = source.as_object_mut() {
            project.remove(&level);
        }
    }
}

/// `merged` without the trust only the account has, for an account nobody knows
/// the last launch of: it may be a copy of an answer the person took back since.
/// At worst Codex asks once more. What the person `answered` for this account
/// stays.
fn without_unknown_trust<D: Document>(merged: D, home: &D, table: &str, answered: &[String]) -> D {
    let level = |folder: &D| folder.entry("trust_level").and_then(Document::text);
    let is_unknown = |name: &str, folder: &D| {
        let at_home = home.entry(table).and_then(|folders| folders.entry(name));
        level(folder).is_some_and(|it| it != "untrusted")
            && at_home.and_then(level).is_none()
            && !answered.iter().any(|it| folder_key(it) == folder_key(name))
    };
    let folders = merged.entry(table).map(owned_entries).unwrap_or_default();
    if !folders
        .iter()
        .any(|(name, folder)| is_unknown(name, folder))
    {
        return merged;
    }
    let kept = folders.into_iter().filter_map(|(name, folder)| {
        if !is_unknown(&name, &folder) {
            return Some((name, folder));
        }
        let mut rest = owned_entries(&folder);
        rest.retain(|(setting, _)| setting != "trust_level");
        (!rest.is_empty()).then(|| (name, D::table(rest)))
    });
    let kept = kept.collect();
    with_table(&merged, table, kept)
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

const APPROVAL_MODES: Limit = Limit::Ordered(&[&["prompt"], &["auto", "writes"], &["approve"]], 1);

/// The server Dure adds to an account by itself.
const DURES_SERVER: &str = "dure-orchestration";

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
            Limit::Ordered(&[&["untrusted"], &["on-request", "never"]], 1),
        ),
        (
            "approvals_reviewer",
            Limit::Ordered(&[&["user"], &["auto_review", "guardian_subagent"]], 1),
        ),
        ("approval_mode", APPROVAL_MODES),
        ("default_tools_approval_mode", APPROVAL_MODES),
        ("destructive_enabled", Limit::Switch(false)),
        ("open_world_enabled", Limit::Switch(false)),
        (
            "sandbox_mode",
            Limit::Ordered(
                &[
                    &["read-only"],
                    &["workspace-write"],
                    &["danger-full-access"],
                ],
                1,
            ),
        ),
        (
            "web_search",
            Limit::Ordered(&[&["disabled"], &["cached"], &["indexed"], &["live"]], 1),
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
        (&["hooks", "*"], CODEX_EVENTS),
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
    limits_about: &[(
        &["features"],
        &[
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
    )],
    dures: &["mcp_servers", DURES_SERVER],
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
    shape_at: None,
};

/// The events whose hooks an account can have for itself. They can stop Codex,
/// have it go on or tell it something. `PermissionRequest` can answer for a
/// person and `PreToolUse` can change a command after the home's hooks have seen
/// it, so those follow the home, as does any event Dure doesn't know.
const CODEX_EVENTS: Limit = Limit::Hooks(
    &[
        "Interrupt",
        "PostCompact",
        "PostToolUse",
        "PreCompact",
        "SessionEnd",
        "SessionStart",
        "Stop",
        "SubagentStart",
        "SubagentStop",
        "UserPromptSubmit",
    ],
    &CODEX_HOOKS_OF_A_MATCHER,
);

/// Codex 0.178 leaves out a whole `hooks.json`, and refuses a `config.toml`,
/// over one hook it can't read.
const CODEX_HOOKS_OF_A_MATCHER: Shape = Shape::Fields(&[
    ("matcher", false, Shape::Text),
    ("hooks", true, Shape::List(&CODEX_HOOK)),
]);
const CODEX_HOOK: Shape = Shape::Fields(&[
    ("type", true, Shape::OneOf(&["command"])),
    ("command", true, Shape::FilledText),
    ("commandWindows", false, Shape::Text),
    ("timeout", false, Shape::Whole(0)),
    ("async", false, Shape::Switch),
    ("statusMessage", false, Shape::Text),
    ("additionalContextLimit", false, Shape::Whole(0)),
    ("includeWorkspaceRoots", false, Shape::Switch),
]);

/// Codex's `hooks.json`.
pub(super) const CODEX_HOOKS: Rules = Rules {
    whole: &[],
    chosen: &[],
    limits: &[],
    limits_at: &[
        (&["hooks"], Limit::Each),
        (&["hooks", "*"], CODEX_EVENTS),
        (&["*"], Limit::Unordered),
    ],
    limits_about: &[],
    dures: &[],
    references: &[],
    folders: None,
    shape_at: None,
};

/// A switch that is only ever set to this.
const DISABLED: Limit = Limit::Ordered(&[&["disable"]], 1);

/// Claude's `settings.json` and `settings.local.json`.
pub(super) const CLAUDE_SETTINGS: Rules = Rules {
    whole: &[
        &["extraKnownMarketplaces", "*"],
        &["fileSuggestion"],
        &["pluginConfigs", "*"],
        &["spinnerTipsOverride"],
        &["spinnerVerbs"],
        &["statusLine"],
        &["subagentStatusLine"],
    ],
    chosen: &[],
    limits: &[],
    limits_at: &[
        (&["hooks"], Limit::Unordered),
        (&["disableAllHooks"], Limit::Unordered),
        (&["allowedHttpHookUrls"], Limit::Unordered),
        (&["httpHookAllowedEnvVars"], Limit::Unordered),
        (&["permissions"], Limit::Each),
        (&["permissions", "allow"], Limit::Grants),
        (&["permissions", "additionalDirectories"], Limit::Grants),
        (&["permissions", "ask"], Limit::Refusals(&Shape::Any)),
        (&["permissions", "deny"], Limit::Refusals(&Shape::Any)),
        (
            &["permissions", "defaultMode"],
            // Claude starts in auto mode where none is set.
            Limit::Ordered(
                &[
                    &["plan", "dontAsk"],
                    &["default", "manual"],
                    &["auto", "acceptEdits"],
                    &["bypassPermissions"],
                ],
                2,
            ),
        ),
        (
            &["permissions", "blockWritesOutsideWorkingDirectories"],
            Limit::Switch(true),
        ),
        (&["permissions", "disableAutoMode"], DISABLED),
        (&["permissions", "disableBypassPermissionsMode"], DISABLED),
        // One Dure doesn't know yet counts as a limit, here and below.
        (&["permissions", "*"], Limit::Unordered),
        (&["sandbox"], Limit::Each),
        (&["sandbox", "network"], Limit::Each),
        (&["sandbox", "filesystem"], Limit::Each),
        (&["sandbox", "credentials"], Limit::Each),
        // Commands in the sandbox run without a question unless another
        // setting says so, and without it they are not held back.
        (&["sandbox", "enabled"], Limit::Unordered),
        (&["sandbox", "failIfUnavailable"], Limit::Switch(true)),
        (
            &["sandbox", "autoAllowBashIfSandboxed"],
            Limit::Switch(false),
        ),
        (
            &["sandbox", "allowUnsandboxedCommands"],
            Limit::Switch(false),
        ),
        (&["sandbox", "allowAppleEvents"], Limit::Switch(false)),
        (
            &["sandbox", "enableWeakerNestedSandbox"],
            Limit::Switch(false),
        ),
        (
            &["sandbox", "enableWeakerNetworkIsolation"],
            Limit::Switch(false),
        ),
        (&["sandbox", "excludedCommands"], Limit::Grants),
        (
            &["sandbox", "network", "allowAllUnixSockets"],
            Limit::Switch(false),
        ),
        (
            &["sandbox", "network", "allowLocalBinding"],
            Limit::Switch(false),
        ),
        (
            &["sandbox", "network", "strictAllowlist"],
            Limit::Switch(true),
        ),
        (&["sandbox", "filesystem", "disabled"], Limit::Switch(false)),
        (&["sandbox", "network", "allowedDomains"], Limit::Grants),
        (&["sandbox", "network", "allowUnixSockets"], Limit::Grants),
        (
            &["sandbox", "network", "deniedDomains"],
            Limit::Refusals(&Shape::Text),
        ),
        (&["sandbox", "filesystem", "allowRead"], Limit::Grants),
        (&["sandbox", "filesystem", "allowWrite"], Limit::Grants),
        (
            &["sandbox", "filesystem", "denyRead"],
            Limit::Refusals(&Shape::Text),
        ),
        (
            &["sandbox", "filesystem", "denyWrite"],
            Limit::Refusals(&Shape::Text),
        ),
        (
            &["sandbox", "credentials", "envVars"],
            Limit::Refusals(&claude_shapes::HIDDEN_VARIABLE),
        ),
        (
            &["sandbox", "credentials", "files"],
            Limit::Refusals(&claude_shapes::HIDDEN_FILE),
        ),
        (&["sandbox", "*"], Limit::Unordered),
        (&["sandbox", "*", "*"], Limit::Unordered),
        (&["disableAutoMode"], DISABLED),
        (&["autoMode"], Limit::Unordered),
        (&["useAutoModeDuringPlan"], Limit::Switch(false)),
        (&["enableAllProjectMcpServers"], Limit::Switch(false)),
        (&["enabledMcpjsonServers"], Limit::Grants),
        (&["disabledMcpjsonServers"], Limit::Refusals(&Shape::Text)),
        (&["allowedMcpServers"], Limit::Unordered),
        (&["deniedMcpServers"], Limit::Refusals(&Shape::Any)),
        (&["skipWebFetchPreflight"], Limit::Switch(false)),
        (&["disableSkillShellExecution"], Limit::Switch(true)),
        (&["disableRemoteControl"], Limit::Switch(true)),
        (&["disableArtifact"], Limit::Switch(true)),
        (&["disableClaudeAiConnectors"], Limit::Switch(true)),
        // It goes on when nobody answered a question.
        (
            &["askUserQuestionTimeout"],
            Limit::Ordered(&[&["never"], &["10m"], &["5m"], &["60s"]], 0),
        ),
        // An agent has a permission mode and tools of its own.
        (&["agent"], Limit::Unordered),
        (&["env", "CLAUDE_CODE_DISABLE_ARTIFACT"], Limit::Unordered),
        (
            &["env", "CLAUDE_CODE_SUBPROCESS_ENV_SCRUB"],
            Limit::Unordered,
        ),
    ],
    // Such as `skipDangerousModePermissionPrompt`.
    limits_about: &[
        (&[], &["PermissionPrompt", "PermissionsPrompt"]),
        (
            &["env"],
            &["PERMISSION", "SANDBOX", "BYPASS", "TRUST", "SKIP"],
        ),
    ],
    dures: &[],
    references: &[],
    folders: None,
    shape_at: Some(claude_shapes::shape_at),
};

/// Claude's `CLAUDE.md`, one text.
pub(super) const CLAUDE_INSTRUCTIONS: Rules = Rules {
    whole: &[],
    chosen: &[],
    limits: &[],
    limits_at: &[],
    limits_about: &[],
    dures: &[],
    references: &[],
    folders: None,
    shape_at: None,
};
